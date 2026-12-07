use super::*;

#[test]
fn anchor_is_excluded_even_when_not_in_queue() {
    let dive = controller();
    let mut g = dive.inner.lock().unwrap();
    let mut candidate = candidate("ym:85676627", "Anchor", &[]);
    candidate.track =
        TrackIdentity::from_source_track(&track("ym:85676627", "Artist", "Anchor", &[]), "yandex");
    g.seed.track = Some(crate::recommendations::dive::DiveSeedTrack {
        provider_track_id: "ym:85676627".into(),
        label: "Anchor".into(),
        artist: "Artist".into(),
        title: "Anchor".into(),
        duration_ms: None,
        recording_mbid: None,
        tags: vec![],
    });
    assert!(candidate_queue_or_cooldown_exclusion(&candidate, &g, false, 0, None).0);
}

#[test]
fn reservation_preserves_buffer_entry() {
    let dive = controller_with_reservable_buffer();
    let snapshot = reservation_snapshot(3);
    let before = dive.queue_snapshot();

    let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();

    let after = dive.queue_snapshot();
    assert_eq!(before.items.len(), after.items.len());
    assert!(after
        .items
        .iter()
        .any(|entry| entry.entry_id == reservation.buffer_entry_id
            && entry.track.canonical_key == reservation.canonical_key));
    let g = dive.inner.lock().unwrap();
    let stored = g.reservation.as_ref().unwrap();
    assert_eq!(stored.reservation_id, reservation.reservation_id);
    assert_eq!(stored.playback_entry_id, reservation.playback_entry_id);
    assert_eq!(stored.queue_revision, 3);
    assert_eq!(stored.anchor_revision, 11);
    assert_eq!(stored.generation, g.lifecycle.current_generation());
    assert_eq!(g.queue.items.len(), after.items.len());
}

#[test]
fn reservation_prevents_double_reservation() {
    let dive = controller_with_reservable_buffer();
    let snapshot = reservation_snapshot(4);
    let first = dive.prepare_reservation(&snapshot).unwrap().unwrap();

    let error = dive.prepare_reservation(&snapshot).unwrap_err();

    assert_eq!(error, ReservationError::AlreadyReserved);
    let g = dive.inner.lock().unwrap();
    let stored = g.reservation.as_ref().unwrap();
    assert_eq!(stored.reservation_id, first.reservation_id);
    assert_eq!(stored.buffer_entry_id, first.buffer_entry_id);
}

#[test]
fn reservation_cancel_preserves_candidate() {
    let dive = controller_with_reservable_buffer();
    let snapshot = reservation_snapshot(5);
    let first = dive.prepare_reservation(&snapshot).unwrap().unwrap();

    {
        let mut g = dive.inner.lock().unwrap();
        assert!(DiveController::cancel_reservation_locked(
            &mut g,
            first.reservation_id
        ));
        assert!(g.reservation.is_none());
        assert!(g
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == first.buffer_entry_id));
    }

    // The candidate is available again and gets a fresh playback entry id.
    let second = dive.prepare_reservation(&snapshot).unwrap().unwrap();
    assert_eq!(second.buffer_entry_id, first.buffer_entry_id);
    assert!(second.reservation_id > first.reservation_id);
    assert_ne!(second.playback_entry_id, first.playback_entry_id);
}

#[test]
fn reservation_cancel_is_idempotent() {
    let dive = controller_with_reservable_buffer();
    let snapshot = reservation_snapshot(6);
    let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
    let mut g = dive.inner.lock().unwrap();

    assert!(DiveController::cancel_reservation_locked(
        &mut g,
        reservation.reservation_id
    ));
    assert!(!DiveController::cancel_reservation_locked(
        &mut g,
        reservation.reservation_id
    ));
    assert!(g.reservation.is_none());
    assert!(g
        .queue
        .items
        .iter()
        .any(|entry| entry.entry_id == reservation.buffer_entry_id));
}

#[test]
fn reservation_rejects_stale_id() {
    let dive = controller_with_reservable_buffer();
    let snapshot = reservation_snapshot(7);
    let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
    let g = dive.inner.lock().unwrap();

    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation.reservation_id + 1),
        Err(ReservationError::StaleReservation)
    );
    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation.reservation_id),
        Ok(())
    );
}

#[test]
fn reservation_rejects_stale_anchor() {
    let dive = controller_with_reservable_buffer();
    let snapshot = reservation_snapshot(8);
    let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
    let mut g = dive.inner.lock().unwrap();
    g.anchor_revision += 1;

    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation.reservation_id),
        Err(ReservationError::StaleAnchor)
    );
    assert!(g.reservation.is_some());
}

