//! SoundCloud source using the anonymous public `api-v2` web surface.
//!
//! No account, cookies or PO token are required. An anonymous `client_id` is
//! scraped from the SoundCloud homepage (cached) and used to query the public
//! catalog. `resolve` returns a directly playable stream URL:
//!   * progressive MP3/AAC  -> a plain media URL (played via `HttpRangeReader`)
//!   * HLS (m3u8)           -> a manifest URL (played via `HlsReader`)
//!
//! Format discovery and selection follows `yt-dlp`'s `SoundcloudIE`:
//!   * Rejects DRM (`ctr-*`, `cbc-*`), broken `abr` presets, unsupported codecs
//!     (such as Opus), and preview-only streams (`snipped`, `/preview/`,
//!     `/playlist/0/30/` on full tracks).
//!   * Supports all authorized non-DRM MP3 and AAC progressive/HLS streams,
//!     including `aac_160k` and `aac_96k`, ranking higher bitrate authorized
//!     streams first and falling back cleanly if a format or manifest is
//!     rejected or encrypted.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{MusicSource, StreamFailureKind, StreamInfo, Track};
use crate::audio::hls_reader::Playlist;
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

#[derive(Debug, Clone)]
#[allow(dead_code)] // Fields document the SoundCloud API shape; only a subset are read.
struct TranscodingEntry {
    index: usize,
    endpoint: String,
    normalized_protocol: String,
    preset: String,
    preset_base: String,
    mime_type: String,
    abr_kbps: Option<u32>,
    is_hq: bool,
    is_preview: bool,
}

#[derive(Debug, Clone)]
struct TranscodingDiagnostic {
    protocol: String,
    normalized_protocol: String,
    preset: String,
    mime_type: String,
    abr_kbps: Option<u32>,
    is_preview: bool,
    manifest_encryption: String,
    status: &'static str,
    rejection_reason: Option<String>,
}

impl TranscodingDiagnostic {
    fn format_compact(&self) -> String {
        let mut s = format!(
            "{}/{} ({}; mime={}; preview={}; enc={}",
            self.protocol,
            if self.preset.is_empty() {
                "-"
            } else {
                &self.preset
            },
            self.normalized_protocol,
            if self.mime_type.is_empty() {
                "-"
            } else {
                &self.mime_type
            },
            self.is_preview,
            self.manifest_encryption,
        );
        if let Some(abr) = self.abr_kbps {
            s.push_str(&format!("; abr={abr}k"));
        }
        s.push_str(&format!("; status={}", self.status));
        if let Some(reason) = &self.rejection_reason {
            s.push_str(&format!("; reason={reason}"));
        }
        s.push(')');
        s
    }
}

#[derive(Debug, Clone)]
struct TrackMetadataFields {
    track_id: String,
    permalink: String,
    access: String,
    policy: String,
    streamable: Option<bool>,
    sharing: String,
    embeddable_by: String,
    duration_ms: u64,
}

impl TrackMetadataFields {
    fn from_value(value: &Value, fallback_id: Option<&str>) -> Self {
        let id = value["id"]
            .as_u64()
            .map(|n| format!("{ID_PREFIX}{n}"))
            .or_else(|| fallback_id.map(str::to_string))
            .unwrap_or_else(|| "sc:unknown".to_string());
        let permalink = text(value, "permalink_url")
            .or_else(|| text(value, "permalink"))
            .unwrap_or_else(|| "<none>".to_string());
        let access = text(value, "access").unwrap_or_else(|| "<none>".to_string());
        let policy = text(value, "policy").unwrap_or_else(|| "<none>".to_string());
        let streamable = value["streamable"].as_bool();
        let sharing = text(value, "sharing").unwrap_or_else(|| "<none>".to_string());
        let embeddable_by = text(value, "embeddable_by").unwrap_or_else(|| "<none>".to_string());
        let duration_ms = value["duration"].as_u64().unwrap_or(0);
        Self {
            track_id: id,
            permalink,
            access,
            policy,
            streamable,
            sharing,
            embeddable_by,
            duration_ms,
        }
    }
}

enum CdnResolveOutcome {
    Ok(String),
    PreviewRejected(String),
    UntrustedHost(String),
    HttpFailure { status: u16, reason: String },
    NetworkError(String),
}

