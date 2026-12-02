//! Fatigue Engine boundary (Phase 1 stub/interface).
//!
//! Phase 2 will implement repeat-control, cooldowns, and session fatigue decay
//! over `ListeningEvent` and `ArtistStats`.

use crate::recommendations::models::{BezdnaArtistId, BezdnaTrackId, RecommendationCandidate};

/// Evaluates repetition / fatigue penalties for candidate tracks.
pub trait FatiguePolicy: Send + Sync {
    fn is_track_fatigued(&self, track_id: &BezdnaTrackId) -> bool;
    fn artist_repeat_penalty(&self, artist_id: &BezdnaArtistId) -> f64;
    fn filter_or_penalize(&self, candidates: Vec<RecommendationCandidate>) -> Vec<RecommendationCandidate>;
}

/// Phase 1 pass-through fatigue policy (no algorithmic filtering yet).
#[derive(Debug, Default, Clone)]
pub struct PassthroughFatiguePolicy;

impl FatiguePolicy for PassthroughFatiguePolicy {
    fn is_track_fatigued(&self, _track_id: &BezdnaTrackId) -> bool {
        false
    }

    fn artist_repeat_penalty(&self, _artist_id: &BezdnaArtistId) -> f64 {
        0.0
    }

    fn filter_or_penalize(&self, candidates: Vec<RecommendationCandidate>) -> Vec<RecommendationCandidate> {
        candidates
    }
}
