//! Shared per-recovery budget for calls through the catalog and candidate traits.
//!
//! Each delegated call reserves one slot. Budget-aware transports charge every
//! additional HTTP attempt to the same recovery budget. Reuse the returned
//! provider across all attempts of one recovery.
//! New default trait methods must also be overridden here to avoid bypassing the
//! budget or delegation.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;

use crate::recommendations::error::RecommendationError;
use crate::recommendations::models::{ArtistIdentity, RecommendationCandidate, TrackIdentity};
use crate::recommendations::providers::{
    CatalogPage, CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider,
    RegisteredProvider,
};

tokio::task_local! {
    static STRATEGY_CALLS: Arc<AtomicUsize>;
    static HTTP_BUDGET: (Arc<ProviderCallBudget>, AtomicBool);
}

/** A provider call reserves its first attempt; every further HTTP request
consumes another slot from the same recovery budget. */
pub(crate) fn admit_http_attempt() -> Result<bool, RecommendationError> {
    match HTTP_BUDGET.try_with(|(budget, first)| {
        if first.swap(false, Ordering::AcqRel) {
            if budget.cancel.load(Ordering::Acquire) {
                return Err(RecommendationError::CallCancelled);
            }
            Ok(())
        } else {
            budget.admit("http")
        }
    }) {
        Ok(result) => result.map(|()| true),
        Err(_) => Ok(false),
    }
}

pub async fn count_strategy_calls<F: std::future::Future>(
    counter: Arc<AtomicUsize>,
    future: F,
) -> F::Output {
    STRATEGY_CALLS.scope(counter, future).await
}

/** Shared count of admitted calls and additional HTTP attempts, including failures. */
pub struct ProviderCallBudget {
    used: AtomicUsize,
    limit: usize,
    cancel: Arc<AtomicBool>,
}

impl ProviderCallBudget {
    async fn run<T>(
        self: &Arc<Self>,
        provider: &'static str,
        future: impl std::future::Future<Output = Result<T, RecommendationError>>,
    ) -> Result<T, RecommendationError> {
        self.admit(provider)?;
        HTTP_BUDGET
            .scope((Arc::clone(self), AtomicBool::new(true)), future)
            .await
    }
    pub fn count(&self) -> usize {
        self.used.load(Ordering::Acquire)
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    fn admit(&self, _provider: &'static str) -> Result<(), RecommendationError> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(RecommendationError::CallCancelled);
        }
        let mut used = self.used.load(Ordering::Acquire);
        loop {
            if used >= self.limit {
                return Err(RecommendationError::CallBudgetExhausted);
            }
            match self.used.compare_exchange_weak(
                used,
                used + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    let _ = STRATEGY_CALLS.try_with(|count| {
                        count.fetch_add(1, Ordering::Relaxed);
                    });
                    break;
                }
                Err(current) => used = current,
            }
        }
        Ok(())
    }
}

/// Wrap one registered provider for the entire recovery, including retries.
///
/// Metadata methods and the unchanged stream resolver are not budgeted. A zero
/// limit admits no calls. Cancellation is checked before admission; cancellation
/// racing with admission or an already-running call does not interrupt that call.
pub fn with_provider_call_budget(
    provider: RegisteredProvider,
    limit: usize,
    cancel: Arc<AtomicBool>,
) -> (RegisteredProvider, Arc<ProviderCallBudget>) {
    let budget = Arc::new(ProviderCallBudget {
        used: AtomicUsize::new(0),
        limit,
        cancel,
    });
    let wrapped = RegisteredProvider {
        id: provider.id,
        enabled: provider.enabled,
        catalog: Arc::new(BudgetCatalog {
            inner: provider.catalog,
            budget: Arc::clone(&budget),
        }),
        recommendations: Arc::new(BudgetCandidates {
            inner: provider.recommendations,
            budget: Arc::clone(&budget),
        }),
        resolver: provider.resolver,
    };
    (wrapped, budget)
}

struct BudgetCatalog {
    inner: Arc<dyn CatalogProvider>,
    budget: Arc<ProviderCallBudget>,
}

