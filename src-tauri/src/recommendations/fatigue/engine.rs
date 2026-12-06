/*! Fatigue Engine: adjusts ranked relevance scores for track, artist,
recording, and exposure fatigue without altering user taste profiles. */

use std::collections::{HashSet, VecDeque};

use crate::db::Database;
use crate::recommendations::error::RecommendationError;
use crate::recommendations::fatigue::artist::ArtistFatigueStore;
use crate::recommendations::fatigue::config::FatigueConfig;
use crate::recommendations::fatigue::cooldown::CooldownStatus;
use crate::recommendations::fatigue::diagnostics::{
    FatigueAdjustedItem, FatigueBreakdown, FatigueDiagnostics, PoolReplenishStatus, RelaxationLevel,
};
use crate::recommendations::fatigue::exposure::{ExposureKind, ExposureTracker};
use crate::recommendations::fatigue::persistence::{
    FatiguePersistence, FatigueSnapshot, FATIGUE_MODEL_VERSION,
};
use crate::recommendations::fatigue::track::TrackFatigueStore;
use crate::recommendations::listening::{ListeningEventKind, RichListeningEvent};
use crate::recommendations::ranking::scoring::RankedPoolItem;

pub struct FatigueResult {
    pub items: Vec<FatigueAdjustedItem>,
    pub diagnostics: FatigueDiagnostics,
}

#[derive(Clone)]
pub struct FatigueEngine {
    config: FatigueConfig,
    tracks: TrackFatigueStore,
    artists: ArtistFatigueStore,
    exposure: ExposureTracker,
    seen_playbacks: HashSet<String>,
    seen_order: VecDeque<String>,
    persistence_enabled: bool,
}

impl FatigueEngine {
    pub fn new(config: FatigueConfig) -> Self {
        Self {
            config,
            tracks: TrackFatigueStore::default(),
            artists: ArtistFatigueStore::default(),
            exposure: ExposureTracker::default(),
            seen_playbacks: HashSet::new(),
            seen_order: VecDeque::new(),
            persistence_enabled: true,
        }
    }

    pub fn from_snapshot(config: FatigueConfig, snap: FatigueSnapshot) -> Self {
        Self {
            config,
            tracks: snap.tracks,
            artists: snap.artists,
            exposure: snap.exposure,
            seen_playbacks: HashSet::new(),
            seen_order: VecDeque::new(),
            persistence_enabled: true,
        }
    }

    pub fn config(&self) -> &FatigueConfig {
        &self.config
    }

    pub fn cooldown_status(
        &self,
        track: &crate::recommendations::models::TrackIdentity,
        is_favorite: bool,
        now: i64,
    ) -> CooldownStatus {
        self.tracks
            .cooldown_status(track, is_favorite, &self.config, now)
    }

    pub fn record_listening_event(&mut self, event: &RichListeningEvent) {
        if matches!(event.kind, ListeningEventKind::Replay) && event.actual_listened_ms == 0 {
            return;
        }
        if event.interruption.is_non_negative_interruption() {
            return;
        }
        if !matches!(
            event.kind,
            ListeningEventKind::PlaybackEnd | ListeningEventKind::Skip | ListeningEventKind::Replay
        ) {
            return;
        }

        let dedup_key = event
            .playback_id
            .as_ref()
            .filter(|id| !id.is_empty())
            .map(|pid| format!("pb:{pid}:{:?}", event.kind))
            .or_else(|| (!event.event_id.is_empty()).then(|| format!("event:{}", event.event_id)));
        if let Some(key) = dedup_key {
            if self.seen_playbacks.contains(&key) {
                return;
            }
            if self.seen_order.len() >= 512 {
                if let Some(old) = self.seen_order.pop_front() {
                    self.seen_playbacks.remove(&old);
                }
            }
            self.seen_playbacks.insert(key.clone());
            self.seen_order.push_back(key);
        }

        let ts = event.ended_at.max(event.started_at);
        let is_skip = matches!(event.kind, ListeningEventKind::Skip);
        let is_replay = matches!(event.kind, ListeningEventKind::Replay);

        self.tracks.record_play(
            &event.track,
            event.actual_listened_ms,
            is_skip,
            is_replay,
            ts,
            self.config.track_recovery_half_life_secs,
        );
        self.artists.record_play(
            event.effective_artists(),
            self.config.guest_artist_weight,
            ts,
            self.config.artist_recovery_half_life_secs,
        );
        self.exposure.record(
            &event.track.canonical_key,
            ExposureKind::Listened,
            ts,
            self.config.exposure_recovery_half_life_secs,
        );
    }

