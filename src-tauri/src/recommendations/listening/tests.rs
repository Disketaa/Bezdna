use super::*;
use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;

fn sample_event(
    event_id: &str,
    playback_id: Option<&str>,
    kind: ListeningEventKind,
    ts: i64,
    interruption: InterruptionReason,
) -> RichListeningEvent {
    let track = offline_catalog_tracks().remove(0);
    RichListeningEvent {
        playback_id: playback_id.map(str::to_string),
        event_id: event_id.to_string(),
        kind,
        artists: track.artists.clone(),
        track,
        origin: PlaybackOrigin::ManualSearch,
        session_id: None,
        started_at: ts,
        ended_at: ts + 180,
        actual_listened_ms: 150_000,
        duration_ms: 151_000,
        completion_ratio: 0.99,
        interruption,
    }
}

#[test]
fn deduplicates_duplicate_playback_end_and_ignores_network_errors() {
    let mut pipe = ListeningEventPipeline::default();
    let mut e1 = sample_event(
        "e1",
        Some("pb-1"),
        ListeningEventKind::PlaybackEnd,
        1_000,
        InterruptionReason::None,
    );
    let mut e1_dup = sample_event(
        "e2",
        Some("pb-1"),
        ListeningEventKind::PlaybackEnd,
        1_000,
        InterruptionReason::None,
    );
    let mut net_err = sample_event(
        "e3",
        Some("pb-2"),
        ListeningEventKind::Skip,
        1_200,
        InterruptionReason::NetworkError,
    );

    assert!(matches!(
        pipe.ingest(&mut e1),
        EventAcceptResult::Accepted {
            new_session_started: true,
            ..
        }
    ));
    assert_eq!(
        pipe.ingest(&mut e1_dup),
        EventAcceptResult::DuplicateIgnored
    );
    assert_eq!(
        pipe.ingest(&mut net_err),
        EventAcceptResult::IgnoredNonNegativeInterruption
    );
}

#[test]
fn allows_different_event_kinds_for_same_playback_id() {
    let mut pipe = ListeningEventPipeline::default();
    let mut start = sample_event(
        "e-start",
        Some("pb-42"),
        ListeningEventKind::PlaybackStart,
        1_000,
        InterruptionReason::None,
    );
    let mut like = sample_event(
        "e-like",
        Some("pb-42"),
        ListeningEventKind::Like,
        1_050,
        InterruptionReason::None,
    );
    let mut end = sample_event(
        "e-end",
        Some("pb-42"),
        ListeningEventKind::PlaybackEnd,
        1_000,
        InterruptionReason::None,
    );
    let mut end_dup = sample_event(
        "e-end-2",
        Some("pb-42"),
        ListeningEventKind::PlaybackEnd,
        1_000,
        InterruptionReason::None,
    );

    assert!(matches!(
        pipe.ingest(&mut start),
        EventAcceptResult::Accepted { .. }
    ));
    assert!(matches!(
        pipe.ingest(&mut like),
        EventAcceptResult::Accepted { .. }
    ));
    assert!(matches!(
        pipe.ingest(&mut end),
        EventAcceptResult::Accepted { .. }
    ));
    assert_eq!(
        pipe.ingest(&mut end_dup),
        EventAcceptResult::DuplicateIgnored
    );
}

#[test]
fn repeated_like_actions_use_event_identity_not_playback_slot() {
    let mut pipe = ListeningEventPipeline::default();
    for (id, kind) in [
        ("like-1", ListeningEventKind::Like),
        ("unlike", ListeningEventKind::Unlike),
        ("like-2", ListeningEventKind::Like),
    ] {
        let mut event = sample_event(id, Some("pb-1"), kind, 1000, InterruptionReason::None);
        assert!(matches!(
            pipe.ingest(&mut event),
            EventAcceptResult::Accepted { .. }
        ));
        assert_eq!(pipe.ingest(&mut event), EventAcceptResult::DuplicateIgnored);
    }
}

#[test]
fn handles_late_out_of_order_events_on_rapid_switching() {
    let mut pipe = ListeningEventPipeline::default();
    let mut pb2_start = sample_event(
        "e-pb2-start",
        Some("pb-2"),
        ListeningEventKind::PlaybackStart,
        2_000,
        InterruptionReason::None,
    );
    let mut pb1_late_end = sample_event(
        "e-pb1-late",
        Some("pb-1"),
        ListeningEventKind::Skip,
        1_000,
        InterruptionReason::None,
    );
    let mut pb2_end = sample_event(
        "e-pb2-end",
        Some("pb-2"),
        ListeningEventKind::PlaybackEnd,
        2_010,
        InterruptionReason::None,
    );

    assert!(matches!(
        pipe.ingest(&mut pb2_start),
        EventAcceptResult::Accepted { .. }
    ));
    assert!(matches!(
        pipe.ingest(&mut pb1_late_end),
        EventAcceptResult::Accepted { .. }
    ));
    assert!(matches!(
        pipe.ingest(&mut pb2_end),
        EventAcceptResult::Accepted { .. }
    ));
    // Both belong to the same active session without backward clock regression
    assert_eq!(pb2_start.session_id, pb2_end.session_id);
}

#[test]
fn starts_new_session_after_30_minutes_inactivity() {
    let mut pipe = ListeningEventPipeline::default();
    let mut e1 = sample_event(
        "e1",
        Some("pb-1"),
        ListeningEventKind::PlaybackEnd,
        1_000,
        InterruptionReason::None,
    );
    let mut e2 = sample_event(
        "e2",
        Some("pb-2"),
        ListeningEventKind::PlaybackEnd,
        // More than 30 minutes after ended_at (1180).
        1_000 + 2_500,
        InterruptionReason::None,
    );

    let r1 = pipe.ingest(&mut e1);
    let r2 = pipe.ingest(&mut e2);
    assert!(matches!(
        r1,
        EventAcceptResult::Accepted {
            new_session_started: true,
            ..
        }
    ));
    assert!(matches!(
        r2,
        EventAcceptResult::Accepted {
            new_session_started: true,
            ..
        }
    ));
    assert_ne!(e1.session_id, e2.session_id);
}
