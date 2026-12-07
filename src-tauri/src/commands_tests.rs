use super::*;
use crate::recommendations::ResolvedGenre;

#[test]
fn dive_append_preflight_rejects_stale_before_refill_and_rechecks_afterwards() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        use crate::queue::{
            PlaybackEntry, PlaybackQueue, PlaybackQueueError, PlaybackReplacement, QueueOrigin,
        };
        let queue = PlaybackQueue::new();
        let track = serde_json::from_value(
            serde_json::json!({"id":"a", "title":"A", "artist":"A", "duration_ms":1000}),
        )
        .unwrap();
        let entry = PlaybackEntry {
            id: "current".into(),
            origin: QueueOrigin::Manual,
            track,
        };
        queue
            .replace(
                0,
                PlaybackReplacement {
                    entries: vec![entry.clone()],
                    current_index: Some(0),
                    exclusions: vec![],
                },
            )
            .unwrap();
        let called = std::cell::Cell::new(false);
        let result = refill_for_current(&queue, Some("stale"), || async { called.set(true) }).await;
        assert_eq!(result, Err(PlaybackQueueError::StaleCurrent));
        assert!(!called.get());
        refill_for_current(&queue, Some("current"), || async {
            called.set(true);
            let mut next = entry.clone();
            next.id = "new".into();
            queue
                .replace(
                    1,
                    PlaybackReplacement {
                        entries: vec![entry, next],
                        current_index: Some(1),
                        exclusions: vec![],
                    },
                )
                .unwrap();
        })
        .await
        .unwrap();
        assert!(called.get());
        assert_eq!(
            queue.append_dive_with(Some("current"), false, |_, _| panic!("stale commit")),
            Err(PlaybackQueueError::StaleCurrent)
        );
        assert_eq!(queue.state().entries.len(), 2);
    });
}

#[test]
fn genre_enrichment_response_includes_dive_apply_status() {
    let response = GenreEnrichmentResponse {
        resolved: ResolvedGenre {
            genres: vec!["Rock".into()],
            tags: Vec::new(),
            source: "test".into(),
            confidence: None,
            recording_mbid: None,
        },
        dive_apply: Some(crate::recommendations::dive::EnrichmentApplyResult {
            stale: true,
            ..Default::default()
        }),
    };
    let value = serde_json::to_value(&response).unwrap();
    assert_eq!(value["genres"][0], "Rock");
    assert_eq!(value["dive_apply"]["stale"], true);
    let skipped = GenreEnrichmentResponse {
        dive_apply: None,
        ..response
    };
    assert!(serde_json::to_value(skipped).unwrap()["dive_apply"].is_null());
}

#[test]
fn allowed_image_hosts_match_cdn_domains() {
    assert!(is_allowed_image_host("i1.sndcdn.com"));
    assert!(is_allowed_image_host("music-avatars.music.yandex.net"));
    assert!(is_allowed_image_host("avatars.yandex.net"));
    assert!(!is_allowed_image_host(
        "music-avatars.music.yandex.net.example.org"
    ));
    assert!(!is_allowed_image_host("attacker.music.yandex.net"));
    assert!(!is_allowed_image_host("localhost"));
    assert!(!is_allowed_image_host("evil-sndcdn.com"));
}

// C2.1 regression: map_reservation_error

#[test]
fn map_reservation_error_disabled_returns_none() {
    let error = crate::recommendations::dive::controller::ReservationError::Disabled;
    assert_eq!(super::map_reservation_error(error), Ok(None));
}

#[test]
fn map_reservation_error_id_exhausted_returns_terminal_error() {
    let error = crate::recommendations::dive::controller::ReservationError::IdExhausted;
    assert_eq!(
        super::map_reservation_error(error),
        Err(crate::queue::PlaybackQueueError::ReservationIdExhausted)
    );
}

#[test]
fn map_reservation_error_candidate_missing_reports_context_change() {
    let error = crate::recommendations::dive::controller::ReservationError::CandidateMissing;
    assert_eq!(
        super::map_reservation_error(error),
        Err(crate::queue::PlaybackQueueError::DiveContextChanged)
    );
}

