use super::*;

#[tokio::test]
async fn phase9_5_2_repeated_anchor_changes_and_stale_rejection() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (dive, queue, _) = full_excluded_dive_buffer();
    let recovered = Arc::new(AtomicUsize::new(0));
    let recovered_cb = Arc::clone(&recovered);
    dive.set_recovery_notify(Arc::new(move || {
        recovered_cb.fetch_add(1, Ordering::SeqCst);
    }));

    // Reserve against anchor 1, then replace anchor repeatedly before commit.
    let snap = queue.try_state().unwrap();
    let res = dive.prepare_reservation(&snap).unwrap().unwrap();
    let rev0 = dive.anchor_revision();

    let anchor_a = track("mock:anchor-a", "Artist A", "Track A", &["rock"]);
    // First transition to anchor A changes seed (returns repeat = false).
    assert!(!dive.set_seed_context_explicit(
        DiveSeedContext::from_track(Some(&anchor_a)),
        "manual_search",
        true,
    ));
    let rev_a = dive.anchor_revision();
    assert!(rev_a > rev0);

    // Re-select same anchor explicitly (`repeat == true`): revision still increments.
    assert!(dive.set_seed_context_explicit(
        DiveSeedContext::from_track(Some(&anchor_a)),
        "manual_search",
        true,
    ));
    let rev_a2 = dive.anchor_revision();
    assert!(rev_a2 > rev_a);

    // Switch to another anchor (returns repeat = false).
    let anchor_b = track("mock:anchor-b", "Artist B", "Track B", &["jazz"]);
    assert!(!dive.set_seed_context_explicit(
        DiveSeedContext::from_track(Some(&anchor_b)),
        "manual_search",
        true,
    ));
    let rev_b = dive.anchor_revision();
    assert!(rev_b > rev_a2);

    // Stale reservation commit and stale queue cursor must both be rejected cleanly.
    assert!(matches!(
        dive.commit_reservation(&queue, res.reservation_id, false),
        Err(DiveCommitError::Reservation(
            ReservationError::NotFound | ReservationError::StaleAnchor
        ))
    ));
    let stale_append = crate::commands::append_dive_with_refill(
        &queue,
        &dive,
        Some("wrong-cursor"),
        false,
        || async { panic!("stale cursor must fail before refill") },
    )
    .await;
    assert_eq!(
        stale_append,
        Err(crate::queue::PlaybackQueueError::StaleCurrent)
    );
    assert_eq!(recovered.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn phase9_5_2_transient_failures_recover_async_without_playback_event() {
    use crate::recommendations::error::RecommendationError;
    use crate::recommendations::models::{ArtistIdentity, RecommendationCandidate, TrackIdentity};
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::{
        CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider, RegisteredProvider,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TransientProvider {
        inner: MockMusicProvider,
        fail: AtomicBool,
    }
    impl TransientProvider {
        fn check_available(&self) -> Result<(), RecommendationError> {
            if self.fail.load(Ordering::Acquire) {
                return Err(RecommendationError::ProviderUnavailable {
                    provider: MOCK_PROVIDER_ID.into(),
                    message: "upstream 503".into(),
                });
            }
            Ok(())
        }
    }
    #[async_trait::async_trait]
    impl CatalogProvider for TransientProvider {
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
    impl RecommendationCandidateProvider for TransientProvider {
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

    let tracks: Vec<TrackIdentity> = (0..10)
        .map(|i| {
            TrackIdentity::from_source_track(
                &track(
                    &format!("mock:rec-{i}"),
                    &format!("Rec Artist {i}"),
                    &format!("Rec Song {i}"),
                    &["electronic"],
                ),
                MOCK_PROVIDER_ID,
            )
        })
        .collect();
    let transient = Arc::new(TransientProvider {
        inner: MockMusicProvider::new(tracks, vec![]),
        fail: AtomicBool::new(true),
    });
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: transient.clone(),
        recommendations: transient.clone(),
        resolver: Arc::new(MockMusicProvider::new(vec![], vec![])),
    });
    let queue = crate::queue::PlaybackQueue::new();
    queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                entries: vec![crate::queue::PlaybackEntry {
                    id: "entry-cur".into(),
                    track: track("mock:cur", "Cur Artist", "Cur Track", &["electronic"]),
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
    let recovered = Arc::new(AtomicUsize::new(0));
    let recovered_cb = Arc::clone(&recovered);
    let wake = Arc::new(tokio::sync::Notify::new());
    let wake_cb = Arc::clone(&wake);
    dive.set_recovery_notify(Arc::new(move || {
        recovered_cb.fetch_add(1, Ordering::SeqCst);
        wake_cb.notify_one();
    }));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Flexible;
        g.config.min_refill_cooldown_secs = 1;
        g.config.max_retries = 0;
        g.config.buffer_size = 4;
    }
    let now = crate::db::now_epoch();
    dive.enable_with_seed(
        DiveSeedContext::from_legacy(None, Some("electronic".into())),
        now,
    )
    .await;

    // First append fails due to transient 503 outage and returns Ok(None).
    let first =
        crate::commands::append_dive_with_refill(&queue, &dive, Some("entry-cur"), false, || {
            dive.refill_after_unsuccessful_append(now + 1)
        })
        .await
        .unwrap();
    assert!(first.is_none());

    // Upstream recovers; scheduled recovery fires dive:recovered without any playback event.
    transient.fail.store(false, Ordering::Release);
    tokio::time::timeout(std::time::Duration::from_secs(5), wake.notified())
        .await
        .expect("scheduled recovery must fire dive:recovered once provider recovers");
    assert!(recovered.load(Ordering::SeqCst) >= 1);

    let resumed =
        crate::commands::append_dive_with_refill(&queue, &dive, Some("entry-cur"), false, || {
            dive.refill_after_unsuccessful_append(now + 2)
        })
        .await
        .unwrap()
        .expect("resumed append must commit after recovery notification");
    assert_eq!(resumed.state.entries.len(), 2);
}
