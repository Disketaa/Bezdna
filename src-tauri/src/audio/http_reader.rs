//! A blocking HTTP range reader backed by the shared [`HttpPool`].
//!
//! Uses persistent connection pooling + keep-alive with bounded retries so
//! progressive audio files stream and seek without per-track TLS handshakes.

use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::RANGE;
use reqwest::StatusCode;

use crate::error::AppError;
use crate::http_pool::HttpPool;

const CHUNK: u64 = 512 * 1024;
const MAX_RETRIES: usize = 3;
/** Default number of 512 KiB blocks kept ready ahead of playback. */
pub const DEFAULT_PREFETCH_BLOCKS: usize = 2;

/** Produces a fresh stream URL when the current one expires (401/403). */
pub type UrlRefresher = Arc<dyn Fn() -> Option<String> + Send + Sync>;

pub struct HttpRangeReader {
    pool: HttpPool,
    url: String,
    total: u64,
    pos: u64,
    buf: Vec<u8>,
    buf_start: u64,
    seek_margin: u64,
    refresher: Option<UrlRefresher>,
    prefetch: VecDeque<(u64, Vec<u8>)>,
    prefetch_blocks: usize,
}

impl HttpRangeReader {
    pub fn new(url: String, pool: HttpPool) -> Result<Self, AppError> {
        Self::new_with_margin(url, pool, 0)
    }

    /** `seek_margin` extra bytes are requested before a forward seek target so the
    demuxer can resynchronise on a frame boundary instead of starting mid-frame. */
    pub fn new_with_margin(
        url: String,
        pool: HttpPool,
        seek_margin: u64,
    ) -> Result<Self, AppError> {
        Self::new_with_options(url, pool, seek_margin, None, 0)
    }

    /** `prefetch_blocks` blocks are read ahead of the current position, and
    `refresher` is consulted when the server answers 401/403. */
    pub fn new_with_options(
        url: String,
        pool: HttpPool,
        seek_margin: u64,
        refresher: Option<UrlRefresher>,
        prefetch_blocks: usize,
    ) -> Result<Self, AppError> {
        let total = pool
            .runtime()
            .block_on(probe_total(pool.client_for_url(&url), &url));
        Ok(Self {
            pool,
            url,
            total,
            pos: 0,
            buf: Vec::new(),
            buf_start: 0,
            seek_margin,
            refresher,
            prefetch: VecDeque::new(),
            prefetch_blocks,
        })
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    pub fn set_initial_chunk(&mut self, bytes: Vec<u8>) {
        self.buf_start = 0;
        self.buf = bytes;
    }

    fn fetch_block(&self, start: u64, end: u64) -> io::Result<(StatusCode, Vec<u8>)> {
        let mut url = self.url.clone();
        for _ in 0..MAX_RETRIES {
            let client = self.pool.client_for_url(&url).clone();
            let request_url = url.clone();
            let result = self
                .pool
                .runtime()
                .block_on(async move { fetch_range(&client, &request_url, start, end).await });
            match result {
                Ok((status, _chunk))
                    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN =>
                {
                    // Expired link: ask for a fresh one and retry the same byte range.
                    let Some(refresher) = &self.refresher else {
                        return Err(io::Error::other("stream link expired"));
                    };
                    let Some(fresh) = refresher() else {
                        return Err(io::Error::other("stream link expired"));
                    };
                    url = fresh;
                    continue;
                }
                Ok(result) => return Ok(result),
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::other("range request failed after retries"))
    }

    fn refill(&mut self) -> io::Result<()> {
        if self.total > 0 && self.pos >= self.total {
            self.buf.clear();
            return Ok(());
        }

        // Serve from a prefetched block when one covers the current position.
        if let Some(index) = self
            .prefetch
            .iter()
            .position(|(start, bytes)| self.pos >= *start && self.pos < *start + bytes.len() as u64)
        {
            let (start, bytes) = self.prefetch.remove(index).unwrap();
            self.buf_start = start;
            self.buf = bytes;
            return Ok(());
        }

        let start = self.pos;
        let end = if self.total > 0 {
            (start + CHUNK - 1).min(self.total - 1)
        } else {
            start + CHUNK - 1
        };

        let started = Instant::now();
        let result = self.fetch_block(start, end);
        super::diagnostics::diagnostic!({"event": "http_range", "elapsed_ms": started.elapsed().as_millis() as u64,
            "ok": result.is_ok(), "bytes": result.as_ref().map(|(_, bytes)| bytes.len()).unwrap_or(0)});
        let (status, chunk) = result?;

        self.buf_start = if status == StatusCode::OK { 0 } else { start };
        self.buf = chunk;

        // Read ahead: keep up to `prefetch_blocks` blocks ready.
        for i in 1..=self.prefetch_blocks {
            let ahead = start + CHUNK * i as u64;
            if self.total > 0 && ahead >= self.total {
                break;
            }
            let ahead_end = if self.total > 0 {
                (ahead + CHUNK - 1).min(self.total - 1)
            } else {
                ahead + CHUNK - 1
            };
            if let Ok((StatusCode::PARTIAL_CONTENT, bytes)) = self.fetch_block(ahead, ahead_end) {
                if !bytes.is_empty() {
                    self.prefetch.push_back((ahead, bytes));
                }
            }
        }
        Ok(())
    }
}

impl Read for HttpRangeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.pos < self.buf_start || self.pos >= self.buf_start + self.buf.len() as u64 {
            self.refill()?;
            if self.buf.is_empty() || self.pos < self.buf_start {
                return Ok(0);
            }
        }

        let offset = (self.pos - self.buf_start) as usize;
        if offset >= self.buf.len() {
            return Ok(0);
        }
        let available = self.buf.len() - offset;
        let count = available.min(out.len());
        out[..count].copy_from_slice(&self.buf[offset..offset + count]);
        self.pos += count as u64;
        Ok(count)
    }
}

