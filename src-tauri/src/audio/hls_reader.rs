//! A blocking HLS reader that presents an unencrypted SoundCloud VOD playlist
//! (MP3 or fragmented MP4) as a single continuous, seekable byte stream.
//!
//! It implements [`Read`] + [`Seek`] + [`MediaSource`] so it can back rodio's
//! Symphonia-based decoder exactly like [`HttpRangeReader`], letting the audio
//! engine stay unchanged. Segments are fetched on demand with a small look-ahead
//! and concatenated in playlist order; seeking recomputes the target segment.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use reqwest::blocking::Client;
use reqwest::StatusCode;

use crate::error::AppError;

/// A parsed, unencrypted VOD playlist: an ordered list of segment URLs.
struct Playlist {
    segments: Vec<String>,
}

impl Playlist {
    fn parse(base: &str, raw: &str) -> Result<Self, AppError> {
        let mut lines = raw.trim_start_matches('\u{feff}').lines().map(str::trim);
        if lines.next() != Some("#EXTM3U") {
            return Err(AppError::Audio("invalid HLS manifest".into()));
        }
        let base =
            url::Url::parse(base).map_err(|_| AppError::Audio("invalid HLS base url".into()))?;
        let mut segments = Vec::new();
        let mut ended = false;
        let mut has_init = false;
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
                if key != "METHOD=NONE" {
                    return Err(AppError::Audio("encrypted HLS unsupported".into()));
                }
            } else if let Some(map) = line.strip_prefix("#EXT-X-MAP:") {
                // fMP4 initialization segment: prepend once, before media.
                if has_init || !segments.is_empty() || map.contains("BYTERANGE") {
                    return Err(AppError::Audio("unsupported HLS init layout".into()));
                }
                let uri = map
                    .strip_prefix("URI=\"")
                    .and_then(|v| v.strip_suffix('"'))
                    .ok_or_else(|| AppError::Audio("invalid HLS init url".into()))?;
                let url = base
                    .join(uri)
                    .map_err(|_| AppError::Audio("invalid HLS init url".into()))?;
                segments.push(url.to_string());
                has_init = true;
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
                segments.push(url.to_string());
            }
        }
        if !ended || segments.is_empty() {
            return Err(AppError::Audio("incomplete HLS playlist".into()));
        }
        Ok(Self { segments })
    }
}

pub struct HlsReader {
    client: Client,
    segments: Vec<String>,
    /// Byte length of each segment, filled lazily as segments are fetched.
    sizes: Vec<Option<u64>>,
    /// Cumulative start offset of each segment (valid once sizes known up to it).
    starts: Vec<u64>,
    total: Option<u64>,
    pos: u64,
    /// Buffer for the current segment: (segment_index, bytes).
    buf: Vec<u8>,
    buf_seg: Option<usize>,
    bytes_read: Arc<AtomicU64>,
}

impl HlsReader {
    pub fn new(
        url: String,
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

        let manifest = client
            .get(&url)
            .send()
            .map_err(to_io)?
            .text()
            .map_err(to_io)?;
        let playlist = Playlist::parse(&url, &manifest)?;
        let count = playlist.segments.len();

        // Probe each segment's length up front (cheap `bytes=0-0` range) so the
        // total byte length is known before decoding. Symphonia's fMP4 demuxer
        // needs `byte_len()` to seek between `moof`/`mdat` boxes. Keep unknown
        // sizes as `None` (never `Some(0)`) so `ensure_pos` never skips segment 0.
        let mut sizes = Vec::with_capacity(count);
        let mut starts = Vec::with_capacity(count);
        let mut acc = 0u64;
        let mut all_known = true;
        for seg in &playlist.segments {
            starts.push(acc);
            let size = probe_size(&client, seg);
            if let Some(s) = size {
                acc += s;
            } else {
                all_known = false;
            }
            sizes.push(size);
        }

        Ok(Self {
            client,
            segments: playlist.segments,
            sizes,
            starts,
            total: all_known.then_some(acc),
            pos: 0,
            buf: Vec::new(),
            buf_seg: None,
            bytes_read,
        })
    }

    pub fn total(&self) -> u64 {
        self.total.unwrap_or(0)
    }

    fn fetch_segment(&mut self, index: usize) -> io::Result<()> {
        if self.buf_seg == Some(index) {
            return Ok(());
        }
        let response = self
            .client
            .get(&self.segments[index])
            .send()
            .map_err(to_io)?;
        let status = response.status();
        if status != StatusCode::OK && !status.is_success() {
            return Err(io::Error::other(format!(
                "hls segment {index} failed with status {status}"
            )));
        }
        let bytes = response.bytes().map_err(to_io)?;
        self.sizes[index] = Some(bytes.len() as u64);
        self.recompute_offsets();
        self.buf = bytes.to_vec();
        self.buf_seg = Some(index);
        Ok(())
    }

