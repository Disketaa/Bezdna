/*! Track & Recording Fatigue tracking (24h/7d/30d windows, skips, replays,
and version-aware recording similarity). */

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::recommendations::fatigue::config::FatigueConfig;
use crate::recommendations::fatigue::cooldown::{
    compute_track_cooldown_secs, evaluate_cooldown, CooldownStatus,
};
use crate::recommendations::fatigue::recovery::{recover_load, saturate_load};
use crate::recommendations::models::{TrackIdentity, TrackVersionKind};
use crate::recommendations::types::{canonical_track_key, normalize_text, VersionFlags};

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
    /** Base recording key (`canonical_track_key(artist, title)` without version suffix)
    used to share partial fatigue between originals, reissues, and remixes. */
    pub base_recordings: HashMap<String, TrackPlayRecord>,
    #[serde(default)]
    pub recording_groups: HashMap<String, TrackPlayRecord>,
    #[serde(default)]
    pub recording_group_versions: HashMap<String, HashMap<String, i64>>,
}

impl TrackFatigueStore {
    pub fn base_recording_key(track: &TrackIdentity) -> String {
        canonical_track_key(track.primary_artist_name(), &track.title)
    }

    fn recording_group_key(track: &TrackIdentity) -> String {
        let title = track.title.trim();
        let all_flags = VersionFlags::from_text(title);
        /* These labels do not establish authorship of the underlying work.
        Keep them out of the family inferred from a title and primary artist. */
        if all_flags.cover
            || all_flags.instrumental
            || all_flags.mashup
            || track.version_flags.cover
            || track.version_flags.instrumental
            || track.version_flags.mashup
            || matches!(
                track.version_kind,
                TrackVersionKind::Cover | TrackVersionKind::Instrumental
            )
            || track.artists.len() != 1
        {
            return format!(
                "unverified::{}::{}",
                normalize_text(track.primary_artist_name()),
                normalize_text(title)
            );
        }
        let bracketed = if title.ends_with(')') {
            title.rfind('(')
        } else if title.ends_with(']') {
            title.rfind('[')
        } else {
            None
        };
        let separator = bracketed.or_else(|| title.rfind(" - "));
        let base = separator
            .and_then(|index| {
                let prefix = title[..index].trim();
                let suffix = &title[index..];
                let flags = VersionFlags::from_text(suffix);
                let lower = suffix.to_lowercase();
                (!prefix.is_empty()
                    && (flags.remix
                        || flags.live
                        || flags.sped_up
                        || flags.slowed
                        || flags.nightcore
                        || lower.contains("remaster")
                        || lower.contains("acoustic")
                        || normalize_text(suffix).split_whitespace().any(|word| {
                            matches!(
                                word,
                                "live"
                                    | "ambient"
                                    | "rework"
                                    | "reprise"
                                    | "unplugged"
                                    | "orchestral"
                                    | "extended"
                                    | "version"
                                    | "edit"
                                    | "mix"
                            )
                        })
                        || lower.contains("radio edit")))
                .then_some(prefix)
            })
            .unwrap_or(title);
        format!(
            "{}::{}",
            normalize_text(track.primary_artist_name()),
            normalize_text(base)
        )
    }

    fn version_key(track: &TrackIdentity) -> String {
        format!(
            "{}\u{1f}{}",
            track.canonical_key,
            normalize_text(&track.title)
        )
    }

    pub(crate) fn same_recording(left: &TrackIdentity, right: &TrackIdentity) -> bool {
        let group = Self::recording_group_key(left);
        !left.primary_artist_name().trim().is_empty()
            && !right.primary_artist_name().trim().is_empty()
            && !group.starts_with("unverified::")
            && group == Self::recording_group_key(right)
            && normalize_text(&left.title) != normalize_text(&right.title)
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
        self.recording_groups
            .entry(Self::recording_group_key(track))
            .or_default()
            .record_play(listened_ms, is_skip, is_replay, now, half_life_secs);
        let latest = self
            .recording_group_versions
            .entry(Self::recording_group_key(track))
            .or_default()
            .entry(Self::version_key(track))
            .or_insert(now);
        *latest = (*latest).max(now);
    }

    pub fn cooldown_status(
        &self,
        track: &TrackIdentity,
        is_favorite: bool,
        cfg: &FatigueConfig,
        now: i64,
    ) -> CooldownStatus {
        let exact = self
            .tracks
            .get(&track.canonical_key)
            .map(|rec| {
                let (seconds, reason) = compute_track_cooldown_secs(
                    cfg,
                    is_favorite,
                    rec.recent_skip_count,
                    rec.replay_count,
                );
                evaluate_cooldown(rec.last_played_at, seconds, reason, now)
            })
            .unwrap_or(CooldownStatus::Clear);
        let group_key = Self::recording_group_key(track);
        let last_other = if group_key.starts_with("unverified::") {
            None
        } else {
            self.recording_group_versions
                .get(&group_key)
                .and_then(|versions| {
                    versions
                        .iter()
                        // Snapshots written before version keys used canonical keys.
                        .filter(|(key, _)| {
                            *key != &Self::version_key(track) && *key != &track.canonical_key
                        })
                        .map(|(_, time)| *time)
                        .max()
                })
        };
        let group = evaluate_cooldown(
            last_other,
            cfg.recording_cooldown_secs,
            "recording_cooldown",
            now,
        );
        match (exact, group) {
            (
                CooldownStatus::Active {
                    remaining_secs: a, ..
                },
                CooldownStatus::Active {
                    remaining_secs: b,
                    reason,
                },
            ) => CooldownStatus::Active {
                remaining_secs: a.max(b),
                reason,
            },
            (_, group @ CooldownStatus::Active { .. }) => group,
            (exact, _) => exact,
        }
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
        let group_key = Self::recording_group_key(track);
        let rec_fatigue = [
            self.base_recordings.get(&base_key),
            self.base_recordings.get(&group_key),
            self.recording_groups.get(&group_key),
        ]
        .into_iter()
        .flatten()
        .map(|base_rec| {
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
        })
        .fold(0.0_f64, f64::max);

        (track_fatigue, rec_fatigue, cooldown)
    }

    pub fn prune_stale(&mut self, now: i64, max_age_secs: i64) {
        for map in [
            &mut self.tracks,
            &mut self.base_recordings,
            &mut self.recording_groups,
        ] {
            map.retain(|_, r| now.saturating_sub(r.last_updated_at) <= max_age_secs);
        }
        self.recording_group_versions.retain(|_, versions| {
            versions.retain(|_, last| now.saturating_sub(*last) <= max_age_secs);
            !versions.is_empty()
        });
    }
}

#[cfg(test)]
#[path = "tests/track.rs"]
mod tests;
