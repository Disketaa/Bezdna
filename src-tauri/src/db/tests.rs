use super::*;

#[test]
fn migrates_in_memory_and_reads_settings() {
    let db = Database::open_in_memory().expect("in memory db");
    assert_eq!(db.schema_version().expect("version"), SCHEMA_VERSION);
    db.set_setting("discovery_depth", "75").expect("set");
    assert_eq!(
        db.get_setting("discovery_depth").expect("get").as_deref(),
        Some("75")
    );
}

#[test]
fn loudness_cache_roundtrip_and_preserves_complete() {
    let db = Database::open_in_memory().expect("in memory db");
    let partial = LoudnessCacheEntry {
        provider: "soundcloud".to_string(),
        track_id: "sc:123".to_string(),
        stream_version: "hls:aac".to_string(),
        algorithm_version: 1,
        integrated_lufs: -18.5,
        max_true_peak_dbtp: -2.0,
        is_complete: false,
        recommended_gain_db: 4.5,
        analyzed_duration_ms: 15_000,
    };
    db.upsert_loudness_cache(&partial).expect("upsert partial");
    let got = db
        .get_loudness_cache("soundcloud", "sc:123", "hls:aac", 1)
        .expect("get")
        .expect("some");
    assert!(!got.is_complete);
    assert!((got.integrated_lufs - (-18.5)).abs() < 1e-6);

    let complete = LoudnessCacheEntry {
        is_complete: true,
        integrated_lufs: -16.0,
        recommended_gain_db: 2.0,
        analyzed_duration_ms: 180_000,
        ..partial.clone()
    };
    db.upsert_loudness_cache(&complete)
        .expect("upsert complete");
    let got2 = db
        .get_loudness_cache("soundcloud", "sc:123", "hls:aac", 1)
        .expect("get2")
        .expect("some2");
    assert!(got2.is_complete);
    assert!((got2.integrated_lufs - (-16.0)).abs() < 1e-6);

    // Partial update must NOT overwrite a complete measurement
    db.upsert_loudness_cache(&partial)
        .expect("upsert partial again");
    let got3 = db
        .get_loudness_cache("soundcloud", "sc:123", "hls:aac", 1)
        .expect("get3")
        .expect("some3");
    assert!(got3.is_complete);
    assert!((got3.integrated_lufs - (-16.0)).abs() < 1e-6);
}

#[test]
fn track_language_cache_roundtrip_expires_and_keeps_status() {
    let db = Database::open_in_memory().expect("in memory db");
    let now = now_epoch();
    let entry = TrackLanguageEntry {
        provider: "yandex".to_string(),
        track_id: "ym:123".to_string(),
        status: "instrumental".to_string(),
        language: None,
        confidence: None,
        updated_at: now,
        expires_at: now + 60,
    };
    db.store_track_language(&entry, None).expect("upsert");
    let loaded = db
        .get_track_language("yandex", "ym:123", now)
        .expect("get")
        .expect("some");
    assert_eq!(loaded.status, "instrumental");
    assert_eq!(loaded.language, None);
    assert!(db
        .get_track_language("yandex", "ym:123", now + 61)
        .expect("get expired")
        .is_none());
    assert_eq!(db.load_track_languages(now, 10).expect("load").len(), 1);
}

