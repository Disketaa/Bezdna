//! SoundCloud source using the anonymous public `api-v2` web surface.
//!
//! No account, cookies or PO token are required. An anonymous `client_id` is
//! scraped from the SoundCloud homepage (cached) and used to query the public
//! catalog. `resolve` returns a directly playable stream URL:
//!   * progressive MP3/AAC  -> a plain media URL (played via `HttpRangeReader`)
//!   * HLS (m3u8)           -> a manifest URL (played via `HlsReader`)
//!
//! Previews (`policy=SNIP`), blocked and encrypted/adaptive-only tracks are
//! filtered out so only full-length, natively decodable audio is returned.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{MusicSource, StreamInfo, Track};
use crate::error::AppError;
use crate::http_pool::HttpPool;

const ID_PREFIX: &str = "sc:";
const API: &str = "https://api-v2.soundcloud.com";
const HOME: &str = "https://soundcloud.com";
const CLIENT_ID_TTL: Duration = Duration::from_secs(1800);
const META_TTL: Duration = Duration::from_secs(1800);
const STREAM_TTL: Duration = Duration::from_secs(600);
const MAX_META_CACHE: usize = 256;
const MAX_STREAM_CACHE: usize = 64;

#[derive(Clone)]
struct CachedMeta {
    stored_at: Instant,
    raw: Value,
}

#[derive(Clone)]
struct CachedStream {
    stored_at: Instant,
    expires_at_epoch: u64,
    info: StreamInfo,
}

pub struct SoundCloudSource {
    http: reqwest::Client,
    client_id: Mutex<Option<(Instant, String)>>,
    meta_cache: Mutex<HashMap<String, CachedMeta>>,
    stream_cache: Mutex<HashMap<String, CachedStream>>,
}

impl SoundCloudSource {
    pub fn from_pool(pool: &HttpPool) -> Self {
        Self {
            http: pool.client().clone(),
            client_id: Mutex::new(None),
            meta_cache: Mutex::new(HashMap::new()),
            stream_cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn new(proxy: Option<String>) -> Result<Self, AppError> {
        let pool = HttpPool::new(proxy.as_deref())?;
        Ok(Self::from_pool(&pool))
    }

    pub fn invalidate_stream(&self, track_id: &str) {
        if let Ok(mut guard) = self.stream_cache.lock() {
            guard.remove(track_id);
        }
    }

    async fn client_id(&self) -> Result<String, AppError> {
        if let Some(id) = self
            .client_id
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .filter(|(when, _)| when.elapsed() < CLIENT_ID_TTL)
            .map(|(_, id)| id)
        {
            return Ok(id);
        }
        let html = self
            .http
            .get(HOME)
            .send()
            .await
            .map_err(|err| AppError::Source(format!("soundcloud home: {err}")))?
            .text()
            .await
            .map_err(|err| AppError::Source(format!("soundcloud home body: {err}")))?;
        let id = extract_client_id(&html)
            .ok_or_else(|| AppError::Source("could not find anonymous client_id".into()))?;
        if let Ok(mut guard) = self.client_id.lock() {
            *guard = Some((Instant::now(), id.clone()));
        }
        Ok(id)
    }

    fn invalidate_client_id(&self) {
        if let Ok(mut guard) = self.client_id.lock() {
            *guard = None;
        }
    }

    async fn api_get(&self, path: &str) -> Result<Value, AppError> {
        let id = self.client_id().await?;
        let sep = if path.contains('?') { '&' } else { '?' };
        let url = format!("{API}/{path}{sep}client_id={id}");
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|err| AppError::Source(format!("soundcloud {path}: {err}")))?;
        let status = resp.status().as_u16();
        if status == 401 || status == 403 {
            self.invalidate_client_id();
            return Err(AppError::Source(format!("soundcloud {path}: HTTP {status}")));
        }
        if status != 200 {
            return Err(AppError::Source(format!("soundcloud {path}: HTTP {status}")));
        }
        resp.json::<Value>()
            .await
            .map_err(|err| AppError::Source(format!("soundcloud {path}: parse: {err}")))
    }

    /// Resolve a transcoding endpoint into a playable CDN URL.
    async fn resolve_cdn(&self, endpoint: &str, auth: Option<&str>) -> Option<String> {
        let id = self.client_id().await.ok()?;
        let path = endpoint.strip_prefix(&format!("{API}/")).unwrap_or(endpoint);
        let sep = if path.contains('?') { '&' } else { '?' };
        let mut url = format!("{API}/{path}{sep}client_id={id}");
        if let Some(auth) = auth {
            url.push_str("&track_authorization=");
            url.push_str(auth);
        }
        let resp = self.http.get(&url).send().await.ok()?;
        if resp.status().as_u16() != 200 {
            return None;
        }
        let value: Value = resp.json().await.ok()?;
        let cdn = value["url"].as_str()?.to_owned();
        if validate_audio_url(&cdn) {
            Some(cdn)
        } else {
            None
        }
    }
}

#[async_trait::async_trait]
impl MusicSource for SoundCloudSource {
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<Track>, AppError> {
        let limit = limit.clamp(1, 50);
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let path = format!(
            "search/tracks?q={}&limit={limit}&offset=0",
            urlencoding::encode(query)
        );
        let value = self.api_get(&path).await?;
        let mut tracks = Vec::new();
        let now = Instant::now();
        let mut meta_updates = Vec::new();
        for item in value["collection"].as_array().into_iter().flatten() {
            if let Some(track) = parse_track(item) {
                if item["media"]["transcodings"].as_array().is_some() {
                    meta_updates.push((track.id.clone(), item.clone()));
                }
                tracks.push(track);
            }
        }
        if !meta_updates.is_empty() {
            if let Ok(mut cache) = self.meta_cache.lock() {
                if cache.len() + meta_updates.len() > MAX_META_CACHE {
                    cache.retain(|_, v| v.stored_at.elapsed() < META_TTL);
                    if cache.len() + meta_updates.len() > MAX_META_CACHE {
                        cache.clear();
                    }
                }
                for (id, raw) in meta_updates {
                    cache.insert(id, CachedMeta { stored_at: now, raw });
                }
            }
        }
        Ok(tracks)
    }

