//! Fatigue Engine modules (Phase 5 + Phase 1 FoundationEngine compatibility).

pub mod artist;
pub mod config;
pub mod cooldown;
pub mod diagnostics;
pub mod engine;
pub mod exposure;
pub mod persistence;
pub mod recovery;
pub mod track;

pub use config::FatigueConfig;
pub use cooldown::CooldownStatus;
pub use diagnostics::{
    FatigueAdjustedItem, FatigueBreakdown, FatigueDiagnostics, PoolReplenishStatus,
    RelaxationLevel,
};
pub use engine::{FatigueEngine, FatigueResult};
pub use exposure::ExposureKind;

use crate::recommendations::models::{BezdnaArtistId, BezdnaTrackId, RecommendationCandidate};

/// Phase 1 FoundationEngine trait boundary.
pub trait FatiguePolicy: Send + Sync {
    fn is_track_fatigued(&self, track_id: &BezdnaTrackId) -> bool;
    fn artist_repeat_penalty(&self, artist_id: &BezdnaArtistId) -> f64;
    fn filter_or_penalize(
        &self,
        candidates: Vec<RecommendationCandidate>,
    ) -> Vec<RecommendationCandidate>;
}

/// Phase 1 pass-through fatigue policy.
#[derive(Debug, Default, Clone)]
pub struct PassthroughFatiguePolicy;

impl FatiguePolicy for PassthroughFatiguePolicy {
    fn is_track_fatigued(&self, _track_id: &BezdnaTrackId) -> bool {
        false
    }

    fn artist_repeat_penalty(&self, _artist_id: &BezdnaArtistId) -> f64 {
        0.0
    }

    fn filter_or_penalize(
        &self,
        candidates: Vec<RecommendationCandidate>,
    ) -> Vec<RecommendationCandidate> {
        candidates
    }
}