enum ManifestCheckOutcome {
    Playable {
        encryption_summary: String,
    },
    DrmProtected {
        encryption_summary: String,
    },
    EncryptedUnsupported {
        encryption_summary: String,
    },
    UnsupportedLayout {
        encryption_summary: String,
        reason: String,
    },
    HttpFailure {
        status: u16,
        reason: String,
    },
    NetworkError(String),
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
            .map_err(|err| AppError::SourceUnavailable {
                kind: StreamFailureKind::NetworkFailure,
                message: format!("soundcloud homepage request failed: {err}"),
            })?
            .text()
            .await
            .map_err(|err| AppError::SourceUnavailable {
                kind: StreamFailureKind::NetworkFailure,
                message: format!("soundcloud homepage body read failed: {err}"),
            })?;
        let id = extract_client_id(&html).ok_or_else(|| AppError::SourceUnavailable {
            kind: StreamFailureKind::NetworkFailure,
            message: "could not extract anonymous SoundCloud client_id".into(),
        })?;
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
        for attempt in 0..2 {
            let id = self.client_id().await?;
            let sep = if path.contains('?') { '&' } else { '?' };
            let url = format!("{API}/{path}{sep}client_id={id}");
            let resp =
                self.http
                    .get(&url)
                    .send()
                    .await
                    .map_err(|err| AppError::SourceUnavailable {
                        kind: StreamFailureKind::NetworkFailure,
                        message: format!("soundcloud API request {path} failed: {err}"),
                    })?;
            let status = resp.status().as_u16();
            if (status == 401 || status == 403) && attempt == 0 {
                tracing::warn!(path, status, "soundcloud client_id rejected; refreshing");
                self.invalidate_client_id();
                continue;
            }
            if status == 404 {
                return Err(AppError::SourceUnavailable {
                    kind: StreamFailureKind::PrivateTrack,
                    message: format!("soundcloud {path} returned HTTP 404 (private or removed)"),
                });
            }
            if status != 200 {
                return Err(AppError::SourceUnavailable {
                    kind: StreamFailureKind::NetworkFailure,
                    message: format!("soundcloud {path} returned HTTP {status}"),
                });
            }
            return resp
                .json::<Value>()
                .await
                .map_err(|err| AppError::SourceUnavailable {
                    kind: StreamFailureKind::NetworkFailure,
                    message: format!("soundcloud {path} JSON parse failed: {err}"),
                });
        }
        Err(AppError::SourceUnavailable {
            kind: StreamFailureKind::NetworkFailure,
            message: format!("soundcloud {path} failed after client_id refresh"),
        })
    }

    /// Resolve a transcoding endpoint into a validated CDN URL with explicit error reporting.
    async fn resolve_cdn_detailed(
        &self,
        endpoint: &str,
        auth: Option<&str>,
        duration_ms: u64,
    ) -> CdnResolveOutcome {
        for attempt in 0..2 {
            let id = match self.client_id().await {
                Ok(id) => id,
                Err(err) => return CdnResolveOutcome::NetworkError(err.to_string()),
            };
            let path = endpoint
                .strip_prefix(&format!("{API}/"))
                .unwrap_or(endpoint);
            let sep = if path.contains('?') { '&' } else { '?' };
            let mut url = format!("{API}/{path}{sep}client_id={id}");
            if let Some(auth) = auth {
                url.push_str("&track_authorization=");
                url.push_str(urlencoding::encode(auth).as_ref());
            }
            let resp = match self.http.get(&url).send().await {
                Ok(r) => r,
                Err(err) => {
                    return CdnResolveOutcome::NetworkError(format!(
                        "CDN resolve request error: {err}"
                    ))
                }
            };
            let status = resp.status().as_u16();
            if (status == 401 || status == 403) && attempt == 0 {
                self.invalidate_client_id();
                continue;
            }
            if status != 200 {
                return CdnResolveOutcome::HttpFailure {
                    status,
                    reason: format!("transcoding endpoint returned HTTP {status}"),
                };
            }
            let value: Value = match resp.json().await {
                Ok(v) => v,
                Err(err) => {
                    return CdnResolveOutcome::NetworkError(format!(
                        "transcoding JSON parse failed: {err}"
                    ))
                }
            };
            let Some(cdn) = value["url"].as_str().map(str::to_owned) else {
                return CdnResolveOutcome::HttpFailure {
                    status: 200,
                    reason: "transcoding JSON missing 'url' field".to_string(),
                };
            };
            if is_preview_stream_url(&cdn, duration_ms) {
                return CdnResolveOutcome::PreviewRejected(format!(
                    "resolved CDN URL is a preview stream ({cdn})"
                ));
            }
            if !validate_audio_url(&cdn) {
                return CdnResolveOutcome::UntrustedHost(format!(
                    "resolved CDN URL failed host/scheme validation ({cdn})"
                ));
            }
            return CdnResolveOutcome::Ok(cdn);
        }
        CdnResolveOutcome::NetworkError("CDN resolve exhausted client_id retries".to_string())
    }

    async fn check_hls_manifest(&self, manifest_url: &str) -> ManifestCheckOutcome {
        let resp = match self.http.get(manifest_url).send().await {
            Ok(r) => r,
            Err(err) => {
                return ManifestCheckOutcome::NetworkError(format!(
                    "HLS manifest request failed: {err}"
                ))
            }
        };
        let status = resp.status().as_u16();
        if status != 200 {
            return ManifestCheckOutcome::HttpFailure {
                status,
                reason: format!("HLS manifest returned HTTP {status}"),
            };
        }
        let body = match resp.text().await {
            Ok(b) => b,
            Err(err) => {
                return ManifestCheckOutcome::NetworkError(format!(
                    "HLS manifest read failed: {err}"
                ))
            }
        };
        let enc = Playlist::inspect_encryption(&body);
        let encryption_summary = enc.summary();
        if enc.drm_protected {
            return ManifestCheckOutcome::DrmProtected { encryption_summary };
        }
        if enc.encrypted {
            return ManifestCheckOutcome::EncryptedUnsupported { encryption_summary };
        }
        match Playlist::parse(manifest_url, &body) {
            Ok(_) => ManifestCheckOutcome::Playable { encryption_summary },
            Err(err) => ManifestCheckOutcome::UnsupportedLayout {
                encryption_summary,
                reason: err.to_string(),
            },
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
        Ok(self.tracks_from_collection(&value))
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
        let info = self.resolve_stream(Some(track_id), &value).await?;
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

    async fn related_tracks(&self, track_id: &str, limit: usize) -> Result<Vec<Track>, AppError> {
        let id = track_id.strip_prefix(ID_PREFIX).unwrap_or(track_id);
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(Vec::new());
        }
        let limit = limit.clamp(1, 50);
        let path = format!("tracks/{id}/related?limit={limit}&offset=0");
        let value = self.api_get(&path).await?;
        Ok(self.tracks_from_collection(&value))
    }

    async fn artist_catalog(
        &self,
        artist_query: &str,
        limit: usize,
    ) -> Result<Vec<Track>, AppError> {
        let query = artist_query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let limit = limit.clamp(1, 50);
        let path = format!(
            "search/tracks?q={}&limit={limit}&offset=0",
            urlencoding::encode(query)
        );
        let value = self.api_get(&path).await?;
        Ok(self.tracks_from_collection(&value))
    }

    async fn tag_catalog(&self, tag: &str, limit: usize) -> Result<Vec<Track>, AppError> {
        let tag = tag.trim();
        if tag.is_empty() {
            return Ok(Vec::new());
        }
        let limit = limit.clamp(1, 50);
        // Prefer the dedicated tag filter, fall back to free-text search.
        let tag_path = format!(
            "tracks?tags={}&limit={limit}&offset=0",
            urlencoding::encode(tag)
        );
        match self.api_get(&tag_path).await {
            Ok(value) => {
                let tracks = self.tracks_from_collection(&value);
                if !tracks.is_empty() {
                    return Ok(tracks);
                }
            }
            Err(err) => {
                tracing::debug!(error = %err, tag, "soundcloud tag filter failed; trying search");
            }
        }
        let search_path = format!(
            "search/tracks?q={}&limit={limit}&offset=0",
            urlencoding::encode(tag)
        );
        let value = self.api_get(&search_path).await?;
        Ok(self.tracks_from_collection(&value))
    }
}

