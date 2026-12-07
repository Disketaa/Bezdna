use super::*;

#[tokio::test]
async fn phase9_1_current_track_excluded_from_buffer_while_preserving_manual_replay() {
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::RegisteredProvider;

    let vampir = track("mock:666", "IC3PEAK", "VAMPIR", &["electronic"]);
    let other = track("mock:777", "Other Artist", "Other Song", &["electronic"]);
    let pool_tracks = vec![
        TrackIdentity::from_source_track(&vampir, MOCK_PROVIDER_ID),
        TrackIdentity::from_source_track(&other, MOCK_PROVIDER_ID),
    ];
    let mock = Arc::new(MockMusicProvider::new(pool_tracks, vec![]));
    let resolver = Arc::new(MockMusicProvider::new(vec![], vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock,
        resolver,
    });
    let queue = crate::queue::PlaybackQueue::new();
    queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                entries: vec![
                    crate::queue::PlaybackEntry {
                        id: "entry-1".into(),
                        track: track("mock:10", "Seed Artist", "Seed Track", &["electronic"]),
                        origin: crate::queue::QueueOrigin::Manual,
                    },
                    crate::queue::PlaybackEntry {
                        id: "entry-2".into(),
                        track: vampir.clone(),
                        origin: crate::queue::QueueOrigin::Manual,
                    },
                ],
                current_index: Some(1),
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
    {
        let g = dive.inner.lock().unwrap();
        assert!(
            !g.queue.items.iter().any(|e| e.track.title == "VAMPIR"),
            "current track must not be buffered as its own automatic successor"
        );
    }

    // Advance past VAMPIR so it is only in played history and no longer blocked.
    let rev = queue.try_state().unwrap().revision;
    let past_state = queue
        .replace(
            rev,
            crate::queue::PlaybackReplacement {
                entries: vec![
                    crate::queue::PlaybackEntry {
                        id: "entry-2".into(),
                        track: vampir,
                        origin: crate::queue::QueueOrigin::Manual,
                    },
                    crate::queue::PlaybackEntry {
                        id: "entry-3".into(),
                        track: track("mock:11", "Next", "Track", &["electronic"]),
                        origin: crate::queue::QueueOrigin::Manual,
                    },
                ],
                current_index: Some(1),
                exclusions: Vec::new(),
            },
        )
        .unwrap();
    let scheduled = playback_scheduled_exclusions(&past_state);
    assert!(!scheduled.contains("provider:mock:666"));
}

