//! Listening Intelligence Engine.
//!
//! Models user taste across three independent timescales (Long-term, Short-term,
//! Session), per-artist intelligence, genre hierarchy, and cold-start stages.
//! Zero network calls in the update loop.

pub mod artist;
pub mod cold_start;
pub mod feedback;
pub mod genre;
pub mod persistence;
pub mod timescale;
pub mod volume_feedback;

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::recommendations::config::RecommendationEngineConfig;
use crate::recommendations::error::RecommendationError;
use crate::recommendations::intelligence::artist::ArtistIntelligenceStore;
use crate::recommendations::intelligence::cold_start::{
    classify_cold_start_stage, ColdStartStage, YandexFavoritesSeed,
};
use crate::recommendations::intelligence::feedback::FeedbackEngineV2;
use crate::recommendations::intelligence::genre::{extract_track_genres, GenreProfileSnapshot};
use crate::recommendations::intelligence::persistence::{
    ProfilePersistence, UserTasteSnapshot, PROFILE_MODEL_VERSION,
};
use crate::recommendations::intelligence::timescale::MultiTimescaleProfile;
use crate::recommendations::listening::{
    EventAcceptResult, ListeningEventKind, ListeningEventPipeline, RichListeningEvent,
};

const JOURNAL_MAX_EVENTS: usize = 256;
const JOURNAL_MAX_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LikeRecord {
    pub weight: f64,
    pub timestamp: i64,
    pub artist_shares: Vec<(String, f64)>,
    pub genres: Vec<String>,
}

pub struct ListeningIntelligenceEngine {
    config: RecommendationEngineConfig,
    pipeline: ListeningEventPipeline,
    feedback: FeedbackEngineV2,
    timescales: MultiTimescaleProfile,
    artists: ArtistIntelligenceStore,
    explicit_dislikes: HashSet<String>,
    liked_tracks: HashMap<String, LikeRecord>,
    track_repeat_counts: HashMap<String, u32>,
    untagged_events: u64,
    total_meaningful_events: u64,
    favorites_seed: Option<YandexFavoritesSeed>,
    events: Vec<RichListeningEvent>,
    journal_sizes: Option<(usize, VecDeque<usize>)>,
    journal_complete: bool,
    seen_events: HashSet<String>,
    persistence_enabled: bool,
}

impl ListeningIntelligenceEngine {
    pub fn new(config: RecommendationEngineConfig) -> Self {
        let pipeline = ListeningEventPipeline::new(config.profile_timescales.session_gap_secs);
        let feedback = FeedbackEngineV2::new(config.feedback_v2.clone());
        let timescales = MultiTimescaleProfile::new(config.profile_timescales.clone());
        Self {
            config,
            pipeline,
            feedback,
            timescales,
            artists: ArtistIntelligenceStore::default(),
            explicit_dislikes: HashSet::new(),
            liked_tracks: HashMap::new(),
            track_repeat_counts: HashMap::new(),
            untagged_events: 0,
            total_meaningful_events: 0,
            favorites_seed: None,
            events: Vec::new(),
            journal_sizes: Some((2, VecDeque::new())),
            journal_complete: true,
            seen_events: HashSet::new(),
            persistence_enabled: true,
        }
    }

    pub fn from_snapshot(config: RecommendationEngineConfig, snap: UserTasteSnapshot) -> Self {
        let mut pipeline = ListeningEventPipeline::new(config.profile_timescales.session_gap_secs);
        let mut events = snap.events.unwrap_or_default();
        let mut journal_complete = snap.journal_complete;
        Self::trim_journal(&mut events, &mut journal_complete);
        let journal_sizes = Self::journal_sizes(&events);
        let mut seen_events = HashSet::new();
        for event in &events {
            seen_events.insert(Self::dedup_key(event));
            if !event.event_id.is_empty() {
                seen_events.insert(format!("event:{}", event.event_id));
            }
            let mut event = event.clone();
            pipeline.ingest(&mut event);
        }
        let feedback = FeedbackEngineV2::new(config.feedback_v2.clone());
        Self {
            config,
            pipeline,
            feedback,
            timescales: snap.timescales,
            artists: snap.artists,
            explicit_dislikes: snap.explicit_dislikes,
            liked_tracks: snap.liked_tracks,
            track_repeat_counts: snap.track_repeat_counts,
            untagged_events: snap.untagged_events,
            total_meaningful_events: snap.total_meaningful_events,
            favorites_seed: snap.favorites_seed,
            events,
            journal_sizes,
            journal_complete,
            seen_events,
            persistence_enabled: true,
        }
    }

