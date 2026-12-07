use super::*;

#[test]
fn reservation_invalidated_on_anchor_change() {
    let dive = controller_with_reservable_buffer();
    let reservation = dive
        .prepare_reservation(&reservation_snapshot(20))
        .unwrap()
        .unwrap();

    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:900",
        "New Anchor",
        "New Anchor",
        &["ambient"],
    ))));

    let g = dive.inner.lock().unwrap();
    assert!(g.reservation.is_none());
    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation.reservation_id),
        Err(ReservationError::NotFound)
    );
}

#[tokio::test]
async fn reservation_invalidated_on_generation_start() {
    let dive = controller_with_reservable_buffer();
    let reservation = dive
        .prepare_reservation(&reservation_snapshot(21))
        .unwrap()
        .unwrap();

    dive.enable_with_seed(
        DiveSeedContext::from_track(Some(&track(
            "ym:901",
            "Generation Anchor",
            "Generation Anchor",
            &["electronic"],
        ))),
        crate::db::now_epoch(),
    )
    .await;

    let g = dive.inner.lock().unwrap();
    assert!(g.reservation.is_none());
    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation.reservation_id),
        Err(ReservationError::NotFound)
    );
}

#[test]
fn reservation_invalidated_on_generation_cancel() {
    let dive = controller_with_reservable_buffer();
    let reservation = dive
        .prepare_reservation(&reservation_snapshot(22))
        .unwrap()
        .unwrap();

    dive.invalidate();

    let g = dive.inner.lock().unwrap();
    assert!(g.reservation.is_none());
    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation.reservation_id),
        Err(ReservationError::NotFound)
    );
}

#[test]
fn reservation_invalidated_on_dive_disable() {
    let dive = controller_with_reservable_buffer();
    let reservation = dive
        .prepare_reservation(&reservation_snapshot(23))
        .unwrap()
        .unwrap();

    assert_eq!(dive.disable(), DiveState::Disabled);

    let g = dive.inner.lock().unwrap();
    assert!(g.reservation.is_none());
    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation.reservation_id),
        Err(ReservationError::NotFound)
    );
}

#[test]
fn reservation_preserved_on_unchanged_context() {
    let dive = controller_with_reservable_buffer();
    let reservation = dive
        .prepare_reservation(&reservation_snapshot(24))
        .unwrap()
        .unwrap();

    /* The controller starts with the default (empty) seed; re-applying the
    identical context must not bump the anchor or cancel anything. */
    dive.set_seed_context(DiveSeedContext::default());

    let g = dive.inner.lock().unwrap();
    let stored = g
        .reservation
        .as_ref()
        .expect("reservation must survive an unchanged context");
    assert_eq!(stored.reservation_id, reservation.reservation_id);
    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation.reservation_id),
        Ok(())
    );
}

#[test]
fn reservation_id_not_reused_after_invalidation() {
    let dive = controller_with_reservable_buffer();
    let first = dive
        .prepare_reservation(&reservation_snapshot(25))
        .unwrap()
        .unwrap();

    dive.invalidate();

    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.config.use_infinite_dive = true;
        g.anchor_revision = 12;
    }
    push_reservation_candidates(&dive);

    let second = dive
        .prepare_reservation(&reservation_snapshot(26))
        .unwrap()
        .unwrap();

    assert!(second.reservation_id > first.reservation_id);
    assert_ne!(second.playback_entry_id, first.playback_entry_id);
}

#[test]
fn reservation_invalidated_on_buffer_replacement() {
    let dive = controller_with_reservable_buffer();
    let reservation = dive
        .prepare_reservation(&reservation_snapshot(31))
        .unwrap()
        .unwrap();

    dive.push_user_tracks(
        vec![identity(
            "test:manual",
            "Manual Artist",
            "Manual Track",
            &[],
        )],
        QueueItemOrigin::Manual,
    );

    assert_reservation_gone(&dive, reservation.reservation_id);
    // The independent manual insertion must survive the invalidation.
    assert!(dive
        .queue_snapshot()
        .items
        .iter()
        .any(|entry| entry.origin == QueueItemOrigin::Manual));

    /* A second reservation proves that a buffer rebuild invalidates too and
    that the old snapshot is not restored. */
    let second = dive
        .prepare_reservation(&reservation_snapshot(32))
        .unwrap()
        .unwrap();
    dive.rebuild_after_manual_reselection(crate::db::now_epoch());
    assert_reservation_gone(&dive, second.reservation_id);
    assert!(dive
        .queue_snapshot()
        .items
        .iter()
        .any(|entry| entry.origin == QueueItemOrigin::Manual));
}

