//! Async concurrent HLS segment fetcher + ordered cache + streaming reader.
//!
//! Fetches the VOD playlist over the shared [`HttpPool`], parses `#EXTINF`
//! durations and `#EXT-X-MAP` init segments, and downloads segments in parallel
//! (bounded concurrency 2..=4) into a sliding window ahead of the decoder.
//!
//! Exposes [`HlsStreamReader`] (`is_seekable() == false`) so Symphonia's fMP4
//! demuxer starts immediately from `init.mp4` + segment 1 without scanning all
//! segments across the entire track. Seeking maps timestamps via `#EXTINF`
//! directly to the target segment index.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use tokio::sync::Notify;

use crate::error::AppError;
use crate::http_pool::HttpPool;

const STARTUP_BUFFER_MS: u64 = 2_500;
const MIN_BUFFER_AHEAD_MS: u64 = 30_000;
const MID_BUFFER_AHEAD_MS: u64 = 45_000;
const MAX_BUFFER_AHEAD_MS: u64 = 60_000;
const MAX_RETRIES: usize = 3;

#[derive(Debug, Clone)]
pub struct SegmentMeta {
    pub url: String,
    pub duration_ms: u64,
    pub start_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEncryptionInfo {
    pub encrypted: bool,
    pub drm_protected: bool,
    pub methods: Vec<String>,
    pub key_formats: Vec<String>,
    pub has_session_key: bool,
}

impl ManifestEncryptionInfo {
    pub fn summary(&self) -> String {
        if self.methods.is_empty() && !self.has_session_key {
            return "none".to_string();
        }
        let mut parts = Vec::new();
        if !self.methods.is_empty() {
            parts.push(format!("METHOD={}", self.methods.join(",")));
        }
        if !self.key_formats.is_empty() {
            parts.push(format!("KEYFORMAT={}", self.key_formats.join(",")));
        }
        if self.has_session_key {
            parts.push("EXT-X-SESSION-KEY".to_string());
        }
        parts.join(" ")
    }
}

fn parse_hls_attribute(attrs: &str, name: &str) -> Option<String> {
    let mut rest = attrs.trim();
    while !rest.is_empty() {
        let eq_pos = rest.find('=')?;
        let key = rest[..eq_pos].trim();
        let after_eq = rest[eq_pos + 1..].trim_start();
        let (val, next) = if let Some(quoted) = after_eq.strip_prefix('"') {
            let end_quote = quoted.find('"')?;
            let v = &quoted[..end_quote];
            let rem = quoted[end_quote + 1..].trim_start();
            (v, rem.strip_prefix(',').unwrap_or(rem))
        } else if let Some(comma) = after_eq.find(',') {
            (after_eq[..comma].trim(), &after_eq[comma + 1..])
        } else {
            (after_eq.trim(), "")
        };
        if key.eq_ignore_ascii_case(name) {
            return Some(val.to_string());
        }
        rest = next.trim_start();
    }
    None
}

fn is_drm_method_or_keyformat(method: &str, key_format: Option<&str>) -> bool {
    let m = method.to_ascii_uppercase();
    if matches!(
        m.as_str(),
        "SAMPLE-AES" | "SAMPLE-AES-CTR" | "SAMPLE-AES-CENC" | "SAMPLE-AES-CBC" | "CENC" | "CBCS"
    ) || m.contains("SAMPLE-AES")
    {
        return true;
    }
    if let Some(kf) = key_format {
        let lower = kf.to_ascii_lowercase();
        if lower.contains("widevine")
            || lower.contains("edef8ba9-79d6-4ace-a3c8-27dcd51d21ed")
            || lower.contains("playready")
            || lower.contains("9a04f079-9840-4286-ab92-e65be0885f95")
            || lower.contains("streamingkeydelivery")
            || lower.contains("fairplay")
        {
            return true;
        }
    }
    false
}

/** A parsed, unencrypted VOD playlist with per-segment durations. */
pub struct Playlist {
    pub segments: Vec<SegmentMeta>,
    pub has_init: bool,
    pub total_duration_ms: u64,
    pub encryption: ManifestEncryptionInfo,
}

impl Playlist {
    pub fn inspect_encryption(raw: &str) -> ManifestEncryptionInfo {
        let mut methods: Vec<String> = Vec::new();
        let mut key_formats: Vec<String> = Vec::new();
        let mut has_session_key = false;
        let mut encrypted = false;
        let mut drm_protected = false;

        for line in raw.trim_start_matches('\u{feff}').lines().map(str::trim) {
            let attrs = if let Some(a) = line.strip_prefix("#EXT-X-KEY:") {
                Some(a)
            } else if let Some(a) = line.strip_prefix("#EXT-X-SESSION-KEY:") {
                has_session_key = true;
                Some(a)
            } else {
                None
            };
            if let Some(attrs) = attrs {
                let method = parse_hls_attribute(attrs, "METHOD")
                    .map(|m| m.to_ascii_uppercase())
                    .unwrap_or_else(|| "UNKNOWN".to_string());
                let kf = parse_hls_attribute(attrs, "KEYFORMAT");
                if method != "NONE" {
                    encrypted = true;
                }
                if is_drm_method_or_keyformat(&method, kf.as_deref()) {
                    drm_protected = true;
                }
                if !methods.contains(&method) {
                    methods.push(method);
                }
                if let Some(kf) = kf {
                    if !key_formats.contains(&kf) {
                        key_formats.push(kf);
                    }
                }
            }
        }

        if has_session_key && methods.is_empty() {
            encrypted = true;
        }

        ManifestEncryptionInfo {
            encrypted,
            drm_protected,
            methods,
            key_formats,
            has_session_key,
        }
    }