#[test]
fn reservation_rejects_stale_generation() {
    let dive = controller_with_reservable_buffer();
    let snapshot = reservation_snapshot(9);
    let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
    let mut g = dive.inner.lock().unwrap();
    g.lifecycle.begin_generation();

    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation.reservation_id),
        Err(ReservationError::StaleGeneration)
    );
}

#[test]
fn reservation_rejects_removed_candidate() {
    let dive = controller_with_reservable_buffer();
    let snapshot = reservation_snapshot(10);
    let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
    let mut g = dive.inner.lock().unwrap();
    g.queue
        .items
        .retain(|entry| entry.entry_id != reservation.buffer_entry_id);

    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation.reservation_id),
        Err(ReservationError::CandidateMissing)
    );
    assert!(g.reservation.is_some());
}

#[test]
fn reservation_skips_candidate_in_authoritative_queue() {
    let dive = controller_with_reservable_buffer();
    let snapshot = reservation_snapshot_with_tracks(
        11,
        vec![track(
            "test:reservation-0",
            "Candidate Artist",
            "Reservation Track 0",
            &["electronic"],
        )],
    );
    let before = dive.queue_snapshot();

    let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();

    assert_eq!(reservation.buffer_entry_id, "dive-test-1");
    let after = dive.queue_snapshot();
    assert_eq!(before.items.len(), after.items.len());
    assert!(after
        .items
        .iter()
        .any(|entry| entry.entry_id == "dive-test-0"));
}

#[test]
fn reservation_skips_composition_in_authoritative_future() {
    let dive = controller_with_reservable_buffer();
    let snapshot = reservation_snapshot_with_tracks(
        11,
        vec![track(
            "test:other-version",
            "Candidate Artist",
            "Reservation Track 0 (Remix)",
            &[],
        )],
    );
    let before = dive.queue_snapshot();
    let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
    assert_eq!(reservation.buffer_entry_id, "dive-test-1");
    assert_eq!(dive.queue_snapshot().items.len(), before.items.len());
}

#[test]
fn composition_scheduling_ignores_played_queue_prefix() {
    let original = identity("test:original", "Artist", "Song", &[]);
    let mut snapshot = reservation_snapshot_with_tracks(
        1,
        vec![
            track("test:old", "Artist", "Song (Remix)", &[]),
            track("test:current", "Different", "Other", &[]),
        ],
    );
    assert!(composition_scheduled(&original, &snapshot));
    snapshot.current_index = Some(1);
    assert!(!composition_scheduled(&original, &snapshot));
}

#[test]
fn composition_acceptance_replay() {
    for scenario in ["scheduled", "fallback", "sequential", "buffer_overlap"] {
        let dive = controller();
        let taste = dive.intelligence.lock().unwrap().snapshot();
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.config.language_affinity_preset = LanguageAffinityPreset::Flexible;
        g.config.buffer_size = 3;
        let source = |id, artist, title| track(id, artist, title, &["electronic"]);
        let original = source("test:original", "Artist A", "Song");
        let mut candidates = vec![
            source("test:alt", "Artist A", "Song (Acoustic)"),
            source("test:other", "Artist B", "Song"),
            source("test:third", "Artist C", "Different"),
            source("test:fourth", "Artist D", "Another"),
        ];
        if scenario == "sequential" {
            candidates.push(original.clone());
        }
        if scenario == "fallback" {
            candidates.truncate(1);
        }
        for (i, source) in candidates.iter().enumerate() {
            let mut item = candidate(&source.id, &source.title, &["electronic"]);
            item.track = TrackIdentity::from_source_track(source, "test");
            item.source_rank = i;
            g.pool.items.push(item);
        }
        let mut state = reservation_snapshot_with_tracks(
            0,
            vec![original, source("test:separator", "Separator", "Interlude")],
        );
        if scenario == "buffer_overlap" {
            g.queue.push_user_track(
                identity("test:original", "Artist A", "Song", &["electronic"]),
                QueueItemOrigin::Manual,
            );
        }
        let scheduled = matches!(scenario, "scheduled" | "fallback" | "buffer_overlap");
        if !scheduled {
            state.entries.clear();
        }
        let exclusions = playback_entry_exclusions(&state.entries);
        dive.refresh_buffer_for_exclusions_locked(
            &mut g,
            &taste,
            100,
            scheduled.then_some(&exclusions),
            scheduled.then_some(&state),
        );
        let picks: Vec<_> = g
            .queue
            .items
            .iter()
            .filter_map(|entry| entry.discovery.as_ref())
            .collect();
        let mut families = HashSet::new();
        if scheduled {
            families.insert(("Artist A".to_owned(), "Song".to_owned()));
        }
        let mut repeats = 0;
        let mut score = 0.0;
        let mut titles = Vec::new();
        for choice in &picks {
            let track = &choice.item.item.candidate.track;
            let title = track
                .title
                .strip_suffix(" (Acoustic)")
                .unwrap_or(&track.title);
            repeats += usize::from(
                !families.insert((track.primary_artist_name().to_owned(), title.to_owned())),
            );
            score += choice.item.item.breakdown.final_score;
            titles.push(&track.title);
        }
        println!("composition {scenario}: repeats={repeats}/{} families={} relevance={:.4} fill={}/{} starvation={} requests={} picks={titles:?}",
            picks.len(), families.len(), score / picks.len().max(1) as f64,
            picks.len(), g.eligibility.requested, g.buffer_starvation_count, g.total_api_requests);
    }
}

