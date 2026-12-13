use super::*;

#[test]
fn reservation_invalidated_on_language_change() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::LanguageHint;
    let dive = controller_with_reservable_buffer();
    let reservation = dive
        .prepare_reservation(&reservation_snapshot(30))
        .unwrap()
        .unwrap();
    let revision = dive.anchor_revision();

    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.language_cache.insert(
            "ym:900".into(),
            (LanguageHint::known("eng", 0.9), crate::db::now_epoch()),
        );
    }

    dive.rebuild_future_after_anchor_language(revision, None);

    assert_reservation_gone(&dive, reservation.reservation_id);
}

#[test]
fn language_affinity_uses_stable_anchor_and_unknown_is_neutral() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::LanguageHint;
    let dive = controller();
    let now = crate::db::now_epoch();
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:100",
        "Anchor",
        "Anchor",
        &["electronic"],
    ))));
    let pool = CandidatePool {
        items: ["101", "102", "103"]
            .into_iter()
            .map(|id| {
                let mut item = candidate(&format!("ym:{id}"), id, &["electronic"]);
                item.track = TrackIdentity::from_source_track(
                    &track(&format!("ym:{id}"), "Artist", id, &["electronic"]),
                    "yandex",
                );
                item
            })
            .collect(),
        target_size: 3,
        created_at: now,
    };
    let snap = dive.intelligence.lock().unwrap().snapshot();
    let ranked = dive
        .ranking_engine
        .rank(&pool, &snap, &RankingContext::default());
    let mut g = dive.inner.lock().unwrap();
    g.language_cache
        .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
    g.language_cache
        .insert("ym:101".into(), (LanguageHint::known("rus", 0.95), now));
    g.language_cache
        .insert("ym:102".into(), (LanguageHint::known("eng", 0.95), now));
    // A later automatic track must not replace the explicit session anchor.
    g.seed = DiveSeedContext::from_track(Some(&track("ym:102", "Auto", "Auto", &["electronic"])));
    let mut score = |preset| {
        g.config.language_affinity_preset = preset;
        let mut rows = ranked.clone();
        DiveController::apply_language_adjustment(&mut rows, &g, now);
        rows.iter()
            .map(|r| {
                let id = r
                    .candidate
                    .track
                    .provider_track_id("yandex")
                    .unwrap()
                    .to_string();
                let base = ranked
                    .iter()
                    .find(|r| r.candidate.track.provider_track_id("yandex") == Some(id.as_str()))
                    .unwrap();
                (id, r.breakdown.final_score - base.breakdown.final_score)
            })
            .collect::<HashMap<_, _>>()
    };
    let flexible = score(LanguageAffinityPreset::Flexible);
    assert!(flexible.values().all(|v| *v == 0.0));
    let balanced = score(LanguageAffinityPreset::Balanced);
    let strong = score(LanguageAffinityPreset::SourceLanguage);
    assert!(strong["ym:101"] > balanced["ym:101"] && balanced["ym:101"] > 0.0);
    assert!(balanced["ym:102"] < 0.0);
    // Strict affinity removes confirmed mismatches instead of only penalizing them.
    assert!(!strong.contains_key("ym:102"));
    assert!(!strong.contains_key("ym:103"));
    g.config.language_affinity_preset = LanguageAffinityPreset::Balanced;
    let mut stale = ranked.clone();
    DiveController::apply_language_adjustment(&mut stale, &g, now + 86_400);
    assert_eq!(stale.len(), ranked.len());
    assert!(stale
        .iter()
        .zip(&ranked)
        .all(|(a, b)| a.breakdown.final_score == b.breakdown.final_score));
}

