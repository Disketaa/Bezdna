//! Music sources: search and stream resolution.
//!
//! A source resolves a [`Track`] (identified by a source-prefixed id such as
//! `sc:<trackId>`) into a playable [`StreamInfo`]. The primary source is
//! [`soundcloud`] (anonymous, no account); [`youtube`] remains available as an
//! optional secondary source backed by yt-dlp.

pub mod pot;
pub mod soundcloud;
pub mod youtube;

use crate::error::AppError;

/// Which source the app uses as primary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    #[default]
    SoundCloud,
    Youtube,
}

/// A playable track returned by a source.
///
/// `id` is prefixed with the source key (e.g. `sc:12345` or `yt:dQw4w9WgXcQ`)
/// so that additional sources can coexist without colliding.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
}

/// A resolved, directly playable stream.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StreamInfo {
    pub url: String,
    /// Unix epoch seconds when the URL expires; `0` when unknown.
    pub expires_at: u64,
    pub mime: String,
}

/// A searchable, resolvable music source.
#[async_trait::async_trait]
pub trait MusicSource: Send + Sync {
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<Track>, AppError>;
    async fn resolve(&self, track_id: &str) -> Result<StreamInfo, AppError>;
}
