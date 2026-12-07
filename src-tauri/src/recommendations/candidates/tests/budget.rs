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
