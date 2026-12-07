use super::*;

#[test]
fn diversity_projection_counts_occurrences_and_excludes_overlap() {
    let dive = controller_with_reservable_buffer();
    let mut g = dive.inner.lock().unwrap();
    let shared = g.queue.items[0].clone();
    g.queue.played_history.push(shared.clone());
    let state = crate::queue::PlaybackState {
        revision: 1,
        entries: vec![
            crate::queue::PlaybackEntry {
                id: shared.entry_id.clone(),
                origin: crate::queue::QueueOrigin::Manual,
                track: source_for(&shared.track),
            },
            crate::queue::PlaybackEntry {
                id: "second-occurrence".into(),
                origin: crate::queue::QueueOrigin::Pinned,
                track: source_for(&shared.track),
            },
        ],
        current_index: Some(0),
        exclusions: vec![],
    };
    assert_eq!(projected_playback(&g, Some(&state), false).len(), 2);
    assert_eq!(projected_playback(&g, Some(&state), true).len(), 4);
}

#[test]
fn playback_occurrences_preserve_manual_replay_and_deduplicate_current() {
    let dive = controller();
    let source = track("test:replay", "Replay Artist", "Replay", &[]);
    let first = playback_event("replay-1", &source);
    let second = playback_event("replay-2", &source);
    dive.try_on_playback_event_with_entry(first, None, 100, Some("manual-entry"))
        .unwrap();
    dive.try_on_playback_event_with_entry(second.clone(), None, 101, Some("manual-entry"))
        .unwrap();
    dive.try_on_playback_event_with_entry(second, None, 101, Some("manual-entry"))
        .unwrap();
    let state = crate::queue::PlaybackState {
        revision: 1,
        entries: vec![crate::queue::PlaybackEntry {
            id: "manual-entry".into(),
            origin: crate::queue::QueueOrigin::Manual,
            track: source,
        }],
        current_index: Some(0),
        exclusions: vec![],
    };
    let g = dive.inner.lock().unwrap();
    let sequence = projected_playback(&g, Some(&state), false);
    assert_eq!(sequence.len(), 2);
    assert!(
        crate::recommendations::dive::artist_diversity::ArtistDiversityPolicy::default()
            .check(&sequence, &sequence[0])
            .is_err()
    );
}

#[test]
fn playback_occurrences_keep_repeat_and_previous_next_order() {
    let dive = controller();
    let mut g = dive.inner.lock().unwrap();
    g.queue.push_user_batch(
        vec![
            identity("test:a", "A", "A", &[]),
            identity("test:b", "B", "B", &[]),
        ],
        QueueItemOrigin::Manual,
    );
    g.queue.advance_next();
    g.queue.go_previous();
    g.queue.advance_next();
    let sequence = projected_playback(&g, None, false);
    assert_eq!(
        sequence
            .iter()
            .map(|track| track.title.as_str())
            .collect::<Vec<_>>(),
        ["A", "B", "A", "B"]
    );
    g.queue.repeat_mode = RepeatMode::RepeatTrack;
    g.queue.advance_next();
    g.queue.advance_next();
    let sequence = projected_playback(&g, None, false);
    assert_eq!(
        sequence
            .iter()
            .map(|track| track.title.as_str())
            .collect::<Vec<_>>(),
        ["A", "B", "A", "B", "B", "B"]
    );
    assert_eq!(
        g.queue
            .played_occurrence_ids
            .iter()
            .flatten()
            .collect::<HashSet<_>>()
            .len(),
        5
    );
}

#[test]
fn mixed_replay_occurrences_obey_rolling_window_boundaries() {
    use crate::recommendations::dive::artist_diversity::{
        ArtistDiversityPolicy, ArtistDiversityRejection,
    };

    let dive = controller();
    let a = track("test:a", "Artist A", "A", &[]);
    let b = track("test:b", "Artist B", "B", &[]);
    let candidate = identity("test:other-a", "Artist A", "Other A", &[]);
    let policy = ArtistDiversityPolicy::default();
    let record = |index: usize, source: &Track| {
        dive.try_on_playback_event_with_entry(
            playback_event(&format!("occurrence-{index}"), source),
            None,
            100 + index as i64,
            Some(if source.id == a.id {
                "entry-a"
            } else {
                "entry-b"
            }),
        )
        .unwrap();
    };

    for (index, source) in [&a, &b, &a, &b].into_iter().enumerate() {
        record(index, source);
    }
    let projected = || projected_playback(&dive.inner.lock().unwrap(), None, false);
    assert_eq!(
        policy.check(&projected(), &candidate),
        Err(ArtistDiversityRejection::ShortWindow)
    );
    record(4, &b);
    assert_eq!(policy.check(&projected(), &candidate), Ok(()));

    dive.inner.lock().unwrap().playback_occurrences.clear();
    for index in 0..19 {
        record(index + 10, if index % 4 == 0 { &a } else { &b });
    }
    assert_eq!(
        policy.check(&projected(), &candidate),
        Err(ArtistDiversityRejection::LongWindow)
    );
    record(29, &b);
    assert_eq!(policy.check(&projected(), &candidate), Ok(()));
}

