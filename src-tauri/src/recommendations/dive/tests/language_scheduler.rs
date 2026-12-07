use super::*;

#[tokio::test]
async fn strict_language_revalidates_buffered_future_after_candidate_enrichment() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{LanguageHint, LanguageLookup, LanguageRequest};
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct ForeignLookup {
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for ForeignLookup {
        async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(LookupOutcome::Resolved(LanguageHint::known("eng", 0.95)))
        }
    }

    let yandex_track = |id: &str, title: &str| distinct_yandex_artist(id, title, &[]);
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let db = Database::open_in_memory().unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        None,
        Arc::new(ForeignLookup {
            started: started.clone(),
            release: release.clone(),
        }),
    );
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:100",
        "Anchor",
        "Anchor",
        &[],
    ))));
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.state = DiveState::Active;
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
        // Only the foreign candidate needs a lookup; the rest are already Russian.
        g.language_cache
            .insert("ym:202".into(), (LanguageHint::known("rus", 0.95), now));
        g.language_cache
            .insert("ym:203".into(), (LanguageHint::known("rus", 0.95), now));
        g.pool.items = (201..=203)
            .map(|id| {
                let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &[]);
                item.track = yandex_track(&format!("ym:{id}"), &format!("Track {id}"));
                item
            })
            .collect();
        g.queue.current_index = Some(0);
        g.queue.items = vec![
            QueueEntry {
                entry_id: "current".into(),
                track: yandex_track("ym:300", "Current"),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            },
            QueueEntry {
                entry_id: "manual".into(),
                track: yandex_track("ym:301", "Manual"),
                origin: QueueItemOrigin::Manual,
                pinned: true,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            },
            QueueEntry {
                entry_id: "foreign".into(),
                track: yandex_track("ym:201", "Foreign"),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            },
        ];
        g.queue.played_history = vec![QueueEntry {
            entry_id: "history".into(),
            track: yandex_track("ym:302", "History"),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        }];
    }
    let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock,
    });
    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        assert_eq!(g.language_inflight.len(), 1);
        assert!(g.language_inflight.contains("ym:201"));
    }
    tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if !dive
                .inner
                .lock()
                .unwrap()
                .queue
                .items
                .iter()
                .any(|entry| entry.entry_id == "foreign")
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let g = dive.inner.lock().unwrap();
    assert_eq!(g.queue.items[0].entry_id, "current");
    assert_eq!(g.queue.items[1].entry_id, "manual");
    assert_eq!(g.queue.played_history[0].entry_id, "history");
    assert!(!g
        .queue
        .items
        .iter()
        .any(|entry| entry.entry_id == "foreign"));
    assert!(g.queue.future_dive_count() > 0);
    assert!(g
        .queue
        .items
        .iter()
        .all(|entry| { entry.track.provider_track_id("yandex") != Some("ym:201") }));
}

#[tokio::test]
async fn anchor_language_completion_enriches_candidates_and_revalidates_buffer() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{LanguageHint, LanguageLookup, LanguageRequest};
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct RecordingLookup {
        requests: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for RecordingLookup {
        async fn lookup(&self, request: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.requests.lock().unwrap().push(request.title.clone());
            let language = if request.title.contains("Foreign") {
                "eng"
            } else {
                "rus"
            };
            Ok(LookupOutcome::Resolved(LanguageHint::known(language, 0.95)))
        }
    }

    let requests = Arc::new(Mutex::new(Vec::new()));
    let db = Database::open_in_memory().unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        None,
        Arc::new(RecordingLookup {
            requests: requests.clone(),
        }),
    );
    let yandex_track = |id: &str, title: &str| distinct_yandex_artist(id, title, &[]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:100",
        "Anchor",
        "Anchor",
        &[],
    ))));
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.state = DiveState::Active;
        g.pool.items = [
            ("201", "Foreign"),
            ("202", "Russian"),
            ("203", "Pool 203"),
            ("204", "Pool 204"),
        ]
        .into_iter()
        .map(|(id, title)| {
            let mut item = candidate(&format!("ym:{id}"), title, &[]);
            item.track = yandex_track(&format!("ym:{id}"), title);
            item
        })
        .collect();
        g.queue.current_index = Some(0);
        g.queue.items = vec![
            QueueEntry {
                entry_id: "current".into(),
                track: yandex_track("ym:300", "Current"),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            },
            QueueEntry {
                entry_id: "foreign".into(),
                track: yandex_track("ym:201", "Foreign"),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            },
            QueueEntry {
                entry_id: "russian".into(),
                track: yandex_track("ym:202", "Russian"),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            },
        ];
    }
    let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock,
    });
    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        /* Anchor-first: candidates are not scheduled until the anchor
        lookup reaches a definitive outcome. */
        assert!(g.language_inflight.contains("ym:100"));
        assert!(!g.language_inflight.contains("ym:201"));
    }

    let completed = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let ready = {
                let g = dive.inner.lock().unwrap();
                ["ym:100", "ym:201", "ym:202", "ym:203", "ym:204"]
                    .iter()
                    .all(|key| g.language_cache.contains_key(*key))
                    && !g
                        .queue
                        .items
                        .iter()
                        .any(|entry| entry.entry_id == "foreign")
                    && g.queue.future_dive_count() > 0
            };
            if ready {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await;
    assert!(
        completed.is_ok(),
        "language enrichment did not complete: {:?}",
        requests.lock().unwrap()
    );

    let recorded = requests.lock().unwrap().clone();
    assert_eq!(
        recorded
            .iter()
            .filter(|title| title.as_str() == "Anchor")
            .count(),
        1,
        "the anchor must not be looked up again: {recorded:?}"
    );
    let position = |needle: &str| {
        recorded
            .iter()
            .position(|title| title == needle)
            .unwrap_or_else(|| panic!("missing {needle}: {recorded:?}"))
    };
    let anchor = position("Anchor");
    let foreign = position("Foreign");
    assert_eq!(anchor, 0, "anchor must be resolved first: {recorded:?}");
    assert!(
        foreign < position("Pool 203"),
        "nearest future track must be looked up before pool-only candidates: {recorded:?}"
    );
    assert!(
        position("Russian") < position("Pool 203"),
        "the whole nearest future buffer must precede pool-only candidates: {recorded:?}"
    );

    let g = dive.inner.lock().unwrap();
    assert!(g.language_inflight.is_empty());
    assert!(!g
        .queue
        .items
        .iter()
        .any(|entry| entry.entry_id == "foreign"));
    assert!(g.queue.future_dive_count() > 0);
    for entry in g
        .queue
        .items
        .iter()
        .filter(|entry| entry.origin == QueueItemOrigin::Dive && !entry.pinned)
    {
        let Some(key) = entry
            .track
            .provider_track_id("yandex")
            .and_then(language_track_key)
        else {
            continue;
        };
        if let Some(language) = g
            .language_cache
            .get(&key)
            .and_then(|(hint, _)| hint.known_language())
        {
            assert_ne!(
                language, "eng",
                "strict affinity must not buffer a confirmed language mismatch"
            );
        }
    }
}