#[tokio::test]
async fn phase9_1_anchor_change_cancels_stale_recovery_notification() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dive = controller();
    let recovered = Arc::new(AtomicUsize::new(0));
    let recovered_cb = Arc::clone(&recovered);
    dive.set_recovery_notify(Arc::new(move || {
        recovered_cb.fetch_add(1, Ordering::SeqCst);
    }));
    let old_rev = dive.anchor_revision();
    dive.set_seed_context(DiveSeedContext::from_legacy(
        None,
        Some("electronic".into()),
    ));
    let new_rev = dive.anchor_revision();
    assert_ne!(old_rev, new_rev);
    assert_eq!(recovered.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn phase9_5_2_consecutive_20_recommendations_and_populated_buffer_recovery_notification() {
    use crate::recommendations::models::TrackIdentity;
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::RegisteredProvider;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let tracks: Vec<TrackIdentity> = (0..32)
        .map(|i| {
            TrackIdentity::from_source_track(
                &track(
                    &format!("mock:952-{i}"),
                    &format!("Artist {i}"),
                    &format!("Song {i}"),
                    &["electronic"],
                ),
                MOCK_PROVIDER_ID,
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
    let queue = crate::queue::PlaybackQueue::new();
    let seed_track = track("mock:952-seed", "Seed Artist", "Seed Song", &["electronic"]);
    queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                entries: vec![crate::queue::PlaybackEntry {
                    id: "entry-0".into(),
                    track: seed_track.clone(),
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
    let notifications = Arc::new(AtomicUsize::new(0));
    let notifications_cb = Arc::clone(&notifications);
    dive.set_recovery_notify(Arc::new(move || {
        notifications_cb.fetch_add(1, Ordering::SeqCst);
    }));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Flexible;
        g.config.min_refill_cooldown_secs = 0;
        g.config.buffer_size = 4;
    }
    let mut now = crate::db::now_epoch();
    dive.enable_with_seed(DiveSeedContext::from_track(Some(&seed_track)), now)
        .await;

    let mut appended_ids = Vec::new();
    for step in 0..20 {
        let state = queue.try_state().unwrap();
        let current_id = state.entries[state.current_index.unwrap()].id.clone();
        let receipt = crate::commands::append_dive_with_refill(
            &queue,
            &dive,
            Some(&current_id),
            false,
            || dive.refill_after_unsuccessful_append(now),
        )
        .await
        .expect("append must succeed")
        .expect("must return recommendation");
        assert_eq!(receipt.state.entries.len(), step + 2);
        appended_ids.push(receipt.playback_entry_id.clone());

        // Advance cursor to the appended track like a rapid skip.
        let next_idx = receipt.state.entries.len() - 1;
        queue
            .replace(
                receipt.state.revision,
                crate::queue::PlaybackReplacement {
                    entries: receipt.state.entries,
                    current_index: Some(next_idx),
                    exclusions: Vec::new(),
                },
            )
            .unwrap();
        now += 1;
    }
    assert_eq!(appended_ids.len(), 20);

    // Case A regression: buffer is already full (Last inserted = 0) when recovery finishes.
    notifications.store(0, Ordering::SeqCst);
    dive.refill_if_needed(None, None, now + 10).await;
    {
        let g = dive.inner.lock().unwrap();
        assert!(g.queue.future_dive_count() > 0);
    }
    assert!(
        notifications.load(Ordering::SeqCst) > 0,
        "populated buffer recovery must emit dive:recovered even when inserted == 0"
    );
}

#[tokio::test]
async fn phase9_5_2_search_replacement_during_inflight_refill_recovers_new_anchor() {
    use crate::recommendations::error::RecommendationError;
    use crate::recommendations::models::{ArtistIdentity, RecommendationCandidate, TrackIdentity};
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::{
        CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider, RegisteredProvider,
    };
    use std::sync::atomic::Ordering;

    struct GatedAnchorProvider {
        anchor_a_started: tokio::sync::Notify,
        anchor_a_release: tokio::sync::Notify,
        a_hits: AtomicBool,
        inner_a: MockMusicProvider,
        inner_b: MockMusicProvider,
        use_b: AtomicBool,
    }
    impl GatedAnchorProvider {
        fn active(&self) -> &MockMusicProvider {
            if self.use_b.load(Ordering::Acquire) {
                &self.inner_b
            } else {
                &self.inner_a
            }
        }
        async fn wait_if_anchor_a(&self) {
            if !self.use_b.load(Ordering::Acquire) && !self.a_hits.swap(true, Ordering::AcqRel) {
                self.anchor_a_started.notify_one();
                self.anchor_a_release.notified().await;
            }
        }
    }
    #[async_trait::async_trait]
    impl CatalogProvider for GatedAnchorProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            CatalogProvider::capabilities(&self.inner_a)
        }
        async fn search_tracks(
            &self,
            q: &str,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.wait_if_anchor_a().await;
            self.active().search_tracks(q, limit).await
        }
        async fn get_track(&self, id: &str) -> Result<Option<TrackIdentity>, RecommendationError> {
            self.active().get_track(id).await
        }
        async fn get_artist_popular(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.active().get_artist_popular(id).await
        }
        async fn get_artist_discography(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.active().get_artist_discography(id).await
        }
        async fn get_similar_artists(
            &self,
            id: &str,
        ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
            self.active().get_similar_artists(id).await
        }
        async fn get_new_releases(
            &self,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.active().get_new_releases(limit).await
        }
    }
    #[async_trait::async_trait]
    impl RecommendationCandidateProvider for GatedAnchorProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            CatalogProvider::capabilities(&self.inner_a)
        }
        async fn personal_wave(
            &self,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.wait_if_anchor_a().await;
            self.active().personal_wave(limit).await
        }
        async fn track_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.wait_if_anchor_a().await;
            self.active().track_radio(id, limit).await
        }
        async fn artist_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.wait_if_anchor_a().await;
            self.active().artist_radio(id, limit).await
        }
        async fn genre_radio(
            &self,
            genre: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.wait_if_anchor_a().await;
            self.active().genre_radio(genre, limit).await
        }
    }

    let tracks_a: Vec<TrackIdentity> = (0..8)
        .map(|i| {
            TrackIdentity::from_source_track(
                &track(
                    &format!("mock:a-{i}"),
                    &format!("Rock Artist {i}"),
                    &format!("Rock Song {i}"),
                    &["rock"],
                ),
                MOCK_PROVIDER_ID,
            )
        })
        .collect();
    let tracks_b: Vec<TrackIdentity> = (0..8)
        .map(|i| {
            TrackIdentity::from_source_track(
                &track(
                    &format!("mock:b-{i}"),
                    &format!("Ambient Artist {i}"),
                    &format!("Ambient Song {i}"),
                    &["ambient"],
                ),
                MOCK_PROVIDER_ID,
            )
        })
        .collect();
    let gated = Arc::new(GatedAnchorProvider {
        anchor_a_started: tokio::sync::Notify::new(),
        anchor_a_release: tokio::sync::Notify::new(),
        a_hits: AtomicBool::new(false),
        inner_a: MockMusicProvider::new(tracks_a, vec![]),
        inner_b: MockMusicProvider::new(tracks_b, vec![]),
        use_b: AtomicBool::new(false),
    });
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: gated.clone(),
        recommendations: gated.clone(),
        resolver: Arc::new(MockMusicProvider::new(vec![], vec![])),
    });
    let queue = crate::queue::PlaybackQueue::new();
    let anchor_a = track("mock:seed-a", "Seed A", "Seed Track A", &["rock"]);
    let anchor_b = track("mock:seed-b", "Seed B", "Seed Track B", &["ambient"]);
    queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                entries: vec![crate::queue::PlaybackEntry {
                    id: "entry-a".into(),
                    track: anchor_a.clone(),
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
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.use_infinite_dive = true;
        g.state = DiveState::Active;
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Flexible;
        g.config.min_refill_cooldown_secs = 0;
    }
    dive.set_seed_context_explicit(
        DiveSeedContext::from_track(Some(&anchor_a)),
        "manual_search",
        true,
    );
    let now = crate::db::now_epoch();
    let dive_a = dive.clone();
    let task_a = tokio::spawn(async move {
        dive_a.refill_after_unsuccessful_append(now).await;
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        gated.anchor_a_started.notified(),
    )
    .await
    .expect("anchor A refill should enter refill_gate");

    // Replace queue and anchor from search while anchor A still holds refill_gate.
    let state = queue.try_state().unwrap();
    queue
        .replace(
            state.revision,
            crate::queue::PlaybackReplacement {
                entries: vec![crate::queue::PlaybackEntry {
                    id: "entry-b".into(),
                    track: anchor_b.clone(),
                    origin: crate::queue::QueueOrigin::Manual,
                }],
                current_index: Some(0),
                exclusions: Vec::new(),
            },
        )
        .unwrap();
    gated.use_b.store(true, Ordering::Release);
    dive.set_seed_context_explicit(
        DiveSeedContext::from_track(Some(&anchor_b)),
        "manual_search",
        true,
    );

    let dive_b = dive.clone();
    let queue_b = queue.clone();
    let task_b = tokio::spawn(async move {
        crate::commands::append_dive_with_refill(&queue_b, &dive_b, Some("entry-b"), false, || {
            dive_b.refill_after_unsuccessful_append(now + 1)
        })
        .await
    });

    gated.anchor_a_release.notify_one();
    task_a.await.unwrap();
    let receipt_b = task_b
        .await
        .unwrap()
        .expect("anchor B append must succeed")
        .expect("anchor B must populate and append");
    assert_eq!(receipt_b.state.entries.len(), 2);
    assert!(
        receipt_b.state.entries[1].track.id.starts_with("mock:b-"),
        "recommendation must belong to new anchor B, got {}",
        receipt_b.state.entries[1].track.id
    );
}
