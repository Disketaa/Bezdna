//! Discovery Engine boundary (Phase 1 stub/interface).
//!
//! Phase 2 will implement controlled exploration of new artists, scenes, and
//! adjacent genres based on `discovery_depth`.

use crate::recommendations::models::{RecommendationCandidate, RecommendationContext};

/// Selects discovery-oriented candidates for unfamiliar artists/scenes.
pub trait DiscoveryPolicy: Send + Sync {
    fn target_novelty_ratio(&self, context: &RecommendationContext) -> f64;
    fn tag_novelty(&self, candidates: Vec<RecommendationCandidate>) -> Vec<RecommendationCandidate>;
}

/// Phase 1 baseline discovery policy.
#[derive(Debug, Default, Clone)]
pub struct BaselineDiscoveryPolicy;

impl DiscoveryPolicy for BaselineDiscoveryPolicy {
    fn target_novelty_ratio(&self, context: &RecommendationContext) -> f64 {
        (context.discovery_depth as f64 / 100.0).clamp(0.0, 1.0)
    }

    fn tag_novelty(&self, candidates: Vec<RecommendationCandidate>) -> Vec<RecommendationCandidate> {
        candidates
    }
}
