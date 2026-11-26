//! YouTube source backed by the yt-dlp sidecar.
//!
//! `search` uses `ytsearch` with `--flat-playlist` (fast, metadata only).
//! `resolve` asks yt-dlp for the `bestaudio` stream in an m4a container and
//! extracts the direct URL, its `expire` timestamp and the MIME type.

use std::path::PathBuf;

use serde::Deserialize;

use super::pot::PotProvider;
use super::{MusicSource, StreamInfo, Track};
use crate::error::AppError;

const ID_PREFIX: &str = "yt:";

pub struct YoutubeSource {
    yt_dlp_path: PathBuf,
    proxy: Option<String>,
    cookies_from_browser: Option<String>,
    cookies_file: Option<String>,
    pot: Option<PotProvider>,
}

impl YoutubeSource {
    pub fn new(
        yt_dlp_path: PathBuf,
        proxy: Option<String>,
        cookies_from_browser: Option<String>,
        cookies_file: Option<String>,
        pot: Option<PotProvider>,
    ) -> Self {
        Self {
            yt_dlp_path,
            proxy,
            cookies_from_browser,
            cookies_file,
            pot,
        }
    }

    async fn run_yt_dlp(&self, args: &[&str]) -> Result<String, AppError> {
        let mut command = tokio::process::Command::new(&self.yt_dlp_path);
        command.args(args);
        command.arg("--remote-components").arg("ejs:github");
        command.arg("--js-runtimes").arg("deno");
        command.arg("--verbose");
        command.arg("--encoding").arg("utf-8");
        if let Some(proxy) = &self.proxy {
            command.arg("--proxy").arg(proxy);
        }
        if let Some(browser) = &self.cookies_from_browser {
            command.arg("--cookies-from-browser").arg(browser);
        }
        if let Some(file) = &self.cookies_file {
            command.arg("--cookies").arg(file);
        }

        tracing::debug!(
            binary = %self.yt_dlp_path.display(),
            player_client = "default",
            proxy = self.proxy.is_some(),
            cookies_from_browser = self.cookies_from_browser.as_deref(),
            cookies_file = self.cookies_file.is_some(),
            pot_ready = self.pot.as_ref().is_some_and(PotProvider::is_ready),
            args = ?args,
            "running yt-dlp"
        );

        let output = command.output().await.map_err(|err| {
            AppError::Source(format!(
                "failed to spawn yt-dlp ({}): {err}",
                self.yt_dlp_path.display()
            ))
        })?;

        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = redact_secrets(stderr.trim());
        if !stderr.is_empty() {
            tracing::debug!(stderr = %stderr, "yt-dlp stderr");
        }

        if !output.status.success() {
            return Err(AppError::Source(format!(
                "yt-dlp exited with {}: {}",
                output.status, stderr
            )));
        }

        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

#[async_trait::async_trait]
impl MusicSource for YoutubeSource {
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<Track>, AppError> {
        let limit = limit.clamp(1, 50);
        let target = format!("ytsearch{limit}:{query}");
        let stdout = self
            .run_yt_dlp(&[
                "--no-playlist",
                "--flat-playlist",
                "--dump-single-json",
                &target,
            ])
            .await?;
        parse_search(&stdout)
    }

    async fn resolve(&self, track_id: &str) -> Result<StreamInfo, AppError> {
        let id = track_id.strip_prefix(ID_PREFIX).ok_or_else(|| {
            AppError::Source(format!(
                "invalid youtube track id (expected '{ID_PREFIX}<id>'): {track_id}"
            ))
        })?;
        if id.is_empty() {
            return Err(AppError::Source("empty youtube track id".to_string()));
        }

        if let Some(pot) = &self.pot {
            if let Err(err) = pot.ensure_ready().await {
                tracing::warn!(error = %err, "po token provider unavailable");
            }
        }

        let watch_url = format!("https://www.youtube.com/watch?v={id}");
        let stdout = self
            .run_yt_dlp(&[
                "--no-playlist",
                "--extractor-args",
                "youtube:player_client=mweb",
                "-f",
                "bestaudio[ext=m4a]/bestaudio/best",
                "--dump-single-json",
                &watch_url,
            ])
            .await?;
        parse_resolve(&stdout)
    }
}

#[derive(Deserialize)]
struct SearchDoc {
    entries: Option<Vec<SearchEntry>>,
}

#[derive(Deserialize)]
struct SearchEntry {
    id: Option<String>,
    title: Option<String>,
    duration: Option<f64>,
    uploader: Option<String>,
    channel: Option<String>,
    thumbnails: Option<Vec<Thumbnail>>,
}

#[derive(Deserialize)]
struct Thumbnail {
    url: Option<String>,
}

#[derive(Deserialize)]
struct ResolveDoc {
    url: Option<String>,
    ext: Option<String>,
    requested_downloads: Option<Vec<RequestedDownload>>,
}

#[derive(Deserialize)]
struct RequestedDownload {
    url: Option<String>,
}

fn parse_search(stdout: &str) -> Result<Vec<Track>, AppError> {
    let doc: SearchDoc = serde_json::from_str(stdout)?;
    let mut tracks = Vec::new();
    if let Some(entries) = doc.entries {
        for entry in entries {
            let Some(id) = entry.id.filter(|id| !id.is_empty()) else {
                continue;
            };
            let duration_ms = (entry.duration.unwrap_or(0.0) * 1000.0).round() as u64;
            let thumbnail_url = entry
                .thumbnails
                .and_then(|list| list.into_iter().filter_map(|thumb| thumb.url).next_back());
            tracks.push(Track {
                id: format!("{ID_PREFIX}{id}"),
                title: entry.title.unwrap_or_default(),
                artist: entry.uploader.or(entry.channel).unwrap_or_default(),
                duration_ms,
                thumbnail_url,
            });
        }
    }
    Ok(tracks)
}

fn parse_resolve(stdout: &str) -> Result<StreamInfo, AppError> {
    let doc: ResolveDoc = serde_json::from_str(stdout)?;
    let url = doc
        .requested_downloads
        .and_then(|list| list.into_iter().next())
        .and_then(|download| download.url)
        .or(doc.url)
        .ok_or_else(|| AppError::Source("yt-dlp returned no stream url".to_string()))?;
    let expires_at = parse_expire(&url);
    let mime = mime_from_ext(doc.ext.as_deref().unwrap_or("")).to_string();
    Ok(StreamInfo {
        url,
        expires_at,
        mime,
    })
}

fn parse_expire(url: &str) -> u64 {
    let query = url.split_once('?').map(|(_, query)| query).unwrap_or("");
    query
        .split('&')
        .find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key == "expire").then(|| value.parse::<u64>().unwrap_or(0))
        })
        .unwrap_or(0)
}