#[test]
fn source_language_gate_keeps_only_matching_or_instrumental_when_anchor_is_known() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::LanguageHint;

    let dive = controller();
    let now = crate::db::now_epoch();
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:100",
        "Anchor",
        "Anchor",
        &["electronic"],
    ))));
    let pool = CandidatePool {
        items: ["101", "102", "103", "104"]
            .into_iter()
            .map(|id| {
                let mut item = candidate(&format!("ym:{id}"), id, &["electronic"]);
                item.track = TrackIdentity::from_source_track(
                    &track(&format!("ym:{id}"), "Artist", id, &["electronic"]),
                    "yandex",
                );
                item
            })
            .collect(),
        target_size: 4,
        created_at: now,
    };
    let snapshot = dive.intelligence.lock().unwrap().snapshot();
    let mut ranked = dive
        .ranking_engine
        .rank(&pool, &snapshot, &RankingContext::default());
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
        g.language_cache
            .insert("ym:101".into(), (LanguageHint::known("rus", 0.95), now));
        g.language_cache
            .insert("ym:102".into(), (LanguageHint::known("eng", 0.95), now));
        g.language_cache
            .insert("ym:104".into(), (LanguageHint::instrumental(), now));
        DiveController::apply_language_adjustment(&mut ranked, &g, now);
    }
    let admitted: HashSet<_> = ranked
        .iter()
        .filter_map(|item| item.candidate.track.provider_track_id("yandex"))
        .collect();
    assert_eq!(admitted, HashSet::from(["ym:101", "ym:104"]));
    assert!(pool
        .items
        .iter()
        .any(|item| item.track.provider_track_id("yandex") == Some("ym:103")));
}