#[test]
fn reservation_invalidated_on_selection_config_change() {
    use crate::recommendations::dive::GenreAffinityPreset;
    let dive = controller_with_reservable_buffer();
    let reservation = dive
        .prepare_reservation(&reservation_snapshot(33))
        .unwrap()
        .unwrap();

    let mut next = dive.get_config();
    next.genre_affinity_preset = GenreAffinityPreset::Strict;
    dive.update_config(next);

    assert_reservation_gone(&dive, reservation.reservation_id);

    /* The dedicated preset setter must invalidate as well. The buffer was
    not cleared, so the same candidates can be reserved again. */
    let second = dive
        .prepare_reservation(&reservation_snapshot(34))
        .unwrap()
        .unwrap();
    dive.set_discovery_preset(crate::recommendations::dive::DiscoveryPreset::Exploratory)
        .unwrap();
    assert_reservation_gone(&dive, second.reservation_id);
}

#[test]
fn reservation_invalidated_on_dislike() {
    let dive = controller_with_reservable_buffer();
    let reservation = dive
        .prepare_reservation(&reservation_snapshot(35))
        .unwrap()
        .unwrap();

    let disliked = track(
        "test:disliked",
        "Disliked Artist",
        "Disliked Track",
        &["electronic"],
    );
    let mut event = playback_event("pb-dislike", &disliked);
    event.kind = ListeningEventKind::Dislike;
    dive.on_playback_event(event, None, 10);

    assert_reservation_gone(&dive, reservation.reservation_id);
}

#[test]
fn reservation_invalidated_on_relevant_playback_feedback() {
    let dive = controller_with_reservable_buffer();
    let reservation = dive
        .prepare_reservation(&reservation_snapshot(36))
        .unwrap()
        .unwrap();

    let played = track(
        "test:played",
        "Played Artist",
        "Played Track",
        &["electronic"],
    );
    let mut event = playback_event("pb-played", &played);
    event.kind = ListeningEventKind::PlaybackEnd;
    event.started_at = 0;
    event.ended_at = 180;
    event.actual_listened_ms = 180_000;
    event.completion_ratio = 1.0;
    dive.on_playback_event(event, None, 20);

    assert_reservation_gone(&dive, reservation.reservation_id);
}

#[test]
fn reservation_preserved_on_unchanged_metadata() {
    let dive = controller_with_reservable_buffer();
    let seed_track = track("ym:700", "Anchor Artist", "Anchor Track", &["electronic"]);
    {
        let mut g = dive.inner.lock().unwrap();
        g.seed = DiveSeedContext::from_track(Some(&seed_track));
        g.seed.genres = vec!["electronic".into()];
        g.seed.genre = Some("electronic".into());
        g.seed.genre_source = Some("musicbrainz".into());
        g.seed.genre_confidence = Some(0.8);
        g.seed.genre_source_level = None;
    }
    let reservation = dive
        .prepare_reservation(&reservation_snapshot(37))
        .unwrap()
        .unwrap();

    let result = dive.apply_enrichment(
        &EnrichmentContext {
            track_id: Some("ym:700".into()),
            playback_id: None,
            revision: Some(dive.anchor_revision()),
        },
        "Anchor Artist",
        "Anchor Track",
        &resolved(&["electronic"]),
        30,
    );

    assert!(!result.stale);
    assert!(!result.seed_updated);
    assert_eq!(result.pool_updated, 0);
    assert_eq!(result.queue_updated, 0);
    let g = dive.inner.lock().unwrap();
    assert_eq!(
        g.reservation.as_ref().map(|r| r.reservation_id),
        Some(reservation.reservation_id)
    );
    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation.reservation_id),
        Ok(())
    );
}

#[test]
fn reservation_preserved_on_read_only_operations() {
    let dive = controller_with_reservable_buffer();
    let reservation = dive
        .prepare_reservation(&reservation_snapshot(38))
        .unwrap()
        .unwrap();

    let _ = dive.get_diagnostics();
    let _ = dive.queue_snapshot();
    let _ = dive.seed_context();
    let _ = dive.anchor_revision();
    let _ = dive.get_config();
    let _ = dive.session_anchor();
    let _ = dive.export_trace_json();

    let g = dive.inner.lock().unwrap();
    assert_eq!(
        g.reservation.as_ref().map(|r| r.reservation_id),
        Some(reservation.reservation_id)
    );
    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation.reservation_id),
        Ok(())
    );
}
