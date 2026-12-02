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

use std::collections::{HashMap, HashSet};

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
        }
    }

    pub fn from_snapshot(config: RecommendationEngineConfig, snap: UserTasteSnapshot) -> Self {
        let pipeline = ListeningEventPipeline::new(config.profile_timescales.session_gap_secs);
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

    /// Incrementally processes one listening/feedback event with deduplication.
    /// Never performs network I/O.
    pub fn ingest_event(&mut self, mut event: RichListeningEvent, now: i64) -> EventAcceptResult {
        let accept = self.pipeline.ingest(&mut event);
        let session_id = match &accept {
            EventAcceptResult::Accepted { session_id, .. } => session_id.clone(),
            _ => return accept,
        };

        let repeat_count = if matches!(
            event.kind,
            ListeningEventKind::PlaybackEnd | ListeningEventKind::Replay | ListeningEventKind::Skip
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
        }
    }

    pub fn save_to_db(&self, db: &Database) -> Result<(), RecommendationError> {
        ProfilePersistence::save_snapshot(db, &self.snapshot())
    }

    pub fn load_or_rebuild(
        db: &Database,
        config: RecommendationEngineConfig,
        now: i64,
    ) -> Result<Self, RecommendationError> {
        if let Some(snap) = ProfilePersistence::load_snapshot(db)? {
            let mut engine = Self::from_snapshot(config, snap);
            engine.recalculate_decay(now);
            return Ok(engine);
        }
        let events = ProfilePersistence::load_history_events(db, &config)?;
        Ok(Self::rebuild_from_events(config, events, now))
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
