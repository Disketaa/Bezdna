use super::*;

#[test]
fn reservation_commit_uses_committed_snapshot() {
    let (dive, queue, _db) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    let saved = dive
        .commit_reservation_with_cas(
            &queue,
            reservation.reservation_id,
            false,
            |queue, revision, current_id, entry_id, track, select_new| {
                let committed = queue
                    .append_dive_if_revision(revision, current_id, entry_id, track, select_new)?;
                queue.set_current_for_test(Some("post-cas-entry"));
                Ok(committed)
            },
        )
        .unwrap();
    assert_eq!(saved.entries.len(), 1);
    assert_eq!(saved.entries[0].id, reservation.playback_entry_id);
    assert_eq!(queue.state().entries.len(), 2);
    assert!(!dive
        .inner
        .lock()
        .unwrap()
        .queue
        .items
        .iter()
        .any(|entry| entry.entry_id == reservation.buffer_entry_id));
}

#[test]
fn reservation_commit_rejects_stale_anchor() {
    let (dive, queue, _db) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    // An explicit anchor change invalidates the reservation before commit.
    dive.set_seed_context_with_reason(
        DiveSeedContext::from_track(Some(&track("ym:700", "Anchor", "New", &[]))),
        "other",
    );

    let result = dive.commit_reservation(&queue, reservation.reservation_id, false);

    assert!(matches!(
        result,
        Err(DiveCommitError::Reservation(ReservationError::NotFound))
    ));
    assert_eq!(queue.state().revision, reservation.queue_revision);
    assert!(queue.state().entries.is_empty());
}

#[test]
fn reservation_commit_rejects_stale_generation() {
    let (dive, queue, _db) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    dive.inner.lock().unwrap().lifecycle.begin_generation();

    let result = dive.commit_reservation(&queue, reservation.reservation_id, false);

    assert!(matches!(
        result,
        Err(DiveCommitError::Reservation(
            ReservationError::StaleGeneration
        ))
    ));
    assert_eq!(queue.state().revision, reservation.queue_revision);
    assert!(queue.state().entries.is_empty());
    let g = dive.inner.lock().unwrap();
    assert!(g.reservation.is_none());
    assert!(g
        .queue
        .items
        .iter()
        .any(|entry| entry.entry_id == reservation.buffer_entry_id));
}

#[test]
fn reservation_commit_persistence_failure_preserves_candidate() {
    let (dive, queue, db) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    let before = queue.state();
    fail_set_setting(&db);

    let result = dive.commit_reservation(&queue, reservation.reservation_id, false);

    assert!(matches!(
        result,
        Err(DiveCommitError::Queue(
            crate::queue::PlaybackQueueError::PersistenceFailed
        ))
    ));
    // Atomic: the in-memory queue never changed from the persisted snapshot.
    assert_eq!(queue.state(), before);
    {
        let g = dive.inner.lock().unwrap();
        assert!(g.reservation.is_none());
        assert!(g
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == reservation.buffer_entry_id));
    }

    // Removing the fault lets the same candidate be committed again.
    db.with_conn(|conn| {
        conn.execute_batch("DROP TRIGGER fail_queue_insert")?;
        Ok(())
    })
    .unwrap();
    let retry = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    assert_eq!(retry.buffer_entry_id, reservation.buffer_entry_id);
    let state = dive
        .commit_reservation(&queue, retry.reservation_id, false)
        .unwrap();
    assert_eq!(state.entries.len(), 1);
    assert_eq!(state.entries[0].id, retry.playback_entry_id);
}

#[test]
fn reservation_commit_cannot_insert_twice() {
    let (dive, queue, _db) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    let committed = dive
        .commit_reservation(&queue, reservation.reservation_id, false)
        .unwrap();

    // Replaying the same id after the slot released reports the committed occurrence.
    let replay = dive.commit_reservation(&queue, reservation.reservation_id, false);

    assert!(matches!(
        replay,
        Err(DiveCommitError::AlreadyCommitted { playback_entry_id, .. })
            if playback_entry_id == reservation.playback_entry_id
    ));
    assert_eq!(queue.state(), committed);
    assert_eq!(
        queue
            .state()
            .entries
            .iter()
            .filter(|entry| entry.id == reservation.playback_entry_id)
            .count(),
        1
    );
}

