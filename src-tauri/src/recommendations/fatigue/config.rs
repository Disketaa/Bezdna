/*! Configuration for Fatigue Engine. */

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FatigueConfig {
    /** Normal track recommendation cooldown (default: 6 hours). */
    pub normal_cooldown_secs: i64,
    /** Favorite track recommendation cooldown (default: 2 hours). */
    pub favorite_cooldown_secs: i64,
    /** Recently skipped track cooldown (default: 12 hours). */
    pub skipped_cooldown_secs: i64,
    /** Repeatedly skipped track cooldown cap (default: 24 hours). */
    pub repeated_skip_cooldown_secs: i64,
    /** Cooldown between confirmed versions of the same recording. */
    pub recording_cooldown_secs: i64,

    /** Soft artist concentration limits in automatic recommendations. */
    pub forbid_consecutive_primary_artist: bool,
    pub max_artist_in_last_5: usize,
    pub max_artist_in_last_20: usize,
    /** Fractional weight applied when an artist appears as a guest/secondary artist. */
    pub guest_artist_weight: f64,

    /** Component weights for FatiguePenalty in [0, 1]. */
    pub w_track_fatigue: f64,
    pub w_artist_fatigue: f64,
    pub w_recording_fatigue: f64,
    pub w_recent_exposure: f64,
    /** Maximum total fatigue penalty applied via `Relevance * (1 - penalty)`. */
    pub max_total_penalty: f64,

    /** Half-lives for exponential fatigue recovery. */
    pub track_recovery_half_life_secs: f64,
    pub artist_recovery_half_life_secs: f64,
    pub exposure_recovery_half_life_secs: f64,

    /** Partial similarity penalty for remixes/live/covers vs exact recording. */
    pub variant_similarity_penalty: f64,
    /** Minimum relevance floor before signalling `NeedsReplenishment`. */
    pub min_relevance_floor: f64,
}

impl Default for FatigueConfig {
    fn default() -> Self {
        Self {
            normal_cooldown_secs: 6 * 3600,
            favorite_cooldown_secs: 2 * 3600,
            skipped_cooldown_secs: 12 * 3600,
            repeated_skip_cooldown_secs: 24 * 3600,
            recording_cooldown_secs: 6 * 3600,
            forbid_consecutive_primary_artist: true,
            max_artist_in_last_5: 2,
            max_artist_in_last_20: 5,
            guest_artist_weight: 0.35,
            w_track_fatigue: 0.35,
            w_artist_fatigue: 0.35,
            w_recording_fatigue: 0.15,
            w_recent_exposure: 0.15,
            max_total_penalty: 0.85,
            track_recovery_half_life_secs: 12.0 * 3600.0,
            artist_recovery_half_life_secs: 6.0 * 3600.0,
            exposure_recovery_half_life_secs: 4.0 * 3600.0,
            variant_similarity_penalty: 0.35,
            min_relevance_floor: 0.20,
        }
    }
}
