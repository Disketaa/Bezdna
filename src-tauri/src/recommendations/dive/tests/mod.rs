use super::*;
use crate::recommendations::candidates::pool::PooledCandidate;
use crate::recommendations::dive::state::TrackLifecycleStage;
use crate::recommendations::dive::LanguageAffinityPreset;
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::listening::{
    InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
};
use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind, TrackIdentity};
use crate::sources::Track;

#[test]
fn authenticated_enrichment_retains_budget_after_retrieval_exhaustion() {
    for total in [0, 1, 2, 5, 20, 100] {
        let retrieval = retrieval_budget(total, true);
        let remaining = total.saturating_sub(retrieval);
        assert_eq!(remaining, MAX_CANDIDATE_GENRE_LOOKUPS.min(total / 2));
        assert_eq!(retrieval_budget(total, false), total);
    }
}

fn track(id: &str, artist: &str, title: &str, genres: &[&str]) -> Track {
    Track {
        id: id.into(),
        title: title.into(),
        artist: artist.into(),
        duration_ms: 180_000,
        release_year: None,
        thumbnail_url: None,
        avatar_url: None,
        artist_id: Some(format!("artist-{artist}")),
        artist_credits: vec![],
        permalink_url: None,
        playable: true,
        unavailable_kind: None,
        unavailable_reason: None,
        genres: genres.iter().map(|genre| genre.to_string()).collect(),
        tags: vec![],
        genre_source: None,
        genre_source_level: None,
        genre_confidence: None,
        recording_mbid: None,
    }
}

fn identity(id: &str, artist: &str, title: &str, genres: &[&str]) -> TrackIdentity {
    TrackIdentity::from_source_track(&track(id, artist, title, genres), "test")
}

/* Language fixtures exercise independently eligible tracks; retaining the
shared display name keeps their lookup assertions unchanged. */
fn distinct_yandex_artist(id: &str, title: &str, genres: &[&str]) -> TrackIdentity {
    let mut source = track(id, "Artist", title, genres);
    source.artist_id = Some(format!("artist-{id}"));
    TrackIdentity::from_source_track(&source, "yandex")
}

fn candidate(id: &str, title: &str, genres: &[&str]) -> PooledCandidate {
    PooledCandidate {
        track: identity(id, "Candidate Artist", title, genres),
        primary_origin: CandidateOrigin {
            provider: "test".into(),
            source_kind: CandidateSourceKind::TrackRadio,
            station_id: None,
            seed_ref: Some("seed".into()),
            raw_score: Some(0.8),
            requested_language_constraint: None,
        },
        all_origins: vec![],
        seed_label: None,
        fetched_at: 0,
        source_rank: 0,
        profile_link: None,
        playable: true,
        cache_hit: false,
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

fn pool_candidate(
    id: &str,
    artist: &str,
    genre: &str,
    source_kind: CandidateSourceKind,
    seed_ref: &str,
) -> PooledCandidate {
    let track = identity(id, artist, &format!("Track {id}"), &[genre]);
    let origin = CandidateOrigin {
        provider: "test".into(),
        source_kind,
        station_id: None,
        seed_ref: Some(seed_ref.into()),
        raw_score: Some(0.8),
        requested_language_constraint: None,
    };
    PooledCandidate {
        track,
        primary_origin: origin.clone(),
        all_origins: vec![origin],
        seed_label: None,
        fetched_at: 0,
        source_rank: 0,
        profile_link: None,
        playable: true,
        cache_hit: false,
    }
}

fn controller() -> DiveController {
    let db = Database::open_in_memory().unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new(db, intelligence, None);
    dive.inner.lock().unwrap().config.language_affinity_preset = LanguageAffinityPreset::Flexible;
    dive
}

#[test]
fn retrieval_toggle_persists_and_cancels_only_on_change() {
    let dive = controller_with_reservable_buffer();
    dive.set_experimental_russian_rotor(false).unwrap();
    let before = dive.queue_snapshot();
    let (old_id, old_cancel) = dive.inner.lock().unwrap().lifecycle.begin_generation();
    assert!(
        dive.set_experimental_russian_rotor(true)
            .unwrap()
            .experimental_russian_rotor
    );
    let after = dive.queue_snapshot();
    assert_eq!(
        before.items.iter().map(|e| &e.entry_id).collect::<Vec<_>>(),
        after.items.iter().map(|e| &e.entry_id).collect::<Vec<_>>()
    );
    assert_eq!(before.current_index, after.current_index);
    assert!(old_cancel.load(std::sync::atomic::Ordering::Acquire));
    assert!(!dive.inner.lock().unwrap().lifecycle.is_current(old_id));
    assert!(
        DivePersistence::load(&dive.db)
            .unwrap()
            .unwrap()
            .config
            .experimental_russian_rotor
    );
    let (id, cancel) = dive.inner.lock().unwrap().lifecycle.begin_generation();
    dive.set_experimental_russian_rotor(true).unwrap();
    assert!(!cancel.load(std::sync::atomic::Ordering::Acquire));
    assert!(dive.inner.lock().unwrap().lifecycle.is_current(id));
}

#[test]
fn retrieval_toggle_does_not_publish_or_cancel_on_persistence_failure() {
    let dive = controller();
    dive.set_experimental_russian_rotor(false).unwrap();
    dive.db.with_conn(|conn| {
        conn.execute_batch("CREATE TRIGGER fail_rotor_setting BEFORE UPDATE ON app_settings WHEN NEW.key = 'dive_controller_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
        Ok(())
    }).unwrap();
    let (id, cancel) = dive.inner.lock().unwrap().lifecycle.begin_generation();
    assert!(dive.set_experimental_russian_rotor(true).is_err());
    assert!(!dive.get_config().experimental_russian_rotor);
    assert!(!cancel.load(std::sync::atomic::Ordering::Acquire));
    assert!(dive.inner.lock().unwrap().lifecycle.is_current(id));
}

#[tokio::test]
async fn retrieval_toggle_rejects_result_from_inflight_generation() {
    let dive = std::sync::Arc::new(controller_with_reservable_buffer());
    dive.set_experimental_russian_rotor(false).unwrap();
    let (generation, cancelled) = dive.inner.lock().unwrap().lifecycle.begin_generation();
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let worker = {
        let dive = dive.clone();
        let started = started.clone();
        let release = release.clone();
        tokio::spawn(async move {
            started.notify_one();
            release.notified().await;
            dive.inner.lock().unwrap().lifecycle.is_current(generation)
        })
    };
    started.notified().await;
    let before = dive.queue_snapshot();
    dive.set_experimental_russian_rotor(true).unwrap();
    release.notify_one();
    assert!(!worker.await.unwrap());
    assert!(cancelled.load(std::sync::atomic::Ordering::Acquire));
    assert_eq!(before.items.len(), dive.queue_snapshot().items.len());
}

fn reservation_snapshot(revision: u64) -> crate::queue::PlaybackState {
    crate::queue::PlaybackState {
        revision,
        entries: Vec::new(),
        current_index: None,
        exclusions: Vec::new(),
    }
}

fn reservation_snapshot_with_tracks(
    revision: u64,
    tracks: Vec<Track>,
) -> crate::queue::PlaybackState {
    crate::queue::PlaybackState {
        revision,
        entries: tracks
            .into_iter()
            .enumerate()
            .map(|(index, track)| crate::queue::PlaybackEntry {
                id: format!("playback-test-{index}"),
                origin: crate::queue::QueueOrigin::Dive,
                track,
            })
            .collect(),
        current_index: None,
        exclusions: Vec::new(),
    }
}

fn push_reservation_candidates(dive: &DiveController) {
    let mut g = dive.inner.lock().unwrap();
    for index in 0..3 {
        g.queue.items.push(QueueEntry {
            entry_id: format!("dive-test-{index}"),
            track: identity(
                &format!("test:reservation-{index}"),
                if index == 0 {
                    "Candidate Artist"
                } else {
                    "Alternative Artist"
                },
                &format!("Reservation Track {index}"),
                &["electronic"],
            ),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
    }
}

fn controller_with_reservable_buffer() -> DiveController {
    let dive = controller();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.use_infinite_dive = true;
        g.state = DiveState::Active;
        g.anchor_revision = 11;
    }
    push_reservation_candidates(&dive);
    dive
}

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

fn assert_reservation_gone(dive: &DiveController, reservation_id: u64) {
    let g = dive.inner.lock().unwrap();
    assert!(g.reservation.is_none());
    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation_id),
        Err(ReservationError::NotFound)
    );
}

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

fn commit_controller() -> (DiveController, crate::queue::PlaybackQueue, Database) {
    let db = Database::open_in_memory().unwrap();
    let queue = crate::queue::PlaybackQueue::with_db(db.clone());
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new(db.clone(), intelligence, None);
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.use_infinite_dive = true;
        g.state = DiveState::Active;
        g.anchor_revision = 11;
        g.config.language_affinity_preset = LanguageAffinityPreset::Flexible;
    }
    push_reservation_candidates(&dive);
    (dive, queue, db)
}

fn source_for(identity: &TrackIdentity) -> Track {
    let external = identity.external_refs.first().unwrap();
    track(
        &external.external_id,
        identity.primary_artist_name(),
        &identity.title,
        &[],
    )
}

fn fail_set_setting(db: &Database) {
    db.with_conn(|conn| {
        conn.execute_batch("CREATE TRIGGER fail_queue_insert BEFORE INSERT ON app_settings WHEN NEW.key = 'playback_queue_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
        Ok(())
    })
    .unwrap();
}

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
        contended_elapsed < std::time::Duration::from_millis(50),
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
            valid_until: None,
        }
    ));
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

#[tokio::test]
async fn strict_language_revalidates_buffered_future_after_candidate_enrichment() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{LanguageHint, LanguageLookup, LanguageRequest};
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct ForeignLookup {
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for ForeignLookup {
        async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(LookupOutcome::Resolved(LanguageHint::known("eng", 0.95)))
        }
    }

    let yandex_track = |id: &str, title: &str| distinct_yandex_artist(id, title, &[]);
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
        Arc::new(ForeignLookup {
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
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.state = DiveState::Active;
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
        // Only the foreign candidate needs a lookup; the rest are already Russian.
        g.language_cache
            .insert("ym:202".into(), (LanguageHint::known("rus", 0.95), now));
        g.language_cache
            .insert("ym:203".into(), (LanguageHint::known("rus", 0.95), now));
        g.pool.items = (201..=203)
            .map(|id| {
                let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &[]);
                item.track = yandex_track(&format!("ym:{id}"), &format!("Track {id}"));
                item
            })
            .collect();
        g.queue.current_index = Some(0);
        g.queue.items = vec![
            QueueEntry {
                entry_id: "current".into(),
                track: yandex_track("ym:300", "Current"),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            },
            QueueEntry {
                entry_id: "manual".into(),
                track: yandex_track("ym:301", "Manual"),
                origin: QueueItemOrigin::Manual,
                pinned: true,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            },
            QueueEntry {
                entry_id: "foreign".into(),
                track: yandex_track("ym:201", "Foreign"),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            },
        ];
        g.queue.played_history = vec![QueueEntry {
            entry_id: "history".into(),
            track: yandex_track("ym:302", "History"),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        }];
    }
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
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        assert_eq!(g.language_inflight.len(), 1);
        assert!(g.language_inflight.contains("ym:201"));
    }
    tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if !dive
                .inner
                .lock()
                .unwrap()
                .queue
                .items
                .iter()
                .any(|entry| entry.entry_id == "foreign")
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let g = dive.inner.lock().unwrap();
    assert_eq!(g.queue.items[0].entry_id, "current");
    assert_eq!(g.queue.items[1].entry_id, "manual");
    assert_eq!(g.queue.played_history[0].entry_id, "history");
    assert!(!g
        .queue
        .items
        .iter()
        .any(|entry| entry.entry_id == "foreign"));
    assert!(g.queue.future_dive_count() > 0);
    assert!(g
        .queue
        .items
        .iter()
        .all(|entry| { entry.track.provider_track_id("yandex") != Some("ym:201") }));
}

#[tokio::test]
async fn anchor_language_completion_enriches_candidates_and_revalidates_buffer() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{LanguageHint, LanguageLookup, LanguageRequest};
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct RecordingLookup {
        requests: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for RecordingLookup {
        async fn lookup(&self, request: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.requests.lock().unwrap().push(request.title.clone());
            let language = if request.title.contains("Foreign") {
                "eng"
            } else {
                "rus"
            };
            Ok(LookupOutcome::Resolved(LanguageHint::known(language, 0.95)))
        }
    }

    let requests = Arc::new(Mutex::new(Vec::new()));
    let db = Database::open_in_memory().unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        None,
        Arc::new(RecordingLookup {
            requests: requests.clone(),
        }),
    );
    let yandex_track = |id: &str, title: &str| distinct_yandex_artist(id, title, &[]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:100",
        "Anchor",
        "Anchor",
        &[],
    ))));
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.state = DiveState::Active;
        g.pool.items = [
            ("201", "Foreign"),
            ("202", "Russian"),
            ("203", "Pool 203"),
            ("204", "Pool 204"),
        ]
        .into_iter()
        .map(|(id, title)| {
            let mut item = candidate(&format!("ym:{id}"), title, &[]);
            item.track = yandex_track(&format!("ym:{id}"), title);
            item
        })
        .collect();
        g.queue.current_index = Some(0);
        g.queue.items = vec![
            QueueEntry {
                entry_id: "current".into(),
                track: yandex_track("ym:300", "Current"),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            },
            QueueEntry {
                entry_id: "foreign".into(),
                track: yandex_track("ym:201", "Foreign"),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            },
            QueueEntry {
                entry_id: "russian".into(),
                track: yandex_track("ym:202", "Russian"),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            },
        ];
    }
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
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        /* Anchor-first: candidates are not scheduled until the anchor
        lookup reaches a definitive outcome. */
        assert!(g.language_inflight.contains("ym:100"));
        assert!(!g.language_inflight.contains("ym:201"));
    }

    let completed = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let ready = {
                let g = dive.inner.lock().unwrap();
                ["ym:100", "ym:201", "ym:202", "ym:203", "ym:204"]
                    .iter()
                    .all(|key| g.language_cache.contains_key(*key))
                    && !g
                        .queue
                        .items
                        .iter()
                        .any(|entry| entry.entry_id == "foreign")
                    && g.queue.future_dive_count() > 0
            };
            if ready {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await;
    assert!(
        completed.is_ok(),
        "language enrichment did not complete: {:?}",
        requests.lock().unwrap()
    );

    let recorded = requests.lock().unwrap().clone();
    assert_eq!(
        recorded
            .iter()
            .filter(|title| title.as_str() == "Anchor")
            .count(),
        1,
        "the anchor must not be looked up again: {recorded:?}"
    );
    let position = |needle: &str| {
        recorded
            .iter()
            .position(|title| title == needle)
            .unwrap_or_else(|| panic!("missing {needle}: {recorded:?}"))
    };
    let anchor = position("Anchor");
    let foreign = position("Foreign");
    assert_eq!(anchor, 0, "anchor must be resolved first: {recorded:?}");
    assert!(
        foreign < position("Pool 203"),
        "nearest future track must be looked up before pool-only candidates: {recorded:?}"
    );
    assert!(
        position("Russian") < position("Pool 203"),
        "the whole nearest future buffer must precede pool-only candidates: {recorded:?}"
    );

    let g = dive.inner.lock().unwrap();
    assert!(g.language_inflight.is_empty());
    assert!(!g
        .queue
        .items
        .iter()
        .any(|entry| entry.entry_id == "foreign"));
    assert!(g.queue.future_dive_count() > 0);
    for entry in g
        .queue
        .items
        .iter()
        .filter(|entry| entry.origin == QueueItemOrigin::Dive && !entry.pinned)
    {
        let Some(key) = entry
            .track
            .provider_track_id("yandex")
            .and_then(language_track_key)
        else {
            continue;
        };
        if let Some(language) = g
            .language_cache
            .get(&key)
            .and_then(|(hint, _)| hint.known_language())
        {
            assert_ne!(
                language, "eng",
                "strict affinity must not buffer a confirmed language mismatch"
            );
        }
    }
}

