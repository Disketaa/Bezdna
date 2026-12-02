//! Track & Recording Fatigue tracking (24h/7d/30d windows, skips, replays,
//! and version-aware recording similarity).

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::recommendations::fatigue::config::FatigueConfig;
use crate::recommendations::fatigue::cooldown::{
    compute_track_cooldown_secs, evaluate_cooldown, CooldownStatus,
};
use crate::recommendations::fatigue::recovery::{recover_load, saturate_load};
use crate::recommendations::models::{TrackIdentity, TrackVersionKind};
use crate::recommendations::types::canonical_track_key;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrackPlayRecord {
    pub play_timestamps: VecDeque<i64>,
    pub last_played_at: Option<i64>,
    pub total_listened_ms: u64,
    pub replay_count: u32,
    pub recent_skip_count: u32,
    pub fatigue_load: f64,
    pub last_updated_at: i64,
}

impl TrackPlayRecord {
    pub fn plays_in_window(&self, now: i64, window_secs: i64) -> usize {
        self.play_timestamps
            .iter()
            .filter(|&&ts| now.saturating_sub(ts) <= window_secs)
            .count()
    }

    pub(crate) fn record_play(
        &mut self,
        listened_ms: u64,
        is_skip: bool,
        is_replay: bool,
        now: i64,
        half_life_secs: f64,
    ) {
        self.fatigue_load =
            recover_load(self.fatigue_load, self.last_updated_at, now, half_life_secs);
        self.play_timestamps.push_back(now);
        while let Some(&front) = self.play_timestamps.front() {
            if now.saturating_sub(front) > 30 * 86_400 {
                self.play_timestamps.pop_front();
            } else {
                break;
            }
        }
        self.last_played_at = Some(now.max(self.last_played_at.unwrap_or(0)));
        self.total_listened_ms += listened_ms;
        if is_replay {
            self.replay_count += 1;
        }
        if is_skip {
            self.recent_skip_count += 1;
            self.fatigue_load += 1.5;
        } else {
            self.recent_skip_count = 0;
            self.fatigue_load += 1.0;
        }
        self.last_updated_at = now.max(self.last_updated_at);
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrackFatigueStore {
    pub tracks: HashMap<String, TrackPlayRecord>,
    /// Base recording key (`canonical_track_key(artist, title)` without version suffix)
    /// used to share partial fatigue between originals, reissues, and remixes.
    pub base_recordings: HashMap<String, TrackPlayRecord>,
}

impl TrackFatigueStore {
    pub fn base_recording_key(track: &TrackIdentity) -> String {
        canonical_track_key(track.primary_artist_name(), &track.title)
    }

    pub fn record_play(
        &mut self,
        track: &TrackIdentity,
        listened_ms: u64,
        is_skip: bool,
        is_replay: bool,
        now: i64,
        half_life_secs: f64,
    ) {
        self.tracks
            .entry(track.canonical_key.clone())
            .or_default()
            .record_play(listened_ms, is_skip, is_replay, now, half_life_secs);
        self.base_recordings
            .entry(Self::base_recording_key(track))
            .or_default()
            .record_play(listened_ms, is_skip, is_replay, now, half_life_secs);
    }

    pub fn cooldown_status(
        &self,
        track: &TrackIdentity,
        is_favorite: bool,
        cfg: &FatigueConfig,
        now: i64,
    ) -> CooldownStatus {
        let Some(rec) = self.tracks.get(&track.canonical_key) else {
            return CooldownStatus::Clear;
        };
        let (seconds, reason) =
            compute_track_cooldown_secs(cfg, is_favorite, rec.recent_skip_count, rec.replay_count);
        evaluate_cooldown(rec.last_played_at, seconds, reason, now)
    }

    pub fn track_and_recording_fatigue(
        &self,
        track: &TrackIdentity,
        is_favorite: bool,
        cfg: &FatigueConfig,
        now: i64,
    ) -> (f64, f64, CooldownStatus) {
        let track_fatigue = if let Some(rec) = self.tracks.get(&track.canonical_key) {
            let load = recover_load(
                rec.fatigue_load,
                rec.last_updated_at,
                now,
                cfg.track_recovery_half_life_secs,
            );
            let p24 = rec.plays_in_window(now, 86_400) as f64;
            let p7 = rec.plays_in_window(now, 7 * 86_400) as f64;
            saturate_load(load + 0.35 * p24 + 0.1 * p7, 2.5)
        } else {
            0.0
        };
        let cooldown = self.cooldown_status(track, is_favorite, cfg, now);

        let base_key = Self::base_recording_key(track);
        let rec_fatigue = if let Some(base_rec) = self.base_recordings.get(&base_key) {
            let load = recover_load(
                base_rec.fatigue_load,
                base_rec.last_updated_at,
                now,
                cfg.track_recovery_half_life_secs,
            );
            let sat = saturate_load(load, 2.5);
            if track.version_kind == TrackVersionKind::Original {
                // Reissue / different album of the same original shares full history
                sat
            } else {
                // Remix / live / cover / sped-up / slowed receives partial similarity penalty
                sat * cfg.variant_similarity_penalty
            }
        } else {
            0.0
        };

        (track_fatigue, rec_fatigue, cooldown)
    }

    pub fn prune_stale(&mut self, now: i64, max_age_secs: i64) {
        for map in [&mut self.tracks, &mut self.base_recordings] {
            map.retain(|_, r| now.saturating_sub(r.last_updated_at) <= max_age_secs);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;

    #[test]
    fn original_updates_exact_and_base_records_once_each() {
        let track = offline_catalog_tracks().remove(0);
        let base_key = TrackFatigueStore::base_recording_key(&track);
        assert_eq!(track.canonical_key, base_key);

        let mut store = TrackFatigueStore::default();
        store.record_play(&track, 12_000, true, false, 100, 3_600.0);

        let exact = &store.tracks[&track.canonical_key];
        let base = &store.base_recordings[&base_key];
        for record in [exact, base] {
            assert_eq!(record.play_timestamps.len(), 1);
            assert_eq!(record.total_listened_ms, 12_000);
            assert_eq!(record.recent_skip_count, 1);
            assert_eq!(record.fatigue_load, 1.5);
        }
    }

    #[test]
    fn remix_updates_its_exact_and_base_records_once_each() {
        let mut track = offline_catalog_tracks().remove(0);
        track.title = "Roygbiv (Club Remix)".into();
        track.canonical_key = format!("{}::remix", TrackFatigueStore::base_recording_key(&track));
        track.version_kind = TrackVersionKind::Remix;
        let base_key = TrackFatigueStore::base_recording_key(&track);
        assert_ne!(track.canonical_key, base_key);

        let mut store = TrackFatigueStore::default();
        store.record_play(&track, 20_000, false, true, 200, 3_600.0);

        assert_eq!(store.tracks[&track.canonical_key].play_timestamps.len(), 1);
        assert_eq!(store.base_recordings[&base_key].play_timestamps.len(), 1);
        assert_eq!(store.tracks[&track.canonical_key].replay_count, 1);
        assert_eq!(store.base_recordings[&base_key].replay_count, 1);
    }

    #[test]
    fn cooldown_matches_fatigue_evaluation_for_play_history() {
        let track = offline_catalog_tracks().remove(0);
        let cfg = FatigueConfig::default();
        let mut store = TrackFatigueStore::default();
        for (is_skip, is_replay) in [(false, false), (false, true), (true, false), (true, false)] {
            for favorite in [false, true] {
                for now in [
                    100,
                    100 + cfg.favorite_cooldown_secs,
                    100 + cfg.repeated_skip_cooldown_secs,
                ] {
                    assert_eq!(
                        store.cooldown_status(&track, favorite, &cfg, now),
                        store
                            .track_and_recording_fatigue(&track, favorite, &cfg, now)
                            .2
                    );
                }
            }
            store.record_play(
                &track,
                1_000,
                is_skip,
                is_replay,
                100,
                cfg.track_recovery_half_life_secs,
            );
        }
        assert!(
            matches!(store.cooldown_status(&track, true, &cfg, 101), CooldownStatus::Active { ref reason, .. } if reason == "repeated_skip_cooldown")
        );
        assert_eq!(
            store.cooldown_status(&track, true, &cfg, 100 + cfg.repeated_skip_cooldown_secs),
            CooldownStatus::Clear
        );
    }
}
