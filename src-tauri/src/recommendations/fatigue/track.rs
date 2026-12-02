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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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
        for key in [track.canonical_key.clone(), Self::base_recording_key(track)] {
            let rec = self.tracks_map_mut(&key, key == track.canonical_key);
            rec.fatigue_load =
                recover_load(rec.fatigue_load, rec.last_updated_at, now, half_life_secs);
            rec.play_timestamps.push_back(now);
            while let Some(&front) = rec.play_timestamps.front() {
                if now.saturating_sub(front) > 30 * 86_400 {
                    rec.play_timestamps.pop_front();
                } else {
                    break;
                }
            }
            rec.last_played_at = Some(now.max(rec.last_played_at.unwrap_or(0)));
            rec.total_listened_ms += listened_ms;
            if is_replay {
                rec.replay_count += 1;
            }
            if is_skip {
                rec.recent_skip_count += 1;
                rec.fatigue_load += 1.5;
            } else {
                rec.recent_skip_count = 0;
                rec.fatigue_load += 1.0;
            }
            rec.last_updated_at = now.max(rec.last_updated_at);
        }
    }

    fn tracks_map_mut(&mut self, key: &str, exact: bool) -> &mut TrackPlayRecord {
        if exact {
            self.tracks.entry(key.to_string()).or_default()
        } else {
            self.base_recordings.entry(key.to_string()).or_default()
        }
    }

    pub fn track_and_recording_fatigue(
        &self,
        track: &TrackIdentity,
        is_favorite: bool,
        cfg: &FatigueConfig,
        now: i64,
    ) -> (f64, f64, CooldownStatus) {
        let (track_fatigue, cooldown) = if let Some(rec) = self.tracks.get(&track.canonical_key) {
            let load = recover_load(
                rec.fatigue_load,
                rec.last_updated_at,
                now,
                cfg.track_recovery_half_life_secs,
            );
            let p24 = rec.plays_in_window(now, 86_400) as f64;
            let p7 = rec.plays_in_window(now, 7 * 86_400) as f64;
            let tf = saturate_load(load + 0.35 * p24 + 0.1 * p7, 2.5);
            let (cd_secs, reason) = compute_track_cooldown_secs(
                cfg,
                is_favorite,
                rec.recent_skip_count,
                rec.replay_count,
            );
            let cd = evaluate_cooldown(rec.last_played_at, cd_secs, reason, now);
            (tf, cd)
        } else {
            (0.0, CooldownStatus::Clear)
        };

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