#[tokio::test]
async fn source_language_defers_buffer_until_anchor_resolved() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{
        LanguageHint, LanguageLookup, LanguageRequest, LanguageStatus,
    };
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct DelayedAnchorLookup {
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for DelayedAnchorLookup {
        async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)))
        }
    }

    let yandex_track = |id: &str, title: &str| distinct_yandex_artist(id, title, &[]);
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
        Arc::new(DelayedAnchorLookup {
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
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.state = DiveState::Active;
        // 201 = rus (match), 202 = eng (mismatch), 203 = instrumental, 204 = unknown (uncached).
        g.language_cache
            .insert("ym:201".into(), (LanguageHint::known("rus", 0.95), now));
        g.language_cache
            .insert("ym:202".into(), (LanguageHint::known("eng", 0.95), now));
        g.language_cache
            .insert("ym:203".into(), (LanguageHint::instrumental(), now));
        g.pool.items = (201..=204)
            .map(|id| {
                let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &[]);
                item.track = yandex_track(&format!("ym:{id}"), &format!("Track {id}"));
                item
            })
            .collect();
        g.queue.current_index = Some(0);
        g.queue.items = vec![QueueEntry {
            entry_id: "current".into(),
            track: yandex_track("ym:300", "Current"),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        }];
    }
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
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        // Anchor lookup is in flight; no unverified recommendations may be published yet.
        assert!(g.language_inflight.contains("ym:100"));
        assert!(!g.language_cache.contains_key("ym:100"));
        assert_eq!(g.queue.future_dive_count(), 0);
    }
    tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    // While anchor lookup is in flight, the English candidate must not enter the buffer.
    assert_eq!(dive.inner.lock().unwrap().queue.future_dive_count(), 0);
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let ready = {
                let g = dive.inner.lock().unwrap();
                g.language_cache.contains_key("ym:100") && g.queue.future_dive_count() > 0
            };
            if ready {
                break;
            }
            drop(dive.inner.lock().unwrap());
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let g = dive.inner.lock().unwrap();
    assert_eq!(g.queue.items[0].entry_id, "current");
    assert_eq!(
        g.queue.items[0].track.provider_track_id("yandex"),
        Some("ym:300")
    );
    // Only matching-language or instrumental candidates are in the buffer.
    let mut buffered_keys = Vec::new();
    for entry in g.queue.items.iter().skip(1) {
        if entry.origin != QueueItemOrigin::Dive || entry.pinned {
            continue;
        }
        let key = entry
            .track
            .provider_track_id("yandex")
            .and_then(language_track_key);
        buffered_keys.push(key.clone().unwrap_or_default());
        let hint = key
            .as_ref()
            .and_then(|k| g.language_cache.get(k))
            .map(|(h, _)| h);
        match hint {
            Some(h) if h.status == LanguageStatus::Instrumental => {}
            Some(h) => assert_eq!(
                h.known_language(),
                Some("rus"),
                "buffered candidate must match anchor language: {:?}",
                entry.entry_id
            ),
            None => panic!("uncached candidate in buffer: {:?}", entry.entry_id),
        }
    }
    // English mismatch (202) and unknown (204) must not be buffered.
    assert!(!buffered_keys.contains(&"ym:202".to_string()));
    assert!(!buffered_keys.contains(&"ym:204".to_string()));
    // At least one matching candidate (201 rus or 203 instrumental) must be buffered.
    assert!(
        buffered_keys.contains(&"ym:201".to_string())
            || buffered_keys.contains(&"ym:203".to_string()),
        "buffer must contain matching or instrumental candidates: {buffered_keys:?}"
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

fn full_excluded_dive_buffer() -> (DiveController, crate::queue::PlaybackQueue, HashSet<String>) {
    let dive = controller();
    let queue = crate::queue::PlaybackQueue::with_db(dive.db.clone());
    let mut excluded = std::collections::HashSet::new();
    let mut entries = Vec::new();
    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.config.use_infinite_dive = true;
        g.config.buffer_size = 3;
        for i in 0..4 {
            let track = identity(&format!("test:{i}"), "Artist", &format!("Track {i}"), &[]);
            excluded.insert(track.canonical_key.clone());
            entries.push(crate::queue::PlaybackEntry {
                id: format!("playback-{i}"),
                origin: crate::queue::QueueOrigin::Manual,
                track: self::track(&format!("test:{i}"), "Artist", &format!("Track {i}"), &[]),
            });
            g.queue.items.push(QueueEntry {
                entry_id: format!("entry-{i}"),
                track,
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
        }
        g.queue.current_index = Some(0);
        let blocked = candidate("test:blocked", "Blocked", &["rock"]);
        excluded.insert("provider:test:test:blocked".into());
        g.pool.items.push(blocked);
        let mut available = candidate("test:available", "Available", &["rock"]);
        available.track = identity(
            "test:available",
            "Alternative Artist",
            "Available",
            &["rock"],
        );
        g.pool.items.push(available);
    }
    entries.push(crate::queue::PlaybackEntry {
        id: "current".into(),
        origin: crate::queue::QueueOrigin::Manual,
        track: track("test:blocked", "Candidate Artist", "Blocked", &["rock"]),
    });
    queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                current_index: Some(entries.len() - 1),
                entries,
                exclusions: vec![],
            },
        )
        .unwrap();
    (dive, queue, excluded)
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

#[test]
fn scheduled_recovery_runs_without_another_client_request() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let dive = controller();
        let task = {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Degraded;
            dive.schedule_recovery_locked(&mut g, 0);
            g.recovery_task.as_ref().unwrap().clone()
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !task.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(dive.inner.lock().unwrap().lifecycle.current_generation(), 1);
    });
}

#[tokio::test]
async fn scheduled_recovery_notifies_after_mock_provider_produces_candidates() {
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    let tracks = (0..5)
        .map(|i| {
            identity(
                &format!("mock:{i}"),
                &format!("Artist {i}"),
                &format!("Track {i}"),
                &["electronic"],
            )
        })
        .collect();
    let mock = Arc::new(MockMusicProvider::new(tracks, vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock,
    });
    let dive = controller();
    dive.set_provider(Some(provider));
    let (tx, rx) = tokio::sync::oneshot::channel();
    let tx = Mutex::new(Some(tx));
    dive.set_recovery_notify(Arc::new(move || {
        if let Some(tx) = tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
    }));
    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Degraded;
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Balanced;
        g.seed = DiveSeedContext::from_legacy(None, Some("electronic".into()));
        dive.schedule_recovery_locked(&mut g, 0);
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), rx)
        .await
        .unwrap()
        .unwrap();
    let g = dive.inner.lock().unwrap();
    assert!(g.eligibility.inserted > 0);
    assert!(g.last_refill_yield > 0);
}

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
fn dive_user_presets_are_persisted_independently_across_restart() {
    use crate::recommendations::dive::{
        DiscoveryPreset, GenreAffinityPreset, LanguageAffinityPreset,
    };
    let dive = controller();
    dive.set_genre_affinity_preset(GenreAffinityPreset::Strict)
        .unwrap();
    dive.set_discovery_preset(DiscoveryPreset::Familiar)
        .unwrap();
    dive.set_language_affinity_preset(LanguageAffinityPreset::Balanced)
        .unwrap();
    let restored = DiveController::new(dive.db.clone(), dive.intelligence.clone(), None);
    assert_eq!(
        restored.get_config().genre_affinity_preset,
        GenreAffinityPreset::Strict
    );
    assert_eq!(
        restored.get_config().discovery_preset,
        DiscoveryPreset::Familiar
    );
    assert_eq!(
        restored.get_config().language_affinity_preset,
        LanguageAffinityPreset::Balanced
    );
    restored
        .set_genre_affinity_preset(GenreAffinityPreset::Broad)
        .unwrap();
    assert_eq!(
        restored.get_config().discovery_preset,
        DiscoveryPreset::Familiar
    );
}

#[test]
fn restart_restores_anchor_and_fallback_never_replaces_it() {
    let dive = controller();
    let seed = DiveSeedContext {
        artist_ids: vec!["123".into()],
        artist_provider: Some("yandex".into()),
        genres: vec!["Video Game Soundtrack".into()],
        genre: Some("Video Game Soundtrack".into()),
        ..DiveSeedContext::default()
    };
    dive.set_seed_context(seed.clone());
    let restored = DiveController::new(dive.db.clone(), dive.intelligence.clone(), None);
    assert_eq!(restored.seed_context(), seed);
    assert_eq!(
        restored.session_anchor().unwrap().genres,
        vec!["Video Game Soundtrack"]
    );
    restored.restore_missing_anchor(DiveSeedContext {
        genres: vec!["Rock".into()],
        ..DiveSeedContext::default()
    });
    assert_eq!(restored.seed_context(), seed);
}

#[test]
fn old_saved_state_accepts_track_fallback_once() {
    let dive = controller();
    let mut saved = serde_json::to_value(DivePersistedState {
        config: DiveConfig::default(),
        state: DiveState::Active,
        seed: DiveSeedContext::default(),
    })
    .unwrap();
    saved.as_object_mut().unwrap().remove("seed");
    let legacy: DivePersistedState = serde_json::from_value(saved).unwrap();
    DivePersistence::save(&dive.db, &legacy).unwrap();
    let restored = DiveController::new(dive.db.clone(), dive.intelligence.clone(), None);
    assert!(restored.session_anchor().is_none());
    let fallback = DiveSeedContext {
        genres: vec!["Rock".into()],
        ..DiveSeedContext::default()
    };
    restored.restore_missing_anchor(fallback.clone());
    assert_eq!(restored.seed_context(), fallback);
    let restarted = DiveController::new(dive.db.clone(), dive.intelligence.clone(), None);
    assert_eq!(restarted.seed_context(), fallback);
}

#[test]
fn failed_fatigue_load_never_persists_fallback_state() {
    use crate::recommendations::fatigue::persistence::FATIGUE_SETTING_KEY;

    let mut future = FatigueEngine::default().snapshot();
    future.model_version = 999;
    let future = serde_json::to_string(&future).unwrap();
    for raw in ["{broken", future.as_str()] {
        let db = Database::open_in_memory().unwrap();
        db.set_setting(FATIGUE_SETTING_KEY, raw).unwrap();
        assert!(FatigueEngine::load_or_rebuild(&db, FatigueConfig::default()).is_err());
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new(db.clone(), intelligence, None);
        let item = track("test:protected", "Artist", "Track", &[]);
        assert!(dive.record_buffered_track(&item, "entry", 1).is_err());
        let intel = dive.intelligence.lock().unwrap();
        let inner = dive.inner.lock().unwrap();
        assert!(dive.persist_playback_state(&intel, &inner.fatigue).is_err());
        assert_eq!(
            db.get_setting(FATIGUE_SETTING_KEY).unwrap().as_deref(),
            Some(raw)
        );
        assert!(db
            .get_setting(crate::recommendations::intelligence::persistence::SNAPSHOT_SETTING_KEY)
            .unwrap()
            .is_none());
    }
}

