use super::*;

#[tokio::test]
async fn language_scheduler_cancels_waiters_before_network() {
    let lookup = Arc::new(ControlledLookup {
        results: Arc::new(Mutex::new(HashMap::new())),
        errors: Arc::new(Mutex::new(HashSet::new())),
        started: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
        call_count: Arc::new(AtomicUsize::new(0)),
    });
    let (dive, _, now) = setup_source_language_dive(lookup.clone());
    let provider = yandex_provider();
    let permit = dive.language_gate.acquire().await.unwrap();
    {
        let mut g = dive.inner.lock().unwrap();
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 1.0), now));
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        assert_eq!(g.language_inflight.len(), 4);
    }
    tokio::task::yield_now().await;
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:999",
        "New",
        "New",
        &[],
    ))));
    {
        let mut g = dive.inner.lock().unwrap();
        assert!(g.language_inflight.is_empty());
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        assert_eq!(g.language_inflight, HashSet::from(["ym:999".into()]));
    }
    drop(permit);
    tokio::time::timeout(std::time::Duration::from_secs(2), lookup.started.notified())
        .await
        .unwrap();
    assert_eq!(
        dive.inner.lock().unwrap().language_running.as_deref(),
        Some("ym:999")
    );
    assert_eq!(lookup.call_count.load(Ordering::SeqCst), 1);
    lookup.release.notify_one();
}

#[test]
fn language_scheduler_budget_is_independent_of_full_cache() {
    let dive = controller();
    let now = crate::db::now_epoch();
    let mut g = dive.inner.lock().unwrap();
    for id in 10_000..10_000 + MAX_LANGUAGE_CACHE_ENTRIES {
        g.language_cache
            .insert(format!("ym:{id}"), (LanguageHint::known("rus", 1.0), now));
    }
    for id in 201..=203 {
        let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &[]);
        item.track = TrackIdentity::from_source_track(
            &track(&format!("ym:{id}"), "Artist", &format!("Track {id}"), &[]),
            "yandex",
        );
        g.pool.items.push(item);
    }
    let disliked = HashSet::from([g.pool.items[0].track.canonical_key.clone()]);
    for id in 20_000..20_000 + MAX_LANGUAGE_OUTSTANDING - 1 {
        g.language_inflight.insert(format!("ym:{id}"));
    }
    let batch = dive.collect_candidate_language_requests(&g, "ym:100", now, Some(&disliked), None);
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].0, "ym:202");
    g.language_inflight.insert(batch[0].0.clone());
    assert!(dive
        .collect_candidate_language_requests(&g, "ym:100", now, Some(&disliked), None)
        .is_empty());
}