    async fn resolve(&self, track_id: &str) -> Result<StreamInfo, AppError> {
        let id = track_id.strip_prefix(ID_PREFIX).ok_or_else(|| {
            AppError::Source(format!(
                "invalid soundcloud track id (expected '{ID_PREFIX}<id>'): {track_id}"
            ))
        })?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(AppError::Source("invalid soundcloud track id".into()));
        }

        if let Some(cached) = self.get_cached_stream(track_id) {
            tracing::info!(track_id, cache = "stream_hit", "soundcloud resolve timings");
            return Ok(cached);
        }

        let t0 = Instant::now();
        let (value, meta_hit) = if let Some(raw) = self.get_cached_meta(track_id) {
            (raw, true)
        } else {
            let fetched = self.api_get(&format!("tracks/{id}")).await?;
            self.put_cached_meta(track_id, fetched.clone());
            (fetched, false)
        };
        let meta_ms = t0.elapsed().as_millis();
        let t1 = Instant::now();
        let info = self.resolve_stream(&value).await?;
        let cdn_ms = t1.elapsed().as_millis();
        self.put_cached_stream(track_id, info.clone());
        tracing::info!(
            track_id,
            meta_ms,
            meta_hit,
            cdn_ms,
            mime = %info.mime,
            "soundcloud resolve timings"
        );
        Ok(info)
    }

    fn invalidate_stream(&self, track_id: &str) {
        SoundCloudSource::invalidate_stream(self, track_id);
    }
}

impl SoundCloudSource {
    fn get_cached_meta(&self, track_id: &str) -> Option<Value> {
        let guard = self.meta_cache.lock().ok()?;
        let entry = guard.get(track_id)?;
        (entry.stored_at.elapsed() < META_TTL).then(|| entry.raw.clone())
    }

    fn put_cached_meta(&self, track_id: &str, raw: Value) {
        if let Ok(mut guard) = self.meta_cache.lock() {
            if guard.len() >= MAX_META_CACHE {
                guard.retain(|_, v| v.stored_at.elapsed() < META_TTL);
                if guard.len() >= MAX_META_CACHE {
                    guard.clear();
                }
            }
            guard.insert(
                track_id.to_string(),
                CachedMeta {
                    stored_at: Instant::now(),
                    raw,
                },
            );
        }
    }

