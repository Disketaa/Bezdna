//! Adaptive cooldown calculation for automatic recommendations.
//!
//! Never restricts manual user playback.

use serde::{Deserialize, Serialize};

use crate::recommendations::fatigue::config::FatigueConfig;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CooldownStatus {
    Clear,
    Active {
        remaining_secs: i64,
        reason: String,
    },
    Relaxed {
        original_remaining_secs: i64,
    },
}

pub fn compute_track_cooldown_secs(
    cfg: &FatigueConfig,
    is_favorite: bool,
    recent_skip_count: u32,
    manual_replay_count: u32,
) -> (i64, &'static str) {
    if recent_skip_count >= 2 {
        (cfg.repeated_skip_cooldown_secs, "repeated_skip_cooldown")
    } else if recent_skip_count == 1 {
        (cfg.skipped_cooldown_secs, "recent_skip_cooldown")
    } else if is_favorite {
        // Consciously returning to a favorite softens cooldown further (min 30m)
        let soften = 1.0 / (1.0 + 0.25 * manual_replay_count.min(4) as f64);
        let secs = ((cfg.favorite_cooldown_secs as f64) * soften).round() as i64;
        (secs.max(1800), "favorite_cooldown")
    } else {
        (cfg.normal_cooldown_secs, "normal_cooldown")
    }
}

pub fn evaluate_cooldown(
    last_played_at: Option<i64>,
    cooldown_secs: i64,
    reason: &str,
    now: i64,
) -> CooldownStatus {
    let Some(last_ts) = last_played_at else {
        return CooldownStatus::Clear;
    };
    let elapsed = (now - last_ts).max(0);
    let remaining = cooldown_secs - elapsed;
    if remaining > 0 {
        CooldownStatus::Active {
            remaining_secs: remaining,
            reason: reason.to_string(),
        }
    } else {
        CooldownStatus::Clear
    }
}