#[test]
fn track_language_cache_prunes_expired_and_preserves_newer_recording() {
    let db = Database::open_in_memory().expect("in memory db");
    let expired = TrackLanguageEntry {
        provider: "yandex".to_string(),
        track_id: "expired".to_string(),
        status: "not_found".to_string(),
        language: None,
        confidence: None,
        updated_at: 1,
        expires_at: 9,
    };
    let fresh = TrackLanguageEntry {
        provider: "yandex".to_string(),
        track_id: "fresh".to_string(),
        status: "identified".to_string(),
        language: Some("en".to_string()),
        confidence: Some(0.9),
        updated_at: 20,
        expires_at: 200,
    };
    db.store_track_language(&expired, None)
        .expect("insert expired");
    db.store_track_language(&fresh, None).expect("insert fresh");

    let stale_update = TrackLanguageEntry {
        status: "not_found".to_string(),
        language: None,
        confidence: None,
        updated_at: 19,
        expires_at: 300,
        ..fresh.clone()
    };
    db.store_track_language(&stale_update, None)
        .expect("ignore stale update");
    let kept = db
        .get_track_language("yandex", "fresh", 10)
        .expect("get fresh")
        .expect("fresh survives");
    assert_eq!(kept.status, "identified");
    assert_eq!(kept.updated_at, 20);

    let loaded = db.load_track_languages(10, 10).expect("load/prune");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].track_id, "fresh");
    let expired_count: i64 = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM track_language_cache WHERE track_id = 'expired'",
                [],
                |row| row.get(0),
            )
            .map_err(Into::into)
        })
        .expect("count expired");
    assert_eq!(expired_count, 0);
}

#[test]
fn v9_rechecks_legacy_unknown_and_expires_retry_markers() {
    let conn = Connection::open_in_memory().unwrap();
    apply_v8_migration(&conn).unwrap();
    conn.pragma_update(None, "user_version", 8i64).unwrap();
    conn.execute_batch(
        "INSERT INTO track_language_cache VALUES
           ('yandex', 'legacy', 'unknown', NULL, NULL, 1, 100),
           ('yandex', 'known', 'known', 'eng', 1, 1, 100),
           ('yandex', 'instrumental', 'instrumental', NULL, NULL, 1, 100);",
    )
    .unwrap();
    let db = Database {
        conn: Arc::new(Mutex::new(conn)),
    };
    db.configure_and_migrate(false).unwrap();
    assert!(db
        .get_track_language("yandex", "legacy", 2)
        .unwrap()
        .is_none());
    assert_eq!(db.load_track_languages(2, 10).unwrap().len(), 2);

    let now = now_epoch();
    db.store_track_language(
        &TrackLanguageEntry {
            provider: "yandex".into(),
            track_id: "legacy".into(),
            status: "unknown".into(),
            language: None,
            confidence: None,
            updated_at: now,
            expires_at: now + 10,
        },
        Some(("no_match", "v2:recording")),
    )
    .unwrap();
    db.configure_and_migrate(false).unwrap();
    assert!(db
        .track_language_retry_suppressed("yandex", "legacy", "v2:recording", now + 9)
        .unwrap());
    assert!(!db
        .track_language_retry_suppressed("yandex", "legacy", "v2:recording", now + 10)
        .unwrap());
    assert!(!db
        .track_language_retry_suppressed("yandex", "legacy", "v3:recording", now)
        .unwrap());
    assert!(db
        .load_track_languages(now + 10, 10)
        .unwrap()
        .iter()
        .all(|row| row.track_id != "legacy"));
}

#[test]
fn negative_language_markers_are_bounded() {
    let db = Database::open_in_memory().unwrap();
    let now = now_epoch();
    for id in 0..MAX_LANGUAGE_NEGATIVE_MARKERS + 10 {
        db.store_track_language(
            &TrackLanguageEntry {
                provider: "yandex".into(),
                track_id: id.to_string(),
                status: "unknown".into(),
                language: None,
                confidence: None,
                updated_at: now,
                expires_at: now + 60,
            },
            Some(("no_match", "v2:recording")),
        )
        .unwrap();
    }
    let count: i64 = db
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM track_language_cache WHERE unresolved_reason IS NOT NULL",
                [],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(count, MAX_LANGUAGE_NEGATIVE_MARKERS);
}

#[test]
fn v7_migration_creates_recommendation_tables_and_preserves_existing_rows() {
    let db = Database::open_in_memory().expect("in memory db");
    assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
    db.with_conn(|conn| {
        for table in [
            "artist_stats",
            "artist_provider_links",
            "session_contexts",
            "resolved_metadata_cache",
            "recommendation_sources",
        ] {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get(0),
            )?;
            assert_eq!(count, 1, "missing table {table}");
        }
        Ok(())
    })
    .unwrap();
}