#[test]
fn eligibility_attribution_counts_each_distinct_strategy() {
    use crate::recommendations::models::CandidateSourceKind;
    let mut item = candidate("test:attribution", "Track", &[]);
    item.primary_origin.source_kind = CandidateSourceKind::ArtistPopular;
    let mut second = item.primary_origin.clone();
    second.source_kind = CandidateSourceKind::SimilarArtists;
    item.all_origins = vec![item.primary_origin.clone(), second.clone(), second];
    assert_eq!(
        candidate_source_names(&item),
        HashSet::from(["artist_catalog", "similar_artists"])
    );
}

#[test]
fn dive_append_retains_candidate_on_failure_and_skips_excluded() {
    let dive = controller();
    let excluded = identity("test:excluded", "Artist", "Excluded", &[]);
    let candidate = identity("test:candidate", "Artist", "Candidate", &[]);
    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        for (id, track) in [
            ("excluded", excluded.clone()),
            ("candidate", candidate.clone()),
        ] {
            g.queue.items.push(QueueEntry {
                entry_id: id.into(),
                track,
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
        }
    }
    let excluded_keys = std::collections::HashSet::from([excluded.canonical_key.clone()]);
    assert_eq!(
        dive.commit_buffered_track_excluding(1, &excluded_keys, &mut |_| Err("failed")),
        Err("failed")
    );
    assert_eq!(dive.inner.lock().unwrap().queue.items.len(), 2);
    let selected = dive
        .commit_buffered_track_excluding(1, &excluded_keys, &mut |_| Ok::<_, ()>(()))
        .unwrap()
        .unwrap();
    assert_eq!(selected.title, "Candidate");
    let g = dive.inner.lock().unwrap();
    assert!(g
        .queue
        .items
        .iter()
        .any(|entry| entry.track.canonical_key == excluded.canonical_key));
    assert!(!g
        .queue
        .items
        .iter()
        .any(|entry| entry.track.canonical_key == candidate.canonical_key));
}

#[test]
fn dive_append_sqlite_failure_keeps_candidate_for_retry() {
    let dive = controller();
    let queue = crate::queue::PlaybackQueue::with_db(dive.db.clone());
    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.queue.items.push(QueueEntry {
            entry_id: "candidate".into(),
            track: identity("test:candidate", "Artist", "Candidate", &[]),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
    }
    dive.db.with_conn(|conn| {
        conn.execute_batch("CREATE TRIGGER fail_queue_insert BEFORE INSERT ON app_settings WHEN NEW.key = 'playback_queue_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
        Ok(())
    }).unwrap();
    let append = || {
        queue.append_dive_with(None, true, |_, commit| {
            Ok(dive
                .commit_buffered_track_excluding(1, &Default::default(), commit)?
                .is_some())
        })
    };
    assert_eq!(
        append(),
        Err(crate::queue::PlaybackQueueError::PersistenceFailed)
    );
    assert!(queue.state().entries.is_empty());
    assert_eq!(dive.inner.lock().unwrap().queue.items.len(), 1);
    dive.db
        .with_conn(|conn| {
            conn.execute_batch("DROP TRIGGER fail_queue_insert")?;
            Ok(())
        })
        .unwrap();
    let committed = append().unwrap().unwrap();
    assert_eq!(committed.entries[0].track.title, "Candidate");
    assert_eq!(
        crate::queue::PlaybackQueue::with_db(dive.db.clone()).state(),
        committed
    );
    assert!(dive.inner.lock().unwrap().queue.items.is_empty());
}

#[test]
fn dive_append_disabled_does_not_refill_or_commit() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let dive = controller();
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.queue.items.push(QueueEntry {
                entry_id: "candidate".into(),
                track: identity("test:candidate", "Artist", "Candidate", &[]),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
        }
        dive.disable();
        let generation = dive.inner.lock().unwrap().lifecycle.current_generation();
        dive.refill_if_needed(None, None, 1).await;
        assert_eq!(
            dive.inner.lock().unwrap().lifecycle.current_generation(),
            generation
        );
        let queue = crate::queue::PlaybackQueue::new();
        let result = queue
            .append_dive_with(None, true, |_, commit| {
                Ok(dive
                    .commit_buffered_track_excluding(1, &Default::default(), commit)?
                    .is_some())
            })
            .unwrap();
        assert!(result.is_none());
        assert!(queue.state().entries.is_empty());
        assert!(matches!(dive.get_state(), DiveState::Disabled));
    });
}

#[test]
fn dive_append_full_excluded_buffer_selects_eligible_pool_candidate() {
    let (dive, queue, excluded) = full_excluded_dive_buffer();
    let state = queue
        .append_dive_with(Some("current"), false, |_, commit| {
            Ok(dive
                .commit_buffered_track_excluding(1_760_000_000, &excluded, commit)?
                .is_some())
        })
        .unwrap()
        .unwrap();
    assert_eq!(state.entries.last().unwrap().track.title, "Available");
    let g = dive.inner.lock().unwrap();
    assert_eq!(g.queue.items.len(), 4);
    assert_eq!(g.pool.items.len(), 1);
    assert_eq!(g.pool.items[0].track.title, "Blocked");
    assert_eq!(g.queue.current_index, Some(0));
}

#[test]
fn dive_append_full_excluded_buffer_persistence_failure_preserves_pool_and_buffer() {
    let (dive, queue, excluded) = full_excluded_dive_buffer();
    let before = {
        let mut g = dive.inner.lock().unwrap();
        (
            g.state.clone(),
            g.buffer_starvation_count,
            serde_json::to_value(g.discovery.graph_mut()).unwrap(),
        )
    };
    dive.db.with_conn(|conn| {
        conn.execute_batch("CREATE TRIGGER fail_queue_insert BEFORE INSERT ON app_settings WHEN NEW.key = 'playback_queue_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
        Ok(())
    }).unwrap();
    let append = || {
        queue.append_dive_with(Some("current"), false, |_, commit| {
            Ok(dive
                .commit_buffered_track_excluding(1_760_000_000, &excluded, commit)?
                .is_some())
        })
    };
    assert_eq!(
        append(),
        Err(crate::queue::PlaybackQueueError::PersistenceFailed)
    );
    assert_eq!(queue.state().entries.len(), 5);
    {
        let mut g = dive.inner.lock().unwrap();
        assert_eq!(g.queue.items.len(), 4);
        assert_eq!(g.pool.items.len(), 2);
        assert!(g
            .pool
            .items
            .iter()
            .any(|item| item.track.title == "Available"));
        assert_eq!(g.queue.current_index, Some(0));
        assert_eq!(g.state, before.0);
        assert_eq!(g.buffer_starvation_count, before.1);
        assert_eq!(
            serde_json::to_value(g.discovery.graph_mut()).unwrap(),
            before.2
        );
    }
    dive.db
        .with_conn(|conn| {
            conn.execute_batch("DROP TRIGGER fail_queue_insert")?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        append()
            .unwrap()
            .unwrap()
            .entries
            .last()
            .unwrap()
            .track
            .title,
        "Available"
    );
}

#[test]
fn dive_append_forced_refill_ignores_total_pool_size_and_throttles_failures() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let dive = controller();
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.pool.items = (0..20)
                .map(|i| candidate(&format!("test:{i}"), &format!("Track {i}"), &[]))
                .collect();
        }
        dive.refill_if_needed(None, None, 100).await;
        assert_eq!(dive.inner.lock().unwrap().lifecycle.current_generation(), 0);
        dive.refill_after_unsuccessful_append(100).await;
        {
            let g = dive.inner.lock().unwrap();
            assert_eq!(g.lifecycle.current_generation(), 1);
            assert_eq!(g.pool.items.len(), 20);
        }
        dive.refill_after_unsuccessful_append(101).await;
        assert_eq!(dive.inner.lock().unwrap().lifecycle.current_generation(), 1);
    });
}