    /** Creates an in-memory-only instance after a failed load, preserving the stored snapshot. */
    pub fn new_without_persistence(config: RecommendationEngineConfig) -> Self {
        let mut engine = Self::new(config);
        engine.persistence_enabled = false;
        engine
    }

    fn dedup_key(event: &RichListeningEvent) -> String {
        let is_playback_event = matches!(
            event.kind,
            ListeningEventKind::PlaybackStart
                | ListeningEventKind::PlaybackEnd
                | ListeningEventKind::Skip
                | ListeningEventKind::Replay
        );
        if let Some(pid) = event.playback_id.as_ref().filter(|_| is_playback_event) {
            let slot = match event.kind {
                ListeningEventKind::PlaybackEnd | ListeningEventKind::Skip => {
                    "completion".to_string()
                }
                kind => format!("{kind:?}"),
            };
            format!("pb:{pid}:{slot}")
        } else if matches!(
            event.kind,
            ListeningEventKind::PlaybackEnd | ListeningEventKind::Skip
        ) {
            format!("sig:{}:{}", event.track.id.0, event.started_at)
        } else {
            format!("evt:{}", event.event_id)
        }
    }

    fn trim_journal(events: &mut Vec<RichListeningEvent>, complete: &mut bool) -> bool {
        let mut changed = false;
        while !events.is_empty()
            && (events.len() > JOURNAL_MAX_EVENTS
                || serde_json::to_vec(&events).map_or(true, |v| v.len() > JOURNAL_MAX_BYTES))
        {
            events.remove(0);
            *complete = false;
            changed = true;
        }
        changed
    }

    fn journal_sizes(events: &[RichListeningEvent]) -> Option<(usize, VecDeque<usize>)> {
        // Account for the enclosing JSON array brackets.
        let mut bytes = 2usize;
        let mut sizes = VecDeque::with_capacity(events.len());
        for event in events {
            let size = serde_json::to_vec(event).ok()?.len();
            bytes = bytes
                .checked_add(size)?
                .checked_add(usize::from(!sizes.is_empty()))?;
            sizes.push_back(size);
        }
        Some((bytes, sizes))
    }

    fn append_journal(&mut self, event: RichListeningEvent) -> bool {
        let size = serde_json::to_vec(&event).ok().map(|bytes| bytes.len());
        let previous_len = self.events.len();
        self.events.push(event);
        if let (Some((bytes, sizes)), Some(size)) = (&mut self.journal_sizes, size) {
            if let Some(total) = bytes
                .checked_add(size)
                .and_then(|total| total.checked_add(usize::from(previous_len != 0)))
            {
                *bytes = total;
                sizes.push_back(size);
                let mut changed = false;
                while !self.events.is_empty()
                    && (self.events.len() > JOURNAL_MAX_EVENTS || *bytes > JOURNAL_MAX_BYTES)
                {
                    self.events.remove(0);
                    *bytes -= sizes.pop_front().expect("journal size invariant")
                        + usize::from(!self.events.is_empty());
                    self.journal_complete = false;
                    changed = true;
                }
                return changed;
            }
        }
        // Preserve the original trimming behavior on serialization/accounting errors.
        let changed = Self::trim_journal(&mut self.events, &mut self.journal_complete);
        self.journal_sizes = Self::journal_sizes(&self.events);
        changed
    }

    fn refresh_seen_events(&mut self) {
        self.seen_events.clear();
        for event in &self.events {
            self.seen_events.insert(Self::dedup_key(event));
            if !event.event_id.is_empty() {
                self.seen_events.insert(format!("event:{}", event.event_id));
            }
        }
    }

    pub fn rebuild_from_events(
        config: RecommendationEngineConfig,
        events: Vec<RichListeningEvent>,
        now: i64,
    ) -> Self {
        let mut engine = Self::new(config);
        for event in events {
            engine.ingest_event(event, now);
        }
        engine.recalculate_decay(now);
        engine
    }

