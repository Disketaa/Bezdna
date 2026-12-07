use super::*;
use crate::db::Database;
use std::io::{Read, Write};
use std::net::TcpListener;

fn spawn_mock_server(responses: Vec<(u16, String, String)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for (status, extra_headers, body) in responses {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    format!("http://{addr}")
}

#[test]
fn works_without_token_and_caches_responses() {
    let url = spawn_mock_server(vec![(
        200,
        "X-RateLimit-Remaining: 25\r\nCache-Control: max-age=300\r\n".to_string(),
        r#"[{"percent":85.0,"recording_mbid":"685f4e9b-6b05-47ca-ba97-4b50dd9985e3","source":"recording","tag_count":3}]"#.to_string(),
    )]);

    let db = Database::open_in_memory().unwrap();
    let cache = ResponseCache::new(db, 3600);
    let pool = HttpPool::new().unwrap();
    let cfg = ListenBrainzConfig {
        api_url: url,
        ..Default::default()
    };
    let client = ListenBrainzClient::new(&pool, cfg, None, cache);
    let cancel = Arc::new(AtomicBool::new(false));

    let res1 = pool
        .runtime()
        .block_on(client.tag_radio_recordings(&["breakcore".to_string()], 0, 100, 10, &cancel))
        .unwrap();
    assert_eq!(res1.len(), 1);
    assert_eq!(
        res1[0].recording_mbid,
        "685f4e9b-6b05-47ca-ba97-4b50dd9985e3"
    );

    // Second call hits SQLite cache even though mock server only served once.
    let res2 = pool
        .runtime()
        .block_on(client.tag_radio_recordings(&["breakcore".to_string()], 0, 100, 10, &cancel))
        .unwrap();
    assert_eq!(res2.len(), 1);
}

#[test]
fn retries_on_429_and_redacts_optional_token() {
    let url = spawn_mock_server(vec![
        (
            429,
            "X-RateLimit-Reset-In: 1\r\n".to_string(),
            r#"{"error":"rate limit"}"#.to_string(),
        ),
        (
            401,
            "".to_string(),
            r#"{"error":"bad token SECRET_LB_TOKEN"}"#.to_string(),
        ),
    ]);

    let db = Database::open_in_memory().unwrap();
    let cache = ResponseCache::new(db, 3600);
    let pool = HttpPool::new().unwrap();
    let cfg = ListenBrainzConfig {
        api_url: url,
        max_retries: 2,
        base_backoff_ms: 50,
        ..Default::default()
    };
    let client = ListenBrainzClient::new(&pool, cfg, Some("SECRET_LB_TOKEN".to_string()), cache);
    let cancel = Arc::new(AtomicBool::new(false));

    let err = pool
        .runtime()
        .block_on(client.tag_radio_recordings(&["idm".to_string()], 0, 100, 5, &cancel))
        .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("401"));
    assert!(!msg.contains("SECRET_LB_TOKEN"));
}

#[test]
fn genre_metadata_isolates_cache_by_mbid_and_falls_back_to_artist_genres() {
    let url = spawn_mock_server(vec![
        (
            200,
            "".to_string(),
            r#"{"recordings":[{"id":"rec-1","title":"Track 1","length":192000,"artist-credit":[{"name":"Artist 1"}]}]}"#.to_string(),
        ),
        (
            200,
            "".to_string(),
            r#"{"id":"rec-1","title":"Track 1","length":192000,"genres":[],"tags":[{"name":"128 BPM"},{"name":"4/4"},{"name":"English"},{"name":"single"}],"artist-credit":[{"name":"Artist 1","artist":{"id":"art-1","name":"Artist 1"}}]}"#.to_string(),
        ),
        (
            200,
            "".to_string(),
            r#"{"id":"art-1","genres":[{"name":"pop"}],"tags":[{"name":"russian pop"}]}"#.to_string(),
        ),
        (
            200,
            "".to_string(),
            r#"{"recordings":[{"id":"rec-2","title":"Track 2","length":192000,"artist-credit":[{"name":"Artist 2"}]}]}"#.to_string(),
        ),
        (
            200,
            "".to_string(),
            r#"{"id":"rec-2","title":"Track 2","length":192000,"genres":[{"name":"breakcore"}],"tags":[],"artist-credit":[{"name":"Artist 2","artist":{"id":"art-2","name":"Artist 2"}}]}"#.to_string(),
        ),
    ]);

    let db = Database::open_in_memory().unwrap();
    let cache = ResponseCache::new(db, 3600);
    let pool = HttpPool::new().unwrap();
    let cfg = ListenBrainzConfig {
        musicbrainz_url: url,
        ..Default::default()
    };
    let client = ListenBrainzClient::new(&pool, cfg, None, cache);
    let cancel = Arc::new(AtomicBool::new(false));

    let meta1 = pool
        .runtime()
        .block_on(client.genre_metadata("Artist 1", "Track 1", Some(192_000), &cancel))
        .unwrap()
        .unwrap();
    assert_eq!(meta1.source, "musicbrainz_artist");
    assert_eq!(
        meta1.tags,
        vec!["128 BPM", "4/4", "English", "single", "pop", "russian pop"]
    );

    let meta2 = pool
        .runtime()
        .block_on(client.genre_metadata("Artist 2", "Track 2", Some(192_000), &cancel))
        .unwrap()
        .unwrap();
    assert_eq!(meta2.tags, vec!["breakcore".to_string()]);
}

