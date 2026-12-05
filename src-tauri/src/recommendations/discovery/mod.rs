/*! Discovery Engine modules (+ FoundationEngine compatibility). */

pub mod artist_graph;
pub mod confidence;
pub mod config;
pub mod diagnostics;
pub mod engine;
pub mod exploration;
pub mod familiarity;
pub mod feedback;
pub mod novelty;

pub use config::DiscoveryConfig;
pub use diagnostics::{DiscoveryDecision, DiscoveryDiagnostics, DiscoveryReason};
pub use engine::{DiscoveryEngine, DiscoveryResult};
pub use exploration::{AdaptiveExplorationState, ExplorationMode};
pub use familiarity::FamiliarityCategory;

use crate::recommendations::models::{RecommendationCandidate, RecommendationContext};

/** FoundationEngine trait boundary. */
pub trait DiscoveryPolicy: Send + Sync {
    fn target_novelty_ratio(&self, context: &RecommendationContext) -> f64;
    fn tag_novelty(&self, candidates: Vec<RecommendationCandidate>)
        -> Vec<RecommendationCandidate>;
}

/** baseline discovery policy. */
#[derive(Debug, Default, Clone)]
pub struct BaselineDiscoveryPolicy;

impl DiscoveryPolicy for BaselineDiscoveryPolicy {
    fn target_novelty_ratio(&self, context: &RecommendationContext) -> f64 {
        (context.discovery_depth as f64 / 100.0).clamp(0.0, 1.0)
    }

    fn tag_novelty(
        &self,
        candidates: Vec<RecommendationCandidate>,
    ) -> Vec<RecommendationCandidate> {
        candidates
    }
}