    fn get_cached_stream(&self, track_id: &str) -> Option<StreamInfo> {
        let now_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut guard = self.stream_cache.lock().ok()?;
        let entry = guard.get(track_id)?;
        let fresh_ttl = entry.stored_at.elapsed() < STREAM_TTL;
        let fresh_url = entry.expires_at_epoch == 0 || now_epoch + 60 < entry.expires_at_epoch;
        if fresh_ttl && fresh_url {
            return Some(entry.info.clone());
        }
        guard.remove(track_id);
        None
    }

    fn put_cached_stream(&self, track_id: &str, info: StreamInfo) {
        let expires_at_epoch = parse_url_expiry(&info.url);
        if let Ok(mut guard) = self.stream_cache.lock() {
            if guard.len() >= MAX_STREAM_CACHE {
                guard.retain(|_, v| v.stored_at.elapsed() < STREAM_TTL);
                if guard.len() >= MAX_STREAM_CACHE {
                    guard.clear();
                }
            }
            guard.insert(
                track_id.to_string(),
                CachedStream {
                    stored_at: Instant::now(),
                    expires_at_epoch,
                    info,
                },
            );
        }
    }
    async fn resolve_stream(&self, value: &Value) -> Result<StreamInfo, AppError> {
        if value["sharing"] == "private" {
            return Err(AppError::Source("soundcloud track is private".into()));
        }
        if value["streamable"].as_bool() == Some(false) {
            return Err(AppError::Source("soundcloud track is not streamable".into()));
        }
        match value["policy"].as_str().unwrap_or("ALLOW") {
            "BLOCKED" => return Err(AppError::Source("soundcloud track is blocked".into())),
            "SNIP" => {
                return Err(AppError::Source(
                    "soundcloud preview (30s) not playable".into(),
                ))
            }
            _ => {}
        }

        let auth = value["track_authorization"].as_str();
        let transcodings = value["media"]["transcodings"]
            .as_array()
            .into_iter()
            .flatten();

        // Progressive first (single media file, cheapest to play).
        for t in transcodings.clone() {
            if t["snipped"].as_bool() == Some(true) {
                continue;
            }
            if t["format"]["protocol"].as_str() != Some("progressive") {
                continue;
            }
            let mime = t["format"]["mime_type"].as_str().unwrap_or("");
            if !is_progressive_mime(mime) {
                continue;
            }
            if let Some(endpoint) = t["url"].as_str() {
                if let Some(url) = self.resolve_cdn(endpoint, auth).await {
                    return Ok(StreamInfo {
                        url,
                        mime: mime.to_string(),
                    });
                }
            }
        }

        // HLS fallback (unencrypted MP3/fMP4 VOD manifest).
        for t in transcodings {
            if t["snipped"].as_bool() == Some(true) {
                continue;
            }
            if t["format"]["protocol"].as_str() != Some("hls") {
                continue;
            }
            let mime = t["format"]["mime_type"].as_str().unwrap_or("");
            if !is_hls_mime(mime) {
                continue;
            }
            if let Some(endpoint) = t["url"].as_str() {
                if let Some(url) = self.resolve_cdn(endpoint, auth).await {
                    return Ok(StreamInfo {
                        url,
                        mime: "audio/mpegurl".to_string(),
                    });
                }
            }
        }

        Err(AppError::Source(
            "soundcloud track has no full native stream (encrypted/adaptive-only)".into(),
        ))
    }
}

fn parse_url_expiry(raw: &str) -> u64 {
    let Ok(parsed) = url::Url::parse(raw) else {
        return 0;
    };
    for (k, v) in parsed.query_pairs() {
        if matches!(k.as_ref(), "Expires" | "expires" | "exp" | "expire") {
            if let Ok(ts) = v.parse::<u64>() {
                return ts;
            }
        }
    }
    0
}

fn is_progressive_mime(mime: &str) -> bool {
    matches!(
        mime.split(';').next().unwrap_or("").trim(),
        "audio/mpeg" | "audio/mp3" | "audio/aac" | "audio/mp4" | "audio/x-m4a"
    )
}

fn is_hls_mime(mime: &str) -> bool {
    matches!(
        mime.split(';').next().unwrap_or("").trim(),
        "audio/mpeg" | "audio/mp3" | "audio/mp4"
    )
}

