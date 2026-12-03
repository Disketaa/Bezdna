//! Diagnostic test for Yandex Music lyrics retrieval and language detection.
//!
//! This is a standalone diagnostic module. It is NOT integrated into the Dive pipeline.
//! Run with:
//!   cargo test --manifest-path src-tauri/Cargo.toml --test yandex_lyrics_diagnostic -- --nocapture
//!
//! Environment:
//!   OS keyring (service "bezdna", account "yandex-music") - must contain a valid OAuth token
//!
//! The test loads existing Yandex Track IDs from the local SQLite listening history
//! (listening_history.provider_track_id) and queries /tracks/{id}/lyrics directly,
//! without any search stage.
//!
//! Signing follows MarshalX/yandex-music-api:
//!   sign = base64(HMAC-SHA256(DEFAULT_SIGN_KEY, "{numeric_track_id}{timestamp}"))
//!   DEFAULT_SIGN_KEY = "p93jhgh689SBReK6ghtw62" (public constant from MarshalX source)
//!   GET params: format=TEXT, timeStamp={unix_seconds}, sign={base64}
//!   Then GET result.downloadUrl to fetch actual lyrics text.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use whatlang::detect;

use bezdna_lib::auth::yandex_token;
use bezdna_lib::config::Config;
use bezdna_lib::db::Database;
use bezdna_lib::error::AppError;

type HmacSha256 = Hmac<Sha256>;

const API: &str = "https://api.music.yandex.net";
const DEFAULT_SIGN_KEY: &str = "p93jhgh689SBReK6ghtw62";

enum LyricResult {
    Success {
        lang_code: String,
        lang_name: String,
        confidence: f64,
    },
    NoLyrics,
    SubscriptionRequired,
    AuthError,
    NetworkError(String),
    #[allow(dead_code)]
    NotFound,
}

fn now_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Normalize Yandex track ID: strip "ym:" prefix and any album number suffix.
/// MarshalX expects a plain numeric track ID.
fn normalize_track_id(raw_id: &str) -> String {
    let id = raw_id.strip_prefix("ym:").unwrap_or(raw_id);
    // Take only the numeric part before any non-digit separator
    id.split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or(id)
        .to_string()
}

/// MarshalX/yandex-music-api signing:
/// sign = base64(HMAC-SHA256(DEFAULT_SIGN_KEY, "{numeric_track_id}{timestamp}"))
fn sign_lyrics_request(track_id: &str, timestamp: u64) -> String {
    let message = format!("{track_id}{timestamp}");

    let mut mac = HmacSha256::new_from_slice(DEFAULT_SIGN_KEY.as_bytes())
        .expect("HMAC-SHA256 accepts any key size");
    mac.update(message.as_bytes());
    let result = mac.finalize();

    BASE64.encode(result.into_bytes())
}

/// Load up to `limit` distinct Yandex track IDs from the local SQLite listening history.
fn load_yandex_track_ids(db: &Database, limit: usize) -> Result<Vec<(String, String, String)>, AppError> {
    let rows = db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT provider_track_id, artist, title FROM listening_history \
             WHERE provider_track_id LIKE 'ym:%' \
             ORDER BY played_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    })?;
    Ok(rows)
}

/// Step 1: Call /tracks/{id}/lyrics to get downloadUrl.
/// Step 2: GET downloadUrl to fetch actual lyrics text.
/// Step 3: Detect language with whatlang.
async fn fetch_lyrics(
    http: &reqwest::Client,
    token: &str,
    track_id: &str,
) -> Result<(u16, Option<String>), AppError> {
    let numeric_id = normalize_track_id(track_id);
    let timestamp = now_timestamp_secs();
    let sign = sign_lyrics_request(&numeric_id, timestamp);

    let response = http
        .get(format!("{API}/tracks/{}/lyrics", numeric_id))
        .header(reqwest::header::AUTHORIZATION, format!("OAuth {token}"))
        .header("X-Yandex-Music-Client", "YandexMusicAndroid/24023621")
        .query(&[
            ("format", "TEXT"),
            ("timeStamp", &timestamp.to_string()),
            ("sign", &sign),
        ])
        .send()
        .await
        .map_err(|e| AppError::Source(format!("lyrics request failed: {e}")))?;

    let status = response.status().as_u16();
    let text = response.text().await.map_err(|e| AppError::Source(format!("lyrics read failed: {e}")))?;

    if status != 200 {
        return Ok((status, Some(text)));
    }

    // Parse downloadUrl from response
    let value: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return Ok((status, Some(text))),
    };

    let download_url = value["result"]["downloadUrl"]
        .as_str()
        .unwrap_or("");


    if download_url.is_empty() {
        return Ok((status, Some(text)));
    }

    // Step 2: Fetch actual lyrics text from downloadUrl
    let lyrics_response = http
        .get(download_url)
        .header("User-Agent", "YandexMusicAndroid/24023621")
        .send()
        .await
        .map_err(|e| AppError::Source(format!("lyrics download failed: {e}")))?;

    let lyrics_status = lyrics_response.status().as_u16();
    let lyrics_text = lyrics_response.text().await.map_err(|e| AppError::Source(format!("lyrics download read failed: {e}")))?;

    if lyrics_status != 200 || lyrics_text.trim().is_empty() {
        return Ok((lyrics_status, Some(lyrics_text)));
    }

    if lyrics_text.trim() == "Подключите подписку на Плюс, чтобы видеть тексты песен" {
        return Ok((200, Some("SUBSCRIPTION REQUIRED".to_string())));
    }

    // Step 3: Detect language
    match detect(&lyrics_text) {
        Some(info) => Ok((
            200,
            Some(format!(
                "LYRICS FOUND: lang={} ({}) confidence={:.2}",
                info.lang().code(),
                info.lang().name(),
                info.confidence()
            )),
        )),
        None => Ok((
            200,
            Some("LYRICS FOUND: lang=unknown (unknown) confidence=0.00".to_string()),
        )),
    }
}


