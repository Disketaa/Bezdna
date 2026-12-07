/*! Ranking modules. */

pub mod config;
pub mod engine;
pub mod explanation;
pub mod features;
pub mod normalization;
pub mod scorers;
pub mod scoring;

pub use config::{
    AblationFlags, AdaptiveWeightMode, GenreMatchScores, RankingV2Config, RankingWeightsV2,
};
pub use engine::BezdnaRankingEngine;
pub use scorers::genre::GenreMatch;
pub use scoring::{
    ContextCompatibility, EffectiveWeights, RankedPoolItem, RankingContext, ScoreBreakdownV2,
};

#[derive(Debug, Clone)]
pub struct RankedCandidate {
    pub candidate: crate::recommendations::types::RecommendationCandidate,
    pub score: f64,
    pub popularity_tier: Option<crate::recommendations::types::PopularityTier>,
    pub was_unheard: bool,
    pub explanation: crate::recommendations::types::RecommendationExplanation,
    pub exposure_count: u32,
    pub fallback_stage: String,
}