    /// Recompute cumulative segment start offsets and total from known sizes.
    fn recompute_offsets(&mut self) {
        let mut acc = 0u64;
        let mut all_known = true;
        for i in 0..self.segments.len() {
            self.starts[i] = acc;
            if let Some(size) = self.sizes[i] {
                acc += size;
            } else {
                all_known = false;
            }
        }
        self.total = all_known.then_some(acc);
    }

    /// Ensure the buffer holds the segment containing `pos`.
    fn ensure_pos(&mut self) -> io::Result<()> {
        // Find the segment whose [start, start+size) contains pos.
        // Sizes are only known for fetched segments; fetch sequentially until
        // we reach or pass pos.
        let mut index = 0;
        loop {
            if index >= self.segments.len() {
                return Ok(());
            }
            let start = self.starts[index];
            let size = self.sizes[index];
            match size {
                Some(s) if self.pos < start + s => {
                    return self.fetch_segment(index);
                }
                Some(_) => {
                    index += 1;
                }
                None => {
                    // Unknown size: fetch it to learn the boundary.
                    self.fetch_segment(index)?;
                    if self.pos < self.starts[index] + self.sizes[index].unwrap_or(0) {
                        return Ok(());
                    }
                    index += 1;
                }
            }
        }
    }
}

impl Read for HlsReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        self.ensure_pos()?;
        let Some(seg) = self.buf_seg else {
            return Ok(0);
        };
        let seg_start = self.starts[seg];
        if self.pos < seg_start || self.pos >= seg_start + self.buf.len() as u64 {
            return Ok(0);
        }
        let offset = (self.pos - seg_start) as usize;
        let available = self.buf.len() - offset;
        let count = available.min(out.len());
        out[..count].copy_from_slice(&self.buf[offset..offset + count]);
        self.pos += count as u64;
        self.bytes_read.fetch_add(count as u64, Ordering::Relaxed);
        Ok(count)
    }
}

impl Seek for HlsReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => offset,
            SeekFrom::End(offset) => {
                let total = self
                    .total
                    .ok_or_else(|| io::Error::other("HLS stream length unknown for SeekFrom::End"))?;
                add_signed(total, offset)?
            }
            SeekFrom::Current(offset) => add_signed(self.pos, offset)?,
        };
        self.pos = target;
        self.buf.clear();
        self.buf_seg = None;
        Ok(target)
    }
}

impl symphonia::core::io::MediaSource for HlsReader {
    fn is_seekable(&self) -> bool {
        self.total.is_some()
    }
    fn byte_len(&self) -> Option<u64> {
        self.total
    }
}

fn add_signed(base: u64, delta: i64) -> io::Result<u64> {
    let sum = base as i128 + delta as i128;
    u64::try_from(sum).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))
}

fn to_io(err: reqwest::Error) -> io::Error {
    io::Error::other(err)
}

/// Cheap `bytes=0-0` range request (with HEAD fallback) to learn a segment's total size.
fn probe_size(client: &Client, url: &str) -> Option<u64> {
    if let Ok(response) = client
        .get(url)
        .header(reqwest::header::RANGE, "bytes=0-0")
        .send()
    {
        let status = response.status();
        if status == StatusCode::PARTIAL_CONTENT {
            if let Some(cr) = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
            {
                if let Some((_, total)) = cr.split_once('/') {
                    if let Ok(total) = total.trim().parse::<u64>() {
                        if total > 0 {
                            return Some(total);
                        }
                    }
                }
            }
        } else if status == StatusCode::OK {
            if let Some(len) = response.content_length().filter(|&n| n > 0) {
                return Some(len);
            }
        }
    }

    let head = client.head(url).send().ok()?;
    if head.status().is_success() {
        return head.content_length().filter(|&n| n > 0);
    }
    None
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
            p.segments[0],
            "https://cf-hls-media.sndcdn.com/one.mp3?token=a"
        );
        assert_eq!(p.segments[1], "https://cf-hls-media.sndcdn.com/two.mp3");
    }

    #[test]
    fn prepends_fmp4_init_segment() {
        let m = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:10.0,\nseg1.m4s\n#EXTINF:9.9,\nseg2.m4s\n#EXT-X-ENDLIST\n";
        let p = Playlist::parse(
            "https://playback.media-streaming.soundcloud.cloud/aac_96k/x.m3u8",
            m,
        )
        .unwrap();
        assert_eq!(p.segments.len(), 3);
        assert!(p.segments[0].ends_with("init.mp4"));
        assert!(p.segments[1].ends_with("seg1.m4s"));
        assert!(p.segments[2].ends_with("seg2.m4s"));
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
}
