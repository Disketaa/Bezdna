use super::*;
use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
use crate::recommendations::listening::{InterruptionReason, PlaybackOrigin};

fn make_event(
    id: &str,
    track_idx: usize,
    kind: ListeningEventKind,
    ts: i64,
    ratio: f64,
) -> RichListeningEvent {
    let track = offline_catalog_tracks().remove(track_idx);
    let dur = track.duration_ms.unwrap_or(200_000);
    RichListeningEvent {
        playback_id: Some(format!("pb-{id}")),
        event_id: format!("evt-{id}"),
        kind,
        artists: track.artists.clone(),
        track,
        origin: PlaybackOrigin::ManualSearch,
        session_id: None,
        started_at: ts,
        ended_at: ts + 180,
        actual_listened_ms: (dur as f64 * ratio) as u64,
        duration_ms: dur,
        completion_ratio: ratio,
        interruption: InterruptionReason::None,
    }
}

fn cache_mapping(db: &Database, event: &RichListeningEvent, confidence: f64) {
    let reference = &event.track.external_refs[0];
    let track = crate::sources::Track {
        id: reference.external_id.clone(),
        title: event.track.title.clone(),
        artist: event.track.artists[0].name.clone(),
        duration_ms: event.duration_ms,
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
        recording_mbid: Some("recording-1".into()),
    };
    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO provider_track_mappings (canonical_key, provider, status, provider_track_id, track_json, confidence, updated_at, expires_at, recording_mbid) VALUES (?1, ?2, 'matched', ?3, ?4, ?5, 0, ?6, 'recording-1')",
            rusqlite::params![event.track.canonical_key, reference.provider, reference.external_id, serde_json::to_string(&track).unwrap(), confidence, crate::db::now_epoch() + 3600],
        )?;
        Ok(())
    }).unwrap();
}

fn cache_genre(db: &Database, key: &str, confidence: f64) {
    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO genre_cache (cache_key, artist, title, genres_json, tags_json, source, confidence, recording_mbid, fetched_at, expires_at) VALUES (?1, 'artist', 'title', '[\"techno\"]', '[]', 'musicbrainz', ?2, 'recording-1', 0, ?3)",
            rusqlite::params![key, confidence, crate::db::now_epoch() + 3600],
        )?;
        Ok(())
    }).unwrap();
}

#[test]
fn load_recovers_journal_metadata_without_replaying_or_overwriting_history() {
    let db = Database::open_in_memory().unwrap();
    let config = RecommendationEngineConfig::default();
    let mut event = make_event(
        "metadata",
        0,
        ListeningEventKind::PlaybackEnd,
        1_000_000,
        0.95,
    );
    event.track.genres.clear();
    let mut engine = ListeningIntelligenceEngine::new(config.clone());
    engine.ingest_event(event.clone(), 1_000_180);
    engine.save_to_db(&db).unwrap();
    let before = db
        .get_setting("listening_intelligence_snapshot_v1")
        .unwrap()
        .unwrap();
    cache_mapping(&db, &event, 0.95);
    cache_genre(&db, "one", 0.95);
    let mut loaded = ListeningIntelligenceEngine::load_or_rebuild(&db, config, 1_000_180).unwrap();
    let snapshot = loaded.snapshot();
    assert_eq!(
        snapshot.events.as_ref().unwrap()[0].track.genres,
        vec!["techno"]
    );
    assert_eq!(snapshot.total_meaningful_events, 1);
    assert_eq!(snapshot.untagged_events, 1);
    assert!(snapshot.timescales.long_term.genres.is_empty());
    assert_eq!(
        loaded.ingest_event(event, 1_000_180),
        EventAcceptResult::DuplicateIgnored
    );
    assert_eq!(
        db.get_setting("listening_intelligence_snapshot_v1")
            .unwrap()
            .unwrap(),
        before
    );
}

#[test]
fn recovery_rejects_weak_and_ambiguous_cache_entries() {
    let db = Database::open_in_memory().unwrap();
    let mut event = make_event("weak", 0, ListeningEventKind::PlaybackEnd, 1_000_000, 0.95);
    event.track.genres.clear();
    cache_mapping(&db, &event, 0.5);
    cache_genre(&db, "one", 0.95);
    let mut events = vec![event.clone()];
    ProfilePersistence::recover_event_metadata(&db, &mut events).unwrap();
    assert!(events[0].track.genres.is_empty());
    db.with_conn(|conn| {
        conn.execute("UPDATE provider_track_mappings SET confidence = 0.95", [])?;
        Ok(())
    })
    .unwrap();
    cache_genre(&db, "two", 0.95);
    ProfilePersistence::recover_event_metadata(&db, &mut events).unwrap();
    assert!(events[0].track.genres.is_empty());
    events[0].track.external_refs.clear();
    db.with_conn(|conn| {
        conn.execute("DELETE FROM genre_cache WHERE cache_key = 'two'", [])?;
        Ok(())
    })
    .unwrap();
    ProfilePersistence::recover_event_metadata(&db, &mut events).unwrap();
    assert!(events[0].track.genres.is_empty());
}