    pub fn record_exposure(&mut self, canonical_key: &str, kind: ExposureKind, now: i64) {
        self.exposure.record(
            canonical_key,
            kind,
            now,
            self.config.exposure_recovery_half_life_secs,
        );
    }

    pub fn apply(
        &self,
        ranked: Vec<RankedPoolItem>,
        favorites: &HashSet<String>,
        blocked_keys: &HashSet<String>,
        limit: usize,
        now: i64,
    ) -> FatigueResult {
        self.apply_with_policy(ranked, favorites, blocked_keys, limit, now, false)
    }

    pub(crate) fn apply_strict(
        &self,
        ranked: Vec<RankedPoolItem>,
        favorites: &HashSet<String>,
        blocked_keys: &HashSet<String>,
        limit: usize,
        now: i64,
    ) -> FatigueResult {
        self.apply_with_policy(ranked, favorites, blocked_keys, limit, now, true)
    }

    fn apply_with_policy(
        &self,
        ranked: Vec<RankedPoolItem>,
        favorites: &HashSet<String>,
        blocked_keys: &HashSet<String>,
        limit: usize,
        now: i64,
        strict: bool,
    ) -> FatigueResult {
        let input_count = ranked.len();
        let mut seen_exact = HashSet::new();
        let mut scored_candidates: Vec<FatigueAdjustedItem> = Vec::with_capacity(ranked.len());
        let mut cooldown_blocked_count = 0usize;

        for item in ranked {
            let key = &item.candidate.track.canonical_key;
            if !item.candidate.playable
                || blocked_keys.contains(key)
                || !seen_exact.insert(key.clone())
            {
                continue;
            }

            let is_fav = favorites.contains(key);
            let (tf, rf, cooldown) = self.tracks.track_and_recording_fatigue(
                &item.candidate.track,
                is_fav,
                &self.config,
                now,
            );
            let af =
                self.artists
                    .artist_fatigue_score(&item.candidate.track.artists, &self.config, now);
            let ef = self.exposure.normalized_exposure_fatigue(
                key,
                now,
                self.config.exposure_recovery_half_life_secs,
            );

            let raw_penalty = self.config.w_track_fatigue * tf
                + self.config.w_artist_fatigue * af
                + self.config.w_recording_fatigue * rf
                + self.config.w_recent_exposure * ef;
            let total_penalty = raw_penalty.clamp(0.0, self.config.max_total_penalty);

            let orig = item.breakdown.final_score;
            let adjusted = orig * (1.0 - total_penalty);

            let mut reasons = Vec::new();
            if tf >= 0.25 {
                reasons.push("Recent track repetition fatigue".into());
            }
            if af >= 0.25 {
                reasons.push("High recent artist concentration".into());
            }
            if rf >= 0.15 {
                reasons.push("Similar recording/version played recently".into());
            }
            if ef >= 0.25 {
                reasons.push("Recent recommendation exposure".into());
            }
            let recovery_secs = match &cooldown {
                CooldownStatus::Active { remaining_secs, .. } => {
                    cooldown_blocked_count += 1;
                    *remaining_secs
                }
                _ => 0,
            };

            scored_candidates.push(FatigueAdjustedItem {
                item,
                fatigue: FatigueBreakdown {
                    original_relevance_score: orig,
                    adjusted_score: adjusted,
                    track_fatigue: tf,
                    artist_fatigue: af,
                    recording_fatigue: rf,
                    recent_exposure_fatigue: ef,
                    total_fatigue_penalty: total_penalty,
                    cooldown_status: cooldown,
                    recovery_secs,
                    penalty_reasons: reasons,
                },
            });
        }

        // Sort by adjusted score descending, keeping original relevance as tie-breaker
        scored_candidates.sort_by(|a, b| {
            b.fatigue
                .adjusted_score
                .total_cmp(&a.fatigue.adjusted_score)
                .then_with(|| {
                    b.fatigue
                        .original_relevance_score
                        .total_cmp(&a.fatigue.original_relevance_score)
                })
        });

        let mut selected: Vec<FatigueAdjustedItem> =
            Vec::with_capacity(limit.min(scored_candidates.len()));
        let mut recent_primary: Vec<String> = self
            .artists
            .recent_primary_artists
            .iter()
            .cloned()
            .collect();
        let mut max_relaxation: Option<RelaxationLevel> = None;
        let mut cooldown_relaxed_count = 0usize;
        let mut artist_cap_deferred_count = 0usize;

        let levels = [
            RelaxationLevel::Strict,
            RelaxationLevel::RelaxConsecutiveArtist,
            RelaxationLevel::RelaxWindow5,
            RelaxationLevel::RelaxWindow20,
            RelaxationLevel::RelaxCooldowns,
        ];

        while selected.len() < limit && !scored_candidates.is_empty() {
            let mut picked_idx: Option<(usize, RelaxationLevel)> = None;

            for &lvl in &levels {
                if strict && lvl != RelaxationLevel::Strict {
                    break;
                }
                if let Some(idx) = scored_candidates.iter().position(|cand| {
                    if cand.fatigue.original_relevance_score < self.config.min_relevance_floor {
                        return false;
                    }
                    let primary = cand
                        .item
                        .candidate
                        .track
                        .primary_artist_id()
                        .map(|id| id.0.as_str())
                        .unwrap_or("");
                    let cd_active =
                        matches!(cand.fatigue.cooldown_status, CooldownStatus::Active { .. });
                    if matches!(&cand.fatigue.cooldown_status, CooldownStatus::Active { reason, .. } if reason == "recording_cooldown") {
                        return false;
                    }
                    if cd_active && lvl != RelaxationLevel::RelaxCooldowns {
                        return false;
                    }

                    let last_1 = recent_primary.last().map(String::as_str) == Some(primary);
                    let count_5 = recent_primary
                        .iter()
                        .rev()
                        .take(5)
                        .filter(|a| a.as_str() == primary)
                        .count();
                    let count_20 = recent_primary
                        .iter()
                        .rev()
                        .take(20)
                        .filter(|a| a.as_str() == primary)
                        .count();

                    match lvl {
                        RelaxationLevel::Strict => {
                            (!self.config.forbid_consecutive_primary_artist || !last_1)
                                && count_5 < self.config.max_artist_in_last_5
                                && count_20 < self.config.max_artist_in_last_20
                        }
                        RelaxationLevel::RelaxConsecutiveArtist => {
                            count_5 < self.config.max_artist_in_last_5
                                && count_20 < self.config.max_artist_in_last_20
                        }
                        RelaxationLevel::RelaxWindow5 => {
                            count_20 < self.config.max_artist_in_last_20
                        }
                        RelaxationLevel::RelaxWindow20 | RelaxationLevel::RelaxCooldowns => true,
                    }
                }) {
                    picked_idx = Some((idx, lvl));
                    break;
                }
            }

            let Some((idx, used_lvl)) = picked_idx else {
                break;
            };
            if used_lvl != RelaxationLevel::Strict {
                max_relaxation = Some(used_lvl);
                if matches!(
                    used_lvl,
                    RelaxationLevel::RelaxConsecutiveArtist
                        | RelaxationLevel::RelaxWindow5
                        | RelaxationLevel::RelaxWindow20
                ) {
                    artist_cap_deferred_count += 1;
                }
            }

            let mut chosen = scored_candidates.remove(idx);
            if matches!(used_lvl, RelaxationLevel::RelaxCooldowns) {
                if let CooldownStatus::Active { remaining_secs, .. } =
                    chosen.fatigue.cooldown_status
                {
                    chosen.fatigue.cooldown_status = CooldownStatus::Relaxed {
                        original_remaining_secs: remaining_secs,
                    };
                    cooldown_relaxed_count += 1;
                }
            }
            if let Some(pid) = chosen.item.candidate.track.primary_artist_id() {
                recent_primary.push(pid.0.clone());
            }
            selected.push(chosen);
        }

        let replenish_status = if selected.len() < limit {
            Some(PoolReplenishStatus::NeedsReplenishment {
                reason: format!(
                    "Only {} relevant non-fatigued candidates available for requested limit {}",
                    selected.len(),
                    limit
                ),
            })
        } else {
            Some(PoolReplenishStatus::Sufficient)
        };

        let diagnostics = FatigueDiagnostics {
            input_count,
            output_count: selected.len(),
            cooldown_blocked_count,
            cooldown_relaxed_count,
            artist_cap_deferred_count,
            max_relaxation_used: max_relaxation,
            replenish_status,
        };

        FatigueResult {
            items: selected,
            diagnostics,
        }
    }