#[test]
fn degraded_fallback_respects_compositions_in_the_authoritative_queue() {
    for (scheduled, include_unrelated) in [(false, false), (true, true), (true, false)] {
        let dive = controller();
        let taste = dive.intelligence.lock().unwrap().snapshot();
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.config.buffer_size = 3;
        let mut entries = vec![track("test:current", "Current", "Interlude", &[])];
        if scheduled {
            entries.push(track("test:original", "Artist A", "Song", &[]));
        }
        entries.push(track("test:tail", "Tail", "Next song", &[]));
        let playback = reservation_snapshot_with_tracks(0, entries);
        let exclusions = playback_entry_exclusions(&playback.entries);
        let mut alternatives = vec![track("test:alt", "Artist A", "Song (Acoustic)", &[])];
        if include_unrelated {
            alternatives.push(track("test:other", "Other", "New Song", &[]));
        }
        for source in alternatives {
            let mut item = candidate(&source.id, &source.title, &[]);
            item.primary_origin.source_kind = CandidateSourceKind::Mock;
            item.primary_origin.seed_ref = None;
            item.track = TrackIdentity::from_source_track(&source, "test");
            g.pool.items.push(item);
        }

        dive.refresh_buffer_for_exclusions_locked(
            &mut g,
            &taste,
            100,
            Some(&exclusions),
            Some(&playback),
        );
        let picks: Vec<_> = g
            .queue
            .items
            .iter()
            .filter_map(|entry| entry.discovery.as_ref())
            .map(|pick| {
                (
                    pick.item.item.candidate.track.title.as_str(),
                    pick.fallback_state.as_str(),
                )
            })
            .collect();
        let expected: &[_] = match (scheduled, include_unrelated) {
            (false, _) => &[("Song (Acoustic)", "Degraded")],
            (true, true) => &[("New Song", "Degraded")],
            (true, false) => &[],
        };
        assert_eq!(picks, expected);
        assert_eq!(g.eligibility.queue_excluded, usize::from(scheduled));
        if scheduled && !include_unrelated {
            assert!(matches!(g.state, DiveState::Degraded));
            assert_eq!(g.buffer_starvation_count, 1);
        }
    }
}

#[test]
fn composition_queue_mutation_between_reservation_and_append_is_rejected() {
    let (dive, queue, _) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    let version = track(
        "test:other-version",
        reservation.track.primary_artist_name(),
        &format!("{} (Remix)", reservation.track.title),
        &[],
    );
    queue
        .append_dive_if_revision(
            reservation.queue_revision,
            None,
            "concurrent-version".into(),
            version,
            true,
        )
        .unwrap();
    assert!(matches!(
        dive.commit_reservation(&queue, reservation.reservation_id, false),
        Err(DiveCommitError::Queue(
            crate::queue::PlaybackQueueError::RevisionConflict { .. }
        ))
    ));
    assert_eq!(queue.state().entries.len(), 1);
    let fresh = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    assert_ne!(fresh.buffer_entry_id, reservation.buffer_entry_id);
    assert_eq!(fresh.queue_revision, queue.state().revision);
}

#[test]
fn reservation_selects_next_nonexcluded_candidate() {
    let dive = controller_with_reservable_buffer();
    /* Same provider identity as the first buffer entry but a different
    canonical identity: only the provider exclusion key can match. */
    let snapshot = reservation_snapshot_with_tracks(
        12,
        vec![track(
            "test:reservation-0",
            "Candidate Artist",
            "A Completely Different Title",
            &["electronic"],
        )],
    );

    let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();

    assert_eq!(reservation.buffer_entry_id, "dive-test-1");
    let excluded_canonical_key = identity(
        "test:reservation-0",
        "Candidate Artist",
        "Reservation Track 0",
        &["electronic"],
    )
    .canonical_key;
    assert_ne!(reservation.canonical_key, excluded_canonical_key);
}

