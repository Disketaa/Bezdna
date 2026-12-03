//! Diagnostic test: Yandex Music `/artists/{id}/brief-info` popularity fields.
//!
//! Loads 30 Yandex Track IDs from the local SQLite listening history, resolves
//! each track to its artist via `/tracks/{id}`, then queries `/artists/{id}/brief-info`
//! for up to 20 unique artists.
//!
//! Run with:
//!   cargo test --manifest-path src-tauri/Cargo.toml --test yandex_brief_info_diagnostic -- --ignored --nocapture
//!
//! Requires:
//!   - Yandex Music OAuth token in OS keyring (service "bezdna", key "yandex-music")
//!   - Local SQLite database with listening_history rows (provider_track_id LIKE 'ym:%')
//!   - Outbound HTTPS access to api.music.yandex.net

use std::collections::HashSet;
use std::time::Instant;

use bezdna_lib::auth::yandex_token;
use bezdna_lib::config::Config;
use bezdna_lib::db::Database;
use bezdna_lib::error::AppError;
use bezdna_lib::sources::yandex::YandexSource;
use serde_json::Value;

const MAX_TRACKS: usize = 30;
const MAX_ARTISTS: usize = 20;

/// Load up to `limit` distinct Yandex track IDs from the local SQLite listening history.
fn load_yandex_track_ids(db: &Database, limit: usize) -> Result<Vec<String>, AppError> {
    let rows = db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT provider_track_id FROM listening_history \
             WHERE provider_track_id LIKE 'ym:%' \
             ORDER BY played_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    })?;
    Ok(rows)
}

#[test]
#[ignore = "requires Yandex Music credentials in the OS credential store, local SQLite history, and network access"]
fn yandex_brief_info_popularity_diagnostic() {
    let _token = match yandex_token() {
        Ok(Some(t)) => t,
        Ok(None) => {
            eprintln!("SKIP: No Yandex Music token in OS keyring. Run yandex_auth_start first.");
            return;
        }
        Err(e) => {
            eprintln!("SKIP: Keyring error: {e}");
            return;
        }
    };

    let db_path = match Config::db_path() {
        Some(p) => p,
        None => {
            eprintln!("SKIP: Could not resolve config directory for SQLite database");
            return;
        }
    };

    let db = match Database::open(&db_path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("SKIP: Could not open SQLite database: {e}");
            return;
        }
    };

    let track_ids = match load_yandex_track_ids(&db, MAX_TRACKS) {
        Ok(ids) if !ids.is_empty() => ids,
        Ok(_) => {
            eprintln!("SKIP: No Yandex track IDs found in listening history");
            return;
        }
        Err(e) => {
            eprintln!("SKIP: Could not query listening history: {e}");
            return;
        }
    };

    let source = match YandexSource::new() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("SKIP: Could not create Yandex source: {e}");
            return;
        }
    };

    let rt = tokio::runtime::Runtime::new().unwrap();

    println!("=== YANDEX BRIEF-INFO POPULARITY DIAGNOSTIC ===");
    println!("Tracks from history: {}", track_ids.len());
    println!(
        "{:<12} {:<20} {:<15} {:<15} {:<25} {:<8}",
        "ArtistID", "lastMonthListeners", "likesCount", "popularTracks", "first3 titles", "ms"
    );

    // Resolve each track to its artist_id via /tracks/{id}
    let mut artist_ids: HashSet<String> = HashSet::new();
    for track_id in &track_ids {
        let raw_id = track_id.strip_prefix("ym:").unwrap_or(track_id);
        match rt.block_on(source.track_metadata(raw_id)) {
            Ok(Some(track)) => {
                if let Some(artist_id) = track.artist_id {
                    artist_ids.insert(artist_id);
                }
            }
            Ok(None) => {
                eprintln!("  track {track_id}: not available");
            }
            Err(e) => {
                eprintln!("  track {track_id}: metadata error: {e}");
            }
        }
        // Rate limit: 1 request per second
        std::thread::sleep(std::time::Duration::from_secs(1));
    }

    let artist_ids: Vec<String> = artist_ids.into_iter().take(MAX_ARTISTS).collect();
    println!("\nUnique artists resolved: {} (capped at {MAX_ARTISTS})", artist_ids.len());

    let mut listeners_filled = 0u64;
    let mut likes_filled = 0u64;
    let mut popular_tracks_filled = 0u64;
    let mut min_ms = u128::MAX;
    let mut max_ms = u128::MIN;
    let mut total_ms = 0u128;

    for artist_id in &artist_ids {
        let t0 = Instant::now();
        let result = rt.block_on(source.brief_info_raw(artist_id));
        let elapsed_ms = t0.elapsed().as_millis();

        min_ms = min_ms.min(elapsed_ms);
        max_ms = max_ms.max(elapsed_ms);
        total_ms += elapsed_ms;

        match result {
            Ok(value) => {
                let result_obj = value.get("result").unwrap_or(&Value::Null);
                let stats = result_obj.get("stats").unwrap_or(&Value::Null);
                let last_month_listeners =
                    stats.get("lastMonthListeners").and_then(|v| v.as_u64());
                let likes_count = result_obj.get("likesCount").and_then(|v| v.as_u64());
                let popular_tracks = result_obj
                    .get("popularTracks")
                    .and_then(|v| v.as_array());

                let pt_count = popular_tracks.map(|arr| arr.len() as u64).unwrap_or(0);
                if last_month_listeners.is_some() {
                    listeners_filled += 1;
                }
                if likes_count.is_some() {
                    likes_filled += 1;
                }
                if pt_count > 0 {
                    popular_tracks_filled += 1;
                }

                let first3: Vec<String> = popular_tracks
                    .into_iter()
                    .flatten()
                    .take(3)
                    .filter_map(|t| {
                        t.get("title")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string())
                    })
                    .collect();

                println!(
                    "{:<12} {:<20} {:<15} {:<15} {:<25} {:<8}",
                    artist_id,
                    last_month_listeners
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "-".to_string()),
                    likes_count
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "-".to_string()),
                    pt_count,
                    first3.join(", "),
                    elapsed_ms
                );
            }
            Err(err) => {
                println!("{:<12} ERROR: {}", artist_id, err);
            }
        }

        // Rate limit: 1 request per second
        std::thread::sleep(std::time::Duration::from_secs(1));
    }

    let n = artist_ids.len() as f64;
    if n > 0.0 {
        println!("\n=== SUMMARY ===");
        println!("Artists tested: {}", artist_ids.len());
        println!(
            "lastMonthListeners fill: {:.1}% ({}/{})",
            listeners_filled as f64 * 100.0 / n,
            listeners_filled,
            artist_ids.len()
        );
        println!(
            "likesCount fill: {:.1}% ({}/{})",
            likes_filled as f64 * 100.0 / n,
            likes_filled,
            artist_ids.len()
        );
        println!(
            "popularTracks fill: {:.1}% ({}/{})",
            popular_tracks_filled as f64 * 100.0 / n,
            popular_tracks_filled,
            artist_ids.len()
        );
        println!(
            "Request time: min={}ms max={}ms avg={:.1}ms",
            min_ms,
            max_ms,
            total_ms as f64 / n
        );
    }
}
