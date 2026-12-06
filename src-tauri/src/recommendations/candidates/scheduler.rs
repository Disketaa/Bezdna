/*! Budgeted async scheduler with concurrency limits, timeouts,
quota redistribution, single-flight deduplication, and cancellation. */

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, Semaphore};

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

/** Tracks in-flight cache keys so identical concurrent requests wait instead
of issuing duplicate provider calls. */
#[derive(Default)]
pub struct SingleFlight {
    in_flight: Mutex<HashMap<String, Weak<AsyncMutex<()>>>>,
}

impl SingleFlight {
    async fn enter(&self, key: &str) -> OwnedMutexGuard<()> {
        let lock = {
            let mut guard = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            guard.retain(|_, lock| lock.strong_count() > 0);
            match guard.get(key).and_then(Weak::upgrade) {
                Some(lock) => lock,
                None => {
                    let lock = Arc::new(AsyncMutex::new(()));
                    guard.insert(key.to_string(), Arc::downgrade(&lock));
                    lock
                }
            }
        };
        lock.lock_owned().await
    }
}

fn eligible(candidate: &PooledCandidate, blocked_keys: &HashSet<String>) -> bool {
    candidate.playable
        && !candidate.track.canonical_key.trim().is_empty()
        && !candidate.track.id.0.trim().is_empty()
        && !candidate.track.external_refs.is_empty()
        && !blocked_keys.contains(&candidate.track.canonical_key)
}

fn has_novel_eligible(
    items: &[PooledCandidate],
    known: &HashSet<String>,
    blocked: &HashSet<String>,
) -> bool {
    items
        .iter()
        .any(|item| eligible(item, blocked) && !known.contains(&item.track.canonical_key))
}

fn finish(
    mut items: Vec<PooledCandidate>,
    mut contribution: SourceContribution,
    known: &HashSet<String>,
    blocked: &HashSet<String>,
    recovery: bool,
    target_scopes: &[String],
) -> (Vec<PooledCandidate>, SourceContribution) {
    contribution.raw_count = items.len();
    let mut seen = HashSet::new();
    let mut novel = HashSet::new();
    let mut eligible_keys = HashSet::new();
    let mut novel_eligible = HashSet::new();
    let mut novel_eligible_refs: HashSet<String> = HashSet::new();
    for item in &items {
        let key = &item.track.canonical_key;
        if key.trim().is_empty() {
            continue;
        }
        if known.contains(key) {
            seen.insert(key);
        } else if !key.trim().is_empty() {
            novel.insert(key);
        }
        if eligible(item, blocked) {
            eligible_keys.insert(key);
            if !known.contains(key) {
                novel_eligible.insert(key);
                if let Some(seed_ref) = &item.primary_origin.seed_ref {
                    novel_eligible_refs.insert(seed_ref.clone());
                }
                for origin in &item.all_origins {
                    if let Some(seed_ref) = &origin.seed_ref {
                        novel_eligible_refs.insert(seed_ref.clone());
                    }
                }
            }
        }
    }
    contribution.seen_count = seen.len();
    contribution.novel_count = novel.len();
    contribution.eligible_count = eligible_keys.len();
    contribution.novel_eligible_count = novel_eligible.len();
    if !contribution.cache_hit && contribution.error.is_none() && contribution.api_requests > 0 {
        let truncated = contribution.raw_count >= contribution.target_count;
        for scope in target_scopes {
            let exhausted = if scope.starts_with("personal_wave:") || scope == "new_releases" {
                contribution.novel_eligible_count == 0 && !truncated
            } else if let Some((_, id)) = scope.split_once(':') {
                !novel_eligible_refs.contains(id) && (!truncated || target_scopes.len() > 1)
            } else {
                contribution.novel_eligible_count == 0 && !truncated
            };
            if exhausted {
                contribution.exhausted_scopes.push(scope.clone());
            }
        }
    }
    if recovery {
        items.retain(|item| !known.contains(&item.track.canonical_key));
    }
    (items, contribution)
}