fn classify_lyrics_response(status: u16, body: &str) -> LyricResult {
    match status {
        401 | 403 => return LyricResult::AuthError,
        s if !(200..=299).contains(&s) => return LyricResult::NetworkError(format!("HTTP {s}")),
        _ => {}
    }

    if body == "SUBSCRIPTION REQUIRED" {
        return LyricResult::SubscriptionRequired;
    }

    if body.trim().is_empty() {
        return LyricResult::NoLyrics;
    }

    // If body contains language detection result, it's a success
    if body.starts_with("LYRICS FOUND") {
        return LyricResult::Success {
            lang_code: body
                .split("lang=")
                .nth(1)
                .and_then(|s| s.split(' ').next())
                .unwrap_or("unknown")
                .to_string(),
            lang_name: body
                .split("(")
                .nth(1)
                .and_then(|s| s.split(')').next())
                .unwrap_or("unknown")
                .to_string(),
            confidence: body
                .split("confidence=")
                .nth(1)
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0),
        };
    }

    // Check if it's a JSON error response
    if body.trim_start().starts_with('{') {
        let value: serde_json::Value = match serde_json::from_str(body) {
            Ok(v) => v,
            Err(_) => return LyricResult::NoLyrics,
        };

        let lyrics_text = value["result"]["text"]
            .as_str()
            .or_else(|| value["result"]["lyrics"].as_str())
            .or_else(|| value["text"].as_str())
            .unwrap_or("");

        if lyrics_text.is_empty() {
            return LyricResult::NoLyrics;
        }

        match detect(lyrics_text) {
            Some(info) => LyricResult::Success {
                lang_code: info.lang().code().to_string(),
                lang_name: info.lang().name().to_string(),
                confidence: info.confidence(),
            },
            None => LyricResult::Success {
                lang_code: "unknown".to_string(),
                lang_name: "unknown".to_string(),
                confidence: 0.0,
            },
        }
    } else {
        LyricResult::NoLyrics
    }
}

fn sanitize_body(body: &str) -> String {
    // Truncate and mask potential PII in error output
    let truncated = if body.len() > 500 {
        format!("{}... [truncated]", &body[..500])
    } else {
        body.to_string()
    };
    // Mask anything that looks like a token
    let masked = truncated.replace("\"access_token\"", "\"***\"");
    masked
}

