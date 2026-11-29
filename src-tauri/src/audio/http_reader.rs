//! A blocking HTTP range reader backed by the shared [`HttpPool`].
//!
//! Uses persistent connection pooling + keep-alive with bounded retries so
//! progressive audio files stream and seek without per-track TLS handshakes.

use std::io::{self, Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

use reqwest::header::RANGE;
use reqwest::StatusCode;

use crate::error::AppError;
use crate::http_pool::HttpPool;

const CHUNK: u64 = 512 * 1024;
const MAX_RETRIES: usize = 3;

pub struct HttpRangeReader {
    pool: HttpPool,
    url: String,
    total: u64,
    pos: u64,
    buf: Vec<u8>,
    buf_start: u64,
    seek_margin: u64,
}

impl HttpRangeReader {
    pub fn new(url: String, pool: HttpPool) -> Result<Self, AppError> {
        Self::new_with_margin(url, pool, 0)
    }

    /// `seek_margin` extra bytes are requested before a forward seek target so the
    /// demuxer can resynchronise on a frame boundary instead of starting mid-frame.
    pub fn new_with_margin(
        url: String,
        pool: HttpPool,
        seek_margin: u64,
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
        })
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    fn refill(&mut self) -> io::Result<()> {
        if self.total > 0 && self.pos >= self.total {
            self.buf.clear();
            return Ok(());
        }

        let start = self.pos;
        let end = if self.total > 0 {
            (start + CHUNK - 1).min(self.total - 1)
        } else {
            start + CHUNK - 1
        };

        let client = self.pool.client_for_url(&self.url).clone();
        let url = self.url.clone();
        let started = Instant::now();
        let result = self
            .pool
            .runtime()
            .block_on(async move { fetch_range(&client, &url, start, end).await });
        super::diagnostics::diagnostic!({"event": "http_range", "elapsed_ms": started.elapsed().as_millis() as u64,
            "ok": result.is_ok(), "bytes": result.as_ref().map(|(_, bytes)| bytes.len()).unwrap_or(0)});
        let (status, chunk) = result?;

        self.buf_start = if status == StatusCode::OK { 0 } else { start };
        self.buf = chunk;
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
        // Only pull the start of a forward seek back by the margin; sequential and
        // relative seeks must keep their exact position.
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
                if status == StatusCode::PARTIAL_CONTENT || status.is_success() {
                    let bytes = resp
                        .bytes()
                        .await
                        .map_err(|err| io::Error::other(err.without_url()))?;
                    return Ok((status, bytes.to_vec()));
                }
                last_err = format!("range request failed with status {status}");
                if status.is_client_error() && status != StatusCode::TOO_MANY_REQUESTS {
                    break;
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
