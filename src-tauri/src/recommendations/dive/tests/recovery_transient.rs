use super::*;

#[test]
fn scheduled_recovery_runs_without_another_client_request() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let dive = controller();
        let task = {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Degraded;
            dive.schedule_recovery_locked(&mut g, 0);
            g.recovery_task.as_ref().unwrap().clone()
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !task.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(dive.inner.lock().unwrap().lifecycle.current_generation(), 1);
    });
}

#[tokio::test]
async fn scheduled_recovery_notifies_after_mock_provider_produces_candidates() {
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    let tracks = (0..5)
        .map(|i| {
            identity(
                &format!("mock:{i}"),
                &format!("Artist {i}"),
                &format!("Track {i}"),
                &["electronic"],
            )
        })
        .collect();
    let mock = Arc::new(MockMusicProvider::new(tracks, vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock,
    });
    let dive = controller();
    dive.set_provider(Some(provider));
    let (tx, rx) = tokio::sync::oneshot::channel();
    let tx = Mutex::new(Some(tx));
    dive.set_recovery_notify(Arc::new(move || {
        if let Some(tx) = tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
    }));
    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Degraded;
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Balanced;
        g.seed = DiveSeedContext::from_legacy(None, Some("electronic".into()));
        dive.schedule_recovery_locked(&mut g, 0);
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), rx)
        .await
        .unwrap()
        .unwrap();
    let g = dive.inner.lock().unwrap();
    assert!(g.eligibility.inserted > 0);
    assert!(g.last_refill_yield > 0);
}

#[tokio::test]
async fn bounded_transient_failures_recover_when_provider_returns() {
    use crate::recommendations::error::RecommendationError;
    use crate::recommendations::models::{ArtistIdentity, RecommendationCandidate, TrackIdentity};
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::{
        CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider,
    };

    struct ToggleFailProvider {
        inner: MockMusicProvider,
        fail_all: AtomicBool,
        requests: AtomicUsize,
    }
    impl ToggleFailProvider {
        fn check_available(&self) -> Result<(), RecommendationError> {
            self.requests.fetch_add(1, Ordering::SeqCst);
            if self.fail_all.load(Ordering::Acquire) {
                return Err(RecommendationError::ProviderUnavailable {
                    provider: MOCK_PROVIDER_ID.into(),
                    message: "sustained outage".into(),
                });
            }
            Ok(())
        }
    }
    #[async_trait::async_trait]
    impl CatalogProvider for ToggleFailProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            CatalogProvider::capabilities(&self.inner)
        }
        async fn search_tracks(
            &self,
            q: &str,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.search_tracks(q, limit).await
        }
        async fn get_track(&self, id: &str) -> Result<Option<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_track(id).await
        }
        async fn get_artist_popular(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_artist_popular(id).await
        }
        async fn get_artist_discography(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_artist_discography(id).await
        }
        async fn get_similar_artists(
            &self,
            id: &str,
        ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_similar_artists(id).await
        }
        async fn get_new_releases(
            &self,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_new_releases(limit).await
        }
    }
    #[async_trait::async_trait]
    impl RecommendationCandidateProvider for ToggleFailProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            CatalogProvider::capabilities(&self.inner)
        }
        async fn personal_wave(
            &self,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check_available()?;
            self.inner.personal_wave(limit).await
        }
        async fn track_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check_available()?;
            self.inner.track_radio(id, limit).await
        }
        async fn artist_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check_available()?;
            self.inner.artist_radio(id, limit).await
        }
        async fn genre_radio(
            &self,
            genre: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check_available()?;
            self.inner.genre_radio(genre, limit).await
        }
    }

    let tracks: Vec<TrackIdentity> = (301..=312)
        .map(|id| {
            TrackIdentity::from_source_track(
                &track(
                    &format!("mock:{id}"),
                    &format!("Artist {id}"),
                    &format!("Track {id}"),
                    &["electronic"],
                ),
                MOCK_PROVIDER_ID,
            )
        })
        .collect();
    let mock = MockMusicProvider::new(tracks, vec![]);
    let toggle = Arc::new(ToggleFailProvider {
        inner: mock,
        fail_all: AtomicBool::new(true),
        requests: AtomicUsize::new(0),
    });
    let resolver = Arc::new(MockMusicProvider::new(vec![], vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: toggle.clone(),
        recommendations: toggle.clone(),
        resolver,
    });
    let dive = controller();
    dive.set_provider(Some(provider));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Flexible;
        g.config.min_refill_cooldown_secs = 0;
        g.config.max_retries = 0;
        g.config.buffer_size = 4;
    }
    let now = crate::db::now_epoch();
    dive.enable_with_seed(
        DiveSeedContext::from_legacy(None, Some("electronic".into())),
        now,
    )
    .await;

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                g.consecutive_transient_failures == MAX_CONSECUTIVE_TRANSIENT_FAILURES
                    && g.consecutive_low_yield_refills == 0
                    && recovery_retry_exhausted(&g)
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("sustained transient failures must bound at MAX_CONSECUTIVE_TRANSIENT_FAILURES");

    let settled_reqs = toggle.requests.load(Ordering::SeqCst);
    dive.refill_if_needed(None, None, now).await;
    dive.maybe_schedule_proactive_refill(now);
    assert_eq!(toggle.requests.load(Ordering::SeqCst), settled_reqs);

    // Provider availability returns; forced recovery restores buffer and resets counters.
    toggle.fail_all.store(false, Ordering::Release);
    dive.refill_after_unsuccessful_append(now).await;
    let g = dive.inner.lock().unwrap();
    assert_eq!(g.consecutive_transient_failures, 0);
    assert_eq!(g.consecutive_low_yield_refills, 0);
    assert!(!recovery_retry_exhausted(&g));
    assert!(g.queue.future_dive_count() >= 3);
}