#[test]
fn map_reservation_error_candidate_ineligible_reports_context_change() {
    let error = crate::recommendations::dive::controller::ReservationError::CandidateIneligible;
    assert_eq!(
        super::map_reservation_error(error),
        Err(crate::queue::PlaybackQueueError::DiveContextChanged)
    );
}

// C2.1 regression: record_commit_exposure keys on playback_entry_id

fn test_dive_controller() -> crate::recommendations::dive::DiveController {
    use crate::recommendations::dive::LanguageAffinityPreset;
    let db = crate::db::Database::open_in_memory().unwrap();
    let intelligence = std::sync::Arc::new(std::sync::Mutex::new(
        crate::recommendations::intelligence::ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        ),
    ));
    let dive = crate::recommendations::dive::DiveController::new(db, intelligence, None);
    dive.inner.lock().unwrap().config.language_affinity_preset = LanguageAffinityPreset::Flexible;
    dive
}

#[test]
fn record_commit_exposure_finds_exact_entry_not_tail() {
    use crate::queue::{PlaybackEntry, QueueOrigin};
    let dive = test_dive_controller();
    let track_a: crate::sources::Track = serde_json::from_value(
        serde_json::json!({"id":"track-a", "title":"A", "artist":"A", "duration_ms":1000}),
    )
    .unwrap();
    let track_b: crate::sources::Track = serde_json::from_value(
        serde_json::json!({"id":"track-b", "title":"B", "artist":"B", "duration_ms":1000}),
    )
    .unwrap();
    let state = crate::queue::PlaybackState {
        revision: 1,
        entries: vec![
            PlaybackEntry {
                id: "entry-a".into(),
                origin: QueueOrigin::Manual,
                track: track_a.clone(),
            },
            PlaybackEntry {
                id: "target-id".into(),
                origin: QueueOrigin::Dive,
                track: track_b.clone(),
            },
            PlaybackEntry {
                id: "entry-c".into(),
                origin: QueueOrigin::Manual,
                track: track_a,
            },
        ],
        current_index: Some(0),
        exclusions: vec![],
    };
    let result = super::record_commit_exposure(&dive, state, "target-id");
    assert!(result.is_ok());
    let receipt = result.unwrap().unwrap();
    let state = receipt.state;
    assert_eq!(state.entries.len(), 3);
    // shown_keys should contain target-id (exposure recorded for the exact entry)
    let g = dive.inner.lock().unwrap();
    assert!(g.shown_keys.contains("target-id"));
    assert!(!g.shown_keys.contains("entry-a"));
    assert!(!g.shown_keys.contains("entry-c"));
}

#[test]
fn record_commit_exposure_missing_entry_no_panic() {
    use crate::queue::{PlaybackEntry, QueueOrigin};
    let dive = test_dive_controller();
    let track: crate::sources::Track = serde_json::from_value(
        serde_json::json!({"id":"track-x", "title":"X", "artist":"X", "duration_ms":1000}),
    )
    .unwrap();
    let state = crate::queue::PlaybackState {
        revision: 1,
        entries: vec![PlaybackEntry {
            id: "entry-x".into(),
            origin: QueueOrigin::Manual,
            track,
        }],
        current_index: Some(0),
        exclusions: vec![],
    };
    // Requesting an id that does not exist must not panic and must not record exposure.
    let result = super::record_commit_exposure(&dive, state, "nonexistent-id");
    assert!(result.is_ok());
    let g = dive.inner.lock().unwrap();
    assert!(!g.shown_keys.contains("nonexistent-id"));
}

// C2.1 regression: append_dive_with_refill happy path

fn push_buffered_candidate(dive: &crate::recommendations::dive::DiveController) {
    use crate::recommendations::dive::buffer::QueueEntry;
    use crate::recommendations::dive::state::TrackLifecycleStage;
    use crate::recommendations::dive::QueueItemOrigin;
    let track = crate::sources::Track {
        id: "test:track-1".into(),
        title: "Track One".into(),
        artist: "Artist".into(),
        duration_ms: 1000,
        release_year: None,
        thumbnail_url: None,
        avatar_url: None,
        artist_id: None,
        artist_credits: vec![],
        permalink_url: None,
        playable: true,
        unavailable_kind: None,
        unavailable_reason: None,
        genres: vec![],
        tags: vec![],
        genre_source: None,
        genre_source_level: None,
        genre_confidence: None,
        recording_mbid: None,
    };
    let identity = crate::recommendations::models::TrackIdentity::from_source_track(&track, "test");
    let mut g = dive.inner.lock().unwrap();
    g.queue.items.push(QueueEntry {
        entry_id: "buffer-entry-1".into(),
        track: identity,
        origin: QueueItemOrigin::Dive,
        pinned: false,
        stage: TrackLifecycleStage::Buffered,
        discovery: None,
    });
}