#[async_trait]
impl CatalogProvider for BudgetCatalog {
    fn provider_id(&self) -> &'static str {
        self.inner.provider_id()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }

    async fn search_tracks(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        self.budget
            .run(
                self.inner.provider_id(),
                self.inner.search_tracks(query, limit),
            )
            .await
    }

    async fn get_track(&self, id: &str) -> Result<Option<TrackIdentity>, RecommendationError> {
        self.budget
            .run(self.inner.provider_id(), self.inner.get_track(id))
            .await
    }

    async fn get_artist_popular(
        &self,
        id: &str,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        self.budget
            .run(self.inner.provider_id(), self.inner.get_artist_popular(id))
            .await
    }

    async fn get_artist_discography(
        &self,
        id: &str,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        self.budget
            .run(
                self.inner.provider_id(),
                self.inner.get_artist_discography(id),
            )
            .await
    }

    async fn get_artist_discography_page(
        &self,
        id: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<CatalogPage<Vec<TrackIdentity>>, RecommendationError> {
        self.budget
            .run(
                self.inner.provider_id(),
                self.inner.get_artist_discography_page(id, cursor, limit),
            )
            .await
    }

    async fn get_similar_artists(
        &self,
        id: &str,
    ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
        self.budget
            .run(self.inner.provider_id(), self.inner.get_similar_artists(id))
            .await
    }

    async fn get_new_releases(
        &self,
        limit: usize,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        self.budget
            .run(self.inner.provider_id(), self.inner.get_new_releases(limit))
            .await
    }

    async fn artist_monthly_listeners(&self, id: &str) -> Result<Option<u64>, RecommendationError> {
        self.budget
            .run(
                self.inner.provider_id(),
                self.inner.artist_monthly_listeners(id),
            )
            .await
    }
}

struct BudgetCandidates {
    inner: Arc<dyn RecommendationCandidateProvider>,
    budget: Arc<ProviderCallBudget>,
}

