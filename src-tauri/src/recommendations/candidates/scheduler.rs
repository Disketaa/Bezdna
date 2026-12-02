//! Budgeted async scheduler with concurrency limits, timeouts,
//! quota redistribution, single-flight deduplication, and cancellation.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, Semaphore};

use crate::recommendations::candidates::cache::CandidatePoolCache;
use crate::recommendations::candidates::diagnostics::SourceContribution;
use crate::recommendations::candidates::pool::PooledCandidate;
use crate::recommendations::candidates::strategies::{CandidateStrategy, StrategyContext};
use crate::recommendations::providers::RegisteredProvider;

#[derive(Debug, Clone)]
pub struct SchedulerConfig {
    pub target_pool_size: usize,
    pub max_concurrency: usize,
    pub request_budget: usize,
    pub per_request_timeout_ms: u64,
}

fn scoped_cache_key(provider: &str, target_count: usize, key: &str) -> String {
    serde_json::to_string(&(provider, target_count, key))
        .expect("cache key serialization cannot fail")
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            target_pool_size: 150,
            max_concurrency: 4,
            request_budget: 20,
            per_request_timeout_ms: 4_000,
        }
    }
}

/// Tracks in-flight cache keys so identical concurrent requests wait instead
/// of issuing duplicate provider calls.
#[derive(Default)]
pub struct SingleFlight {
    in_flight: Mutex<HashMap<String, Arc<Notify>>>,
}

impl SingleFlight {
    pub async fn enter(&self, key: &str) -> Option<Arc<Notify>> {
        let notify_existing = {
            let mut guard = self.in_flight.lock().ok()?;
            if let Some(n) = guard.get(key) {
                Some(Arc::clone(n))
            } else {
                guard.insert(key.to_string(), Arc::new(Notify::new()));
                None
            }
        };
        if let Some(n) = notify_existing {
            n.notified().await;
            None
        } else {
            self.in_flight.lock().ok().and_then(|g| g.get(key).cloned())
        }
    }

    pub fn leave(&self, key: &str) {
        if let Ok(mut guard) = self.in_flight.lock() {
            if let Some(n) = guard.remove(key) {
                n.notify_waiters();
            }
        }
    }
}