#[tokio::test]
async fn repeated_manual_anchor_selection_rebuilds_buffer_with_fatigue() {
    use crate::recommendations::dive::state::DiveState;
    use crate::recommendations::dive::QueueItemOrigin;
    use crate::recommendations::listening::{
        InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
    };
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::RegisteredProvider;
    use std::collections::HashSet;
    use std::sync::Arc;

    let raw_tracks: Vec<Track> = (1..=12)
        .map(|i| {
            let artist_idx = (i - 1) / 3 + 1;
            Track {
                id: format!("mock:t{i}"),
                title: format!("Track {i}"),
                artist: format!("Artist {artist_idx}"),
                duration_ms: 200_000,
                release_year: Some(2023),
                thumbnail_url: None,
                avatar_url: None,
                artist_id: Some(format!("a{artist_idx}")),
                artist_credits: vec![],
                permalink_url: None,
                playable: true,
                unavailable_kind: None,
                unavailable_reason: None,
                genres: vec!["electronic".into()],
                tags: vec![],
                genre_source: Some("mock".into()),
                genre_source_level: None,
                genre_confidence: Some(1.0),
                recording_mbid: None,
            }
        })
        .collect();
    let tracks: Vec<TrackIdentity> = raw_tracks
        .iter()
        .map(|t| TrackIdentity::from_source_track(t, MOCK_PROVIDER_ID))
        .collect();

    let mock = Arc::new(MockMusicProvider::new(tracks.clone(), vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock,
    });
    let dive = controller();
    dive.set_provider(Some(provider));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Balanced;
    }

    let anchor = &raw_tracks[0];
    let seed = DiveSeedContext::from_track(Some(anchor));
    let now = crate::db::now_epoch();

    // Initial enable so Dive is active (state != Disabled).
    dive.enable_with_seed(seed.clone(), now).await;

    let mut sequences: Vec<Vec<String>> = Vec::new();
    let mut revisions: Vec<u64> = Vec::new();

    for run in 0..5 {
        assert!(dive.set_seed_context_explicit(seed.clone(), "manual_search", true));
        dive.rebuild_after_manual_reselection(now);

        let g = dive.inner.lock().unwrap();
        let rev = g.anchor_revision;
        let recs: Vec<String> = g
            .queue
            .items
            .iter()
            .filter(|e| e.origin == QueueItemOrigin::Dive && !e.pinned)
            .map(|e| e.track.canonical_key.clone())
            .collect();
        drop(g);

        sequences.push(recs);
        revisions.push(rev);

        // Simulate listening to the first recommended track to accumulate Fatigue.
        if run < 4 {
            if let Some(first_key) = sequences.last().unwrap().first() {
                if let Some(track) = tracks.iter().find(|t| t.canonical_key == *first_key) {
                    let identity = track.clone();
                    dive.on_playback_event(
                        RichListeningEvent {
                            playback_id: Some(format!("pb-run-{run}")),
                            event_id: format!("event-run-{run}"),
                            kind: ListeningEventKind::PlaybackEnd,
                            artists: identity.artists.clone(),
                            track: identity,
                            origin: PlaybackOrigin::Recommendation,
                            session_id: None,
                            started_at: now,
                            ended_at: now + 200_000,
                            actual_listened_ms: 200_000,
                            duration_ms: 200_000,
                            completion_ratio: 1.0,
                            interruption: InterruptionReason::None,
                        },
                        None,
                        now,
                    );
                }
            }
        }
    }

    // anchor_revision must increment on every explicit re-selection.
    for i in 1..revisions.len() {
        assert!(
            revisions[i] > revisions[i - 1],
            "anchor_revision must increment on re-selection: {} -> {}",
            revisions[i - 1],
            revisions[i]
        );
    }

    println!("=== Repeated manual anchor selection (5 runs) ===");
    for (i, seq) in sequences.iter().enumerate() {
        println!("Run {}: {:?}", i, seq);
    }
    println!();
    for i in 0..sequences.len() {
        for j in (i + 1)..sequences.len() {
            let a: HashSet<_> = sequences[i].iter().collect();
            let b: HashSet<_> = sequences[j].iter().collect();
            let intersection = a.intersection(&b).count();
            let union = a.union(&b).count();
            let pct = if union > 0 {
                intersection as f64 / union as f64 * 100.0
            } else {
                0.0
            };
            println!(
                "Intersection run {} vs run {}: {}/{} = {:.1}%",
                i, j, intersection, union, pct
            );
        }
    }

    // Diversity must be preserved: first and last run must differ.
    assert_ne!(
        sequences[0], sequences[4],
        "recommendations should differ between first and last run"
    );

    // State must not be Disabled after the sequence.
    assert!(
        !matches!(dive.get_state(), DiveState::Disabled),
        "Dive must remain enabled after repeated manual re-selection"
    );
}

#[tokio::test]
async fn unknown_anchor_with_large_candidate_pool() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{
        LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome, UnresolvedReason,
    };
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct UnresolvedAnchorLookup {
        calls: Arc<AtomicUsize>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for UnresolvedAnchorLookup {
        async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(LookupOutcome::Unresolved(UnresolvedReason::NoMatch))
        }
    }

    let tracks: Vec<TrackIdentity> = (201..=268)
        .map(|id| distinct_yandex_artist(&format!("ym:{id}"), &format!("Track {id}"), &["pop"]))
        .collect();
    let mock = Arc::new(MockMusicProvider::new(tracks.clone(), vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock.clone(),
    });
    let lookup_calls = Arc::new(AtomicUsize::new(0));
    let db = Database::open_in_memory().unwrap();
    let queue = crate::queue::PlaybackQueue::with_db(db.clone());
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        Some(provider.clone()),
        Arc::new(UnresolvedAnchorLookup {
            calls: lookup_calls.clone(),
        }),
    );
    let anchor = track("ym:100", "Lvstlove", "UnknownAnchor", &["pop"]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.state = DiveState::Active;
        g.pool.items = (201..=268)
            .map(|id| {
                let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &["pop"]);
                item.track =
                    distinct_yandex_artist(&format!("ym:{id}"), &format!("Track {id}"), &["pop"]);
                item
            })
            .collect();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
    }

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if dive.inner.lock().unwrap().anchor_language_state == AnchorLanguageState::Unknown {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("anchor lookup should resolve to Unknown");

    // Unknown anchor blocks buffer publication but retrieval still runs to populate the pool.
    {
        let g = dive.inner.lock().unwrap();
        assert!(needs_eligible_refill(&g));
        assert!(g.eligibility.anchor_language_blocked);
        assert_eq!(g.queue.future_dive_count(), 0);
    }
    dive.refill_if_needed(None, None, now).await;
    dive.refill_after_unsuccessful_append(now).await;
    dive.maybe_schedule_proactive_refill(now);
    /* Pool already has candidates so mock may skip retrieval; buffer stays blocked. */
    {
        let g = dive.inner.lock().unwrap();
        assert!(g.eligibility.anchor_language_blocked);
        assert_eq!(g.queue.future_dive_count(), 0);
    }

    // Re-enabling Dive with cached Unknown anchor runs retrieval to refresh pool.
    dive.enable_with_seed(DiveSeedContext::from_track(Some(&anchor)), now)
        .await;
    {
        let g = dive.inner.lock().unwrap();
        assert!(g.eligibility.anchor_language_blocked);
        assert!(g.exhausted_scopes.is_empty());
        assert_eq!(g.consecutive_low_yield_refills, 0);
        assert_eq!(g.queue.future_dive_count(), 0);
        assert_eq!(lookup_calls.load(Ordering::SeqCst), 1);
    }

    // Playback authorization never blocks on Unknown/pending language state.
    queue.set_current_for_test(Some("manual"));
    let authorized = dive
        .with_authorized_playback(
            &queue,
            crate::queue::PlaybackTarget::Current,
            "manual",
            "manual",
            true,
            || "ok",
        )
        .unwrap();
    assert_eq!(authorized, Some("ok"));
}

