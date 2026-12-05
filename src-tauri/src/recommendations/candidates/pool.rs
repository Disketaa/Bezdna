/*! Candidate Pool data structures for Candidate Engine. */

use serde::{Deserialize, Serialize};

use crate::recommendations::models::{CandidateOrigin, TrackIdentity};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileAffinityLink {
    pub long_term_affinity: f64,
    pub short_term_affinity: f64,
    pub session_affinity: f64,
    pub matched_via: String,
    #[serde(default)]
    pub additional_similar_artist_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PooledCandidate {
    pub track: TrackIdentity,
    pub primary_origin: CandidateOrigin,
    pub all_origins: Vec<CandidateOrigin>,
    pub seed_label: Option<String>,
    pub fetched_at: i64,
    pub source_rank: usize,
    pub profile_link: Option<ProfileAffinityLink>,
    pub playable: bool,
    #[serde(default)]
    pub cache_hit: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CandidatePool {
    pub items: Vec<PooledCandidate>,
    pub target_size: usize,
    pub created_at: i64,
}