impl SoundCloudSource {
    /// Parse a SoundCloud `collection` array into tracks, caching raw metadata
    /// for later stream resolution. Shared by search and catalog discovery.
    fn tracks_from_collection(&self, value: &Value) -> Vec<Track> {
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
                    cache.insert(
                        id,
                        CachedMeta {
                            stored_at: now,
                            raw,
                        },
                    );
                }
            }
        }
        tracks
    }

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

    async fn resolve_stream(
        &self,
        fallback_track_id: Option<&str>,
        value: &Value,
    ) -> Result<StreamInfo, AppError> {
        let meta = TrackMetadataFields::from_value(value, fallback_track_id);
        let (entries, mut diagnostics, mut candidate_indices, summary_flags) =
            analyze_transcodings(value, meta.duration_ms);

        if let Some((kind, reason)) = classify_metadata_block(&meta) {
            log_diagnostics(&meta, &diagnostics, Some((kind, &reason)), None, true);
            return Err(AppError::SourceUnavailable {
                kind,
                message: reason,
            });
        }

        if candidate_indices.is_empty() {
            let (kind, reason) = classify_no_candidates(&meta, &summary_flags, &diagnostics);
            log_diagnostics(&meta, &diagnostics, Some((kind, &reason)), None, true);
            return Err(AppError::SourceUnavailable {
                kind,
                message: reason,
            });
        }

        let auth = value["track_authorization"].as_str();
        sort_candidates(&mut candidate_indices, &entries);

        let mut saw_drm_runtime = summary_flags.has_drm;
        let mut saw_preview_runtime = summary_flags.has_preview;
        let mut saw_network_failure = false;
        let mut saw_hq_unauthorized = false;
        let mut last_network_msg: Option<String> = None;

        for (pos, &idx) in candidate_indices.iter().enumerate() {
            let entry = &entries[idx];
            match self
                .resolve_cdn_detailed(&entry.endpoint, auth, meta.duration_ms)
                .await
            {
                CdnResolveOutcome::Ok(cdn_url) => {
                    if entry.normalized_protocol == "hls" {
                        match self.check_hls_manifest(&cdn_url).await {
                            ManifestCheckOutcome::Playable { encryption_summary } => {
                                diagnostics[idx].manifest_encryption = encryption_summary;
                                diagnostics[idx].status = "selected";
                                for &rem_idx in candidate_indices.iter().skip(pos + 1) {
                                    diagnostics[rem_idx].status = "not_tried";
                                }
                                log_diagnostics(
                                    &meta,
                                    &diagnostics,
                                    None,
                                    Some(&diagnostics[idx]),
                                    false,
                                );
                                return Ok(StreamInfo {
                                    url: cdn_url,
                                    mime: "audio/mpegurl".to_string(),
                                });
                            }
                            ManifestCheckOutcome::DrmProtected { encryption_summary } => {
                                saw_drm_runtime = true;
                                diagnostics[idx].manifest_encryption = encryption_summary.clone();
                                diagnostics[idx].status = "rejected";
                                diagnostics[idx].rejection_reason = Some(format!(
                                    "manifest is DRM protected ({encryption_summary})"
                                ));
                            }
                            ManifestCheckOutcome::EncryptedUnsupported { encryption_summary } => {
                                diagnostics[idx].manifest_encryption = encryption_summary.clone();
                                diagnostics[idx].status = "rejected";
                                diagnostics[idx].rejection_reason = Some(format!(
                                    "manifest is encrypted ({encryption_summary}); unsupported by unencrypted HLS pipeline"
                                ));
                            }
                            ManifestCheckOutcome::UnsupportedLayout {
                                encryption_summary,
                                reason,
                            } => {
                                diagnostics[idx].manifest_encryption = encryption_summary;
                                diagnostics[idx].status = "rejected";
                                diagnostics[idx].rejection_reason =
                                    Some(format!("HLS manifest layout unsupported: {reason}"));
                            }
                            ManifestCheckOutcome::HttpFailure { status, reason } => {
                                if entry.is_hq && matches!(status, 401 | 403 | 404) {
                                    saw_hq_unauthorized = true;
                                } else {
                                    saw_network_failure = true;
                                    last_network_msg = Some(reason.clone());
                                }
                                diagnostics[idx].manifest_encryption = format!("http:{status}");
                                diagnostics[idx].status = "rejected";
                                diagnostics[idx].rejection_reason = Some(reason);
                            }
                            ManifestCheckOutcome::NetworkError(reason) => {
                                saw_network_failure = true;
                                last_network_msg = Some(reason.clone());
                                diagnostics[idx].manifest_encryption = "fetch_error".to_string();
                                diagnostics[idx].status = "rejected";
                                diagnostics[idx].rejection_reason = Some(reason);
                            }
                        }
                    } else {
                        diagnostics[idx].manifest_encryption = "none (progressive)".to_string();
                        diagnostics[idx].status = "selected";
                        for &rem_idx in candidate_indices.iter().skip(pos + 1) {
                            diagnostics[rem_idx].status = "not_tried";
                        }
                        log_diagnostics(&meta, &diagnostics, None, Some(&diagnostics[idx]), false);
                        let mime = if entry.mime_type.is_empty() {
                            "audio/mpeg".to_string()
                        } else {
                            entry.mime_type.clone()
                        };
                        return Ok(StreamInfo { url: cdn_url, mime });
                    }
                }
                CdnResolveOutcome::PreviewRejected(reason) => {
                    saw_preview_runtime = true;
                    diagnostics[idx].is_preview = true;
                    diagnostics[idx].status = "rejected";
                    diagnostics[idx].rejection_reason = Some(reason);
                }
                CdnResolveOutcome::UntrustedHost(reason) => {
                    diagnostics[idx].status = "rejected";
                    diagnostics[idx].rejection_reason = Some(reason);
                }
                CdnResolveOutcome::HttpFailure { status, reason } => {
                    if entry.is_hq && matches!(status, 401 | 403 | 404) {
                        saw_hq_unauthorized = true;
                        diagnostics[idx].status = "rejected";
                        diagnostics[idx].rejection_reason = Some(format!(
                            "HQ/Go+ stream requires subscription or authorization (HTTP {status})"
                        ));
                    } else {
                        saw_network_failure = true;
                        last_network_msg = Some(reason.clone());
                        diagnostics[idx].status = "rejected";
                        diagnostics[idx].rejection_reason = Some(reason);
                    }
                }
                CdnResolveOutcome::NetworkError(reason) => {
                    saw_network_failure = true;
                    last_network_msg = Some(reason.clone());
                    diagnostics[idx].status = "rejected";
                    diagnostics[idx].rejection_reason = Some(reason);
                }
            }
        }

        let (kind, reason) = if saw_network_failure {
            (
                StreamFailureKind::NetworkFailure,
                last_network_msg.unwrap_or_else(|| {
                    "failed to fetch authorized stream URL or HLS manifest".to_string()
                }),
            )
        } else if saw_drm_runtime {
            (
                StreamFailureKind::DrmProtected,
                "only DRM-protected or encrypted streams are available".to_string(),
            )
        } else if saw_preview_runtime {
            (
                StreamFailureKind::PreviewOnly,
                "only 30-second preview streams are available".to_string(),
            )
        } else if saw_hq_unauthorized {
            (
                StreamFailureKind::UnsupportedFormat,
                "only Go+/HQ streams requiring authorization are available".to_string(),
            )
        } else {
            (
                StreamFailureKind::UnsupportedFormat,
                summarize_rejections(&diagnostics),
            )
        };

        log_diagnostics(&meta, &diagnostics, Some((kind, &reason)), None, true);
        Err(AppError::SourceUnavailable {
            kind,
            message: reason,
        })
    }
}