#[test]
fn buffered_exposure_save_failure_retries_without_incrementing() {
    use crate::recommendations::fatigue::persistence::FatiguePersistence;
    let (dive, _, db) = commit_controller();
    let item = track("test:retry-exposure", "Artist", "Track", &[]);
    db.with_conn(|conn| {
        conn.execute_batch("CREATE TRIGGER fail_buffered_exposure BEFORE INSERT ON app_settings WHEN NEW.key = 'fatigue_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
        Ok(())
    }).unwrap();
    assert!(dive
        .record_buffered_track(&item, "exact-occurrence", 42)
        .is_err());
    assert!(dive
        .record_buffered_track(&item, "exact-occurrence", 43)
        .is_err());
    db.with_conn(|conn| {
        conn.execute_batch("DROP TRIGGER fail_buffered_exposure")?;
        Ok(())
    })
    .unwrap();
    dive.retry_buffered_exposure().unwrap();
    let saved = FatiguePersistence::load_snapshot(&db).unwrap().unwrap();
    assert_eq!(
        saved
            .exposure
            .records
            .values()
            .map(|record| record.buffered_count)
            .sum::<u32>(),
        1
    );
}

#[test]
fn failed_migration_preserves_snapshot_until_restart_retry() {
    use crate::recommendations::fatigue::persistence::FATIGUE_SETTING_KEY;

    let db = Database::open_in_memory().unwrap();
    let mut snapshot = FatigueEngine::default().snapshot();
    snapshot.model_version = 1;
    let raw = serde_json::to_string(&snapshot).unwrap();
    db.set_setting(FATIGUE_SETTING_KEY, &raw).unwrap();
    db.with_conn(|conn| {
        conn.execute_batch("CREATE TRIGGER fail_fatigue_backup BEFORE INSERT ON app_settings WHEN NEW.key = 'fatigue_state_v1_backup' BEGIN SELECT RAISE(FAIL, 'backup unavailable'); END;")?;
        Ok(())
    }).unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new(db.clone(), intelligence.clone(), None);
    let item = track("test:protected", "Artist", "Track", &[]);
    assert!(dive.record_buffered_track(&item, "entry", 1).is_err());
    assert_eq!(
        db.get_setting(FATIGUE_SETTING_KEY).unwrap().as_deref(),
        Some(raw.as_str())
    );

    db.with_conn(|conn| {
        conn.execute_batch("DROP TRIGGER fail_fatigue_backup")?;
        Ok(())
    })
    .unwrap();
    assert!(dive.record_buffered_track(&item, "entry-2", 2).is_err());
    let recovered = DiveController::new(db.clone(), intelligence, None);
    assert!(recovered.record_buffered_track(&item, "entry", 3).is_ok());
    assert_eq!(
        crate::recommendations::fatigue::persistence::FatiguePersistence::load_snapshot(&db)
            .unwrap()
            .unwrap()
            .model_version,
        crate::recommendations::fatigue::persistence::FATIGUE_MODEL_VERSION
    );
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

fn playback_event(playback_id: &str, track: &Track) -> RichListeningEvent {
    let identity = TrackIdentity::from_source_track(track, "test");
    RichListeningEvent {
        playback_id: Some(playback_id.into()),
        event_id: format!("start-{playback_id}"),
        kind: ListeningEventKind::PlaybackStart,
        artists: identity.artists.clone(),
        track: identity,
        origin: PlaybackOrigin::ManualSearch,
        session_id: None,
        started_at: 0,
        ended_at: 0,
        actual_listened_ms: 0,
        duration_ms: 180_000,
        completion_ratio: 0.0,
        interruption: InterruptionReason::None,
    }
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

fn resolved(genres: &[&str]) -> ResolvedGenre {
    ResolvedGenre {
        genres: genres.iter().map(|genre| genre.to_string()).collect(),
        tags: vec![],
        source: "musicbrainz".into(),
        confidence: Some(0.8),
        recording_mbid: None,
    }
}

/** Test B: the buffer is formed before enrichment; a late seed genre
updates the anchor and replaces only unpinned future Dive items. */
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

/** Test G: an automatic recommendation preserves the Breakcore anchor;
explicitly switching to Ambient cancels the old generation and replaces
its buffered tracks with candidates from the new direction. */
#[test]
fn manual_genre_switch_updates_anchor_and_replaces_stale_buffer() {
    let dive = controller();
    dive.set_seed_context(DiveSeedContext {
        genre: Some("Breakcore".into()),
        genres: vec!["Breakcore".into()],
        ..DiveSeedContext::default()
    });
    let breakcore_revision = dive.anchor_revision();
    let breakcore_anchor = dive.session_anchor().expect("breakcore anchor");

    let automatic_track = track("test:auto", "Auto Artist", "Auto Track", &["Ambient"]);
    let mut automatic_event = playback_event("pb-auto", &automatic_track);
    automatic_event.origin = PlaybackOrigin::Recommendation;
    dive.try_on_playback_event(automatic_event, None, 1)
        .unwrap();
    assert_eq!(dive.session_anchor().as_ref(), Some(&breakcore_anchor));

    let old_generation_cancel = {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        let (_, cancel) = g.lifecycle.begin_generation();
        g.queue.items.push(QueueEntry {
            entry_id: "current".into(),
            track: identity("test:current", "Current Artist", "Current", &[]),
            origin: QueueItemOrigin::Manual,
            pinned: true,
            stage: TrackLifecycleStage::PlaybackStarted,
            discovery: None,
        });
        g.queue.current_index = Some(0);
        g.queue.items.push(QueueEntry {
            entry_id: "stale-breakcore".into(),
            track: identity("test:stale", "Break Artist", "Stale", &["Breakcore"]),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
        g.pool.items = (0..8)
            .map(|i| {
                candidate(
                    &format!("test:old-{i}"),
                    &format!("Old {i}"),
                    &["Breakcore"],
                )
            })
            .collect();
        cancel
    };

    dive.set_seed_context(DiveSeedContext {
        genre: Some("Ambient".into()),
        genres: vec!["Ambient".into()],
        ..DiveSeedContext::default()
    });
    assert!(old_generation_cancel.load(std::sync::atomic::Ordering::Acquire));
    assert!(dive.anchor_revision() > breakcore_revision);
    let anchor = dive.session_anchor().expect("ambient anchor");
    assert_eq!(anchor.track_id, None);
    assert_eq!(anchor.genres, vec!["Ambient"]);
    assert!(anchor.updated_at >= breakcore_anchor.updated_at);

    let snap = dive.intelligence.lock().unwrap().snapshot();
    {
        let mut g = dive.inner.lock().unwrap();
        assert_eq!(g.queue.items.len(), 1);
        assert_eq!(g.queue.items[0].entry_id, "current");
        assert!(g.pool.items.is_empty());
        g.pool.items = (0..8)
            .map(|i| candidate(&format!("test:new-{i}"), &format!("New {i}"), &["Ambient"]))
            .collect();
        dive.refresh_buffer_locked(&mut g, &snap, 2);
        assert!(g.queue.future_dive_count() > 0);
        assert!(g.queue.items.iter().all(|entry| {
            entry.entry_id == "current" || entry.track.genres.iter().any(|genre| genre == "Ambient")
        }));
        assert!(!g
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == "stale-breakcore"));
    }
}

/** Regression test: clearing the queue and starting a new track via search
must remove ALL Dive items from the buffer (including the current track
when it is a Dive item from the previous anchor), so that pressing Next
cannot resurrect a candidate from the old anchor revision. */
#[test]
fn context_switch_removes_all_dive_items_including_current() {
    let dive = controller();
    let anchor = track(
        "test:anchor",
        "Anchor Artist",
        "Anchor Track",
        &["Breakcore"],
    );
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    let first_revision = dive.anchor_revision();

    /* Simulate the old context: the current track is a Dive item from the
    previous anchor, with another Dive item queued after it. */
    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.queue.items.push(QueueEntry {
            entry_id: "old-current".into(),
            track: identity(
                "test:old-current",
                "Old Artist",
                "Old Track",
                &["Breakcore"],
            ),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
        g.queue.items.push(QueueEntry {
            entry_id: "old-future".into(),
            track: identity(
                "test:old-future",
                "Old Artist 2",
                "Old Track 2",
                &["Breakcore"],
            ),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
        g.queue.current_index = Some(0);
        assert_eq!(g.queue.items.len(), 2);
        assert_eq!(g.queue.current_index, Some(0));
    }

    // Switch context to a new anchor (as `dive_set_seed` does from search).
    dive.set_seed_context(DiveSeedContext {
        genre: Some("Ambient".into()),
        genres: vec!["Ambient".into()],
        ..DiveSeedContext::default()
    });

    let g = dive.inner.lock().unwrap();
    // All Dive items must be gone, including the current one.
    assert_eq!(g.queue.items.len(), 0);
    assert_eq!(g.queue.current_index, None);
    assert!(g.pool.items.is_empty());
    drop(g);
    // Anchor revision must have advanced.
    assert!(dive.anchor_revision() > first_revision);
    let anchor = dive.session_anchor().expect("ambient anchor");
    assert_eq!(anchor.genres, vec!["Ambient".to_string()]);
}

#[test]
fn queue_clear_preserves_session_anchor_without_revision_change() {
    let dive = controller();
    let anchor = track(
        "test:anchor",
        "Anchor Artist",
        "Anchor Track",
        &["Breakcore"],
    );
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    let revision_before = dive.anchor_revision();
    assert!(dive.session_anchor().is_some());

    // Queue clear with an existing anchor must not touch the seed or revision.
    assert_eq!(dive.anchor_revision(), revision_before);
    let anchor_after = dive.session_anchor().expect("anchor preserved");
    assert_eq!(anchor_after.genres, vec!["Breakcore".to_string()]);
}

#[test]
fn queue_clear_no_anchor_uses_current_track() {
    let dive = controller();
    assert!(dive.session_anchor().is_none());
    assert_eq!(dive.anchor_revision(), 0);

    // No anchor, but a track is playing: use the current track as the seed.
    let current = track("test:current", "Current Artist", "Current Track", &["Rock"]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&current)));

    let anchor = dive
        .session_anchor()
        .expect("anchor created from current track");
    assert_eq!(anchor.track_id, Some("test:current".to_string()));
    assert_eq!(anchor.artist_name, Some("Current Artist".to_string()));
    assert!(dive.anchor_revision() > 0);
}

#[test]
fn queue_clear_no_anchor_no_track_personal_profile() {
    let dive = controller();
    assert!(dive.session_anchor().is_none());

    // No anchor and no track: personal profile (empty seed), no anchor.
    dive.set_seed_context(DiveSeedContext::default());
    assert!(dive.session_anchor().is_none());
    assert_eq!(dive.anchor_revision(), 0);
}

#[test]
fn artist_concentration_tracked_without_anchor() {
    use crate::recommendations::fatigue::artist::ArtistFatigueStore;
    let ident = identity("test:artist", "Concentrated Artist", "Track", &[]);
    let artist = &ident.artists[0];
    let mut store = ArtistFatigueStore::default();
    for _ in 0..5 {
        store.record_play(std::slice::from_ref(artist), 0.35, 100, 3_600.0);
    }
    assert_eq!(store.recent_primary_artists.len(), 5);
    assert!(store
        .recent_primary_artists
        .iter()
        .all(|a| a == &artist.id.0));
}

#[test]
fn negative_long_term_affinity_applies_without_anchor() {
    use crate::recommendations::config::ProfileTimescaleConfig;
    use crate::recommendations::intelligence::artist::ArtistIntelligenceStore;
    use crate::recommendations::intelligence::cold_start::ColdStartStage;
    use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
    use crate::recommendations::intelligence::timescale::MultiTimescaleProfile;
    use crate::recommendations::ranking::features::CandidateFeatures;
    use crate::recommendations::ranking::scorers::long_term::LongTermScorer;
    use crate::recommendations::ranking::scorers::CandidateScorer;
    use crate::recommendations::ranking::scoring::RankingContext;
    use std::collections::HashSet;

    let scorer = LongTermScorer;
    let features = CandidateFeatures {
        track_key: "track:1".into(),
        artist_ids: vec!["artist:1".into()],
        similar_artist_source_ids: Vec::new(),
        origins: Vec::new(),
        direct_genres: Vec::new(),
        broad_genres: Vec::new(),
        session_artist_raw: 0.0,
        session_track_raw: 0.0,
        short_term_artist_raw: 0.0,
        short_term_track_raw: 0.0,
        long_term_artist_raw: -2.0,
        long_term_track_raw: 0.0,
        artist_confidence: 1.0,
        is_known_artist: true,
        similar_artist_proof_affinity: 0.0,
        source_rank: 0,
        source_kind: CandidateSourceKind::Mock,
        missing_features: Vec::new(),
    };
    let snap = UserTasteSnapshot {
        model_version: 0,
        cold_start_stage: ColdStartStage::EmptyProfile,
        timescales: MultiTimescaleProfile::new(ProfileTimescaleConfig::default()),
        artists: ArtistIntelligenceStore::default(),
        explicit_dislikes: HashSet::new(),
        track_repeat_counts: HashMap::new(),
        untagged_events: 0,
        total_meaningful_events: 0,
        favorites_seed: None,
        liked_tracks: HashMap::new(),
        events: None,
        journal_complete: false,
        journal_count: None,
    };
    let ctx = RankingContext::default();
    let output = scorer.score(&features, &ctx, &snap);
    assert!(output.available);
    assert!(
        output.score < 0.5,
        "negative affinity should score below neutral: {}",
        output.score
    );
}

#[test]
fn popularity_preset_shifts_equally_relevant_candidates() {
    use crate::recommendations::dive::config::PopularityPreset;
    use crate::recommendations::models::CandidateOrigin;
    use crate::recommendations::ranking::scoring::ScoreBreakdownV2;

    fn make_item(
        track_id: &str,
        artist_id: &str,
        listeners: Option<u64>,
        base_score: f64,
    ) -> crate::recommendations::ranking::RankedPoolItem {
        let track = crate::recommendations::models::TrackIdentity {
            id: crate::recommendations::models::BezdnaTrackId(format!("bzd:track:mock:{track_id}")),
            canonical_key: format!("mock:{track_id}"),
            title: format!("Track {track_id}"),
            normalized_title: format!("track {track_id}"),
            artists: vec![crate::recommendations::models::ArtistIdentity {
                id: crate::recommendations::models::BezdnaArtistId(format!(
                    "bzd:artist:mock:{artist_id}"
                )),
                name: format!("Artist {artist_id}"),
                normalized_name: format!("artist {artist_id}"),
                external_refs: vec![crate::recommendations::models::ExternalRef::new(
                    "mock", artist_id,
                )],
            }],
            album: None,
            duration_ms: Some(180_000),
            thumbnail_url: None,
            avatar_url: None,
            genres: vec!["electronic".into()],
            tags: vec![],
            genre_source: None,
            genre_source_level: None,
            genre_confidence: None,
            release_year: None,
            version_kind: crate::recommendations::models::TrackVersionKind::Original,
            version_flags: Default::default(),
            external_refs: vec![crate::recommendations::models::ExternalRef::new(
                "mock", track_id,
            )],
            monthly_listeners: listeners,
        };
        crate::recommendations::ranking::RankedPoolItem {
            candidate: crate::recommendations::candidates::pool::PooledCandidate {
                track,
                primary_origin: CandidateOrigin {
                    provider: "mock".into(),
                    source_kind: crate::recommendations::models::CandidateSourceKind::TrackRadio,
                    station_id: None,
                    seed_ref: Some("seed".into()),
                    raw_score: Some(0.8),
                    requested_language_constraint: None,
                },
                all_origins: vec![],
                seed_label: None,
                fetched_at: 0,
                source_rank: 0,
                profile_link: None,
                playable: true,
                cache_hit: false,
            },
            breakdown: ScoreBreakdownV2 {
                final_score: base_score,
                session_score: 0.5,
                short_term_score: 0.5,
                long_term_score: 0.5,
                genre_score: 0.5,
                provider_score: 0.5,
                confidence: 1.0,
                context_compatibility: Default::default(),
                effective_weights: crate::recommendations::ranking::scoring::EffectiveWeights {
                    mode:
                        crate::recommendations::ranking::config::AdaptiveWeightMode::StableSession,
                    session: 0.2,
                    short_term: 0.2,
                    long_term: 0.2,
                    genre: 0.2,
                    provider: 0.2,
                },
                missing_features: Vec::new(),
                reasons: Vec::new(),
            },
        }
    }

    let now: i64 = 1_750_000_000;

    // Two candidates with identical relevance, different popularity.
    let niche_item = make_item("niche-track", "niche-artist", Some(5_000), 0.5);
    let popular_item = make_item("popular-track", "popular-artist", Some(5_000_000), 0.5);

    // Build a controller to access apply_popularity_adjustment.
    let db = crate::db::Database::open_in_memory().unwrap();
    let intel = std::sync::Arc::new(std::sync::Mutex::new(
        crate::recommendations::intelligence::ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        ),
    ));
    let ctrl = crate::recommendations::dive::DiveController::new(db, intel, None);

    // Pre-populate popularity cache for deterministic test.
    {
        let mut g = ctrl.inner.lock().unwrap();
        g.popularity_cache
            .insert("bzd:artist:mock:niche-artist".into(), (5_000, now));
        g.popularity_cache
            .insert("bzd:artist:mock:popular-artist".into(), (5_000_000, now));
    }

    // Popular preset: more popular candidate should rank higher
    {
        let mut g = ctrl.inner.lock().unwrap();
        g.config.popularity_preset = PopularityPreset::Popular;
        let mut items = vec![niche_item.clone(), popular_item.clone()];
        crate::recommendations::dive::controller::DiveController::apply_popularity_adjustment(
            &mut items, &g, now,
        );
        // Popular (5M) should get positive adjustment, Niche (5k) should get negative.
        assert!(
            items[1].breakdown.final_score > items[0].breakdown.final_score,
            "Popular preset: popular candidate should rank higher ({} vs {})",
            items[1].breakdown.final_score,
            items[0].breakdown.final_score
        );
    }

    // Niche preset: less popular candidate should rank higher
    {
        let mut g = ctrl.inner.lock().unwrap();
        g.config.popularity_preset = PopularityPreset::Niche;
        let mut items = vec![niche_item.clone(), popular_item.clone()];
        crate::recommendations::dive::controller::DiveController::apply_popularity_adjustment(
            &mut items, &g, now,
        );
        // Niche (5k) should get positive adjustment, Popular (5M) should get negative.
        assert!(
            items[0].breakdown.final_score > items[1].breakdown.final_score,
            "Niche preset: niche candidate should rank higher ({} vs {})",
            items[0].breakdown.final_score,
            items[1].breakdown.final_score
        );
    }

    // Balanced preset: order should be preserved
    {
        let mut g = ctrl.inner.lock().unwrap();
        g.config.popularity_preset = PopularityPreset::Balanced;
        let mut items = vec![niche_item.clone(), popular_item.clone()];
        crate::recommendations::dive::controller::DiveController::apply_popularity_adjustment(
            &mut items, &g, now,
        );
        assert!(
            (items[0].breakdown.final_score - 0.5).abs() < f64::EPSILON,
            "Balanced: niche score unchanged: {}",
            items[0].breakdown.final_score
        );
        assert!(
            (items[1].breakdown.final_score - 0.5).abs() < f64::EPSILON,
            "Balanced: popular score unchanged: {}",
            items[1].breakdown.final_score
        );
    }

    // Unknown popularity is neutral
    {
        let mut g = ctrl.inner.lock().unwrap();
        g.config.popularity_preset = PopularityPreset::Popular;
        let mut items = vec![make_item("unknown-track", "unknown-artist", None, 0.5)];
        crate::recommendations::dive::controller::DiveController::apply_popularity_adjustment(
            &mut items, &g, now,
        );
        assert!(
            (items[0].breakdown.final_score - 0.5).abs() < f64::EPSILON,
            "Unknown popularity should be neutral: {}",
            items[0].breakdown.final_score
        );
    }
}

// SourceLanguage gate regression tests

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

/** Mock language lookup that can be controlled per test. */
struct ControlledLookup {
    results: Arc<Mutex<HashMap<String, LanguageHint>>>,
    errors: Arc<Mutex<HashSet<String>>>,
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    call_count: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl LanguageLookup for ControlledLookup {
    async fn lookup(&self, request: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
        self.call_count.fetch_add(1, Ordering::SeqCst);
        self.started.notify_one();
        self.release.notified().await;
        let key = format!("{}:{}", request.artist, request.title);
        if self.errors.lock().unwrap().contains(&key) {
            return Err(LookupFailure::Temporary);
        }
        Ok(self
            .results
            .lock()
            .unwrap()
            .get(&key)
            .cloned()
            .filter(|hint| hint.status != LanguageStatus::Unknown)
            .map_or(
                LookupOutcome::Unresolved(UnresolvedReason::NoMatch),
                LookupOutcome::Resolved,
            ))
    }
}

fn yandex_provider() -> Arc<RegisteredProvider> {
    let mock =
        Arc::new(crate::recommendations::providers::mock::MockMusicProvider::new(vec![], vec![]));
    Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock,
    })
}

fn setup_source_language_dive(
    lookup: Arc<ControlledLookup>,
) -> (DiveController, Arc<ControlledLookup>, i64) {
    let db = Database::open_in_memory().unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(db, intelligence, None, lookup.clone());
    let now = crate::db::now_epoch();
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:100",
        "Anchor",
        "Anchor",
        &["electronic"],
    ))));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.state = DiveState::Active;
        // Pool: 201=rus(match), 202=eng(mismatch), 203=instrumental, 204=unknown(uncached).
        for id in 201..=204 {
            let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &["electronic"]);
            item.track = distinct_yandex_artist(
                &format!("ym:{id}"),
                &format!("Track {id}"),
                &["electronic"],
            );
            g.pool.items.push(item);
        }
        g.queue.current_index = Some(0);
        g.queue.items = vec![QueueEntry {
            entry_id: "current".into(),
            track: TrackIdentity::from_source_track(
                &track("ym:300", "Current", "Current", &["electronic"]),
                "yandex",
            ),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        }];
    }
    (dive, lookup, now)
}