    /** Incrementally processes one listening/feedback event with deduplication.
    Never performs network I/O. */
    pub fn ingest_event(&mut self, mut event: RichListeningEvent, now: i64) -> EventAcceptResult {
        let key = Self::dedup_key(&event);
        let event_key = (!event.event_id.is_empty()).then(|| format!("event:{}", event.event_id));
        if self.seen_events.contains(&key)
            || event_key
                .as_ref()
                .is_some_and(|key| self.seen_events.contains(key))
        {
            return EventAcceptResult::DuplicateIgnored;
        }
        let accept = self.pipeline.ingest(&mut event);
        let session_id = match &accept {
            EventAcceptResult::Accepted { session_id, .. } => session_id.clone(),
            _ => return accept,
        };
        self.seen_events.insert(key);
        if let Some(key) = event_key {
            self.seen_events.insert(key);
        }
        if self.append_journal(event.clone()) {
            self.refresh_seen_events();
        }

        let repeat_count = if !(matches!(event.kind, ListeningEventKind::Replay)
            && event.actual_listened_ms == 0)
            && matches!(
                event.kind,
                ListeningEventKind::PlaybackEnd
                    | ListeningEventKind::Replay
                    | ListeningEventKind::Skip
            ) {
            let c = self
                .track_repeat_counts
                .entry(event.track.canonical_key.clone())
                .or_insert(0);
            *c += 1;
            *c
        } else {
            *self
                .track_repeat_counts
                .get(&event.track.canonical_key)
                .unwrap_or(&1)
        };

        let signal = self.feedback.evaluate(&event, repeat_count);
        if let Some(ref sig) = signal {
            if matches!(event.kind, ListeningEventKind::Unlike) {
                if let Some(prev_like) = self.liked_tracks.remove(&event.track.canonical_key) {
                    let age = (sig.timestamp - prev_like.timestamp).max(0) as f64;
                    let lt_hl = self.timescales.long_term_half_life_secs();
                    let st_hl = self.timescales.short_term_half_life_secs();
                    let lt_win = Some(self.timescales.long_term_window_secs());
                    let st_win = Some(self.timescales.short_term_window_secs());

                    let lt_cancel = if lt_hl > 0.0 {
                        -(prev_like.weight * 0.5_f64.powf(age / lt_hl))
                    } else {
                        -prev_like.weight
                    };
                    let st_cancel = if st_hl > 0.0 {
                        -(prev_like.weight * 0.5_f64.powf(age / st_hl))
                    } else {
                        -prev_like.weight
                    };

                    if let Some(sc) = self
                        .timescales
                        .long_term
                        .tracks
                        .get_mut(&event.track.canonical_key)
                    {
                        sc.apply(lt_cancel, sig.timestamp, lt_hl, lt_win);
                    }
                    if let Some(sc) = self
                        .timescales
                        .short_term
                        .tracks
                        .get_mut(&event.track.canonical_key)
                    {
                        sc.apply(st_cancel, sig.timestamp, st_hl, st_win);
                    }
                    for (artist_id, share) in &prev_like.artist_shares {
                        if let Some(sc) = self.timescales.long_term.artists.get_mut(artist_id) {
                            sc.apply(lt_cancel * share, sig.timestamp, lt_hl, lt_win);
                        }
                        if let Some(sc) = self.timescales.short_term.artists.get_mut(artist_id) {
                            sc.apply(st_cancel * share, sig.timestamp, st_hl, st_win);
                        }
                    }
                    if !prev_like.genres.is_empty() {
                        let g_share = 1.0 / prev_like.genres.len() as f64;
                        for g in &prev_like.genres {
                            if let Some(sc) = self.timescales.long_term.genres.get_mut(g) {
                                sc.apply(lt_cancel * g_share, sig.timestamp, lt_hl, lt_win);
                            }
                            if let Some(sc) = self.timescales.short_term.genres.get_mut(g) {
                                sc.apply(st_cancel * g_share, sig.timestamp, st_hl, st_win);
                            }
                        }
                    }
                    self.timescales.session.interactions.retain(|it| {
                        !(it.track_key == event.track.canonical_key
                            && matches!(
                                it.signal_kind,
                                crate::recommendations::intelligence::feedback::FeedbackSignalKind::Like
                            ))
                    });
                    self.timescales.session.recompute_maps();
                }
            } else if matches!(event.kind, ListeningEventKind::Like)
                && self.liked_tracks.contains_key(&event.track.canonical_key)
            {
                // Already liked: do not double-boost.
            } else {
                self.total_meaningful_events += 1;
                if sig.is_explicit_dislike {
                    self.explicit_dislikes
                        .insert(event.track.canonical_key.clone());
                } else if matches!(event.kind, ListeningEventKind::Like) {
                    self.explicit_dislikes.remove(&event.track.canonical_key);
                }

                let artist_shares =
                    ArtistIntelligenceStore::artist_shares(event.effective_artists());
                let (direct_genres, _broad) = extract_track_genres(&event.track, &[]);
                if direct_genres.is_empty() {
                    self.untagged_events += 1;
                }

                if matches!(event.kind, ListeningEventKind::Like) {
                    self.liked_tracks.insert(
                        event.track.canonical_key.clone(),
                        LikeRecord {
                            weight: sig.effective_weight,
                            timestamp: sig.timestamp,
                            artist_shares: artist_shares.clone(),
                            genres: direct_genres.clone(),
                        },
                    );
                }

                self.timescales.apply_interaction(
                    &session_id,
                    &event.track.canonical_key,
                    &artist_shares,
                    &direct_genres,
                    sig.kind,
                    sig.effective_weight,
                    sig.timestamp,
                );
            }
        }

        self.artists.record_event(
            &event,
            signal.as_ref(),
            &self.timescales,
            self.config.profile_timescales.confidence_k,
            now,
        );

        accept
    }