#[test]
fn eligibility_deficit_refills_large_pool() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let dive = controller();
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.pool.items = (0..20)
                .map(|i| candidate(&format!("test:{i}"), &format!("Track {i}"), &[]))
                .collect();
            g.eligibility = EligibilityDiagnostics {
                raw: 20,
                requested: 1,
                discovery_eligible: 0,
                ..Default::default()
            };
        }
        dive.refill_if_needed(None, None, 100).await;
        assert_eq!(dive.inner.lock().unwrap().lifecycle.current_generation(), 1);
    });
}

#[test]
fn cooldown_schedules_one_recovery_and_anchor_invalidation_cancels_it() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let dive = controller();
        let now = crate::db::now_epoch();
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Degraded;
            g.last_refill_attempt_at = Some(now);
            g.config.min_refill_cooldown_secs = 60;
        }
        dive.refill_after_unsuccessful_append(now).await;
        let first = dive
            .inner
            .lock()
            .unwrap()
            .recovery_task
            .as_ref()
            .unwrap()
            .clone();
        dive.refill_after_unsuccessful_append(now).await;
        assert_eq!(
            first.id(),
            dive.inner
                .lock()
                .unwrap()
                .recovery_task
                .as_ref()
                .unwrap()
                .id()
        );
        dive.invalidate();
        assert!(dive.inner.lock().unwrap().recovery_task.is_none());
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !first.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    });
}
