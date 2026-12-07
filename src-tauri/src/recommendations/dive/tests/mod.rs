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
use std::sync::atomic::{AtomicUsize, Ordering};

mod diversity;
mod enrichment;
mod language_anchor;
mod language_pool;
mod language_scheduler;
mod persistence;
mod queue_append;
mod queue_commit;
mod queue_lifecycle;
mod queue_presets;
mod reservation;
mod reservation_invalidation;
use language_pool::{setup_source_language_dive, yandex_provider, ControlledLookup};
mod language_misc;
mod language_recovery;
mod recovery_phase9_1;
mod recovery_phase9_5;
mod recovery_transient;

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

fn assert_reservation_gone(dive: &DiveController, reservation_id: u64) {
    let g = dive.inner.lock().unwrap();
    assert!(g.reservation.is_none());
    assert_eq!(
        DiveController::validate_reservation_locked(&g, reservation_id),
        Err(ReservationError::NotFound)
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

fn resolved(genres: &[&str]) -> ResolvedGenre {
    ResolvedGenre {
        genres: genres.iter().map(|genre| genre.to_string()).collect(),
        tags: vec![],
        source: "musicbrainz".into(),
        confidence: Some(0.8),
        recording_mbid: None,
    }
}