    pub fn parse(base: &str, raw: &str) -> Result<Self, AppError> {
        let encryption = Self::inspect_encryption(raw);
        let mut lines = raw.trim_start_matches('\u{feff}').lines().map(str::trim);
        if lines.next() != Some("#EXTM3U") {
            return Err(AppError::Audio("invalid HLS manifest".into()));
        }
        if encryption.encrypted {
            let msg = if encryption.drm_protected {
                format!("DRM-protected HLS manifest ({})", encryption.summary())
            } else {
                format!("encrypted HLS unsupported ({})", encryption.summary())
            };
            return Err(AppError::Audio(msg));
        }
        let base =
            url::Url::parse(base).map_err(|_| AppError::Audio("invalid HLS base url".into()))?;
        let mut segments = Vec::new();
        let mut ended = false;
        let mut has_init = false;
        let mut pending_duration_ms: u64 = 0;
        let mut acc_ms: u64 = 0;

        for line in lines {
            if line.is_empty() {
                continue;
            }
            if line == "#EXT-X-ENDLIST" {
                ended = true;
                continue;
            }
            if ended {
                return Err(AppError::Audio("data after HLS end marker".into()));
            }
            if let Some(key) = line.strip_prefix("#EXT-X-KEY:") {
                let method = parse_hls_attribute(key, "METHOD")
                    .map(|m| m.to_ascii_uppercase())
                    .unwrap_or_default();
                if method != "NONE" {
                    return Err(AppError::Audio(format!(
                        "encrypted HLS unsupported ({})",
                        encryption.summary()
                    )));
                }
            } else if let Some(map) = line.strip_prefix("#EXT-X-MAP:") {
                if has_init || !segments.is_empty() || map.contains("BYTERANGE") {
                    return Err(AppError::Audio("unsupported HLS init layout".into()));
                }
                let uri = parse_hls_attribute(map, "URI")
                    .filter(|u| !u.is_empty())
                    .ok_or_else(|| AppError::Audio("invalid HLS init url".into()))?;
                let url = base
                    .join(&uri)
                    .map_err(|_| AppError::Audio("invalid HLS init url".into()))?;
                segments.push(SegmentMeta {
                    url: url.to_string(),
                    duration_ms: 0,
                    start_ms: 0,
                });
                has_init = true;
            } else if let Some(extinf) = line.strip_prefix("#EXTINF:") {
                let secs_str = extinf.split(',').next().unwrap_or("").trim();
                let secs = secs_str.parse::<f64>().unwrap_or(0.0).max(0.0);
                pending_duration_ms = (secs * 1000.0).round() as u64;
            } else if line.starts_with("#EXT-X-STREAM-INF:")
                || line.starts_with("#EXT-X-I-FRAME-STREAM-INF:")
                || line.starts_with("#EXT-X-SESSION-KEY:")
                || line.starts_with("#EXT-X-BYTERANGE:")
            {
                return Err(AppError::Audio("unsupported HLS layout".into()));
            } else if !line.starts_with('#') {
                let url = base
                    .join(line)
                    .map_err(|_| AppError::Audio("invalid HLS segment url".into()))?;
                let dur = if pending_duration_ms > 0 {
                    pending_duration_ms
                } else {
                    10_000
                };
                segments.push(SegmentMeta {
                    url: url.to_string(),
                    duration_ms: dur,
                    start_ms: acc_ms,
                });
                acc_ms += dur;
                pending_duration_ms = 0;
            }
        }
        if !ended || segments.is_empty() {
            return Err(AppError::Audio("incomplete HLS playlist".into()));
        }
        Ok(Self {
            segments,
            has_init,
            total_duration_ms: acc_ms,
            encryption,
        })
    }