#[tokio::test]
async fn phase9_1_refill_if_needed_recovery_notifies_and_allows_append() {
    use crate::recommendations::error::RecommendationError;
    use crate::recommendations::models::{ArtistIdentity, RecommendationCandidate};
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::{
        CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider, RegisteredProvider,
    };
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct ToggleProvider {
        inner: MockMusicProvider,
        fail: AtomicBool,
    }
    impl ToggleProvider {
        fn check(&self) -> Result<(), RecommendationError> {
            if self.fail.load(Ordering::Acquire) {
                Err(RecommendationError::ProviderUnavailable {
                    provider: MOCK_PROVIDER_ID.into(),
                    message: "temporary failure".into(),
                })
            } else {
                Ok(())
            }
        }
    }
    #[async_trait::async_trait]
    impl CatalogProvider for ToggleProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            CatalogProvider::capabilities(&self.inner)
        }
        async fn search_tracks(
            &self,
            q: &str,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check()?;
            self.inner.search_tracks(q, limit).await
        }
        async fn get_track(&self, id: &str) -> Result<Option<TrackIdentity>, RecommendationError> {
            self.check()?;
            self.inner.get_track(id).await
        }
        async fn get_artist_popular(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check()?;
            self.inner.get_artist_popular(id).await
        }
        async fn get_artist_discography(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check()?;
            self.inner.get_artist_discography(id).await
        }
        async fn get_similar_artists(
            &self,
            id: &str,
        ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
            self.check()?;
            self.inner.get_similar_artists(id).await
        }
        async fn get_new_releases(
            &self,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check()?;
            self.inner.get_new_releases(limit).await
        }
    }
    #[async_trait::async_trait]
    impl RecommendationCandidateProvider for ToggleProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            RecommendationCandidateProvider::capabilities(&self.inner)
        }
        async fn track_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check()?;
            self.inner.track_radio(id, limit).await
        }
        async fn artist_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check()?;
            self.inner.artist_radio(id, limit).await
        }
        async fn genre_radio(
            &self,
            genre: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check()?;
            self.inner.genre_radio(genre, limit).await
        }
        async fn personal_wave(
            &self,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check()?;
            self.inner.personal_wave(limit).await
        }
    }

    let tracks: Vec<TrackIdentity> = (401..=408)
        .map(|id| {
            TrackIdentity::from_source_track(
                &track(
                    &format!("mock:{id}"),
                    &format!("Artist {id}"),
                    &format!("Track {id}"),
                    &["electronic"],
                ),
                MOCK_PROVIDER_ID,
            )
        })
        .collect();
    let toggle = Arc::new(ToggleProvider {
        inner: MockMusicProvider::new(tracks, vec![]),
        fail: AtomicBool::new(true),
    });
    let resolver = Arc::new(MockMusicProvider::new(vec![], vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: toggle.clone(),
        recommendations: toggle.clone(),
        resolver,
    });
    let queue = crate::queue::PlaybackQueue::new();
    queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                entries: vec![crate::queue::PlaybackEntry {
                    id: "curr-1".into(),
                    track: track("mock:1", "Current", "Seed", &["electronic"]),
                    origin: crate::queue::QueueOrigin::Manual,
                }],
                current_index: Some(0),
                exclusions: Vec::new(),
            },
        )
        .unwrap();
    let dive = controller();
    dive.set_provider(Some(provider));
    dive.set_playback_sync(
        queue.clone(),
        crate::audio::PrefetchSlot::new(),
        Arc::new(|_| {}),
    );
    let recovered_calls = Arc::new(AtomicUsize::new(0));
    let recovered_calls_cb = Arc::clone(&recovered_calls);
    dive.set_recovery_notify(Arc::new(move || {
        recovered_calls_cb.fetch_add(1, Ordering::SeqCst);
    }));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Flexible;
        g.config.min_refill_cooldown_secs = 0;
        g.config.buffer_size = 4;
    }
    let now = crate::db::now_epoch();
    dive.enable_with_seed(
        DiveSeedContext::from_legacy(None, Some("electronic".into())),
        now,
    )
    .await;
    assert_eq!(recovered_calls.load(Ordering::SeqCst), 0);

    toggle.fail.store(false, Ordering::Release);
    dive.refill_if_needed(None, None, now + 10).await;
    assert_eq!(recovered_calls.load(Ordering::SeqCst), 1);

    let snap = queue.try_state().unwrap();
    let res = dive.prepare_reservation(&snap).unwrap().unwrap();
    let committed = dive
        .commit_reservation(&queue, res.reservation_id, false)
        .unwrap();
    assert_eq!(committed.entries.len(), 2);
}
