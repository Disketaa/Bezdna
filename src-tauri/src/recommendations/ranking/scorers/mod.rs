//! Modular Scorer components for Phase 4 Ranking Engine.

pub mod genre;
pub mod long_term;
pub mod provider;
pub mod session;
pub mod short_term;

use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::ranking::features::CandidateFeatures;
use crate::recommendations::ranking::scoring::RankingContext;

#[derive(Debug, Clone)]
pub struct ScorerOutput {
    pub score: f64,
    pub confidence: f64,
    pub available: bool,
    pub reasons: Vec<String>,
}

impl Default for ScorerOutput {
    fn default() -> Self {
        Self {
            score: 0.5,
            confidence: 0.0,
            available: false,
            reasons: Vec::new(),
        }
    }
}

pub trait CandidateScorer: Send + Sync {
    fn name(&self) -> &'static str;
    fn score(
        &self,
        features: &CandidateFeatures,
        ctx: &RankingContext,
        snap: &UserTasteSnapshot,
    ) -> ScorerOutput;
}