#[derive(Default)]
struct TranscodingFlags {
    has_drm: bool,
    has_preview: bool,
    has_encrypted_hls: bool,
    has_unsupported_codec: bool,
    total: usize,
}

fn classify_metadata_block(meta: &TrackMetadataFields) -> Option<(StreamFailureKind, String)> {
    if meta.sharing == "private" {
        return Some((
            StreamFailureKind::PrivateTrack,
            format!("track {} is private (sharing=private)", meta.track_id),
        ));
    }
    if meta.embeddable_by == "none"
        || (meta.streamable == Some(false)
            && !matches!(meta.policy.as_str(), "BLOCK" | "BLOCKED" | "SNIP")
            && !matches!(meta.access.as_str(), "blocked" | "preview"))
    {
        return Some((
            StreamFailureKind::ThirdPartyPlaybackDisabled,
            format!(
                "third-party playback disabled (streamable={:?}, embeddable_by={})",
                meta.streamable, meta.embeddable_by
            ),
        ));
    }
    if matches!(meta.policy.as_str(), "BLOCK" | "BLOCKED") || meta.access == "blocked" {
        return Some((
            StreamFailureKind::RegionRestricted,
            format!(
                "track is restricted in this region (policy={}, access={})",
                meta.policy, meta.access
            ),
        ));
    }
    if meta.policy == "SNIP" || meta.access == "preview" {
        return Some((
            StreamFailureKind::PreviewOnly,
            format!(
                "track only allows 30s preview (policy={}, access={})",
                meta.policy, meta.access
            ),
        ));
    }
    if meta.streamable == Some(false) {
        return Some((
            StreamFailureKind::ThirdPartyPlaybackDisabled,
            "track is marked not streamable (streamable=false)".to_string(),
        ));
    }
    None
}

