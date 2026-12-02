//! Configuration for Infinite Wave Controller.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WaveConfig {
    /// Feature flag: when true, WaveController manages adaptive Wave playback;
    /// when false, legacy RecommendationEngine remains active.
    pub use_infinite_wave: bool,
    /// Target candidate pool size (100-300).
    pub target_pool_size: usize,
    /// Number of upcoming Wave tracks maintained in the queue buffer (3-5).
    pub buffer_size: usize,
    /// Async pool refill threshold when viable candidates drop below this count.
    pub refill_threshold: usize,
    /// Minimum seconds between automatic background refills to prevent API storms.
    pub min_refill_cooldown_secs: i64,
    /// Maximum retries on transient refill failures.
    pub max_retries: u32,
    /// Base exponential backoff in milliseconds.
    pub base_backoff_ms: u64,
    /// Per-request timeout in milliseconds.
    pub request_timeout_ms: u64,
}

impl Default for WaveConfig {
    fn default() -> Self {
        Self {
            use_infinite_wave: false,
            target_pool_size: 150,
            buffer_size: 4,
            refill_threshold: 8,
            min_refill_cooldown_secs: 30,
            max_retries: 3,
            base_backoff_ms: 300,
            request_timeout_ms: 4_000,
        }
    }
}
