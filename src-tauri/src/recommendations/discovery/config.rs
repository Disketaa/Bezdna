/*! Configuration for Discovery Engine. */

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoveryConfig {
    /** Minimum relevance floor for experimental / unexplored discoveries. */
    pub min_experimental_relevance: f64,
    /** Minimum relevance floor for any discovery candidate. */
    pub min_discovery_relevance: f64,

    /** Minimum context compatibility for automatic selection when context evidence exists. */
    pub min_context_compatibility: f64,
    /** Candidates at or above this score are preferred over merely adjacent candidates. */
    pub preferred_context_compatibility: f64,
    /** Context evidence below this confidence is treated as uninformative. */
    pub min_context_confidence_for_gate: f64,

    pub artist_graph_max_depth: u8,
    pub artist_graph_cache_cap: usize,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            min_experimental_relevance: 0.35,
            min_discovery_relevance: 0.25,
            min_context_compatibility: 0.45,
            preferred_context_compatibility: 0.65,
            min_context_confidence_for_gate: 0.15,
            artist_graph_max_depth: 2,
            artist_graph_cache_cap: 512,
        }
    }
}
