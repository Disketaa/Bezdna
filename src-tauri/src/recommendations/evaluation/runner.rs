//! Offline benchmark runner over `MockMusicProvider` and Phase 1 scenarios.

use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::recommendations::evaluation::fixtures::{
    offline_catalog_artists, offline_catalog_tracks,
};
use crate::recommendations::evaluation::metrics::{observe_structural_metrics, BenchmarkMetrics};
use crate::recommendations::evaluation::scenarios::{
    build_scenario, SimulationScenarioKind,
};
use crate::recommendations::models::RecommendationCandidate;
use crate::recommendations::providers::mock::MockMusicProvider;
use crate::recommendations::providers::RecommendationCandidateProvider;
use crate::recommendations::types::RadioMode;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioReport {
    pub scenario: String,
    pub description: String,
    pub candidate_count: usize,
    pub metrics: BenchmarkMetrics,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchmarkSuiteReport {
    pub provider: String,
    pub offline: bool,
    pub scenarios: Vec<ScenarioReport>,
}

pub struct BenchmarkRunner;

impl BenchmarkRunner {
    pub async fn run_offline_suite() -> BenchmarkSuiteReport {
        let mut reports = Vec::new();

        for &kind in SimulationScenarioKind::all() {
            let scenario = build_scenario(kind);
            let provider = MockMusicProvider::new(
                offline_catalog_tracks(),
                offline_catalog_artists(),
            );
            let req_before = provider.request_count();
            let started = Instant::now();

            let raw = match &scenario.request.context.mode {
                RadioMode::ForYou | RadioMode::DeepDiscovery { .. } => {
                    provider.personal_wave(scenario.request.limit).await
                }
                RadioMode::GenreRadio { genre } => {
                    provider.genre_radio(genre, scenario.request.limit).await
                }
                RadioMode::TrackRadio { track_id, .. } => {
                    let seed = track_id.as_deref().unwrap_or("mock:1");
                    provider.track_radio(seed, scenario.request.limit).await
                }
                RadioMode::ArtistRadio { .. } => {
                    let seed = scenario
                        .request
                        .context
                        .seed_artists
                        .first()
                        .and_then(|a| a.external_refs.first())
                        .map(|r| r.external_id.as_str())
                        .unwrap_or("a1");
                    provider.artist_radio(seed, scenario.request.limit).await
                }
            }
            .unwrap_or_default();

            let deduped = RecommendationCandidate::deduplicate(raw);
            let latency_ms = started.elapsed().as_millis() as u64;
            let api_reqs = provider.request_count().saturating_sub(req_before);
            let metrics = observe_structural_metrics(&deduped, latency_ms, api_reqs);

            reports.push(ScenarioReport {
                scenario: kind.name().to_string(),
                description: scenario.description.to_string(),
                candidate_count: deduped.len(),
                metrics,
            });
        }

        BenchmarkSuiteReport {
            provider: "mock".to_string(),
            offline: true,
            scenarios: reports,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_benchmark_suite_runs_all_scenarios() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let report = rt.block_on(BenchmarkRunner::run_offline_suite());
        assert!(report.offline);
        assert_eq!(report.scenarios.len(), 7);
        for s in &report.scenarios {
            assert!(s.candidate_count > 0, "scenario {} returned 0", s.scenario);
            assert!(s.metrics.api_requests_count.unwrap_or(0) >= 1);
            assert!(s.metrics.queue_refill_latency_ms.is_some());
            // Phase 1 does not fabricate taste/novelty scores
            assert!(s.metrics.novelty.is_none());
        }
    }
}
