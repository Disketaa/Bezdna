/*! Configuration for Discovery Engine. */

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoveryConfig {
    /** Soft target proportions over a sufficiently long window. */
    pub share_familiar_track: f64,
    pub share_new_track_familiar_artist: f64,
    pub share_related_new_artist: f64,
    pub share_adjacent_genre: f64,
    pub share_experimental: f64,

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

    /** Adaptive exploration bounds (fraction of non-familiar-track recommendations). */
    pub min_exploration_ratio: f64,
    pub max_exploration_ratio: f64,
    pub base_exploration_ratio: f64,

    /** Progressive Artist Discovery: positive reactions needed before graduating
    an artist from NewArtist to FamiliarArtist. */
    pub artist_adoption_threshold: u32,
    pub artist_graph_max_depth: u8,
    pub artist_graph_cache_cap: usize,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            share_familiar_track: 0.30,
            share_new_track_familiar_artist: 0.35,
            share_related_new_artist: 0.25,
            share_adjacent_genre: 0.08,
            share_experimental: 0.02,
            min_experimental_relevance: 0.35,
            min_discovery_relevance: 0.25,
            min_context_compatibility: 0.45,
            preferred_context_compatibility: 0.65,
            min_context_confidence_for_gate: 0.15,
            min_exploration_ratio: 0.10,
            max_exploration_ratio: 0.60,
            base_exploration_ratio: 0.35,
            artist_adoption_threshold: 2,
            artist_graph_max_depth: 2,
            artist_graph_cache_cap: 512,
        }
    }
}
