/*! Configuration & adaptive weights for Ranking Engine. */

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RankingWeightsV2 {
    pub session: f64,
    pub short_term: f64,
    pub long_term: f64,
    pub genre: f64,
    pub provider: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GenreMatchScores {
    pub exact: f64,
    pub related: f64,
    pub thematic: f64,
    pub broad_match: f64,
    pub unknown: f64,
    pub mismatch: f64,
}

impl Default for GenreMatchScores {
    fn default() -> Self {
        Self {
            exact: 1.0,
            related: 0.75,
            thematic: 0.55,
            broad_match: 0.55,
            unknown: 0.40,
            mismatch: 0.15,
        }
    }
}

impl Default for RankingWeightsV2 {
    fn default() -> Self {
        Self {
            session: 0.30,
            short_term: 0.20,
            long_term: 0.20,
            genre: 0.20,
            provider: 0.10,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdaptiveWeightMode {
    ColdStart,
    EstablishedProfile,
    StableSession,
    RapidPreferenceShift,
    LowConfidenceSession,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AblationFlags {
    pub disable_session: bool,
    pub disable_short_term: bool,
    pub disable_long_term: bool,
    pub disable_genre: bool,
    pub disable_provider: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RankingV2Config {
    pub weights: RankingWeightsV2,
    pub ablation: AblationFlags,
    pub genre_match_scores: GenreMatchScores,
}
