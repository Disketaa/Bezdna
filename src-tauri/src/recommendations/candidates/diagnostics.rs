/*! Diagnostics and source attribution for Candidate Engine. */

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceContribution {
    pub strategy: String,
    pub quota_share: f64,
    pub target_count: usize,
    pub raw_count: usize,
    #[serde(default)]
    pub seen_count: usize,
    #[serde(default)]
    pub novel_count: usize,
    #[serde(default)]
    pub eligible_count: usize,
    #[serde(default)]
    pub novel_eligible_count: usize,
    pub latency_ms: u64,
    pub api_requests: usize,
    pub cache_hit: bool,
    #[serde(default)]
    pub cache_refresh: bool,
    #[serde(default)]
    pub exhausted_scopes: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CandidateEngineDiagnostics {
    pub pool_size: usize,
    pub raw_count: usize,
    pub unique_track_count: usize,
    pub unique_artist_count: usize,
    pub duplicate_rate_before: f64,
    pub duplicate_rate_after: f64,
    pub source_overlap_count: usize,
    pub total_api_requests: usize,
    pub cache_hits: usize,
    pub cache_misses: usize,
    pub degraded: bool,
    pub contributions: Vec<SourceContribution>,
}