#[test]
fn append_dive_with_refill_happy_path_commits_reservation() {
    use crate::queue::{PlaybackEntry, PlaybackQueue, PlaybackReplacement, QueueOrigin};
    use crate::recommendations::dive::DiveState;

    let dive = test_dive_controller();
    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.config.use_infinite_dive = true;
        g.anchor_revision = 5;
    }
    push_buffered_candidate(&dive);

    let track: crate::sources::Track = serde_json::from_value(
        serde_json::json!({"id":"current-track", "title":"Current", "artist":"Cur", "duration_ms":1000}),
    )
    .unwrap();
    let queue = PlaybackQueue::new();
    queue
        .replace(
            0,
            PlaybackReplacement {
                entries: vec![PlaybackEntry {
                    id: "current-id".into(),
                    origin: QueueOrigin::Manual,
                    track,
                }],
                current_index: Some(0),
                exclusions: vec![],
            },
        )
        .unwrap();

    let result = tokio::runtime::Runtime::new().unwrap().block_on(async {
        super::append_dive_with_refill(&queue, &dive, Some("current-id"), false, || async {
            panic!("refill must not be called when a candidate exists");
        })
        .await
    });

    assert!(result.is_ok(), "expected Ok, got {:?}", result);
    let receipt = result.unwrap().unwrap();
    let state = receipt.state;
    assert_eq!(state.revision, 2);
    assert_eq!(state.entries.len(), 2);
    assert_eq!(state.entries[1].origin, QueueOrigin::Dive);
    assert_eq!(state.entries[1].track.id, "test:track-1");
    assert!(state
        .entries
        .iter()
        .any(|entry| entry.id == receipt.playback_entry_id));
    super::record_commit_exposure(&dive, state, &receipt.playback_entry_id).unwrap();
    // Buffer entry was consumed by finalization (removed from inner queue items)
    let g = dive.inner.lock().unwrap();
    assert!(!g.queue.items.iter().any(|e| e.entry_id == "buffer-entry-1"));
    assert_eq!(
        g.shown_keys,
        std::collections::HashSet::from([receipt.playback_entry_id])
    );
}

// C2.1 regression: map_reservation_error explicit classification

#[test]
fn map_reservation_error_lock_poisoned_returns_error() {
    let error = crate::recommendations::dive::controller::ReservationError::LockPoisoned;
    assert_eq!(
        super::map_reservation_error(error),
        Err(crate::queue::PlaybackQueueError::LockPoisoned)
    );
}

#[test]
fn map_reservation_error_already_reserved_returns_error() {
    let error = crate::recommendations::dive::controller::ReservationError::AlreadyReserved;
    assert_eq!(
        super::map_reservation_error(error),
        Err(crate::queue::PlaybackQueueError::ReservationBusy)
    );
}

#[test]
fn map_reservation_error_stale_variants_report_context_change() {
    for error in [
        crate::recommendations::dive::controller::ReservationError::StaleReservation,
        crate::recommendations::dive::controller::ReservationError::StaleAnchor,
        crate::recommendations::dive::controller::ReservationError::StaleGeneration,
    ] {
        assert_eq!(
            super::map_reservation_error(error),
            Err(crate::queue::PlaybackQueueError::DiveContextChanged)
        );
    }
}

#[test]
fn durable_append_error_ipc_shape() {
    use crate::queue::PlaybackQueueError;
    assert_eq!(
        serde_json::to_value(PlaybackQueueError::DurableEntryNeedsReconciliation {
            reservation_id: 7,
            playback_entry_id: "d".into(),
        })
        .unwrap(),
        serde_json::json!({
            "type": "durable_entry_needs_reconciliation", "reservation_id": 7, "playback_entry_id": "d",
        })
    );
}
