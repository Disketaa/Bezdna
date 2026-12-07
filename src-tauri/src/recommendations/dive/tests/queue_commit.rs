use super::*;

#[test]
fn reservation_commit_inserts_authoritative_entry() {
    let (dive, queue, db) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();

    let state = dive
        .commit_reservation(&queue, reservation.reservation_id, false)
        .unwrap();

    assert_eq!(state.revision, reservation.queue_revision + 1);
    assert_eq!(state.entries.len(), 1);
    assert_eq!(state.entries[0].id, reservation.playback_entry_id);
    assert_eq!(state.entries[0].origin, crate::queue::QueueOrigin::Dive);
    // The occurrence id is the preallocated playback id, never the buffer id.
    assert_ne!(state.entries[0].id, reservation.buffer_entry_id);
    // The write is durable in the same DB.
    assert_eq!(crate::queue::PlaybackQueue::with_db(db).state(), state);
    let g = dive.inner.lock().unwrap();
    assert!(g.reservation.is_none());
    assert!(!g
        .queue
        .items
        .iter()
        .any(|entry| entry.entry_id == reservation.buffer_entry_id));
}

#[test]
fn reservation_commit_reports_a_poisoned_guard() {
    let (dive, queue, _) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    let other = dive.clone();
    assert!(std::thread::spawn(move || {
        let _guard = other.transaction_guard.lock().unwrap();
        panic!("poison test guard");
    })
    .join()
    .is_err());
    assert!(matches!(
        dive.commit_reservation(&queue, reservation.reservation_id, false),
        Err(DiveCommitError::Reservation(ReservationError::LockPoisoned))
    ));
    assert!(queue.state().entries.is_empty());
}

#[tokio::test]
async fn stale_append_retries_are_bounded_and_do_not_refill() {
    use crate::queue::PlaybackQueueError;
    let (dive, queue, _) = commit_controller();
    /* The buffer occurrence is structurally valid but no longer round-trips
    to its canonical identity, so each reserved commit is rejected. */
    dive.inner.lock().unwrap().queue.items[0]
        .track
        .canonical_key = "stale-identity".into();
    let result = crate::commands::append_dive_with_refill(&queue, &dive, None, false, || async {
        panic!("a stale candidate is not a buffer deficit")
    })
    .await;
    assert_eq!(result, Err(PlaybackQueueError::DiveContextChanged));
    assert!(queue.state().entries.is_empty());
    let g = dive.inner.lock().unwrap();
    assert_eq!(g.next_reservation_id, 3);
    assert!(g.reservation.is_none());
}

#[test]
fn manual_playback_and_queue_trace_do_not_wait_for_busy_dive() {
    use crate::queue::PlaybackTarget;
    use std::{sync::mpsc, thread, time::Duration};

    let (dive, queue, _) = commit_controller();
    queue.set_current_for_test(Some("manual"));
    let state = queue.state();
    let transaction = dive.transaction_guard.lock().unwrap();
    let mut inner = dive.inner.lock().unwrap();
    inner.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
    inner.anchor_language_state = AnchorLanguageState::Unknown;
    let (send, receive) = mpsc::channel();
    let worker_dive = dive.clone();
    let worker = thread::spawn(move || {
        worker_dive.trace_playback_queue_change(&state, &state);
        send.send(worker_dive.with_authorized_playback(
            &queue,
            PlaybackTarget::Current,
            "manual",
            "manual",
            true,
            || "published",
        ))
        .unwrap();
    });
    let result = receive.recv_timeout(Duration::from_secs(2));
    drop(inner);
    drop(transaction);
    worker.join().unwrap();
    assert_eq!(result.unwrap().unwrap(), Some("published"));
}

#[test]
fn queued_dive_playback_authorizes_while_refill_gate_is_held() {
    use crate::queue::PlaybackTarget;

    let (dive, queue, _) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    let state = dive
        .commit_reservation(&queue, reservation.reservation_id, true)
        .unwrap();
    let entry = &state.entries[state.current_index.unwrap()];
    assert_eq!(entry.id, reservation.playback_entry_id);
    let _refill = dive.refill_gate.try_lock().unwrap();
    let _append = dive.append_gate.try_lock().unwrap();

    assert_eq!(
        dive.with_authorized_playback(
            &queue,
            PlaybackTarget::Current,
            &entry.id,
            &entry.track.id,
            true,
            || "published",
        )
        .unwrap(),
        Some("published")
    );
}