#[test]
fn nested_metadata_preserves_tag_level_and_cache() {
    let url = spawn_mock_server(vec![(200, "Cache-Control: max-age=300\r\n".into(),
        r#"{"recording_mbid":"rec-1","artist_credit_name":"Portishead","recording_name":"Glory Box","metadata":{"tag":{"recording":[],"release_group":[{"count":18,"tag":"trip hop"}],"artist":[{"artist_mbid":"artist-1","count":7,"tag":"rock"}]}}}"#.into())]);
    let db = Database::open_in_memory().unwrap();
    let pool = HttpPool::new().unwrap();
    let client = ListenBrainzClient::new(
        &pool,
        ListenBrainzConfig {
            api_url: url,
            ..Default::default()
        },
        Some("test-token".into()),
        ResponseCache::new(db, 3600),
    );
    let cancel = Arc::new(AtomicBool::new(false));
    for _ in 0..2 {
        let result = pool
            .runtime()
            .block_on(client.genre_metadata("Portishead", "Glory Box", None, &cancel))
            .unwrap()
            .unwrap();
        assert_eq!(result.tags, vec!["trip hop"]);
        assert_eq!(result.source, "listenbrainz_release_group");
    }
}

#[test]
fn weak_listenbrainz_artist_tags_do_not_mask_recording_genres() {
    let url = spawn_mock_server(vec![
        (
            200,
            "".into(),
            r#"{"recording_mbid":"rec-1","artist_credit_name":"Artist","recording_name":"Track","recording_length":192000,"metadata":{"tag":{"recording":[],"release_group":[],"artist":[{"count":7,"tag":"electronic"}]}}}"#.into(),
        ),
        (
            200,
            "".into(),
            r#"{"id":"rec-1","title":"Track","length":192000,"genres":[{"name":"breakcore"}],"tags":[],"artist-credit":[{"name":"Artist","artist":{"id":"artist-1","name":"Artist"}}]}"#.into(),
        ),
    ]);
    let db = Database::open_in_memory().unwrap();
    let pool = HttpPool::new().unwrap();
    let client = ListenBrainzClient::new(
        &pool,
        ListenBrainzConfig {
            api_url: url.clone(),
            musicbrainz_url: url,
            ..Default::default()
        },
        Some("test-token".into()),
        ResponseCache::new(db, 3600),
    );
    let cancel = Arc::new(AtomicBool::new(false));

    let result = pool
        .runtime()
        .block_on(client.genre_metadata("Artist", "Track", Some(192_000), &cancel))
        .unwrap()
        .unwrap();
    assert_eq!(result.tags, vec!["breakcore".to_string()]);
    assert_eq!(result.source, "musicbrainz");
}

#[test]
fn genre_metadata_rejects_duration_mismatch_on_name_fallback() {
    let url = spawn_mock_server(vec![
        (
            200,
            "".into(),
            r#"{"recording_mbid":"rec-1","artist_credit_name":"Artist","recording_name":"Track","recording_length":192000,"metadata":{"tag":{"recording":[{"count":9,"tag":"breakcore"}]}}}"#.into(),
        ),
        (
            200,
            "".into(),
            r#"{"id":"rec-1","title":"Track","length":192000,"genres":[{"name":"breakcore"}],"tags":[],"artist-credit":[{"name":"Artist","artist":{"id":"artist-1","name":"Artist"}}]}"#.into(),
        ),
    ]);
    let db = Database::open_in_memory().unwrap();
    let pool = HttpPool::new().unwrap();
    let client = ListenBrainzClient::new(
        &pool,
        ListenBrainzConfig {
            api_url: url.clone(),
            musicbrainz_url: url,
            ..Default::default()
        },
        Some("test-token".into()),
        ResponseCache::new(db, 3600),
    );
    let cancel = Arc::new(AtomicBool::new(false));

    let result = pool
        .runtime()
        .block_on(client.genre_metadata("Artist", "Track", Some(109_000), &cancel))
        .unwrap();
    assert!(result.is_none());
}

#[test]
fn genre_metadata_rejects_identity_mismatch_without_mbid() {
    let url = spawn_mock_server(vec![
        (
            200,
            "".into(),
            r#"{"recording_mbid":"rec-wrong","artist_credit_name":"Other Artist","recording_name":"Track","metadata":{"tag":{"recording":[{"count":9,"tag":"breakcore"}]}}}"#.into(),
        ),
        (200, "".into(), r#"{"recordings":[]}"#.into()),
    ]);
    let db = Database::open_in_memory().unwrap();
    let pool = HttpPool::new().unwrap();
    let client = ListenBrainzClient::new(
        &pool,
        ListenBrainzConfig {
            api_url: url.clone(),
            musicbrainz_url: url,
            ..Default::default()
        },
        Some("test-token".into()),
        ResponseCache::new(db, 3600),
    );
    let cancel = Arc::new(AtomicBool::new(false));

    let result = pool
        .runtime()
        .block_on(client.genre_metadata("Artist", "Track", Some(192_000), &cancel))
        .unwrap();
    assert!(result.is_none());
}

#[test]
fn identity_rejects_wrong_artist_and_version() {
    assert!(!recording_identity_matches(
        "Artist", "Song", "Other", "Song"
    ));
    assert!(!recording_identity_matches(
        "Artist",
        "Song (Live)",
        "Artist",
        "Song"
    ));
    assert!(!recording_identity_matches(
        "Artist",
        "Song",
        "Artist",
        "Song (Remix)"
    ));
}

#[test]
fn genre_search_skips_wrong_artist_version_and_duration() {
    let url = spawn_mock_server(vec![
        (200, "".into(), r#"{"recordings":[{"id":"wrong-artist","title":"Track","length":192000,"artist-credit":[{"name":"Other"}]},{"id":"wrong-version","title":"Track (Remix)","length":192000,"artist-credit":[{"name":"Artist"}]},{"id":"wrong-duration","title":"Track","length":109000,"artist-credit":[{"name":"Artist"}]},{"id":"correct","title":"Track","length":192000,"artist-credit":[{"name":"Artist"}]}]}"#.into()),
        (200, "".into(), r#"{"id":"correct","title":"Track","length":192000,"genres":[{"name":"breakcore"}],"artist-credit":[{"name":"Artist"}]}"#.into()),
    ]);
    let db = Database::open_in_memory().unwrap();
    let pool = HttpPool::new().unwrap();
    let client = ListenBrainzClient::new(
        &pool,
        ListenBrainzConfig {
            musicbrainz_url: url,
            ..Default::default()
        },
        None,
        ResponseCache::new(db, 3600),
    );
    let result = pool
        .runtime()
        .block_on(client.genre_metadata(
            "Artist",
            "Track",
            Some(192_000),
            &Arc::new(AtomicBool::new(false)),
        ))
        .unwrap()
        .unwrap();
    assert_eq!(result.recording_mbid.as_deref(), Some("correct"));
    assert_eq!(result.tags, vec!["breakcore"]);
}

#[test]
fn genre_search_rejects_missing_duration_when_expected() {
    let url = spawn_mock_server(vec![(200, "".into(),
        r#"{"recordings":[{"id":"missing-length","title":"Track","artist-credit":[{"name":"Artist"}]}]}"#.into())]);
    let db = Database::open_in_memory().unwrap();
    let pool = HttpPool::new().unwrap();
    let client = ListenBrainzClient::new(
        &pool,
        ListenBrainzConfig {
            musicbrainz_url: url,
            ..Default::default()
        },
        None,
        ResponseCache::new(db, 3600),
    );
    let result = pool
        .runtime()
        .block_on(client.genre_metadata(
            "Artist",
            "Track",
            Some(192_000),
            &Arc::new(AtomicBool::new(false)),
        ))
        .unwrap();
    assert!(result.is_none());
}

#[test]
fn recording_batch_does_not_promote_artist_or_release_tags() {
    let url = spawn_mock_server(vec![(200, "Cache-Control: max-age=300\r\n".into(),
        r#"{"rec-1":{"recording":{"name":"Glory Box","length":192000},"artist":{"name":"Portishead","artists":[{"artist_mbid":"art-1"}]},"tag":{"recording":[{"count":8,"tag":"trip hop"}],"release_group":[{"count":18,"tag":"ambient"}],"artist":[{"artist_mbid":"art-1","count":7,"tag":"rock"}]}}}"#.into())]);
    let db = Database::open_in_memory().unwrap();
    let pool = HttpPool::new().unwrap();
    let client = ListenBrainzClient::new(
        &pool,
        ListenBrainzConfig {
            api_url: url,
            ..Default::default()
        },
        None,
        ResponseCache::new(db, 3600),
    );
    let cancel = Arc::new(AtomicBool::new(false));
    for _ in 0..2 {
        let rows = pool
            .runtime()
            .block_on(client.recording_metadata_batch(&["rec-1".into()], &cancel))
            .unwrap();
        assert_eq!(rows[0].tags, vec!["trip hop"]);
        assert_eq!(rows[0].duration_ms, Some(192_000));
    }
}
