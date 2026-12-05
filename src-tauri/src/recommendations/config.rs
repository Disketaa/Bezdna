/*! Recommendation engine configuration & centralized provider toggles. */

use serde::{Deserialize, Serialize};

use crate::config::{Config, RadioConfig, SourcesConfig};

/** Preliminary feedback weights (tunable via simulations). */
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FeedbackWeightsV2Config {
    pub like: f64,
    pub add_to_playlist: f64,
    pub manual_replay: f64,
    pub manual_select: f64,
    pub listen_90: f64,
    pub listen_50_90: f64,
    pub listen_15_50: f64,
    pub skip_under_15_pct: f64,
    pub skip_under_5s: f64,
    pub explicit_dislike: f64,
    pub artist_page_visit: f64,
    pub recommendation_select: f64,
    /** Dampening factor for repeated plays of the same track. */
    pub repeat_dampening: f64,
}

impl Default for FeedbackWeightsV2Config {
    fn default() -> Self {
        Self {
            like: 5.0,
            add_to_playlist: 4.0,
            manual_replay: 3.0,
            manual_select: 2.0,
            listen_90: 1.5,
            listen_50_90: 0.75,
            listen_15_50: 0.0,
            skip_under_15_pct: -1.5,
            skip_under_5s: -2.0,
            explicit_dislike: -6.0,
            artist_page_visit: 1.0,
            recommendation_select: 0.5,
            repeat_dampening: 0.5,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileTimescaleConfig {
    pub long_term_window_days: i64,
    pub long_term_half_life_days: f64,
    pub short_term_window_days: i64,
    pub short_term_half_life_days: f64,
    pub session_max_interactions: usize,
    pub session_gap_secs: i64,
    pub confidence_k: f64,
}

impl Default for ProfileTimescaleConfig {
    fn default() -> Self {
        Self {
            long_term_window_days: 90,
            long_term_half_life_days: 30.0,
            short_term_window_days: 7,
            short_term_half_life_days: 2.0,
            session_max_interactions: 20,
            session_gap_secs: 30 * 60,
            confidence_k: 5.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RecommendationEngineConfig {
    pub sources: SourcesConfig,
    pub radio: RadioConfig,
    pub feedback_v2: FeedbackWeightsV2Config,
    pub profile_timescales: ProfileTimescaleConfig,
}

impl From<&Config> for RecommendationEngineConfig {
    fn from(cfg: &Config) -> Self {
        Self {
            sources: cfg.sources.clone(),
            radio: cfg.radio.clone(),
            feedback_v2: FeedbackWeightsV2Config::default(),
            profile_timescales: ProfileTimescaleConfig::default(),
        }
    }
}
