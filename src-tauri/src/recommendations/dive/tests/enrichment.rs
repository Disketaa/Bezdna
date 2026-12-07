use super::*;

#[test]
fn authenticated_enrichment_retains_budget_after_retrieval_exhaustion() {
    for total in [0, 1, 2, 5, 20, 100] {
        let retrieval = retrieval_budget(total, true);
        let remaining = total.saturating_sub(retrieval);
        assert_eq!(remaining, MAX_CANDIDATE_GENRE_LOOKUPS.min(total / 2));
        assert_eq!(retrieval_budget(total, false), total);
    }
}

#[test]
fn artist_only_ranking_requires_explicit_provider() {
    let mut seed = DiveSeedContext {
        artist_ids: vec!["123".into()],
        ..DiveSeedContext::default()
    };
    assert!(ranking_context_for_seed(&seed).anchor_artist_ids.is_empty());
    seed.artist_provider = Some("yandex".into());
    let context = ranking_context_for_seed(&seed);
    assert_eq!(context.anchor_artist_ids, vec!["bzd:artist:yandex:123"]);
    assert_eq!(context.anchor_artist_refs[0].provider, "yandex");
}

#[test]
fn ranking_context_preserves_seed_genre_source_confidence() {
    let album_seed = DiveSeedContext {
        genres: vec!["Breakcore".into()],
        genre_source_level: Some(crate::sources::GenreSourceLevel::Album),
        genre_confidence: Some(0.9),
        ..DiveSeedContext::default()
    };
    let context = ranking_context_for_seed(&album_seed);
    assert_eq!(
        context.precomputed_target_genres,
        vec![("Breakcore".into(), 0.65)]
    );

    let explicit_seed = DiveSeedContext {
        genres: vec!["Breakcore".into()],
        ..DiveSeedContext::default()
    };
    let context = ranking_context_for_seed(&explicit_seed);
    assert_eq!(
        context.precomputed_target_genres,
        vec![("Breakcore".into(), 1.0)]
    );
}

