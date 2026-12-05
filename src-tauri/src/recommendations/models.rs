//! Unified provider-agnostic data model for the Bezdna Recommendation Engine.
//!
//! Separates internal Bezdna identities (`BezdnaTrackId`, `BezdnaArtistId`,
//! `BezdnaAlbumId`) from external provider references (`ExternalRef`), supports
//! multiple artists per track, preserves missing genre/metadata states, and
//! distinguishes originals from remixes, live versions, covers, and edits.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::recommendations::types::{
    canonical_track_key, normalize_artist, normalize_title, FeedbackType, RadioMode, VersionFlags,
};
use crate::sources::Track;

/** Internal Bezdna track identifier (never tied to a single external provider). */
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BezdnaTrackId(pub String);

/** Internal Bezdna artist identifier. */
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BezdnaArtistId(pub String);

/** Internal Bezdna album identifier. */
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BezdnaAlbumId(pub String);

/** Reference to an entity in an external music provider (e.g. `yandex`, `mock`). */
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ExternalRef {
    pub provider: String,
    pub external_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl ExternalRef {
    pub fn new(provider: impl Into<String>, external_id: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            external_id: external_id.into(),
            url: None,
        }
    }
}

/** Recording version classification used to keep originals distinct from
remixes, live recordings, covers, and audio edits during deduplication. */
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TrackVersionKind {
    #[default]
    Original,
    Remix,
    Live,
    Cover,
    Acoustic,
    Instrumental,
    SpedUp,
    Slowed,
    PreviewOrMix,
}

impl TrackVersionKind {
    pub fn from_flags(flags: &VersionFlags, raw_title: &str) -> Self {
        if flags.preview_or_mix {
            Self::PreviewOrMix
        } else if flags.remix {
            Self::Remix
        } else if flags.live {
            Self::Live
        } else if flags.cover {
            Self::Cover
        } else if flags.sped_up || flags.nightcore {
            Self::SpedUp
        } else if flags.slowed {
            Self::Slowed
        } else if flags.instrumental {
            Self::Instrumental
        } else if raw_title.to_lowercase().contains("acoustic") {
            Self::Acoustic
        } else {
            Self::Original
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::Remix => "remix",
            Self::Live => "live",
            Self::Cover => "cover",
            Self::Acoustic => "acoustic",
            Self::Instrumental => "instrumental",
            Self::SpedUp => "sped_up",
            Self::Slowed => "slowed",
            Self::PreviewOrMix => "preview_or_mix",
        }
    }
}

/** Unified artist identity. Never uses artist display name alone as a unique ID:
`id` is scoped by provider external ID when known, or a deterministic
fallback namespace when no external ID is available, and `external_refs`
links identities across providers. */
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistIdentity {
    pub id: BezdnaArtistId,
    pub name: String,
    pub normalized_name: String,
    #[serde(default)]
    pub external_refs: Vec<ExternalRef>,
}

impl ArtistIdentity {
    pub fn from_provider(
        provider: &str,
        external_id: Option<&str>,
        name: impl Into<String>,
    ) -> Self {
        let name = name.into();
        let normalized_name = normalize_artist(&name);
        let id = match external_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(ext_id) => BezdnaArtistId(format!("bzd:artist:{provider}:{ext_id}")),
            None => BezdnaArtistId(format!("bzd:artist:unlinked:{normalized_name}")),
        };
        let external_refs = external_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|ext_id| vec![ExternalRef::new(provider, ext_id)])
            .unwrap_or_default();
        Self {
            id,
            name,
            normalized_name,
            external_refs,
        }
    }

    /** Link another provider's external reference to this artist identity. */
    pub fn link_external_ref(&mut self, ext: ExternalRef) {
        if !self
            .external_refs
            .iter()
            .any(|e| e.provider == ext.provider && e.external_id == ext.external_id)
        {
            self.external_refs.push(ext);
        }
    }
}

