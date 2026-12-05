/*! Offline deterministic fixtures for the Benchmark Framework. */

use crate::recommendations::models::{
    ArtistIdentity, BezdnaTrackId, ListeningEvent, TrackIdentity, UserFeedback,
};
use crate::recommendations::providers::mock::MOCK_PROVIDER_ID;
use crate::recommendations::types::FeedbackType;
use crate::sources::Track;

fn fixture_track(
    ext_id: &str,
    artist_id: &str,
    artist: &str,
    title: &str,
    genres: &[&str],
    duration_ms: u64,
    playable: bool,
) -> TrackIdentity {
    let raw = Track {
        id: format!("mock:{ext_id}"),
        title: title.to_string(),
        artist: artist.to_string(),
        duration_ms,
        release_year: Some(2023),
        thumbnail_url: None,
        avatar_url: None,
        artist_id: Some(artist_id.to_string()),
        artist_credits: vec![],
        permalink_url: None,
        playable,
        unavailable_kind: None,
        unavailable_reason: None,
        genres: genres.iter().map(|g| (*g).to_string()).collect(),
        tags: vec![],
        genre_source: Some("mock".into()),
        genre_source_level: None,
        genre_confidence: Some(1.0),
        recording_mbid: None,
    };
    TrackIdentity::from_source_track(&raw, MOCK_PROVIDER_ID)
}

pub fn offline_catalog_tracks() -> Vec<TrackIdentity> {
    vec![
        fixture_track(
            "1",
            "a1",
            "Boards of Canada",
            "Roygbiv",
            &["electronic", "idm"],
            151_000,
            true,
        ),
        fixture_track(
            "2",
            "a1",
            "Boards of Canada",
            "Dayvan Cowboy",
            &["electronic", "ambient"],
            300_000,
            true,
        ),
        fixture_track(
            "3",
            "a2",
            "Aphex Twin",
            "Xtal",
            &["electronic", "idm"],
            294_000,
            true,
        ),
        fixture_track(
            "4",
            "a2",
            "Aphex Twin",
            "Windowlicker",
            &["electronic"],
            367_000,
            true,
        ),
        fixture_track(
            "5",
            "a3",
            "Burial, Four Tet",
            "Moth",
            &["dubstep", "electronic"],
            545_000,
            true,
        ),
        fixture_track(
            "6",
            "a3",
            "Burial, Four Tet",
            "Moth (Club Remix)",
            &["electronic"],
            310_000,
            true,
        ),
        fixture_track(
            "7",
            "a4",
            "Radiohead",
            "Everything In Its Right Place",
            &["alternative", "electronic"],
            251_000,
            true,
        ),
        fixture_track(
            "8",
            "a5",
            "Portishead",
            "Roads",
            &["trip-hop", "alternative"],
            302_000,
            true,
        ),
        fixture_track(
            "9",
            "a6",
            "Deftones",
            "Digital Bath",
            &["rock", "metal"],
            255_000,
            true,
        ),
        fixture_track(
            "10",
            "a7",
            "Massive Attack",
            "Teardrop",
            &["trip-hop", "electronic"],
            330_000,
            true,
        ),
        fixture_track(
            "11",
            "a8",
            "Nils Frahm",
            "Says",
            &["ambient", "classical"],
            498_000,
            true,
        ),
        fixture_track(
            "12",
            "a9",
            "Bicep",
            "Glue",
            &["electronic", "house"],
            269_000,
            true,
        ),
        fixture_track(
            "13",
            "a10",
            "Unknown Indie",
            "Demo Cut",
            &[],
            180_000,
            false,
        ),
    ]
}

pub fn offline_catalog_artists() -> Vec<ArtistIdentity> {
    vec![
        ArtistIdentity::from_provider(MOCK_PROVIDER_ID, Some("a1"), "Boards of Canada"),
        ArtistIdentity::from_provider(MOCK_PROVIDER_ID, Some("a2"), "Aphex Twin"),
        ArtistIdentity::from_provider(MOCK_PROVIDER_ID, Some("a3"), "Burial"),
        ArtistIdentity::from_provider(MOCK_PROVIDER_ID, Some("a4"), "Radiohead"),
        ArtistIdentity::from_provider(MOCK_PROVIDER_ID, Some("a5"), "Portishead"),
        ArtistIdentity::from_provider(MOCK_PROVIDER_ID, Some("a6"), "Deftones"),
        ArtistIdentity::from_provider(MOCK_PROVIDER_ID, Some("a7"), "Massive Attack"),
        ArtistIdentity::from_provider(MOCK_PROVIDER_ID, Some("a8"), "Nils Frahm"),
        ArtistIdentity::from_provider(MOCK_PROVIDER_ID, Some("a9"), "Bicep"),
    ]
}

pub fn make_listening_event(
    idx: usize,
    track: TrackIdentity,
    played_at: i64,
    completion_ratio: f64,
) -> ListeningEvent {
    let duration_ms = track.duration_ms.unwrap_or(200_000);
    let actual_listened_ms = (duration_ms as f64 * completion_ratio) as u64;
    ListeningEvent {
        event_id: format!("evt-{idx}"),
        track,
        played_at,
        actual_listened_ms,
        duration_ms,
        completion_ratio,
        session_id: Some("bench-session".into()),
        origin: None,
    }
}

pub fn make_feedback(
    track: TrackIdentity,
    feedback_type: FeedbackType,
    created_at: i64,
) -> UserFeedback {
    UserFeedback {
        track,
        feedback_type,
        created_at,
        session_id: Some("bench-session".into()),
        actual_listened_ms: None,
    }
}

pub fn track_ids(tracks: &[TrackIdentity]) -> Vec<BezdnaTrackId> {
    tracks.iter().map(|t| t.id.clone()).collect()
}
