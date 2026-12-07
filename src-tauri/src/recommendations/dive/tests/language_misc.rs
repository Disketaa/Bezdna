use super::*;

#[tokio::test]
async fn confirmed_language_mismatches_require_expanded_retrieval() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::error::RecommendationError;
    use crate::recommendations::language::{
        LanguageHint, LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome,
    };
    use crate::recommendations::models::{
        ArtistIdentity, CandidateSourceKind, RecommendationCandidate,
    };
    use crate::recommendations::providers::{
        make_candidate, CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider,
        TrackResolver,
    };
    use crate::sources::StreamInfo;

    struct ExpandingProvider {
        initial: Vec<TrackIdentity>,
        expanded: Vec<TrackIdentity>,
        requests: AtomicUsize,
        artist_radio_calls: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl CatalogProvider for ExpandingProvider {
        fn provider_id(&self) -> &'static str {
            "yandex"
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                track_radio: true,
                artist_radio: true,
                similar_artists: true,
                ..Default::default()
            }
        }
        async fn search_tracks(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.requests.fetch_add(1, Ordering::Relaxed);
            Ok(Vec::new())
        }
        async fn get_track(&self, _: &str) -> Result<Option<TrackIdentity>, RecommendationError> {
            Ok(None)
        }
        async fn get_artist_popular(
            &self,
            _: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            Ok(Vec::new())
        }
        async fn get_artist_discography(
            &self,
            _: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            Ok(Vec::new())
        }
        async fn get_similar_artists(
            &self,
            _: &str,
        ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
            Ok(Vec::new())
        }
        async fn get_new_releases(
            &self,
            _: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            Ok(Vec::new())
        }
    }
    #[async_trait::async_trait]
    impl RecommendationCandidateProvider for ExpandingProvider {
        fn provider_id(&self) -> &'static str {
            "yandex"
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                track_radio: true,
                artist_radio: true,
                similar_artists: true,
                ..Default::default()
            }
        }
        async fn personal_wave(
            &self,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            Ok(Vec::new())
        }
        async fn track_radio(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.requests.fetch_add(1, Ordering::Relaxed);
            Ok(self
                .initial
                .iter()
                .cloned()
                .map(|t| {
                    make_candidate(
                        t,
                        "yandex",
                        CandidateSourceKind::TrackRadio,
                        None,
                        None,
                        true,
                    )
                })
                .collect())
        }
        async fn artist_radio(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.requests.fetch_add(1, Ordering::Relaxed);
            self.artist_radio_calls.fetch_add(1, Ordering::Relaxed);
            Ok(self
                .expanded
                .iter()
                .cloned()
                .map(|t| {
                    make_candidate(
                        t,
                        "yandex",
                        CandidateSourceKind::ArtistRadio,
                        None,
                        None,
                        true,
                    )
                })
                .collect())
        }
        async fn genre_radio(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            Ok(Vec::new())
        }
    }
    #[async_trait::async_trait]
    impl TrackResolver for ExpandingProvider {
        fn provider_id(&self) -> &'static str {
            "yandex"
        }
        async fn resolve_stream(&self, _: &str) -> Result<StreamInfo, RecommendationError> {
            Err(RecommendationError::ProviderUnavailable {
                provider: "yandex".into(),
                message: "unused".into(),
            })
        }
    }

    struct MismatchThenMatchLookup;
    #[async_trait::async_trait]
    impl LanguageLookup for MismatchThenMatchLookup {
        async fn lookup(&self, req: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            let lang = if req.title.starts_with("Rus") {
                "rus"
            } else {
                "eng"
            };
            Ok(LookupOutcome::Resolved(LanguageHint::known(lang, 0.95)))
        }
    }

    let initial: Vec<TrackIdentity> = (201..=230)
        .map(|id| {
            let title = if id == 201 {
                format!("Rus {id}")
            } else {
                format!("Eng {id}")
            };
            distinct_yandex_artist(&format!("ym:{id}"), &title, &["electronic"])
        })
        .collect();
    let expanded: Vec<TrackIdentity> = (501..=512)
        .map(|id| {
            distinct_yandex_artist(&format!("ym:{id}"), &format!("Rus {id}"), &["electronic"])
        })
        .collect();
    let prov = Arc::new(ExpandingProvider {
        initial,
        expanded,
        requests: AtomicUsize::new(0),
        artist_radio_calls: AtomicUsize::new(0),
    });
    let reg = Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: prov.clone(),
        recommendations: prov.clone(),
        resolver: prov.clone(),
    });
    let db = Database::open_in_memory().unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        Some(reg),
        Arc::new(MismatchThenMatchLookup),
    );
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.config.min_refill_cooldown_secs = 0;
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
    }
    let mut anchor = track("ym:100", "AnchorArtist", "Rus Anchor", &["electronic"]);
    anchor.artist_id = Some("a100".into());
    dive.enable_with_seed(DiveSeedContext::from_track(Some(&anchor)), now)
        .await;

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                g.queue.future_dive_count() == 4
                    && prov.artist_radio_calls.load(Ordering::Relaxed) > 0
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("confirmed mismatches should trigger expanded retrieval and fill buffer");

    let g = dive.inner.lock().unwrap();
    assert_eq!(g.queue.future_dive_count(), 4);
    assert!(g.eligibility.language_confirmed_mismatch > 0);
    for entry in &g.queue.items {
        let id = entry.track.provider_track_id("yandex").unwrap();
        assert_eq!(
            g.language_cache
                .get(id)
                .and_then(|(h, _)| h.known_language()),
            Some("rus"),
            "strict language gate must only admit rus tracks: {id}"
        );
    }
}