/// Accept only full-length CDN hosts; reject preview and untrusted URLs.
fn validate_audio_url(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    let host = url.host_str().unwrap_or("");
    url.scheme() == "https"
        && (host.ends_with(".sndcdn.com")
            || host == "playback.media-streaming.soundcloud.cloud")
        && !host.contains("preview")
        && !url.path().contains("/preview/")
}

fn parse_track(value: &Value) -> Option<Track> {
    if value["sharing"] == "private" || value["kind"].as_str().is_some_and(|k| k != "track") {
        return None;
    }
    let id = value["id"].as_u64()?.to_string();
    let title = text(value, "title").unwrap_or_default();
    let artist = text(&value["publisher_metadata"], "artist")
        .or_else(|| text(&value["user"], "username"))
        .unwrap_or_default();
    let duration_ms = value["duration"].as_u64().unwrap_or(0);
    let avatar = text(&value["user"], "avatar_url");
    let artwork = text(value, "artwork_url").or_else(|| avatar.clone());
    Some(Track {
        id: format!("{ID_PREFIX}{id}"),
        title,
        artist,
        duration_ms,
        thumbnail_url: artwork,
        avatar_url: avatar,
    })
}

fn text(value: &Value, key: &str) -> Option<String> {
    value[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

/// Extract the anonymous 32-char `client_id` from the SoundCloud homepage.
fn extract_client_id(html: &str) -> Option<String> {
    let doc = scraper::Html::parse_document(html);
    let selector = scraper::Selector::parse("script[hydratable='apiClient']").ok()?;
    if let Some(el) = doc.select(&selector).next() {
        if let Some(data) = el.value().attr("data") {
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                if let Some(id) = v["id"].as_str() {
                    if is_client_id(id) {
                        return Some(id.to_owned());
                    }
                }
            }
        }
    }
    for window in html.split("apiClient").skip(1).take(3) {
        let bytes = window.as_bytes();
        let mut i = 0;
        while i + 32 <= bytes.len() {
            let candidate = &window[i..i + 32];
            if is_client_id(candidate) {
                return Some(candidate.to_owned());
            }
            i += 1;
        }
    }
    None
}

fn is_client_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_client_id_from_hydration() {
        let html = r#"<html><script hydratable="apiClient" data="{&quot;id&quot;:&quot;QhVEWrrJKvW4uSU5u5EoI0FTXYUGzy5k&quot;}"></script></html>"#;
        assert_eq!(
            extract_client_id(html).as_deref(),
            Some("QhVEWrrJKvW4uSU5u5EoI0FTXYUGzy5k")
        );
    }

    #[test]
    fn rejects_bad_client_ids() {
        assert!(!is_client_id("tooshort"));
        assert!(is_client_id("QhVEWrrJKvW4uSU5u5EoI0FTXYUGzy5k"));
    }

    #[test]
    fn parse_track_prefixes_ids_and_skips_private() {
        let v = serde_json::json!({
            "id": 42, "kind": "track", "title": "T", "duration": 1000,
            "user": {"username": "A"}, "sharing": "public"
        });
        let t = parse_track(&v).unwrap();
        assert_eq!(t.id, "sc:42");
        assert_eq!(t.artist, "A");
        assert_eq!(t.duration_ms, 1000);

        let private = serde_json::json!({"id": 1, "kind": "track", "sharing": "private"});
        assert!(parse_track(&private).is_none());
    }

    #[test]
    fn validate_rejects_preview_and_untrusted_hosts() {
        assert!(validate_audio_url("https://cf-hls-media.sndcdn.com/a.m3u8"));
        assert!(validate_audio_url(
            "https://playback.media-streaming.soundcloud.cloud/x"
        ));
        assert!(!validate_audio_url("https://evil.test/a.mp3"));
        assert!(!validate_audio_url("https://x.sndcdn.com/preview/a.mp3"));
        assert!(!validate_audio_url("http://cf-media.sndcdn.com/a.mp3"));
    }

    #[test]
    fn mime_helpers() {
        assert!(is_progressive_mime("audio/mpeg"));
        assert!(is_progressive_mime("audio/mp4; codecs=\"mp4a.40.2\""));
        assert!(!is_progressive_mime("audio/mpegurl"));
        assert!(is_hls_mime("audio/mp4"));
        assert!(!is_hls_mime("audio/aac"));
    }
}