#[async_trait]
impl RecommendationCandidateProvider for BudgetCandidates {
    fn provider_id(&self) -> &'static str {
        self.inner.provider_id()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }
    fn genre_radio_station_id(&self, genre: &str) -> Option<String> {
        self.inner.genre_radio_station_id(genre)
    }

    fn supports_russian_radio(&self) -> bool {
        self.inner.supports_russian_radio()
    }

    fn call_budget_instrumented(&self) -> bool {
        true
    }

    async fn russian_track_radio(
        &self,
        id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.budget
            .run(
                self.inner.provider_id(),
                self.inner.russian_track_radio(id, limit),
            )
            .await
    }

    async fn russian_artist_radio(
        &self,
        id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.budget
            .run(
                self.inner.provider_id(),
                self.inner.russian_artist_radio(id, limit),
            )
            .await
    }

    async fn personal_wave(
        &self,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.budget
            .run(self.inner.provider_id(), self.inner.personal_wave(limit))
            .await
    }

    async fn track_radio(
        &self,
        id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.budget
            .run(self.inner.provider_id(), self.inner.track_radio(id, limit))
            .await
    }

    async fn artist_radio(
        &self,
        id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.budget
            .run(self.inner.provider_id(), self.inner.artist_radio(id, limit))
            .await
    }

    async fn genre_radio(
        &self,
        genre: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.budget
            .run(
                self.inner.provider_id(),
                self.inner.genre_radio(genre, limit),
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::providers::mock::MockMusicProvider;

    #[tokio::test]
    async fn repeated_http_attempts_share_the_recovery_budget() {
        let (_, budget, _, _) = setup(2);
        let result: Result<usize, RecommendationError> = budget
            .run("yandex", async {
                assert!(admit_http_attempt()?);
                assert!(admit_http_attempt()?);
                assert!(matches!(
                    admit_http_attempt(),
                    Err(RecommendationError::CallBudgetExhausted)
                ));
                Ok(2)
            })
            .await;
        assert_eq!(result.unwrap(), 2);
        assert_eq!(budget.count(), 2);
        assert!(!admit_http_attempt().unwrap());
    }

    fn setup(
        limit: usize,
    ) -> (
        RegisteredProvider,
        Arc<ProviderCallBudget>,
        Arc<MockMusicProvider>,
        Arc<AtomicBool>,
    ) {
        let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
        let cancel = Arc::new(AtomicBool::new(false));
        let provider = RegisteredProvider {
            id: "mock",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock.clone(),
        };
        let (provider, budget) = with_provider_call_budget(provider, limit, cancel.clone());
        (provider, budget, mock, cancel)
    }

    #[tokio::test]
    async fn all_methods_share_budget_and_preserve_metadata() {
        let (provider, budget, mock, _) = setup(12);
        assert_eq!(provider.id, "mock");
        assert!(provider.enabled);
        assert_eq!(provider.catalog.provider_id(), "mock");
        assert_eq!(provider.recommendations.provider_id(), "mock");
        assert_eq!(provider.catalog.capabilities(), mock.capabilities);
        assert_eq!(provider.recommendations.capabilities(), mock.capabilities);
        assert_eq!(
            provider.recommendations.genre_radio_station_id("unknown"),
            None
        );
        assert_eq!(budget.count(), 0);
        provider.catalog.search_tracks("x", 1).await.unwrap();
        provider.catalog.get_track("x").await.unwrap();
        provider.catalog.get_artist_popular("x").await.unwrap();
        provider.catalog.get_artist_discography("x").await.unwrap();
        assert!(matches!(
            provider.catalog.get_artist_discography_page("x", None, 1).await.unwrap(),
            CatalogPage::Page { items, next_cursor: None } if items.is_empty()
        ));
        provider.catalog.get_similar_artists("x").await.unwrap();
        provider.catalog.get_new_releases(1).await.unwrap();
        provider
            .catalog
            .artist_monthly_listeners("x")
            .await
            .unwrap();
        provider.recommendations.personal_wave(1).await.unwrap();
        provider.recommendations.track_radio("x", 1).await.unwrap();
        provider.recommendations.artist_radio("x", 1).await.unwrap();
        provider.recommendations.genre_radio("x", 1).await.unwrap();
        assert_eq!(budget.count(), 12);
        assert_eq!(budget.limit(), 12);
        assert_eq!(mock.request_count(), 12);
        assert!(matches!(
            provider.catalog.get_track("x").await,
            Err(RecommendationError::CallBudgetExhausted)
        ));
        assert_eq!(mock.request_count(), 12);
    }

    #[tokio::test]
    async fn cancellation_zero_limit_and_failure() {
        let (provider, budget, mock, cancel) = setup(1);
        mock.set_fail_next(true);
        assert!(matches!(
            provider.catalog.get_track("x").await,
            Err(RecommendationError::ProviderUnavailable { .. })
        ));
        assert_eq!(budget.count(), 1);
        cancel.store(true, Ordering::Release);
        assert!(matches!(
            provider.recommendations.personal_wave(1).await,
            Err(RecommendationError::CallCancelled)
        ));
        assert_eq!(mock.request_count(), 1);
        let (provider, budget, mock, cancel) = setup(0);
        assert!(matches!(
            provider.catalog.get_track("x").await,
            Err(RecommendationError::CallBudgetExhausted)
        ));
        cancel.store(true, Ordering::Release);
        assert!(matches!(
            provider.catalog.get_track("x").await,
            Err(RecommendationError::CallCancelled)
        ));
        assert_eq!(budget.count(), 0);
        assert_eq!(mock.request_count(), 0);
    }

    #[tokio::test]
    async fn constrained_calls_cannot_bypass_budget_and_unsupported_is_explicit() {
        let (provider, budget, mock, _) = setup(1);
        assert!(!provider.recommendations.supports_russian_radio());
        assert!(provider
            .recommendations
            .russian_track_radio("x", 1)
            .await
            .is_err());
        assert_eq!(budget.count(), 1);
        assert_eq!(mock.request_count(), 0);
        assert!(provider.recommendations.track_radio("x", 1).await.is_err());
        assert_eq!(mock.request_count(), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_calls_never_exceed_shared_limit() {
        let (provider, budget, mock, _) = setup(17);
        let mut tasks = tokio::task::JoinSet::new();
        let barrier = Arc::new(tokio::sync::Barrier::new(64));
        for i in 0..64 {
            let provider = provider.clone();
            let barrier = barrier.clone();
            tasks.spawn(async move {
                barrier.wait().await;
                if i % 2 == 0 {
                    provider.catalog.get_track("x").await.map(|_| ())
                } else {
                    provider.recommendations.personal_wave(1).await.map(|_| ())
                }
            });
        }
        let mut admitted = 0;
        while let Some(result) = tasks.join_next().await {
            match result.unwrap() {
                Ok(()) => admitted += 1,
                Err(RecommendationError::CallBudgetExhausted) => (),
                Err(other) => panic!("unexpected error: {other}"),
            }
        }
        assert_eq!(admitted, 17);
        assert_eq!(budget.count(), 17);
        assert_eq!(mock.request_count(), 17);
    }
}