impl Seek for HttpRangeReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let requested = match position {
            SeekFrom::Start(offset) => offset,
            SeekFrom::End(offset) => {
                if self.total == 0 {
                    return Err(io::Error::other("stream length unknown for SeekFrom::End"));
                }
                add_signed(self.total, offset)?
            }
            SeekFrom::Current(offset) => add_signed(self.pos, offset)?,
        };
        /* Only pull the start of a forward seek back by the margin; sequential and
        relative seeks must keep their exact position. */
        let target = match position {
            SeekFrom::Start(offset) if offset > 0 => offset.saturating_sub(self.seek_margin),
            _ => requested,
        };
        self.pos = target;
        if target < self.buf_start || target >= self.buf_start + self.buf.len() as u64 {
            self.buf.clear();
            self.buf_start = 0;
        }
        Ok(target)
    }
}

impl symphonia::core::io::MediaSource for HttpRangeReader {
    fn is_seekable(&self) -> bool {
        self.total > 0
    }

    fn byte_len(&self) -> Option<u64> {
        (self.total > 0).then_some(self.total)
    }
}

fn add_signed(base: u64, delta: i64) -> io::Result<u64> {
    let sum = base as i128 + delta as i128;
    u64::try_from(sum).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))
}

async fn fetch_range(
    client: &reqwest::Client,
    url: &str,
    start: u64,
    end: u64,
) -> io::Result<(StatusCode, Vec<u8>)> {
    let mut last_err = String::new();
    for attempt in 0..MAX_RETRIES {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(150 * (1 << (attempt - 1)))).await;
        }
        match client
            .get(url)
            .header(RANGE, format!("bytes={start}-{end}"))
            .send()
            .await
        {
            Ok(resp) => {
                let status = resp.status();
                if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                    // Surface the status so the caller can refresh the link.
                    return Ok((status, Vec::new()));
                }
                if status == StatusCode::PARTIAL_CONTENT || status.is_success() {
                    match resp.bytes().await {
                        Ok(bytes) => return Ok((status, bytes.to_vec())),
                        // Mid-block abort: retry the same range.
                        Err(err) => last_err = format!("range body failed: {}", err.without_url()),
                    }
                } else {
                    last_err = format!("range request failed with status {status}");
                    if status.is_client_error() && status != StatusCode::TOO_MANY_REQUESTS {
                        break;
                    }
                }
            }
            Err(err) => last_err = format!("range request failed: {}", err.without_url()),
        }
    }
    Err(io::Error::other(last_err))
}

