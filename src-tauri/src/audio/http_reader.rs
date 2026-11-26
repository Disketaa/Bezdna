//! A blocking HTTP reader that fetches a remote resource through Range
//! requests with a fixed read-ahead buffer.
//!
//! It implements [`Read`] + [`Seek`] so it can back rodio's Symphonia-based
//! `Decoder` (MP4 needs to seek to the `moov` atom). Playback can start as soon
//! as the first chunk is buffered.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use reqwest::blocking::Client;
use reqwest::header::RANGE;
use reqwest::StatusCode;

use crate::error::AppError;

const CHUNK: u64 = 512 * 1024;

pub struct HttpRangeReader {
    client: Client,
    url: String,
    total: u64,
    pos: u64,
    buf: Vec<u8>,
    buf_start: u64,
    bytes_read: Arc<AtomicU64>,
}

impl HttpRangeReader {
    pub fn new(
        url: String,
        bytes_read: Arc<AtomicU64>,
        proxy: Option<String>,
    ) -> Result<Self, AppError> {
        Self::new_at(url, 0, bytes_read, proxy)
    }

    pub fn new_at(
        url: String,
        start: u64,
        bytes_read: Arc<AtomicU64>,
        proxy: Option<String>,
    ) -> Result<Self, AppError> {
        let mut builder = Client::builder();
        if let Some(proxy) = &proxy {
            let proxy = reqwest::Proxy::all(proxy)
                .map_err(|err| AppError::Audio(format!("invalid proxy: {err}")))?;
            builder = builder.proxy(proxy);
        }
        let client = builder
            .build()
            .map_err(|err| AppError::Audio(format!("http client: {err}")))?;
        let total = probe_total(&client, &url);
        Ok(Self {
            client,
            url,
            total,
            pos: start,
            buf: Vec::new(),
            buf_start: 0,
            bytes_read,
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

        let response = self
            .client
            .get(&self.url)
            .header(RANGE, format!("bytes={start}-{end}"))
            .send()
            .map_err(to_io)?;

        let status = response.status();
        if status != StatusCode::PARTIAL_CONTENT && !status.is_success() {
            return Err(io::Error::other(format!(
                "range request failed with status {status}"
            )));
        }

        let chunk = response.bytes().map_err(to_io)?;
        self.buf_start = if status == StatusCode::OK { 0 } else { start };
        self.buf = chunk.to_vec();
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
            if self.buf.is_empty() {
                return Ok(0);
            }
        }

        let offset = (self.pos - self.buf_start) as usize;
        let available = self.buf.len() - offset;
        let count = available.min(out.len());
        out[..count].copy_from_slice(&self.buf[offset..offset + count]);
        self.pos += count as u64;
        self.bytes_read.fetch_add(count as u64, Ordering::Relaxed);
        Ok(count)
    }
}

impl Seek for HttpRangeReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => offset,
            SeekFrom::End(offset) => {
                if self.total == 0 {
                    return Err(io::Error::other("stream length unknown for SeekFrom::End"));
                }
                add_signed(self.total, offset)?
            }
            SeekFrom::Current(offset) => add_signed(self.pos, offset)?,
        };
        self.pos = target;
        self.buf.clear();
        self.buf_start = 0;
        Ok(target)
    }
}

fn add_signed(base: u64, delta: i64) -> io::Result<u64> {
    let sum = base as i128 + delta as i128;
    u64::try_from(sum).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))
}

fn probe_total(client: &Client, url: &str) -> u64 {
    if let Ok(response) = client.get(url).header(RANGE, "bytes=0-0").send() {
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

    if let Ok(head) = client.head(url).send() {
        if head.status().is_success() {
            return head.content_length().unwrap_or(0);
        }
    }

    0
}

fn to_io(err: reqwest::Error) -> io::Error {
    io::Error::other(err)
}

impl symphonia::core::io::MediaSource for HttpRangeReader {
    fn is_seekable(&self) -> bool {
        self.total > 0
    }

    fn byte_len(&self) -> Option<u64> {
        (self.total > 0).then_some(self.total)
    }
}