#[tokio::test]
async fn yandex_lyrics_diagnostic() {
    let token = match yandex_token() {
        Ok(Some(t)) => t,
        Ok(None) => {
            eprintln!(
                "SKIP: No Yandex Music token in OS keyring. Run yandex_auth_start first."
            );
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

    // ---- Stage 1: Single known track probe ----
    let track_rows = match load_yandex_track_ids(&db, 1) {
        Ok(rows) => rows,
        Err(e) => {
            eprintln!("SKIP: Could not query listening history: {e}");
            return;
        }
    };

    if track_rows.is_empty() {
        eprintln!("SKIP: No Yandex track IDs found in listening history");
        return;
    }

    let (first_id, first_artist, first_title) = &track_rows[0];
    eprintln!(
        "\n=== STAGE 1: Single track probe ===\nTrack: {} - {} (ID: {})",
        first_artist, first_title, first_id
    );

    let http = reqwest::Client::builder()
        .no_proxy()
        .user_agent("YandexMusicAndroid/24023621")
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .expect("HTTP client");

    match fetch_lyrics(&http, &token, first_id).await {
        Ok((status, body)) => {
            eprintln!("HTTP status: {status}");
            let body_str = body.as_deref().unwrap_or("");
            if status == 200 {
                eprintln!("Response: {}", sanitize_body(body_str));
            } else {
                eprintln!("Error response (sanitized): {}", sanitize_body(body_str));
                eprintln!("Aborting: single track probe failed, not proceeding to batch.");
                return;
            }
        }
        Err(e) => {
            eprintln!("Request error: {e}");
            eprintln!("Aborting: single track probe failed, not proceeding to batch.");
            return;
        }
    }

    // ---- Stage 2: Batch lyrics + language detection ----
    eprintln!("\n=== STAGE 2: Batch lyrics + language detection ===");

    let track_rows = match load_yandex_track_ids(&db, 30) {
        Ok(rows) => rows,
        Err(e) => {
            eprintln!("SKIP: Could not query listening history: {e}");
            return;
        }
    };

    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    counts.insert("success", 0);
    counts.insert("no_lyrics", 0);
    counts.insert("subscription_required", 0);
    counts.insert("auth_error", 0);
    counts.insert("network_error", 0);
    counts.insert("not_found", 0);

    for (i, (track_id, artist, title)) in track_rows.iter().enumerate() {
        eprint!(
            "[{}/{} {} - {} (ID: {}) ... ",
            i + 1,
            track_rows.len(),
            artist,
            title,
            track_id
        );

        match fetch_lyrics(&http, &token, track_id).await {
            Ok((status, body)) => {
                let result = classify_lyrics_response(status, body.as_deref().unwrap_or(""));
                match &result {
                    LyricResult::Success {
                        lang_code,
                        lang_name,
                        confidence,
                    } => {
                        eprintln!(
                            "LYRICS FOUND: lang={} ({}) confidence={:.2}",
                            lang_code, lang_name, confidence
                        );
                        *counts.get_mut("success").unwrap() += 1;
                    }
                    LyricResult::NoLyrics => {
                        eprintln!("NO LYRICS");
                        *counts.get_mut("no_lyrics").unwrap() += 1;
                    }
                    LyricResult::SubscriptionRequired => {
                        eprintln!("YANDEX PLUS SUBSCRIPTION REQUIRED");
                        *counts.get_mut("subscription_required").unwrap() += 1;
                    }
                    LyricResult::AuthError => {
                        eprintln!("AUTH ERROR");
                        *counts.get_mut("auth_error").unwrap() += 1;
                    }
                    LyricResult::NetworkError(msg) => {
                        eprintln!("NETWORK ERROR: {msg}");
                        *counts.get_mut("network_error").unwrap() += 1;
                    }
                    LyricResult::NotFound => {
                        eprintln!("NOT FOUND");
                        *counts.get_mut("not_found").unwrap() += 1;
                    }
                }
            }
            Err(e) => {
                eprintln!("REQUEST ERROR: {e}");
                *counts.get_mut("network_error").unwrap() += 1;
            }
        }

        // Yandex rate limit: 1 request per second
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }

    let total = track_rows.len();
    let success = counts["success"];
    let no_lyrics = counts["no_lyrics"];
    let subscription_required = counts["subscription_required"];
    let auth_error = counts["auth_error"];
    let network_error = counts["network_error"];
    let not_found = counts["not_found"];

    eprintln!("\n=== YANDEX MUSIC LYRICS DIAGNOSTIC ===");
    eprintln!("Total tracks: {total}");
    eprintln!(
        "Success (lyrics found): {success} ({:.1}%)",
        (success as f64 / total as f64) * 100.0
    );
    eprintln!(
        "No lyrics: {no_lyrics} ({:.1}%)",
        (no_lyrics as f64 / total as f64) * 100.0
    );
    eprintln!("Subscription required: {subscription_required} ({:.1}%)", (subscription_required as f64 / total as f64) * 100.0);
    eprintln!(
        "Auth errors: {auth_error} ({:.1}%)",
        (auth_error as f64 / total as f64) * 100.0
    );
    eprintln!(
        "Network errors: {network_error} ({:.1}%)",
        (network_error as f64 / total as f64) * 100.0
    );
    eprintln!(
        "Not found: {not_found} ({:.1}%)",
        (not_found as f64 / total as f64) * 100.0
    );
    if success > 0 {
        eprintln!("Language detection performed on {success} tracks with lyrics");
    }
}