    /** Map a playback timestamp in ms to `(segment_index, offset_within_segment_ms)`. */
    pub fn locate_time(&self, target_ms: u64) -> (usize, u64) {
        let first_media = usize::from(self.has_init);
        if first_media >= self.segments.len() {
            return (0, 0);
        }
        let media = &self.segments[first_media..];
        let idx = media.partition_point(|s| s.start_ms + s.duration_ms <= target_ms);
        let clamped = idx.min(media.len() - 1);
        let seg_idx = first_media + clamped;
        let offset = target_ms.saturating_sub(self.segments[seg_idx].start_ms);
        (seg_idx, offset)
    }
}

struct SegmentStore {
    data: Vec<Option<Vec<u8>>>,
    errors: Vec<Option<String>>,
    in_flight: Vec<bool>,
    read_cursor: usize,
    throughput_bps: f64,
    buffer_target_ms: u64,
    concurrency: usize,
}

pub struct HlsSession {
    pool: HttpPool,
    playlist: Playlist,
    store: Mutex<SegmentStore>,
    ready_cv: Condvar,
    wake: Notify,
    cancel: AtomicBool,
    active: AtomicBool,
    generation: AtomicU64,
    pub manifest_ms: u128,
}

impl HlsSession {
    pub fn open(pool: HttpPool, url: String, prefetch_only: bool) -> Result<Arc<Self>, AppError> {
        let t_manifest = Instant::now();
        let client = pool.client().clone();
        let manifest_url = url.clone();
        let manifest = pool
            .runtime()
            .block_on(async move { fetch_text_with_retry(&client, &manifest_url).await })?;
        let manifest_ms = t_manifest.elapsed().as_millis();

        let playlist = match Playlist::parse(&url, &manifest) {
            Ok(p) => p,
            Err(err) => {
                let enc = Playlist::inspect_encryption(&manifest);
                tracing::warn!(
                    encryption = %enc.summary(),
                    encrypted = enc.encrypted,
                    drm_protected = enc.drm_protected,
                    error = %err,
                    "hls manifest rejected"
                );
                return Err(err);
            }
        };
        let count = playlist.segments.len();

        let session = Arc::new(Self {
            pool: pool.clone(),
            playlist,
            store: Mutex::new(SegmentStore {
                data: vec![None; count],
                errors: vec![None; count],
                in_flight: vec![false; count],
                read_cursor: 0,
                throughput_bps: 0.0,
                buffer_target_ms: MIN_BUFFER_AHEAD_MS,
                concurrency: 3,
            }),
            ready_cv: Condvar::new(),
            wake: Notify::new(),
            cancel: AtomicBool::new(false),
            active: AtomicBool::new(!prefetch_only),
            generation: AtomicU64::new(0),
            manifest_ms,
        });

        tracing::info!(
            segments = count,
            has_init = session.playlist.has_init,
            duration_ms = session.playlist.total_duration_ms,
            encryption = %session.playlist.encryption.summary(),
            manifest_ms,
            prefetch_only,
            "hls manifest parsed"
        );

        let runner = session.clone();
        pool.runtime().spawn(async move {
            runner.run_scheduler().await;
        });

        Ok(session)
    }