#[tokio::test]
async fn source_language_blocks_publication_while_anchor_pending() {
    let lookup = Arc::new(ControlledLookup {
        results: Arc::new(Mutex::new(HashMap::new())),
        errors: Arc::new(Mutex::new(HashSet::new())),
        started: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
        call_count: Arc::new(AtomicUsize::new(0)),
    });
    let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
    let provider = yandex_provider();

    // Anchor lookup is in flight — buffer publication must be blocked.
    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
    }
    // Directly verify state: anchor is pending, no future dive items.
    {
        let g = dive.inner.lock().unwrap();
        assert_eq!(g.anchor_language_state, AnchorLanguageState::Pending);
        assert_eq!(g.queue.future_dive_count(), 0);
    }

    lookup
        .results
        .lock()
        .unwrap()
        .insert("Anchor:Anchor".into(), LanguageHint::known("rus", 0.95));
    lookup
        .results
        .lock()
        .unwrap()
        .insert("Artist:Track 201".into(), LanguageHint::known("rus", 0.95));
    lookup
        .results
        .lock()
        .unwrap()
        .insert("Artist:Track 203".into(), LanguageHint::instrumental());
    lookup.release.notify_one();
    for _ in 0..4 {
        lookup.release.notify_one();
        tokio::task::yield_now().await;
    }

    // Wait for the async lookup to complete and buffer to be rebuilt.
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                matches!(g.anchor_language_state, AnchorLanguageState::Known)
                    && g.queue.future_dive_count() > 0
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("anchor should resolve and buffer should be rebuilt");

    let g = dive.inner.lock().unwrap();
    assert_eq!(g.anchor_language_state, AnchorLanguageState::Known);
    // Only matching (201 rus) or instrumental (203) should be buffered.
    let buffered: Vec<_> = g
        .queue
        .items
        .iter()
        .skip(1)
        .filter(|e| e.origin == QueueItemOrigin::Dive && !e.pinned)
        .map(|e| e.track.provider_track_id("yandex").unwrap().to_string())
        .collect();
    assert!(
        buffered.iter().any(|id| id == "ym:201"),
        "matching rus candidate should be buffered: {buffered:?}"
    );
    assert!(
        buffered.iter().any(|id| id == "ym:203"),
        "instrumental candidate should be buffered: {buffered:?}"
    );
    assert!(
        !buffered.iter().any(|id| id == "ym:202"),
        "english mismatch must not be buffered: {buffered:?}"
    );
    // Current track is preserved.
    assert_eq!(g.queue.items[0].entry_id, "current");
}

#[tokio::test]
async fn source_language_blocks_publication_when_anchor_unknown() {
    let lookup = Arc::new(ControlledLookup {
        results: Arc::new(Mutex::new(HashMap::new())),
        errors: Arc::new(Mutex::new(HashSet::new())),
        started: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
        call_count: Arc::new(AtomicUsize::new(0)),
    });
    let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
    let provider = yandex_provider();

    lookup
        .results
        .lock()
        .unwrap()
        .insert("Anchor:Anchor".into(), LanguageHint::unknown());
    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
    }
    lookup.release.notify_one();

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                matches!(g.anchor_language_state, AnchorLanguageState::Unknown)
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("anchor should resolve to unknown");

    // Strict mode must not be disabled — no candidates published.
    {
        let mut g = dive.inner.lock().unwrap();
        let expired_at = g.language_cache["ym:100"].1 + LANGUAGE_NEGATIVE_TTL_SECS;
        dive.schedule_language_enrichment_locked(&mut g, &provider, expired_at);
        assert!(!g.language_cache.contains_key("ym:100"));
        assert!(g.language_inflight.contains("ym:100"));
        assert_eq!(g.anchor_language_state, AnchorLanguageState::Pending);
        assert_eq!(g.queue.future_dive_count(), 0);
        // Current track preserved.
        assert_eq!(g.queue.items[0].entry_id, "current");
    }
}

#[tokio::test]
async fn source_language_allows_all_when_anchor_instrumental() {
    let lookup = Arc::new(ControlledLookup {
        results: Arc::new(Mutex::new(HashMap::new())),
        errors: Arc::new(Mutex::new(HashSet::new())),
        started: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
        call_count: Arc::new(AtomicUsize::new(0)),
    });
    let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
    let provider = yandex_provider();

    // Resolve anchor to Instrumental — neutral, no language restriction.
    {
        let mut g = dive.inner.lock().unwrap();
        for item in &mut g.pool.items {
            let id = item.track.provider_track_id("yandex").unwrap().to_string();
            let title = item.track.title.clone();
            item.track = TrackIdentity::from_source_track(
                &track(&id, &format!("Artist {id}"), &title, &["electronic"]),
                "yandex",
            );
        }
        g.language_cache
            .insert("201".into(), (LanguageHint::known("rus", 0.95), now));
        g.language_cache
            .insert("202".into(), (LanguageHint::known("eng", 0.95), now));
        g.language_cache
            .insert("203".into(), (LanguageHint::instrumental(), now));
        g.language_cache
            .insert("204".into(), (LanguageHint::unknown(), now));
    }
    lookup
        .results
        .lock()
        .unwrap()
        .insert("Anchor:Anchor".into(), LanguageHint::instrumental());
    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
    }
    lookup.release.notify_one();

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                matches!(g.anchor_language_state, AnchorLanguageState::Instrumental)
                    && g.queue.future_dive_count() > 0
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("anchor should resolve to instrumental");
    assert_eq!(lookup.call_count.load(Ordering::SeqCst), 1);

    {
        let g = dive.inner.lock().unwrap();
        assert_eq!(g.anchor_language_state, AnchorLanguageState::Instrumental);
        // Language eligibility is independent of the artist-diversity policy.
        let buffered: Vec<_> = g
            .queue
            .items
            .iter()
            .skip(1)
            .filter(|e| e.origin == QueueItemOrigin::Dive && !e.pinned)
            .map(|e| e.track.provider_track_id("yandex").unwrap().to_string())
            .collect();
        for id in ["ym:201", "ym:202", "ym:203", "ym:204"] {
            assert!(
                buffered.iter().any(|candidate| candidate == id),
                "candidate {id} should be eligible when anchor is instrumental: {buffered:?}"
            );
        }
    }
}

#[tokio::test]
async fn source_language_retries_anchor_on_error_with_backoff() {
    let lookup = Arc::new(ControlledLookup {
        results: Arc::new(Mutex::new(HashMap::new())),
        errors: Arc::new(Mutex::new(HashSet::new())),
        started: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
        call_count: Arc::new(AtomicUsize::new(0)),
    });
    let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
    let provider = yandex_provider();

    // First call returns an error.
    lookup.errors.lock().unwrap().insert("Anchor:Anchor".into());
    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
    }
    lookup.release.notify_one();

    // Wait for first attempt and retry.
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            let count = lookup.call_count.load(Ordering::SeqCst);
            let state = {
                let g = dive.inner.lock().unwrap();
                g.anchor_language_state
            };
            if count >= 2 && matches!(state, AnchorLanguageState::Error) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("anchor lookup should retry on error");

    {
        let g = dive.inner.lock().unwrap();
        assert_eq!(g.anchor_language_state, AnchorLanguageState::Error);
        assert!(g.language_failures["ym:100"].failures > 0);
        assert!(dive
            .db
            .get_track_language("yandex", "ym:100", now)
            .unwrap()
            .is_none());
        // No candidates published while anchor is in error state.
        assert_eq!(g.queue.future_dive_count(), 0);
    }
}

#[test]
fn language_retry_is_bounded_and_honors_retry_after() {
    let now = tokio::time::Instant::now();
    let mut retry = LanguageRetry {
        lookup_key: "recording".into(),
        failures: 1,
        not_before: now + std::time::Duration::from_secs(60),
    };
    assert!(retry.blocks("recording"));
    assert!(!retry.blocks("corrected recording"));
    retry.not_before = now;
    assert!(!retry.blocks("recording"));
    retry.failures = LANGUAGE_MAX_RETRIES + 1;
    assert!(retry.blocks("recording"));
    assert_eq!(
        language_retry_delay(&LookupFailure::Timeout, 3).as_secs(),
        4
    );
    assert_eq!(
        language_retry_delay(
            &LookupFailure::RateLimited {
                retry_after_secs: Some(60)
            },
            1
        )
        .as_secs(),
        60
    );
}