#[test]
fn splits_multi_artist_weight_without_doubling_and_persists_roundtrip() {
    let db = Database::open_in_memory().unwrap();
    let mut engine = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
    // Track index 4 is "Burial, Four Tet - Moth" (2 artists)
    let ev = make_event(
        "multi-1",
        4,
        ListeningEventKind::PlaybackEnd,
        1_000_000,
        0.95,
    );
    engine.ingest_event(ev, 1_000_180);

    let a_sum: f64 = engine
        .artists()
        .artists
        .values()
        .map(|a| a.long_term_affinity)
        .sum();
    // Listen90 = +1.5 total across both artists (0.75 each), never 3.0!
    assert!(
        (a_sum - 1.5).abs() < 0.05,
        "expected ~1.5 total, got {a_sum}"
    );

    engine.save_to_db(&db).unwrap();
    let reloaded = ListeningIntelligenceEngine::load_or_rebuild(
        &db,
        RecommendationEngineConfig::default(),
        1_000_180,
    )
    .unwrap();
    assert_eq!(reloaded.artists().artists.len(), 2);
    assert_eq!(
        reloaded.cold_start_stage(),
        ColdStartStage::LowConfidenceProfile
    );
}

#[test]
fn manual_selection_updates_session_profile() {
    let mut engine = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
    let event = make_event(
        "manual",
        0,
        ListeningEventKind::ManualSelect,
        1_000_000,
        0.0,
    );
    let artist = event.artists[0].id.0.clone();
    assert!(matches!(
        engine.ingest_event(event, 1_000_180),
        EventAcceptResult::Accepted { .. }
    ));
    assert!(engine
        .snapshot()
        .timescales
        .session
        .artists
        .contains_key(&artist));
}

#[test]
fn handles_tracks_without_genre_metadata_and_single_skip_gracefully() {
    let mut engine = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
    // Track index 12 has empty genres
    let ev1 = make_event(
        "no-genre",
        12,
        ListeningEventKind::PlaybackEnd,
        1_000_000,
        0.95,
    );
    engine.ingest_event(ev1, 1_000_180);
    assert_eq!(engine.untagged_events, 1);
    assert_eq!(engine.artists().artists.len(), 1);

    // Single skip on another artist must NOT mark artist as disliked
    let skip = make_event("skip-1", 0, ListeningEventKind::Skip, 1_000_500, 0.05);
    let artist_id = skip.track.artists[0].id.0.clone();
    engine.ingest_event(skip, 1_000_505);
    let a = engine.artists().artists.get(&artist_id).unwrap();
    assert!(!a.is_disliked());
}

#[test]
fn journal_recovers_missing_aggregates_and_deduplicates_after_restart() {
    let db = Database::open_in_memory().unwrap();
    let config = RecommendationEngineConfig::default();
    let mut engine = ListeningIntelligenceEngine::new(config.clone());
    let event = make_event(
        "recovery",
        4,
        ListeningEventKind::PlaybackEnd,
        1_000_000,
        0.95,
    );
    engine
        .ingest_event_and_save(&db, event.clone(), 1_000_180)
        .unwrap();
    let raw = db
        .get_setting("listening_intelligence_snapshot_v1")
        .unwrap()
        .unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&raw).unwrap();
    value.as_object_mut().unwrap().remove("artists");
    db.set_setting("listening_intelligence_snapshot_v1", &value.to_string())
        .unwrap();
    let mut recovered =
        ListeningIntelligenceEngine::load_or_rebuild(&db, config, 1_000_180).unwrap();
    assert_eq!(recovered.artists().artists.len(), 2);
    assert_eq!(
        recovered.ingest_event(event, 1_000_180),
        EventAcceptResult::DuplicateIgnored
    );
    assert!(recovered
        .artists()
        .artists
        .values()
        .all(|artist| artist.play_count == 1));
}

