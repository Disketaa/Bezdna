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
#[path = "tests/budget.rs"]
mod tests;
