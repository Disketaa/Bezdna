use super::*;

pub(super) struct ControlledLookup {
    pub(super) results: Arc<Mutex<HashMap<String, LanguageHint>>>,
    pub(super) errors: Arc<Mutex<HashSet<String>>>,
    pub(super) started: Arc<tokio::sync::Notify>,
    pub(super) release: Arc<tokio::sync::Notify>,
    pub(super) call_count: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl LanguageLookup for ControlledLookup {
    async fn lookup(&self, request: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
        self.call_count.fetch_add(1, Ordering::SeqCst);
        self.started.notify_one();
        self.release.notified().await;
        let key = format!("{}:{}", request.artist, request.title);
        if self.errors.lock().unwrap().contains(&key) {
            return Err(LookupFailure::Temporary);
        }
        Ok(self
            .results
            .lock()
            .unwrap()
            .get(&key)
            .cloned()
            .filter(|hint| hint.status != LanguageStatus::Unknown)
            .map_or(
                LookupOutcome::Unresolved(UnresolvedReason::NoMatch),
                LookupOutcome::Resolved,
            ))
    }
}

pub(super) fn yandex_provider() -> Arc<RegisteredProvider> {
    let mock =
        Arc::new(crate::recommendations::providers::mock::MockMusicProvider::new(vec![], vec![]));
    Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock,
    })
}

pub(super) fn setup_source_language_dive(
    lookup: Arc<ControlledLookup>,
) -> (DiveController, Arc<ControlledLookup>, i64) {
    let db = Database::open_in_memory().unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(db, intelligence, None, lookup.clone());
    let now = crate::db::now_epoch();
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:100",
        "Anchor",
        "Anchor",
        &["electronic"],
    ))));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.state = DiveState::Active;
        // Pool: 201=rus(match), 202=eng(mismatch), 203=instrumental, 204=unknown(uncached).
        for id in 201..=204 {
            let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &["electronic"]);
            item.track = distinct_yandex_artist(
                &format!("ym:{id}"),
                &format!("Track {id}"),
                &["electronic"],
            );
            g.pool.items.push(item);
        }
        g.queue.current_index = Some(0);
        g.queue.items = vec![QueueEntry {
            entry_id: "current".into(),
            track: TrackIdentity::from_source_track(
                &track("ym:300", "Current", "Current", &["electronic"]),
                "yandex",
            ),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        }];
    }
    (dive, lookup, now)
}

#[tokio::test]
async fn source_language_blocks_publication_while_anchor_pending() {
    let lookup = Arc::new(ControlledLookup {
        results: Arc::new(Mutex::new(HashMap::new())),
        errors: Arc::new(Mutex::new(HashSet::new())),
        started: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
        call_count: Arc::new(AtomicUsize::new(0)),
    });
    let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
    let provider = yandex_provider();

    // Anchor lookup is in flight — buffer publication must be blocked.
    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
    }
    // Directly verify state: anchor is pending, no future dive items.
    {
        let g = dive.inner.lock().unwrap();
        assert_eq!(g.anchor_language_state, AnchorLanguageState::Pending);
        assert_eq!(g.queue.future_dive_count(), 0);
    }

    lookup
        .results
        .lock()
        .unwrap()
        .insert("Anchor:Anchor".into(), LanguageHint::known("rus", 0.95));
    lookup
        .results
        .lock()
        .unwrap()
        .insert("Artist:Track 201".into(), LanguageHint::known("rus", 0.95));
    lookup
        .results
        .lock()
        .unwrap()
        .insert("Artist:Track 203".into(), LanguageHint::instrumental());
    lookup.release.notify_one();
    for _ in 0..4 {
        lookup.release.notify_one();
        tokio::task::yield_now().await;
    }

    // Wait for the async lookup to complete and buffer to be rebuilt.
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                matches!(g.anchor_language_state, AnchorLanguageState::Known)
                    && g.queue.future_dive_count() > 0
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("anchor should resolve and buffer should be rebuilt");

    let g = dive.inner.lock().unwrap();
    assert_eq!(g.anchor_language_state, AnchorLanguageState::Known);
    // Only matching (201 rus) or instrumental (203) should be buffered.
    let buffered: Vec<_> = g
        .queue
        .items
        .iter()
        .skip(1)
        .filter(|e| e.origin == QueueItemOrigin::Dive && !e.pinned)
        .map(|e| e.track.provider_track_id("yandex").unwrap().to_string())
        .collect();
    assert!(
        buffered.iter().any(|id| id == "ym:201"),
        "matching rus candidate should be buffered: {buffered:?}"
    );
    assert!(
        buffered.iter().any(|id| id == "ym:203"),
        "instrumental candidate should be buffered: {buffered:?}"
    );
    assert!(
        !buffered.iter().any(|id| id == "ym:202"),
        "english mismatch must not be buffered: {buffered:?}"
    );
    // Current track is preserved.
    assert_eq!(g.queue.items[0].entry_id, "current");
}