#[test]
fn enrichment_updates_seed_and_replaces_future_buffer() {
    let dive = controller();
    let anchor = track("test:anchor", "Anchor Artist", "Anchor Track", &[]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    dive.try_on_playback_event(playback_event("pb-1", &anchor), None, 0)
        .unwrap();

    let snap = dive.intelligence.lock().unwrap().snapshot();
    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.queue.items.push(QueueEntry {
            entry_id: "current".into(),
            track: identity("test:current", "Manual", "Current", &[]),
            origin: QueueItemOrigin::Manual,
            pinned: true,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
        g.queue.current_index = Some(0);
        g.queue.items.push(QueueEntry {
            entry_id: "stale-wave".into(),
            track: identity("test:stale", "Old", "Stale", &[]),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
        g.pool.items = (0..8)
            .map(|i| candidate(&format!("test:c{i}"), &format!("Track {i}"), &["Ambient"]))
            .collect();
        dive.refresh_buffer_locked(&mut g, &snap, 10);
    }

    let revision = dive.anchor_revision();
    let result = dive.apply_enrichment(
        &EnrichmentContext {
            track_id: Some(anchor.id.clone()),
            playback_id: Some("pb-1".into()),
            revision: Some(revision),
        },
        &anchor.artist,
        &anchor.title,
        &resolved(&["Ambient"]),
        20,
    );

    assert!(!result.stale);
    assert!(result.seed_updated);
    assert!(result.buffer_replaced);

    let seed = dive.seed_context();
    assert_eq!(seed.genres, vec!["Ambient".to_string()]);
    assert_eq!(seed.genre.as_deref(), Some("Ambient"));
    assert_eq!(dive.anchor_revision(), revision);
    assert_eq!(
        dive.session_anchor().expect("enriched anchor").genres,
        vec!["Ambient".to_string()]
    );

    let queue = dive.queue_snapshot();
    assert!(!queue
        .items
        .iter()
        .any(|entry| entry.entry_id == "stale-wave"));
    assert!(queue.future_dive_count() > 0);
}

/** Test: metadata that arrives after the initial buffer was ranked must
update the candidate and cause the future buffer to be re-ranked. */
#[test]
fn late_candidate_genre_updates_future_buffer() {
    let dive = controller();
    let anchor = track(
        "test:anchor",
        "Anchor Artist",
        "Anchor Track",
        &["Breakcore"],
    );
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));

    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.queue.items.push(QueueEntry {
            entry_id: "current".into(),
            track: identity("test:current", "Manual", "Current", &[]),
            origin: QueueItemOrigin::Manual,
            pinned: true,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
        g.queue.current_index = Some(0);
        g.pool
            .items
            .push(candidate("test:late", "Late Track", &["house"]));
        /* The candidate exists before its genre is resolved, so the future
        buffer cannot choose it yet. */
        assert_eq!(g.queue.future_dive_count(), 0);
    }

    let result = dive.apply_enrichment(
        &EnrichmentContext {
            track_id: Some("test:late".into()),
            playback_id: None,
            revision: Some(dive.anchor_revision()),
        },
        "Candidate Artist",
        "Late Track",
        &resolved(&["Breakcore"]),
        2,
    );

    assert!(!result.stale);
    assert!(!result.seed_updated);
    assert_eq!(result.pool_updated, 1);
    let g = dive.inner.lock().unwrap();
    assert!(g.queue.future_dive_count() > 0);
    assert!(g.queue.items.iter().any(|entry| {
        entry.entry_id != "current" && entry.track.genres.iter().any(|genre| genre == "Breakcore")
    }));
}

/** A failed ListenBrainz lookup yields an empty `ResolvedGenre`. Applying
it must be a no-op and must not interrupt playback. */
#[test]
fn listenbrainz_enrichment_failure_does_not_stop_playback() {
    let dive = controller();
    let anchor = track("test:anchor", "Anchor Artist", "Anchor Track", &[]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));

    let failed = ResolvedGenre {
        genres: Vec::new(),
        tags: Vec::new(),
        source: "unknown".into(),
        confidence: None,
        recording_mbid: None,
    };
    let result = dive.apply_enrichment(
        &EnrichmentContext {
            track_id: Some(anchor.id.clone()),
            playback_id: None,
            revision: Some(dive.anchor_revision()),
        },
        &anchor.artist,
        &anchor.title,
        &failed,
        1,
    );
    assert!(!result.stale);
    assert!(!result.seed_updated);

    let accepted = dive
        .try_on_playback_event(playback_event("pb-after-error", &anchor), None, 2)
        .unwrap();
    assert!(matches!(
        accepted,
        crate::recommendations::listening::EventAcceptResult::Accepted { .. }
    ));
}

#[test]
fn enrichment_without_revision_does_not_change_context() {
    let dive = controller();
    let anchor = track("test:anchor", "Artist", "Track", &[]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    let result = dive.apply_enrichment(
        &EnrichmentContext {
            track_id: Some(anchor.id.clone()),
            playback_id: None,
            revision: None,
        },
        &anchor.artist,
        &anchor.title,
        &resolved(&["Ambient"]),
        20,
    );
    assert!(result.stale);
    assert!(!result.seed_updated);
}

/** Test C: switching from Breakcore to Ambient before the lookup finishes
must not let the late Breakcore/Jungle result rewrite the new anchor. */
#[test]
fn stale_enrichment_does_not_rewrite_new_anchor() {
    let dive = controller();
    let breakcore = track("test:break", "Break Artist", "Break Track", &["Breakcore"]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&breakcore)));
    dive.try_on_playback_event(playback_event("pb-break", &breakcore), None, 0)
        .unwrap();
    let old_revision = dive.anchor_revision();

    let ambient = track("test:amb", "Ambient Artist", "Ambient Track", &["Ambient"]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&ambient)));
    dive.try_on_playback_event(playback_event("pb-amb", &ambient), None, 10)
        .unwrap();
    let new_revision = dive.anchor_revision();
    assert!(new_revision > old_revision);

    let result = dive.apply_enrichment(
        &EnrichmentContext {
            track_id: Some(breakcore.id.clone()),
            playback_id: Some("pb-break".into()),
            revision: Some(old_revision),
        },
        &breakcore.artist,
        &breakcore.title,
        &resolved(&["Jungle"]),
        20,
    );

    assert!(result.stale);
    assert!(!result.seed_updated);

    let seed = dive.seed_context();
    assert_eq!(
        seed.track.expect("anchor").provider_track_id,
        "test:amb".to_string()
    );
    assert_eq!(seed.genres, vec!["Ambient".to_string()]);
    assert_eq!(dive.anchor_revision(), new_revision);
}

