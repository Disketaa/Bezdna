//! Exploratory genre-relative popularity diagnostic for Yandex Music.
//!
//! Loads recent Yandex tracks from the local listening history, resolves each
//! track's genres and primary artist, then joins monthly artist listeners and
//! the artist's ordered popularTracks list. The resulting per-genre percentiles
//! describe only this listening-history sample, not the Yandex catalog.
//!
//! Run with:
//!   cargo test --manifest-path src-tauri/Cargo.toml --test yandex_genre_popularity_diagnostic -- --ignored --nocapture

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use bezdna_lib::auth::yandex_token;
use bezdna_lib::config::Config;
use bezdna_lib::db::Database;
use bezdna_lib::error::AppError;
use bezdna_lib::sources::yandex::YandexSource;
use serde_json::Value;

const MAX_TRACKS: usize = 30;
const MAX_ARTISTS: usize = 30;
const REQUEST_GAP: Duration = Duration::from_secs(1);

struct TrackSample {
    track_id: String,
    title: String,
    artist: String,
    artist_id: String,
    genres: Vec<String>,
    genre_source: String,
}

struct ArtistPopularity {
    listeners: Option<u64>,
    popular_track_ranks: HashMap<String, usize>,
    genres: Vec<String>,
}

fn load_yandex_track_ids(db: &Database, limit: usize) -> Result<Vec<String>, AppError> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT provider_track_id FROM listening_history \
             WHERE provider_track_id LIKE 'ym:%' \
             ORDER BY played_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |row| row.get::<_, String>(0))?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row?);
        }
        Ok(ids)
    })
}

fn as_id(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_u64().map(|id| id.to_string()))
}

fn monthly_listeners(brief_info: &Value) -> Option<u64> {
    brief_info["result"]["stats"]["lastMonthListeners"]
        .as_u64()
        .or_else(|| brief_info["result"]["artist"]["stats"]["lastMonthListeners"].as_u64())
}

fn quantile(sorted: &[u64], percentile: f64) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let index = ((sorted.len() - 1) as f64 * percentile).round() as usize;
    sorted.get(index).copied()
}

fn sample_percentile(sorted: &[u64], value: u64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let below = sorted.iter().filter(|&&other| other < value).count();
    let equal = sorted.iter().filter(|&&other| other == value).count();
    Some((below as f64 + equal as f64 / 2.0) * 100.0 / sorted.len() as f64)
}