#[test]
fn reservation_returns_none_when_all_candidates_excluded() {
    let dive = controller_with_reservable_buffer();
    let snapshot = reservation_snapshot_with_tracks(
        13,
        (0..3)
            .map(|index| {
                track(
                    &format!("test:reservation-{index}"),
                    "Candidate Artist",
                    &format!("Reservation Track {index}"),
                    &["electronic"],
                )
            })
            .collect(),
    );
    let before = dive.queue_snapshot();

    assert!(dive.prepare_reservation(&snapshot).unwrap().is_none());

    let g = dive.inner.lock().unwrap();
    assert!(g.reservation.is_none());
    assert_eq!(g.queue.items.len(), before.items.len());
    assert_eq!(g.queue.items.len(), 3);
}

#[test]
fn reservation_exclusions_preserve_buffer() {
    let dive = controller_with_reservable_buffer();
    let snapshot = reservation_snapshot_with_tracks(
        14,
        vec![track(
            "test:reservation-0",
            "Candidate Artist",
            "Reservation Track 0",
            &["electronic"],
        )],
    );

    let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();

    assert_eq!(reservation.buffer_entry_id, "dive-test-1");
    let g = dive.inner.lock().unwrap();
    let ids: HashSet<_> = g
        .queue
        .items
        .iter()
        .map(|entry| entry.entry_id.as_str())
        .collect();
    assert_eq!(
        ids,
        HashSet::from(["dive-test-0", "dive-test-1", "dive-test-2"])
    );
}

#[test]
fn reservation_playback_entry_ids_are_unique() {
    let dive = controller_with_reservable_buffer();
    let snapshot = reservation_snapshot(15);
    let mut playback_ids = HashSet::new();
    let mut reservation_ids = Vec::new();

    for _ in 0..8 {
        let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
        assert!(!reservation
            .playback_entry_id
            .starts_with("dive-reservation-"));
        assert!(playback_ids.insert(reservation.playback_entry_id.clone()));
        reservation_ids.push(reservation.reservation_id);
        let mut g = dive.inner.lock().unwrap();
        assert!(DiveController::cancel_reservation_locked(
            &mut g,
            reservation.reservation_id
        ));
    }

    assert!(reservation_ids.windows(2).all(|pair| pair[1] > pair[0]));
    assert_eq!(playback_ids.len(), reservation_ids.len());
}

#[test]
fn reservation_finalization_is_idempotent() {
    let (dive, queue, _db) = commit_controller();
    let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
    let failed = dive.commit_reservation_core(
        &queue,
        reservation.reservation_id,
        false,
        |queue, revision, current, entry_id, track, select| {
            let mut state =
                queue.append_dive_if_revision(revision, current, entry_id, track, select)?;
            // Inject an unusable CAS response, not a failed write.
            state.entries.clear();
            Ok(state)
        },
    );
    assert!(matches!(
        failed,
        Err(DiveCommitError::DurableEntryMissing { .. })
    ));
    let durable = queue.state();
    {
        let mut inner = dive.inner.lock().unwrap();
        DiveController::invalidate_reservation_locked(&mut inner, "test_anchor_change");
        inner.anchor_revision += 1;
    }
    assert_eq!(
        dive.outstanding_append().unwrap().unwrap().reservation_id,
        reservation.reservation_id
    );
    let first = dive.commit_reservation_core(
        &queue,
        reservation.reservation_id,
        false,
        |_, _, _, _, _, _| panic!("a persisted reservation cannot enter CAS"),
    );
    assert!(
        matches!(first, Err(DiveCommitError::AlreadyCommitted { state, playback_entry_id })
        if *state == durable && playback_entry_id == reservation.playback_entry_id)
    );
    assert!(!dive
        .inner
        .lock()
        .unwrap()
        .queue
        .items
        .iter()
        .any(|entry| entry.entry_id == reservation.buffer_entry_id));
    assert_eq!(
        queue
            .state()
            .entries
            .iter()
            .filter(|entry| entry.id == reservation.playback_entry_id)
            .count(),
        1
    );
    let removed = queue
        .replace(
            durable.revision,
            crate::queue::PlaybackReplacement {
                entries: vec![],
                current_index: None,
                exclusions: durable.exclusions,
            },
        )
        .unwrap();
    let second = dive.commit_reservation_core(
        &queue,
        reservation.reservation_id,
        false,
        |_, _, _, _, _, _| panic!("a finalized reservation cannot enter CAS"),
    );
    assert!(
        matches!(second, Err(DiveCommitError::AlreadyCommitted { state, playback_entry_id })
        if *state == removed && playback_entry_id == reservation.playback_entry_id)
    );
    assert_eq!(queue.state(), removed);
}
