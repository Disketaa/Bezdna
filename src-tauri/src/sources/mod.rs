//! Music sources: search and stream resolution.
//!
//! A source resolves a [`Track`] (identified by a source-prefixed id such as
//! `sc:<trackId>`) into a playable [`StreamInfo`]. The primary source is
//! [`soundcloud`] (anonymous, no account).

pub mod soundcloud;

use crate::error::AppError;

/// Classification of why a track cannot be streamed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamFailureKind {
    UnsupportedFormat,
    PreviewOnly,
    DrmProtected,
    PrivateTrack,
    RegionRestricted,
    ThirdPartyPlaybackDisabled,
    NetworkFailure,
}

impl StreamFailureKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::UnsupportedFormat => "unsupported format",
            Self::PreviewOnly => "preview only",
            Self::DrmProtected => "DRM protected",
            Self::PrivateTrack => "private track",
            Self::RegionRestricted => "region restricted",
            Self::ThirdPartyPlaybackDisabled => "third-party playback disabled",
            Self::NetworkFailure => "network failure",
        }
    }

    pub fn short_badge(self) -> &'static str {
        match self {
            Self::UnsupportedFormat => "Unsupported",
            Self::PreviewOnly => "Preview only",
            Self::DrmProtected => "DRM protected",
            Self::PrivateTrack => "Private",
            Self::RegionRestricted => "Region blocked",
            Self::ThirdPartyPlaybackDisabled => "Playback disabled",
            Self::NetworkFailure => "Unavailable",
        }
    }

    pub fn is_transient(self) -> bool {
        matches!(self, Self::NetworkFailure)
    }
}

fn default_playable() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

/// A playable (or annotated unavailable) track returned by a source.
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permalink_url: Option<String>,
    #[serde(default = "default_playable", skip_serializing_if = "is_true")]
    pub playable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_kind: Option<StreamFailureKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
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

    /// Discover tracks related to an existing catalog track. Used as a
    /// progressive-fallback stage when external recording recommendations
    /// cannot be matched. Default: unsupported (empty).
    async fn related_tracks(
        &self,
        _track_id: &str,
        _limit: usize,
    ) -> Result<Vec<Track>, AppError> {
        Ok(Vec::new())
    }

    /// Browse a playback-catalog artist's tracks (artist-level discovery).
    /// Default: unsupported (empty).
    async fn artist_catalog(
        &self,
        _artist_query: &str,
        _limit: usize,
    ) -> Result<Vec<Track>, AppError> {
        Ok(Vec::new())
    }

    /// Discover tracks by genre/tag within the playback catalog.
    /// Default: unsupported (empty).
    async fn tag_catalog(&self, _tag: &str, _limit: usize) -> Result<Vec<Track>, AppError> {
        Ok(Vec::new())
    }
}
