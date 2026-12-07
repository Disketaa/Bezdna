use super::*;

#[test]
fn dive_append_refills_when_large_pool_is_excluded() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (dive, queue, _) = full_excluded_dive_buffer();
        {
            let mut g = dive.inner.lock().unwrap();
            let blocked = g.pool.items[0].clone();
            g.pool.items = vec![blocked; 20];
        }
        let called = std::cell::Cell::new(0);
        let result = crate::commands::append_dive_with_refill(
            &queue,
            &dive,
            Some("current"),
            false,
            || async {
                called.set(called.get() + 1);
                let mut fresh = candidate("test:fresh", "Fresh", &["rock"]);
                fresh.track = identity("test:fresh", "Alternative Artist", "Fresh", &["rock"]);
                dive.inner.lock().unwrap().pool.items.push(fresh);
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(called.get(), 1);
        assert_eq!(result.state.entries.last().unwrap().track.title, "Fresh");
        let g = dive.inner.lock().unwrap();
        assert_eq!(g.queue.items.len(), 4);
        assert_eq!(g.pool.items.len(), 20);
    });
}

#[test]
fn dive_append_uses_available_candidate_without_refill() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (dive, queue, _) = full_excluded_dive_buffer();
        let result = crate::commands::append_dive_with_refill(
            &queue,
            &dive,
            Some("current"),
            false,
            || async { panic!("available candidate must not trigger refill") },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            result.state.entries.last().unwrap().track.title,
            "Available"
        );
    });
}

#[test]
fn dive_append_concurrent_calls_wait_for_one_refill() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let dive = controller();
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.config.use_infinite_dive = true;
        }
        let queue = crate::queue::PlaybackQueue::new();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
        let first_dive = dive.clone();
        let first_queue = queue.clone();
        let first = tokio::spawn(async move {
            crate::commands::append_dive_with_refill(
                &first_queue,
                &first_dive,
                None,
                true,
                || async {
                    started_tx.send(()).unwrap();
                    finish_rx.await.unwrap();
                    first_dive
                        .inner
                        .lock()
                        .unwrap()
                        .queue
                        .items
                        .push(QueueEntry {
                            entry_id: "generated".into(),
                            track: identity("test:generated", "Artist", "Generated", &[]),
                            origin: QueueItemOrigin::Dive,
                            pinned: false,
                            stage: TrackLifecycleStage::Buffered,
                            discovery: None,
                        });
                },
            )
            .await
        });
        started_rx.await.unwrap();
        let second_dive = dive.clone();
        let second_queue = queue.clone();
        let (second_tx, second_rx) = tokio::sync::oneshot::channel();
        let second = tokio::spawn(async move {
            second_tx.send(()).unwrap();
            crate::commands::append_dive_with_refill(
                &second_queue,
                &second_dive,
                None,
                true,
                || async {
                    panic!("second refill must not start");
                },
            )
            .await
        });
        second_rx.await.unwrap();
        finish_tx.send(()).unwrap();
        assert_eq!(
            first.await.unwrap().unwrap().unwrap().state.entries[0]
                .track
                .title,
            "Generated"
        );
        assert_eq!(
            second.await.unwrap(),
            Err(crate::queue::PlaybackQueueError::StaleCurrent)
        );
        assert_eq!(queue.state().entries.len(), 1);
    });
}

#[test]
fn dive_append_joins_ongoing_refill_without_starting_another() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let dive = controller();
            {
                let mut g = dive.inner.lock().unwrap();
                g.state = DiveState::Active;
                g.config.use_infinite_dive = true;
            }
            let guard = dive.refill_gate.lock().await;
            let cloned = dive.clone();
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let waiter = tokio::spawn(async move {
                started_tx.send(()).unwrap();
                cloned.refill_after_unsuccessful_append(100).await;
            });
            started_rx.await.unwrap();
            assert!(!waiter.is_finished());
            drop(guard);
            waiter.await.unwrap();
            assert_eq!(dive.inner.lock().unwrap().lifecycle.current_generation(), 0);
        });
}