#[test]
fn language_revalidation_removes_authoritative_future_and_invalidates_prefetch() {
    use crate::queue::{
        PlaybackEntry, PlaybackQueue, PlaybackQueueError, PlaybackReplacement, PlaybackTarget,
        QueueOrigin,
    };
    use crate::recommendations::dive::LanguageAffinityPreset;
    let dive = controller();
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:100",
        "Anchor",
        "Anchor",
        &[],
    ))));
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.9), now));
        g.language_cache
            .insert("ym:101".into(), (LanguageHint::known("eng", 0.9), now));
    }
    let db = Database::open_in_memory().unwrap();
    let queue = PlaybackQueue::with_db(db.clone());
    let entry = |id: &str, track_id: &str, origin| PlaybackEntry {
        id: id.into(),
        origin,
        track: track(track_id, "Artist", id, &[]),
    };
    let initial = queue
        .replace(
            0,
            PlaybackReplacement {
                entries: vec![
                    entry("history", "ym:101", QueueOrigin::Dive),
                    entry("current", "ym:101", QueueOrigin::Dive),
                    entry("removed", "ym:101", QueueOrigin::Dive),
                    entry("manual", "ym:101", QueueOrigin::Manual),
                    entry("pinned", "ym:101", QueueOrigin::Pinned),
                ],
                current_index: Some(1),
                exclusions: vec![],
            },
        )
        .unwrap();
    let prefetch = crate::audio::PrefetchSlot::new();
    let old_generation = prefetch.begin();
    assert!(prefetch.set_if_current(
        old_generation,
        crate::audio::PrefetchEntry {
            playback_entry_id: "removed".into(),
            track_id: "ym:101".into(),
            url: "https://example.test".into(),
            is_hls: false,
            hls: None,
            progressive: Some(vec![1]),
            progressive_total: None,
            valid_until: None,
        }
    ));
    assert_eq!(
        dive.next_authorized_playback(&queue, Some("current"))
            .unwrap(),
        (initial.revision, Some("manual".into()))
    );
    assert_eq!(queue.state(), initial);
    let notifications = Arc::new(Mutex::new(Vec::new()));
    let captured = notifications.clone();
    dive.set_playback_sync(
        queue.clone(),
        prefetch.clone(),
        Arc::new(move |state| captured.lock().unwrap().push(state)),
    );
    let revision = dive.anchor_revision();
    dive.revalidate_playback_language(revision.wrapping_add(1));
    assert_eq!(queue.state(), initial);
    db.with_conn(|conn| {
        conn.execute_batch("CREATE TRIGGER fail_queue_write BEFORE INSERT ON app_settings WHEN NEW.key = 'playback_queue_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
        Ok(())
    }).unwrap();
    dive.revalidate_playback_language(revision);
    assert_eq!(queue.state(), initial);
    assert!(notifications.lock().unwrap().is_empty());
    assert_eq!(
        dive.with_authorized_playback(
            &queue,
            PlaybackTarget::PrefetchFrom("current"),
            "removed",
            "ym:101",
            true,
            || panic!("blocked occurrence cannot publish")
        )
        .unwrap(),
        None::<()>
    );
    let reopened = PlaybackQueue::with_db(db.clone());
    assert_eq!(reopened.state(), initial);
    assert_eq!(
        dive.with_authorized_playback(
            &reopened,
            PlaybackTarget::PrefetchFrom("current"),
            "removed",
            "ym:101",
            true,
            || panic!("current policy must reject without the in-memory block")
        )
        .unwrap(),
        None::<()>
    );
    assert!(prefetch
        .take_if_matches("ym:101", Some("removed"))
        .is_none());
    let old_generation = prefetch.begin();
    assert!(prefetch.set_if_current(
        old_generation,
        crate::audio::PrefetchEntry {
            playback_entry_id: "removed".into(),
            track_id: "ym:101".into(),
            url: "https://example.test".into(),
            is_hls: false,
            hls: None,
            progressive: Some(vec![1]),
            progressive_total: None,
            valid_until: None,
        }
    ));
    db.with_conn(|conn| {
        conn.execute_batch("DROP TRIGGER fail_queue_write")?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        queue.replace(
            initial.revision,
            PlaybackReplacement {
                entries: initial.entries.clone(),
                current_index: Some(2),
                exclusions: vec![],
            }
        ),
        Err(PlaybackQueueError::LanguageRevalidationPending)
    );
    let mut attempts = 0;
    dive.revalidate_playback_language_with(revision, || {
        assert!(dive.inner.try_lock().is_ok());
        assert!(dive.transaction_guard.try_lock().is_err());
        attempts += 1;
        if attempts == 1 {
            queue
                .replace(
                    initial.revision,
                    PlaybackReplacement {
                        entries: initial.entries.clone(),
                        current_index: initial.current_index,
                        exclusions: vec!["keep".into()],
                    },
                )
                .unwrap();
        }
    });
    assert_eq!(attempts, 2);
    let result = queue.state();
    assert_eq!(result.revision, initial.revision + 2);
    assert_eq!(result.exclusions, ["keep"]);
    assert_eq!(result.current_index, Some(1));
    assert_eq!(
        result
            .entries
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["history", "current", "manual", "pinned"]
    );
    assert_eq!(
        result.entries[result.current_index.unwrap() + 1].id,
        "manual"
    );
    assert_eq!(
        dive.with_authorized_playback(
            &queue,
            PlaybackTarget::PrefetchFrom("current"),
            "removed",
            "ym:101",
            true,
            || panic!("removed occurrence cannot publish")
        )
        .unwrap(),
        None::<()>
    );
    assert_eq!(
        dive.with_authorized_playback(
            &queue,
            PlaybackTarget::PrefetchFrom("current"),
            "manual",
            "ym:101",
            true,
            || "published"
        )
        .unwrap(),
        Some("published")
    );
    assert!(result.entries.iter().all(|entry| entry.id != "removed"));
    assert_eq!(
        notifications.lock().unwrap().as_slice(),
        std::slice::from_ref(&result)
    );
    assert!(!prefetch.set_if_current(
        old_generation,
        crate::audio::PrefetchEntry {
            playback_entry_id: "removed".into(),
            track_id: "ym:101".into(),
            url: "https://example.test".into(),
            is_hls: false,
            hls: None,
            progressive: Some(vec![1]),
            progressive_total: None,
            valid_until: None,
        }
    ));
    assert!(prefetch
        .take_if_matches("ym:101", Some("removed"))
        .is_none());
    assert!(matches!(
        queue.replace(
            initial.revision,
            PlaybackReplacement {
                entries: initial.entries,
                current_index: Some(1),
                exclusions: vec![],
            }
        ),
        Err(PlaybackQueueError::RevisionConflict { .. })
    ));
}

#[test]
fn each_candidate_language_result_refills_without_waiting_for_other_lookups() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::LanguageHint;

    let dive = controller();
    let now = crate::db::now_epoch();
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:100",
        "Anchor",
        "Anchor",
        &["electronic"],
    ))));
    let yandex_track = |id: &str| distinct_yandex_artist(id, id, &["electronic"]);
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 3;
        g.state = DiveState::Active;
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
        g.language_cache
            .insert("ym:101".into(), (LanguageHint::known("rus", 0.95), now));
        g.language_inflight.insert("ym:102".into());
        for id in ["101", "102"] {
            let mut item = candidate(&format!("ym:{id}"), id, &["electronic"]);
            item.track = yandex_track(&format!("ym:{id}"));
            g.pool.items.push(item);
        }
        g.queue.current_index = Some(0);
        g.queue.items.push(QueueEntry {
            entry_id: "current".into(),
            track: yandex_track("ym:300"),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
    }

    dive.revalidate_future_after_candidate_language(dive.anchor_revision(), None);

    let g = dive.inner.lock().unwrap();
    assert_eq!(g.queue.items[0].entry_id, "current");
    assert!(g
        .queue
        .items
        .iter()
        .any(|entry| entry.track.provider_track_id("yandex") == Some("ym:101")));
    assert!(g.language_inflight.contains("ym:102"));
    assert!(g
        .pool
        .items
        .iter()
        .any(|item| item.track.provider_track_id("yandex") == Some("ym:102")));
}