    /** Promote a prefetched session to active playback (expands background buffer to 30-60s). */
    pub fn promote_to_active(&self) {
        self.active.store(true, Ordering::Release);
        self.wake.notify_one();
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        self.wake.notify_waiters();
        self.ready_cv.notify_all();
    }

    pub fn playlist(&self) -> &Playlist {
        &self.playlist
    }

    pub fn buffer_target_ms(&self) -> u64 {
        self.store.lock().expect("hls store").buffer_target_ms
    }

    /** Wait until startup segments (init + >= 2.5s audio) are buffered in memory. */
    pub fn wait_for_startup(&self) -> Result<(), AppError> {
        let mut needed = Vec::new();
        if self.playlist.has_init {
            needed.push(0);
        }
        let first_media = usize::from(self.playlist.has_init);
        let mut covered_ms = 0u64;
        for (idx, seg) in self.playlist.segments.iter().enumerate().skip(first_media) {
            needed.push(idx);
            covered_ms += seg.duration_ms;
            if covered_ms >= STARTUP_BUFFER_MS {
                break;
            }
        }
        for idx in needed {
            self.wait_for_segment(idx)
                .map_err(|err| AppError::Audio(format!("hls startup segment {idx}: {err}")))?;
        }
        Ok(())
    }

    /** Reposition prefetch/streaming cursor for a seek, returning `(segment_index, intra_offset_ms)`. */
    pub fn seek_to_ms(&self, target_ms: u64) -> (usize, u64) {
        let (seg_idx, offset_ms) = self.playlist.locate_time(target_ms);
        self.generation.fetch_add(1, Ordering::AcqRel);
        {
            let mut store = self.store.lock().expect("hls store");
            store.read_cursor = seg_idx;
            store.errors[seg_idx] = None;
        }
        self.wake.notify_one();
        (seg_idx, offset_ms)
    }

    pub fn reader_from_segment(self: &Arc<Self>, start_seg: usize) -> HlsStreamReader {
        let mut order = Vec::new();
        let first_media = usize::from(self.playlist.has_init);
        if self.playlist.has_init {
            order.push(0);
        }
        let media_start = start_seg.max(first_media);
        for idx in media_start..self.playlist.segments.len() {
            order.push(idx);
        }
        {
            let mut store = self.store.lock().expect("hls store");
            store.read_cursor = media_start;
        }
        self.wake.notify_one();

        HlsStreamReader {
            session: self.clone(),
            order,
            order_pos: 0,
            seg_offset: 0,
            current: Vec::new(),
            stream_pos: 0,
        }
    }