    pub fn prune_stale(&mut self, now: i64, max_age_secs: i64) {
        self.tracks.prune_stale(now, max_age_secs);
        self.artists.prune_stale(now, max_age_secs);
        self.exposure.prune_stale(now, max_age_secs);
    }

    pub fn snapshot(&self) -> FatigueSnapshot {
        FatigueSnapshot {
            model_version: FATIGUE_MODEL_VERSION,
            tracks: self.tracks.clone(),
            artists: self.artists.clone(),
            exposure: self.exposure.clone(),
        }
    }

    pub fn save_to_db(&self, db: &Database) -> Result<(), RecommendationError> {
        self.ensure_persistence_enabled()?;
        FatiguePersistence::save_snapshot(db, &self.snapshot())
    }

    pub(crate) fn without_persistence(config: FatigueConfig) -> Self {
        let mut engine = Self::new(config);
        engine.persistence_enabled = false;
        engine
    }

    pub(crate) fn ensure_persistence_enabled(&self) -> Result<(), RecommendationError> {
        if !self.persistence_enabled {
            return Err(RecommendationError::Storage(
                "Fatigue persistence disabled after snapshot load or migration failure; original state preserved. Resolve the cause and restart to retry; interim fatigue changes will not be saved".into(),
            ));
        }
        Ok(())
    }

