/*! Ranking modules, including the legacy radio pipeline. */

pub mod config;
pub mod engine;
pub mod explanation;
pub mod features;
pub mod legacy;
pub mod normalization;
pub mod scorers;
pub mod scoring;

pub use config::{
    AblationFlags, AdaptiveWeightMode, GenreMatchScores, RankingV2Config, RankingWeightsV2,
};
pub use engine::BezdnaRankingEngine;
pub use legacy::{RankedCandidate, Ranker};
pub use scorers::genre::GenreMatch;
pub use scoring::{
    ContextCompatibility, EffectiveWeights, RankedPoolItem, RankingContext, ScoreBreakdownV2,
};