fn classify_no_candidates(
    meta: &TrackMetadataFields,
    flags: &TranscodingFlags,
    diagnostics: &[TranscodingDiagnostic],
) -> (StreamFailureKind, String) {
    if flags.total == 0 {
        return (
            StreamFailureKind::UnsupportedFormat,
            format!(
                "track {} returned no media transcodings (policy={}, access={})",
                meta.track_id, meta.policy, meta.access
            ),
        );
    }
    if flags.has_drm {
        return (
            StreamFailureKind::DrmProtected,
            "all full-length transcodings use DRM encryption (ctr/cbc-encrypted-hls)".to_string(),
        );
    }
    if flags.has_preview && !flags.has_encrypted_hls && !flags.has_unsupported_codec {
        return (
            StreamFailureKind::PreviewOnly,
            "only 30-second preview transcodings are present".to_string(),
        );
    }
    if flags.has_encrypted_hls {
        return (
            StreamFailureKind::UnsupportedFormat,
            "only AES-128 encrypted HLS transcodings are available".to_string(),
        );
    }
    (
        StreamFailureKind::UnsupportedFormat,
        summarize_rejections(diagnostics),
    )
}

fn summarize_rejections(diagnostics: &[TranscodingDiagnostic]) -> String {
    if diagnostics.is_empty() {
        return "no transcodings available".to_string();
    }
    let reasons: Vec<String> = diagnostics
        .iter()
        .filter_map(|d| {
            d.rejection_reason
                .as_ref()
                .map(|r| format!("{}/{}: {r}", d.protocol, d.preset))
        })
        .collect();
    if reasons.is_empty() {
        "no playable stream format found".to_string()
    } else {
        reasons.join("; ")
    }
}

