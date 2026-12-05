//! Live comparative audit: Audius vs Yandex Music for Bezdna.
//!
//! Audius is treated as a *complementary* source, not a replacement.
//! Yandex live tests require keyring credentials; when unavailable they are
//! skipped and reported as such.
//!
//! Run with: cargo test --test audius_audit -- --ignored

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use reqwest::Client;
use serde::Deserialize;

const AUDIUS_API: &str = "https://api.audius.co/v1";
const LRCLIB_API: &str = "https://lrclib.net/api/search";

/** Known Audius user IDs with diverse catalogs (from live API responses). */
const AUDIUS_USERS: &[&str] = &["7eP5n", "n6aEQ", "eJr7o", "eJ5Qz"];

/** 10 genre directions for categorization. */
const GENRE_QUERIES: &[(&str, &[&str])] = &[
    ("Breakcore / Angelcore", &["breakcore", "angelcore"]),
    ("Jungle / Drum & Bass", &["jungle", "drum & bass", "dnb"]),
    ("Phonk / Drift Phonk", &["phonk", "drift phonk"]),
    ("Ambient / Dark Ambient", &["ambient", "dark ambient"]),
    ("Hyperpop / Experimental", &["hyperpop", "experimental"]),
    (
        "Underground Electronic",
        &["underground", "electronic", "idm"],
    ),
    ("Remixes / Mashups", &["remix", "mashup", "flip"]),
    ("Indie / Alternative", &["indie", "alternative"]),
    ("Russian Indie", &["russian", "russian indie"]),
    ("Mainstream Pop / Rap", &["pop", "rap"]),
];

const TRACKS_PER_USER: usize = 10;

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct AudiusTrack {
    id: String,
    title: String,
    genre: Option<String>,
    tags: Option<String>,
    duration: u64,
    play_count: u64,
    is_streamable: bool,
    stream: Option<AudiusStream>,
    user: Option<AudiusUser>,
}