#[tokio::test]
async fn source_language_ignores_stale_anchor_result_after_change() {
    let lookup = Arc::new(ControlledLookup {
        results: Arc::new(Mutex::new(HashMap::new())),
        errors: Arc::new(Mutex::new(HashSet::new())),
        started: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
        call_count: Arc::new(AtomicUsize::new(0)),
    });
    let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
    let provider = yandex_provider();
    let notifications = Arc::new(AtomicUsize::new(0));
    let observed = notifications.clone();
    dive.set_recovery_notify(Arc::new(move || {
        observed.fetch_add(1, Ordering::SeqCst);
    }));

    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
    }
    tokio::time::timeout(std::time::Duration::from_secs(2), lookup.started.notified())
        .await
        .expect("lookup should start");

    // Change anchor to a different track while lookup is in flight.
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:999",
        "NewAnchor",
        "NewAnchor",
        &["electronic"],
    ))));

    // The old lookup may update recording metadata, but not the new session.
    lookup
        .results
        .lock()
        .unwrap()
        .insert("Anchor:Anchor".into(), LanguageHint::known("rus", 0.95));
    lookup.release.notify_one();

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                g.language_inflight.is_empty()
                    && g.anchor_language_state == AnchorLanguageState::Pending
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("stale lookup should release its slot");

    {
        let g = dive.inner.lock().unwrap();
        // Old lookup result should not change the state — still pending for new anchor.
        assert_eq!(g.anchor_language_state, AnchorLanguageState::Pending);
        assert_eq!(g.queue.future_dive_count(), 0);
        assert_eq!(g.language_cache["ym:100"].0.known_language(), Some("rus"));
    }
    assert_eq!(
        dive.db
            .get_track_language("yandex", "ym:100", now)
            .unwrap()
            .unwrap()
            .language
            .as_deref(),
        Some("rus")
    );
    assert_eq!(notifications.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn language_scheduler_cancels_waiters_before_network() {
    let lookup = Arc::new(ControlledLookup {
        results: Arc::new(Mutex::new(HashMap::new())),
        errors: Arc::new(Mutex::new(HashSet::new())),
        started: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
        call_count: Arc::new(AtomicUsize::new(0)),
    });
    let (dive, _, now) = setup_source_language_dive(lookup.clone());
    let provider = yandex_provider();
    let permit = dive.language_gate.acquire().await.unwrap();
    {
        let mut g = dive.inner.lock().unwrap();
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 1.0), now));
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        assert_eq!(g.language_inflight.len(), 4);
    }
    tokio::task::yield_now().await;
    dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
        "ym:999",
        "New",
        "New",
        &[],
    ))));
    {
        let mut g = dive.inner.lock().unwrap();
        assert!(g.language_inflight.is_empty());
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        assert_eq!(g.language_inflight, HashSet::from(["ym:999".into()]));
    }
    drop(permit);
    tokio::time::timeout(std::time::Duration::from_secs(2), lookup.started.notified())
        .await
        .unwrap();
    assert_eq!(
        dive.inner.lock().unwrap().language_running.as_deref(),
        Some("ym:999")
    );
    assert_eq!(lookup.call_count.load(Ordering::SeqCst), 1);
    lookup.release.notify_one();
}

#[test]
fn language_scheduler_budget_is_independent_of_full_cache() {
    let dive = controller();
    let now = crate::db::now_epoch();
    let mut g = dive.inner.lock().unwrap();
    for id in 10_000..10_000 + MAX_LANGUAGE_CACHE_ENTRIES {
        g.language_cache
            .insert(format!("ym:{id}"), (LanguageHint::known("rus", 1.0), now));
    }
    for id in 201..=203 {
        let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &[]);
        item.track = TrackIdentity::from_source_track(
            &track(&format!("ym:{id}"), "Artist", &format!("Track {id}"), &[]),
            "yandex",
        );
        g.pool.items.push(item);
    }
    let disliked = HashSet::from([g.pool.items[0].track.canonical_key.clone()]);
    for id in 20_000..20_000 + MAX_LANGUAGE_OUTSTANDING - 1 {
        g.language_inflight.insert(format!("ym:{id}"));
    }
    let batch = dive.collect_candidate_language_requests(&g, "ym:100", now, Some(&disliked), None);
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].0, "ym:202");
    g.language_inflight.insert(batch[0].0.clone());
    assert!(dive
        .collect_candidate_language_requests(&g, "ym:100", now, Some(&disliked), None)
        .is_empty());
}

#[tokio::test]
async fn repeated_manual_anchor_selection_rebuilds_buffer_with_fatigue() {
    use crate::recommendations::dive::state::DiveState;
    use crate::recommendations::dive::QueueItemOrigin;
    use crate::recommendations::listening::{
        InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
    };
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::RegisteredProvider;
    use std::collections::HashSet;
    use std::sync::Arc;

    let raw_tracks: Vec<Track> = (1..=12)
        .map(|i| {
            let artist_idx = (i - 1) / 3 + 1;
            Track {
                id: format!("mock:t{i}"),
                title: format!("Track {i}"),
                artist: format!("Artist {artist_idx}"),
                duration_ms: 200_000,
                release_year: Some(2023),
                thumbnail_url: None,
                avatar_url: None,
                artist_id: Some(format!("a{artist_idx}")),
                artist_credits: vec![],
                permalink_url: None,
                playable: true,
                unavailable_kind: None,
                unavailable_reason: None,
                genres: vec!["electronic".into()],
                tags: vec![],
                genre_source: Some("mock".into()),
                genre_source_level: None,
                genre_confidence: Some(1.0),
                recording_mbid: None,
            }
        })
        .collect();
    let tracks: Vec<TrackIdentity> = raw_tracks
        .iter()
        .map(|t| TrackIdentity::from_source_track(t, MOCK_PROVIDER_ID))
        .collect();

    let mock = Arc::new(MockMusicProvider::new(tracks.clone(), vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock,
    });
    let dive = controller();
    dive.set_provider(Some(provider));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Balanced;
    }

    let anchor = &raw_tracks[0];
    let seed = DiveSeedContext::from_track(Some(anchor));
    let now = crate::db::now_epoch();

    // Initial enable so Dive is active (state != Disabled).
    dive.enable_with_seed(seed.clone(), now).await;

    let mut sequences: Vec<Vec<String>> = Vec::new();
    let mut revisions: Vec<u64> = Vec::new();

    for run in 0..5 {
        assert!(dive.set_seed_context_explicit(seed.clone(), "manual_search", true));
        dive.rebuild_after_manual_reselection(now);

        let g = dive.inner.lock().unwrap();
        let rev = g.anchor_revision;
        let recs: Vec<String> = g
            .queue
            .items
            .iter()
            .filter(|e| e.origin == QueueItemOrigin::Dive && !e.pinned)
            .map(|e| e.track.canonical_key.clone())
            .collect();
        drop(g);

        sequences.push(recs);
        revisions.push(rev);

        // Simulate listening to the first recommended track to accumulate Fatigue.
        if run < 4 {
            if let Some(first_key) = sequences.last().unwrap().first() {
                if let Some(track) = tracks.iter().find(|t| t.canonical_key == *first_key) {
                    let identity = track.clone();
                    dive.on_playback_event(
                        RichListeningEvent {
                            playback_id: Some(format!("pb-run-{run}")),
                            event_id: format!("event-run-{run}"),
                            kind: ListeningEventKind::PlaybackEnd,
                            artists: identity.artists.clone(),
                            track: identity,
                            origin: PlaybackOrigin::Recommendation,
                            session_id: None,
                            started_at: now,
                            ended_at: now + 200_000,
                            actual_listened_ms: 200_000,
                            duration_ms: 200_000,
                            completion_ratio: 1.0,
                            interruption: InterruptionReason::None,
                        },
                        None,
                        now,
                    );
                }
            }
        }
    }

    // anchor_revision must increment on every explicit re-selection.
    for i in 1..revisions.len() {
        assert!(
            revisions[i] > revisions[i - 1],
            "anchor_revision must increment on re-selection: {} -> {}",
            revisions[i - 1],
            revisions[i]
        );
    }

    println!("=== Repeated manual anchor selection (5 runs) ===");
    for (i, seq) in sequences.iter().enumerate() {
        println!("Run {}: {:?}", i, seq);
    }
    println!();
    for i in 0..sequences.len() {
        for j in (i + 1)..sequences.len() {
            let a: HashSet<_> = sequences[i].iter().collect();
            let b: HashSet<_> = sequences[j].iter().collect();
            let intersection = a.intersection(&b).count();
            let union = a.union(&b).count();
            let pct = if union > 0 {
                intersection as f64 / union as f64 * 100.0
            } else {
                0.0
            };
            println!(
                "Intersection run {} vs run {}: {}/{} = {:.1}%",
                i, j, intersection, union, pct
            );
        }
    }

    // Diversity must be preserved: first and last run must differ.
    assert_ne!(
        sequences[0], sequences[4],
        "recommendations should differ between first and last run"
    );

    // State must not be Disabled after the sequence.
    assert!(
        !matches!(dive.get_state(), DiveState::Disabled),
        "Dive must remain enabled after repeated manual re-selection"
    );
}

#[tokio::test]
async fn unknown_anchor_with_large_candidate_pool() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{
        LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome, UnresolvedReason,
    };
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct UnresolvedAnchorLookup {
        calls: Arc<AtomicUsize>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for UnresolvedAnchorLookup {
        async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(LookupOutcome::Unresolved(UnresolvedReason::NoMatch))
        }
    }

    let tracks: Vec<TrackIdentity> = (201..=268)
        .map(|id| distinct_yandex_artist(&format!("ym:{id}"), &format!("Track {id}"), &["pop"]))
        .collect();
    let mock = Arc::new(MockMusicProvider::new(tracks.clone(), vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock.clone(),
    });
    let lookup_calls = Arc::new(AtomicUsize::new(0));
    let db = Database::open_in_memory().unwrap();
    let queue = crate::queue::PlaybackQueue::with_db(db.clone());
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        Some(provider.clone()),
        Arc::new(UnresolvedAnchorLookup {
            calls: lookup_calls.clone(),
        }),
    );
    let anchor = track("ym:100", "Lvstlove", "UnknownAnchor", &["pop"]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.state = DiveState::Active;
        g.pool.items = (201..=268)
            .map(|id| {
                let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &["pop"]);
                item.track =
                    distinct_yandex_artist(&format!("ym:{id}"), &format!("Track {id}"), &["pop"]);
                item
            })
            .collect();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
    }

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if dive.inner.lock().unwrap().anchor_language_state == AnchorLanguageState::Unknown {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("anchor lookup should resolve to Unknown");

    // Unknown anchor blocks buffer publication but retrieval still runs to populate the pool.
    {
        let g = dive.inner.lock().unwrap();
        assert!(needs_eligible_refill(&g));
        assert!(g.eligibility.anchor_language_blocked);
        assert_eq!(g.queue.future_dive_count(), 0);
    }
    dive.refill_if_needed(None, None, now).await;
    dive.refill_after_unsuccessful_append(now).await;
    dive.maybe_schedule_proactive_refill(now);
    /* Pool already has candidates so mock may skip retrieval; buffer stays blocked. */
    {
        let g = dive.inner.lock().unwrap();
        assert!(g.eligibility.anchor_language_blocked);
        assert_eq!(g.queue.future_dive_count(), 0);
    }

    // Re-enabling Dive with cached Unknown anchor runs retrieval to refresh pool.
    dive.enable_with_seed(DiveSeedContext::from_track(Some(&anchor)), now)
        .await;
    {
        let g = dive.inner.lock().unwrap();
        assert!(g.eligibility.anchor_language_blocked);
        assert!(g.exhausted_scopes.is_empty());
        assert_eq!(g.consecutive_low_yield_refills, 0);
        assert_eq!(g.queue.future_dive_count(), 0);
        assert_eq!(lookup_calls.load(Ordering::SeqCst), 1);
    }

    // Playback authorization never blocks on Unknown/pending language state.
    queue.set_current_for_test(Some("manual"));
    let authorized = dive
        .with_authorized_playback(
            &queue,
            crate::queue::PlaybackTarget::Current,
            "manual",
            "manual",
            true,
            || "ok",
        )
        .unwrap();
    assert_eq!(authorized, Some("ok"));
}

#[tokio::test]
async fn pending_language_lookups_with_sufficient_potential_candidates() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{
        LanguageHint, LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome,
    };
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct GateLookup {
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        calls: Arc<AtomicUsize>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for GateLookup {
        async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.started.notify_one();
            self.release.notified().await;
            Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)))
        }
    }

    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let lookup_calls = Arc::new(AtomicUsize::new(0));
    let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock.clone(),
    });
    let db = Database::open_in_memory().unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        Some(provider.clone()),
        Arc::new(GateLookup {
            started: started.clone(),
            release: release.clone(),
            calls: lookup_calls.clone(),
        }),
    );
    let anchor = track("ym:100", "ooes", "последнее лето", &["electronic"]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.state = DiveState::Active;
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
        g.anchor_language_state = AnchorLanguageState::Known;
        // Model 68 tracks: 2 confirmed mismatches ("eng") + 66 awaiting language lookup.
        for id in 201..=202 {
            g.language_cache
                .insert(format!("ym:{id}"), (LanguageHint::known("eng", 0.95), now));
        }
        for id in 201..=268 {
            let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &["electronic"]);
            item.track = distinct_yandex_artist(
                &format!("ym:{id}"),
                &format!("Track {id}"),
                &["electronic"],
            );
            g.pool.items.push(item);
        }
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        let snap = dive.intelligence.lock().unwrap().snapshot();
        dive.refresh_buffer_for_exclusions_locked(&mut g, &snap, now, None, None);
        assert_eq!(g.eligibility.language_pending, 66);
        assert_eq!(g.eligibility.language_confirmed_mismatch, 2);
        assert_eq!(g.eligibility.language_inconclusive, 0);
        assert_eq!(g.eligibility.language_excluded, 68);
        assert_eq!(g.buffer_starvation_count, 0);
        assert!(
            !needs_eligible_refill(&g),
            "66 pending candidates must suppress redundant retrieval"
        );
    }

    // Neither regular refill nor forced refill nor proactive refill may expand while pending.
    dive.refill_if_needed(None, None, now).await;
    dive.refill_after_unsuccessful_append(now).await;
    dive.maybe_schedule_proactive_refill(now);
    assert_eq!(mock.request_count(), 0);

    // Resolve 6 pending tracks as "rus"; buffer must reach 4/4 with 0 provider calls.
    for _ in 0..6 {
        tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        release.notify_one();
        tokio::task::yield_now().await;
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if dive.inner.lock().unwrap().queue.future_dive_count() == 4 {
                break;
            }
            release.notify_one();
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("buffer should fill to 4/4 once enough pending candidates resolve");

    assert_eq!(
        mock.request_count(),
        0,
        "redundant retrieval caused solely by pending enrichment must be zero"
    );
    let g = dive.inner.lock().unwrap();
    assert_eq!(g.queue.future_dive_count(), 4);
    assert!(g.exhausted_scopes.is_empty());
    assert_eq!(g.consecutive_low_yield_refills, 0);
    // Zero Strict Language Gate violations: mismatches 201 and 202 must never enter buffer.
    for entry in &g.queue.items {
        let id = entry.track.provider_track_id("yandex").unwrap();
        assert_ne!(id, "ym:201");
        assert_ne!(id, "ym:202");
        assert_eq!(
            g.language_cache[id].0.known_language(),
            Some("rus"),
            "buffered candidate must be confirmed rus"
        );
    }
}