    /** Applies genre evidence from asynchronous metadata enrichment without
    creating a listening event or touching track/artist affinity. */
    pub fn apply_genre_evidence(&mut self, genres: &[String], weight: f64, now: i64) {
        self.timescales.apply_genre_evidence(genres, weight, now);
    }

    pub fn recalculate_decay(&mut self, now: i64) {
        self.timescales.recalculate_decay(now);
        self.artists.refresh_affinities(&self.timescales, now);
    }

    pub fn set_favorites_seed(&mut self, seed: YandexFavoritesSeed) {
        self.favorites_seed = Some(seed);
    }

    pub fn cold_start_stage(&self) -> ColdStartStage {
        classify_cold_start_stage(self.total_meaningful_events, self.artists.artists.len())
    }

    pub fn timescales(&self) -> &MultiTimescaleProfile {
        &self.timescales
    }

    pub fn artists(&self) -> &ArtistIntelligenceStore {
        &self.artists
    }

    pub fn genre_snapshot(&self, now: i64) -> GenreProfileSnapshot {
        GenreProfileSnapshot::from_timescale(&self.timescales, self.untagged_events, now)
    }

    pub fn is_explicitly_disliked(&self, canonical_key: &str) -> bool {
        self.explicit_dislikes.contains(canonical_key)
    }

    pub fn snapshot(&self) -> UserTasteSnapshot {
        self.snapshot_with_journal(true)
    }

    /* Ranking and discovery do not use recovery journal entries. This snapshot
    is only for the in-memory simulation, never persistence or recovery. */
    pub(crate) fn simulation_snapshot(&self) -> UserTasteSnapshot {
        self.snapshot_with_journal(false)
    }

    fn snapshot_with_journal(&self, include_journal: bool) -> UserTasteSnapshot {
        UserTasteSnapshot {
            model_version: PROFILE_MODEL_VERSION,
            cold_start_stage: self.cold_start_stage(),
            timescales: self.timescales.clone(),
            artists: self.artists.clone(),
            explicit_dislikes: self.explicit_dislikes.clone(),
            track_repeat_counts: self.track_repeat_counts.clone(),
            untagged_events: self.untagged_events,
            total_meaningful_events: self.total_meaningful_events,
            favorites_seed: self.favorites_seed.clone(),
            liked_tracks: self.liked_tracks.clone(),
            events: include_journal.then(|| self.events.clone()),
            journal_complete: self.journal_complete,
            journal_count: Some(self.events.len()),
        }
    }

    pub fn save_to_db(&self, db: &Database) -> Result<(), RecommendationError> {
        if !self.persistence_enabled {
            return Err(RecommendationError::Storage(
                "snapshot persistence disabled after load failure".into(),
            ));
        }
        ProfilePersistence::save_snapshot(db, &self.snapshot())
    }

    pub(crate) fn persistence_enabled(&self) -> bool {
        self.persistence_enabled
    }

    /** Ingest a complete caller-supplied event and persist the resulting snapshot.
    On a save error the in-memory event remains accepted; retry `save_to_db`. */
    pub fn ingest_event_and_save(
        &mut self,
        db: &Database,
        event: RichListeningEvent,
        now: i64,
    ) -> Result<EventAcceptResult, RecommendationError> {
        let result = self.ingest_event(event, now);
        if matches!(result, EventAcceptResult::Accepted { .. }) {
            self.save_to_db(db)?;
        }
        Ok(result)
    }

