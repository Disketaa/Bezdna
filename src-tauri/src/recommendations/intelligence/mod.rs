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
#[path = "tests.rs"]
mod tests;
