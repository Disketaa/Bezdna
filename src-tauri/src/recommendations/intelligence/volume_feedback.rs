//! Experimental Volume Feedback (disabled by default).
//!
//! Only emits a weak positive signal (+0.2) when:
//! - feature is explicitly enabled (`enabled: true`),
//! - LUFS loudness normalization is active,
//! - user manually increased volume (not track-transition/restore),
//! - and listened to a significant portion of the track (>= 50%).
//!   Volume decreases never generate negative signals.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExperimentalVolumeConfig {
    pub enabled: bool,
    pub positive_weight: f64,
    pub min_completion_after_boost: f64,
}

impl Default for ExperimentalVolumeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            positive_weight: 0.2,
            min_completion_after_boost: 0.50,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeChangeEvent {
    pub manual_user_action: bool,
    pub lufs_normalization_active: bool,
    pub is_track_transition_or_restore: bool,
    pub delta_db_or_ratio: f64,
    pub post_change_completion_ratio: f64,
}

pub fn evaluate_experimental_volume_signal(
    cfg: &ExperimentalVolumeConfig,
    ev: &VolumeChangeEvent,
) -> Option<f64> {
    if !cfg.enabled
        || !ev.manual_user_action
        || !ev.lufs_normalization_active
        || ev.is_track_transition_or_restore
    {
        return None;
    }
    // Volume decrease is never treated as negative feedback
    if ev.delta_db_or_ratio <= 0.0 {
        return None;
    }
    if ev.post_change_completion_ratio >= cfg.min_completion_after_boost {
        Some(cfg.positive_weight)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_feedback_disabled_by_default_and_never_penalizes_decrease() {
        let def = ExperimentalVolumeConfig::default();
        assert!(!def.enabled);
        let boost = VolumeChangeEvent {
            manual_user_action: true,
            lufs_normalization_active: true,
            is_track_transition_or_restore: false,
            delta_db_or_ratio: 0.15,
            post_change_completion_ratio: 0.80,
        };
        assert!(evaluate_experimental_volume_signal(&def, &boost).is_none());

        let enabled = ExperimentalVolumeConfig {
            enabled: true,
            ..def
        };
        assert_eq!(
            evaluate_experimental_volume_signal(&enabled, &boost),
            Some(0.2)
        );

        let decrease = VolumeChangeEvent {
            delta_db_or_ratio: -0.20,
            ..boost
        };
        assert!(evaluate_experimental_volume_signal(&enabled, &decrease).is_none());
    }
}
