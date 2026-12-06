/*! Diagnostics for Infinite Dive Controller. */

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::recommendations::dive::state::DiveState;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SourceEligibility {
    pub pool: usize,
    pub after_queue_and_cooldown: usize,
    pub after_language: usize,
    pub after_fatigue: usize,
    pub discovery_selected: usize,
    pub discovery_rejected: usize,
    pub inserted: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EligibilityDiagnostics {
    pub raw: usize,
    pub requested: usize,
    pub queue_excluded: usize,
    pub cooldown_excluded: usize,
    pub after_queue_and_cooldown: usize,
    pub after_ranking: usize,
    pub after_language: usize,
    pub after_fatigue: usize,
    pub discovery_eligible: usize,
    #[serde(default)]
    pub remaining_eligible: usize,
    #[serde(default)]
    pub language_excluded: usize,
    #[serde(default)]
    pub language_pending: usize,
    #[serde(default)]
    pub language_confirmed_mismatch: usize,
    #[serde(default)]
    pub language_inconclusive: usize,
    #[serde(default)]
    pub context_or_relevance_rejected: usize,
    pub inserted: usize,
    pub anchor_language_blocked: bool,
    #[serde(default)]
    pub artist_diversity_rejected: usize,
    #[serde(default)]
    pub starvation_reason: Option<String>,
    #[serde(default)]
    pub sources: BTreeMap<String, SourceEligibility>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiveDiagnostics {
    pub state: Option<DiveState>,
    pub generation_id: u64,
    pub pool_remaining: usize,
    pub buffer_len: usize,
    pub manual_queue_len: usize,
    pub played_history_len: usize,
    pub refill_count: usize,
    pub stale_tasks_cancelled: usize,
    pub duplicate_count: usize,
    pub manual_queue_mutations: usize,
    pub buffer_starvation_count: usize,
    pub total_api_requests: usize,
    pub cache_hit_rate: Option<f64>,
    pub last_refill_latency_ms: Option<u64>,
    #[serde(default)]
    pub eligibility: EligibilityDiagnostics,
}
