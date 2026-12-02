//! Evaluation metrics for the Bezdna Recommendation Engine Benchmark Framework.
//!
//! Uncomputed or algorithm-dependent metrics remain `None` until Phase 2+
//! algorithms are wired; no fabricated values are assigned.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::recommendations::models::RecommendationCandidate;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BenchmarkMetrics {
    pub genre_relevance: Option<f64>,
    pub artist_diversity: Option<f64>,
    pub track_diversity: Option<f64>,
    pub repeat_rate: Option<f64>,
    pub artist_repeat_rate: Option<f64>,
    pub novelty: Option<f64>,
    pub discovery_rate: Option<f64>,
    pub candidate_availability: Option<f64>,
    pub catalog_match_rate: Option<f64>,
    pub queue_refill_latency_ms: Option<u64>,
    pub api_requests_count: Option<usize>,
    pub cpu_time_ms: Option<f64>,
    pub ram_bytes: Option<u64>,
}

/// Computes strictly observable structural & operational metrics from a
/// candidate batch, without fabricating behavioral/taste scores.
pub fn observe_structural_metrics(
    candidates: &[RecommendationCandidate],
    latency_ms: u64,
    api_requests: usize,
) -> BenchmarkMetrics {
    if candidates.is_empty() {
        return BenchmarkMetrics {
            candidate_availability: Some(0.0),
            queue_refill_latency_ms: Some(latency_ms),
            api_requests_count: Some(api_requests),
            ..Default::default()
        };
    }

    let total = candidates.len() as f64;
    let unique_tracks: HashSet<&str> = candidates
        .iter()
        .map(|c| c.track.canonical_key.as_str())
        .collect();
    let unique_artists: HashSet<&str> = candidates
        .iter()
        .filter_map(|c| c.track.primary_artist_id().map(|id| id.0.as_str()))
        .collect();
    let playable_count = candidates.iter().filter(|c| c.playable).count() as f64;

    let track_div = unique_tracks.len() as f64 / total;
    let artist_div = unique_artists.len() as f64 / total;

    BenchmarkMetrics {
        genre_relevance: None,
        artist_diversity: Some(artist_div),
        track_diversity: Some(track_div),
        repeat_rate: Some(1.0 - track_div),
        artist_repeat_rate: Some(1.0 - artist_div),
        novelty: None,
        discovery_rate: None,
        candidate_availability: Some(playable_count / total),
        catalog_match_rate: None,
        queue_refill_latency_ms: Some(latency_ms),
        api_requests_count: Some(api_requests),
        cpu_time_ms: None,
        ram_bytes: None,
    }
}
