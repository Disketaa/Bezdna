//! Music sources: search and stream resolution.
//!
//! A source resolves a [`Track`] (identified by a source-prefixed id such as
//! `sc:<trackId>`) into a playable [`StreamInfo`]. The primary source is
//! [`soundcloud`] (anonymous, no account).

pub mod router;
pub mod soundcloud;
pub mod yandex;

use crate::error::AppError;

/** Classification of why a track cannot be streamed. */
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

/** A source artist credit, in billing order. */
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ArtistCredit {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/** Entity whose metadata supplied the track's genre. */
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenreSourceLevel {
    Track,
    Album,
    Artist,
}

/// A playable (or annotated unavailable) track returned by a source.
///
/// `id` is prefixed with the source key (e.g. `sc:12345`)
/// so that additional sources can coexist without colliding.
///
/// `genres` / `tags` / `genre_source` / `genre_confidence` / `recording_mbid`
/// carry resolved genre metadata. They are independent of any active radio
/// station genre: a manually selected track is never relabeled with the radio
/// context. When no reliable genre is known, `genres` stays empty and
/// `genre_source` is `unknown`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artist_credits: Vec<ArtistCredit>,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_year: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    /** Source-specific primary artist id, used to resolve the artist avatar. */
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permalink_url: Option<String>,
    #[serde(default = "default_playable", skip_serializing_if = "is_true")]
    pub playable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_kind: Option<StreamFailureKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
    /** Resolved track genres (e.g. `["Breakcore"]`). Empty when unknown. */
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<String>,
    /** Raw uploader/community tags (may include non-genre descriptors). */
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /** Where the genres came from: `soundcloud`, `listenbrainz`, `musicbrainz`,
    or `unknown`. */
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre_source_level: Option<GenreSourceLevel>,
    /** Confidence in the resolved genres, `0.0..1.0`. */
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre_confidence: Option<f64>,
    /** MusicBrainz recording id when known. */
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_mbid: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SearchArtist {
    pub id: String,
    pub name: String,
    pub image_url: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SearchAlbum {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub image_url: Option<String>,
    pub year: Option<u64>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum SearchItem {
    Track(Track),
    Artist(SearchArtist),
    Album(SearchAlbum),
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CatalogSearch {
    pub tracks: Vec<Track>,
    pub artists: Vec<SearchArtist>,
    pub albums: Vec<SearchAlbum>,
    pub best: Option<SearchItem>,
    pub intent: String,
}

impl Track {
    /** Source label used when no genre information is available. */
    pub const UNKNOWN_GENRE_SOURCE: &'static str = "unknown";
}

/** A resolved, directly playable stream. */
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StreamInfo {
    pub url: String,
    pub mime: String,
}

/** A searchable, resolvable music source. */
#[async_trait::async_trait]
pub trait MusicSource: Send + Sync {
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<Track>, AppError>;
    async fn artist_popular_tracks(&self, _id: &str) -> Result<Vec<Track>, AppError> {
        Err(AppError::Source("artist tracks unsupported".into()))
    }

    async fn artist_recent_tracks(&self, _id: &str) -> Result<Vec<Track>, AppError> {
        Err(AppError::Source("artist tracks unsupported".into()))
    }

    /** Resolve the artist avatar image URL by source-specific artist id. */
    async fn artist_avatar(&self, _id: &str) -> Result<Option<String>, AppError> {
        Ok(None)
    }
    async fn search_catalog(&self, query: &str, limit: usize) -> Result<CatalogSearch, AppError> {
        Ok(CatalogSearch {
            tracks: self.search(query, limit).await?,
            artists: vec![],
            albums: vec![],
            best: None,
            intent: "mixed".into(),
        })
    }
    async fn resolve(&self, track_id: &str) -> Result<StreamInfo, AppError>;
    fn invalidate_stream(&self, _track_id: &str) {}

    /** Discover tracks related to an existing catalog track. Used as a
    progressive-fallback stage when external recording recommendations
    cannot be matched. Default: unsupported (empty). */
    async fn related_tracks(&self, _track_id: &str, _limit: usize) -> Result<Vec<Track>, AppError> {
        Ok(Vec::new())
    }

    /** Browse a playback-catalog artist's tracks (artist-level discovery).
    Default: unsupported (empty). */
    async fn artist_catalog(
        &self,
        _artist_query: &str,
        _limit: usize,
    ) -> Result<Vec<Track>, AppError> {
        Ok(Vec::new())
    }

    /** Discover tracks by genre/tag within the playback catalog.
    Default: unsupported (empty). */
    async fn tag_catalog(&self, _tag: &str, _limit: usize) -> Result<Vec<Track>, AppError> {
        Ok(Vec::new())
    }
}