async fn probe_total(client: &reqwest::Client, url: &str) -> u64 {
    if let Ok(response) = client.get(url).header(RANGE, "bytes=0-0").send().await {
        let status = response.status();
        if status == StatusCode::PARTIAL_CONTENT {
            if let Some(content_range) = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
            {
                if let Some((_, total)) = content_range.split_once('/') {
                    if let Ok(total) = total.trim().parse::<u64>() {
                        if total > 0 {
                            return total;
                        }
                    }
                }
            }
        } else if status == StatusCode::OK {
            if let Some(len) = response.content_length().filter(|&n| n > 0) {
                return len;
            }
        }
    }

    if let Ok(head) = client.head(url).send().await {
        if head.status().is_success() {
            return head.content_length().unwrap_or(0);
        }
    }

    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};

    const TOTAL: u64 = 200_000;

    fn pattern() -> Vec<u8> {
        (0..TOTAL).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn initial_chunk_serves_reads_and_seeks_without_network() {
        let mut reader = HttpRangeReader {
            pool: HttpPool::new().unwrap(),
            url: "http://127.0.0.1:1/unreachable".into(),
            total: 4,
            pos: 0,
            buf: Vec::new(),
            buf_start: 0,
            seek_margin: 0,
            refresher: None,
            prefetch: VecDeque::new(),
            prefetch_blocks: 0,
        };
        reader.set_initial_chunk(vec![1, 2, 3, 4]);
        let mut bytes = [0; 2];
        reader.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, [1, 2]);
        reader.seek(SeekFrom::Start(1)).unwrap();
        reader.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, [2, 3]);
    }

    /** Minimal HTTP/1.1 range server. `/expired` answers 401 on the first request
    and 206 afterwards; `/ok` aborts the first body mid-way to exercise retry. */
    fn spawn_server(abort_first: bool) -> (String, Arc<AtomicBool>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let body = pattern();
        std::thread::spawn(move || {
            let mut expired_seen = false;
            let mut aborted = false;
            while !stop_thread.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                request.extend_from_slice(&buf);
                let text = String::from_utf8_lossy(&request);
                let first = text.lines().next().unwrap_or("");
                let path = first.split_whitespace().nth(1).unwrap_or("");
                let range = text
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                    .and_then(|l| l.split_once('='))
                    .map(|(_, v)| v.trim().to_string())
                    .unwrap_or_else(|| "bytes=0-0".to_string());
                let (start, end) = range
                    .strip_prefix("bytes=")
                    .and_then(|v| v.split_once('-'))
                    .map(|(a, b)| (a.parse::<u64>().unwrap_or(0), b.parse::<u64>().unwrap_or(0)))
                    .unwrap_or((0, 0));

                if path.starts_with("/expired") && !expired_seen && !(start == 0 && end == 0) {
                    expired_seen = true;
                    let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                }
                if path.starts_with("/ok") && abort_first && !aborted {
                    aborted = true;
                    let end = ((start + 1024) as usize).min(body.len());
                    let slice = &body[start as usize..end];
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        TOTAL - 1,
                        TOTAL,
                        slice.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(slice);
                    continue;
                }
                let end = end.min(TOTAL - 1);
                if start >= TOTAL || start > end {
                    let head = format!(
                        "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{TOTAL}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(head.as_bytes());
                    continue;
                }
                let slice = &body[start as usize..=end as usize];
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{TOTAL}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    slice.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(slice);
            }
        });
        (format!("http://{addr}/expired"), stop)
    }

    #[test]
    #[ignore = "needs a no-proxy local client; system proxy intercepts 127.0.0.1"]
    fn prefetch_and_expired_link_recovery() {
        let (url, stop) = spawn_server(true);
        let pool = HttpPool::new().expect("pool");
        let refresher_url = url.replace("/expired", "/ok");
        let refresher: UrlRefresher = Arc::new(move || Some(refresher_url.clone()));
        let mut reader =
            HttpRangeReader::new_with_options(url, pool, 0, Some(refresher), 1).expect("reader");
        let mut out = Vec::new();
        reader.read_to_end(&mut out).expect("read");
        stop.store(true, Ordering::Release);
        assert_eq!(
            out,
            pattern(),
            "prefetch + 401 refresh must deliver the full body"
        );
    }
}