#[allow(clippy::too_many_arguments)]
pub async fn run_strategies_scheduled(
    strategies: &[Arc<dyn CandidateStrategy>],
    provider: Arc<RegisteredProvider>,
    ctx: Arc<StrategyContext>,
    cache: Arc<CandidatePoolCache>,
    single_flight: Arc<SingleFlight>,
    cfg: &SchedulerConfig,
    cancel: &Arc<AtomicBool>,
    known_keys: Arc<HashSet<String>>,
    blocked_keys: Arc<HashSet<String>>,
    recovery: bool,
) -> (Vec<PooledCandidate>, Vec<SourceContribution>, bool) {
    let caps = provider.recommendations.capabilities();
    let supported: Vec<&Arc<dyn CandidateStrategy>> = strategies
        .iter()
        .filter(|s| s.is_supported(&caps))
        .collect();

    if supported.is_empty() || cancel.load(Ordering::Acquire) {
        return (Vec::new(), Vec::new(), false);
    }

    /* Redistribute quotas across supported strategies so unavailable sources
    transfer their share to available strategies. */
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
        let known_keys = Arc::clone(&known_keys);
        let blocked_keys = Arc::clone(&blocked_keys);
        let max_budget = cfg.request_budget;

        handles.push(async move {
            let mut contribution = SourceContribution {
                strategy: strat.name().to_string(),
                quota_share: share,
                target_count,
                raw_count: 0,
                seen_count: 0,
                novel_count: 0,
                eligible_count: 0,
                novel_eligible_count: 0,
                latency_ms: 0,
                api_requests: 0,
                cache_hit: false,
                cache_refresh: false,
                exhausted_scopes: Vec::new(),
                error: None,
            };
            if cancel.load(Ordering::Acquire) {
                contribution.error = Some("cancelled".into());
                return (Vec::new(), contribution, false);
            }
            if strat.all_scopes_exhausted(&ctx, provider.id) {
                return (Vec::new(), contribution, false);
            }
            let target_scopes = strat.target_scopes(&ctx, provider.id);

            let cache_key = strat
                .cache_key(&ctx)
                .map(|key| scoped_cache_key(provider.id, target_count, &key));
            let mut bypassed_cache = false;
            let _flight = if let Some(ref ck) = cache_key {
                if let Some(cached) = cache.get(ck) {
                    if !recovery || has_novel_eligible(&cached, &known_keys, &blocked_keys) {
                        contribution.cache_hit = true;
                        let (items, contribution) = finish(
                            cached,
                            contribution,
                            &known_keys,
                            &blocked_keys,
                            recovery,
                            &target_scopes,
                        );
                        return (items, contribution, false);
                    }
                    bypassed_cache = true;
                }
                let guard = single_flight.enter(ck).await;
                if let Some(cached) = cache.get(ck) {
                    if !recovery || has_novel_eligible(&cached, &known_keys, &blocked_keys) {
                        contribution.cache_hit = true;
                        let (items, contribution) = finish(
                            cached,
                            contribution,
                            &known_keys,
                            &blocked_keys,
                            recovery,
                            &target_scopes,
                        );
                        return (items, contribution, false);
                    }
                    bypassed_cache = true;
                }
                Some(guard)
            } else {
                None
            };

            if cancel.load(Ordering::Acquire) {
                contribution.error = Some("cancelled".into());
                return (Vec::new(), contribution, false);
            }

            if budget_used.fetch_add(1, Ordering::AcqRel) >= max_budget {
                contribution.error = Some("request budget exhausted".into());
                return (Vec::new(), contribution, true);
            }

            let _permit = sem.acquire().await;
            contribution.cache_refresh = bypassed_cache;
            let t0 = Instant::now();
            let call_count = Arc::new(AtomicUsize::new(0));
            let exec_res = crate::recommendations::candidates::budget::count_strategy_calls(
                Arc::clone(&call_count),
                tokio::time::timeout(timeout, strat.execute(&provider, &ctx, target_count)),
            )
            .await;
            let counted_calls = provider
                .recommendations
                .call_budget_instrumented()
                .then(|| call_count.load(Ordering::Relaxed));
            let latency_ms = t0.elapsed().as_millis() as u64;

            if let Some(ck) = cache_key {
                if let Ok(Ok(ref out)) = exec_res {
                    if strat.cacheable(&ctx, out) && !cancel.load(Ordering::Acquire) {
                        cache.put(ck.clone(), out.candidates.clone());
                    }
                }
            }

            contribution.latency_ms = latency_ms;
            match exec_res {
                Ok(Ok(out)) => {
                    contribution.api_requests = counted_calls.unwrap_or(out.api_requests);
                    contribution.error = out.error;
                    let degraded = contribution.error.is_some();
                    let (items, contribution) = finish(
                        out.candidates,
                        contribution,
                        &known_keys,
                        &blocked_keys,
                        recovery,
                        &target_scopes,
                    );
                    (items, contribution, degraded)
                }
                Ok(Err(err)) => {
                    contribution.api_requests = counted_calls.unwrap_or(1);
                    contribution.error = Some(err.to_string());
                    (Vec::new(), contribution, true)
                }
                Err(_) => {
                    contribution.api_requests = counted_calls.unwrap_or(1);
                    contribution.error = Some("timeout".into());
                    (Vec::new(), contribution, true)
                }
            }
        });
    }

    let results = futures_util_join_all(handles).await;
    let mut all = Vec::new();
    let mut contribs = Vec::new();
    let mut degraded = false;

    for (items, c, deg) in results {
        degraded |= deg;
        all.extend(items);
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
    use super::*;
    use crate::recommendations::candidates::strategies::{wrap_tracks, StrategyOutput};
    use crate::recommendations::error::RecommendationError;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
    use crate::recommendations::models::CandidateSourceKind;
    use crate::recommendations::providers::{mock::MockMusicProvider, ProviderCapabilities};

    struct TestStrategy {
        output: Vec<PooledCandidate>,
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl CandidateStrategy for TestStrategy {
        fn name(&self) -> &'static str {
            "test"
        }
        fn default_share(&self) -> f64 {
            1.0
        }
        fn is_supported(&self, _: &ProviderCapabilities) -> bool {
            true
        }
        fn cache_key(&self, _: &StrategyContext) -> Option<String> {
            Some("test".into())
        }
        async fn execute(
            &self,
            _: &RegisteredProvider,
            _: &StrategyContext,
            _: usize,
        ) -> Result<StrategyOutput, RecommendationError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            Ok(StrategyOutput {
                candidates: self.output.clone(),
                api_requests: 1,
                error: None,
            })
        }
    }

    fn candidates() -> Vec<PooledCandidate> {
        wrap_tracks(
            offline_catalog_tracks(),
            "mock",
            CandidateSourceKind::ArtistPopular,
            None,
            None,
            None,
            1,
        )
    }

    async fn run(
        strategy: Arc<TestStrategy>,
        cache: Arc<CandidatePoolCache>,
        flight: Arc<SingleFlight>,
        known: HashSet<String>,
        blocked: HashSet<String>,
        recovery: bool,
        budget: usize,
    ) -> (Vec<PooledCandidate>, Vec<SourceContribution>, bool) {
        let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: "mock",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        });
        let ctx = Arc::new(StrategyContext {
            session_id: "test".into(),
            seed_tracks: vec![],
            seed_artists: vec![],
            seed_genres: vec![],
            expanded_artists: vec![],
            russian_radio: false,
            now: 1,
            adaptation: Default::default(),
        });
        let strategies: Vec<Arc<dyn CandidateStrategy>> = vec![strategy];
        let config = SchedulerConfig {
            target_pool_size: 5,
            request_budget: budget,
            ..Default::default()
        };
        run_strategies_scheduled(
            &strategies,
            provider,
            ctx,
            cache,
            flight,
            &config,
            &Arc::new(AtomicBool::new(false)),
            Arc::new(known),
            Arc::new(blocked),
            recovery,
        )
        .await
    }

    #[tokio::test]
    async fn recovery_refreshes_seen_cache_and_preserves_full_response() {
        let items = candidates();
        let known = HashSet::from([items[0].track.canonical_key.clone()]);
        let strategy = Arc::new(TestStrategy {
            output: vec![items[0].clone(), items[1].clone(), items[1].clone()],
            calls: AtomicUsize::new(0),
        });
        let cache = Arc::new(CandidatePoolCache::default());
        let flight = Arc::new(SingleFlight::default());
        cache.put(scoped_cache_key("mock", 5, "test"), vec![items[0].clone()]);
        let (out, diag, degraded) = run(
            strategy.clone(),
            cache.clone(),
            flight.clone(),
            known.clone(),
            HashSet::new(),
            true,
            1,
        )
        .await;
        assert!(!degraded);
        assert_eq!(out.len(), 2);
        assert_eq!(
            (
                diag[0].raw_count,
                diag[0].seen_count,
                diag[0].novel_count,
                diag[0].eligible_count
            ),
            (3, 1, 1, 2)
        );
        assert_eq!(diag[0].novel_eligible_count, 1);
        assert!(diag[0].cache_refresh && !diag[0].cache_hit);
        assert_eq!(diag[0].api_requests, 1);
        assert_eq!(
            cache
                .get(&scoped_cache_key("mock", 5, "test"))
                .unwrap()
                .len(),
            3
        );
        let (out, diag, _) = run(
            strategy.clone(),
            cache,
            flight,
            known,
            HashSet::new(),
            false,
            0,
        )
        .await;
        assert_eq!(out.len(), 3);
        assert!(diag[0].cache_hit);
        assert_eq!(strategy.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn partial_novel_cache_keeps_duplicates_and_reports_retrieval_counts() {
        let items = candidates();
        let mut unavailable = items[2].clone();
        unavailable.playable = false;
        let known = HashSet::from([items[0].track.canonical_key.clone()]);
        let blocked = HashSet::from([items[2].track.canonical_key.clone()]);
        let strategy = Arc::new(TestStrategy {
            output: vec![],
            calls: AtomicUsize::new(0),
        });
        let cache = Arc::new(CandidatePoolCache::default());
        cache.put(
            scoped_cache_key("mock", 5, "test"),
            vec![
                items[0].clone(),
                items[1].clone(),
                items[1].clone(),
                unavailable,
            ],
        );
        let (out, diag, degraded) = run(
            strategy.clone(),
            cache,
            Arc::new(SingleFlight::default()),
            known,
            blocked,
            true,
            0,
        )
        .await;
        assert!(!degraded);
        assert_eq!(out.len(), 3);
        assert_eq!(
            (
                diag[0].raw_count,
                diag[0].seen_count,
                diag[0].novel_count,
                diag[0].eligible_count
            ),
            (4, 1, 2, 2)
        );
        assert_eq!(diag[0].novel_eligible_count, 1);
        assert!(diag[0].cache_hit && !diag[0].cache_refresh);
        assert_eq!(strategy.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn budget_blocks_refresh_and_concurrent_cache_misses_are_single_flight() {
        let items = candidates();
        let known = HashSet::from([items[0].track.canonical_key.clone()]);
        let strategy = Arc::new(TestStrategy {
            output: vec![items[1].clone()],
            calls: AtomicUsize::new(0),
        });
        let cache = Arc::new(CandidatePoolCache::default());
        let flight = Arc::new(SingleFlight::default());
        cache.put(scoped_cache_key("mock", 5, "test"), vec![items[0].clone()]);
        let (out, diag, degraded) = run(
            strategy.clone(),
            cache.clone(),
            flight.clone(),
            known.clone(),
            HashSet::new(),
            true,
            0,
        )
        .await;
        assert!(out.is_empty() && degraded);
        assert_eq!(diag[0].error.as_deref(), Some("request budget exhausted"));
        assert!(!diag[0].cache_refresh);
        let (a, b) = tokio::join!(
            run(
                strategy.clone(),
                cache.clone(),
                flight.clone(),
                known.clone(),
                HashSet::new(),
                true,
                1
            ),
            run(
                strategy.clone(),
                cache,
                flight,
                known,
                HashSet::new(),
                true,
                1
            ),
        );
        assert_eq!(strategy.calls.load(Ordering::SeqCst), 1);
        assert_eq!(a.0.len(), 1);
        assert_eq!(b.0.len(), 1);
        assert_ne!(a.1[0].cache_hit, b.1[0].cache_hit);
    }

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