    fn wait_for_segment(&self, index: usize) -> io::Result<Vec<u8>> {
        let mut guard = self.store.lock().expect("hls store");
        loop {
            if self.cancel.load(Ordering::Acquire) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "hls session cancelled",
                ));
            }
            if let Some(bytes) = &guard.data[index] {
                return Ok(bytes.clone());
            }
            if let Some(err) = &guard.errors[index] {
                return Err(io::Error::other(err.clone()));
            }
            guard = self.ready_cv.wait(guard).expect("hls store");
        }
    }

    fn mark_read(&self, seg_idx: usize) {
        let mut store = self.store.lock().expect("hls store");
        if seg_idx > store.read_cursor {
            store.read_cursor = seg_idx;
            // Evict old media segments far behind the playback cursor to bound RAM.
            let keep_from = seg_idx.saturating_sub(2);
            let first_media = usize::from(self.playlist.has_init);
            for slot in store.data.iter_mut().take(keep_from).skip(first_media) {
                *slot = None;
            }
        }
        drop(store);
        self.wake.notify_one();
    }

    async fn run_scheduler(self: Arc<Self>) {
        loop {
            if self.cancel.load(Ordering::Acquire) {
                break;
            }

            let next_indices = self.pick_next_segments();
            if next_indices.is_empty() {
                let _ =
                    tokio::time::timeout(Duration::from_millis(250), self.wake.notified()).await;
                continue;
            }

            for idx in next_indices {
                let session = self.clone();
                let gen_at_spawn = self.generation.load(Ordering::Acquire);
                self.pool.runtime().spawn(async move {
                    session.download_segment(idx, gen_at_spawn).await;
                });
            }

            self.wake.notified().await;
        }
    }

    fn pick_next_segments(&self) -> Vec<usize> {
        let mut store = self.store.lock().expect("hls store");
        let count = self.playlist.segments.len();
        let active = self.active.load(Ordering::Acquire);
        let target_ms = if active {
            store.buffer_target_ms
        } else {
            STARTUP_BUFFER_MS
        };
        let max_inflight = if active { store.concurrency } else { 2 };

        let current_inflight = store.in_flight.iter().filter(|&&f| f).count();
        if current_inflight >= max_inflight {
            return Vec::new();
        }
        let mut slots = max_inflight - current_inflight;
        let mut picked = Vec::new();

        // Always prioritize init segment (0) if needed.
        if self.playlist.has_init
            && store.data[0].is_none()
            && !store.in_flight[0]
            && store.errors[0].is_none()
            && slots > 0
        {
            store.in_flight[0] = true;
            picked.push(0);
            slots -= 1;
        }

        let start = store.read_cursor.max(usize::from(self.playlist.has_init));
        let mut acc_ms = 0u64;
        for idx in start..count {
            if slots == 0 {
                break;
            }
            let seg_dur = self.playlist.segments[idx].duration_ms;
            if store.data[idx].is_none() && !store.in_flight[idx] && store.errors[idx].is_none() {
                store.in_flight[idx] = true;
                picked.push(idx);
                slots -= 1;
            }
            acc_ms += seg_dur;
            if acc_ms >= target_ms {
                break;
            }
        }
        picked
    }

    async fn download_segment(&self, index: usize, spawned_gen: u64) {
        let url = self.playlist.segments[index].url.clone();
        let seg_dur_ms = self.playlist.segments[index].duration_ms;
        let t0 = Instant::now();
        let res = fetch_bytes_with_retry(self.pool.client(), &url, &self.cancel).await;
        let elapsed = t0.elapsed();
        super::diagnostics::diagnostic!({"event": "hls_segment", "elapsed_ms": elapsed.as_millis() as u64,
            "ok": res.is_ok(), "bytes": res.as_ref().map(|bytes| bytes.len()).unwrap_or(0),
            "segment_duration_ms": seg_dur_ms});

        let mut store = self.store.lock().expect("hls store");
        store.in_flight[index] = false;

        // If cancelled or superseded by a seek before completion, ignore stale error.
        if self.cancel.load(Ordering::Acquire) {
            self.ready_cv.notify_all();
            return;
        }

        match res {
            Ok(bytes) => {
                let len = bytes.len();
                let secs = elapsed.as_secs_f64().max(0.005);
                let sample_bps = len as f64 / secs;
                store.throughput_bps = if store.throughput_bps <= 0.0 {
                    sample_bps
                } else {
                    store.throughput_bps * 0.7 + sample_bps * 0.3
                };

                if seg_dur_ms > 0 {
                    let bitrate_bps = (len as f64) / (seg_dur_ms as f64 / 1000.0);
                    let ratio = store.throughput_bps / bitrate_bps.max(1.0);
                    if ratio >= 3.0 {
                        store.buffer_target_ms = MIN_BUFFER_AHEAD_MS;
                        store.concurrency = 2;
                    } else if ratio >= 1.5 {
                        store.buffer_target_ms = MID_BUFFER_AHEAD_MS;
                        store.concurrency = 3;
                    } else {
                        store.buffer_target_ms = MAX_BUFFER_AHEAD_MS;
                        store.concurrency = 4;
                    }
                }

                // Keep cached segment even after a seek in case user seeks back.
                let _ = spawned_gen;
                store.data[index] = Some(bytes);
                store.errors[index] = None;
                tracing::debug!(
                    segment = index,
                    bytes = len,
                    ms = elapsed.as_millis(),
                    target_ms = store.buffer_target_ms,
                    "hls segment cached"
                );
            }
            Err(err) => {
                if self.generation.load(Ordering::Acquire) == spawned_gen {
                    store.errors[index] = Some(err);
                }
            }
        }
        self.ready_cv.notify_all();
        self.wake.notify_one();
    }
}

