//! Ranking modules (Phase 4 + legacy Wave compatibility).

pub mod config;
pub mod engine;
pub mod explanation;
pub mod features;
pub mod legacy;
pub mod normalization;
pub mod scorers;
pub mod scoring;

pub use config::{AblationFlags, AdaptiveWeightMode, RankingV2Config, RankingWeightsV2};
pub use engine::BezdnaRankingEngine;
pub use legacy::{RankedCandidate, Ranker};
pub use scoring::{EffectiveWeights, RankedPoolItem, RankingContext, ScoreBreakdownV2};
