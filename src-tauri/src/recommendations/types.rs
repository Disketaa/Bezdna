use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::sources::Track;

/// Reusable abstraction for external recommendation & metadata providers.
///
/// Implementations supply musical metadata, similarity signals, and catalog
/// discovery independent of playback provider identifiers.
#[async_trait]
#[allow(clippy::too_many_arguments)]
pub trait RecommendationProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn has_optional_auth(&self) -> bool;

    async fn tag_radio_recordings(
        &self,
        tags: &[String],
        pop_begin: u8,
        pop_end: u8,
        count: usize,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderTagRecording>, AppError>;

    async fn artist_radio_recordings(
        &self,
        artist_mbid: &str,
        mode: LbRadioMode,
        max_similar_artists: usize,
        max_recordings_per_artist: usize,
        pop_begin: u8,
        pop_end: u8,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderArtistRadioItem>, AppError>;

    async fn similar_artists(
        &self,
        artist_mbid: &str,
        limit: usize,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderArtistSim>, AppError>;

    async fn similar_recordings(
        &self,
        recording_mbid: &str,
        limit: usize,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingSim>, AppError>;

    async fn similar_tags(
        &self,
        tag: &str,
        limit: usize,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderTagSim>, AppError>;

    async fn recording_metadata_batch(
        &self,
        recording_mbids: &[String],
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingMeta>, AppError>;

    async fn recording_popularity_batch(
        &self,
        recording_mbids: &[String],
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderPopularity>, AppError>;

    async fn resolve_artist_mbid(
        &self,
        artist: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Option<(String, String)>, AppError>;

    async fn resolve_recording_mbid(
        &self,
        artist: &str,
        title: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Option<ProviderRecordingMeta>, AppError>;

    async fn browse_artist_recordings(
        &self,
        artist_mbid: &str,
        artist_name: &str,
        limit: usize,
        offset: usize,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingMeta>, AppError>;

    async fn explore_lb_radio_prompt(
        &self,
        prompt: &str,
        mode: LbRadioMode,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingMeta>, AppError>;

    /// Resolve recording-level genre/tag metadata for a track identified by
    /// artist + title. Implementations should prefer recording-level genres over
    /// release/artist-level estimates. Default: no metadata.
    async fn genre_metadata(
        &self,
        artist: &str,
        title: &str,
        duration_ms: Option<u64>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Option<ProviderGenreMeta>, AppError> {
        let _ = (artist, title, duration_ms, cancel);
        Ok(None)
    }
}

#[derive(Debug, Clone)]
pub struct ProviderGenreMeta {
    pub recording_mbid: Option<String>,
    pub duration_ms: Option<u64>,
    pub tags: Vec<String>,
    pub source: &'static str,
}

pub(crate) fn recording_identity_matches(
    artist: &str,
    title: &str,
    actual_artist: &str,
    actual_title: &str,
) -> bool {
    let expected_flags = VersionFlags::from_text(title);
    let actual_flags = VersionFlags::from_text(actual_title);
    !artist.trim().is_empty()
        && !title.trim().is_empty()
        && !actual_artist.trim().is_empty()
        && !actual_title.trim().is_empty()
        && expected_flags == actual_flags
        && normalize_artist(artist) == normalize_artist(actual_artist)
        && normalize_title(title) == normalize_title(actual_title)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LbRadioMode {
    Easy,
    Medium,
    Hard,
}

impl LbRadioMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Medium => "medium",
            Self::Hard => "hard",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderTagRecording {
    pub recording_mbid: String,
    pub percent: f64,
    pub source: String,
    pub tag_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderArtistRadioItem {
    pub recording_mbid: String,
    pub similar_artist_mbid: String,
    pub similar_artist_name: String,
    pub total_listen_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderArtistSim {
    pub artist_mbid: String,
    pub name: String,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderRecordingSim {
    pub recording_mbid: String,
    pub artist: Option<String>,
    pub title: Option<String>,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderTagSim {
    pub tag: String,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderPopularity {
    pub mbid: String,
    pub total_listen_count: u64,
    pub total_user_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderRecordingMeta {
    pub recording_mbid: Option<String>,
    pub artist_mbid: Option<String>,
    pub artist: String,
    pub title: String,
    pub duration_ms: Option<u64>,
    pub release_year: Option<i32>,
    pub tags: Vec<String>,
    pub total_listen_count: Option<u64>,
    pub total_user_count: Option<u64>,
    pub catalog_rank: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryTier {
    Close,
    Adjacent,
    Experimental,
}

impl DiscoveryTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Close => "close",
            Self::Adjacent => "adjacent",
            Self::Experimental => "experimental",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PopularityTier {
    Mainstream,
    Moderate,
    Underground,
}

impl PopularityTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mainstream => "mainstream",
            Self::Moderate => "moderate",
            Self::Underground => "underground",
        }
    }

    pub fn from_listen_stats(user_count: Option<u64>, listen_count: Option<u64>) -> Option<Self> {
        if let Some(users) = user_count {
            return Some(if users >= 25_000 {
                Self::Mainstream
            } else if users >= 2_500 {
                Self::Moderate
            } else {
                Self::Underground
            });
        }
        listen_count.map(|listens| {
            if listens >= 150_000 {
                Self::Mainstream
            } else if listens >= 12_000 {
                Self::Moderate
            } else {
                Self::Underground
            }
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateChannel {
    GenreDiscovery,
    AdjacentGenre,
    ArtistDiscovery,
    RecordingDiscovery,
    GraphExploration,
    CachedFallback,
    /// Track discovered directly in the playback catalog (SoundCloud) via
    /// related-track expansion. Already native, so no recording match is needed.
    SoundCloudRelated,
    /// Track discovered by browsing a SoundCloud artist's catalog.
    SoundCloudArtistCatalog,
    /// Track discovered via SoundCloud genre/tag search.
    SoundCloudTagDiscovery,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateProvenance {
    pub channel: CandidateChannel,
    pub seed_label: String,
    pub hop_distance: u8,
    pub calibrated_similarity: f64,
    pub path: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecommendationCandidate {
    pub canonical_key: String,
    pub recording_mbid: Option<String>,
    pub artist_mbid: Option<String>,
    pub artist: String,
    pub title: String,
    pub normalized_artist: String,
    pub normalized_title: String,
    pub duration_ms: Option<u64>,
    pub total_listen_count: Option<u64>,
    pub total_user_count: Option<u64>,
    pub catalog_rank: Option<usize>,
    pub tags: Vec<String>,
    pub related_artists: Vec<String>,
    pub related_recordings: Vec<String>,
    pub provenances: Vec<CandidateProvenance>,
    pub tier: DiscoveryTier,
    /// When set, this candidate is already a native playback-catalog track
    /// (e.g. discovered via SoundCloud catalog/related/tag browsing) and does
    /// not require external recording matching. The stream is still verified
    /// for availability/DRM before it enters the queue.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_track: Option<Track>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoreBreakdown {
    pub seed_similarity: Option<f64>,
    pub long_term_affinity: Option<f64>,
    pub session_affinity: Option<f64>,
    pub novelty: Option<f64>,
    pub genre_relevance: Option<f64>,
    pub popularity_alignment: Option<f64>,
    pub repetition_penalty: f64,
    pub negative_feedback_penalty: f64,
    pub overexposure_penalty: f64,
    pub final_score: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecommendationReasonKind {
    SimilarToLikedTrack,
    RelatedToFavoriteArtist,
    NeighboringGenre,
    UnfamiliarMatchingTaste,
    GenreSceneExploration,
    DeepCatalogCut,
    CachedDiscovery,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecommendationExplanation {
    pub kind: RecommendationReasonKind,
    pub summary: String,
    pub evidence: Vec<String>,
    pub channel: CandidateChannel,
    pub tier: DiscoveryTier,
    pub scores: ScoreBreakdown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum RadioMode {
    ForYou,
    GenreRadio {
        genre: String,
    },
    TrackRadio {
        artist: String,
        title: String,
        track_id: Option<String>,
    },
    ArtistRadio {
        artist: String,
    },
    DeepDiscovery {
        seed_genre: Option<String>,
    },
}

impl RadioMode {
    pub fn label(&self) -> String {
        match self {
            Self::ForYou => "For You".to_string(),
            Self::GenreRadio { genre } => format!("{genre} Radio"),
            Self::TrackRadio { artist, title, .. } => format!("{artist} — {title}"),
            Self::ArtistRadio { artist } => format!("{artist} Radio"),
            Self::DeepDiscovery {
                seed_genre: Some(g),
            } => format!("Deep Discovery · {g}"),
            Self::DeepDiscovery { seed_genre: None } => "Deep Discovery".to_string(),
        }
    }

    pub fn mode_key(&self) -> &'static str {
        match self {
            Self::ForYou => "for_you",
            Self::GenreRadio { .. } => "genre_radio",
            Self::TrackRadio { .. } => "track_radio",
            Self::ArtistRadio { .. } => "artist_radio",
            Self::DeepDiscovery { .. } => "deep_discovery",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackType {
    Like,
    Unlike,
    Dislike,
    Undislike,
    ManualReplay,
    AddToPlaylist,
    Listen90,
    Listen50,
    EarlySkip,
    MoreLikeThis,
    LessLikeThis,
}

impl FeedbackType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Like => "like",
            Self::Unlike => "unlike",
            Self::Dislike => "dislike",
            Self::Undislike => "undislike",
            Self::ManualReplay => "manual_replay",
            Self::AddToPlaylist => "add_to_playlist",
            Self::Listen90 => "listen_90",
            Self::Listen50 => "listen_50",
            Self::EarlySkip => "early_skip",
            Self::MoreLikeThis => "more_like_this",
            Self::LessLikeThis => "less_like_this",
        }
    }

    pub fn is_explicit(self) -> bool {
        matches!(
            self,
            Self::Like
                | Self::Unlike
                | Self::Dislike
                | Self::Undislike
                | Self::AddToPlaylist
                | Self::MoreLikeThis
                | Self::LessLikeThis
        )
    }

    pub fn is_positive(self) -> bool {
        matches!(
            self,
            Self::Like
                | Self::ManualReplay
                | Self::AddToPlaylist
                | Self::Listen90
                | Self::Listen50
                | Self::MoreLikeThis
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadioTrackItem {
    pub track: Track,
    pub canonical_key: String,
    pub recording_mbid: Option<String>,
    pub artist_mbid: Option<String>,
    pub tags: Vec<String>,
    pub discovery_tier: DiscoveryTier,
    pub popularity_tier: Option<PopularityTier>,
    pub explanation: RecommendationExplanation,
    pub was_unheard: bool,
    /// Per-candidate diagnostics (provider, channel, relevance, affinity,
    /// novelty, exposure count, final score, fallback stage).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug: Option<CandidateDebug>,
}

/// Debug/diagnostic metadata exposed for every recommended candidate.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateDebug {
    pub provider: String,
    pub channel: CandidateChannel,
    pub fallback_stage: String,
    pub genre_relevance: Option<f64>,
    pub artist_affinity: Option<f64>,
    pub novelty: Option<f64>,
    pub exposure_count: u32,
    pub final_score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadioQueueSnapshot {
    pub session_id: u64,
    pub mode: RadioMode,
    pub discovery_depth: u8,
    pub items: Vec<RadioTrackItem>,
    pub current_index: Option<usize>,
    pub has_optional_token: bool,
    pub status_message: Option<String>,
    pub regenerating: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VersionFlags {
    pub remix: bool,
    pub cover: bool,
    pub live: bool,
    pub sped_up: bool,
    pub slowed: bool,
    pub nightcore: bool,
    pub mashup: bool,
    pub karaoke: bool,
    pub instrumental: bool,
    pub preview_or_mix: bool,
}

impl VersionFlags {
    pub fn from_text(text: &str) -> Self {
        let lower = text.to_lowercase();
        let has = |pat: &str| lower.contains(pat);
        Self {
            remix: has("remix") || has("bootleg") || has("vip mix") || has("flip)"),
            cover: has("cover") || has("tribute to") || has("in the style of"),
            live: has("(live") || has("[live") || has("live at") || has("live session"),
            sped_up: has("sped up") || has("speed up") || has("sped-up") || has("fast version"),
            slowed: has("slowed") || has("reverb") || has("8d audio"),
            nightcore: has("nightcore"),
            mashup: has("mashup") || has("mash-up"),
            karaoke: has("karaoke") || has("backing track"),
            instrumental: has("instrumental"),
            preview_or_mix: has("preview")
                || has("snippet")
                || has("teaser")
                || has("megamix")
                || has("dj mix")
                || has("continuous mix")
                || has("full album")
                || has("compilation"),
        }
    }

    pub fn has_unwanted_variant(&self, expected: &Self) -> bool {
        (self.remix && !expected.remix)
            || (self.cover && !expected.cover)
            || (self.live && !expected.live)
            || (self.sped_up && !expected.sped_up)
            || (self.slowed && !expected.slowed)
            || (self.nightcore && !expected.nightcore)
            || (self.mashup && !expected.mashup)
            || (self.karaoke && !expected.karaoke)
            || (self.instrumental && !expected.instrumental)
            || (self.preview_or_mix && !expected.preview_or_mix)
    }
}

pub fn normalize_text(input: &str) -> String {
    let lower = input.trim().to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut prev_space = true;
    for ch in lower.chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

pub fn strip_bracketed_noise(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut depth_paren = 0usize;
    let mut depth_bracket = 0usize;
    let mut buf = String::new();

    for ch in input.chars() {
        match ch {
            '(' => {
                if depth_paren == 0 && depth_bracket == 0 {
                    buf.clear();
                }
                depth_paren += 1;
            }
            ')' if depth_paren > 0 => {
                depth_paren -= 1;
                if depth_paren == 0 && depth_bracket == 0 && !is_noise_tag(&buf) {
                    result.push('(');
                    result.push_str(&buf);
                    result.push(')');
                }
            }
            '[' => {
                if depth_paren == 0 && depth_bracket == 0 {
                    buf.clear();
                }
                depth_bracket += 1;
            }
            ']' if depth_bracket > 0 => {
                depth_bracket -= 1;
                if depth_paren == 0 && depth_bracket == 0 && !is_noise_tag(&buf) {
                    result.push('[');
                    result.push_str(&buf);
                    result.push(']');
                }
            }
            _ => {
                if depth_paren > 0 || depth_bracket > 0 {
                    buf.push(ch);
                } else {
                    result.push(ch);
                }
            }
        }
    }
    result
}

fn is_noise_tag(inner: &str) -> bool {
    let l = inner.to_lowercase();
    let tokens = [
        "official",
        "audio",
        "video",
        "lyric",
        "hd",
        "hq",
        "4k",
        "remaster",
        "remastered",
        "explicit",
        "clean",
        "radio edit",
        "album version",
        "original mix",
        "feat.",
        "ft.",
        "featuring",
        "free download",
        "clip",
    ];
    tokens.iter().any(|t| l.contains(t))
}

pub fn normalize_artist(artist: &str) -> String {
    let stripped = strip_bracketed_noise(artist);
    let lower = stripped.to_lowercase();
    let main = lower
        .split(" feat.")
        .next()
        .unwrap_or(&lower)
        .split(" ft.")
        .next()
        .unwrap_or(&lower)
        .split(" featuring ")
        .next()
        .unwrap_or(&lower);
    let cleaned = main.strip_prefix("the ").unwrap_or(main);
    normalize_text(cleaned)
}

pub fn normalize_title(title: &str) -> String {
    let stripped = strip_bracketed_noise(title);
    let lower = stripped.to_lowercase();
    let without_feat = lower
        .split(" feat.")
        .next()
        .unwrap_or(&lower)
        .split(" ft.")
        .next()
        .unwrap_or(&lower)
        .split(" featuring ")
        .next()
        .unwrap_or(&lower);
    normalize_text(without_feat)
}

pub fn canonical_track_key(artist: &str, title: &str) -> String {
    let a = normalize_artist(artist);
    let t = normalize_title(title);
    format!("{a}::{t}")
}

pub fn normalize_tag(tag: &str) -> String {
    normalize_text(tag)
}

pub fn token_set(normalized: &str) -> BTreeSet<String> {
    normalized
        .split_whitespace()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn jaccard_tokens(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    if union == 0.0 {
        0.0
    } else {
        inter / union
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_key_deduplicates_upload_noise() {
        let k1 = canonical_track_key("Aphex Twin", "Vordhosbn (Official Audio)");
        let k2 = canonical_track_key("aphex twin", "Vordhosbn [2017 Remastered]");
        let k3 = canonical_track_key("Aphex Twin feat. Someone", "Vordhosbn (Explicit)");
        assert_eq!(k1, "aphex twin::vordhosbn");
        assert_eq!(k1, k2);
        assert_eq!(k1, k3);
    }

    #[test]
    fn version_flags_catch_unwanted_variants() {
        let expected = VersionFlags::from_text("Windowlicker");
        let remix = VersionFlags::from_text("Windowlicker (Nightcore Remix)");
        let sped = VersionFlags::from_text("Windowlicker - Sped Up");
        assert!(remix.has_unwanted_variant(&expected));
        assert!(sped.has_unwanted_variant(&expected));

        let expected_remix = VersionFlags::from_text("Blue Monday (Remix)");
        assert!(!VersionFlags::from_text("Blue Monday Remix").has_unwanted_variant(&expected_remix));
    }
}
