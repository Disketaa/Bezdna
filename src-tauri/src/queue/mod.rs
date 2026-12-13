/*! Replenishable radio playback queue with cancellation and prefetch support. */

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::Database;
use crate::sources::Track;

const PLAYBACK_QUEUE_SETTING_KEY: &str = "playback_queue_state_v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueOrigin {
    Manual,
    Dive,
    Pinned,
}

/** A playback occurrence, not a track identity. Duplicate tracks need distinct IDs. */
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackEntry {
    pub id: String,
    pub origin: QueueOrigin,
    pub track: Track,
}

impl PlaybackEntry {
    /** Generates a playback occurrence ID using the project-wide UUID source. */
    pub(crate) fn new_entry_id() -> String {
        Uuid::new_v4().to_string()
    }

    pub fn new(track: Track, origin: QueueOrigin) -> Self {
        Self {
            id: Self::new_entry_id(),
            origin,
            track,
        }
    }
}

/** The complete replacement payload. Exclusions are opaque caller-defined keys. */
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackReplacement {
    pub entries: Vec<PlaybackEntry>,
    pub current_index: Option<usize>,
    pub exclusions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackState {
    pub revision: u64,
    pub entries: Vec<PlaybackEntry>,
    pub current_index: Option<usize>,
    pub exclusions: Vec<String>,
}

struct PreparedReplacement {
    state: PlaybackState,
    json: Option<Result<String, serde_json::Error>>,
}

impl PlaybackState {
    pub(crate) fn validate_dive_current(
        &self,
        current_id: Option<&str>,
    ) -> Result<(), PlaybackQueueError> {
        let valid = if self.entries.is_empty() {
            self.current_index.is_none() && current_id.is_none()
        } else {
            self.current_index == Some(self.entries.len() - 1)
                && self.entries.last().map(|entry| entry.id.as_str()) == current_id
        };
        if valid {
            Ok(())
        } else {
            Err(PlaybackQueueError::StaleCurrent)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PlaybackQueueError {
    RevisionConflict {
        expected: u64,
        actual: u64,
    },
    InvalidCurrentIndex,
    EmptyEntryId,
    DuplicateEntryId {
        id: String,
    },
    RevisionExhausted,
    PersistenceFailed,
    StaleCurrent,
    DiveContextChanged,
    LockPoisoned,
    ReservationIdExhausted,
    ReservationBusy,
    LanguageRevalidationPending,
    /** Durable queue write succeeded but the reservation could not be finalized.
    The occurrence is present in the durable queue; do not retry append.
    Reconcile using the reservation and playback entry IDs. */
    DurableEntryNeedsReconciliation {
        reservation_id: u64,
        playback_entry_id: String,
    },
}

#[derive(Clone, Copy)]
pub(crate) enum PlaybackTarget<'a> {
    Current,
    PrefetchFrom(&'a str),
}

/** An independent store. It is not automatically synchronized with RadioQueue. */
#[derive(Clone)]
pub struct PlaybackQueue {
    inner: Arc<Mutex<PlaybackState>>,
    language_blocked: Arc<Mutex<BTreeSet<String>>>,
    db: Option<Database>,
}

impl Default for PlaybackQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl PlaybackQueue {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(PlaybackState {
                revision: 0,
                entries: Vec::new(),
                current_index: None,
                exclusions: Vec::new(),
            })),
            db: None,
            language_blocked: Default::default(),
        }
    }

    pub fn with_db(db: Database) -> Self {
        let initial = match db.get_setting(PLAYBACK_QUEUE_SETTING_KEY) {
            Ok(Some(raw)) => match serde_json::from_str::<PlaybackState>(&raw) {
                Ok(mut state) => {
                    if state
                        .current_index
                        .is_some_and(|idx| idx >= state.entries.len())
                    {
                        state.current_index = None;
                    }
                    state
                }
                Err(err) => {
                    tracing::warn!(%err, "failed to deserialize persisted playback queue; starting empty");
                    PlaybackState {
                        revision: 0,
                        entries: Vec::new(),
                        current_index: None,
                        exclusions: Vec::new(),
                    }
                }
            },
            Ok(None) => PlaybackState {
                revision: 0,
                entries: Vec::new(),
                current_index: None,
                exclusions: Vec::new(),
            },
            Err(err) => {
                tracing::warn!(%err, "failed to load persisted playback queue; starting empty");
                PlaybackState {
                    revision: 0,
                    entries: Vec::new(),
                    current_index: None,
                    exclusions: Vec::new(),
                }
            }
        };
        Self {
            inner: Arc::new(Mutex::new(initial)),
            db: Some(db),
            language_blocked: Default::default(),
        }
    }

    pub fn state(&self) -> PlaybackState {
        self.inner.lock().expect("playback queue lock").clone()
    }

    pub(crate) fn try_state(&self) -> Result<PlaybackState, PlaybackQueueError> {
        Ok(self
            .inner
            .lock()
            .map_err(|_| PlaybackQueueError::LockPoisoned)?
            .clone())
    }

    pub(crate) fn next_authorized_entry(
        &self,
        from: Option<&str>,
        allow_dive: impl Fn(&PlaybackEntry) -> bool,
    ) -> Result<(u64, Option<String>), PlaybackQueueError> {
        let state = self
            .inner
            .lock()
            .map_err(|_| PlaybackQueueError::LockPoisoned)?;
        let current = state
            .current_index
            .and_then(|index| state.entries.get(index));
        if current.map(|entry| entry.id.as_str()) != from {
            return Err(PlaybackQueueError::StaleCurrent);
        }
        let blocked = self
            .language_blocked
            .lock()
            .map_err(|_| PlaybackQueueError::LockPoisoned)?;
        let start = state.current_index.map_or(0, |index| index + 1);
        let next = state
            .entries
            .iter()
            .skip(start)
            .find(|entry| {
                entry.track.playable
                    && (entry.origin != QueueOrigin::Dive
                        || (!blocked.contains(&entry.id) && allow_dive(entry)))
            })
            .map(|entry| entry.id.clone());
        Ok((state.revision, next))
    }

    /** Validate and publish under the same queue lock. `publish` must not do I/O. */
    pub(crate) fn with_playback_target<T>(
        &self,
        target: PlaybackTarget<'_>,
        entry_id: &str,
        track_id: &str,
        dive_allowed: bool,
        publish: impl FnOnce() -> T,
    ) -> Result<Option<T>, PlaybackQueueError> {
        let state = self
            .inner
            .lock()
            .map_err(|_| PlaybackQueueError::LockPoisoned)?;
        let current = state.current_index.and_then(|i| state.entries.get(i));
        let entry = match target {
            PlaybackTarget::Current => current,
            PlaybackTarget::PrefetchFrom(from) if current.is_some_and(|entry| entry.id == from) => {
                if from == entry_id {
                    current
                } else {
                    state
                        .entries
                        .iter()
                        .skip(state.current_index.map_or(0, |i| i + 1))
                        .find(|entry| entry.track.playable)
                }
            }
            PlaybackTarget::PrefetchFrom(_) => None,
        };
        let Some(entry) = entry.filter(|entry| {
            entry.id == entry_id && entry.track.id == track_id && entry.track.playable
        }) else {
            return Ok(None);
        };
        if entry.origin == QueueOrigin::Dive
            && (!dive_allowed
                || self
                    .language_blocked
                    .lock()
                    .map_err(|_| PlaybackQueueError::LockPoisoned)?
                    .contains(entry_id))
        {
            return Ok(None);
        }
        Ok(Some(publish()))
    }

    /** Test-only: rewrites entries and the cursor without bumping the revision so
    the stale-current guard can be exercised independently of the revision CAS. */
    #[cfg(test)]
    pub(crate) fn set_current_for_test(&self, current_id: Option<&str>) {
        let mut state = self.inner.lock().expect("playback queue lock");
        if let Some(id) = current_id {
            if !state.entries.iter().any(|entry| entry.id == id) {
                state.entries.push(PlaybackEntry {
                    id: id.to_string(),
                    origin: QueueOrigin::Manual,
                    track: serde_json::from_value(serde_json::json!({
                        "id": id, "title": id, "artist": id, "duration_ms": 1000
                    }))
                    .unwrap(),
                });
            }
        }
        state.current_index =
            current_id.and_then(|id| state.entries.iter().position(|e| e.id == id));
    }

    /** Removes only exact future Dive occurrences from the validated snapshot. */
    pub(crate) fn remove_future_dive_if_revision(
        &self,
        snapshot: &PlaybackState,
        ids: &[String],
    ) -> Result<Option<PlaybackState>, PlaybackQueueError> {
        let mut state = self
            .inner
            .lock()
            .map_err(|_| PlaybackQueueError::LockPoisoned)?;
        if state.revision != snapshot.revision {
            return Err(PlaybackQueueError::RevisionConflict {
                expected: snapshot.revision,
                actual: state.revision,
            });
        }
        let current_id = |s: &PlaybackState| {
            s.current_index
                .and_then(|i| s.entries.get(i))
                .map(|e| e.id.clone())
        };
        if state.current_index != snapshot.current_index
            || current_id(&state) != current_id(snapshot)
        {
            return Err(PlaybackQueueError::StaleCurrent);
        }
        let mut next = state.clone();
        let start = state.current_index.map_or(0, |index| index + 1);
        let mut index = 0;
        let mut blocked = self
            .language_blocked
            .lock()
            .map_err(|_| PlaybackQueueError::LockPoisoned)?;
        let mut rejected = BTreeSet::new();
        next.entries.retain(|entry| {
            let remove =
                index >= start && entry.origin == QueueOrigin::Dive && ids.contains(&entry.id);
            index += 1;
            if remove {
                rejected.insert(entry.id.clone());
            }
            !remove
        });
        if rejected.is_empty() {
            // The matching authoritative snapshot was revalidated with no future incompatibilities.
            blocked.retain(|id| {
                state
                    .entries
                    .iter()
                    .take(start)
                    .any(|entry| &entry.id == id)
            });
            return Ok(None);
        }
        blocked.extend(rejected);
        // Keep rejected occurrences blocked if the durable write fails.
        next.revision = next
            .revision
            .checked_add(1)
            .ok_or(PlaybackQueueError::RevisionExhausted)?;
        if let Some(db) = &self.db {
            let json =
                serde_json::to_string(&next).map_err(|_| PlaybackQueueError::PersistenceFailed)?;
            db.set_setting(PLAYBACK_QUEUE_SETTING_KEY, &json)
                .map_err(|_| PlaybackQueueError::PersistenceFailed)?;
        }
        *state = next.clone();
        blocked.retain(|id| {
            state
                .entries
                .iter()
                .take(start)
                .any(|entry| &entry.id == id)
        });
        Ok(Some(next))
    }

    pub fn validate_dive_current(
        &self,
        current_id: Option<&str>,
    ) -> Result<(), PlaybackQueueError> {
        self.inner
            .lock()
            .expect("playback queue lock")
            .validate_dive_current(current_id)
    }

    /** Commits a preselected occurrence only if the playback snapshot is current.
    Selection and Dive state validation must happen outside the queue lock. */
    #[allow(dead_code)]
    pub(crate) fn append_dive_if_revision(
        &self,
        expected_revision: u64,
        current_id: Option<&str>,
        entry_id: String,
        track: Track,
        select_new: bool,
    ) -> Result<PlaybackState, PlaybackQueueError> {
        let mut state = self
            .inner
            .lock()
            .map_err(|_| PlaybackQueueError::LockPoisoned)?;
        if state.revision != expected_revision {
            return Err(PlaybackQueueError::RevisionConflict {
                expected: expected_revision,
                actual: state.revision,
            });
        }
        state.validate_dive_current(current_id)?;
        if entry_id.is_empty() {
            return Err(PlaybackQueueError::EmptyEntryId);
        }
        if state.entries.iter().any(|entry| entry.id == entry_id) {
            return Err(PlaybackQueueError::DuplicateEntryId { id: entry_id });
        }
        let mut next = state.clone();
        next.revision = next
            .revision
            .checked_add(1)
            .ok_or(PlaybackQueueError::RevisionExhausted)?;
        next.entries.push(PlaybackEntry {
            id: entry_id,
            origin: QueueOrigin::Dive,
            track,
        });
        if select_new {
            next.current_index = Some(next.entries.len() - 1);
        }
        if let Some(db) = &self.db {
            let json =
                serde_json::to_string(&next).map_err(|_| PlaybackQueueError::PersistenceFailed)?;
            db.set_setting(PLAYBACK_QUEUE_SETTING_KEY, &json)
                .map_err(|_| PlaybackQueueError::PersistenceFailed)?;
        }
        *state = next.clone();
        Ok(next)
    }

    /** Runs selection and durable insertion while excluding concurrent queue mutations. */
    #[cfg(test)]
    pub fn append_dive_with<F>(
        &self,
        current_id: Option<&str>,
        select_new: bool,
        select: F,
    ) -> Result<Option<PlaybackState>, PlaybackQueueError>
    where
        F: FnOnce(
            &[Track],
            &mut dyn FnMut(Track) -> Result<(), PlaybackQueueError>,
        ) -> Result<bool, PlaybackQueueError>,
    {
        let mut state = self.inner.lock().expect("playback queue lock");
        state.validate_dive_current(current_id)?;
        let tracks: Vec<_> = state
            .entries
            .iter()
            .map(|entry| entry.track.clone())
            .collect();
        let mut committed = None;
        let selected = select(&tracks, &mut |track| {
            let revision = state
                .revision
                .checked_add(1)
                .ok_or(PlaybackQueueError::RevisionExhausted)?;
            let mut next = state.clone();
            next.revision = revision;
            next.entries
                .push(PlaybackEntry::new(track, QueueOrigin::Dive));
            if select_new {
                next.current_index = Some(next.entries.len() - 1);
            }
            if let Some(db) = &self.db {
                let json = serde_json::to_string(&next)
                    .map_err(|_| PlaybackQueueError::PersistenceFailed)?;
                db.set_setting(PLAYBACK_QUEUE_SETTING_KEY, &json)
                    .map_err(|_| PlaybackQueueError::PersistenceFailed)?;
            }
            *state = next.clone();
            committed = Some(next);
            Ok(())
        })?;
        debug_assert_eq!(selected, committed.is_some());
        Ok(committed)
    }

    /** Commits the entire supplied state if its revision is current. IDs are
    supplied by the caller and are never inferred from Track IDs. */
    pub fn replace(
        &self,
        expected: u64,
        replacement: PlaybackReplacement,
    ) -> Result<PlaybackState, PlaybackQueueError> {
        let prepared = self.prepare_replacement(expected, replacement);
        let mut state = self
            .inner
            .lock()
            .map_err(|_| PlaybackQueueError::LockPoisoned)?;
        self.replace_locked(&mut state, expected, prepared)
    }

    fn prepare_replacement(
        &self,
        expected: u64,
        replacement: PlaybackReplacement,
    ) -> PreparedReplacement {
        let state = PlaybackState {
            revision: expected.saturating_add(1),
            entries: replacement.entries,
            current_index: replacement.current_index,
            exclusions: replacement.exclusions,
        };
        // Encode the candidate before locking; commit still checks the authoritative revision.
        let json = self.db.as_ref().map(|_| serde_json::to_string(&state));
        PreparedReplacement { state, json }
    }

    fn replace_locked(
        &self,
        state: &mut PlaybackState,
        expected: u64,
        prepared: PreparedReplacement,
    ) -> Result<PlaybackState, PlaybackQueueError> {
        if state.revision != expected {
            return Err(PlaybackQueueError::RevisionConflict {
                expected,
                actual: state.revision,
            });
        }
        let PreparedReplacement {
            state: next_state,
            json,
        } = prepared;
        if next_state
            .current_index
            .is_some_and(|index| index >= next_state.entries.len())
        {
            return Err(PlaybackQueueError::InvalidCurrentIndex);
        }
        if let Some(entry) = next_state
            .current_index
            .and_then(|i| next_state.entries.get(i))
        {
            if entry.origin == QueueOrigin::Dive
                && self
                    .language_blocked
                    .lock()
                    .map_err(|_| PlaybackQueueError::LockPoisoned)?
                    .contains(&entry.id)
            {
                return Err(PlaybackQueueError::LanguageRevalidationPending);
            }
        }
        let mut ids = BTreeSet::new();
        for entry in &next_state.entries {
            if entry.id.is_empty() {
                return Err(PlaybackQueueError::EmptyEntryId);
            }
            if !ids.insert(&entry.id) {
                return Err(PlaybackQueueError::DuplicateEntryId {
                    id: entry.id.clone(),
                });
            }
        }
        if expected == u64::MAX {
            return Err(PlaybackQueueError::RevisionExhausted);
        }
        if let (Some(db), Some(json)) = (&self.db, json) {
            let json = json.map_err(|_| PlaybackQueueError::PersistenceFailed)?;
            if let Err(err) = db.set_setting(PLAYBACK_QUEUE_SETTING_KEY, &json) {
                tracing::error!(%err, "failed to persist playback queue state");
                return Err(PlaybackQueueError::PersistenceFailed);
            }
        }
        *state = next_state.clone();
        Ok(next_state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "opt-in SQLite performance measurement"]
    fn benchmark_playback_queue_cursor_writes() {
        use std::sync::Barrier;
        use std::thread;
        use std::time::{Duration, Instant};

        fn p95(values: &mut [Duration]) -> f64 {
            values.sort_unstable();
            values[(values.len() * 95).div_ceil(100) - 1].as_secs_f64() * 1000.0
        }

        const ROUNDS: usize = 100;
        for size in [10, 100, 999] {
            let path = std::env::temp_dir().join(format!("bezdna-queue-{}.sqlite", Uuid::new_v4()));
            let db = Database::open(&path).unwrap();
            let queue = PlaybackQueue::with_db(db.clone());
            let entries: Vec<_> = (0..size)
                .map(|index| PlaybackEntry::new(track(&format!("ym:{index}")), QueueOrigin::Manual))
                .collect();
            let initial = queue
                .replace(
                    0,
                    PlaybackReplacement {
                        entries: entries.clone(),
                        current_index: Some(0),
                        exclusions: vec![],
                    },
                )
                .unwrap();
            for writers in [1, 4] {
                let revision = queue.state().revision;
                let barrier = Barrier::new(writers);
                let samples = thread::scope(|scope| {
                    let workers: Vec<_> = (0..writers)
                        .map(|_| {
                            scope.spawn(|| {
                                let mut samples = Vec::with_capacity(ROUNDS);
                                for round in 0..ROUNDS {
                                    let replacement = PlaybackReplacement {
                                        entries: entries.clone(),
                                        current_index: Some((round + 1) % size),
                                        exclusions: vec![],
                                    };
                                    let expected = revision + round as u64;
                                    let prepared = queue.prepare_replacement(expected, replacement);
                                    barrier.wait();
                                    let queued = Instant::now();
                                    let mut guard = queue.inner.lock().unwrap();
                                    let acquired = Instant::now();
                                    let result =
                                        queue.replace_locked(&mut guard, expected, prepared);
                                    drop(guard);
                                    let held = acquired.elapsed();
                                    let completed = match result {
                                        Ok(_) => true,
                                        Err(PlaybackQueueError::RevisionConflict { .. }) => false,
                                        Err(error) => panic!("unexpected queue error: {error:?}"),
                                    };
                                    samples.push((acquired - queued, held, completed));
                                }
                                samples
                            })
                        })
                        .collect();
                    workers
                        .into_iter()
                        .flat_map(|worker| worker.join().unwrap())
                        .collect::<Vec<_>>()
                });
                let mut waits: Vec<_> = samples.iter().map(|sample| sample.0).collect();
                let mut holds: Vec<_> = samples
                    .iter()
                    .filter(|sample| sample.2)
                    .map(|sample| sample.1)
                    .collect();
                let conflicts = samples.len() - holds.len();
                assert_eq!(holds.len(), ROUNDS);
                assert_eq!(conflicts, ROUNDS * (writers - 1));
                let bytes = db
                    .get_setting(PLAYBACK_QUEUE_SETTING_KEY)
                    .unwrap()
                    .unwrap()
                    .len();
                println!(
                    "entries={size} writers={writers} p95_wait_ms={:.3} p95_commit_hold_ms={:.3} \
                     sqlite_value_bytes={bytes} conflicts={conflicts}/{}",
                    p95(&mut waits),
                    p95(&mut holds),
                    samples.len(),
                );
            }
            let final_state = queue.state();
            assert_eq!(final_state.revision, initial.revision + (ROUNDS * 2) as u64);
            assert_eq!(final_state.entries, entries);
            drop(queue);
            drop(db);
            let reopened = PlaybackQueue::with_db(Database::open(&path).unwrap());
            assert_eq!(reopened.state(), final_state);
            drop(reopened);
            std::fs::remove_file(path).unwrap();
        }
    }

    fn track(id: &str) -> Track {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": "title", "artist": "artist", "duration_ms": 1000
        }))
        .unwrap()
    }

    fn playback_entry(id: &str, track_id: &str, origin: QueueOrigin) -> PlaybackEntry {
        PlaybackEntry {
            id: id.into(),
            origin,
            track: track(track_id),
        }
    }

    #[test]
    fn conditional_dive_removal_checks_current_even_at_same_revision() {
        let queue = PlaybackQueue::new();
        let snapshot = queue
            .replace(
                0,
                PlaybackReplacement {
                    entries: vec![
                        playback_entry("first", "track", QueueOrigin::Manual),
                        playback_entry("next", "track", QueueOrigin::Dive),
                    ],
                    current_index: Some(0),
                    exclusions: vec![],
                },
            )
            .unwrap();
        queue.set_current_for_test(Some("next"));
        assert_eq!(
            queue.remove_future_dive_if_revision(&snapshot, &["next".into()]),
            Err(PlaybackQueueError::StaleCurrent)
        );
        assert_eq!(queue.state().entries, snapshot.entries);
    }

    #[test]
    fn conditional_dive_append_rejects_concurrent_queue_mutation() {
        let queue = PlaybackQueue::new();
        let initial = queue
            .replace(
                0,
                PlaybackReplacement {
                    entries: vec![playback_entry("current", "manual", QueueOrigin::Manual)],
                    current_index: Some(0),
                    exclusions: vec!["keep".into()],
                },
            )
            .unwrap();
        let snapshot = queue.state();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let worker_queue = queue.clone();
        let worker_barrier = barrier.clone();
        let worker = std::thread::spawn(move || {
            worker_barrier.wait();
            worker_queue
                .replace(
                    initial.revision,
                    PlaybackReplacement {
                        entries: vec![
                            playback_entry("current", "manual", QueueOrigin::Manual),
                            playback_entry("manual-next", "next", QueueOrigin::Manual),
                        ],
                        current_index: Some(0),
                        exclusions: vec!["keep".into()],
                    },
                )
                .unwrap()
        });
        barrier.wait();
        let changed = worker.join().unwrap();
        assert_eq!(
            queue.append_dive_if_revision(
                snapshot.revision,
                Some("current"),
                "reserved".into(),
                track("candidate"),
                false
            ),
            Err(PlaybackQueueError::RevisionConflict {
                expected: snapshot.revision,
                actual: changed.revision
            })
        );
        assert_eq!(queue.state(), changed);
    }

    #[test]
    fn conditional_dive_append_validates_identity_and_persists() {
        let db = Database::open_in_memory().unwrap();
        let queue = PlaybackQueue::with_db(db.clone());
        let state = queue
            .append_dive_if_revision(0, None, "reserved".into(), track("candidate"), true)
            .unwrap();
        assert_eq!(state.current_index, Some(0));
        assert_eq!(state.entries[0].id, "reserved");
        assert_eq!(PlaybackQueue::with_db(db).state(), state);
        assert_eq!(
            queue.append_dive_if_revision(
                state.revision,
                Some("reserved"),
                "reserved".into(),
                track("other"),
                false
            ),
            Err(PlaybackQueueError::DuplicateEntryId {
                id: "reserved".into()
            })
        );
        assert_eq!(queue.state(), state);
    }

    #[test]
    fn conditional_dive_append_failure_keeps_revision_and_allows_retry() {
        let db = Database::open_in_memory().unwrap();
        let queue = PlaybackQueue::with_db(db.clone());
        db.with_conn(|conn| {
            conn.execute_batch("CREATE TRIGGER fail_queue_insert BEFORE INSERT ON app_settings WHEN NEW.key = 'playback_queue_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
            Ok(())
        }).unwrap();
        assert_eq!(
            queue.append_dive_if_revision(0, None, "reserved".into(), track("candidate"), true),
            Err(PlaybackQueueError::PersistenceFailed)
        );
        assert_eq!(queue.state().revision, 0);
        assert!(queue.state().entries.is_empty());
        db.with_conn(|conn| {
            conn.execute_batch("DROP TRIGGER fail_queue_insert")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            queue
                .append_dive_if_revision(0, None, "reserved".into(), track("candidate"), true)
                .unwrap()
                .revision,
            1
        );
    }

    #[test]
    fn dive_append_guards_occurrence_and_concurrent_retries() {
        let queue = PlaybackQueue::new();
        queue
            .replace(
                0,
                PlaybackReplacement {
                    entries: vec![
                        playback_entry("old", "same", QueueOrigin::Manual),
                        playback_entry("current", "same", QueueOrigin::Manual),
                    ],
                    current_index: Some(1),
                    exclusions: vec!["keep".into()],
                },
            )
            .unwrap();
        assert_eq!(
            queue.append_dive_with(Some("old"), false, |_, _| panic!("stale selection")),
            Err(PlaybackQueueError::StaleCurrent)
        );
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let queue = queue.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    queue.append_dive_with(Some("current"), false, |tracks, commit| {
                        assert_eq!(tracks.len(), 2);
                        commit(track("candidate"))?;
                        Ok(true)
                    })
                })
            })
            .collect();
        barrier.wait();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(
            results.iter().filter(|r| matches!(r, Ok(Some(_)))).count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Err(PlaybackQueueError::StaleCurrent)))
                .count(),
            1
        );
        let state = queue.state();
        assert_eq!(state.entries.len(), 3);
        assert_eq!(state.current_index, Some(1));
        assert_eq!(state.exclusions, vec!["keep"]);
    }

    #[test]
    fn dive_append_persists_and_failed_commit_does_not_change_queue() {
        let db = Database::open_in_memory().unwrap();
        let queue = PlaybackQueue::with_db(db.clone());
        let result = queue.append_dive_with(None, true, |_, _| {
            Err(PlaybackQueueError::PersistenceFailed)
        });
        assert_eq!(result, Err(PlaybackQueueError::PersistenceFailed));
        assert_eq!(queue.state().revision, 0);
        let state = queue
            .append_dive_with(None, true, |_, commit| {
                commit(track("candidate"))?;
                Ok(true)
            })
            .unwrap()
            .unwrap();
        assert_eq!(state.current_index, Some(0));
        assert_eq!(PlaybackQueue::with_db(db).state(), state);
        assert_eq!(
            queue.append_dive_with(None, true, |_, _| panic!("replay")),
            Err(PlaybackQueueError::StaleCurrent)
        );
    }

    #[test]
    fn playback_serialization_round_trip_and_explicit_exclusions() {
        let queue = PlaybackQueue::new();
        let state = queue
            .replace(
                0,
                PlaybackReplacement {
                    entries: vec![playback_entry("entry", "track", QueueOrigin::Dive)],
                    current_index: Some(0),
                    exclusions: vec!["key".into()],
                },
            )
            .unwrap();
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["entries"][0]["origin"], "dive");
        assert_eq!(json["entries"][0]["track"]["id"], "track");
        assert_eq!(
            serde_json::from_value::<PlaybackState>(json).unwrap(),
            state
        );
        let payload = PlaybackReplacement {
            entries: state.entries,
            current_index: Some(0),
            exclusions: state.exclusions,
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            serde_json::from_value::<PlaybackReplacement>(json).unwrap(),
            payload
        );
        assert!(serde_json::from_value::<PlaybackReplacement>(
            serde_json::json!({"entries": [], "current_index": null})
        )
        .is_err());
    }

    #[test]
    fn playback_queue_persists_and_recovers_across_restarts() {
        let db = Database::open_in_memory().expect("in memory db");
        let queue = PlaybackQueue::with_db(db.clone());
        assert_eq!(queue.state().revision, 0);
        assert!(queue.state().entries.is_empty());

        let first = queue
            .replace(
                0,
                PlaybackReplacement {
                    entries: vec![
                        playback_entry("e1", "t1", QueueOrigin::Manual),
                        playback_entry("e2", "t2", QueueOrigin::Dive),
                    ],
                    current_index: Some(1),
                    exclusions: vec!["k1".into()],
                },
            )
            .unwrap();
        assert_eq!(first.revision, 1);

        let restarted = PlaybackQueue::with_db(db.clone());
        assert_eq!(restarted.state(), first);

        let cleared = restarted
            .replace(
                1,
                PlaybackReplacement {
                    entries: Vec::new(),
                    current_index: None,
                    exclusions: Vec::new(),
                },
            )
            .unwrap();
        assert_eq!(cleared.revision, 2);

        let restarted_after_clear = PlaybackQueue::with_db(db);
        assert_eq!(restarted_after_clear.state().revision, 2);
        assert!(restarted_after_clear.state().entries.is_empty());
    }

    #[test]
    fn automatic_lookup_keeps_the_cursor_when_no_entry_is_authorized() {
        let queue = PlaybackQueue::new();
        let state = queue
            .replace(
                0,
                PlaybackReplacement {
                    entries: vec![
                        playback_entry("current", "track", QueueOrigin::Manual),
                        playback_entry("blocked", "recommended", QueueOrigin::Dive),
                    ],
                    current_index: Some(0),
                    exclusions: vec![],
                },
            )
            .unwrap();
        assert_eq!(
            queue.next_authorized_entry(Some("current"), |_| false),
            Ok((state.revision, None))
        );
        assert_eq!(
            queue.next_authorized_entry(Some("current"), |_| true),
            Ok((state.revision, Some("blocked".into())))
        );
        assert_eq!(
            queue.next_authorized_entry(Some("other"), |_| true),
            Err(PlaybackQueueError::StaleCurrent)
        );
        assert_eq!(queue.state(), state);
    }

    #[test]
    fn playback_replacement_checks_revision_and_validates_atomically() {
        let queue = PlaybackQueue::new();
        let payload = PlaybackReplacement {
            entries: vec![playback_entry("id", "track", QueueOrigin::Manual)],
            current_index: Some(0),
            exclusions: vec!["keep".into()],
        };
        let state = queue.replace(0, payload.clone()).unwrap();
        assert_eq!(
            queue.replace(0, payload.clone()).unwrap_err(),
            PlaybackQueueError::RevisionConflict {
                expected: 0,
                actual: 1
            }
        );
        let mut invalid = payload.clone();
        invalid.current_index = Some(1);
        assert_eq!(
            queue.replace(1, invalid).unwrap_err(),
            PlaybackQueueError::InvalidCurrentIndex
        );
        let mut invalid = payload.clone();
        invalid.entries.push(invalid.entries[0].clone());
        assert_eq!(
            queue.replace(1, invalid).unwrap_err(),
            PlaybackQueueError::DuplicateEntryId { id: "id".into() }
        );
        let mut invalid = payload;
        invalid.entries[0].id.clear();
        assert_eq!(
            queue.replace(1, invalid).unwrap_err(),
            PlaybackQueueError::EmptyEntryId
        );
        assert_eq!(queue.state(), state);
        assert_eq!(
            queue
                .replace(
                    1,
                    PlaybackReplacement {
                        entries: vec![],
                        current_index: Some(0),
                        exclusions: vec![]
                    }
                )
                .unwrap_err(),
            PlaybackQueueError::InvalidCurrentIndex
        );
    }

    #[test]
    fn playback_duplicate_tracks_keep_distinct_supplied_ids() {
        let queue = PlaybackQueue::new();
        let entries = vec![
            playback_entry("one", "same", QueueOrigin::Manual),
            playback_entry("two", "same", QueueOrigin::Dive),
        ];
        let state = queue
            .replace(
                0,
                PlaybackReplacement {
                    entries,
                    current_index: Some(1),
                    exclusions: vec![],
                },
            )
            .unwrap();
        let reordered = queue
            .replace(
                state.revision,
                PlaybackReplacement {
                    entries: vec![state.entries[1].clone(), state.entries[0].clone()],
                    current_index: Some(0),
                    exclusions: vec![],
                },
            )
            .unwrap();
        assert_eq!(reordered.entries[0].id, "two");
        assert_eq!(reordered.entries[1].id, "one");
        assert_eq!(reordered.entries[0].track.id, reordered.entries[1].track.id);
    }

    #[test]
    fn playback_concurrent_replacement_and_deletion_conflict() {
        let queue = PlaybackQueue::new();
        let state = queue
            .replace(
                0,
                PlaybackReplacement {
                    entries: vec![playback_entry("old", "old", QueueOrigin::Manual)],
                    current_index: Some(0),
                    exclusions: vec!["excluded".into()],
                },
            )
            .unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let other_queue = queue.clone();
        let other_barrier = barrier.clone();
        let revision = state.revision;
        let writer = std::thread::spawn(move || {
            other_barrier.wait();
            other_queue.replace(
                revision,
                PlaybackReplacement {
                    entries: vec![playback_entry("new", "new", QueueOrigin::Dive)],
                    current_index: Some(0),
                    exclusions: vec!["excluded".into()],
                },
            )
        });
        barrier.wait();
        let deletion = queue.replace(
            revision,
            PlaybackReplacement {
                entries: vec![],
                current_index: None,
                exclusions: vec!["excluded".into()],
            },
        );
        let write = writer.join().unwrap();
        assert_ne!(deletion.is_ok(), write.is_ok());
        let error = if let Err(error) = deletion {
            error
        } else {
            write.unwrap_err()
        };
        assert_eq!(
            error,
            PlaybackQueueError::RevisionConflict {
                expected: revision,
                actual: revision + 1
            }
        );
        let final_state = queue.state();
        assert_eq!(final_state.revision, revision + 1);
        assert_eq!(final_state.exclusions, vec!["excluded"]);
        assert!(final_state.entries.is_empty() || final_state.entries[0].id == "new");
    }
}