#[test]
fn playback_occurrence_reservation_overlap_is_counted_once() {
    let (dive, queue, _) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    let source = source_for(&reservation.track);
    let state = queue
        .append_dive_if_revision(0, None, reservation.playback_entry_id.clone(), source, true)
        .unwrap();
    let mut g = dive.inner.lock().unwrap();
    g.playback_occurrences.push_back(PlaybackOccurrence {
        playback_id: "play-1".into(),
        entry_id: Some(reservation.playback_entry_id.clone()),
        track: reservation.track.clone(),
    });
    let sequence = projected_playback(&g, Some(&state), true);
    assert_eq!(
        sequence
            .iter()
            .filter(|track| track.canonical_key == reservation.track.canonical_key)
            .count(),
        1
    );
}

#[test]
fn diversity_reservation_skips_same_artist_without_touching_manual_queue() {
    let (dive, queue, _) = commit_controller();
    {
        let mut g = dive.inner.lock().unwrap();
        let artists = g.queue.items[0].track.artists.clone();
        for entry in &mut g.queue.items {
            entry.track.artists = artists.clone();
        }
    }
    let same = source_for(&dive.inner.lock().unwrap().queue.items[0].track);
    let state = queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                entries: vec![crate::queue::PlaybackEntry {
                    id: "manual-current".into(),
                    origin: crate::queue::QueueOrigin::Manual,
                    track: same,
                }],
                current_index: Some(0),
                exclusions: vec![],
            },
        )
        .unwrap();
    assert!(dive.prepare_reservation(&state).unwrap().is_none());
    assert_eq!(queue.state(), state);
}

#[test]
fn diversity_commit_rejects_concurrent_queue_change() {
    let (dive, queue, _) = commit_controller();
    {
        let mut g = dive.inner.lock().unwrap();
        let artists = g.queue.items[0].track.artists.clone();
        for entry in &mut g.queue.items {
            entry.track.artists = artists.clone();
        }
    }
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    let state = queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                entries: vec![crate::queue::PlaybackEntry {
                    id: "manual-current".into(),
                    origin: crate::queue::QueueOrigin::Manual,
                    track: source_for(&reservation.track),
                }],
                current_index: Some(0),
                exclusions: vec![],
            },
        )
        .unwrap();
    assert!(matches!(
        dive.commit_reservation(&queue, reservation.reservation_id, false),
        Err(DiveCommitError::Queue(
            crate::queue::PlaybackQueueError::RevisionConflict { .. }
        ))
    ));
    assert_eq!(queue.state(), state);
    assert!(dive.prepare_reservation(&state).unwrap().is_none());
}

#[test]
fn diversity_reservation_refill_excludes_later_buffer_alternatives() {
    let (dive, queue, _) = full_excluded_dive_buffer();
    {
        let mut g = dive.inner.lock().unwrap();
        let artists = g
            .pool
            .items
            .iter()
            .find(|item| item.track.title == "Available")
            .unwrap()
            .track
            .artists
            .clone();
        g.queue.items.last_mut().unwrap().track.artists = artists;
    }
    let before = dive.queue_snapshot();
    let reservation = dive
        .prepare_reservation(&queue.state())
        .unwrap()
        .expect("later buffer entries do not precede the append");
    assert_eq!(reservation.track.title, "Available");
    assert!(before.items.iter().all(|entry| dive
        .queue_snapshot()
        .items
        .iter()
        .any(|after| after.entry_id == entry.entry_id)));
}

#[tokio::test]
async fn diversity_starvation_recovery_is_coalesced_and_throttled() {
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    let (dive, queue, _) = commit_controller();
    let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
    dive.set_provider(Some(Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock.clone(),
    })));
    let same = {
        let mut g = dive.inner.lock().unwrap();
        let artists = g.queue.items[0].track.artists.clone();
        for entry in &mut g.queue.items {
            entry.track.artists = artists.clone();
        }
        g.config.min_refill_cooldown_secs = 60;
        g.seed = DiveSeedContext::from_legacy(None, Some("electronic".into()));
        source_for(&g.queue.items[0].track)
    };
    let state = queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                entries: vec![crate::queue::PlaybackEntry {
                    id: "manual-current".into(),
                    origin: crate::queue::QueueOrigin::Manual,
                    track: same,
                }],
                current_index: Some(0),
                exclusions: vec![],
            },
        )
        .unwrap();
    assert!(dive.prepare_reservation(&state).unwrap().is_none());
    assert_eq!(
        dive.get_diagnostics()
            .eligibility
            .starvation_reason
            .as_deref(),
        Some("artist_diversity")
    );
    let now = crate::db::now_epoch();
    dive.refill_after_unsuccessful_append(now).await;
    let requests = mock.request_count();
    assert!(requests > 0);
    dive.refill_after_unsuccessful_append(now + 1).await;
    assert_eq!(mock.request_count(), requests);
    assert_eq!(queue.state(), state);
    println!("diversity recovery: requests={requests}, repeated_attempt_additional_requests=0");
    dive.invalidate();
}
