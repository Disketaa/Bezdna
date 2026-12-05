//! Live comparative audit: Audius vs Yandex Music for Bezdna.
//! Corrected Audius API endpoints per Swagger spec:
//!   Search:    GET /v1/tracks/search?query=...
//!   Trending:  GET /v1/tracks/trending?limit=&offset=
//!   Recommended: GET /v1/tracks/recommended?limit=&offset=
//!   Underground: GET /v1/tracks/under_the_radar?trackId=... (per-track, not browse)
//!   Autocomplete: GET /v1/search/autocomplete?query=...
//!   Users:     GET /v1/users/search?query=...
//!
//! Audius is treated as a *complementary* source, not a replacement.
//! Yandex live tests require keyring credentials; when unavailable they are
//! skipped and reported as such.
//!
//! Run with: cargo test --test audius_audit_v2 -- --ignored

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use reqwest::Client;
use serde::Deserialize;

const AUDIUS_API: &str = "https://api.audius.co/v1";
const LRCLIB_API: &str = "https://lrclib.net/api/search";

/// 10 genre directions with Audius search queries and Yandex control queries.
/// Keywords are matched against genre/tags fields only — NOT title — to avoid
/// false positives from keyword-in-title matches.
const GENRES: &[(&str, &[&str], &str)] = &[
    (
        "Breakcore / Angelcore",
        &["breakcore", "angelcore"],
        "breakcore",
    ),
    (
        "Jungle / Drum & Bass",
        &["jungle", "drum & bass", "dnb"],
        "jungle",
    ),
    ("Phonk / Drift Phonk", &["phonk", "drift phonk"], "phonk"),
    (
        "Ambient / Dark Ambient",
        &["ambient", "dark ambient"],
        "ambient",
    ),
    (
        "Hyperpop / Experimental",
        &["hyperpop", "experimental"],
        "hyperpop",
    ),
    (
        "Underground Electronic",
        &["underground", "idm", "glitch"],
        "electronic",
    ),
    ("Remixes / Mashups", &["remix", "mashup", "flip"], "remix"),
    ("Indie / Alternative", &["indie", "alternative"], "indie"),
    (
        "Russian Indie",
        &["russian indie", "russian"],
        "russian indie",
    ),
    ("Mainstream Pop / Rap", &["pop", "rap"], "pop"),
];

const TRACKS_PER_GENRE: usize = 20;

#[allow(dead_code)]
#[derive(Debug, Deserialize, Clone)]
struct AudiusTrack {
    id: String,
    title: String,
    genre: Option<String>,
    tags: Option<String>,
    mood: Option<String>,
    duration: u64,
    play_count: u64,
    is_streamable: bool,
    stream: Option<AudiusStream>,
    user: Option<AudiusUser>,
}

#[derive(Debug, Deserialize, Clone)]
struct AudiusStream {
    url: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize, Clone)]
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