#[test]
fn bounded_journal_keeps_aggregates_and_recent_dedup_after_restart() {
    let db = Database::open_in_memory().unwrap();
    let config = RecommendationEngineConfig::default();
    let mut engine = ListeningIntelligenceEngine::new(config.clone());
    for i in 0..=JOURNAL_MAX_EVENTS {
        let event = make_event(
            &format!("bounded-{i}"),
            0,
            ListeningEventKind::PlaybackEnd,
            1_000_000 + i as i64 * 200,
            0.95,
        );
        engine.ingest_event(event, 1_100_000);
    }
    let snapshot = engine.snapshot();
    assert!(!snapshot.journal_complete);
    assert!(snapshot.events.as_ref().unwrap().len() <= JOURNAL_MAX_EVENTS);
    assert_eq!(
        snapshot.artists.artists.values().next().unwrap().play_count,
        257
    );
    engine.save_to_db(&db).unwrap();
    let mut loaded = ListeningIntelligenceEngine::load_or_rebuild(&db, config, 1_100_000).unwrap();
    let recent = make_event(
        "bounded-256",
        0,
        ListeningEventKind::PlaybackEnd,
        1_000_000 + 256 * 200,
        0.95,
    );
    assert_eq!(
        loaded.ingest_event(recent, 1_100_000),
        EventAcceptResult::DuplicateIgnored
    );
    assert_eq!(
        loaded.artists().artists.values().next().unwrap().play_count,
        257
    );
}

#[test]
fn incremental_journal_matches_full_serialization_at_boundaries() {
    let config = RecommendationEngineConfig::default();
    let mut engine = ListeningIntelligenceEngine::new(config.clone());
    let mut reference = Vec::new();
    let mut complete = true;
    let mut append = |engine: &mut ListeningIntelligenceEngine, event: RichListeningEvent| {
        reference.push(event.clone());
        let expected_changed =
            ListeningIntelligenceEngine::trim_journal(&mut reference, &mut complete);
        assert_eq!(engine.append_journal(event), expected_changed);
        assert_eq!(engine.journal_complete, complete);
        assert_eq!(
            serde_json::to_vec(&engine.events).unwrap(),
            serde_json::to_vec(&reference).unwrap()
        );
        assert_eq!(
            engine.journal_sizes.as_ref().unwrap().0,
            serde_json::to_vec(&reference).unwrap().len()
        );
    };

    for i in 0..JOURNAL_MAX_EVENTS + 10 {
        let mut event = make_event(
            &format!("count-{i}"),
            0,
            ListeningEventKind::PlaybackEnd,
            i as i64,
            0.95,
        );
        event.track.title = "quote\" slash\\ newline\n \u{00e9}".into();
        append(&mut engine, event);
    }
    engine = ListeningIntelligenceEngine::from_snapshot(config, engine.snapshot());
    assert_eq!(
        engine.journal_sizes.as_ref().unwrap().0,
        serde_json::to_vec(&engine.events).unwrap().len()
    );
    append(
        &mut engine,
        make_event("restored", 0, ListeningEventKind::PlaybackEnd, 999, 0.95),
    );
    // Exercise the full-serialization fallback.
    engine.journal_sizes = None;
    append(
        &mut engine,
        make_event("fallback", 0, ListeningEventKind::PlaybackEnd, 1000, 0.95),
    );

    /* A single event whose JSON array is exactly at the byte limit must survive;
    one additional byte must remove it. */
    for extra in [0, 1] {
        let mut engine = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
        let mut event = make_event("byte-boundary", 0, ListeningEventKind::PlaybackEnd, 0, 0.95);
        event.track.title.clear();
        let base = serde_json::to_vec(&vec![&event]).unwrap().len();
        event.track.title = "x".repeat(JOURNAL_MAX_BYTES - base + extra);
        assert_eq!(
            serde_json::to_vec(&vec![&event]).unwrap().len(),
            JOURNAL_MAX_BYTES + extra
        );
        let mut snapshot = engine.snapshot();
        snapshot.events = Some(vec![event.clone()]);
        let restored = ListeningIntelligenceEngine::from_snapshot(
            RecommendationEngineConfig::default(),
            snapshot,
        );
        let mut reference = vec![event.clone()];
        let mut complete = true;
        let expected = ListeningIntelligenceEngine::trim_journal(&mut reference, &mut complete);
        assert_eq!(
            serde_json::to_vec(&restored.events).unwrap(),
            serde_json::to_vec(&reference).unwrap()
        );
        assert_eq!(restored.journal_complete, complete);
        assert_eq!(
            restored.journal_sizes.as_ref().unwrap().0,
            serde_json::to_vec(&reference).unwrap().len()
        );
        assert_eq!(engine.append_journal(event), expected);
        assert_eq!(
            serde_json::to_vec(&engine.events).unwrap(),
            serde_json::to_vec(&reference).unwrap()
        );
        assert_eq!(engine.journal_complete, complete);
        assert_eq!(
            engine.journal_sizes.as_ref().unwrap().0,
            serde_json::to_vec(&reference).unwrap().len()
        );
    }
}