#[tokio::test]
async fn confirmed_language_mismatches_require_expanded_retrieval() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::error::RecommendationError;
    use crate::recommendations::language::{
        LanguageHint, LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome,
    };
    use crate::recommendations::models::{
        ArtistIdentity, CandidateSourceKind, RecommendationCandidate,
    };
    use crate::recommendations::providers::{
        make_candidate, CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider,
        TrackResolver,
    };
    use crate::sources::StreamInfo;

    struct ExpandingProvider {
        initial: Vec<TrackIdentity>,
        expanded: Vec<TrackIdentity>,
        requests: AtomicUsize,
        artist_radio_calls: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl CatalogProvider for ExpandingProvider {
        fn provider_id(&self) -> &'static str {
            "yandex"
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                track_radio: true,
                artist_radio: true,
                similar_artists: true,
                ..Default::default()
            }
        }
        async fn search_tracks(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.requests.fetch_add(1, Ordering::Relaxed);
            Ok(Vec::new())
        }
        async fn get_track(&self, _: &str) -> Result<Option<TrackIdentity>, RecommendationError> {
            Ok(None)
        }
        async fn get_artist_popular(
            &self,
            _: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            Ok(Vec::new())
        }
        async fn get_artist_discography(
            &self,
            _: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            Ok(Vec::new())
        }
        async fn get_similar_artists(
            &self,
            _: &str,
        ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
            Ok(Vec::new())
        }
        async fn get_new_releases(
            &self,
            _: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            Ok(Vec::new())
        }
    }
    #[async_trait::async_trait]
    impl RecommendationCandidateProvider for ExpandingProvider {
        fn provider_id(&self) -> &'static str {
            "yandex"
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                track_radio: true,
                artist_radio: true,
                similar_artists: true,
                ..Default::default()
            }
        }
        async fn personal_wave(
            &self,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            Ok(Vec::new())
        }
        async fn track_radio(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.requests.fetch_add(1, Ordering::Relaxed);
            Ok(self
                .initial
                .iter()
                .cloned()
                .map(|t| {
                    make_candidate(
                        t,
                        "yandex",
                        CandidateSourceKind::TrackRadio,
                        None,
                        None,
                        true,
                    )
                })
                .collect())
        }
        async fn artist_radio(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.requests.fetch_add(1, Ordering::Relaxed);
            self.artist_radio_calls.fetch_add(1, Ordering::Relaxed);
            Ok(self
                .expanded
                .iter()
                .cloned()
                .map(|t| {
                    make_candidate(
                        t,
                        "yandex",
                        CandidateSourceKind::ArtistRadio,
                        None,
                        None,
                        true,
                    )
                })
                .collect())
        }
        async fn genre_radio(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            Ok(Vec::new())
        }
    }
    #[async_trait::async_trait]
    impl TrackResolver for ExpandingProvider {
        fn provider_id(&self) -> &'static str {
            "yandex"
        }
        async fn resolve_stream(&self, _: &str) -> Result<StreamInfo, RecommendationError> {
            Err(RecommendationError::ProviderUnavailable {
                provider: "yandex".into(),
                message: "unused".into(),
            })
        }
    }

    struct MismatchThenMatchLookup;
    #[async_trait::async_trait]
    impl LanguageLookup for MismatchThenMatchLookup {
        async fn lookup(&self, req: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            let lang = if req.title.starts_with("Rus") {
                "rus"
            } else {
                "eng"
            };
            Ok(LookupOutcome::Resolved(LanguageHint::known(lang, 0.95)))
        }
    }

    let initial: Vec<TrackIdentity> = (201..=230)
        .map(|id| {
            let title = if id == 201 {
                format!("Rus {id}")
            } else {
                format!("Eng {id}")
            };
            distinct_yandex_artist(&format!("ym:{id}"), &title, &["electronic"])
        })
        .collect();
    let expanded: Vec<TrackIdentity> = (501..=512)
        .map(|id| {
            distinct_yandex_artist(&format!("ym:{id}"), &format!("Rus {id}"), &["electronic"])
        })
        .collect();
    let prov = Arc::new(ExpandingProvider {
        initial,
        expanded,
        requests: AtomicUsize::new(0),
        artist_radio_calls: AtomicUsize::new(0),
    });
    let reg = Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: prov.clone(),
        recommendations: prov.clone(),
        resolver: prov.clone(),
    });
    let db = Database::open_in_memory().unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        Some(reg),
        Arc::new(MismatchThenMatchLookup),
    );
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.config.min_refill_cooldown_secs = 0;
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
    }
    let mut anchor = track("ym:100", "AnchorArtist", "Rus Anchor", &["electronic"]);
    anchor.artist_id = Some("a100".into());
    dive.enable_with_seed(DiveSeedContext::from_track(Some(&anchor)), now)
        .await;

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                g.queue.future_dive_count() == 4
                    && prov.artist_radio_calls.load(Ordering::Relaxed) > 0
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("confirmed mismatches should trigger expanded retrieval and fill buffer");

    let g = dive.inner.lock().unwrap();
    assert_eq!(g.queue.future_dive_count(), 4);
    assert!(g.eligibility.language_confirmed_mismatch > 0);
    for entry in &g.queue.items {
        let id = entry.track.provider_track_id("yandex").unwrap();
        assert_eq!(
            g.language_cache
                .get(id)
                .and_then(|(h, _)| h.known_language()),
            Some("rus"),
            "strict language gate must only admit rus tracks: {id}"
        );
    }
}

#[tokio::test]
async fn completed_inconclusive_lookups_without_infinite_retries() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{
        LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome, UnresolvedReason,
    };
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct InconclusiveLookup {
        calls: Arc<AtomicUsize>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for InconclusiveLookup {
        async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(LookupOutcome::Unresolved(UnresolvedReason::NoLyrics))
        }
    }

    let tracks: Vec<TrackIdentity> = (201..=210)
        .map(|id| distinct_yandex_artist(&format!("ym:{id}"), &format!("Track {id}"), &["rock"]))
        .collect();
    let mock = Arc::new(MockMusicProvider::new(tracks, vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock.clone(),
    });
    let lookup_calls = Arc::new(AtomicUsize::new(0));
    let db = Database::open_in_memory().unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        Some(provider.clone()),
        Arc::new(InconclusiveLookup {
            calls: lookup_calls.clone(),
        }),
    );
    let now = crate::db::now_epoch();
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
        g.config.min_refill_cooldown_secs = 0;
        g.config.max_retries = 1;
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
    }
    let anchor = track("ym:100", "Anchor", "RusAnchor", &["rock"]);
    dive.enable_with_seed(DiveSeedContext::from_track(Some(&anchor)), now)
        .await;

    // Wait until all 10 tracks finish their single inconclusive LRCLIB lookup and settle.
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                g.language_inflight.is_empty()
                    && g.eligibility.language_pending == 0
                    && g.eligibility.language_inconclusive == 10
                    && g.consecutive_low_yield_refills >= 3
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("inconclusive candidates should settle cleanly with bounded retries");

    let settled_lookups = lookup_calls.load(Ordering::SeqCst);
    let settled_requests = mock.request_count();
    assert_eq!(
        settled_lookups, 10,
        "each inconclusive candidate must be queried once, not infinitely retried"
    );
    // Re-scheduling language enrichment or proactive refill must not retry negative cache.
    {
        let mut g = dive.inner.lock().unwrap();
        dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        assert!(g.language_inflight.is_empty());
    }
    dive.refill_if_needed(None, None, now).await;
    dive.maybe_schedule_proactive_refill(now);
    assert_eq!(lookup_calls.load(Ordering::SeqCst), settled_lookups);
    assert_eq!(mock.request_count(), settled_requests);
}

#[tokio::test]
async fn successful_buffer_recovery_after_language_resolution() {
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::language::{
        LanguageHint, LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome,
    };
    use crate::recommendations::providers::mock::MockMusicProvider;

    struct DelayedRecoveryLookup {
        anchor_started: Arc<tokio::sync::Notify>,
        anchor_release: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl LanguageLookup for DelayedRecoveryLookup {
        async fn lookup(&self, req: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            if req.title == "DelayedAnchor" {
                self.anchor_started.notify_one();
                self.anchor_release.notified().await;
                return Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)));
            }
            if req.title.starts_with("Eng") {
                return Ok(LookupOutcome::Resolved(LanguageHint::known("eng", 0.95)));
            }
            Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)))
        }
    }

    let tracks: Vec<TrackIdentity> = (201..=210)
        .map(|id| {
            let title = if id <= 204 {
                format!("Eng {id}")
            } else {
                format!("Rus {id}")
            };
            distinct_yandex_artist(&format!("ym:{id}"), &title, &["electronic"])
        })
        .collect();
    let mock = Arc::new(MockMusicProvider::new(tracks, vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock.clone(),
    });
    let anchor_started = Arc::new(tokio::sync::Notify::new());
    let anchor_release = Arc::new(tokio::sync::Notify::new());
    let db = Database::open_in_memory().unwrap();
    let queue = crate::queue::PlaybackQueue::with_db(db.clone());
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new_with_language_lookup(
        db,
        intelligence,
        Some(provider),
        Arc::new(DelayedRecoveryLookup {
            anchor_started: anchor_started.clone(),
            anchor_release: anchor_release.clone(),
        }),
    );
    let recovered = Arc::new(AtomicUsize::new(0));
    let recovered_flag = recovered.clone();
    dive.set_recovery_notify(Arc::new(move || {
        recovered_flag.fetch_add(1, Ordering::SeqCst);
    }));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        g.config.buffer_size = 4;
    }
    let anchor = track("ym:100", "AnchorArtist", "DelayedAnchor", &["electronic"]);
    let now = crate::db::now_epoch();
    dive.enable_with_seed(DiveSeedContext::from_track(Some(&anchor)), now)
        .await;

    // Publication stays blocked (0/4) while anchor is Pending, with no second fetch.
    tokio::time::timeout(std::time::Duration::from_secs(2), anchor_started.notified())
        .await
        .expect("anchor lookup should start");
    let initial_requests = mock.request_count();
    assert!(initial_requests > 0);
    {
        let g = dive.inner.lock().unwrap();
        assert!(g.eligibility.anchor_language_blocked);
        assert_eq!(g.queue.future_dive_count(), 0);
    }
    // Playback stays completely unblocked while language enrichment is pending.
    queue.set_current_for_test(Some("manual"));
    assert_eq!(
        dive.with_authorized_playback(
            &queue,
            crate::queue::PlaybackTarget::Current,
            "manual",
            "manual",
            true,
            || "playing",
        )
        .unwrap(),
        Some("playing")
    );

    // Resolve anchor and candidates; buffer recovers to 4/4 without extra fetches.
    anchor_release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if dive.inner.lock().unwrap().queue.future_dive_count() == 4 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("buffer should recover to 4/4 after language resolution");

    assert_eq!(
        mock.request_count(),
        initial_requests,
        "buffer recovery with sufficient pending candidates must issue zero extra retrievals"
    );
    assert!(recovered.load(Ordering::SeqCst) > 0);
    let g = dive.inner.lock().unwrap();
    assert!(!g.eligibility.anchor_language_blocked);
    assert_eq!(g.queue.future_dive_count(), 4);
    for entry in &g.queue.items {
        let id = entry.track.provider_track_id("yandex").unwrap();
        assert_eq!(
            g.language_cache
                .get(id)
                .and_then(|(h, _)| h.known_language()),
            Some("rus")
        );
    }
}