#[test]
fn enrichment_cancels_old_refill_and_removes_unreplaceable_buffer() {
    use std::sync::atomic::Ordering;

    let dive = controller();
    let anchor = track("test:anchor", "Anchor Artist", "Anchor Track", &[]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    let (generation, cancel) = {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Refilling;
        let generation = g.lifecycle.begin_generation();
        for (id, origin, pinned) in [
            ("current", QueueItemOrigin::Manual, true),
            ("manual", QueueItemOrigin::Manual, true),
            ("pinned", QueueItemOrigin::Dive, true),
            ("fallback", QueueItemOrigin::Dive, false),
        ] {
            g.queue.items.push(QueueEntry {
                entry_id: id.into(),
                track: identity(&format!("test:{id}"), "Artist", id, &[]),
                origin,
                pinned,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
        }
        g.queue.current_index = Some(0);
        generation
    };
    let result = dive.apply_enrichment(
        &EnrichmentContext {
            track_id: Some(anchor.id.clone()),
            playback_id: None,
            revision: Some(dive.anchor_revision()),
        },
        &anchor.artist,
        &anchor.title,
        &resolved(&["Ambient"]),
        20,
    );
    assert!(result.seed_updated);
    assert!(!result.buffer_replaced);
    assert!(cancel.load(Ordering::Acquire));
    let g = dive.inner.lock().unwrap();
    assert!(!g.lifecycle.is_current(generation));
    assert_eq!(
        g.queue
            .items
            .iter()
            .map(|e| e.entry_id.as_str())
            .collect::<Vec<_>>(),
        vec!["current", "manual", "pinned"]
    );
    assert!(matches!(g.state, DiveState::Degraded));
    assert!(needs_pool_refill(&g.state, g.pool.items.len(), 0));
}

#[test]
fn enrichment_does_not_restore_mismatched_future_tracks() {
    let dive = controller();
    let anchor = track("test:anchor", "Anchor Artist", "Anchor Track", &[]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.queue.items.push(QueueEntry {
            entry_id: "current".into(),
            track: identity("test:current", "Manual", "Current", &[]),
            origin: QueueItemOrigin::Manual,
            pinned: true,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
        g.queue.current_index = Some(0);
        g.queue.items.push(QueueEntry {
            entry_id: "old-house".into(),
            track: identity("test:old-house", "Old", "House", &["house"]),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
        g.pool.items = (0..5)
            .map(|i| {
                pool_candidate(
                    &format!("test:house-{i}"),
                    &format!("House Artist {i}"),
                    "house",
                    CandidateSourceKind::TrackRadio,
                    "test:anchor",
                )
            })
            .collect();
    }

    let result = dive.apply_enrichment(
        &EnrichmentContext {
            track_id: Some(anchor.id.clone()),
            playback_id: None,
            revision: Some(dive.anchor_revision()),
        },
        &anchor.artist,
        &anchor.title,
        &resolved(&["breakcore"]),
        20,
    );

    assert!(result.seed_updated);
    assert!(!result.buffer_replaced);
    let g = dive.inner.lock().unwrap();
    assert_eq!(g.queue.items.len(), 1);
    assert_eq!(g.queue.items[0].entry_id, "current");
    assert!(matches!(g.state, DiveState::Degraded));
    assert!(needs_pool_refill(&g.state, g.pool.items.len(), 0));
}

#[test]
fn late_playback_end_does_not_make_old_enrichment_fresh() {
    let dive = controller();
    let anchor = track("test:anchor", "Anchor Artist", "Anchor Track", &[]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    dive.on_playback_event(playback_event("old", &anchor), None, 1);
    dive.on_playback_event(playback_event("new", &anchor), None, 2);
    let mut end = playback_event("old", &anchor);
    end.kind = ListeningEventKind::PlaybackEnd;
    dive.on_playback_event(end, None, 3);
    let result = dive.apply_enrichment(
        &EnrichmentContext {
            track_id: Some(anchor.id.clone()),
            playback_id: Some("old".into()),
            revision: Some(dive.anchor_revision()),
        },
        &anchor.artist,
        &anchor.title,
        &resolved(&["Ambient"]),
        4,
    );
    assert!(result.stale);
    assert!(dive.seed_context().genres.is_empty());
}