#[test]
fn refresh_fills_future_buffer_with_or_without_existing_current() {
    for size in [3, 4, 5] {
        for existing_manual in [false, true] {
            let dive = controller();
            let snapshot = dive.intelligence.lock().unwrap().snapshot();
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.config.buffer_size = size;
            g.pool.items = (0..30)
                .map(|index| {
                    pool_candidate(
                        &format!("test:startup-{index}"),
                        &format!("Artist {index}"),
                        "breakcore",
                        CandidateSourceKind::TrackRadio,
                        "test:anchor",
                    )
                })
                .collect();
            if existing_manual {
                g.queue.items.push(QueueEntry {
                    entry_id: "manual".into(),
                    track: identity("test:manual", "Manual", "Current", &[]),
                    origin: QueueItemOrigin::Manual,
                    pinned: true,
                    stage: TrackLifecycleStage::Buffered,
                    discovery: None,
                });
            }

            dive.refresh_buffer_locked(&mut g, &snapshot, 1_760_000_000);

            assert_eq!(g.queue.current_index, Some(0));
            assert_eq!(g.queue.future_dive_count(), size);
            assert_eq!(g.queue.items.len(), size + 1);
            assert_eq!(
                g.pool.items.len(),
                30 - size - usize::from(!existing_manual)
            );
            assert!(matches!(g.state, DiveState::Active));
            if existing_manual {
                assert_eq!(g.queue.items[0].entry_id, "manual");
                assert_eq!(g.queue.items[0].origin, QueueItemOrigin::Manual);
            } else {
                assert_eq!(g.queue.items[0].origin, QueueItemOrigin::Dive);
            }
            assert!(g
                .queue
                .items
                .iter()
                .skip(1)
                .all(|entry| { entry.origin == QueueItemOrigin::Dive && !entry.pinned }));
            if size == 5 && !existing_manual {
                let decisions = g
                    .queue
                    .items
                    .iter()
                    .map(|entry| entry.discovery.clone().unwrap())
                    .collect();
                let mut queue = crate::recommendations::dive::buffer::UnifiedQueue::default();
                queue.fill_dive_buffer(decisions, 3);
                assert_eq!(queue.current_index, Some(0));
                assert_eq!(queue.items.len(), 4);
                assert_eq!(queue.future_dive_count(), 3);
            }
        }
    }
}