    pub fn load_or_rebuild(
        db: &Database,
        config: RecommendationEngineConfig,
        now: i64,
    ) -> Result<Self, RecommendationError> {
        match ProfilePersistence::load_snapshot(db) {
            Ok(Some(mut snap)) => {
                if let Some(events) = &mut snap.events {
                    ProfilePersistence::recover_event_metadata(db, events)?;
                }
                let mut engine = Self::from_snapshot(config, snap);
                engine.recalculate_decay(now);
                return Ok(engine);
            }
            Err(error) => {
                if let Some((mut events, favorites)) =
                    ProfilePersistence::load_recovery_journal(db)?
                {
                    ProfilePersistence::recover_event_metadata(db, &mut events)?;
                    let mut engine = Self::rebuild_from_events(config, events, now);
                    engine.favorites_seed = favorites;
                    return Ok(engine);
                }
                return Err(error);
            }
            Ok(None) => {}
        }
        let mut events = ProfilePersistence::load_history_events(db, &config)?;
        ProfilePersistence::recover_event_metadata(db, &mut events)?;
        let mut engine = Self::rebuild_from_events(config, events, now);
        // Legacy history omits metadata and feedback; it is not a complete journal.
        engine.journal_complete = !ProfilePersistence::has_legacy_history(db)?;
        Ok(engine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
    use crate::recommendations::listening::{InterruptionReason, PlaybackOrigin};

    fn make_event(
        id: &str,
        track_idx: usize,
        kind: ListeningEventKind,
        ts: i64,
        ratio: f64,
    ) -> RichListeningEvent {
        let track = offline_catalog_tracks().remove(track_idx);
        let dur = track.duration_ms.unwrap_or(200_000);
        RichListeningEvent {
            playback_id: Some(format!("pb-{id}")),
            event_id: format!("evt-{id}"),
            kind,
            artists: track.artists.clone(),
            track,
            origin: PlaybackOrigin::ManualSearch,
            session_id: None,
            started_at: ts,
            ended_at: ts + 180,
            actual_listened_ms: (dur as f64 * ratio) as u64,
            duration_ms: dur,
            completion_ratio: ratio,
            interruption: InterruptionReason::None,
        }
    }

    fn cache_mapping(db: &Database, event: &RichListeningEvent, confidence: f64) {
        let reference = &event.track.external_refs[0];
        let track = crate::sources::Track {
            id: reference.external_id.clone(),
            title: event.track.title.clone(),
            artist: event.track.artists[0].name.clone(),
            duration_ms: event.duration_ms,
            release_year: None,
            thumbnail_url: None,
            avatar_url: None,
            artist_id: None,
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: vec![],
            tags: vec![],
            genre_source: None,
            genre_source_level: None,
            genre_confidence: None,
            recording_mbid: Some("recording-1".into()),
        };
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO provider_track_mappings (canonical_key, provider, status, provider_track_id, track_json, confidence, updated_at, expires_at, recording_mbid) VALUES (?1, ?2, 'matched', ?3, ?4, ?5, 0, ?6, 'recording-1')",
                rusqlite::params![event.track.canonical_key, reference.provider, reference.external_id, serde_json::to_string(&track).unwrap(), confidence, crate::db::now_epoch() + 3600],
            )?;
            Ok(())
        }).unwrap();
    }

    fn cache_genre(db: &Database, key: &str, confidence: f64) {
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO genre_cache (cache_key, artist, title, genres_json, tags_json, source, confidence, recording_mbid, fetched_at, expires_at) VALUES (?1, 'artist', 'title', '[\"techno\"]', '[]', 'musicbrainz', ?2, 'recording-1', 0, ?3)",
                rusqlite::params![key, confidence, crate::db::now_epoch() + 3600],
            )?;
            Ok(())
        }).unwrap();
    }

    #[test]
    fn load_recovers_journal_metadata_without_replaying_or_overwriting_history() {
        let db = Database::open_in_memory().unwrap();
        let config = RecommendationEngineConfig::default();
        let mut event = make_event(
            "metadata",
            0,
            ListeningEventKind::PlaybackEnd,
            1_000_000,
            0.95,
        );
        event.track.genres.clear();
        let mut engine = ListeningIntelligenceEngine::new(config.clone());
        engine.ingest_event(event.clone(), 1_000_180);
        engine.save_to_db(&db).unwrap();
        let before = db
            .get_setting("listening_intelligence_snapshot_v1")
            .unwrap()
            .unwrap();
        cache_mapping(&db, &event, 0.95);
        cache_genre(&db, "one", 0.95);
        let mut loaded =
            ListeningIntelligenceEngine::load_or_rebuild(&db, config, 1_000_180).unwrap();
        let snapshot = loaded.snapshot();
        assert_eq!(
            snapshot.events.as_ref().unwrap()[0].track.genres,
            vec!["techno"]
        );
        assert_eq!(snapshot.total_meaningful_events, 1);
        assert_eq!(snapshot.untagged_events, 1);
        assert!(snapshot.timescales.long_term.genres.is_empty());
        assert_eq!(
            loaded.ingest_event(event, 1_000_180),
            EventAcceptResult::DuplicateIgnored
        );
        assert_eq!(
            db.get_setting("listening_intelligence_snapshot_v1")
                .unwrap()
                .unwrap(),
            before
        );
    }

    #[test]
    fn recovery_rejects_weak_and_ambiguous_cache_entries() {
        let db = Database::open_in_memory().unwrap();
        let mut event = make_event("weak", 0, ListeningEventKind::PlaybackEnd, 1_000_000, 0.95);
        event.track.genres.clear();
        cache_mapping(&db, &event, 0.5);
        cache_genre(&db, "one", 0.95);
        let mut events = vec![event.clone()];
        ProfilePersistence::recover_event_metadata(&db, &mut events).unwrap();
        assert!(events[0].track.genres.is_empty());
        db.with_conn(|conn| {
            conn.execute("UPDATE provider_track_mappings SET confidence = 0.95", [])?;
            Ok(())
        })
        .unwrap();
        cache_genre(&db, "two", 0.95);
        ProfilePersistence::recover_event_metadata(&db, &mut events).unwrap();
        assert!(events[0].track.genres.is_empty());
        events[0].track.external_refs.clear();
        db.with_conn(|conn| {
            conn.execute("DELETE FROM genre_cache WHERE cache_key = 'two'", [])?;
            Ok(())
        })
        .unwrap();
        ProfilePersistence::recover_event_metadata(&db, &mut events).unwrap();
        assert!(events[0].track.genres.is_empty());
    }

    #[test]
    fn splits_multi_artist_weight_without_doubling_and_persists_roundtrip() {
        let db = Database::open_in_memory().unwrap();
        let mut engine = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
        // Track index 4 is "Burial, Four Tet - Moth" (2 artists)
        let ev = make_event(
            "multi-1",
            4,
            ListeningEventKind::PlaybackEnd,
            1_000_000,
            0.95,
        );
        engine.ingest_event(ev, 1_000_180);

        let a_sum: f64 = engine
            .artists()
            .artists
            .values()
            .map(|a| a.long_term_affinity)
            .sum();
        // Listen90 = +1.5 total across both artists (0.75 each), never 3.0!
        assert!(
            (a_sum - 1.5).abs() < 0.05,
            "expected ~1.5 total, got {a_sum}"
        );

        engine.save_to_db(&db).unwrap();
        let reloaded = ListeningIntelligenceEngine::load_or_rebuild(
            &db,
            RecommendationEngineConfig::default(),
            1_000_180,
        )
        .unwrap();
        assert_eq!(reloaded.artists().artists.len(), 2);
        assert_eq!(
            reloaded.cold_start_stage(),
            ColdStartStage::LowConfidenceProfile
        );
    }

    #[test]
    fn manual_selection_updates_session_profile() {
        let mut engine = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
        let event = make_event(
            "manual",
            0,
            ListeningEventKind::ManualSelect,
            1_000_000,
            0.0,
        );
        let artist = event.artists[0].id.0.clone();
        assert!(matches!(
            engine.ingest_event(event, 1_000_180),
            EventAcceptResult::Accepted { .. }
        ));
        assert!(engine
            .snapshot()
            .timescales
            .session
            .artists
            .contains_key(&artist));
    }

    #[test]
    fn handles_tracks_without_genre_metadata_and_single_skip_gracefully() {
        let mut engine = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
        // Track index 12 has empty genres
        let ev1 = make_event(
            "no-genre",
            12,
            ListeningEventKind::PlaybackEnd,
            1_000_000,
            0.95,
        );
        engine.ingest_event(ev1, 1_000_180);
        assert_eq!(engine.untagged_events, 1);
        assert_eq!(engine.artists().artists.len(), 1);

        // Single skip on another artist must NOT mark artist as disliked
        let skip = make_event("skip-1", 0, ListeningEventKind::Skip, 1_000_500, 0.05);
        let artist_id = skip.track.artists[0].id.0.clone();
        engine.ingest_event(skip, 1_000_505);
        let a = engine.artists().artists.get(&artist_id).unwrap();
        assert!(!a.is_disliked());
    }

    #[test]
    fn journal_recovers_missing_aggregates_and_deduplicates_after_restart() {
        let db = Database::open_in_memory().unwrap();
        let config = RecommendationEngineConfig::default();
        let mut engine = ListeningIntelligenceEngine::new(config.clone());
        let event = make_event(
            "recovery",
            4,
            ListeningEventKind::PlaybackEnd,
            1_000_000,
            0.95,
        );
        engine
            .ingest_event_and_save(&db, event.clone(), 1_000_180)
            .unwrap();
        let raw = db
            .get_setting("listening_intelligence_snapshot_v1")
            .unwrap()
            .unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        value.as_object_mut().unwrap().remove("artists");
        db.set_setting("listening_intelligence_snapshot_v1", &value.to_string())
            .unwrap();
        let mut recovered =
            ListeningIntelligenceEngine::load_or_rebuild(&db, config, 1_000_180).unwrap();
        assert_eq!(recovered.artists().artists.len(), 2);
        assert_eq!(
            recovered.ingest_event(event, 1_000_180),
            EventAcceptResult::DuplicateIgnored
        );
        assert!(recovered
            .artists()
            .artists
            .values()
            .all(|artist| artist.play_count == 1));
    }

    #[test]
    fn bounded_journal_keeps_aggregates_and_recent_dedup_after_restart() {
        let db = Database::open_in_memory().unwrap();
        let config = RecommendationEngineConfig::default();
        let mut engine = ListeningIntelligenceEngine::new(config.clone());
        for i in 0..=JOURNAL_MAX_EVENTS {
            let event = make_event(
                &format!("bounded-{i}"),
                0,
                ListeningEventKind::PlaybackEnd,
                1_000_000 + i as i64 * 200,
                0.95,
            );
            engine.ingest_event(event, 1_100_000);
        }
        let snapshot = engine.snapshot();
        assert!(!snapshot.journal_complete);
        assert!(snapshot.events.as_ref().unwrap().len() <= JOURNAL_MAX_EVENTS);
        assert_eq!(
            snapshot.artists.artists.values().next().unwrap().play_count,
            257
        );
        engine.save_to_db(&db).unwrap();
        let mut loaded =
            ListeningIntelligenceEngine::load_or_rebuild(&db, config, 1_100_000).unwrap();
        let recent = make_event(
            "bounded-256",
            0,
            ListeningEventKind::PlaybackEnd,
            1_000_000 + 256 * 200,
            0.95,
        );
        assert_eq!(
            loaded.ingest_event(recent, 1_100_000),
            EventAcceptResult::DuplicateIgnored
        );
        assert_eq!(
            loaded.artists().artists.values().next().unwrap().play_count,
            257
        );
    }

    #[test]
    fn incremental_journal_matches_full_serialization_at_boundaries() {
        let config = RecommendationEngineConfig::default();
        let mut engine = ListeningIntelligenceEngine::new(config.clone());
        let mut reference = Vec::new();
        let mut complete = true;
        let mut append = |engine: &mut ListeningIntelligenceEngine, event: RichListeningEvent| {
            reference.push(event.clone());
            let expected_changed =
                ListeningIntelligenceEngine::trim_journal(&mut reference, &mut complete);
            assert_eq!(engine.append_journal(event), expected_changed);
            assert_eq!(engine.journal_complete, complete);
            assert_eq!(
                serde_json::to_vec(&engine.events).unwrap(),
                serde_json::to_vec(&reference).unwrap()
            );
            assert_eq!(
                engine.journal_sizes.as_ref().unwrap().0,
                serde_json::to_vec(&reference).unwrap().len()
            );
        };

        for i in 0..JOURNAL_MAX_EVENTS + 10 {
            let mut event = make_event(
                &format!("count-{i}"),
                0,
                ListeningEventKind::PlaybackEnd,
                i as i64,
                0.95,
            );
            event.track.title = "quote\" slash\\ newline\n \u{00e9}".into();
            append(&mut engine, event);
        }
        engine = ListeningIntelligenceEngine::from_snapshot(config, engine.snapshot());
        assert_eq!(
            engine.journal_sizes.as_ref().unwrap().0,
            serde_json::to_vec(&engine.events).unwrap().len()
        );
        append(
            &mut engine,
            make_event("restored", 0, ListeningEventKind::PlaybackEnd, 999, 0.95),
        );
        // Exercise the full-serialization fallback.
        engine.journal_sizes = None;
        append(
            &mut engine,
            make_event("fallback", 0, ListeningEventKind::PlaybackEnd, 1000, 0.95),
        );

        /* A single event whose JSON array is exactly at the byte limit must survive;
        one additional byte must remove it. */
        for extra in [0, 1] {
            let mut engine =
                ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
            let mut event =
                make_event("byte-boundary", 0, ListeningEventKind::PlaybackEnd, 0, 0.95);
            event.track.title.clear();
            let base = serde_json::to_vec(&vec![&event]).unwrap().len();
            event.track.title = "x".repeat(JOURNAL_MAX_BYTES - base + extra);
            assert_eq!(
                serde_json::to_vec(&vec![&event]).unwrap().len(),
                JOURNAL_MAX_BYTES + extra
            );
            let mut snapshot = engine.snapshot();
            snapshot.events = Some(vec![event.clone()]);
            let restored = ListeningIntelligenceEngine::from_snapshot(
                RecommendationEngineConfig::default(),
                snapshot,
            );
            let mut reference = vec![event.clone()];
            let mut complete = true;
            let expected = ListeningIntelligenceEngine::trim_journal(&mut reference, &mut complete);
            assert_eq!(
                serde_json::to_vec(&restored.events).unwrap(),
                serde_json::to_vec(&reference).unwrap()
            );
            assert_eq!(restored.journal_complete, complete);
            assert_eq!(
                restored.journal_sizes.as_ref().unwrap().0,
                serde_json::to_vec(&reference).unwrap().len()
            );
            assert_eq!(engine.append_journal(event), expected);
            assert_eq!(
                serde_json::to_vec(&engine.events).unwrap(),
                serde_json::to_vec(&reference).unwrap()
            );
            assert_eq!(engine.journal_complete, complete);
            assert_eq!(
                engine.journal_sizes.as_ref().unwrap().0,
                serde_json::to_vec(&reference).unwrap().len()
            );
        }
    }

    #[test]
    fn incremental_journal_repeated_byte_trims_match_restored_legacy_journal() {
        let config = RecommendationEngineConfig::default();
        let make_large = |i: usize| {
            let mut event = make_event(
                &format!("large-{i}"),
                0,
                ListeningEventKind::PlaybackEnd,
                i as i64,
                0.95,
            );
            event.track.title = format!("{}\\\"\n{}", "\u{00e9}\u{1f3b5}".repeat(55_000), i);
            event
        };
        let mut reference: Vec<_> = (0..5).map(make_large).collect();
        let mut complete = true;
        let mut snapshot = ListeningIntelligenceEngine::new(config.clone()).snapshot();
        snapshot.events = Some(reference.clone());
        ListeningIntelligenceEngine::trim_journal(&mut reference, &mut complete);
        let mut engine = ListeningIntelligenceEngine::from_snapshot(config, snapshot);
        for i in 5..12 {
            let expected_bytes = serde_json::to_vec(&reference).unwrap();
            assert_eq!(serde_json::to_vec(&engine.events).unwrap(), expected_bytes);
            assert_eq!(
                engine.journal_sizes.as_ref().unwrap().0,
                expected_bytes.len()
            );
            assert_eq!(engine.journal_complete, complete);
            let event = make_large(i);
            reference.push(event.clone());
            let changed = ListeningIntelligenceEngine::trim_journal(&mut reference, &mut complete);
            assert!(changed, "each append must exercise byte-limit trimming");
            assert_eq!(engine.append_journal(event), changed);
        }
        let expected_bytes = serde_json::to_vec(&reference).unwrap();
        assert_eq!(serde_json::to_vec(&engine.events).unwrap(), expected_bytes);
        assert_eq!(
            engine.journal_sizes.as_ref().unwrap().0,
            expected_bytes.len()
        );
        assert_eq!(engine.journal_complete, complete);
    }

    #[test]
    fn incomplete_legacy_snapshot_is_not_rebuilt_or_overwritten() {
        let db = Database::open_in_memory().unwrap();
        let mut engine = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
        engine.journal_complete = false;
        engine.save_to_db(&db).unwrap();
        let raw = db
            .get_setting("listening_intelligence_snapshot_v1")
            .unwrap()
            .unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        value.as_object_mut().unwrap().remove("artists");
        let damaged = value.to_string();
        db.set_setting("listening_intelligence_snapshot_v1", &damaged)
            .unwrap();
        assert!(ListeningIntelligenceEngine::load_or_rebuild(
            &db,
            RecommendationEngineConfig::default(),
            0
        )
        .is_err());
        assert_eq!(
            db.get_setting("listening_intelligence_snapshot_v1")
                .unwrap()
                .unwrap(),
            damaged
        );
    }

    #[test]
    fn unlike_cancels_previous_like_without_creating_negative_preference() {
        let mut engine = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
        let like = make_event("l-1", 0, ListeningEventKind::Like, 1_000_000, 1.0);
        let artist_id = like.track.artists[0].id.0.clone();
        engine.ingest_event(like, 1_000_000);
        let after_like = engine
            .artists()
            .artists
            .get(&artist_id)
            .unwrap()
            .long_term_affinity;
        assert!((after_like - 5.0).abs() < 0.01);

        let unlike = make_event("ul-1", 0, ListeningEventKind::Unlike, 1_000_010, 1.0);
        engine.ingest_event(unlike, 1_000_010);
        let after_unlike = engine
            .artists()
            .artists
            .get(&artist_id)
            .unwrap()
            .long_term_affinity;
        assert!(
            after_unlike.abs() < 0.01,
            "expected ~0.0 after unlike, got {after_unlike}"
        );

        // Unlike without prior Like must NOT create negative preference
        let unlike_unliked = make_event("ul-2", 2, ListeningEventKind::Unlike, 1_000_020, 1.0);
        let a2_id = unlike_unliked.track.artists[0].id.0.clone();
        engine.ingest_event(unlike_unliked, 1_000_020);
        let a2_aff = engine
            .artists()
            .artists
            .get(&a2_id)
            .unwrap()
            .long_term_affinity;
        assert!(
            a2_aff >= 0.0,
            "unlike without like must not go negative: {a2_aff}"
        );
    }
}