#[test]
#[ignore = "requires Yandex Music credentials in OS keyring, local listening history, and network access"]
fn yandex_genre_popularity_diagnostic() {
    match yandex_token() {
        Ok(Some(_)) => {}
        Ok(None) => {
            eprintln!("SKIP: No Yandex Music token in OS keyring. Connect Yandex Music first.");
            return;
        }
        Err(error) => {
            eprintln!("SKIP: Keyring error: {error}");
            return;
        }
    }

    let Some(db_path) = Config::db_path() else {
        eprintln!("SKIP: Could not resolve the SQLite database path");
        return;
    };
    let db = match Database::open(&db_path) {
        Ok(db) => db,
        Err(error) => {
            eprintln!("SKIP: Could not open SQLite database: {error}");
            return;
        }
    };
    let track_ids = match load_yandex_track_ids(&db, MAX_TRACKS) {
        Ok(ids) if !ids.is_empty() => ids,
        Ok(_) => {
            eprintln!("SKIP: No Yandex tracks found in listening_history");
            return;
        }
        Err(error) => {
            eprintln!("SKIP: Could not query listening_history: {error}");
            return;
        }
    };
    let source = match YandexSource::new() {
        Ok(source) => source,
        Err(error) => {
            eprintln!("SKIP: Could not initialize Yandex client: {error}");
            return;
        }
    };
    let runtime = tokio::runtime::Runtime::new().expect("Tokio runtime");

    println!("=== YANDEX GENRE-RELATIVE POPULARITY SAMPLE ===");
    println!(
        "History tracks: {}; max unique artists: {}",
        track_ids.len(),
        MAX_ARTISTS
    );

    let mut samples = Vec::new();
    let mut artist_ids = Vec::new();
    let mut seen_artists = HashSet::new();
    let mut metadata_ok = 0usize;

    for (index, track_id) in track_ids.iter().enumerate() {
        let raw_id = track_id.strip_prefix("ym:").unwrap_or(track_id);
        match runtime.block_on(source.track_metadata(raw_id)) {
            Ok(Some(track)) => {
                metadata_ok += 1;
                let Some(artist_id) = track.artist_id.clone() else {
                    eprintln!("Track metadata has no primary artist ID: {track_id}");
                    continue;
                };
                if seen_artists.insert(artist_id.clone()) && artist_ids.len() < MAX_ARTISTS {
                    artist_ids.push(artist_id.clone());
                }
                let genre_source = match track.genre_source_level {
                    Some(level) => format!("yandex_{level:?}").to_ascii_lowercase(),
                    None => "unknown".to_owned(),
                };
                samples.push(TrackSample {
                    track_id: track_id.clone(),
                    title: track.title,
                    artist: track.artist,
                    artist_id,
                    genres: track.genres,
                    genre_source,
                });
            }
            Ok(None) => eprintln!("Track metadata unavailable: {track_id}"),
            Err(error) => eprintln!("Track metadata failed for {track_id}: {error}"),
        }
        if index + 1 < track_ids.len() {
            std::thread::sleep(REQUEST_GAP);
        }
    }

    println!(
        "Track metadata resolved: {metadata_ok}/{}; linked compositions: {}; unique primary artists: {}",
        track_ids.len(),
        samples.len(),
        artist_ids.len()
    );

    let mut popularity_by_artist = HashMap::new();
    for (index, artist_id) in artist_ids.iter().enumerate() {
        match runtime.block_on(source.brief_info_raw(artist_id)) {
            Ok(brief) => {
                let artist_genres = brief["result"]["artist"]["genres"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                let popular_track_ranks = brief["result"]["popularTracks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(index, track)| as_id(&track["id"]).map(|id| (id, index + 1)))
                    .collect();
                popularity_by_artist.insert(
                    artist_id.clone(),
                    ArtistPopularity {
                        listeners: monthly_listeners(&brief),
                        popular_track_ranks,
                        genres: artist_genres,
                    },
                );
            }
            Err(error) => {
                eprintln!("brief-info failed for artist {artist_id}: {error}");
            }
        }
        if index + 1 < artist_ids.len() {
            std::thread::sleep(REQUEST_GAP);
        }
    }

    // Use track/album genre when present; artist genre is a labelled fallback.
    let mut genre_artists: HashMap<String, HashMap<String, u64>> = HashMap::new();
    let mut track_genre_filled = 0usize;
    let mut any_genre_filled = 0usize;
    let mut listener_filled = 0usize;
    let mut ranked_tracks = 0usize;
    for sample in &samples {
        let Some(popularity) = popularity_by_artist.get(&sample.artist_id) else {
            continue;
        };
        if popularity.listeners.is_some() {
            listener_filled += 1;
        }
        let raw_track_id = sample
            .track_id
            .strip_prefix("ym:")
            .unwrap_or(&sample.track_id);
        if popularity.popular_track_ranks.contains_key(raw_track_id) {
            ranked_tracks += 1;
        }
        if !sample.genres.is_empty() {
            track_genre_filled += 1;
        }
        let genres = if sample.genres.is_empty() {
            &popularity.genres
        } else {
            &sample.genres
        };
        if !genres.is_empty() {
            any_genre_filled += 1;
        }
        if let Some(listeners) = popularity.listeners {
            for genre in genres {
                genre_artists
                    .entry(genre.trim().to_ascii_lowercase())
                    .or_default()
                    .insert(sample.artist_id.clone(), listeners);
            }
        }
    }

    let mut genre_distributions: HashMap<String, Vec<u64>> = genre_artists
        .iter()
        .map(|(genre, artists)| {
            let mut values: Vec<_> = artists.values().copied().collect();
            values.sort_unstable();
            (genre.clone(), values)
        })
        .collect();

    println!("\n=== COMPOSITION → GENRE → ARTIST AUDIENCE ===");
    println!("track_id | composition | genre(s) [source] | artist_id/name | lastMonthListeners | sample genre percentile | popularTracks rank");
    for sample in &samples {
        let popularity = popularity_by_artist.get(&sample.artist_id);
        let raw_track_id = sample
            .track_id
            .strip_prefix("ym:")
            .unwrap_or(&sample.track_id);
        let rank = popularity.and_then(|p| p.popular_track_ranks.get(raw_track_id));
        let genres = if sample.genres.is_empty() {
            popularity.map(|p| p.genres.as_slice()).unwrap_or_default()
        } else {
            sample.genres.as_slice()
        };
        let genre_display = if genres.is_empty() {
            "unknown".to_owned()
        } else {
            genres.join(", ")
        };
        let genre_source = if sample.genres.is_empty() {
            if genres.is_empty() {
                "unknown"
            } else {
                "yandex_artist_fallback"
            }
        } else {
            &sample.genre_source
        };
        let percentile = popularity.and_then(|p| {
            let listeners = p.listeners?;
            let genre = genres.first()?.trim().to_ascii_lowercase();
            sample_percentile(genre_distributions.get(&genre)?, listeners)
        });
        println!(
            "{} | {} - {} | {} [{}] | {} / {} | {} | {} | {}",
            sample.track_id,
            sample.artist,
            sample.title,
            genre_display,
            genre_source,
            sample.artist_id,
            sample.artist,
            popularity
                .and_then(|p| p.listeners)
                .map(|n| n.to_string())
                .unwrap_or_else(|| "unknown".to_owned()),
            percentile
                .map(|p| format!("{p:.1}% (sample only)"))
                .unwrap_or_else(|| "unknown".to_owned()),
            rank.map(|n| format!("#{n}"))
                .unwrap_or_else(|| "not in returned list (rank unknown)".to_owned())
        );
    }

    let mut genre_rows: Vec<_> = genre_distributions.drain().collect();
    genre_rows.sort_by(|a, b| a.0.cmp(&b.0));
    println!("\n=== SAMPLE DISTRIBUTION BY GENRE (unique linked artists) ===");
    println!("genre | n | p10 listeners | p50/median | p90 listeners");
    for (genre, values) in &genre_rows {
        println!(
            "{} | {} | {} | {} | {}",
            genre,
            values.len(),
            quantile(values, 0.10).unwrap_or_default(),
            quantile(values, 0.50).unwrap_or_default(),
            quantile(values, 0.90).unwrap_or_default()
        );
    }
    println!("\n=== COVERAGE ===");
    println!(
        "composition genre from track/album: {track_genre_filled}/{}",
        samples.len()
    );
    println!(
        "genre including artist fallback: {any_genre_filled}/{}",
        samples.len()
    );
    println!(
        "monthly artist listeners: {listener_filled}/{}",
        samples.len()
    );
    println!(
        "composition found in artist popularTracks: {ranked_tracks}/{}",
        samples.len()
    );
    println!("Caution: history-derived, small, non-random sample; these percentiles must not be used as catalog-wide genre baselines.");
}