#[test]
fn test_i_twenty_relevant_tracks_exhaust_without_selecting_other_genres() {
    let dive = controller();
    let mut anchor = track("test:anchor", "Anchor", "Anchor Track", &["breakcore"]);
    anchor.genre_source_level = Some(crate::sources::GenreSourceLevel::Track);
    anchor.genre_confidence = Some(1.0);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    let snapshot = dive.intelligence.lock().unwrap().snapshot();
    let mut items: Vec<_> = (0..20)
        .map(|index| {
            let mut candidate = pool_candidate(
                &format!("test:breakcore-{index}"),
                &format!("Breakcore Artist {index}"),
                "breakcore",
                CandidateSourceKind::TrackRadio,
                "test:anchor",
            );
            candidate.track.genre_source_level = Some(crate::sources::GenreSourceLevel::Track);
            candidate.track.genre_confidence = Some(1.0);
            candidate
        })
        .collect();
    items.extend((0..20).map(|index| {
        let mut candidate = pool_candidate(
            &format!("test:hiphop-{index}"),
            &format!("Hip-Hop Artist {index}"),
            "house",
            CandidateSourceKind::TrackRadio,
            "test:anchor",
        );
        candidate.track.genre_source_level = Some(crate::sources::GenreSourceLevel::Track);
        candidate.track.genre_confidence = Some(1.0);
        candidate
    }));

    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.trace_generation = Some(GenerationId::new());
        g.pool = CandidatePool {
            items,
            target_size: 40,
            created_at: 0,
        };
        g.queue.items.push(QueueEntry {
            entry_id: "current".into(),
            track: TrackIdentity::from_source_track(&anchor, "test"),
            origin: QueueItemOrigin::Manual,
            pinned: true,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
        g.queue.current_index = Some(0);
    }

    let mut selected_keys = HashSet::new();
    for batch in 0..5 {
        let mut g = dive.inner.lock().unwrap();
        g.queue.items.truncate(1);
        dive.refresh_buffer_locked(&mut g, &snapshot, 1_760_000_000 + batch);

        assert_eq!(g.queue.future_dive_count(), 4);
        assert_eq!(g.queue.items.len(), 5);
        assert!(g.queue.items.iter().skip(1).all(|entry| {
            entry
                .track
                .genres
                .iter()
                .any(|genre| genre.eq_ignore_ascii_case("breakcore"))
        }));
        for entry in g.queue.items.iter().skip(1) {
            assert!(selected_keys.insert(entry.track.canonical_key.clone()));
        }
    }
    assert_eq!(selected_keys.len(), 20);

    let mut g = dive.inner.lock().unwrap();
    g.queue.items.truncate(1);
    dive.refresh_buffer_locked(&mut g, &snapshot, 1_760_000_010);

    assert_eq!(g.queue.items.len(), 1);
    assert_eq!(g.queue.items[0].entry_id, "current");
    assert_eq!(g.queue.future_dive_count(), 0);
    assert_eq!(g.pool.items.len(), 20);
    assert!(g.pool.items.iter().all(|candidate| candidate
        .track
        .genres
        .iter()
        .any(|genre| genre.eq_ignore_ascii_case("house"))));
    assert!(matches!(g.state, DiveState::Degraded));
    assert!(needs_pool_refill(
        &g.state,
        g.pool.items.len(),
        g.config.refill_threshold
    ));
}

#[test]
fn cooldown_starvation_preserves_pool_until_tracks_recover() {
    let dive = controller();
    let snapshot = dive.intelligence.lock().unwrap().snapshot();
    let mut g = dive.inner.lock().unwrap();
    g.state = DiveState::Active;
    g.trace_generation = Some(GenerationId::new());
    let candidate = candidate("test:cooldown", "Cooldown Track", &[]);
    let candidate_key = candidate.track.canonical_key.clone();
    let mut event = playback_event(
        "cooldown-play",
        &track("test:cooldown", "Candidate Artist", "Cooldown Track", &[]),
    );
    event.kind = ListeningEventKind::PlaybackEnd;
    event.started_at = 100;
    event.ended_at = 100;
    event.actual_listened_ms = 180_000;
    g.fatigue.record_listening_event(&event);
    g.pool.items.push(candidate);

    for now in [101, 102] {
        dive.refresh_buffer_locked(&mut g, &snapshot, now);
        assert_eq!(
            dive.ranking_engine
                .ranked_candidates
                .load(std::sync::atomic::Ordering::Relaxed),
            0
        );
        assert!(g.queue.items.is_empty());
        assert_eq!(g.pool.items.len(), 1);
        assert!(matches!(g.state, DiveState::Degraded));
        assert!(needs_pool_refill(&g.state, g.pool.items.len(), 0));
    }
    assert_eq!(g.buffer_starvation_count, 1);

    let recovered_at = 100 + g.fatigue.config().normal_cooldown_secs;
    dive.refresh_buffer_locked(&mut g, &snapshot, recovered_at);
    assert_eq!(
        dive.ranking_engine
            .ranked_candidates
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    // Expiring track cooldown does not waive the consecutive-artist rule.
    assert!(g.queue.items.is_empty());
    assert_eq!(g.pool.items.len(), 1);
    let mut separator = playback_event(
        "separator-play",
        &track("test:separator", "Other Artist", "Separator", &[]),
    );
    separator.kind = ListeningEventKind::PlaybackEnd;
    separator.started_at = recovered_at - 1;
    separator.ended_at = recovered_at - 1;
    separator.actual_listened_ms = 180_000;
    g.fatigue.record_listening_event(&separator);
    dive.refresh_buffer_locked(&mut g, &snapshot, recovered_at);
    assert_eq!(g.queue.items.len(), 1);
    assert_eq!(
        g.queue.current_track().unwrap().track.canonical_key,
        candidate_key
    );
    assert_eq!(g.queue.future_dive_count(), 0);
    assert!(g.pool.items.is_empty());
}

#[test]
fn cooldown_prefilter_honors_favorite_and_keeps_blocked_candidate() {
    let dive = controller();
    let snapshot = dive.intelligence.lock().unwrap().snapshot();
    let mut g = dive.inner.lock().unwrap();
    g.state = DiveState::Active;
    let favorite = candidate("test:favorite", "Favorite", &[]);
    let mut blocked = candidate("test:blocked", "Blocked", &[]);
    blocked.track = identity("test:blocked", "Other Artist", "Blocked", &[]);
    let favorite_key = favorite.track.canonical_key.clone();
    let blocked_key = blocked.track.canonical_key.clone();
    for (key, artist, title) in [
        ("test:favorite", "Candidate Artist", "Favorite"),
        ("test:blocked", "Other Artist", "Blocked"),
    ] {
        let mut event = playback_event(key, &track(key, artist, title, &[]));
        event.kind = ListeningEventKind::PlaybackEnd;
        event.started_at = 100;
        event.ended_at = 100;
        event.actual_listened_ms = 180_000;
        g.fatigue.record_listening_event(&event);
    }
    g.favorites.insert(favorite_key.clone());
    g.pool.items.extend([favorite, blocked]);

    let now = 100 + g.fatigue.config().favorite_cooldown_secs;
    dive.refresh_buffer_locked(&mut g, &snapshot, now);
    assert_eq!(
        dive.ranking_engine
            .ranked_candidates
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    assert_eq!(g.queue.items.len(), 1);
    assert_eq!(
        g.queue.current_track().unwrap().track.canonical_key,
        favorite_key
    );
    assert_eq!(g.queue.future_dive_count(), 0);
    assert_eq!(g.pool.items.len(), 1);
    assert_eq!(g.pool.items[0].track.canonical_key, blocked_key);
}