fn analyze_transcodings(
    value: &Value,
    duration_ms: u64,
) -> (
    Vec<TranscodingEntry>,
    Vec<TranscodingDiagnostic>,
    Vec<usize>,
    TranscodingFlags,
) {
    let raw_list = value["media"]["transcodings"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut entries = Vec::with_capacity(raw_list.len());
    let mut diagnostics = Vec::with_capacity(raw_list.len());
    let mut candidates = Vec::new();
    let mut flags = TranscodingFlags {
        total: raw_list.len(),
        ..Default::default()
    };

    for (idx, t) in raw_list.iter().enumerate() {
        let endpoint = t["url"].as_str().unwrap_or("").to_string();
        let preset = t["preset"].as_str().unwrap_or("").to_string();
        let preset_base = preset.split('_').next().unwrap_or("").to_ascii_lowercase();
        let raw_protocol = t["format"]["protocol"]
            .as_str()
            .unwrap_or("http")
            .to_string();
        let mime_type = t["format"]["mime_type"].as_str().unwrap_or("").to_string();
        let is_hq = t["quality"].as_str() == Some("hq");
        let abr_kbps = parse_abr_kbps(&preset, is_hq);

        // Protocol normalization aligned with yt-dlp SoundcloudIE._extract_info_dict
        let normalized_protocol =
            if raw_protocol.starts_with("ctr-") || raw_protocol.starts_with("cbc-") {
                raw_protocol.clone()
            } else if raw_protocol == "encrypted-hls" || endpoint.contains("/encrypted-hls") {
                "hls-aes".to_string()
            } else if raw_protocol == "progressive" {
                "http".to_string()
            } else if raw_protocol != "hls" && endpoint.contains("/hls") {
                "hls".to_string()
            } else {
                raw_protocol.clone()
            };

        let is_preview = t["snipped"].as_bool() == Some(true)
            || endpoint.contains("/preview/")
            || (duration_ms > 35_000
                && (endpoint.contains("/preview/0/30/") || endpoint.contains("/playlist/0/30/")));

        let mut manifest_encryption =
            if raw_protocol.starts_with("ctr-") || raw_protocol.starts_with("cbc-") {
                format!("protocol:{raw_protocol}")
            } else if normalized_protocol == "hls-aes" {
                "protocol:encrypted-hls (AES-128)".to_string()
            } else {
                "uninspected".to_string()
            };

        let mut rejection_reason: Option<String> = None;

        if endpoint.is_empty() {
            rejection_reason = Some("missing transcoding url".to_string());
        } else if raw_protocol.starts_with("ctr-") || raw_protocol.starts_with("cbc-") {
            flags.has_drm = true;
            rejection_reason = Some(format!("DRM-protected protocol '{raw_protocol}'"));
        } else if normalized_protocol == "hls-aes" {
            flags.has_encrypted_hls = true;
            rejection_reason = Some(
                "AES-128 encrypted HLS ('encrypted-hls') is unsupported by unencrypted HLS pipeline"
                    .to_string(),
            );
        } else if is_preview {
            flags.has_preview = true;
            rejection_reason = Some("stream is a 30s preview (snipped/preview URL)".to_string());
        } else if preset_base == "abr" {
            flags.has_unsupported_codec = true;
            rejection_reason =
                Some("skipping broken adaptive 'abr' preset (matches yt-dlp)".to_string());
        } else if preset_base == "opus" || mime_base(&mime_type) == "audio/ogg" {
            flags.has_unsupported_codec = true;
            rejection_reason = Some(format!(
                "unsupported codec/container (preset='{preset}', mime='{mime_type}')"
            ));
        } else if normalized_protocol == "http" {
            if !is_progressive_mime(&mime_type) {
                flags.has_unsupported_codec = true;
                rejection_reason = Some(format!("unsupported progressive MIME '{mime_type}'"));
            } else {
                manifest_encryption = "none (progressive)".to_string();
            }
        } else if normalized_protocol == "hls" {
            if !is_hls_mime(&mime_type, &preset_base) {
                flags.has_unsupported_codec = true;
                rejection_reason = Some(format!(
                    "unsupported HLS MIME/preset (mime='{mime_type}', preset='{preset}')"
                ));
            }
        } else {
            flags.has_unsupported_codec = true;
            rejection_reason = Some(format!("unsupported protocol '{normalized_protocol}'"));
        }

        let accepted = rejection_reason.is_none();
        if accepted {
            candidates.push(idx);
        }

        entries.push(TranscodingEntry {
            index: idx,
            endpoint,
            normalized_protocol: normalized_protocol.clone(),
            preset: preset.clone(),
            preset_base,
            mime_type: mime_type.clone(),
            abr_kbps,
            is_hq,
            is_preview,
        });

        diagnostics.push(TranscodingDiagnostic {
            protocol: raw_protocol,
            normalized_protocol,
            preset,
            mime_type,
            abr_kbps,
            is_preview,
            manifest_encryption,
            status: if accepted { "candidate" } else { "rejected" },
            rejection_reason,
        });
    }

    (entries, diagnostics, candidates, flags)
}

/// Rank authorized non-DRM streams similarly to `yt-dlp` SoundcloudIE:
/// standard anonymous-accessible streams before Go+/HQ-only streams, then
/// higher quality (`abr`), AAC >= MP3, progressive HTTP >= HLS when tied.
fn sort_candidates(candidate_indices: &mut [usize], entries: &[TranscodingEntry]) {
    candidate_indices.sort_by(|&a, &b| {
        let ea = &entries[a];
        let eb = &entries[b];

        let abr_a = effective_abr(ea);
        let abr_b = effective_abr(eb);
        ea.is_hq
            .cmp(&eb.is_hq)
            .then_with(|| abr_b.cmp(&abr_a))
            .then_with(|| is_aac_entry(eb).cmp(&is_aac_entry(ea)))
            .then_with(|| {
                (eb.normalized_protocol == "http").cmp(&(ea.normalized_protocol == "http"))
            })
            .then_with(|| ea.index.cmp(&eb.index))
    });
}

fn effective_abr(e: &TranscodingEntry) -> u32 {
    if let Some(abr) = e.abr_kbps {
        return abr;
    }
    if e.preset_base == "aac"
        || mime_base(&e.mime_type) == "audio/mp4"
        || mime_base(&e.mime_type) == "audio/aac"
    {
        if e.is_hq {
            256
        } else {
            160
        }
    } else if e.preset_base == "mp3"
        || matches!(mime_base(&e.mime_type), "audio/mpeg" | "audio/mp3")
    {
        128
    } else {
        0
    }
}

fn is_aac_entry(e: &TranscodingEntry) -> bool {
    e.preset_base == "aac"
        || matches!(
            mime_base(&e.mime_type),
            "audio/mp4"
                | "audio/aac"
                | "audio/aacp"
                | "audio/x-aac"
                | "audio/x-m4a"
                | "audio/m4a"
                | "audio/mp4a-latm"
        )
}

fn parse_abr_kbps(preset: &str, is_hq: bool) -> Option<u32> {
    if let Some(stripped) = preset.strip_suffix('k') {
        if let Some(digits) = stripped.rsplit('_').next() {
            if let Ok(val) = digits.parse::<u32>() {
                return Some(val);
            }
        }
    }
    if is_hq && preset.contains("aac") {
        return Some(256);
    }
    None
}

fn log_diagnostics(
    meta: &TrackMetadataFields,
    diagnostics: &[TranscodingDiagnostic],
    failure: Option<(StreamFailureKind, &str)>,
    selected: Option<&TranscodingDiagnostic>,
    is_error: bool,
) {
    let transcodings_summary: Vec<String> = diagnostics
        .iter()
        .map(TranscodingDiagnostic::format_compact)
        .collect();
    let transcodings_joined = if transcodings_summary.is_empty() {
        "<none>".to_string()
    } else {
        transcodings_summary.join(" | ")
    };

    if is_error {
        let (kind, reason) = failure.unwrap_or((StreamFailureKind::UnsupportedFormat, "unknown"));
        tracing::warn!(
            track_id = %meta.track_id,
            permalink = %meta.permalink,
            access = %meta.access,
            policy = %meta.policy,
            streamable = ?meta.streamable,
            sharing = %meta.sharing,
            embeddable_by = %meta.embeddable_by,
            failure_kind = %kind.label(),
            reason = %reason,
            transcodings = %transcodings_joined,
            "soundcloud playback unavailable"
        );
    } else if let Some(sel) = selected {
        tracing::info!(
            track_id = %meta.track_id,
            permalink = %meta.permalink,
            access = %meta.access,
            policy = %meta.policy,
            streamable = ?meta.streamable,
            sharing = %meta.sharing,
            selected_protocol = %sel.protocol,
            selected_preset = %sel.preset,
            selected_mime = %sel.mime_type,
            selected_is_preview = sel.is_preview,
            manifest_encryption = %sel.manifest_encryption,
            transcodings = %transcodings_joined,
            "soundcloud stream resolved"
        );
    }
}

/// Assess search-time track availability without extra per-track HTTP calls.
fn assess_track_availability(value: &Value) -> (bool, Option<StreamFailureKind>, Option<String>) {
    let meta = TrackMetadataFields::from_value(value, None);
    if let Some((kind, reason)) = classify_metadata_block(&meta) {
        return (false, Some(kind), Some(reason));
    }
    if value["media"]["transcodings"].as_array().is_some() {
        let (_entries, diagnostics, candidates, flags) =
            analyze_transcodings(value, meta.duration_ms);
        if candidates.is_empty() {
            let (kind, reason) = classify_no_candidates(&meta, &flags, &diagnostics);
            log_diagnostics(&meta, &diagnostics, Some((kind, &reason)), None, true);
            return (false, Some(kind), Some(reason));
        }
    }
    (true, None, None)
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

fn mime_base(mime: &str) -> &str {
    mime.split(';').next().unwrap_or("").trim()
}

fn is_progressive_mime(mime: &str) -> bool {
    matches!(
        mime_base(mime),
        "audio/mpeg"
            | "audio/mp3"
            | "audio/aac"
            | "audio/aacp"
            | "audio/x-aac"
            | "audio/mp4"
            | "audio/x-m4a"
            | "audio/m4a"
            | "audio/mp4a-latm"
    )
}

fn is_hls_mime(mime: &str, preset_base: &str) -> bool {
    if matches!(
        mime_base(mime),
        "audio/mpeg"
            | "audio/mp3"
            | "audio/aac"
            | "audio/aacp"
            | "audio/x-aac"
            | "audio/mp4"
            | "audio/x-m4a"
            | "audio/m4a"
            | "audio/mp4a-latm"
    ) {
        return true;
    }
    matches!(
        mime_base(mime),
        "application/vnd.apple.mpegurl" | "application/x-mpegurl"
    ) && matches!(preset_base, "aac" | "mp3" | "")
}

fn is_preview_stream_url(raw: &str, duration_ms: u64) -> bool {
    if let Ok(url) = url::Url::parse(raw) {
        let host = url.host_str().unwrap_or("");
        let path = url.path();
        if host.contains("preview") || path.contains("/preview/") {
            return true;
        }
        if duration_ms > 35_000
            && (path.contains("/preview/0/30/") || path.contains("/playlist/0/30/"))
        {
            return true;
        }
        false
    } else {
        raw.contains("/preview/")
    }
}

/// Accept only full-length SoundCloud CDN hosts; reject preview and untrusted URLs.
fn validate_audio_url(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    let host = url.host_str().unwrap_or("");
    let trusted_host = host.ends_with(".sndcdn.com")
        || host == "soundcloud.cloud"
        || host.ends_with(".soundcloud.cloud")
        || host.ends_with(".soundcloud.com");
    url.scheme() == "https"
        && trusted_host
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
    let permalink_url = text(value, "permalink_url").or_else(|| text(value, "permalink"));

    // Extract uploader-provided genre and tag_list. These are real metadata that
    // the previous implementation discarded. They are independent of any radio
    // station genre and are normalized/filtered before use.
    let raw_genre = text(value, "genre");
    let raw_tags = text(value, "tag_list").map(|tl| crate::genre::split_tag_list(&tl));
    let mut genre_inputs: Vec<String> = Vec::new();
    if let Some(g) = raw_genre.clone() {
        genre_inputs.push(g);
    }
    if let Some(tags) = raw_tags.clone() {
        genre_inputs.extend(tags.iter().cloned());
    }
    let genres = crate::genre::normalize_genres(genre_inputs);
    let genre_source = if genres.is_empty() {
        Some(Track::UNKNOWN_GENRE_SOURCE.to_string())
    } else {
        Some("soundcloud".to_string())
    };
    let genre_confidence = if genres.is_empty() { None } else { Some(0.5) };

    let (playable, unavailable_kind, unavailable_reason) = assess_track_availability(value);
    Some(Track {
        id: format!("{ID_PREFIX}{id}"),
        title,
        artist,
        duration_ms,
        release_year: value["release_date"]
            .as_str()
            .and_then(|date| date.get(..4))
            .and_then(|year| year.parse::<u16>().ok())
            .filter(|year| (1000..=9999).contains(year)),
        thumbnail_url: artwork,
        avatar_url: avatar,
        artist_id: None,
        artist_credits: vec![],
        permalink_url,
        playable,
        unavailable_kind,
        unavailable_reason,
        genres,
        tags: raw_tags.unwrap_or_default(),
        genre_source,
        genre_source_level: None,
        genre_confidence,
        recording_mbid: None,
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
            "user": {"username": "A"}, "sharing": "public",
            "permalink_url": "https://soundcloud.com/a/t"
        });
        let t = parse_track(&v).unwrap();
        assert_eq!(t.id, "sc:42");
        assert_eq!(t.artist, "A");
        assert_eq!(t.duration_ms, 1000);
        assert!(t.playable);
        assert_eq!(
            t.permalink_url.as_deref(),
            Some("https://soundcloud.com/a/t")
        );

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
        assert!(is_preview_stream_url(
            "https://cf-hls-media.sndcdn.com/playlist/0/30/abc.m3u8",
            180_000
        ));
        assert!(!is_preview_stream_url(
            "https://cf-hls-media.sndcdn.com/playlist/0/30/abc.m3u8",
            25_000
        ));
    }

    #[test]
    fn mime_helpers_support_aac_hls_streams() {
        assert!(is_progressive_mime("audio/mpeg"));
        assert!(is_progressive_mime("audio/mp4; codecs=\"mp4a.40.2\""));
        assert!(!is_progressive_mime("audio/mpegurl"));
        assert!(is_hls_mime("audio/mp4", "aac"));
        assert!(is_hls_mime("audio/mp4; codecs=\"mp4a.40.2\"", "aac"));
        assert!(is_hls_mime("audio/aac", "aac"));
        assert!(is_hls_mime("audio/x-m4a", "aac"));
        assert!(is_hls_mime("application/vnd.apple.mpegurl", "aac"));
        assert!(!is_hls_mime("audio/ogg; codecs=\"opus\"", "opus"));
    }

    #[test]
    fn accepts_and_ranks_aac_hls_96_and_160_kbps() {
        let track = serde_json::json!({
            "id": 1001,
            "kind": "track",
            "title": "Modern AAC Track",
            "duration": 210_000,
            "sharing": "public",
            "streamable": true,
            "policy": "ALLOW",
            "access": "playable",
            "user": { "username": "Artist" },
            "media": {
                "transcodings": [
                    {
                        "url": "https://api-v2.soundcloud.com/media/soundcloud:tracks:1001/1/hls",
                        "preset": "abr_sq",
                        "snipped": false,
                        "format": { "protocol": "hls", "mime_type": "audio/mpegurl" }
                    },
                    {
                        "url": "https://api-v2.soundcloud.com/media/soundcloud:tracks:1001/2/hls",
                        "preset": "aac_96k",
                        "snipped": false,
                        "format": { "protocol": "hls", "mime_type": "audio/aac" }
                    },
                    {
                        "url": "https://api-v2.soundcloud.com/media/soundcloud:tracks:1001/3/hls",
                        "preset": "aac_160k",
                        "snipped": false,
                        "format": { "protocol": "hls", "mime_type": "audio/mp4; codecs=\"mp4a.40.2\"" }
                    }
                ]
            }
        });
        let (entries, _diag, mut candidates, _flags) = analyze_transcodings(&track, 210_000);
        assert_eq!(candidates.len(), 2);
        sort_candidates(&mut candidates, &entries);
        assert_eq!(entries[candidates[0]].preset, "aac_160k");
        assert_eq!(entries[candidates[1]].preset, "aac_96k");
        assert!(parse_track(&track).unwrap().playable);
    }

    #[test]
    fn distinguishes_all_unavailable_categories_in_metadata_and_search() {
        let base = serde_json::json!({
            "id": 7,
            "kind": "track",
            "title": "Test",
            "duration": 180_000,
            "user": { "username": "U" },
            "sharing": "public",
            "streamable": true,
            "policy": "ALLOW",
            "access": "playable"
        });

        let mut region = base.clone();
        region["policy"] = serde_json::json!("BLOCK");
        let parsed_region = parse_track(&region).unwrap();
        assert!(!parsed_region.playable);
        assert_eq!(
            parsed_region.unavailable_kind,
            Some(StreamFailureKind::RegionRestricted)
        );

        let mut preview = base.clone();
        preview["access"] = serde_json::json!("preview");
        let parsed_preview = parse_track(&preview).unwrap();
        assert!(!parsed_preview.playable);
        assert_eq!(
            parsed_preview.unavailable_kind,
            Some(StreamFailureKind::PreviewOnly)
        );

        let mut disabled = base.clone();
        disabled["embeddable_by"] = serde_json::json!("none");
        let parsed_disabled = parse_track(&disabled).unwrap();
        assert!(!parsed_disabled.playable);
        assert_eq!(
            parsed_disabled.unavailable_kind,
            Some(StreamFailureKind::ThirdPartyPlaybackDisabled)
        );

        let mut drm = base.clone();
        drm["media"] = serde_json::json!({
            "transcodings": [{
                "url": "https://api-v2.soundcloud.com/media/soundcloud:tracks:7/x/ctr-encrypted-hls",
                "preset": "aac_160k",
                "snipped": false,
                "format": { "protocol": "ctr-encrypted-hls", "mime_type": "audio/mp4; codecs=\"mp4a.40.2\"" }
            }]
        });
        let parsed_drm = parse_track(&drm).unwrap();
        assert!(!parsed_drm.playable);
        assert_eq!(
            parsed_drm.unavailable_kind,
            Some(StreamFailureKind::DrmProtected)
        );

        let mut opus_only = base.clone();
        opus_only["media"] = serde_json::json!({
            "transcodings": [{
                "url": "https://api-v2.soundcloud.com/media/soundcloud:tracks:7/x/hls",
                "preset": "opus_0_0",
                "snipped": false,
                "format": { "protocol": "hls", "mime_type": "audio/ogg; codecs=\"opus\"" }
            }]
        });
        let parsed_unsupported = parse_track(&opus_only).unwrap();
        assert!(!parsed_unsupported.playable);
        assert_eq!(
            parsed_unsupported.unavailable_kind,
            Some(StreamFailureKind::UnsupportedFormat)
        );

        let meta_priv = TrackMetadataFields::from_value(
            &serde_json::json!({"id": 9, "sharing": "private"}),
            None,
        );
        assert_eq!(
            classify_metadata_block(&meta_priv).map(|(k, _)| k),
            Some(StreamFailureKind::PrivateTrack)
        );
    }
}