/** Unified album identity. */
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumIdentity {
    pub id: BezdnaAlbumId,
    pub title: String,
    #[serde(default)]
    pub artists: Vec<ArtistIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_year: Option<u16>,
    #[serde(default)]
    pub external_refs: Vec<ExternalRef>,
}

/** Unified track identity supporting multiple artists, missing metadata,
cross-provider references, and version-aware deduplication. */
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackIdentity {
    pub id: BezdnaTrackId,
    /** Version-aware deduplication key: keeps originals separate from remixes/live/covers. */
    pub canonical_key: String,
    pub title: String,
    pub normalized_title: String,
    /** Multiple artists supported in order of billing. */
    pub artists: Vec<ArtistIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<AlbumIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre_source_level: Option<crate::sources::GenreSourceLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre_confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_year: Option<u16>,
    pub version_kind: TrackVersionKind,
    #[serde(default, with = "version_flags_serde")]
    pub version_flags: VersionFlags,
    #[serde(default)]
    pub external_refs: Vec<ExternalRef>,
    /** Monthly listeners from Yandex Music `/artists/{id}/brief-info` stats.
    `None` when popularity is unknown — treated as neutral in ranking. */
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_listeners: Option<u64>,
}

mod version_flags_serde {
    use super::VersionFlags;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize, Default)]
    #[serde(default)]
    struct Flags {
        remix: bool,
        cover: bool,
        live: bool,
        sped_up: bool,
        slowed: bool,
        nightcore: bool,
        mashup: bool,
        karaoke: bool,
        instrumental: bool,
        preview_or_mix: bool,
    }

    pub fn serialize<S: Serializer>(v: &VersionFlags, s: S) -> Result<S::Ok, S::Error> {
        Flags {
            remix: v.remix,
            cover: v.cover,
            live: v.live,
            sped_up: v.sped_up,
            slowed: v.slowed,
            nightcore: v.nightcore,
            mashup: v.mashup,
            karaoke: v.karaoke,
            instrumental: v.instrumental,
            preview_or_mix: v.preview_or_mix,
        }
        .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<VersionFlags, D::Error> {
        let v = Flags::deserialize(d)?;
        Ok(VersionFlags {
            remix: v.remix,
            cover: v.cover,
            live: v.live,
            sped_up: v.sped_up,
            slowed: v.slowed,
            nightcore: v.nightcore,
            mashup: v.mashup,
            karaoke: v.karaoke,
            instrumental: v.instrumental,
            preview_or_mix: v.preview_or_mix,
        })
    }
}

impl TrackIdentity {
    /** Builds a `TrackIdentity` from a playback `sources::Track`. */
    pub fn from_source_track(track: &Track, provider: &str) -> Self {
        let flags = VersionFlags::from_text(&track.title);
        let version_kind = TrackVersionKind::from_flags(&flags, &track.title);
        let artists = if track.artist_credits.is_empty() {
            split_artist_names(&track.artist)
                .into_iter()
                .enumerate()
                .map(|(idx, name)| {
                    let ext_id = if idx == 0 {
                        track.artist_id.as_deref()
                    } else {
                        None
                    };
                    ArtistIdentity::from_provider(provider, ext_id, name)
                })
                .collect::<Vec<_>>()
        } else {
            track
                .artist_credits
                .iter()
                .map(|credit| {
                    ArtistIdentity::from_provider(provider, credit.id.as_deref(), &credit.name)
                })
                .collect()
        };

        let primary_artist = artists
            .first()
            .map(|a| a.name.as_str())
            .unwrap_or(&track.artist);
        let base_key = canonical_track_key(primary_artist, &track.title);
        let canonical_key = if version_kind == TrackVersionKind::Original {
            base_key
        } else {
            format!("{base_key}::{}", version_kind.as_str())
        };

        let raw_ext_id = track
            .id
            .split_once(':')
            .map(|(_, rest)| rest)
            .unwrap_or(&track.id);
        let id = BezdnaTrackId(format!("bzd:track:{provider}:{raw_ext_id}"));

        Self {
            id,
            canonical_key,
            title: track.title.clone(),
            normalized_title: normalize_title(&track.title),
            artists,
            album: None,
            duration_ms: (track.duration_ms > 0).then_some(track.duration_ms),
            thumbnail_url: track.thumbnail_url.clone(),
            avatar_url: track.avatar_url.clone(),
            genres: track.genres.clone(),
            tags: track.tags.clone(),
            genre_source: track.genre_source.clone(),
            genre_source_level: track.genre_source_level,
            genre_confidence: track.genre_confidence,
            release_year: track.release_year,
            version_kind,
            version_flags: flags,
            external_refs: vec![ExternalRef {
                provider: provider.to_string(),
                external_id: track.id.clone(),
                url: track.permalink_url.clone(),
            }],
            monthly_listeners: None,
        }
    }

