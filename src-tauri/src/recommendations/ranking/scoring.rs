//! ScoreBreakdown, EffectiveWeights, and RankingContext for .

use serde::{Deserialize, Serialize};

use crate::recommendations::candidates::pool::PooledCandidate;
use crate::recommendations::ranking::config::{
    AblationFlags, AdaptiveWeightMode, RankingWeightsV2,
};

#[derive(Debug, Clone, Default)]
pub struct RankingContext {
    pub seed_genres: Vec<String>,
    pub rapid_shift_detected: bool,
    pub source_list_sizes: std::collections::HashMap<String, usize>,
    pub precomputed_target_genres: Vec<(String, f64)>,
    pub precomputed_target_broad: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EffectiveWeights {
    pub mode: AdaptiveWeightMode,
    pub session: f64,
    pub short_term: f64,
    pub long_term: f64,
    pub genre: f64,
    pub provider: f64,
}

impl EffectiveWeights {
    pub fn compute(
        base: &RankingWeightsV2,
        mode: AdaptiveWeightMode,
        ablation: &AblationFlags,
    ) -> Self {
        let (ms, mst, mlt, mg, mp) = match mode {
            AdaptiveWeightMode::ColdStart => (0.10, 0.10, 0.10, 0.30, 0.40),
            AdaptiveWeightMode::EstablishedProfile => (1.0, 1.0, 1.15, 1.0, 0.8),
            AdaptiveWeightMode::StableSession => (1.0, 1.0, 1.0, 1.0, 1.0),
            AdaptiveWeightMode::RapidPreferenceShift => (1.65, 1.15, 0.55, 1.15, 0.7),
            AdaptiveWeightMode::LowConfidenceSession => (0.65, 1.10, 1.15, 1.15, 1.0),
        };

        let mut s = if ablation.disable_session {
            0.0
        } else {
            base.session * ms
        };
        let mut st = if ablation.disable_short_term {
            0.0
        } else {
            base.short_term * mst
        };
        let mut lt = if ablation.disable_long_term {
            0.0
        } else {
            base.long_term * mlt
        };
        let mut g = if ablation.disable_genre {
            0.0
        } else {
            base.genre * mg
        };
        let mut p = if ablation.disable_provider {
            0.0
        } else {
            base.provider * mp
        };

        let sum = (s + st + lt + g + p).max(1e-9);
        s /= sum;
        st /= sum;
        lt /= sum;
        g /= sum;
        p /= sum;

        Self {
            mode,
            session: s,
            short_term: st,
            long_term: lt,
            genre: g,
            provider: p,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoreBreakdownV2 {
    pub final_score: f64,
    pub session_score: f64,
    pub short_term_score: f64,
    pub long_term_score: f64,
    pub genre_score: f64,
    pub provider_score: f64,
    pub confidence: f64,
    pub effective_weights: EffectiveWeights,
    pub missing_features: Vec<String>,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankedPoolItem {
    pub candidate: PooledCandidate,
    pub breakdown: ScoreBreakdownV2,
}
