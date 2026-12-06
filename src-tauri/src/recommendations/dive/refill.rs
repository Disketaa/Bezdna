/*! Async pool refill with bounded retries, exponential backoff, and cancellation. */

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::recommendations::candidates::diagnostics::CandidateEngineDiagnostics;
use crate::recommendations::candidates::engine::CatalogRecoveryCursor;
use crate::recommendations::candidates::pool::CandidatePool;
use crate::recommendations::candidates::strategies::RetrievalAdaptation;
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
    pub novel_eligible_count: usize,
    pub newly_exhausted_scopes: Vec<String>,
    pub paging: CatalogRecoveryCursor,
}

fn novel_key_count<'a>(keys: impl Iterator<Item = &'a str>, known_keys: &HashSet<String>) -> usize {
    keys.filter(|key| !known_keys.contains(*key))
        .collect::<HashSet<_>>()
        .len()
}

fn novel_eligible_key_count(
    pool: &CandidatePool,
    known_keys: &HashSet<String>,
    dislikes: &HashSet<String>,
) -> usize {
    pool.items
        .iter()
        .filter(|item| {
            let key = item.track.canonical_key.as_str();
            item.playable
                && !key.trim().is_empty()
                && !item.track.id.0.trim().is_empty()
                && !item.track.external_refs.is_empty()
                && !dislikes.contains(key)
                && !known_keys.contains(key)
        })
        .map(|item| item.track.canonical_key.as_str())
        .collect::<HashSet<_>>()
        .len()
}

fn refill_finished(novel_count: usize, attempt: u32, max_retries: u32) -> bool {
    novel_count > 0 || attempt >= max_retries
}

fn is_fatal_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("rate limit")
        || lower.contains("429")
        || lower.contains("auth")
        || lower.contains("401")
        || lower.contains("cancelled")
}

pub(crate) fn is_transient_error(err: &str) -> bool {
    !(is_fatal_error(err)
        || err.contains("budget exhausted")
        || err.contains("used unconstrained fallback"))
}

fn escalate_adaptation(adaptation: &mut RetrievalAdaptation) -> bool {
    let before = (
        adaptation.depth_level,
        adaptation.track_radio_max_seeds,
        adaptation.artist_radio_max_seeds,
        adaptation.similar_artists_max_requests,
        adaptation.catalog_max_pages,
    );
    adaptation.depth_level = (adaptation.depth_level + 1).min(2);
    adaptation.track_radio_max_seeds = adaptation.track_radio_max_seeds.max(2);
    adaptation.artist_radio_max_seeds = adaptation.artist_radio_max_seeds.max(3);
    adaptation.similar_artists_max_requests = adaptation.similar_artists_max_requests.max(7);
    adaptation.catalog_max_pages = adaptation.catalog_max_pages.max(3);
    let after = (
        adaptation.depth_level,
        adaptation.track_radio_max_seeds,
        adaptation.artist_radio_max_seeds,
        adaptation.similar_artists_max_requests,
        adaptation.catalog_max_pages,
    );
    before != after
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
    paging: CatalogRecoveryCursor,
    russian_radio: bool,
    retrieval_budget: usize,
) -> Option<RefillOutcome> {
    let adaptation = if !known_keys.is_empty() {
        RetrievalAdaptation {
            depth_level: 1,
            ..RetrievalAdaptation::default()
        }
    } else {
        RetrievalAdaptation::default()
    };
    execute_pool_refill_adaptive(
        candidate_engine,
        provider,
        snapshot,
        seed,
        session_id,
        generation_id,
        cfg,
        now,
        cancel,
        known_keys,
        paging,
        russian_radio,
        retrieval_budget,
        adaptation,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_pool_refill_adaptive(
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
    mut adaptation: RetrievalAdaptation,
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
    let mut newly_exhausted_scopes = Vec::new();
    let mut seen_exhausted = HashSet::new();

    loop {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let recovery = !known_keys.is_empty() || attempt > 0 || adaptation.depth_level >= 1;
        let (pool, mut diag) = candidate_engine
            .generate_pool_adaptive(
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
                recovery,
                &mut paging,
                russian_radio,
                adaptation.clone(),
            )
            .await;

        if cancel.load(Ordering::Acquire) {
            return None;
        }

        for contribution in &diag.contributions {
            for scope in &contribution.exhausted_scopes {
                if seen_exhausted.insert(scope.clone()) {
                    newly_exhausted_scopes.push(scope.clone());
                }
                adaptation.exhausted_scopes.insert(scope.clone());
            }
        }

        let novel_count = novel_key_count(
            pool.items
                .iter()
                .map(|item| item.track.canonical_key.as_str()),
            known_keys,
        );
        let novel_eligible_count =
            novel_eligible_key_count(&pool, known_keys, &snapshot.explicit_dislikes);
        let has_fatal_error = diag
            .contributions
            .iter()
            .filter_map(|c| c.error.as_deref())
            .any(is_fatal_error);
        let has_transient_error = diag
            .contributions
            .iter()
            .filter_map(|c| c.error.as_deref())
            .any(is_transient_error);

        let escalated = if novel_eligible_count == 0
            && !has_fatal_error
            && attempt < cfg.max_retries
            && budget.count() < budget.limit()
        {
            escalate_adaptation(&mut adaptation)
        } else {
            false
        };

        let should_stop = refill_finished(novel_eligible_count, attempt, cfg.max_retries)
            || budget.count() >= budget.limit()
            || has_fatal_error
            || (!has_transient_error && !escalated);

        if should_stop {
            previous_contributions.append(&mut diag.contributions);
            diag.contributions = previous_contributions;
            diag.total_api_requests = budget.count();
            return Some(RefillOutcome {
                generation_id,
                pool,
                diagnostics: diag,
                latency_ms: t0.elapsed().as_millis() as u64,
                novel_count,
                novel_eligible_count,
                newly_exhausted_scopes,
                paging,
            });
        }

        previous_contributions.append(&mut diag.contributions);
        attempt += 1;
        if has_transient_error {
            let backoff = cfg
                .base_backoff_ms
                .saturating_mul(1u64.checked_shl(attempt - 1).unwrap_or(u64::MAX));
            if !cancellable_backoff(Duration::from_millis(backoff.min(5_000)), cancel).await {
                return None;
            }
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
