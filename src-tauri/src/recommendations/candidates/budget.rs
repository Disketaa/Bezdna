//! Shared per-recovery budget for calls through the catalog and candidate traits.
//!
//! This counts delegated async trait calls, not HTTP requests performed inside a
//! provider. Reuse the returned provider across all attempts of one recovery.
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

/// Shared count of admitted calls, including calls that fail or are dropped.
pub struct ProviderCallBudget {
    used: AtomicUsize,
    limit: usize,
    cancel: Arc<AtomicBool>,
}

impl ProviderCallBudget {
    pub fn count(&self) -> usize {
        self.used.load(Ordering::Acquire)
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    fn admit(&self, provider: &'static str) -> Result<(), RecommendationError> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(RecommendationError::Cancelled);
        }
        let mut used = self.used.load(Ordering::Acquire);
        loop {
            if used >= self.limit {
                return Err(RecommendationError::ProviderUnavailable {
                    provider: provider.to_string(),
                    message: "provider call budget exhausted".to_string(),
                });
            }
            match self.used.compare_exchange_weak(used, used + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => break,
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
        self.budget.admit(self.inner.provider_id())?;
        self.inner.search_tracks(query, limit).await
    }

    async fn get_track(&self, id: &str) -> Result<Option<TrackIdentity>, RecommendationError> {
        self.budget.admit(self.inner.provider_id())?;
        self.inner.get_track(id).await
    }

    async fn get_artist_popular(
        &self,
        id: &str,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        self.budget.admit(self.inner.provider_id())?;
        self.inner.get_artist_popular(id).await
    }

    async fn get_artist_discography(
        &self,
        id: &str,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        self.budget.admit(self.inner.provider_id())?;
        self.inner.get_artist_discography(id).await
    }

    async fn get_artist_discography_page(
        &self,
        id: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<CatalogPage<Vec<TrackIdentity>>, RecommendationError> {
        self.budget.admit(self.inner.provider_id())?;
        self.inner
            .get_artist_discography_page(id, cursor, limit)
            .await
    }

    async fn get_similar_artists(
        &self,
        id: &str,
    ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
        self.budget.admit(self.inner.provider_id())?;
        self.inner.get_similar_artists(id).await
    }

    async fn get_new_releases(
        &self,
        limit: usize,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        self.budget.admit(self.inner.provider_id())?;
        self.inner.get_new_releases(limit).await
    }

    async fn artist_monthly_listeners(&self, id: &str) -> Result<Option<u64>, RecommendationError> {
        self.budget.admit(self.inner.provider_id())?;
        self.inner.artist_monthly_listeners(id).await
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

    async fn personal_wave(
        &self,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.budget.admit(self.inner.provider_id())?;
        self.inner.personal_wave(limit).await
    }

    async fn track_radio(
        &self,
        id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.budget.admit(self.inner.provider_id())?;
        self.inner.track_radio(id, limit).await
    }

    async fn artist_radio(
        &self,
        id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.budget.admit(self.inner.provider_id())?;
        self.inner.artist_radio(id, limit).await
    }

    async fn genre_radio(
        &self,
        genre: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.budget.admit(self.inner.provider_id())?;
        self.inner.genre_radio(genre, limit).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::providers::mock::MockMusicProvider;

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
            Err(RecommendationError::ProviderUnavailable { .. })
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
            Err(RecommendationError::Cancelled)
        ));
        assert_eq!(mock.request_count(), 1);
        let (provider, budget, mock, cancel) = setup(0);
        assert!(matches!(
            provider.catalog.get_track("x").await,
            Err(RecommendationError::ProviderUnavailable { .. })
        ));
        cancel.store(true, Ordering::Release);
        assert!(matches!(
            provider.catalog.get_track("x").await,
            Err(RecommendationError::Cancelled)
        ));
        assert_eq!(budget.count(), 0);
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
                Err(RecommendationError::ProviderUnavailable { .. }) => (),
                Err(other) => panic!("unexpected error: {other}"),
            }
        }
        assert_eq!(admitted, 17);
        assert_eq!(budget.count(), 17);
        assert_eq!(mock.request_count(), 17);
    }
}