#[tokio::test]
async fn language_enrichment_is_background_and_coalesces_requests() {
    use crate::recommendations::language::{LanguageHint, LanguageLookup, LanguageRequest};
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct SlowLookup {
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for SlowLookup {
        async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)))
        }
    }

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
        Arc::new(SlowLookup {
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
        // Language enrichment is gated on non-Flexible affinity; opt in explicitly.
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::SourceLanguage;
        g.state = DiveState::Active;
        dive.schedule_language_enrichment_locked(&mut g, &provider, crate::db::now_epoch());
        dive.schedule_language_enrichment_locked(&mut g, &provider, crate::db::now_epoch());
        assert_eq!(g.language_inflight.len(), 1);
        assert!(g.language_cache.is_empty());
    }
    tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    assert!(dive.inner.lock().unwrap().language_cache.is_empty());
    release.notify_one();
}

#[test]
fn queued_dive_entry_with_missing_or_expired_language_cache_is_not_skipped() {
    use crate::queue::{
        PlaybackEntry, PlaybackQueue, PlaybackReplacement, PlaybackTarget, QueueOrigin,
    };
    use crate::recommendations::dive::LanguageAffinityPreset;

    let dive = controller();
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:100",
        "Anchor",
        "Anchor",
        &[],
    ))));
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.9), now));
    }
    let queue = PlaybackQueue::new();
    let entry = |id: &str, track_id: &str, origin| PlaybackEntry {
        id: id.into(),
        origin,
        track: track(track_id, "Artist", id, &[]),
    };
    let initial = queue
        .replace(
            0,
            PlaybackReplacement {
                entries: vec![
                    entry("current", "ym:100", QueueOrigin::Manual),
                    entry("uncached-dive", "ym:201", QueueOrigin::Dive),
                    entry("manual-after", "ym:202", QueueOrigin::Manual),
                ],
                current_index: Some(0),
                exclusions: vec![],
            },
        )
        .unwrap();

    assert_eq!(
        dive.next_authorized_playback(&queue, Some("current"))
            .unwrap(),
        (initial.revision, Some("uncached-dive".into()))
    );
    assert_eq!(
        dive.with_authorized_playback(
            &queue,
            PlaybackTarget::PrefetchFrom("current"),
            "uncached-dive",
            "ym:201",
            true,
            || "authorized",
        )
        .unwrap(),
        Some("authorized")
    );

    {
        let mut g = dive.inner.lock().unwrap();
        g.language_cache.clear();
        g.language_cache
            .insert("ym:201".into(), (LanguageHint::known("eng", 0.9), now));
    }
    assert_eq!(
        dive.next_authorized_playback(&queue, Some("current"))
            .unwrap(),
        (initial.revision, Some("uncached-dive".into()))
    );

    {
        let mut g = dive.inner.lock().unwrap();
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.9), now));
    }
    assert_eq!(
        dive.next_authorized_playback(&queue, Some("current"))
            .unwrap(),
        (initial.revision, Some("manual-after".into()))
    );
}
