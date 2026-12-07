/*! Replenishable radio playback queue with cancellation and prefetch support. */

use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::Database;
use crate::recommendations::ranking::RankedCandidate;
use crate::recommendations::types::{RadioMode, RadioQueueSnapshot, RadioTrackItem};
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
        let mut state = self
            .inner
            .lock()
            .map_err(|_| PlaybackQueueError::LockPoisoned)?;
        if state.revision != expected {
            return Err(PlaybackQueueError::RevisionConflict {
                expected,
                actual: state.revision,
            });
        }
        if replacement
            .current_index
            .is_some_and(|index| index >= replacement.entries.len())
        {
            return Err(PlaybackQueueError::InvalidCurrentIndex);
        }
        if let Some(entry) = replacement
            .current_index
            .and_then(|i| replacement.entries.get(i))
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
        for entry in &replacement.entries {
            if entry.id.is_empty() {
                return Err(PlaybackQueueError::EmptyEntryId);
            }
            if !ids.insert(&entry.id) {
                return Err(PlaybackQueueError::DuplicateEntryId {
                    id: entry.id.clone(),
                });
            }
        }
        let revision = state
            .revision
            .checked_add(1)
            .ok_or(PlaybackQueueError::RevisionExhausted)?;
        let next_state = PlaybackState {
            revision,
            entries: replacement.entries,
            current_index: replacement.current_index,
            exclusions: replacement.exclusions,
        };
        if let Some(db) = &self.db {
            let json = serde_json::to_string(&next_state)
                .map_err(|_| PlaybackQueueError::PersistenceFailed)?;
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

    fn item(key: &str) -> RadioTrackItem {
        serde_json::from_value(serde_json::json!({
            "track": { "id": key, "title": key, "artist": "artist", "duration_ms": 1000 },
            "canonical_key": key,
            "tags": [], "discovery_tier": "close", "was_unheard": false,
            "explanation": {
                "kind": "cached_discovery", "summary": "", "evidence": [],
                "channel": "cached_fallback", "tier": "close",
                "scores": { "repetition_penalty": 0.0, "negative_feedback_penalty": 0.0,
                    "overexposure_penalty": 0.0, "final_score": 0.0 }
            }
        }))
        .unwrap()
    }

    #[test]
    fn optimistic_edits_keep_identity_and_cursor() {
        let queue = RadioQueue::new(50);
        let a = queue.insert(0, 0, item("a"), QueueOrigin::Manual).unwrap();
        let a_id = a.entries[0].id.clone();
        let b = queue
            .insert(a.revision, 1, item("b"), QueueOrigin::Manual)
            .unwrap();
        let b_id = b.entries[1].id.clone();
        assert_ne!(a_id, b_id);
        let selected = queue.select_entry(b.revision, &b_id).unwrap();
        let moved = queue.move_entry(selected.revision, &a_id, 1).unwrap();
        assert_eq!(moved.current_index, Some(0));
        assert_eq!(moved.entries[0].id, b_id);
        assert!(matches!(
            queue.remove_entry(b.revision, &a_id),
            Err(QueueError::RevisionConflict { .. })
        ));
        let removed = queue.remove_entry(moved.revision, &b_id).unwrap();
        assert_eq!(removed.current_index, Some(0));
        assert_eq!(removed.entries[0].id, a_id);
        assert!(matches!(
            queue.insert(removed.revision, 2, item("x"), QueueOrigin::Manual),
            Err(QueueError::IndexOutOfBounds)
        ));
    }

    #[test]
    fn dive_sync_preserves_manual_entries_and_dive_ids() {
        let queue = RadioQueue::new(50);
        queue.sync_dive_items(vec![item("playing"), item("wave")]);
        let state = queue.state();
        let dive_id = state.entries[1].id.clone();
        let state = queue
            .insert(state.revision, 1, item("manual"), QueueOrigin::Manual)
            .unwrap();
        let manual_id = state.entries[1].id.clone();
        queue.sync_dive_items(vec![item("wave"), item("new")]);
        let state = queue.state();
        assert_eq!(state.entries[1].id, manual_id);
        assert_eq!(state.entries[2].id, dive_id);
        queue.clear_future_dive_items();
        assert_eq!(queue.state().entries[1].id, manual_id);
        let (session, _) = queue.begin_session(RadioMode::ForYou, 50);
        assert!(queue.finish_initial_load(session, vec![item("fresh")], vec![], None));
        assert!(queue
            .state()
            .entries
            .iter()
            .any(|entry| entry.id == manual_id));
    }

    #[test]
    fn exclusions_block_automatic_items_but_not_manual_ones() {
        let queue = RadioQueue::new(50);
        let state = queue.set_excluded(0, "excluded".into(), true).unwrap();
        queue.sync_dive_items(vec![item("excluded")]);
        let state2 = queue.state();
        assert!(state2.entries.is_empty());
        let state3 = queue
            .insert(state2.revision, 0, item("excluded"), QueueOrigin::Manual)
            .unwrap();
        assert_eq!(state3.exclusions, vec!["excluded"]);
        assert!(state3.revision > state.revision);
    }

    #[test]
    fn stale_session_does_not_change_state() {
        let queue = RadioQueue::new(50);
        let (old, _) = queue.begin_session(RadioMode::ForYou, 50);
        queue.begin_session(RadioMode::ForYou, 50);
        let before = queue.state();
        assert!(!queue.finish_initial_load(old, vec![item("stale")], vec![], None));
        assert_eq!(queue.state().revision, before.revision);
        assert!(queue.state().entries.is_empty());
    }

    #[test]
    fn competing_writers_cannot_both_commit_same_revision() {
        let queue = RadioQueue::new(50);
        let other = queue.clone();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let b2 = barrier.clone();
        let thread = std::thread::spawn(move || {
            b2.wait();
            other.insert(0, 0, item("other"), QueueOrigin::Manual)
        });
        barrier.wait();
        let result = queue.insert(0, 0, item("first"), QueueOrigin::Manual);
        let other_result = thread.join().unwrap();
        assert_ne!(result.is_ok(), other_result.is_ok());
        assert_eq!(queue.state().entries.len(), 1);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueEntry {
    pub id: String,
    pub origin: QueueOrigin,
    pub item: RadioTrackItem,
}

impl QueueEntry {
    fn new(item: RadioTrackItem, origin: QueueOrigin) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            origin,
            item,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueState {
    pub revision: u64,
    pub entries: Vec<QueueEntry>,
    pub current_index: Option<usize>,
    pub exclusions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum QueueError {
    RevisionConflict { expected: u64, actual: u64 },
    IndexOutOfBounds,
    EntryNotFound,
}

#[derive(Debug)]
struct QueueInner {
    session_id: u64,
    mode: RadioMode,
    discovery_depth: u8,
    items: Vec<QueueEntry>,
    current_index: Option<usize>,
    revision: u64,
    exclusions: BTreeSet<String>,
    pending_candidates: VecDeque<RankedCandidate>,
    cancel_token: Arc<AtomicBool>,
    regenerating: bool,
    status_message: Option<String>,
    generation_counter: u64,
}

impl QueueInner {
    fn state(&self) -> QueueState {
        QueueState {
            revision: self.revision,
            entries: self.items.clone(),
            current_index: self.current_index,
            exclusions: self.exclusions.iter().cloned().collect(),
        }
    }

    fn check_revision(&self, expected: u64) -> Result<(), QueueError> {
        if expected != self.revision {
            return Err(QueueError::RevisionConflict {
                expected,
                actual: self.revision,
            });
        }
        Ok(())
    }

    fn changed(&mut self) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("queue revision exhausted");
    }

    fn remove(&mut self, pos: usize) {
        self.items.remove(pos);
        if let Some(cur) = self.current_index {
            self.current_index = if self.items.is_empty() {
                None
            } else if pos < cur {
                Some(cur - 1)
            } else if cur >= self.items.len() {
                Some(self.items.len() - 1)
            } else {
                Some(cur)
            };
        }
    }

    fn retain_manual_and_played(&mut self, keep_played: bool) {
        let current_id = self
            .current_index
            .and_then(|i| self.items.get(i))
            .map(|e| e.id.clone());
        let keep_len = if keep_played {
            self.current_index.map(|i| i + 1).unwrap_or(0)
        } else {
            0
        };
        let mut index = 0;
        self.items.retain(|entry| {
            let keep = index < keep_len || entry.origin == QueueOrigin::Manual;
            index += 1;
            keep
        });
        self.current_index = current_id.and_then(|id| self.items.iter().position(|e| e.id == id));
    }
}

#[derive(Clone)]
pub struct RadioQueue {
    inner: Arc<Mutex<QueueInner>>,
}

impl RadioQueue {
    pub fn new(default_depth: u8) -> Self {
        Self {
            inner: Arc::new(Mutex::new(QueueInner {
                session_id: 0,
                mode: RadioMode::ForYou,
                discovery_depth: default_depth.min(100),
                items: Vec::new(),
                current_index: None,
                revision: 0,
                exclusions: BTreeSet::new(),
                pending_candidates: VecDeque::new(),
                cancel_token: Arc::new(AtomicBool::new(false)),
                regenerating: false,
                status_message: None,
                generation_counter: 0,
            })),
        }
    }

    /** Returns entries, cursor and exclusions from one lock acquisition. */
    pub fn state(&self) -> QueueState {
        self.inner.lock().expect("radio queue lock").state()
    }

    /** Mutations require the revision observed by the caller and return the new state. */
    pub fn insert(
        &self,
        expected: u64,
        index: usize,
        item: RadioTrackItem,
        origin: QueueOrigin,
    ) -> Result<QueueState, QueueError> {
        let mut guard = self.inner.lock().expect("radio queue lock");
        guard.check_revision(expected)?;
        if index > guard.items.len() {
            return Err(QueueError::IndexOutOfBounds);
        }
        guard.items.insert(index, QueueEntry::new(item, origin));
        if let Some(current) = guard.current_index {
            if index <= current {
                guard.current_index = Some(current + 1);
            }
        }
        guard.changed();
        Ok(guard.state())
    }

    /** `index` is the destination in the final list, in 0..len. */
    pub fn move_entry(
        &self,
        expected: u64,
        id: &str,
        index: usize,
    ) -> Result<QueueState, QueueError> {
        let mut guard = self.inner.lock().expect("radio queue lock");
        guard.check_revision(expected)?;
        let from = guard
            .items
            .iter()
            .position(|entry| entry.id == id)
            .ok_or(QueueError::EntryNotFound)?;
        if index >= guard.items.len() {
            return Err(QueueError::IndexOutOfBounds);
        }
        if from != index {
            let current_id = guard.current_index.map(|i| guard.items[i].id.clone());
            let entry = guard.items.remove(from);
            guard.items.insert(index, entry);
            guard.current_index =
                current_id.and_then(|id| guard.items.iter().position(|entry| entry.id == id));
            guard.changed();
        }
        Ok(guard.state())
    }

    pub fn remove_entry(&self, expected: u64, id: &str) -> Result<QueueState, QueueError> {
        let mut guard = self.inner.lock().expect("radio queue lock");
        guard.check_revision(expected)?;
        let pos = guard
            .items
            .iter()
            .position(|entry| entry.id == id)
            .ok_or(QueueError::EntryNotFound)?;
        guard.remove(pos);
        guard.changed();
        Ok(guard.state())
    }

    pub fn select_entry(&self, expected: u64, id: &str) -> Result<QueueState, QueueError> {
        let mut guard = self.inner.lock().expect("radio queue lock");
        guard.check_revision(expected)?;
        let index = guard
            .items
            .iter()
            .position(|entry| entry.id == id)
            .ok_or(QueueError::EntryNotFound)?;
        if guard.current_index != Some(index) {
            guard.current_index = Some(index);
            guard.changed();
        }
        Ok(guard.state())
    }

    /** Exclusions are canonical keys; they prevent future automatic insertions only. */
    pub fn set_excluded(
        &self,
        expected: u64,
        canonical_key: String,
        excluded: bool,
    ) -> Result<QueueState, QueueError> {
        let mut guard = self.inner.lock().expect("radio queue lock");
        guard.check_revision(expected)?;
        let changed = if excluded {
            guard.exclusions.insert(canonical_key)
        } else {
            guard.exclusions.remove(&canonical_key)
        };
        if changed {
            guard.changed();
        }
        Ok(guard.state())
    }

    /** Cancels any in-flight generation and starts a new radio session.
    Returns `(new_session_id, new_cancel_token)`. */
    pub fn begin_session(&self, mode: RadioMode, discovery_depth: u8) -> (u64, Arc<AtomicBool>) {
        let mut guard = self.inner.lock().expect("radio queue lock");
        guard.cancel_token.store(true, Ordering::Release);
        guard.session_id += 1;
        guard.mode = mode;
        guard.discovery_depth = discovery_depth.min(100);
        guard.retain_manual_and_played(false);
        guard.changed();
        guard.pending_candidates.clear();
        guard.regenerating = true;
        guard.status_message = None;
        guard.generation_counter += 1;
        let new_cancel = Arc::new(AtomicBool::new(false));
        guard.cancel_token = Arc::clone(&new_cancel);
        (guard.session_id, new_cancel)
    }

    pub fn cancel_current(&self) {
        let guard = self.inner.lock().expect("radio queue lock");
        guard.cancel_token.store(true, Ordering::Release);
    }

    pub fn set_discovery_depth(&self, depth: u8) -> (u64, RadioMode) {
        let mut guard = self.inner.lock().expect("radio queue lock");
        guard.discovery_depth = depth.min(100);
        (guard.session_id, guard.mode.clone())
    }

    pub fn finish_initial_load(
        &self,
        session_id: u64,
        items: Vec<RadioTrackItem>,
        remaining_candidates: Vec<RankedCandidate>,
        status_message: Option<String>,
    ) -> bool {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if guard.session_id != session_id {
            return false;
        }
        guard.retain_manual_and_played(false);
        for item in items {
            if !guard.exclusions.contains(&item.canonical_key)
                && !guard
                    .items
                    .iter()
                    .any(|entry| entry.item.canonical_key == item.canonical_key)
            {
                guard.items.push(QueueEntry::new(item, QueueOrigin::Dive));
            }
        }
        if guard.current_index.is_none() && !guard.items.is_empty() {
            guard.current_index = Some(0);
        }
        guard.changed();
        guard.pending_candidates = VecDeque::from(remaining_candidates);
        guard.regenerating = false;
        guard.status_message = status_message;
        true
    }

    pub fn append_replenished(
        &self,
        session_id: u64,
        new_items: Vec<RadioTrackItem>,
        new_pending: Option<Vec<RankedCandidate>>,
        status_message: Option<String>,
    ) -> bool {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if guard.session_id != session_id {
            return false;
        }
        for item in new_items {
            if !guard.exclusions.contains(&item.canonical_key)
                && !guard
                    .items
                    .iter()
                    .any(|existing| existing.item.canonical_key == item.canonical_key)
            {
                guard.items.push(QueueEntry::new(item, QueueOrigin::Dive));
                guard.changed();
            }
        }
        if let Some(pending) = new_pending {
            guard.pending_candidates = VecDeque::from(pending);
        }
        guard.regenerating = false;
        if status_message.is_some() {
            guard.status_message = status_message;
        }
        true
    }

    pub fn set_regenerating(
        &self,
        session_id: u64,
        regenerating: bool,
        status_message: Option<String>,
    ) {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if guard.session_id == session_id {
            guard.regenerating = regenerating;
            if status_message.is_some() {
                guard.status_message = status_message;
            }
        }
    }

    pub fn set_current_index(&self, index: usize) -> Option<RadioTrackItem> {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if index < guard.items.len() {
            if guard.current_index != Some(index) {
                guard.current_index = Some(index);
                guard.changed();
            }
            Some(guard.items[index].item.clone())
        } else {
            None
        }
    }

    pub fn remove_by_track_id(&self, track_id: &str) -> bool {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if let Some(pos) = guard.items.iter().position(|i| i.item.track.id == track_id) {
            guard.remove(pos);
            guard.changed();
            return true;
        }
        false
    }

    pub fn drop_unplayed_tail(&self, session_id: u64) {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if guard.session_id != session_id {
            return;
        }
        let old_len = guard.items.len();
        guard.retain_manual_and_played(true);
        if guard.items.len() != old_len {
            guard.changed();
        }
        guard.pending_candidates.clear();
    }

    pub fn pop_pending_candidates(
        &self,
        session_id: u64,
        count: usize,
    ) -> Option<Vec<RankedCandidate>> {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if guard.session_id != session_id {
            return None;
        }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            if let Some(c) = guard.pending_candidates.pop_front() {
                out.push(c);
            } else {
                break;
            }
        }
        Some(out)
    }

    pub fn needs_replenishment(
        &self,
        threshold: usize,
    ) -> Option<(u64, RadioMode, u8, Arc<AtomicBool>, usize, u64)> {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if guard.regenerating || guard.session_id == 0 {
            return None;
        }
        let remaining = match guard.current_index {
            Some(idx) => guard.items.len().saturating_sub(idx + 1),
            None => guard.items.len(),
        };
        if remaining <= threshold {
            guard.regenerating = true;
            guard.generation_counter += 1;
            Some((
                guard.session_id,
                guard.mode.clone(),
                guard.discovery_depth,
                Arc::clone(&guard.cancel_token),
                guard.pending_candidates.len(),
                guard.generation_counter,
            ))
        } else {
            None
        }
    }

    pub fn snapshot(&self, has_optional_token: bool) -> RadioQueueSnapshot {
        let guard = self.inner.lock().expect("radio queue lock");
        RadioQueueSnapshot {
            session_id: guard.session_id,
            mode: guard.mode.clone(),
            discovery_depth: guard.discovery_depth,
            items: guard.items.iter().map(|entry| entry.item.clone()).collect(),
            current_index: guard.current_index,
            has_optional_token,
            status_message: guard.status_message.clone(),
            regenerating: guard.regenerating,
        }
    }

    /** Synchronizes future unplayed items from `DiveController` into the existing
    playback queue without interrupting the currently playing track. */
    pub fn sync_dive_items(&self, dive_items: Vec<RadioTrackItem>) {
        let mut guard = self.inner.lock().expect("radio queue lock");
        let current_id = guard.current_index.map(|i| guard.items[i].id.clone());
        let keep_len = guard.current_index.map(|i| i + 1).unwrap_or(0);
        let old = std::mem::take(&mut guard.items);
        let mut future_dive = Vec::new();
        for (index, entry) in old.into_iter().enumerate() {
            if index < keep_len || entry.origin == QueueOrigin::Manual {
                guard.items.push(entry);
            } else {
                future_dive.push(entry);
            }
        }
        for item in dive_items {
            if !guard.exclusions.contains(&item.canonical_key)
                && !guard
                    .items
                    .iter()
                    .any(|e| e.item.canonical_key == item.canonical_key)
            {
                let entry = if let Some(index) = future_dive
                    .iter()
                    .position(|e| e.item.canonical_key == item.canonical_key)
                {
                    let mut entry = future_dive.remove(index);
                    entry.item = item;
                    entry
                } else {
                    QueueEntry::new(item, QueueOrigin::Dive)
                };
                guard.items.push(entry);
            }
        }
        guard.current_index = current_id.and_then(|id| guard.items.iter().position(|e| e.id == id));
        if guard.current_index.is_none() && !guard.items.is_empty() {
            guard.current_index = Some(0);
        }
        guard.regenerating = false;
        guard.changed();
    }

    /** Removes future unplayed Dive items when Dive is disabled. */
    pub fn clear_future_dive_items(&self) {
        let mut guard = self.inner.lock().expect("radio queue lock");
        let old_len = guard.items.len();
        guard.retain_manual_and_played(true);
        if guard.items.len() != old_len {
            guard.changed();
        }
        guard.pending_candidates.clear();
        guard.regenerating = false;
    }
}