impl Drop for HlsSession {
    fn drop(&mut self) {
        self.cancel();
    }
}

/** Non-seekable ordered `MediaSource` backed by an [`HlsSession`]. */
pub struct HlsStreamReader {
    session: Arc<HlsSession>,
    order: Vec<usize>,
    order_pos: usize,
    seg_offset: usize,
    current: Vec<u8>,
    stream_pos: u64,
}

impl Read for HlsStreamReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.seg_offset >= self.current.len() {
            if self.order_pos >= self.order.len() {
                return Ok(0);
            }
            let seg_idx = self.order[self.order_pos];
            self.current = self.session.wait_for_segment(seg_idx)?;
            self.seg_offset = 0;
            self.order_pos += 1;
            self.session.mark_read(seg_idx);
        }
        let avail = self.current.len() - self.seg_offset;
        let count = avail.min(out.len());
        out[..count].copy_from_slice(&self.current[self.seg_offset..self.seg_offset + count]);
        self.seg_offset += count;
        self.stream_pos += count as u64;
        Ok(count)
    }
}

impl Seek for HlsStreamReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        match position {
            SeekFrom::Current(0) => Ok(self.stream_pos),
            SeekFrom::Start(pos) if pos == self.stream_pos => Ok(self.stream_pos),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "HlsStreamReader is streaming-only; seek via HlsSession",
            )),
        }
    }
}

impl symphonia::core::io::MediaSource for HlsStreamReader {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

async fn fetch_text_with_retry(client: &reqwest::Client, url: &str) -> Result<String, AppError> {
    let mut last_err = String::new();
    for attempt in 0..MAX_RETRIES {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(150 * (1 << (attempt - 1)))).await;
        }
        match client.get(url).send().await {
            Ok(resp) if resp.status().is_success() => {
                return resp
                    .text()
                    .await
                    .map_err(|e| AppError::Audio(format!("hls manifest body: {e}")));
            }
            Ok(resp) => {
                let status = resp.status();
                last_err = format!("hls manifest HTTP {status}");
                if status.is_client_error() && status != StatusCode::TOO_MANY_REQUESTS {
                    break;
                }
            }
            Err(err) => last_err = format!("hls manifest: {err}"),
        }
    }
    Err(AppError::Audio(last_err))
}

