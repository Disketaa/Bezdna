//! Async pool refill with bounded retries, exponential backoff, and cancellation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::recommendations::candidates::diagnostics::CandidateEngineDiagnostics;
use crate::recommendations::candidates::pool::CandidatePool;
use crate::recommendations::candidates::CandidateEngine;
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::providers::RegisteredProvider;
use crate::recommendations::wave::config::WaveConfig;
use crate::recommendations::wave::state::WaveSeedContext;

pub struct RefillOutcome {
    pub generation_id: u64,
    pub pool: CandidatePool,
    pub diagnostics: CandidateEngineDiagnostics,
    pub latency_ms: u64,
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_pool_refill(
    candidate_engine: &CandidateEngine,
    provider: Arc<RegisteredProvider>,
    snapshot: &UserTasteSnapshot,
    seed: WaveSeedContext,
    session_id: String,
    generation_id: u64,
    cfg: &WaveConfig,
    now: i64,
    cancel: &Arc<AtomicBool>,
) -> Option<RefillOutcome> {
    let t0 = Instant::now();
    let mut attempt = 0u32;

    loop {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let (pool, diag) = candidate_engine
            .generate_pool(
                Arc::clone(&provider),
                snapshot,
                seed.track
                    .as_ref()
                    .map(|track| (track.provider_track_id.clone(), track.label.clone())),
                seed.genre.clone(),
                session_id.clone(),
                now,
                cancel,
            )
            .await;

        if cancel.load(Ordering::Acquire) {
            return None;
        }

        if !pool.items.is_empty() || attempt >= cfg.max_retries {
            return Some(RefillOutcome {
                generation_id,
                pool,
                diagnostics: diag,
                latency_ms: t0.elapsed().as_millis() as u64,
            });
        }

        attempt += 1;
        let backoff = cfg.base_backoff_ms.saturating_mul(1u64 << (attempt - 1));
        tokio::time::sleep(Duration::from_millis(backoff.min(5_000))).await;
    }
}