#[tokio::test]
async fn completed_inconclusive_lookups_without_infinite_retries() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{
        LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome, UnresolvedReason,
    };
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct InconclusiveLookup {
        calls: Arc<AtomicUsize>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for InconclusiveLookup {
        async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(LookupOutcome::Unresolved(UnresolvedReason::NoLyrics))
        }
    }

    let tracks: Vec<TrackIdentity> = (201..=210)
        .map(|id| distinct_yandex_artist(&format!("ym:{id}"), &format!("Track {id}"), &["rock"]))
        .collect();
    let mock = Arc::new(MockMusicProvider::new(tracks, vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock.clone(),
    });
    let lookup_calls = Arc::new(AtomicUsize::new(0));
    let db = Database::open_in_memory().unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        Some(provider.clone()),
        Arc::new(InconclusiveLookup {
            calls: lookup_calls.clone(),
        }),
    );
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.config.min_refill_cooldown_secs = 0;
        g.config.max_retries = 1;
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
    }
    let anchor = track("ym:100", "Anchor", "RusAnchor", &["rock"]);
    dive.enable_with_seed(DiveSeedContext::from_track(Some(&anchor)), now)
        .await;

    // Wait until all 10 tracks finish their single inconclusive LRCLIB lookup and settle.
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                g.language_inflight.is_empty()
                    && g.eligibility.language_pending == 0
                    && g.eligibility.language_inconclusive == 10
                    && g.consecutive_low_yield_refills >= 3
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("inconclusive candidates should settle cleanly with bounded retries");

    let settled_lookups = lookup_calls.load(Ordering::SeqCst);
    let settled_requests = mock.request_count();
    assert_eq!(
        settled_lookups, 10,
        "each inconclusive candidate must be queried once, not infinitely retried"
    );
    // Re-scheduling language enrichment or proactive refill must not retry negative cache.
    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        assert!(g.language_inflight.is_empty());
    }
    dive.refill_if_needed(None, None, now).await;
    dive.maybe_schedule_proactive_refill(now);
    assert_eq!(lookup_calls.load(Ordering::SeqCst), settled_lookups);
    assert_eq!(mock.request_count(), settled_requests);
}

#[tokio::test]
async fn successful_buffer_recovery_after_language_resolution() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{
        LanguageHint, LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome,
    };
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct DelayedRecoveryLookup {
        anchor_started: Arc<tokio::sync::Notify>,
        anchor_release: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for DelayedRecoveryLookup {
        async fn lookup(&self, req: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            if req.title == "DelayedAnchor" {
                self.anchor_started.notify_one();
                self.anchor_release.notified().await;
                return Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)));
            }
            if req.title.starts_with("Eng") {
                return Ok(LookupOutcome::Resolved(LanguageHint::known("eng", 0.95)));
            }
            Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)))
        }
    }

    let tracks: Vec<TrackIdentity> = (201..=210)
        .map(|id| {
            let title = if id <= 204 {
                format!("Eng {id}")
            } else {
                format!("Rus {id}")
            };
            distinct_yandex_artist(&format!("ym:{id}"), &title, &["electronic"])
        })
        .collect();
    let mock = Arc::new(MockMusicProvider::new(tracks, vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock.clone(),
    });
    let anchor_started = Arc::new(tokio::sync::Notify::new());
    let anchor_release = Arc::new(tokio::sync::Notify::new());
    let db = Database::open_in_memory().unwrap();
    let queue = crate::queue::PlaybackQueue::with_db(db.clone());
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        Some(provider),
        Arc::new(DelayedRecoveryLookup {
            anchor_started: anchor_started.clone(),
            anchor_release: anchor_release.clone(),
        }),
    );
    let recovered = Arc::new(AtomicUsize::new(0));
    let recovered_flag = recovered.clone();
    dive.set_recovery_notify(Arc::new(move || {
        recovered_flag.fetch_add(1, Ordering::SeqCst);
    }));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
    }
    let anchor = track("ym:100", "AnchorArtist", "DelayedAnchor", &["electronic"]);
    let now = crate::db::now_epoch();
    dive.enable_with_seed(DiveSeedContext::from_track(Some(&anchor)), now)
        .await;

    // Publication stays blocked (0/4) while anchor is Pending, with no second fetch.
    tokio::time::timeout(std::time::Duration::from_secs(2), anchor_started.notified())
        .await
        .expect("anchor lookup should start");
    let initial_requests = mock.request_count();
    assert!(initial_requests > 0);
    {
        let g = dive.inner.lock().unwrap();
        assert!(g.eligibility.anchor_language_blocked);
        assert_eq!(g.queue.future_dive_count(), 0);
    }
    // Playback stays completely unblocked while language enrichment is pending.
    queue.set_current_for_test(Some("manual"));
    assert_eq!(
        dive.with_authorized_playback(
            &queue,
            crate::queue::PlaybackTarget::Current,
            "manual",
            "manual",
            true,
            || "playing",
        )
        .unwrap(),
        Some("playing")
    );

    // Resolve anchor and candidates; buffer recovers to 4/4 without extra fetches.
    anchor_release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if dive.inner.lock().unwrap().queue.future_dive_count() == 4 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("buffer should recover to 4/4 after language resolution");

    assert_eq!(
        mock.request_count(),
        initial_requests,
        "buffer recovery with sufficient pending candidates must issue zero extra retrievals"
    );
    assert!(recovered.load(Ordering::SeqCst) > 0);
    let g = dive.inner.lock().unwrap();
    assert!(!g.eligibility.anchor_language_blocked);
    assert_eq!(g.queue.future_dive_count(), 4);
    for entry in &g.queue.items {
        let id = entry.track.provider_track_id("yandex").unwrap();
        assert_eq!(
            g.language_cache
                .get(id)
                .and_then(|(h, _)| h.known_language()),
            Some("rus")
        );
    }
}