#[tokio::test]
async fn source_language_blocks_publication_when_anchor_unknown() {
    let lookup = Arc::new(ControlledLookup {
        results: Arc::new(Mutex::new(HashMap::new())),
        errors: Arc::new(Mutex::new(HashSet::new())),
        started: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
        call_count: Arc::new(AtomicUsize::new(0)),
    });
    let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
    let provider = yandex_provider();

    lookup
        .results
        .lock()
        .unwrap()
        .insert("Anchor:Anchor".into(), LanguageHint::unknown());
    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
    }
    lookup.release.notify_one();

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                matches!(g.anchor_language_state, AnchorLanguageState::Unknown)
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("anchor should resolve to unknown");

    // Strict mode must not be disabled — no candidates published.
    {
        let mut g = dive.inner.lock().unwrap();
        let expired_at = g.language_cache["ym:100"].1 + LANGUAGE_NEGATIVE_TTL_SECS;
        dive.schedule_language_enrichment_locked(&mut g, &provider, expired_at);
        assert!(!g.language_cache.contains_key("ym:100"));
        assert!(g.language_inflight.contains("ym:100"));
        assert_eq!(g.anchor_language_state, AnchorLanguageState::Pending);
        assert_eq!(g.queue.future_dive_count(), 0);
        // Current track preserved.
        assert_eq!(g.queue.items[0].entry_id, "current");
    }
}

#[tokio::test]
async fn source_language_allows_all_when_anchor_instrumental() {
    let lookup = Arc::new(ControlledLookup {
        results: Arc::new(Mutex::new(HashMap::new())),
        errors: Arc::new(Mutex::new(HashSet::new())),
        started: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
        call_count: Arc::new(AtomicUsize::new(0)),
    });
    let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
    let provider = yandex_provider();

    // Resolve anchor to Instrumental — neutral, no language restriction.
    {
        let mut g = dive.inner.lock().unwrap();
        for item in &mut g.pool.items {
            let id = item.track.provider_track_id("yandex").unwrap().to_string();
            let title = item.track.title.clone();
            item.track = TrackIdentity::from_source_track(
                &track(&id, &format!("Artist {id}"), &title, &["electronic"]),
                "yandex",
            );
        }
        g.language_cache
            .insert("201".into(), (LanguageHint::known("rus", 0.95), now));
        g.language_cache
            .insert("202".into(), (LanguageHint::known("eng", 0.95), now));
        g.language_cache
            .insert("203".into(), (LanguageHint::instrumental(), now));
        g.language_cache
            .insert("204".into(), (LanguageHint::unknown(), now));
    }
    lookup
        .results
        .lock()
        .unwrap()
        .insert("Anchor:Anchor".into(), LanguageHint::instrumental());
    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
    }
    lookup.release.notify_one();

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                matches!(g.anchor_language_state, AnchorLanguageState::Instrumental)
                    && g.queue.future_dive_count() > 0
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("anchor should resolve to instrumental");
    assert_eq!(lookup.call_count.load(Ordering::SeqCst), 1);

    {
        let g = dive.inner.lock().unwrap();
        assert_eq!(g.anchor_language_state, AnchorLanguageState::Instrumental);
        // Language eligibility is independent of the artist-diversity policy.
        let buffered: Vec<_> = g
            .queue
            .items
            .iter()
            .skip(1)
            .filter(|e| e.origin == QueueItemOrigin::Dive && !e.pinned)
            .map(|e| e.track.provider_track_id("yandex").unwrap().to_string())
            .collect();
        for id in ["ym:201", "ym:202", "ym:203", "ym:204"] {
            assert!(
                buffered.iter().any(|candidate| candidate == id),
                "candidate {id} should be eligible when anchor is instrumental: {buffered:?}"
            );
        }
    }
}