#[test]
fn incremental_journal_repeated_byte_trims_match_restored_legacy_journal() {
    let config = RecommendationEngineConfig::default();
    let make_large = |i: usize| {
        let mut event = make_event(
            &format!("large-{i}"),
            0,
            ListeningEventKind::PlaybackEnd,
            i as i64,
            0.95,
        );
        event.track.title = format!("{}\\\"\n{}", "\u{00e9}\u{1f3b5}".repeat(55_000), i);
        event
    };
    let mut reference: Vec<_> = (0..5).map(make_large).collect();
    let mut complete = true;
    let mut snapshot = ListeningIntelligenceEngine::new(config.clone()).snapshot();
    snapshot.events = Some(reference.clone());
    ListeningIntelligenceEngine::trim_journal(&mut reference, &mut complete);
    let mut engine = ListeningIntelligenceEngine::from_snapshot(config, snapshot);
    for i in 5..12 {
        let expected_bytes = serde_json::to_vec(&reference).unwrap();
        assert_eq!(serde_json::to_vec(&engine.events).unwrap(), expected_bytes);
        assert_eq!(
            engine.journal_sizes.as_ref().unwrap().0,
            expected_bytes.len()
        );
        assert_eq!(engine.journal_complete, complete);
        let event = make_large(i);
        reference.push(event.clone());
        let changed = ListeningIntelligenceEngine::trim_journal(&mut reference, &mut complete);
        assert!(changed, "each append must exercise byte-limit trimming");
        assert_eq!(engine.append_journal(event), changed);
    }
    let expected_bytes = serde_json::to_vec(&reference).unwrap();
    assert_eq!(serde_json::to_vec(&engine.events).unwrap(), expected_bytes);
    assert_eq!(
        engine.journal_sizes.as_ref().unwrap().0,
        expected_bytes.len()
    );
    assert_eq!(engine.journal_complete, complete);
}

#[test]
fn incomplete_legacy_snapshot_is_not_rebuilt_or_overwritten() {
    let db = Database::open_in_memory().unwrap();
    let mut engine = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
    engine.journal_complete = false;
    engine.save_to_db(&db).unwrap();
    let raw = db
        .get_setting("listening_intelligence_snapshot_v1")
        .unwrap()
        .unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&raw).unwrap();
    value.as_object_mut().unwrap().remove("artists");
    let damaged = value.to_string();
    db.set_setting("listening_intelligence_snapshot_v1", &damaged)
        .unwrap();
    assert!(ListeningIntelligenceEngine::load_or_rebuild(
        &db,
        RecommendationEngineConfig::default(),
        0
    )
    .is_err());
    assert_eq!(
        db.get_setting("listening_intelligence_snapshot_v1")
            .unwrap()
            .unwrap(),
        damaged
    );
}

#[test]
fn unlike_cancels_previous_like_without_creating_negative_preference() {
    let mut engine = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
    let like = make_event("l-1", 0, ListeningEventKind::Like, 1_000_000, 1.0);
    let artist_id = like.track.artists[0].id.0.clone();
    engine.ingest_event(like, 1_000_000);
    let after_like = engine
        .artists()
        .artists
        .get(&artist_id)
        .unwrap()
        .long_term_affinity;
    assert!((after_like - 5.0).abs() < 0.01);

    let unlike = make_event("ul-1", 0, ListeningEventKind::Unlike, 1_000_010, 1.0);
    engine.ingest_event(unlike, 1_000_010);
    let after_unlike = engine
        .artists()
        .artists
        .get(&artist_id)
        .unwrap()
        .long_term_affinity;
    assert!(
        after_unlike.abs() < 0.01,
        "expected ~0.0 after unlike, got {after_unlike}"
    );

    // Unlike without prior Like must NOT create negative preference
    let unlike_unliked = make_event("ul-2", 2, ListeningEventKind::Unlike, 1_000_020, 1.0);
    let a2_id = unlike_unliked.track.artists[0].id.0.clone();
    engine.ingest_event(unlike_unliked, 1_000_020);
    let a2_aff = engine
        .artists()
        .artists
        .get(&a2_id)
        .unwrap()
        .long_term_affinity;
    assert!(
        a2_aff >= 0.0,
        "unlike without like must not go negative: {a2_aff}"
    );
}