pub async fn run_strategies_scheduled(
    strategies: &[Arc<dyn CandidateStrategy>],
    provider: Arc<RegisteredProvider>,
    ctx: Arc<StrategyContext>,
    cache: Arc<CandidatePoolCache>,
    single_flight: Arc<SingleFlight>,
    cfg: &SchedulerConfig,
    cancel: &Arc<AtomicBool>,
) -> (Vec<PooledCandidate>, Vec<SourceContribution>, bool) {
    let caps = provider.recommendations.capabilities();
    let supported: Vec<&Arc<dyn CandidateStrategy>> = strategies
        .iter()
        .filter(|s| s.is_supported(&caps))
        .collect();

    if supported.is_empty() || cancel.load(Ordering::Acquire) {
        return (Vec::new(), Vec::new(), false);
    }

    // Redistribute quotas across supported strategies so unavailable sources
    // transfer their share to available strategies.
    let share_sum: f64 = supported
        .iter()
        .map(|s| s.default_share().max(0.0))
        .sum::<f64>()
        .max(1e-6);

    let sem = Arc::new(Semaphore::new(cfg.max_concurrency.max(1)));
    let budget_used = Arc::new(AtomicUsize::new(0));
    let timeout = Duration::from_millis(cfg.per_request_timeout_ms.max(100));

    let mut handles = Vec::with_capacity(supported.len());
    for strat in supported {
        let share = strat.default_share() / share_sum;
        let target_count = ((cfg.target_pool_size as f64) * share).ceil().max(5.0) as usize;
        let strat = Arc::clone(strat);
        let provider = Arc::clone(&provider);
        let ctx = Arc::clone(&ctx);
        let cache = Arc::clone(&cache);
        let single_flight = Arc::clone(&single_flight);
        let sem = Arc::clone(&sem);
        let budget_used = Arc::clone(&budget_used);
        let cancel = Arc::clone(cancel);
        let max_budget = cfg.request_budget;

        handles.push(async move {
            if cancel.load(Ordering::Acquire) {
                return (
                    Vec::new(),
                    SourceContribution {
                        strategy: strat.name().to_string(),
                        quota_share: share,
                        target_count,
                        raw_count: 0,
                        latency_ms: 0,
                        api_requests: 0,
                        cache_hit: false,
                        error: Some("cancelled".into()),
                    },
                    false,
                );
            }

            let cache_key = strat
                .cache_key(&ctx)
                .map(|key| scoped_cache_key(provider.id, target_count, &key));
            if let Some(ref ck) = cache_key {
                if let Some(cached) = cache.get(&ck) {
                    let raw_count = cached.len();
                    return (
                        cached,
                        SourceContribution {
                            strategy: strat.name().to_string(),
                            quota_share: share,
                            target_count,
                            raw_count,
                            latency_ms: 0,
                            api_requests: 0,
                            cache_hit: true,
                            error: None,
                        },
                        false,
                    );
                }
                let _leader = single_flight.enter(&ck).await;
                if let Some(cached) = cache.get(&ck) {
                    single_flight.leave(&ck);
                    let raw_count = cached.len();
                    return (
                        cached,
                        SourceContribution {
                            strategy: strat.name().to_string(),
                            quota_share: share,
                            target_count,
                            raw_count,
                            latency_ms: 0,
                            api_requests: 0,
                            cache_hit: true,
                            error: None,
                        },
                        false,
                    );
                }
            }

            if budget_used.fetch_add(1, Ordering::AcqRel) >= max_budget {
                if let Some(ref ck) = cache_key {
                    single_flight.leave(ck);
                }
                return (
                    Vec::new(),
                    SourceContribution {
                        strategy: strat.name().to_string(),
                        quota_share: share,
                        target_count,
                        raw_count: 0,
                        latency_ms: 0,
                        api_requests: 0,
                        cache_hit: false,
                        error: Some("request budget exhausted".into()),
                    },
                    true,
                );
            }

            let _permit = sem.acquire().await;
            let t0 = Instant::now();
            let exec_res =
                tokio::time::timeout(timeout, strat.execute(&provider, &ctx, target_count)).await;
            let latency_ms = t0.elapsed().as_millis() as u64;

            if let Some(ck) = cache_key {
                if let Ok(Ok(ref out)) = exec_res {
                    cache.put(ck.clone(), out.candidates.clone());
                }
                single_flight.leave(&ck);
            }

            match exec_res {
                Ok(Ok(out)) => {
                    let count = out.candidates.len();
                    (
                        out.candidates,
                        SourceContribution {
                            strategy: strat.name().to_string(),
                            quota_share: share,
                            target_count,
                            raw_count: count,
                            latency_ms,
                            api_requests: out.api_requests,
                            cache_hit: false,
                            error: None,
                        },
                        false,
                    )
                }
                Ok(Err(err)) => (
                    Vec::new(),
                    SourceContribution {
                        strategy: strat.name().to_string(),
                        quota_share: share,
                        target_count,
                        raw_count: 0,
                        latency_ms,
                        api_requests: 1,
                        cache_hit: false,
                        error: Some(err.to_string()),
                    },
                    true,
                ),
                Err(_) => (
                    Vec::new(),
                    SourceContribution {
                        strategy: strat.name().to_string(),
                        quota_share: share,
                        target_count,
                        raw_count: 0,
                        latency_ms,
                        api_requests: 1,
                        cache_hit: false,
                        error: Some("timeout".into()),
                    },
                    true,
                ),
            }
        });
    }

    let results = futures_util_join_all(handles).await;
    let mut all = Vec::new();
    let mut contribs = Vec::new();
    let mut degraded = false;
    let mut seen_keys = HashSet::new();

    for (items, c, deg) in results {
        degraded |= deg;
        for item in items {
            seen_keys.insert(item.track.canonical_key.clone());
            all.push(item);
        }
        contribs.push(c);
    }

    (all, contribs, degraded)
}

async fn futures_util_join_all<F, T>(futs: Vec<F>) -> Vec<T>
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let mut handles = Vec::with_capacity(futs.len());
    for f in futs {
        handles.push(tokio::spawn(f));
    }
    let mut out = Vec::with_capacity(handles.len());
    for h in handles {
        if let Ok(v) = h.await {
            out.push(v);
        }
    }
    out
}

#[cfg(test)]
mod cache_key_tests {
    use super::scoped_cache_key;

    #[test]
    fn scopes_keys_by_provider_and_quota_without_ambiguity() {
        let key = scoped_cache_key("mock", 10, "artist");
        assert_eq!(key, scoped_cache_key("mock", 10, "artist"));
        assert_ne!(key, scoped_cache_key("other", 10, "artist"));
        assert_ne!(key, scoped_cache_key("mock", 20, "artist"));
        assert_ne!(
            scoped_cache_key("a", 1, "b:2"),
            scoped_cache_key("a:1", 2, "b")
        );
    }
}