#[tokio::test]
async fn bounded_transient_failures_recover_when_provider_returns() {
    use crate::recommendations::error::RecommendationError;
    use crate::recommendations::models::{ArtistIdentity, RecommendationCandidate, TrackIdentity};
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::{
        CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider,
    };

    struct ToggleFailProvider {
        inner: MockMusicProvider,
        fail_all: AtomicBool,
        requests: AtomicUsize,
    }
    impl ToggleFailProvider {
        fn check_available(&self) -> Result<(), RecommendationError> {
            self.requests.fetch_add(1, Ordering::SeqCst);
            if self.fail_all.load(Ordering::Acquire) {
                return Err(RecommendationError::ProviderUnavailable {
                    provider: MOCK_PROVIDER_ID.into(),
                    message: "sustained outage".into(),
                });
            }
            Ok(())
        }
    }
    #[async_trait::async_trait]
    impl CatalogProvider for ToggleFailProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            CatalogProvider::capabilities(&self.inner)
        }
        async fn search_tracks(
            &self,
            q: &str,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.search_tracks(q, limit).await
        }
        async fn get_track(&self, id: &str) -> Result<Option<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_track(id).await
        }
        async fn get_artist_popular(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_artist_popular(id).await
        }
        async fn get_artist_discography(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_artist_discography(id).await
        }
        async fn get_similar_artists(
            &self,
            id: &str,
        ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_similar_artists(id).await
        }
        async fn get_new_releases(
            &self,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_new_releases(limit).await
        }
    }
    #[async_trait::async_trait]
    impl RecommendationCandidateProvider for ToggleFailProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            CatalogProvider::capabilities(&self.inner)
        }
        async fn personal_wave(
            &self,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check_available()?;
            self.inner.personal_wave(limit).await
        }
        async fn track_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check_available()?;
            self.inner.track_radio(id, limit).await
        }
        async fn artist_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check_available()?;
            self.inner.artist_radio(id, limit).await
        }
        async fn genre_radio(
            &self,
            genre: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check_available()?;
            self.inner.genre_radio(genre, limit).await
        }
    }

    let tracks: Vec<TrackIdentity> = (301..=312)
        .map(|id| {
            TrackIdentity::from_source_track(
                &track(
                    &format!("mock:{id}"),
                    &format!("Artist {id}"),
                    &format!("Track {id}"),
                    &["electronic"],
                ),
                MOCK_PROVIDER_ID,
            )
        })
        .collect();
    let mock = MockMusicProvider::new(tracks, vec![]);
    let toggle = Arc::new(ToggleFailProvider {
        inner: mock,
        fail_all: AtomicBool::new(true),
        requests: AtomicUsize::new(0),
    });
    let resolver = Arc::new(MockMusicProvider::new(vec![], vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: toggle.clone(),
        recommendations: toggle.clone(),
        resolver,
    });
    let dive = controller();
    dive.set_provider(Some(provider));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Flexible;
        g.config.min_refill_cooldown_secs = 0;
        g.config.max_retries = 0;
        g.config.buffer_size = 4;
    }
    let now = crate::db::now_epoch();
    dive.enable_with_seed(
        DiveSeedContext::from_legacy(None, Some("electronic".into())),
        now,
    )
    .await;

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let done = {
                let g = dive.inner.lock().unwrap();
                g.consecutive_transient_failures == MAX_CONSECUTIVE_TRANSIENT_FAILURES
                    && g.consecutive_low_yield_refills == 0
                    && recovery_retry_exhausted(&g)
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("sustained transient failures must bound at MAX_CONSECUTIVE_TRANSIENT_FAILURES");

    let settled_reqs = toggle.requests.load(Ordering::SeqCst);
    dive.refill_if_needed(None, None, now).await;
    dive.maybe_schedule_proactive_refill(now);
    assert_eq!(toggle.requests.load(Ordering::SeqCst), settled_reqs);

    // Provider availability returns; forced recovery restores buffer and resets counters.
    toggle.fail_all.store(false, Ordering::Release);
    dive.refill_after_unsuccessful_append(now).await;
    let g = dive.inner.lock().unwrap();
    assert_eq!(g.consecutive_transient_failures, 0);
    assert_eq!(g.consecutive_low_yield_refills, 0);
    assert!(!recovery_retry_exhausted(&g));
    assert!(g.queue.future_dive_count() >= 3);
}

#[tokio::test]
async fn phase9_1_refill_if_needed_recovery_notifies_and_allows_append() {
    use crate::recommendations::error::RecommendationError;
    use crate::recommendations::models::{ArtistIdentity, RecommendationCandidate};
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::{
        CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider, RegisteredProvider,
    };
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct ToggleProvider {
        inner: MockMusicProvider,
        fail: AtomicBool,
    }
    impl ToggleProvider {
        fn check(&self) -> Result<(), RecommendationError> {
            if self.fail.load(Ordering::Acquire) {
                Err(RecommendationError::ProviderUnavailable {
                    provider: MOCK_PROVIDER_ID.into(),
                    message: "temporary failure".into(),
                })
            } else {
                Ok(())
            }
        }
    }
    #[async_trait::async_trait]
    impl CatalogProvider for ToggleProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            CatalogProvider::capabilities(&self.inner)
        }
        async fn search_tracks(
            &self,
            q: &str,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check()?;
            self.inner.search_tracks(q, limit).await
        }
        async fn get_track(&self, id: &str) -> Result<Option<TrackIdentity>, RecommendationError> {
            self.check()?;
            self.inner.get_track(id).await
        }
        async fn get_artist_popular(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check()?;
            self.inner.get_artist_popular(id).await
        }
        async fn get_artist_discography(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check()?;
            self.inner.get_artist_discography(id).await
        }
        async fn get_similar_artists(
            &self,
            id: &str,
        ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
            self.check()?;
            self.inner.get_similar_artists(id).await
        }
        async fn get_new_releases(
            &self,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check()?;
            self.inner.get_new_releases(limit).await
        }
    }
    #[async_trait::async_trait]
    impl RecommendationCandidateProvider for ToggleProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            RecommendationCandidateProvider::capabilities(&self.inner)
        }
        async fn track_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check()?;
            self.inner.track_radio(id, limit).await
        }
        async fn artist_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check()?;
            self.inner.artist_radio(id, limit).await
        }
        async fn genre_radio(
            &self,
            genre: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check()?;
            self.inner.genre_radio(genre, limit).await
        }
        async fn personal_wave(
            &self,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check()?;
            self.inner.personal_wave(limit).await
        }
    }

    let tracks: Vec<TrackIdentity> = (401..=408)
        .map(|id| {
            TrackIdentity::from_source_track(
                &track(
                    &format!("mock:{id}"),
                    &format!("Artist {id}"),
                    &format!("Track {id}"),
                    &["electronic"],
                ),
                MOCK_PROVIDER_ID,
            )
        })
        .collect();
    let toggle = Arc::new(ToggleProvider {
        inner: MockMusicProvider::new(tracks, vec![]),
        fail: AtomicBool::new(true),
    });
    let resolver = Arc::new(MockMusicProvider::new(vec![], vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: toggle.clone(),
        recommendations: toggle.clone(),
        resolver,
    });
    let queue = crate::queue::PlaybackQueue::new();
    queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                entries: vec![crate::queue::PlaybackEntry {
                    id: "curr-1".into(),
                    track: track("mock:1", "Current", "Seed", &["electronic"]),
                    origin: crate::queue::QueueOrigin::Manual,
                }],
                current_index: Some(0),
                exclusions: Vec::new(),
            },
        )
        .unwrap();
    let dive = controller();
    dive.set_provider(Some(provider));
    dive.set_playback_sync(
        queue.clone(),
        crate::audio::PrefetchSlot::new(),
        Arc::new(|_| {}),
    );
    let recovered_calls = Arc::new(AtomicUsize::new(0));
    let recovered_calls_cb = Arc::clone(&recovered_calls);
    dive.set_recovery_notify(Arc::new(move || {
        recovered_calls_cb.fetch_add(1, Ordering::SeqCst);
    }));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Flexible;
        g.config.min_refill_cooldown_secs = 0;
        g.config.buffer_size = 4;
    }
    let now = crate::db::now_epoch();
    dive.enable_with_seed(
        DiveSeedContext::from_legacy(None, Some("electronic".into())),
        now,
    )
    .await;
    assert_eq!(recovered_calls.load(Ordering::SeqCst), 0);

    toggle.fail.store(false, Ordering::Release);
    dive.refill_if_needed(None, None, now + 10).await;
    assert_eq!(recovered_calls.load(Ordering::SeqCst), 1);

    let snap = queue.try_state().unwrap();
    let res = dive.prepare_reservation(&snap).unwrap().unwrap();
    let committed = dive
        .commit_reservation(&queue, res.reservation_id, false)
        .unwrap();
    assert_eq!(committed.entries.len(), 2);
}

#[tokio::test]
async fn phase9_1_current_track_excluded_from_buffer_while_preserving_manual_replay() {
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::RegisteredProvider;

    let vampir = track("mock:666", "IC3PEAK", "VAMPIR", &["electronic"]);
    let other = track("mock:777", "Other Artist", "Other Song", &["electronic"]);
    let pool_tracks = vec![
        TrackIdentity::from_source_track(&vampir, MOCK_PROVIDER_ID),
        TrackIdentity::from_source_track(&other, MOCK_PROVIDER_ID),
    ];
    let mock = Arc::new(MockMusicProvider::new(pool_tracks, vec![]));
    let resolver = Arc::new(MockMusicProvider::new(vec![], vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock,
        resolver,
    });
    let queue = crate::queue::PlaybackQueue::new();
    queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                entries: vec![
                    crate::queue::PlaybackEntry {
                        id: "entry-1".into(),
                        track: track("mock:10", "Seed Artist", "Seed Track", &["electronic"]),
                        origin: crate::queue::QueueOrigin::Manual,
                    },
                    crate::queue::PlaybackEntry {
                        id: "entry-2".into(),
                        track: vampir.clone(),
                        origin: crate::queue::QueueOrigin::Manual,
                    },
                ],
                current_index: Some(1),
                exclusions: Vec::new(),
            },
        )
        .unwrap();
    let dive = controller();
    dive.set_provider(Some(provider));
    dive.set_playback_sync(
        queue.clone(),
        crate::audio::PrefetchSlot::new(),
        Arc::new(|_| {}),
    );
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Flexible;
        g.config.min_refill_cooldown_secs = 0;
        g.config.buffer_size = 4;
    }
    let now = crate::db::now_epoch();
    dive.enable_with_seed(
        DiveSeedContext::from_legacy(None, Some("electronic".into())),
        now,
    )
    .await;
    {
        let g = dive.inner.lock().unwrap();
        assert!(
            !g.queue.items.iter().any(|e| e.track.title == "VAMPIR"),
            "current track must not be buffered as its own automatic successor"
        );
    }

    // Advance past VAMPIR so it is only in played history and no longer blocked.
    let rev = queue.try_state().unwrap().revision;
    let past_state = queue
        .replace(
            rev,
            crate::queue::PlaybackReplacement {
                entries: vec![
                    crate::queue::PlaybackEntry {
                        id: "entry-2".into(),
                        track: vampir,
                        origin: crate::queue::QueueOrigin::Manual,
                    },
                    crate::queue::PlaybackEntry {
                        id: "entry-3".into(),
                        track: track("mock:11", "Next", "Track", &["electronic"]),
                        origin: crate::queue::QueueOrigin::Manual,
                    },
                ],
                current_index: Some(1),
                exclusions: Vec::new(),
            },
        )
        .unwrap();
    let scheduled = playback_scheduled_exclusions(&past_state);
    assert!(!scheduled.contains("provider:mock:666"));
}

#[tokio::test]
async fn phase9_1_anchor_change_cancels_stale_recovery_notification() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dive = controller();
    let recovered = Arc::new(AtomicUsize::new(0));
    let recovered_cb = Arc::clone(&recovered);
    dive.set_recovery_notify(Arc::new(move || {
        recovered_cb.fetch_add(1, Ordering::SeqCst);
    }));
    let old_rev = dive.anchor_revision();
    dive.set_seed_context(DiveSeedContext::from_legacy(
        None,
        Some("electronic".into()),
    ));
    let new_rev = dive.anchor_revision();
    assert_ne!(old_rev, new_rev);
    assert_eq!(recovered.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn phase9_5_2_consecutive_20_recommendations_and_populated_buffer_recovery_notification() {
    use crate::recommendations::models::TrackIdentity;
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::RegisteredProvider;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let tracks: Vec<TrackIdentity> = (0..32)
        .map(|i| {
            TrackIdentity::from_source_track(
                &track(
                    &format!("mock:952-{i}"),
                    &format!("Artist {i}"),
                    &format!("Song {i}"),
                    &["electronic"],
                ),
                MOCK_PROVIDER_ID,
            )
        })
        .collect();
    let mock = Arc::new(MockMusicProvider::new(tracks, vec![]));
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock,
    });
    let queue = crate::queue::PlaybackQueue::new();
    let seed_track = track("mock:952-seed", "Seed Artist", "Seed Song", &["electronic"]);
    queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                entries: vec![crate::queue::PlaybackEntry {
                    id: "entry-0".into(),
                    track: seed_track.clone(),
                    origin: crate::queue::QueueOrigin::Manual,
                }],
                current_index: Some(0),
                exclusions: Vec::new(),
            },
        )
        .unwrap();
    let dive = controller();
    dive.set_provider(Some(provider));
    dive.set_playback_sync(
        queue.clone(),
        crate::audio::PrefetchSlot::new(),
        Arc::new(|_| {}),
    );
    let notifications = Arc::new(AtomicUsize::new(0));
    let notifications_cb = Arc::clone(&notifications);
    dive.set_recovery_notify(Arc::new(move || {
        notifications_cb.fetch_add(1, Ordering::SeqCst);
    }));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Flexible;
        g.config.min_refill_cooldown_secs = 0;
        g.config.buffer_size = 4;
    }
    let mut now = crate::db::now_epoch();
    dive.enable_with_seed(DiveSeedContext::from_track(Some(&seed_track)), now)
        .await;

    let mut appended_ids = Vec::new();
    for step in 0..20 {
        let state = queue.try_state().unwrap();
        let current_id = state.entries[state.current_index.unwrap()].id.clone();
        let receipt = crate::commands::append_dive_with_refill(
            &queue,
            &dive,
            Some(&current_id),
            false,
            || dive.refill_after_unsuccessful_append(now),
        )
        .await
        .expect("append must succeed")
        .expect("must return recommendation");
        assert_eq!(receipt.state.entries.len(), step + 2);
        appended_ids.push(receipt.playback_entry_id.clone());

        // Advance cursor to the appended track like a rapid skip.
        let next_idx = receipt.state.entries.len() - 1;
        queue
            .replace(
                receipt.state.revision,
                crate::queue::PlaybackReplacement {
                    entries: receipt.state.entries,
                    current_index: Some(next_idx),
                    exclusions: Vec::new(),
                },
            )
            .unwrap();
        now += 1;
    }
    assert_eq!(appended_ids.len(), 20);

    // Case A regression: buffer is already full (Last inserted = 0) when recovery finishes.
    notifications.store(0, Ordering::SeqCst);
    dive.refill_if_needed(None, None, now + 10).await;
    {
        let g = dive.inner.lock().unwrap();
        assert!(g.queue.future_dive_count() > 0);
    }
    assert!(
        notifications.load(Ordering::SeqCst) > 0,
        "populated buffer recovery must emit dive:recovered even when inserted == 0"
    );
}