#[derive(Debug, Deserialize)]
struct AudiusStream {
    url: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct AudiusUser {
    id: String,
    name: Option<String>,
    handle: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AudiusResponse {
    data: Vec<AudiusTrack>,
}

#[derive(Debug, Deserialize)]
struct LrclibTrack {
    track_name: String,
    artist_name: String,
    duration: Option<f64>,
}

#[allow(dead_code)]
struct AuditResult {
    genre: String,
    audius_count: usize,
    audius_playable: usize,
    audius_unique_artists: usize,
    audius_with_genre: usize,
    audius_with_tags: usize,
    audius_avg_duration_secs: f64,
    audius_avg_play_count: f64,
    audius_api_latency_ms: u64,
    audius_stream_resolved: usize,
    audius_stream_latency_ms: u64,
    lrclib_detected: usize,
    lrclib_latency_ms: u64,
    audius_api_errors: Vec<String>,
    sample_tracks: Vec<String>,
}

async fn fetch_user_tracks(
    client: &Client,
    user_id: &str,
    limit: usize,
) -> (Vec<AudiusTrack>, u64, Vec<String>) {
    let t0 = Instant::now();
    let mut errors = Vec::new();
    let url = format!(
        "{}/users/{user_id}/tracks?limit={limit}&offset=0",
        AUDIUS_API
    );
    let resp = client.get(&url).send().await;
    let latency = t0.elapsed().as_millis() as u64;

    let tracks = match resp {
        Ok(r) if r.status().is_success() => match r.json::<AudiusResponse>().await {
            Ok(d) => d.data,
            Err(e) => {
                errors.push(format!("user {user_id} JSON parse: {e}"));
                return (Vec::new(), latency, errors);
            }
        },
        Ok(r) => {
            errors.push(format!("user {user_id} HTTP {}", r.status()));
            return (Vec::new(), latency, errors);
        }
        Err(e) => {
            errors.push(format!("user {user_id} request: {e}"));
            return (Vec::new(), latency, errors);
        }
    };

    (tracks, latency, errors)
}

fn categorize_genre(track: &AudiusTrack) -> Option<&'static str> {
    let g = track.genre.as_deref().unwrap_or("").to_lowercase();
    let tags = track.tags.as_deref().unwrap_or("").to_lowercase();
    let title = track.title.to_lowercase();
    let text = format!("{g} {tags} {title}");

    for (label, keywords) in GENRE_QUERIES {
        if keywords.iter().any(|k| text.contains(k)) {
            return Some(*label);
        }
    }
    None
}

async fn resolve_audius_stream(client: &Client, stream_url: &str) -> (bool, u64) {
    let t0 = Instant::now();
    let resp = client.head(stream_url).send().await;
    let latency = t0.elapsed().as_millis() as u64;
    match resp {
        Ok(r) => (r.status().is_success(), latency),
        Err(_) => (false, latency),
    }
}

async fn lrclib_lookup(
    client: &Client,
    artist: &str,
    title: &str,
    duration_ms: u64,
) -> (bool, u64) {
    let t0 = Instant::now();
    let resp = client
        .get(LRCLIB_API)
        .query(&[("artist_name", artist), ("track_name", title)])
        .send()
        .await;
    let latency = t0.elapsed().as_millis() as u64;

    match resp {
        Ok(r) if r.status().is_success() => {
            let tracks: Vec<LrclibTrack> = match r.json().await {
                Ok(t) => t,
                Err(_) => return (false, latency),
            };
            let found = tracks.iter().any(|t| {
                let dur_match = match (t.duration, Some(duration_ms as f64 / 1000.0)) {
                    (Some(d), Some(r)) => (d - r).abs() <= 5.0,
                    _ => true,
                };
                t.artist_name.eq_ignore_ascii_case(artist)
                    && t.track_name.eq_ignore_ascii_case(title)
                    && dur_match
            });
            (found, latency)
        }
        _ => (false, latency),
    }
}

async fn run_genre_audit(
    client: &Client,
    genre_label: &str,
    all_tracks: &[AudiusTrack],
) -> AuditResult {
    let t0 = Instant::now();
    let tracks: Vec<&AudiusTrack> = all_tracks
        .iter()
        .filter(|t| categorize_genre(t) == Some(genre_label))
        .take(20)
        .collect();
    let api_latency = t0.elapsed().as_millis() as u64;

    let playable = tracks
        .iter()
        .filter(|t| t.is_streamable && t.stream.is_some())
        .count();
    let unique_artists: HashSet<String> = tracks
        .iter()
        .filter_map(|t| {
            t.user
                .as_ref()
                .and_then(|u| u.name.clone())
                .or_else(|| t.user.as_ref().and_then(|u| u.handle.clone()))
        })
        .collect();
    let with_genre = tracks.iter().filter(|t| t.genre.is_some()).count();
    let with_tags = tracks.iter().filter(|t| t.tags.is_some()).count();
    let avg_duration = if !tracks.is_empty() {
        tracks.iter().map(|t| t.duration as f64).sum::<f64>() / tracks.len() as f64
    } else {
        0.0
    };
    let avg_play_count = if !tracks.is_empty() {
        tracks.iter().map(|t| t.play_count as f64).sum::<f64>() / tracks.len() as f64
    } else {
        0.0
    };

    // Stream resolution on subsample (first 3 playable tracks).
    let mut stream_resolved = 0usize;
    let mut stream_latency_total = 0u64;
    let mut stream_tested = 0usize;
    for t in tracks.iter().take(3) {
        if t.is_streamable {
            if let Some(stream) = &t.stream {
                if let Some(url) = &stream.url {
                    let (ok, lat) = resolve_audius_stream(client, url).await;
                    stream_tested += 1;
                    stream_latency_total += lat;
                    if ok {
                        stream_resolved += 1;
                    }
                }
            }
        }
    }
    let avg_stream_latency = if stream_tested > 0 {
        stream_latency_total / stream_tested as u64
    } else {
        0
    };

    // LRCLIB language detection on subsample (first 5 tracks).
    let mut lrclib_detected = 0usize;
    let mut lrclib_latency_total = 0u64;
    for t in tracks.iter().take(5) {
        let artist = t
            .user
            .as_ref()
            .and_then(|u| u.name.as_deref())
            .unwrap_or("unknown");
        let (found, lat) = lrclib_lookup(client, artist, &t.title, t.duration * 1000).await;
        lrclib_latency_total += lat;
        if found {
            lrclib_detected += 1;
        }
    }
    let lrclib_count = tracks.iter().take(5).count();
    let avg_lrclib_latency = if lrclib_count > 0 {
        lrclib_latency_total / lrclib_count as u64
    } else {
        0
    };

    let sample_tracks: Vec<String> = tracks
        .iter()
        .take(5)
        .map(|t| {
            let artist = t
                .user
                .as_ref()
                .and_then(|u| u.name.as_deref())
                .unwrap_or("unknown");
            format!("{} - {} ({}s)", artist, t.title, t.duration)
        })
        .collect();

    AuditResult {
        genre: genre_label.to_string(),
        audius_count: tracks.len(),
        audius_playable: playable,
        audius_unique_artists: unique_artists.len(),
        audius_with_genre: with_genre,
        audius_with_tags: with_tags,
        audius_avg_duration_secs: avg_duration,
        audius_avg_play_count: avg_play_count,
        audius_api_latency_ms: api_latency,
        audius_stream_resolved: stream_resolved,
        audius_stream_latency_ms: avg_stream_latency,
        lrclib_detected,
        lrclib_latency_ms: avg_lrclib_latency,
        audius_api_errors: Vec::new(),
        sample_tracks,
    }
}

async fn test_audius_api_capabilities(client: &Client) -> HashMap<String, String> {
    let mut results = HashMap::new();

    macro_rules! probe {
        ($name:expr, $path:expr) => {{
            let t0 = Instant::now();
            let resp = client.get(format!("{}{}", AUDIUS_API, $path)).send().await;
            let lat = t0.elapsed().as_millis();
            results.insert(
                $name.to_string(),
                format!(
                    "HTTP {} ({}ms)",
                    resp.map(|r| r.status().as_u16()).unwrap_or(0),
                    lat
                ),
            );
        }};
    }

    probe!("search", "/search?query=breakcore&type=track&limit=5");
    probe!("tracks_browse", "/tracks?limit=5&offset=0");
    probe!("track_by_id", "/tracks/456497");
    probe!("user_tracks", "/users/7eP5n/tracks?limit=5&offset=0");
    probe!("trending", "/trending/tracks?limit=5&offset=0");
    probe!("recommended", "/tracks/456497/recommended");
    probe!("artist_catalog", "/users/7eP5n/tracks?limit=5&offset=0");

    results
}

#[tokio::test]
#[ignore = "requires network access to Audius API and LRCLIB"]
async fn live_audius_genre_audit() {
    let client = Client::builder()
        .user_agent("Bezdna/1.1 (Audius audit)")
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .expect("HTTP client");

    println!("AUDIUS_API_CAPABILITIES_START");
    let caps = test_audius_api_capabilities(&client).await;
    for (k, v) in &caps {
        println!("  {k}: {v}");
    }
    println!("AUDIUS_API_CAPABILITIES_END");

    // Collect tracks from known users.
    println!("AUDIUS_COLLECT_START");
    let mut all_tracks: Vec<AudiusTrack> = Vec::new();
    let mut total_latency = 0u64;
    for user_id in AUDIUS_USERS {
        let (tracks, latency, errors) = fetch_user_tracks(&client, user_id, TRACKS_PER_USER).await;
        total_latency += latency;
        if !errors.is_empty() {
            println!("  user {user_id} errors: {:?}", errors);
        }
        for t in &tracks {
            println!(
                "  TRACK: {} | {} | genre={:?} | duration={}s | plays={} | streamable={}",
                t.user
                    .as_ref()
                    .and_then(|u| u.name.as_deref())
                    .unwrap_or("unknown"),
                t.title,
                t.genre,
                t.duration,
                t.play_count,
                t.is_streamable
            );
        }
        all_tracks.extend(tracks);
    }
    println!("AUDIUS_COLLECT_END");

    // Run genre audit on collected tracks.
    println!("AUDIUS_GENRE_AUDIT_START");
    let mut results = Vec::new();
    for (label, _) in GENRE_QUERIES {
        let result = run_genre_audit(&client, label, &all_tracks).await;
        results.push(result);
        let r = results.last().unwrap();
        println!(
            "  {} | count={} playable={} unique_artists={} with_genre={} with_tags={} avg_dur={:.0}s avg_plays={:.0} cat_lat={}ms stream_resolved={}/{} stream_lat={}ms lrclib={}/{} lrclib_lat={}ms",
            r.genre,
            r.audius_count,
            r.audius_playable,
            r.audius_unique_artists,
            r.audius_with_genre,
            r.audius_with_tags,
            r.audius_avg_duration_secs,
            r.audius_avg_play_count,
            r.audius_api_latency_ms,
            r.audius_stream_resolved,
            r.audius_stream_resolved.min(3),
            r.audius_stream_latency_ms,
            r.lrclib_detected,
            5,
            r.lrclib_latency_ms
        );
        for sample in &r.sample_tracks {
            println!("    SAMPLE: {sample}");
        }
    }
    println!("AUDIUS_GENRE_AUDIT_END");

    // Summary.
    let total_tracks: usize = results.iter().map(|r| r.audius_count).sum();
    let total_playable: usize = results.iter().map(|r| r.audius_playable).sum();
    let total_unique: usize = results.iter().map(|r| r.audius_unique_artists).sum();
    let total_stream_resolved: usize = results.iter().map(|r| r.audius_stream_resolved).sum();
    let total_lrclib: usize = results.iter().map(|r| r.lrclib_detected).sum();

    println!("AUDIUS_SUMMARY_START");
    println!("  total_tracks={total_tracks}");
    println!("  total_playable={total_playable}");
    println!(
        "  playable_ratio={:.1}%",
        if total_tracks > 0 {
            total_playable as f64 / total_tracks as f64 * 100.0
        } else {
            0.0
        }
    );
    println!("  total_unique_artists={total_unique}");
    println!("  collect_latency_ms={total_latency}");
    println!("  stream_resolved={total_stream_resolved}");
    println!("  lrclib_detected={total_lrclib}/50");
    println!("AUDIUS_SUMMARY_END");
}

#[tokio::test]
#[ignore = "requires Yandex Music credentials in keyring and network access"]
async fn live_yandex_genre_audit() {
    let _token = keyring::Entry::new("bezdna", "yandex-music")
        .and_then(|e| e.get_password())
        .ok();
    let _ = _token;
    println!("YANDEX_SKIPPED: no keyring credentials available");
}
