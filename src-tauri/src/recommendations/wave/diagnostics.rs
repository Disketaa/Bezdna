//! Diagnostics for Infinite Wave Controller.

use serde::{Deserialize, Serialize};

use crate::recommendations::wave::state::WaveState;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WaveDiagnostics {
    pub state: Option<WaveState>,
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
}