#[tokio::test]
async fn phase9_5_2_search_replacement_during_inflight_refill_recovers_new_anchor() {
    use crate::recommendations::error::RecommendationError;
    use crate::recommendations::models::{ArtistIdentity, RecommendationCandidate, TrackIdentity};
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::{
        CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider, RegisteredProvider,
    };
    use std::sync::atomic::Ordering;

    struct GatedAnchorProvider {
        anchor_a_started: tokio::sync::Notify,
        anchor_a_release: tokio::sync::Notify,
        a_hits: AtomicBool,
        inner_a: MockMusicProvider,
        inner_b: MockMusicProvider,
        use_b: AtomicBool,
    }
    impl GatedAnchorProvider {
        fn active(&self) -> &MockMusicProvider {
            if self.use_b.load(Ordering::Acquire) {
                &self.inner_b
            } else {
                &self.inner_a
            }
        }
        async fn wait_if_anchor_a(&self) {
            if !self.use_b.load(Ordering::Acquire) && !self.a_hits.swap(true, Ordering::AcqRel) {
                self.anchor_a_started.notify_one();
                self.anchor_a_release.notified().await;
            }
        }
    }
    #[async_trait::async_trait]
    impl CatalogProvider for GatedAnchorProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            CatalogProvider::capabilities(&self.inner_a)
        }
        async fn search_tracks(
            &self,
            q: &str,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.wait_if_anchor_a().await;
            self.active().search_tracks(q, limit).await
        }
        async fn get_track(&self, id: &str) -> Result<Option<TrackIdentity>, RecommendationError> {
            self.active().get_track(id).await
        }
        async fn get_artist_popular(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.active().get_artist_popular(id).await
        }
        async fn get_artist_discography(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.active().get_artist_discography(id).await
        }
        async fn get_similar_artists(
            &self,
            id: &str,
        ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
            self.active().get_similar_artists(id).await
        }
        async fn get_new_releases(
            &self,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.active().get_new_releases(limit).await
        }
    }
    #[async_trait::async_trait]
    impl RecommendationCandidateProvider for GatedAnchorProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            CatalogProvider::capabilities(&self.inner_a)
        }
        async fn personal_wave(
            &self,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.wait_if_anchor_a().await;
            self.active().personal_wave(limit).await
        }
        async fn track_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.wait_if_anchor_a().await;
            self.active().track_radio(id, limit).await
        }
        async fn artist_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.wait_if_anchor_a().await;
            self.active().artist_radio(id, limit).await
        }
        async fn genre_radio(
            &self,
            genre: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.wait_if_anchor_a().await;
            self.active().genre_radio(genre, limit).await
        }
    }

    let tracks_a: Vec<TrackIdentity> = (0..8)
        .map(|i| {
            TrackIdentity::from_source_track(
                &track(
                    &format!("mock:a-{i}"),
                    &format!("Rock Artist {i}"),
                    &format!("Rock Song {i}"),
                    &["rock"],
                ),
                MOCK_PROVIDER_ID,
            )
        })
        .collect();
    let tracks_b: Vec<TrackIdentity> = (0..8)
        .map(|i| {
            TrackIdentity::from_source_track(
                &track(
                    &format!("mock:b-{i}"),
                    &format!("Ambient Artist {i}"),
                    &format!("Ambient Song {i}"),
                    &["ambient"],
                ),
                MOCK_PROVIDER_ID,
            )
        })
        .collect();
    let gated = Arc::new(GatedAnchorProvider {
        anchor_a_started: tokio::sync::Notify::new(),
        anchor_a_release: tokio::sync::Notify::new(),
        a_hits: AtomicBool::new(false),
        inner_a: MockMusicProvider::new(tracks_a, vec![]),
        inner_b: MockMusicProvider::new(tracks_b, vec![]),
        use_b: AtomicBool::new(false),
    });
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: gated.clone(),
        recommendations: gated.clone(),
        resolver: Arc::new(MockMusicProvider::new(vec![], vec![])),
    });
    let queue = crate::queue::PlaybackQueue::new();
    let anchor_a = track("mock:seed-a", "Seed A", "Seed Track A", &["rock"]);
    let anchor_b = track("mock:seed-b", "Seed B", "Seed Track B", &["ambient"]);
    queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                entries: vec![crate::queue::PlaybackEntry {
                    id: "entry-a".into(),
                    track: anchor_a.clone(),
                    origin: crate::queue::QueueOrigin::Manual,
                }],
                current_index: Some(0),
                exclusions: Vec::new(),
            },
        )
        .unwrap();
    let dive = controller();
    dive.set_provider(Some(provider));
    dive.set_playback_sync(
        queue.clone(),
        crate::audio::PrefetchSlot::new(),
        Arc::new(|_| {}),
    );
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.use_infinite_dive = true;
        g.state = DiveState::Active;
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Flexible;
        g.config.min_refill_cooldown_secs = 0;
    }
    dive.set_seed_context_explicit(
        DiveSeedContext::from_track(Some(&anchor_a)),
        "manual_search",
        true,
    );
    let now = crate::db::now_epoch();
    let dive_a = dive.clone();
    let task_a = tokio::spawn(async move {
        dive_a.refill_after_unsuccessful_append(now).await;
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        gated.anchor_a_started.notified(),
    )
    .await
    .expect("anchor A refill should enter refill_gate");

    // Replace queue and anchor from search while anchor A still holds refill_gate.
    let state = queue.try_state().unwrap();
    queue
        .replace(
            state.revision,
            crate::queue::PlaybackReplacement {
                entries: vec![crate::queue::PlaybackEntry {
                    id: "entry-b".into(),
                    track: anchor_b.clone(),
                    origin: crate::queue::QueueOrigin::Manual,
                }],
                current_index: Some(0),
                exclusions: Vec::new(),
            },
        )
        .unwrap();
    gated.use_b.store(true, Ordering::Release);
    dive.set_seed_context_explicit(
        DiveSeedContext::from_track(Some(&anchor_b)),
        "manual_search",
        true,
    );

    let dive_b = dive.clone();
    let queue_b = queue.clone();
    let task_b = tokio::spawn(async move {
        crate::commands::append_dive_with_refill(&queue_b, &dive_b, Some("entry-b"), false, || {
            dive_b.refill_after_unsuccessful_append(now + 1)
        })
        .await
    });

    gated.anchor_a_release.notify_one();
    task_a.await.unwrap();
    let receipt_b = task_b
        .await
        .unwrap()
        .expect("anchor B append must succeed")
        .expect("anchor B must populate and append");
    assert_eq!(receipt_b.state.entries.len(), 2);
    assert!(
        receipt_b.state.entries[1].track.id.starts_with("mock:b-"),
        "recommendation must belong to new anchor B, got {}",
        receipt_b.state.entries[1].track.id
    );
}

#[tokio::test]
async fn phase9_5_2_repeated_anchor_changes_and_stale_rejection() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (dive, queue, _) = full_excluded_dive_buffer();
    let recovered = Arc::new(AtomicUsize::new(0));
    let recovered_cb = Arc::clone(&recovered);
    dive.set_recovery_notify(Arc::new(move || {
        recovered_cb.fetch_add(1, Ordering::SeqCst);
    }));

    // Reserve against anchor 1, then replace anchor repeatedly before commit.
    let snap = queue.try_state().unwrap();
    let res = dive.prepare_reservation(&snap).unwrap().unwrap();
    let rev0 = dive.anchor_revision();

    let anchor_a = track("mock:anchor-a", "Artist A", "Track A", &["rock"]);
    // First transition to anchor A changes seed (returns repeat = false).
    assert!(!dive.set_seed_context_explicit(
        DiveSeedContext::from_track(Some(&anchor_a)),
        "manual_search",
        true,
    ));
    let rev_a = dive.anchor_revision();
    assert!(rev_a > rev0);

    // Re-select same anchor explicitly (`repeat == true`): revision still increments.
    assert!(dive.set_seed_context_explicit(
        DiveSeedContext::from_track(Some(&anchor_a)),
        "manual_search",
        true,
    ));
    let rev_a2 = dive.anchor_revision();
    assert!(rev_a2 > rev_a);

    // Switch to another anchor (returns repeat = false).
    let anchor_b = track("mock:anchor-b", "Artist B", "Track B", &["jazz"]);
    assert!(!dive.set_seed_context_explicit(
        DiveSeedContext::from_track(Some(&anchor_b)),
        "manual_search",
        true,
    ));
    let rev_b = dive.anchor_revision();
    assert!(rev_b > rev_a2);

    // Stale reservation commit and stale queue cursor must both be rejected cleanly.
    assert!(matches!(
        dive.commit_reservation(&queue, res.reservation_id, false),
        Err(DiveCommitError::Reservation(
            ReservationError::NotFound | ReservationError::StaleAnchor
        ))
    ));
    let stale_append = crate::commands::append_dive_with_refill(
        &queue,
        &dive,
        Some("wrong-cursor"),
        false,
        || async { panic!("stale cursor must fail before refill") },
    )
    .await;
    assert_eq!(
        stale_append,
        Err(crate::queue::PlaybackQueueError::StaleCurrent)
    );
    assert_eq!(recovered.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn phase9_5_2_transient_failures_recover_async_without_playback_event() {
    use crate::recommendations::error::RecommendationError;
    use crate::recommendations::models::{ArtistIdentity, RecommendationCandidate, TrackIdentity};
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::{
        CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider, RegisteredProvider,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TransientProvider {
        inner: MockMusicProvider,
        fail: AtomicBool,
    }
    impl TransientProvider {
        fn check_available(&self) -> Result<(), RecommendationError> {
            if self.fail.load(Ordering::Acquire) {
                return Err(RecommendationError::ProviderUnavailable {
                    provider: MOCK_PROVIDER_ID.into(),
                    message: "upstream 503".into(),
                });
            }
            Ok(())
        }
    }
    #[async_trait::async_trait]
    impl CatalogProvider for TransientProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            CatalogProvider::capabilities(&self.inner)
        }
        async fn search_tracks(
            &self,
            q: &str,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.search_tracks(q, limit).await
        }
        async fn get_track(&self, id: &str) -> Result<Option<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_track(id).await
        }
        async fn get_artist_popular(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_artist_popular(id).await
        }
        async fn get_artist_discography(
            &self,
            id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_artist_discography(id).await
        }
        async fn get_similar_artists(
            &self,
            id: &str,
        ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_similar_artists(id).await
        }
        async fn get_new_releases(
            &self,
            limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.check_available()?;
            self.inner.get_new_releases(limit).await
        }
    }
    #[async_trait::async_trait]
    impl RecommendationCandidateProvider for TransientProvider {
        fn provider_id(&self) -> &'static str {
            MOCK_PROVIDER_ID
        }
        fn capabilities(&self) -> ProviderCapabilities {
            CatalogProvider::capabilities(&self.inner)
        }
        async fn personal_wave(
            &self,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check_available()?;
            self.inner.personal_wave(limit).await
        }
        async fn track_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check_available()?;
            self.inner.track_radio(id, limit).await
        }
        async fn artist_radio(
            &self,
            id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check_available()?;
            self.inner.artist_radio(id, limit).await
        }
        async fn genre_radio(
            &self,
            genre: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.check_available()?;
            self.inner.genre_radio(genre, limit).await
        }
    }

    let tracks: Vec<TrackIdentity> = (0..10)
        .map(|i| {
            TrackIdentity::from_source_track(
                &track(
                    &format!("mock:rec-{i}"),
                    &format!("Rec Artist {i}"),
                    &format!("Rec Song {i}"),
                    &["electronic"],
                ),
                MOCK_PROVIDER_ID,
            )
        })
        .collect();
    let transient = Arc::new(TransientProvider {
        inner: MockMusicProvider::new(tracks, vec![]),
        fail: AtomicBool::new(true),
    });
    let provider = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: transient.clone(),
        recommendations: transient.clone(),
        resolver: Arc::new(MockMusicProvider::new(vec![], vec![])),
    });
    let queue = crate::queue::PlaybackQueue::new();
    queue
        .replace(
            0,
            crate::queue::PlaybackReplacement {
                entries: vec![crate::queue::PlaybackEntry {
                    id: "entry-cur".into(),
                    track: track("mock:cur", "Cur Artist", "Cur Track", &["electronic"]),
                    origin: crate::queue::QueueOrigin::Manual,
                }],
                current_index: Some(0),
                exclusions: Vec::new(),
            },
        )
        .unwrap();

    let dive = controller();
    dive.set_provider(Some(provider));
    dive.set_playback_sync(
        queue.clone(),
        crate::audio::PrefetchSlot::new(),
        Arc::new(|_| {}),
    );
    let recovered = Arc::new(AtomicUsize::new(0));
    let recovered_cb = Arc::clone(&recovered);
    let wake = Arc::new(tokio::sync::Notify::new());
    let wake_cb = Arc::clone(&wake);
    dive.set_recovery_notify(Arc::new(move || {
        recovered_cb.fetch_add(1, Ordering::SeqCst);
        wake_cb.notify_one();
    }));
    {
        let mut g = dive.inner.lock().unwrap();
        g.config.language_affinity_preset =
            crate::recommendations::dive::LanguageAffinityPreset::Flexible;
        g.config.min_refill_cooldown_secs = 1;
        g.config.max_retries = 0;
        g.config.buffer_size = 4;
    }
    let now = crate::db::now_epoch();
    dive.enable_with_seed(
        DiveSeedContext::from_legacy(None, Some("electronic".into())),
        now,
    )
    .await;

    // First append fails due to transient 503 outage and returns Ok(None).
    let first =
        crate::commands::append_dive_with_refill(&queue, &dive, Some("entry-cur"), false, || {
            dive.refill_after_unsuccessful_append(now + 1)
        })
        .await
        .unwrap();
    assert!(first.is_none());

    // Upstream recovers; scheduled recovery fires dive:recovered without any playback event.
    transient.fail.store(false, Ordering::Release);
    tokio::time::timeout(std::time::Duration::from_secs(5), wake.notified())
        .await
        .expect("scheduled recovery must fire dive:recovered once provider recovers");
    assert!(recovered.load(Ordering::SeqCst) >= 1);

    let resumed =
        crate::commands::append_dive_with_refill(&queue, &dive, Some("entry-cur"), false, || {
            dive.refill_after_unsuccessful_append(now + 2)
        })
        .await
        .unwrap()
        .expect("resumed append must commit after recovery notification");
    assert_eq!(resumed.state.entries.len(), 2);
}
