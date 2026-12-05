/*! Async pool refill with bounded retries, exponential backoff, and cancellation. */

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::recommendations::candidates::diagnostics::CandidateEngineDiagnostics;
use crate::recommendations::candidates::engine::CatalogRecoveryCursor;
use crate::recommendations::candidates::pool::CandidatePool;
use crate::recommendations::candidates::CandidateEngine;
use crate::recommendations::dive::config::DiveConfig;
use crate::recommendations::dive::state::DiveSeedContext;
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::models::provider_for_track_id;
use crate::recommendations::providers::RegisteredProvider;

pub struct RefillOutcome {
    pub generation_id: u64,
    pub pool: CandidatePool,
    pub diagnostics: CandidateEngineDiagnostics,
    pub latency_ms: u64,
    pub novel_count: usize,
    pub paging: CatalogRecoveryCursor,
}

fn novel_key_count<'a>(keys: impl Iterator<Item = &'a str>, known_keys: &HashSet<String>) -> usize {
    keys.filter(|key| !known_keys.contains(*key))
        .collect::<HashSet<_>>()
        .len()
}

fn refill_finished(novel_count: usize, attempt: u32, max_retries: u32) -> bool {
    novel_count > 0 || attempt >= max_retries
}

async fn cancellable_backoff(duration: Duration, cancel: &AtomicBool) -> bool {
    let deadline = tokio::time::Instant::now() + duration;
    while !cancel.load(Ordering::Acquire) {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return true;
        }
        tokio::time::sleep(remaining.min(Duration::from_millis(50))).await;
    }
    false
}

fn anchor_track<'a>(
    seed: &'a DiveSeedContext,
    provider: &str,
) -> Option<&'a crate::recommendations::dive::state::DiveSeedTrack> {
    seed.track.as_ref().filter(|track| {
        let id = track.provider_track_id.as_str();
        id.split_once(':')
            .is_some_and(|(prefix, value)| !prefix.is_empty() && !value.trim().is_empty())
            && provider_for_track_id(id) == provider
    })
}