#[tokio::test]
async fn source_language_defers_buffer_until_anchor_resolved() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{
        LanguageHint, LanguageLookup, LanguageRequest, LanguageStatus,
    };
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct DelayedAnchorLookup {
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for DelayedAnchorLookup {
        async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)))
        }
    }

    let yandex_track = |id: &str, title: &str| distinct_yandex_artist(id, title, &[]);
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let db = Database::open_in_memory().unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        None,
        Arc::new(DelayedAnchorLookup {
            started: started.clone(),
            release: release.clone(),
        }),
    );
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:100",
        "Anchor",
        "Anchor",
        &[],
    ))));
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.state = DiveState::Active;
        // 201 = rus (match), 202 = eng (mismatch), 203 = instrumental, 204 = unknown (uncached).
        g.language_cache
            .insert("ym:201".into(), (LanguageHint::known("rus", 0.95), now));
        g.language_cache
            .insert("ym:202".into(), (LanguageHint::known("eng", 0.95), now));
        g.language_cache
            .insert("ym:203".into(), (LanguageHint::instrumental(), now));
        g.pool.items = (201..=204)
            .map(|id| {
                let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &[]);
                item.track = yandex_track(&format!("ym:{id}"), &format!("Track {id}"));
                item
            })
            .collect();
        g.queue.current_index = Some(0);
        g.queue.items = vec![QueueEntry {
            entry_id: "current".into(),
            track: yandex_track("ym:300", "Current"),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        }];
    }
    let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock,
    });
    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        // Anchor lookup is in flight; no unverified recommendations may be published yet.
        assert!(g.language_inflight.contains("ym:100"));
        assert!(!g.language_cache.contains_key("ym:100"));
        assert_eq!(g.queue.future_dive_count(), 0);
    }
    tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    // While anchor lookup is in flight, the English candidate must not enter the buffer.
    assert_eq!(dive.inner.lock().unwrap().queue.future_dive_count(), 0);
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let ready = {
                let g = dive.inner.lock().unwrap();
                g.language_cache.contains_key("ym:100") && g.queue.future_dive_count() > 0
            };
            if ready {
                break;
            }
            drop(dive.inner.lock().unwrap());
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let g = dive.inner.lock().unwrap();
    assert_eq!(g.queue.items[0].entry_id, "current");
    assert_eq!(
        g.queue.items[0].track.provider_track_id("yandex"),
        Some("ym:300")
    );
    // Only matching-language or instrumental candidates are in the buffer.
    let mut buffered_keys = Vec::new();
    for entry in g.queue.items.iter().skip(1) {
        if entry.origin != QueueItemOrigin::Dive || entry.pinned {
            continue;
        }
        let key = entry
            .track
            .provider_track_id("yandex")
            .and_then(language_track_key);
        buffered_keys.push(key.clone().unwrap_or_default());
        let hint = key
            .as_ref()
            .and_then(|k| g.language_cache.get(k))
            .map(|(h, _)| h);
        match hint {
            Some(h) if h.status == LanguageStatus::Instrumental => {}
            Some(h) => assert_eq!(
                h.known_language(),
                Some("rus"),
                "buffered candidate must match anchor language: {:?}",
                entry.entry_id
            ),
            None => panic!("uncached candidate in buffer: {:?}", entry.entry_id),
        }
    }
    // English mismatch (202) and unknown (204) must not be buffered.
    assert!(!buffered_keys.contains(&"ym:202".to_string()));
    assert!(!buffered_keys.contains(&"ym:204".to_string()));
    // At least one matching candidate (201 rus or 203 instrumental) must be buffered.
    assert!(
        buffered_keys.contains(&"ym:201".to_string())
            || buffered_keys.contains(&"ym:203".to_string()),
        "buffer must contain matching or instrumental candidates: {buffered_keys:?}"
    );
}