    pub fn primary_artist_name(&self) -> &str {
        self.artists
            .first()
            .map(|a| a.name.as_str())
            .unwrap_or("Unknown Artist")
    }

    pub fn primary_artist_id(&self) -> Option<&BezdnaArtistId> {
        self.artists.first().map(|a| &a.id)
    }

    pub fn provider_track_id(&self, provider: &str) -> Option<&str> {
        self.external_refs
            .iter()
            .find(|r| r.provider == provider)
            .map(|r| r.external_id.as_str())
    }
}

pub fn provider_for_track_id(track_id: &str) -> &str {
    match track_id.split_once(':').map(|(prefix, _)| prefix) {
        Some("ym") => "yandex",
        Some("sc") => "soundcloud",
        Some(prefix) if !prefix.is_empty() => prefix,
        _ => "local",
    }
}

pub fn external_track_id(track_id: &str) -> &str {
    track_id
        .strip_prefix("ym:")
        .or_else(|| track_id.strip_prefix("sc:"))
        .unwrap_or(track_id)
}

/** Split common multi-artist display strings while preserving single names. */
fn split_artist_names(raw: &str) -> Vec<String> {
    let parts: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if parts.is_empty() {
        vec![raw.trim().to_string()]
    } else {
        parts
    }
}

/** Origin channel where a recommendation candidate was obtained. */
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateSourceKind {
    PersonalWave,
    TrackRadio,
    ArtistRadio,
    GenreRadio,
    SimilarArtists,
    ArtistPopular,
    ArtistDiscography,
    NewReleases,
    CatalogSearch,
    ExternalRecommendation,
    Mock,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalLanguageConstraint {
    Russian,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateOrigin {
    pub provider: String,
    pub source_kind: CandidateSourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_language_constraint: Option<RetrievalLanguageConstraint>,
}

/** Provider-agnostic recommendation candidate. */
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecommendationCandidate {
    pub track: TrackIdentity,
    pub origin: CandidateOrigin,
    #[serde(default)]
    pub extra_origins: Vec<CandidateOrigin>,
    pub playable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub popularity_score: Option<f64>,
}

impl RecommendationCandidate {
    /** Deduplicates candidates by version-aware `canonical_key`, merging
    multiple origins and external references onto the surviving candidate. */
    pub fn deduplicate(candidates: Vec<Self>) -> Vec<Self> {
        let mut by_key: HashMap<String, usize> = HashMap::new();
        let mut out: Vec<Self> = Vec::with_capacity(candidates.len());

        for cand in candidates {
            if let Some(&idx) = by_key.get(&cand.track.canonical_key) {
                let existing = &mut out[idx];
                existing.extra_origins.push(cand.origin);
                existing.extra_origins.extend(cand.extra_origins);
                for ext in cand.track.external_refs {
                    if !existing
                        .track
                        .external_refs
                        .iter()
                        .any(|e| e.provider == ext.provider && e.external_id == ext.external_id)
                    {
                        existing.track.external_refs.push(ext);
                    }
                }
                if existing.track.genres.is_empty() && !cand.track.genres.is_empty() {
                    existing.track.genres = cand.track.genres;
                }
                existing.playable = existing.playable || cand.playable;
            } else {
                by_key.insert(cand.track.canonical_key.clone(), out.len());
                out.push(cand);
            }
        }
        out
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecommendationContext {
    pub session_id: String,
    pub mode: RadioMode,
    #[serde(default)]
    pub seed_tracks: Vec<TrackIdentity>,
    #[serde(default)]
    pub seed_artists: Vec<ArtistIdentity>,
    #[serde(default)]
    pub seed_genres: Vec<String>,
    pub discovery_depth: u8,
    #[serde(default)]
    pub recent_track_ids: Vec<BezdnaTrackId>,
    #[serde(default)]
    pub recent_artist_ids: Vec<BezdnaArtistId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecommendationRequest {
    pub context: RecommendationContext,
    pub limit: usize,
    #[serde(default)]
    pub exclude_track_ids: HashSet<BezdnaTrackId>,
    pub allow_explicit: bool,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoredCandidate {
    pub candidate: RecommendationCandidate,
    pub scores: ScoreBreakdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderCallDiagnostic {
    pub provider: String,
    pub source_kind: CandidateSourceKind,
    pub latency_ms: u64,
    pub candidate_count: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecommendationResult {
    pub request_id: String,
    pub candidates: Vec<ScoredCandidate>,
    pub provider_diagnostics: Vec<ProviderCallDiagnostic>,
    pub degraded: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListeningEvent {
    pub event_id: String,
    pub track: TrackIdentity,
    pub played_at: i64,
    pub actual_listened_ms: u64,
    pub duration_ms: u64,
    pub completion_ratio: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<CandidateOrigin>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserFeedback {
    pub track: TrackIdentity,
    pub feedback_type: FeedbackType,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_listened_ms: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_track_ids_resolve_provider_and_external_id() {
        assert_eq!(provider_for_track_id("ym:123"), "yandex");
        assert_eq!(external_track_id("ym:123"), "123");
        assert_eq!(provider_for_track_id("sc:456"), "soundcloud");
        assert_eq!(external_track_id("sc:456"), "456");
        assert_eq!(provider_for_track_id("mock:789"), "mock");
        assert_eq!(external_track_id("plain-id"), "plain-id");
    }

    fn make_track(id: &str, artist: &str, title: &str, genres: Vec<&str>) -> Track {
        Track {
            id: id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            duration_ms: 200_000,
            release_year: Some(2024),
            thumbnail_url: None,
            avatar_url: None,
            artist_id: Some("42".to_string()),
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: genres.into_iter().map(str::to_string).collect(),
            tags: vec![],
            genre_source: None,
            genre_source_level: None,
            genre_confidence: None,
            recording_mbid: None,
        }
    }

    #[test]
    fn supports_multiple_artists_and_distinguishes_versions() {
        let orig = TrackIdentity::from_source_track(
            &make_track("ym:1", "Burial, Four Tet", "Moth", vec!["dubstep"]),
            "yandex",
        );
        let remix = TrackIdentity::from_source_track(
            &make_track("ym:2", "Burial, Four Tet", "Moth (Club Remix)", vec![]),
            "yandex",
        );
        assert_eq!(orig.artists.len(), 2);
        assert_eq!(orig.artists[0].id.0, "bzd:artist:yandex:42");
        assert_eq!(orig.version_kind, TrackVersionKind::Original);
        assert_eq!(remix.version_kind, TrackVersionKind::Remix);
        assert_ne!(orig.canonical_key, remix.canonical_key);
        assert!(remix.genres.is_empty());
    }

    #[test]
    fn legacy_tracks_deserialize_and_keep_artist_fallback() {
        let track = make_track("ym:1", "First, Second", "Song", vec![]);
        let json = serde_json::to_value(&track).unwrap();
        assert!(json.get("artist_credits").is_none());
        let restored: Track = serde_json::from_value(json).unwrap();
        assert!(restored.artist_credits.is_empty());
        let identity = TrackIdentity::from_source_track(&restored, "yandex");
        assert_eq!(identity.artists.len(), 2);
        assert_eq!(identity.artists[0].id.0, "bzd:artist:yandex:42");
        assert!(identity.artists[1].external_refs.is_empty());
    }

    #[test]
    fn genre_source_level_round_trips_and_defaults_for_legacy_data() {
        use crate::sources::GenreSourceLevel;

        let mut track = make_track("ym:1", "Artist", "Song", vec!["rock"]);
        track.genre_source_level = Some(GenreSourceLevel::Album);
        let json = serde_json::to_value(&track).unwrap();
        assert_eq!(json["genre_source_level"], "album");
        let restored: Track = serde_json::from_value(json).unwrap();
        let identity = TrackIdentity::from_source_track(&restored, "yandex");
        assert_eq!(identity.genre_source_level, Some(GenreSourceLevel::Album));
        let mut json = serde_json::to_value(&identity).unwrap();
        assert_eq!(json["genre_source_level"], "album");
        json.as_object_mut().unwrap().remove("genre_source_level");
        let legacy: TrackIdentity = serde_json::from_value(json).unwrap();
        assert_eq!(legacy.genre_source_level, None);

        let mut json = serde_json::to_value(&track).unwrap();
        json.as_object_mut().unwrap().remove("genre_source_level");
        let legacy: Track = serde_json::from_value(json).unwrap();
        assert_eq!(legacy.genre_source_level, None);
        assert_eq!(
            serde_json::to_string(&GenreSourceLevel::Track).unwrap(),
            "\"track\""
        );
        assert_eq!(
            serde_json::to_string(&GenreSourceLevel::Artist).unwrap(),
            "\"artist\""
        );
    }

    #[test]
    fn deduplicates_originals_while_preserving_remixes_and_origins() {
        let t1 = TrackIdentity::from_source_track(
            &make_track("ym:10", "Artist A", "Track One", vec![]),
            "yandex",
        );
        let t1_dup = TrackIdentity::from_source_track(
            &make_track("mock:10", "Artist A", "Track One", vec!["rock"]),
            "mock",
        );
        let t1_remix = TrackIdentity::from_source_track(
            &make_track("ym:11", "Artist A", "Track One (Remix)", vec!["electronic"]),
            "yandex",
        );

        let deduped = RecommendationCandidate::deduplicate(vec![
            RecommendationCandidate {
                track: t1,
                origin: CandidateOrigin {
                    provider: "yandex".into(),
                    source_kind: CandidateSourceKind::PersonalWave,
                    station_id: Some("user:onyourwave".into()),
                    seed_ref: None,
                    raw_score: None,
                    requested_language_constraint: None,
                },
                extra_origins: vec![],
                playable: true,
                popularity_score: None,
            },
            RecommendationCandidate {
                track: t1_dup,
                origin: CandidateOrigin {
                    provider: "mock".into(),
                    source_kind: CandidateSourceKind::Mock,
                    station_id: None,
                    seed_ref: None,
                    raw_score: None,
                    requested_language_constraint: None,
                },
                extra_origins: vec![],
                playable: true,
                popularity_score: None,
            },
            RecommendationCandidate {
                track: t1_remix,
                origin: CandidateOrigin {
                    provider: "yandex".into(),
                    source_kind: CandidateSourceKind::TrackRadio,
                    station_id: Some("track:10".into()),
                    seed_ref: Some("ym:10".into()),
                    raw_score: None,
                    requested_language_constraint: None,
                },
                extra_origins: vec![],
                playable: true,
                popularity_score: None,
            },
        ]);

        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].extra_origins.len(), 1);
        assert_eq!(deduped[0].track.external_refs.len(), 2);
        assert_eq!(deduped[0].track.genres, vec!["rock"]);
        assert_eq!(deduped[1].track.version_kind, TrackVersionKind::Remix);
    }
}