#[test]
fn queued_dive_playback_authorizes_without_waiting_for_playback_event_refresh_or_persist() {
    use crate::queue::PlaybackTarget;
    use crate::recommendations::listening::{
        InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
    };

    let (dive, queue, _db) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    let state = dive
        .commit_reservation(&queue, reservation.reservation_id, true)
        .unwrap();
    let entry = state.entries[state.current_index.unwrap()].clone();

    let immediate_started = std::time::Instant::now();
    assert_eq!(
        dive.with_authorized_playback(
            &queue,
            PlaybackTarget::Current,
            &entry.id,
            &entry.track.id,
            true,
            || "published",
        )
        .unwrap(),
        Some("published")
    );
    let immediate_elapsed = immediate_started.elapsed();

    dive.test_refresh_delay_ms
        .store(120, std::sync::atomic::Ordering::Relaxed);
    let worker_dive = dive.clone();
    let worker_entry_id = entry.id.clone();
    let event_track = identity("test:event-track", "Event", "Artist", &["indie"]);
    let handle = std::thread::spawn(move || {
        worker_dive
            .try_on_playback_event_with_entry(
                RichListeningEvent {
                    event_id: "start-lock-contention".into(),
                    playback_id: Some("pb-lock-contention".into()),
                    kind: ListeningEventKind::PlaybackStart,
                    artists: event_track.artists.clone(),
                    track: event_track,
                    origin: PlaybackOrigin::Recommendation,
                    session_id: None,
                    started_at: 100,
                    ended_at: 100,
                    actual_listened_ms: 0,
                    duration_ms: 180_000,
                    completion_ratio: 0.0,
                    interruption: InterruptionReason::None,
                },
                None,
                100,
                Some(&worker_entry_id),
            )
            .unwrap()
    });

    /* Allow the background playback event to enter detached buffer refresh
    before testing authorization latency. */
    std::thread::sleep(std::time::Duration::from_millis(20));
    let contended_started = std::time::Instant::now();
    assert_eq!(
        dive.with_authorized_playback(
            &queue,
            PlaybackTarget::Current,
            &entry.id,
            &entry.track.id,
            true,
            || "published",
        )
        .unwrap(),
        Some("published")
    );
    let contended_elapsed = contended_started.elapsed();
    handle.join().unwrap();

    assert!(
        contended_elapsed < std::time::Duration::from_millis(120),
        "authorization blocked on detached refresh/persist: immediate={immediate_elapsed:?}, contended={contended_elapsed:?}"
    );
}

#[test]
fn reservation_commit_consumes_exact_buffer_entry() {
    let (dive, queue, _db) = commit_controller();
    /* An earlier manual item makes it the current track; the three Dive
    candidates follow it. */
    dive.push_user_tracks(
        vec![identity("test:manual-current", "Manual", "Current", &[])],
        QueueItemOrigin::Manual,
    );
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    assert_eq!(reservation.buffer_entry_id, "dive-test-0");
    let before = dive.inner.lock().unwrap().queue.items.clone();

    dive.commit_reservation(&queue, reservation.reservation_id, false)
        .unwrap();

    let g = dive.inner.lock().unwrap();
    let after = &g.queue.items;
    // Exactly the reserved entry is gone; everything else keeps id and order.
    let expected: Vec<_> = before
        .iter()
        .filter(|entry| entry.entry_id != reservation.buffer_entry_id)
        .map(|entry| entry.entry_id.clone())
        .collect();
    let actual: Vec<_> = after.iter().map(|entry| entry.entry_id.clone()).collect();
    assert_eq!(actual, expected);
    let current = g.queue.current_track().unwrap();
    assert_eq!(current.entry_id, "user-1");
    assert!(g.queue.played_history.is_empty());
}

#[test]
fn reservation_commit_preserves_manual_queue() {
    let (dive, queue, _db) = commit_controller();
    dive.push_user_tracks(
        vec![
            identity("test:manual-a", "Manual", "A", &[]),
            identity("test:manual-b", "Manual", "B", &[]),
        ],
        QueueItemOrigin::Manual,
    );
    let manual_before: Vec<_> = dive
        .inner
        .lock()
        .unwrap()
        .queue
        .items
        .iter()
        .filter(|entry| entry.origin != QueueItemOrigin::Dive)
        .map(|entry| (entry.entry_id.clone(), entry.track.canonical_key.clone()))
        .collect();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();

    dive.commit_reservation(&queue, reservation.reservation_id, false)
        .unwrap();

    let g = dive.inner.lock().unwrap();
    let manual_after: Vec<_> = g
        .queue
        .items
        .iter()
        .filter(|entry| entry.origin != QueueItemOrigin::Dive)
        .map(|entry| (entry.entry_id.clone(), entry.track.canonical_key.clone()))
        .collect();
    assert_eq!(manual_before, manual_after);
    // Manual entries stay in front of the remapped Dive buffer.
    let first_dive = g
        .queue
        .items
        .iter()
        .position(|entry| entry.origin == QueueItemOrigin::Dive)
        .unwrap();
    assert!(first_dive >= manual_after.len());
}

