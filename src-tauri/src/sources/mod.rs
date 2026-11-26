//! Music sources: search and stream resolution.
//!
//! A source resolves a [`Track`] (identified by a source-prefixed id such as
//! `sc:<trackId>`) into a playable [`StreamInfo`]. The primary source is
//! [`soundcloud`] (anonymous, no account).

pub mod soundcloud;

use crate::error::AppError;

/// A playable track returned by a source.
///
/// `id` is prefixed with the source key (e.g. `sc:12345`)
/// so that additional sources can coexist without colliding.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
}

/// A resolved, directly playable stream.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StreamInfo {
    pub url: String,
    pub mime: String,
}

/// A searchable, resolvable music source.
#[async_trait::async_trait]
pub trait MusicSource: Send + Sync {
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<Track>, AppError>;
    async fn resolve(&self, track_id: &str) -> Result<StreamInfo, AppError>;
    fn invalidate_stream(&self, _track_id: &str) {}
}