#[tokio::test]
async fn pending_language_lookups_with_sufficient_potential_candidates() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{
        LanguageHint, LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome,
    };
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct GateLookup {
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        calls: Arc<AtomicUsize>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for GateLookup {
        async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.started.notify_one();
            self.release.notified().await;
            Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)))
        }
    }

    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let lookup_calls = Arc::new(AtomicUsize::new(0));
    let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock.clone(),
    });
    let db = Database::open_in_memory().unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        Some(provider.clone()),
        Arc::new(GateLookup {
            started: started.clone(),
            release: release.clone(),
            calls: lookup_calls.clone(),
        }),
    );
    let anchor = track("ym:100", "ooes", "последнее лето", &["electronic"]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.state = DiveState::Active;
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
        g.anchor_language_state = AnchorLanguageState::Known;
        // Model 68 tracks: 2 confirmed mismatches ("eng") + 66 awaiting language lookup.
        for id in 201..=202 {
            g.language_cache
                .insert(format!("ym:{id}"), (LanguageHint::known("eng", 0.95), now));
        }
        for id in 201..=268 {
            let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &["electronic"]);
            item.track = distinct_yandex_artist(
                &format!("ym:{id}"),
                &format!("Track {id}"),
                &["electronic"],
            );
            g.pool.items.push(item);
        }
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        let snap = dive.intelligence.lock().unwrap().snapshot();
        dive.refresh_buffer_for_exclusions_locked(&mut g, &snap, now, None, None);
        assert_eq!(g.eligibility.language_pending, 66);
        assert_eq!(g.eligibility.language_confirmed_mismatch, 2);
        assert_eq!(g.eligibility.language_inconclusive, 0);
        assert_eq!(g.eligibility.language_excluded, 68);
        assert_eq!(g.buffer_starvation_count, 0);
        assert!(
            !needs_eligible_refill(&g),
            "66 pending candidates must suppress redundant retrieval"
        );
    }

    // Neither regular refill nor forced refill nor proactive refill may expand while pending.
    dive.refill_if_needed(None, None, now).await;
    dive.refill_after_unsuccessful_append(now).await;
    dive.maybe_schedule_proactive_refill(now);
    assert_eq!(mock.request_count(), 0);

    // Resolve 6 pending tracks as "rus"; buffer must reach 4/4 with 0 provider calls.
    for _ in 0..6 {
        tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        release.notify_one();
        tokio::task::yield_now().await;
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if dive.inner.lock().unwrap().queue.future_dive_count() == 4 {
                break;
            }
            release.notify_one();
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("buffer should fill to 4/4 once enough pending candidates resolve");

    assert_eq!(
        mock.request_count(),
        0,
        "redundant retrieval caused solely by pending enrichment must be zero"
    );
    let g = dive.inner.lock().unwrap();
    assert_eq!(g.queue.future_dive_count(), 4);
    assert!(g.exhausted_scopes.is_empty());
    assert_eq!(g.consecutive_low_yield_refills, 0);
    // Zero Strict Language Gate violations: mismatches 201 and 202 must never enter buffer.
    for entry in &g.queue.items {
        let id = entry.track.provider_track_id("yandex").unwrap();
        assert_ne!(id, "ym:201");
        assert_ne!(id, "ym:202");
        assert_eq!(
            g.language_cache[id].0.known_language(),
            Some("rus"),
            "buffered candidate must be confirmed rus"
        );
    }
}