#[test]
fn reservation_commit_rejects_revision_conflict() {
    let (dive, queue, _db) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    // Another writer moves the authoritative queue past the snapshot.
    queue
        .append_dive_if_revision(
            reservation.queue_revision,
            None,
            "other-entry".into(),
            source_for(&reservation.track),
            true,
        )
        .unwrap();

    let result = dive.commit_reservation(&queue, reservation.reservation_id, false);

    assert!(matches!(
        result,
        Err(DiveCommitError::Queue(
            crate::queue::PlaybackQueueError::RevisionConflict { .. }
        ))
    ));
    // No reservation, candidate preserved, no rollback of other writers.
    let g = dive.inner.lock().unwrap();
    assert!(g.reservation.is_none());
    assert!(g
        .queue
        .items
        .iter()
        .any(|entry| entry.entry_id == reservation.buffer_entry_id));
    assert!(queue
        .state()
        .entries
        .iter()
        .any(|entry| entry.id == "other-entry"));
    assert!(!queue
        .state()
        .entries
        .iter()
        .any(|entry| entry.id == reservation.playback_entry_id));
}

#[test]
fn reservation_commit_rejects_stale_current() {
    let (dive, queue, _db) = commit_controller();
    // The authoritative queue currently plays a manual item.
    let mut initial = queue
        .append_dive_if_revision(
            0,
            None,
            "current".into(),
            track("test:current", "C", "C", &[]),
            true,
        )
        .unwrap();
    initial.current_index = Some(0);
    let current_entry = initial.entries[0].clone();
    queue
        .replace(
            initial.revision,
            crate::queue::PlaybackReplacement {
                entries: vec![current_entry.clone()],
                current_index: Some(0),
                exclusions: vec![],
            },
        )
        .unwrap();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    assert_eq!(reservation.expected_current_id.as_deref(), Some("current"));

    /* A concurrent write moves the current entry without changing the
    revision the reservation was made against, so only the current-id guard
    can reject it. */
    queue.set_current_for_test(Some("moved"));

    let result = dive.commit_reservation(&queue, reservation.reservation_id, false);

    assert!(matches!(
        result,
        Err(DiveCommitError::Queue(
            crate::queue::PlaybackQueueError::StaleCurrent
        ))
    ));
    let g = dive.inner.lock().unwrap();
    assert!(g.reservation.is_none());
    assert!(g
        .queue
        .items
        .iter()
        .any(|entry| entry.entry_id == reservation.buffer_entry_id));
}

#[test]
fn reservation_commit_conflict_does_not_deadlock() {
    let (dive, queue, _db) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    queue
        .append_dive_if_revision(
            reservation.queue_revision,
            None,
            "conflict-entry".into(),
            source_for(&reservation.track),
            false,
        )
        .unwrap();

    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let worker_dive = dive.clone();
    let worker_queue = queue.clone();
    std::thread::spawn(move || {
        let result =
            worker_dive.commit_reservation(&worker_queue, reservation.reservation_id, false);
        sender.send(result).unwrap();
    });
    let result = receiver
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("reservation conflict worker must not deadlock");
    assert!(matches!(
        result,
        Err(DiveCommitError::Queue(
            crate::queue::PlaybackQueueError::RevisionConflict { .. }
        ))
    ));
    assert!(dive
        .inner
        .lock()
        .unwrap()
        .queue
        .items
        .iter()
        .any(|entry| entry.entry_id == reservation.buffer_entry_id));
}

#[test]
fn reservation_commit_forwards_select_new() {
    for select_new in [false, true] {
        let (dive, queue, _db) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        let state = dive
            .commit_reservation(&queue, reservation.reservation_id, select_new)
            .unwrap();
        assert_eq!(
            state.current_index,
            select_new.then_some(state.entries.len() - 1)
        );
    }
}