async fn fetch_bytes_with_retry(
    client: &reqwest::Client,
    url: &str,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    let mut last_err = String::new();
    for attempt in 0..MAX_RETRIES {
        if cancel.load(Ordering::Acquire) {
            return Err("cancelled".to_string());
        }
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(150 * (1 << (attempt - 1)))).await;
        }
        match client.get(url).send().await {
            Ok(resp) if resp.status().is_success() => {
                return resp
                    .bytes()
                    .await
                    .map(|b| b.to_vec())
                    .map_err(|e| format!("hls segment body: {e}"));
            }
            Ok(resp) => {
                let status = resp.status();
                last_err = format!("hls segment HTTP {status}");
                if status.is_client_error() && status != StatusCode::TOO_MANY_REQUESTS {
                    break;
                }
            }
            Err(err) => last_err = format!("hls segment: {err}"),
        }
    }
    Err(last_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mp3_vod_playlist() {
        let m = "#EXTM3U\n#EXTINF:10,\n../one.mp3?token=a\n#EXTINF:2.5,\nhttps://cf-hls-media.sndcdn.com/two.mp3\n#EXT-X-ENDLIST\n";
        let p = Playlist::parse(
            "https://cf-hls-media.sndcdn.com/tracks/playlist.m3u8?x=1",
            m,
        )
        .unwrap();
        assert_eq!(p.segments.len(), 2);
        assert_eq!(
            p.segments[0].url,
            "https://cf-hls-media.sndcdn.com/one.mp3?token=a"
        );
        assert_eq!(p.segments[0].duration_ms, 10_000);
        assert_eq!(p.segments[1].url, "https://cf-hls-media.sndcdn.com/two.mp3");
        assert_eq!(p.segments[1].start_ms, 10_000);
        assert_eq!(p.total_duration_ms, 12_500);
    }

    #[test]
    fn prepends_fmp4_init_segment_and_locates_seek_times() {
        let m = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:10.0,\nseg1.m4s\n#EXTINF:9.9,\nseg2.m4s\n#EXT-X-ENDLIST\n";
        let p = Playlist::parse(
            "https://playback.media-streaming.soundcloud.cloud/aac_96k/x.m3u8",
            m,
        )
        .unwrap();
        assert!(p.has_init);
        assert_eq!(p.segments.len(), 3);
        assert!(p.segments[0].url.ends_with("init.mp4"));
        assert!(p.segments[1].url.ends_with("seg1.m4s"));
        assert!(p.segments[2].url.ends_with("seg2.m4s"));
        assert_eq!(p.locate_time(0), (1, 0));
        assert_eq!(p.locate_time(4_500), (1, 4_500));
        assert_eq!(p.locate_time(12_000), (2, 2_000));
    }

    #[test]
    fn rejects_encrypted_and_master_playlists() {
        let base = "https://cf-hls-media.sndcdn.com/a.m3u8";
        assert!(Playlist::parse(
            base,
            "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:1,\na.mp3\n#EXT-X-ENDLIST"
        )
        .is_err());
        assert!(Playlist::parse(
            base,
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nchild.m3u8\n#EXT-X-ENDLIST"
        )
        .is_err());
        assert!(Playlist::parse(base, "#EXTM3U\n#EXTINF:1,\na.mp3\n").is_err());
    }

    #[test]
    fn inspects_encryption_and_allows_method_none_with_attributes() {
        let base = "https://playback.media-streaming.soundcloud.cloud/aac_160k/x.m3u8";
        let none_playlist = "#EXTM3U\n#EXT-X-KEY:METHOD=NONE,URI=\"\"\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:4.0,\nseg1.m4s\n#EXT-X-ENDLIST\n";
        let parsed = Playlist::parse(base, none_playlist).unwrap();
        assert!(!parsed.encryption.encrypted);
        assert!(!parsed.encryption.drm_protected);
        assert_eq!(parsed.encryption.summary(), "METHOD=NONE");

        let drm_manifest = "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n#EXTINF:4.0,\nseg1.m4s\n#EXT-X-ENDLIST\n";
        let enc = Playlist::inspect_encryption(drm_manifest);
        assert!(enc.encrypted);
        assert!(enc.drm_protected);
        assert!(enc.summary().contains("SAMPLE-AES"));
        assert!(Playlist::parse(base, drm_manifest).is_err());
    }
}