#[tokio::test]
async fn source_language_retries_anchor_on_error_with_backoff() {
    let lookup = Arc::new(ControlledLookup {
        results: Arc::new(Mutex::new(HashMap::new())),
        errors: Arc::new(Mutex::new(HashSet::new())),
        started: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
        call_count: Arc::new(AtomicUsize::new(0)),
    });
    let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
    let provider = yandex_provider();

    // First call returns an error.
    lookup.errors.lock().unwrap().insert("Anchor:Anchor".into());
    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
    }
    lookup.release.notify_one();

    // Wait for first attempt and retry.
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            let count = lookup.call_count.load(Ordering::SeqCst);
            let state = {
                let g = dive.inner.lock().unwrap();
                g.anchor_language_state
            };
            if count >= 2 && matches!(state, AnchorLanguageState::Error) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("anchor lookup should retry on error");

    {
        let g = dive.inner.lock().unwrap();
        assert_eq!(g.anchor_language_state, AnchorLanguageState::Error);
        assert!(g.language_failures["ym:100"].failures > 0);
        assert!(dive
            .db
            .get_track_language("yandex", "ym:100", now)
            .unwrap()
            .is_none());
        // No candidates published while anchor is in error state.
        assert_eq!(g.queue.future_dive_count(), 0);
    }
}

#[test]
fn language_retry_is_bounded_and_honors_retry_after() {
    let now = tokio::time::Instant::now();
    let mut retry = LanguageRetry {
        lookup_key: "recording".into(),
        failures: 1,
        not_before: now + std::time::Duration::from_secs(60),
    };
    assert!(retry.blocks("recording"));
    assert!(!retry.blocks("corrected recording"));
    retry.not_before = now;
    assert!(!retry.blocks("recording"));
    retry.failures = LANGUAGE_MAX_RETRIES + 1;
    assert!(retry.blocks("recording"));
    assert_eq!(
        language_retry_delay(&LookupFailure::Timeout, 3).as_secs(),
        4
    );
    assert_eq!(
        language_retry_delay(
            &LookupFailure::RateLimited {
                retry_after_secs: Some(60)
            },
            1
        )
        .as_secs(),
        60
    );
}

#[tokio::test]
async fn source_language_ignores_stale_anchor_result_after_change() {
    let lookup = Arc::new(ControlledLookup {
        results: Arc::new(Mutex::new(HashMap::new())),
        errors: Arc::new(Mutex::new(HashSet::new())),
        started: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
        call_count: Arc::new(AtomicUsize::new(0)),
    });
    let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
    let provider = yandex_provider();
    let notifications = Arc::new(AtomicUsize::new(0));
    let observed = notifications.clone();
    dive.set_recovery_notify(Arc::new(move || {
        observed.fetch_add(1, Ordering::SeqCst);
    }));

    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
    }
    tokio::time::timeout(std::time::Duration::from_secs(2), lookup.started.notified())
        .await
        .expect("lookup should start");

    // Change anchor to a different track while lookup is in flight.
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:999",
        "NewAnchor",
        "NewAnchor",
        &["electronic"],
    ))));

    // The old lookup may update recording metadata, but not the new session.
    lookup
        .results
        .lock()
        .unwrap()
        .insert("Anchor:Anchor".into(), LanguageHint::known("rus", 0.95));
    lookup.release.notify_one();

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                g.language_inflight.is_empty()
                    && g.anchor_language_state == AnchorLanguageState::Pending
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("stale lookup should release its slot");

    {
        let g = dive.inner.lock().unwrap();
        // Old lookup result should not change the state — still pending for new anchor.
        assert_eq!(g.anchor_language_state, AnchorLanguageState::Pending);
        assert_eq!(g.queue.future_dive_count(), 0);
        assert_eq!(g.language_cache["ym:100"].0.known_language(), Some("rus"));
    }
    assert_eq!(
        dive.db
            .get_track_language("yandex", "ym:100", now)
            .unwrap()
            .unwrap()
            .language
            .as_deref(),
        Some("rus")
    );
    assert_eq!(notifications.load(Ordering::SeqCst), 0);
}