    pub fn load_or_rebuild(
        db: &Database,
        config: FatigueConfig,
    ) -> Result<Self, RecommendationError> {
        if let Some(snapshot) = FatiguePersistence::load_snapshot_any(db)? {
            if snapshot.model_version == FATIGUE_MODEL_VERSION {
                return Ok(Self::from_snapshot(config, snapshot));
            }
            if snapshot.model_version == 2 {
                let mut snapshot = snapshot;
                FatiguePersistence::restore_recording_groups(db, &mut snapshot, &config)?;
                return Ok(Self::from_snapshot(config, snapshot));
            }
            if snapshot.model_version == 1 {
                let (snapshot, repaired, unverified) =
                    FatiguePersistence::migrate_v1_snapshot(db, snapshot, &config)?;
                tracing::info!(
                    repaired_track_records = repaired,
                    "Migrated legacy Fatigue state"
                );
                if unverified > 0 {
                    tracing::warn!(
                        unverified_track_records = unverified,
                        "Preserved legacy Fatigue records that could not be verified against listening history"
                    );
                }
                return Ok(Self::from_snapshot(config, snapshot));
            }
            return Err(RecommendationError::Storage(format!(
                "unsupported Fatigue snapshot version {}",
                snapshot.model_version
            )));
        }
        let snap = FatiguePersistence::rebuild_from_history(db, &config)?;
        Ok(Self::from_snapshot(config, snap))
    }
}

impl Default for FatigueEngine {
    fn default() -> Self {
        Self::new(FatigueConfig::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
    use crate::recommendations::listening::{InterruptionReason, PlaybackOrigin};

    fn event(
        playback_id: Option<&str>,
        event_id: &str,
        kind: ListeningEventKind,
    ) -> RichListeningEvent {
        let track = offline_catalog_tracks().remove(0);
        RichListeningEvent {
            playback_id: playback_id.map(str::to_string),
            event_id: event_id.to_string(),
            kind,
            artists: track.artists.clone(),
            track,
            origin: PlaybackOrigin::ManualSearch,
            session_id: None,
            started_at: 100,
            ended_at: 100,
            actual_listened_ms: 10_000,
            duration_ms: 150_000,
            completion_ratio: 0.1,
            interruption: InterruptionReason::None,
        }
    }

    #[test]
    fn duplicate_skip_does_not_activate_repeated_skip_cooldown() {
        let mut engine = FatigueEngine::default();
        let skipped = event(Some("playback-1"), "event-1", ListeningEventKind::Skip);
        engine.record_listening_event(&skipped);
        engine.record_listening_event(&skipped);

        let record = &engine.tracks.tracks[&skipped.track.canonical_key];
        assert_eq!(record.play_timestamps.len(), 1);
        assert_eq!(record.recent_skip_count, 1);
        assert_eq!(
            crate::recommendations::fatigue::cooldown::compute_track_cooldown_secs(
                &engine.config,
                false,
                record.recent_skip_count,
                0
            )
            .1,
            "recent_skip_cooldown"
        );
    }

    #[test]
    fn playback_id_deduplication_is_scoped_to_event_kind() {
        let mut engine = FatigueEngine::default();
        let skipped = event(Some("playback-1"), "event-1", ListeningEventKind::Skip);
        let completed = event(
            Some("playback-1"),
            "event-2",
            ListeningEventKind::PlaybackEnd,
        );
        engine.record_listening_event(&skipped);
        engine.record_listening_event(&completed);

        let record = &engine.tracks.tracks[&skipped.track.canonical_key];
        assert_eq!(record.play_timestamps.len(), 2);
        assert_eq!(record.recent_skip_count, 0);
    }

    #[test]
    fn event_id_deduplicates_events_without_playback_id() {
        let mut engine = FatigueEngine::default();
        let skipped = event(None, "event-1", ListeningEventKind::Skip);
        engine.record_listening_event(&skipped);
        engine.record_listening_event(&skipped);

        assert_eq!(
            engine.tracks.tracks[&skipped.track.canonical_key]
                .play_timestamps
                .len(),
            1
        );
    }
}