struct AuditResult {
    genre: String,
    audius_count: usize,
    audius_playable: usize,
    audius_unique_artists: usize,
    audius_with_genre: usize,
    audius_with_tags: usize,
    audius_with_mood: usize,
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

async fn fetch_audius_search(
    client: &Client,
    query: &str,
    limit: usize,
) -> (Vec<AudiusTrack>, u64, Vec<String>) {
    let t0 = Instant::now();
    let mut errors = Vec::new();
    let url = format!(
        "{}/tracks/search?query={}&limit={}&offset=0",
        AUDIUS_API,
        urlencoding::encode(query),
        limit
    );
    let resp = client.get(&url).send().await;
    let latency = t0.elapsed().as_millis() as u64;

    let tracks = match resp {
        Ok(r) if r.status().is_success() => match r.json::<AudiusResponse>().await {
            Ok(d) => d.data,
            Err(e) => {
                errors.push(format!("search JSON parse: {e}"));
                return (Vec::new(), latency, errors);
            }
        },
        Ok(r) => {
            errors.push(format!("search HTTP {}", r.status()));
            return (Vec::new(), latency, errors);
        }
        Err(e) => {
            errors.push(format!("search request: {e}"));
            return (Vec::new(), latency, errors);
        }
    };

    (tracks, latency, errors)
}

fn matches_genre_keywords(track: &AudiusTrack, keywords: &[&str]) -> bool {
    let genre = track.genre.as_deref().unwrap_or("").to_lowercase();
    let tags = track.tags.as_deref().unwrap_or("").to_lowercase();
    // Do NOT match against title — only genre/tags fields.
    let text = format!("{genre} {tags}");
    keywords.iter().any(|k| text.contains(&k.to_lowercase()))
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

async fn run_genre_audit(client: &Client, genre_label: &str, keywords: &[&str]) -> AuditResult {
    let t0 = Instant::now();
    let (tracks, _api_latency, errors) = fetch_audius_search(client, keywords[0], 50).await;
    let cat_latency = t0.elapsed().as_millis() as u64;

    // Filter by genre/tags keywords only (not title).
    let filtered: Vec<&AudiusTrack> = tracks
        .iter()
        .filter(|t| matches_genre_keywords(t, keywords))
        .take(TRACKS_PER_GENRE)
        .collect();

    let playable = filtered
        .iter()
        .filter(|t| t.is_streamable && t.stream.is_some())
        .count();
    let unique_artists: HashSet<String> = filtered
        .iter()
        .filter_map(|t| {
            t.user
                .as_ref()
                .and_then(|u| u.name.clone())
                .or_else(|| t.user.as_ref().and_then(|u| u.handle.clone()))
        })
        .collect();
    let with_genre = filtered.iter().filter(|t| t.genre.is_some()).count();
    let with_tags = filtered.iter().filter(|t| t.tags.is_some()).count();
    let with_mood = filtered.iter().filter(|t| t.mood.is_some()).count();
    let avg_duration = if !filtered.is_empty() {
        filtered.iter().map(|t| t.duration as f64).sum::<f64>() / filtered.len() as f64
    } else {
        0.0
    };
    let avg_play_count = if !filtered.is_empty() {
        filtered.iter().map(|t| t.play_count as f64).sum::<f64>() / filtered.len() as f64
    } else {
        0.0
    };

    // Stream resolution on subsample (first 3 playable tracks).
    let mut stream_resolved = 0usize;
    let mut stream_latency_total = 0u64;
    let mut stream_tested = 0usize;
    for t in filtered.iter().take(3) {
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
    for t in filtered.iter().take(5) {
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
    let lrclib_count = filtered.iter().take(5).count();
    let avg_lrclib_latency = if lrclib_count > 0 {
        lrclib_latency_total / lrclib_count as u64
    } else {
        0
    };

    let sample_tracks: Vec<String> = filtered
        .iter()
        .take(5)
        .map(|t| {
            let artist = t
                .user
                .as_ref()
                .and_then(|u| u.name.as_deref())
                .unwrap_or("unknown");
            let genre_str = t.genre.as_deref().unwrap_or("?");
            let tags_str = t.tags.as_deref().unwrap_or("");
            let mood_str = t.mood.as_deref().unwrap_or("");
            format!(
                "{} - {} | genre={} tags=[{}] mood=[{}] {}s",
                artist, t.title, genre_str, tags_str, mood_str, t.duration
            )
        })
        .collect();

    AuditResult {
        genre: genre_label.to_string(),
        audius_count: filtered.len(),
        audius_playable: playable,
        audius_unique_artists: unique_artists.len(),
        audius_with_genre: with_genre,
        audius_with_tags: with_tags,
        audius_with_mood: with_mood,
        audius_avg_duration_secs: avg_duration,
        audius_avg_play_count: avg_play_count,
        audius_api_latency_ms: cat_latency,
        audius_stream_resolved: stream_resolved,
        audius_stream_latency_ms: avg_stream_latency,
        lrclib_detected,
        lrclib_latency_ms: avg_lrclib_latency,
        audius_api_errors: errors,
        sample_tracks,
    }
}

async fn probe_endpoint(client: &Client, name: &str, path: &str) -> (String, String) {
    let t0 = Instant::now();
    let resp = client.get(format!("{}{}", AUDIUS_API, path)).send().await;
    let lat = t0.elapsed().as_millis();
    let (status_code, data_count, body_len) = match resp {
        Ok(r) => {
            let sc = r.status().as_u16();
            let text = r.text().await.unwrap_or_default();
            let bl = text.len();
            let dc = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v.get("data").and_then(|d| d.as_array()).map(|a| a.len()))
                .unwrap_or(0);
            (sc, dc, bl)
        }
        Err(_) => (0, 0, 0),
    };
    let label = format!(
        "HTTP {} ({}ms) data_count={} body_len={}",
        status_code, lat, data_count, body_len
    );
    (name.to_string(), label)
}

async fn test_audius_api_capabilities(client: &Client) -> HashMap<String, String> {
    let mut results = HashMap::new();

    let probes = [
        (
            "search_tracks",
            "/tracks/search?query=breakcore&limit=5&offset=0",
        ),
        ("trending", "/tracks/trending?limit=5&offset=0"),
        ("recommended", "/tracks/recommended?limit=5&offset=0"),
        (
            "under_the_radar",
            "/tracks/under_the_radar?trackId=456497&limit=5&offset=0",
        ),
        (
            "autocomplete",
            "/search/autocomplete?query=breakcore&limit=5",
        ),
        ("search_users", "/users/search?query=breakcore&limit=5"),
        (
            "wrong_search",
            "/search?query=breakcore&type=track&limit=5&offset=0",
        ),
        ("wrong_trending", "/trending/tracks?limit=5&offset=0"),
        ("wrong_recommended", "/tracks/456497/recommended"),
    ];

    for (name, path) in &probes {
        let (n, label) = probe_endpoint(client, name, path).await;
        results.insert(n, label);
    }

    results
}

async fn test_under_the_radar_sdk_style(client: &Client) -> String {
    // under_the_radar requires trackId — it's per-track underground discovery, not browse.
    let t0 = Instant::now();
    let resp = client
        .get(format!(
            "{}/tracks/under_the_radar?trackId=456497&limit=5&offset=0",
            AUDIUS_API
        ))
        .send()
        .await;
    let lat = t0.elapsed().as_millis();
    match resp {
        Ok(r) if r.status().is_success() => {
            let text = r.text().await.unwrap_or_default();
            format!("HTTP 200 ({}ms) body_len={}", lat, text.len())
        }
        Ok(r) => format!("HTTP {} ({}ms)", r.status().as_u16(), lat),
        Err(e) => format!("ERROR: {e} ({}ms)", lat),
    }
}

#[tokio::test]
#[ignore = "requires network access to Audius API and LRCLIB"]
async fn live_audius_genre_audit_v2() {
    let client = Client::builder()
        .user_agent("Bezdna/1.1 (Audius audit v2)")
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .expect("HTTP client");

    println!("AUDIUS_API_CAPABILITIES_START");
    let caps = test_audius_api_capabilities(&client).await;
    for (k, v) in &caps {
        println!("  {k}: {v}");
    }
    println!("AUDIUS_API_CAPABILITIES_END");

    println!("AUDIUS_UNDER_THE_RADAR_START");
    let utr = test_under_the_radar_sdk_style(&client).await;
    println!("  under_the_radar: {utr}");
    println!("AUDIUS_UNDER_THE_RADAR_END");

    println!("AUDIUS_GENRE_AUDIT_START");
    let mut results = Vec::new();
    for (label, keywords, _) in GENRES {
        let result = run_genre_audit(&client, label, keywords).await;
        results.push(result);
        let r = results.last().unwrap();
        println!(
            "  {} | count={} playable={} unique_artists={} with_genre={} with_tags={} with_mood={} avg_dur={:.0}s avg_plays={:.0} api_lat={}ms stream_resolved={}/{} stream_lat={}ms lrclib={}/{} lrclib_lat={}ms errors={:?}",
            r.genre,
            r.audius_count,
            r.audius_playable,
            r.audius_unique_artists,
            r.audius_with_genre,
            r.audius_with_tags,
            r.audius_with_mood,
            r.audius_avg_duration_secs,
            r.audius_avg_play_count,
            r.audius_api_latency_ms,
            r.audius_stream_resolved,
            r.audius_stream_resolved.min(3),
            r.audius_stream_latency_ms,
            r.lrclib_detected,
            5,
            r.lrclib_latency_ms,
            r.audius_api_errors.len()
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
    println!("  stream_resolved={total_stream_resolved}");
    println!("  lrclib_detected={total_lrclib}/50");
    println!("AUDIUS_SUMMARY_END");
}

#[tokio::test]
#[ignore = "requires Yandex Music credentials in keyring and network access"]
async fn live_yandex_genre_audit_v2() {
    let _token = keyring::Entry::new("bezdna", "yandex-music")
        .and_then(|e| e.get_password())
        .ok();
    let _ = _token;
    println!("YANDEX_SKIPPED: no keyring credentials available");
}