/// Replaces `user:password@` in URLs with `***@` so credentials never reach
/// logs or error messages.
fn redact_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find("://") {
        out.push_str(&rest[..pos + 3]);
        rest = &rest[pos + 3..];
        let end = rest
            .find(['/', '?', '#', ' ', '\t', '\n', '\r', '"'])
            .unwrap_or(rest.len());
        let authority = &rest[..end];
        match authority.rfind('@') {
            Some(at) => {
                out.push_str("***@");
                out.push_str(&authority[at + 1..]);
            }
            None => out.push_str(authority),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

fn mime_from_ext(ext: &str) -> &'static str {
    match ext {
        "m4a" | "mp4" => "audio/mp4",
        "webm" => "audio/webm",
        "opus" => "audio/opus",
        "ogg" => "audio/ogg",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        _ => "audio/mpeg",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH_JSON: &str = r#"{
        "entries": [
            {"id": "abc123", "title": "Song A", "duration": 210.5, "uploader": "Artist A",
             "thumbnails": [{"url": "https://img/1.jpg"}, {"url": "https://img/2.jpg"}]},
            {"id": "def456", "title": "Song B", "duration": null, "channel": "Channel B"},
            {"id": "", "title": "skip me"}
        ]
    }"#;

    const RESOLVE_JSON: &str = r#"{
        "id": "abc123",
        "ext": "m4a",
        "url": "https://example.com/stream?expire=1700000000&sig=xyz",
        "requested_downloads": [{"url": "https://example.com/stream?expire=1700000000&sig=xyz"}]
    }"#;

    #[test]
    fn search_parses_tracks_and_prefixes_ids() {
        let tracks = parse_search(SEARCH_JSON).expect("valid json");
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].id, "yt:abc123");
        assert_eq!(tracks[0].artist, "Artist A");
        assert_eq!(tracks[0].duration_ms, 210_500);
        assert_eq!(
            tracks[0].thumbnail_url.as_deref(),
            Some("https://img/2.jpg")
        );
        assert_eq!(tracks[1].id, "yt:def456");
        assert_eq!(tracks[1].artist, "Channel B");
        assert_eq!(tracks[1].duration_ms, 0);
        assert_eq!(tracks[1].thumbnail_url, None);
    }

    #[test]
    fn resolve_extracts_url_expire_and_mime() {
        let info = parse_resolve(RESOLVE_JSON).expect("valid json");
        assert_eq!(
            info.url,
            "https://example.com/stream?expire=1700000000&sig=xyz"
        );
        assert_eq!(info.expires_at, 1_700_000_000);
        assert_eq!(info.mime, "audio/mp4");
    }

    #[test]
    fn expire_defaults_to_zero_when_absent() {
        assert_eq!(parse_expire("https://example.com/stream"), 0);
        assert_eq!(parse_expire("https://example.com/s?sig=1"), 0);
    }

    #[test]
    fn mime_falls_back_for_unknown_ext() {
        assert_eq!(mime_from_ext("weird"), "audio/mpeg");
        assert_eq!(mime_from_ext("webm"), "audio/webm");
    }

    #[test]
    fn redacts_credentials_in_urls() {
        let line = "config: ['--proxy', 'http://user:secret@45.142.29.106:8000']";
        let redacted = redact_secrets(line);
        assert!(!redacted.contains("secret"));
        assert!(redacted.contains("***@45.142.29.106:8000"));
    }

    #[test]
    fn keeps_urls_without_credentials() {
        let line = "Downloading https://www.youtube.com/watch?v=abc";
        assert_eq!(redact_secrets(line), line);
    }
}