fn anchor_artist_ids<'a>(seed: &'a DiveSeedContext, provider: &str) -> &'a [String] {
    if seed.artist_provider() == Some(provider) {
        &seed.artist_ids
    } else {
        &[]
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_pool_refill(
    candidate_engine: &CandidateEngine,
    provider: Arc<RegisteredProvider>,
    snapshot: &UserTasteSnapshot,
    seed: DiveSeedContext,
    session_id: String,
    generation_id: u64,
    cfg: &DiveConfig,
    now: i64,
    cancel: &Arc<AtomicBool>,
    known_keys: &HashSet<String>,
    mut paging: CatalogRecoveryCursor,
    russian_radio: bool,
    retrieval_budget: usize,
) -> Option<RefillOutcome> {
    let t0 = Instant::now();
    let (provider, budget) = crate::recommendations::candidates::budget::with_provider_call_budget(
        (*provider).clone(),
        retrieval_budget,
        Arc::clone(cancel),
    );
    let provider = Arc::new(provider);
    let mut attempt = 0u32;
    let mut previous_contributions = Vec::new();

    loop {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let (pool, mut diag) = candidate_engine
            .generate_pool_for_recovery(
                Arc::clone(&provider),
                snapshot,
                anchor_track(&seed, provider.id)
                    .map(|track| (track.provider_track_id.clone(), track.label.clone())),
                seed.genre.clone(),
                anchor_artist_ids(&seed, provider.id),
                seed.artist_name.as_deref(),
                session_id.clone(),
                now,
                cancel,
                known_keys,
                !known_keys.is_empty() || attempt > 0,
                &mut paging,
                russian_radio,
            )
            .await;

        if cancel.load(Ordering::Acquire) {
            return None;
        }

        let novel_count = novel_key_count(
            pool.items
                .iter()
                .map(|item| item.track.canonical_key.as_str()),
            known_keys,
        );
        if refill_finished(novel_count, attempt, cfg.max_retries)
            || budget.count() >= budget.limit()
        {
            previous_contributions.append(&mut diag.contributions);
            diag.contributions = previous_contributions;
            diag.total_api_requests = budget.count();
            return Some(RefillOutcome {
                generation_id,
                pool,
                diagnostics: diag,
                latency_ms: t0.elapsed().as_millis() as u64,
                novel_count,
                paging,
            });
        }

        previous_contributions.append(&mut diag.contributions);
        attempt += 1;
        let backoff = cfg
            .base_backoff_ms
            .saturating_mul(1u64.checked_shl(attempt - 1).unwrap_or(u64::MAX));
        if !cancellable_backoff(Duration::from_millis(backoff.min(5_000)), cancel).await {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::dive::state::DiveSeedTrack;

    #[test]
    fn novelty_counts_unique_keys_not_known_to_the_caller() {
        let known = HashSet::from(["known".to_string()]);
        assert_eq!(novel_key_count([].into_iter(), &known), 0);
        assert_eq!(novel_key_count(["known", "known"].into_iter(), &known), 0);
        assert_eq!(
            novel_key_count(["known", "new", "new", "other"].into_iter(), &known),
            2
        );
        assert_eq!(known.len(), 1);
        assert_eq!(novel_key_count(["known"].into_iter(), &HashSet::new()), 1);
    }

    #[test]
    fn retries_are_bounded_by_novelty_and_retry_budget() {
        assert!(refill_finished(1, 0, 3));
        assert!(!refill_finished(0, 0, 3));
        assert!(!refill_finished(0, 2, 3));
        assert!(refill_finished(0, 3, 3));
        assert!(refill_finished(0, 0, 0));
    }

    #[tokio::test]
    async fn recovery_shares_provider_budget_across_expansion_and_retries() {
        use crate::recommendations::candidates::SchedulerConfig;
        use crate::recommendations::intelligence::ListeningIntelligenceEngine;
        use crate::recommendations::providers::mock::MockMusicProvider;
        let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: "mock",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock.clone(),
        });
        let engine = CandidateEngine::new(
            SchedulerConfig {
                request_budget: 2,
                ..Default::default()
            },
            Default::default(),
        );
        let snapshot = ListeningIntelligenceEngine::new(Default::default()).snapshot();
        let config = DiveConfig {
            max_retries: 5,
            ..Default::default()
        };
        let seed = DiveSeedContext {
            artist_ids: vec!["a1".into()],
            artist_provider: Some("mock".into()),
            ..Default::default()
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let result = execute_pool_refill(
            &engine,
            provider,
            &snapshot,
            seed,
            "test".into(),
            1,
            &config,
            1,
            &cancel,
            &HashSet::new(),
            CatalogRecoveryCursor::default(),
            false,
            2,
        )
        .await
        .unwrap();
        assert_eq!(mock.request_count(), 2);
        assert_eq!(result.diagnostics.total_api_requests, 2);
        assert_eq!(result.novel_count, 0);
    }

    #[tokio::test]
    async fn cancellation_interrupts_retry_backoff() {
        let cancel = Arc::new(AtomicBool::new(false));
        let token = Arc::clone(&cancel);
        let task =
            tokio::spawn(async move { cancellable_backoff(Duration::from_secs(5), &token).await });
        tokio::task::yield_now().await;
        cancel.store(true, Ordering::Release);
        assert!(!tokio::time::timeout(Duration::from_millis(500), task)
            .await
            .unwrap()
            .unwrap());
    }

    #[test]
    fn artist_ids_require_a_matching_explicit_track_provider() {
        let mut seed = DiveSeedContext {
            artist_ids: vec!["artist-1".into()],
            ..DiveSeedContext::default()
        };
        assert!(anchor_artist_ids(&seed, "yandex").is_empty());
        seed.artist_provider = Some("yandex".into());
        assert_eq!(anchor_artist_ids(&seed, "yandex"), seed.artist_ids);
        assert!(anchor_artist_ids(&seed, "soundcloud").is_empty());
        seed.artist_provider = None;
        for id in ["sc:123", "123", "ym:", ":123", "bzd:track:yandex:123"] {
            seed.track = Some(DiveSeedTrack {
                provider_track_id: id.into(),
                label: String::new(),
                artist: String::new(),
                title: String::new(),
                duration_ms: None,
                recording_mbid: None,
                tags: Vec::new(),
            });
            assert!(anchor_artist_ids(&seed, "yandex").is_empty(), "{id}");
            assert!(anchor_track(&seed, "yandex").is_none(), "{id}");
        }
        seed.track.as_mut().unwrap().provider_track_id = "ym:123".into();
        assert_eq!(anchor_artist_ids(&seed, "yandex"), seed.artist_ids);
        assert!(anchor_track(&seed, "yandex").is_some());
        assert!(anchor_artist_ids(&seed, "soundcloud").is_empty());
        assert!(anchor_track(&seed, "soundcloud").is_none());
        seed.track.as_mut().unwrap().provider_track_id = "mock:123".into();
        assert_eq!(anchor_artist_ids(&seed, "mock"), seed.artist_ids);
        assert!(anchor_track(&seed, "mock").is_some());
    }
}
