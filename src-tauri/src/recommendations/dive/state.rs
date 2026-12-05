/*! Dive state machine & playback compatibility modes. */

use serde::{Deserialize, Serialize};

/** Provider-specific track ID and its display label, not a canonical track ID. */
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiveSeedTrack {
    pub provider_track_id: String,
    pub label: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_mbid: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DiveSeedContext {
    pub track: Option<DiveSeedTrack>,
    pub genre: Option<String>,
    #[serde(default)]
    pub artist_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_name: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub genre_source: Option<String>,
    #[serde(default)]
    pub genre_source_level: Option<crate::sources::GenreSourceLevel>,
    #[serde(default)]
    pub genre_confidence: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionAnchor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_id: Option<String>,
    #[serde(default)]
    pub artist_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_name: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    pub updated_at: i64,
    pub revision: u64,
}

impl DiveSeedContext {
    pub(crate) fn from_legacy(track: Option<(String, String)>, genre: Option<String>) -> Self {
        Self {
            track: track.map(|(provider_track_id, label)| DiveSeedTrack {
                provider_track_id,
                label,
                artist: String::new(),
                title: String::new(),
                duration_ms: None,
                recording_mbid: None,
                tags: Vec::new(),
            }),
            genre,
            artist_name: None,
            artist_ids: Vec::new(),
            artist_provider: None,
            genres: Vec::new(),
            genre_source: None,
            genre_source_level: None,
            genre_confidence: None,
        }
    }

    pub fn from_track(track: Option<&crate::sources::Track>) -> Self {
        match track {
            Some(track) => Self {
                track: Some(DiveSeedTrack {
                    provider_track_id: track.id.clone(),
                    label: format!("{} - {}", track.artist, track.title),
                    artist: track.artist.clone(),
                    title: track.title.clone(),
                    duration_ms: (track.duration_ms > 0).then_some(track.duration_ms),
                    recording_mbid: track.recording_mbid.clone(),
                    tags: track.tags.clone(),
                }),
                genre: track.genres.first().cloned(),
                artist_name: Some(track.artist.clone()),
                artist_ids: if track.artist_credits.is_empty() {
                    track.artist_id.iter().cloned().collect()
                } else {
                    track
                        .artist_credits
                        .iter()
                        .filter_map(|artist| artist.id.clone())
                        .collect()
                },
                artist_provider: None,
                genres: track.genres.clone(),
                genre_source: track.genre_source.clone(),
                genre_source_level: track.genre_source_level,
                genre_confidence: track.genre_confidence,
            },
            None => Self::default(),
        }
    }

    pub(crate) fn artist_provider(&self) -> Option<&str> {
        if let Some(provider) = self
            .artist_provider
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            return Some(provider);
        }
        let id = self.track.as_ref()?.provider_track_id.as_str();
        let (prefix, value) = id.split_once(':')?;
        if prefix.is_empty() || value.trim().is_empty() {
            return None;
        }
        Some(crate::recommendations::models::provider_for_track_id(id))
    }
}

impl SessionAnchor {
    pub(crate) fn from_seed(
        seed: &DiveSeedContext,
        updated_at: i64,
        revision: u64,
    ) -> Option<Self> {
        if seed.track.is_none()
            && seed.artist_ids.is_empty()
            && seed.artist_name.is_none()
            && seed.genres.is_empty()
            && seed.genre.is_none()
        {
            return None;
        }
        let genres = if seed.genres.is_empty() {
            seed.genre.iter().cloned().collect()
        } else {
            seed.genres.clone()
        };
        Some(Self {
            track_id: seed
                .track
                .as_ref()
                .map(|track| track.provider_track_id.clone()),
            artist_ids: seed.artist_ids.clone(),
            artist_provider: seed.artist_provider().map(str::to_string),
            artist_name: seed.artist_name.clone(),
            genres,
            updated_at,
            revision,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum DiveState {
    Disabled,
    Initializing,
    Active,
    Refilling,
    Degraded,
    Exhausted,
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    #[default]
    Off,
    RepeatTrack,
    RepeatQueue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackLifecycleStage {
    Candidate,
    Buffered,
    Shown,
    PlaybackStarted,
    Listened,
    Skipped,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_context_round_trips_and_preserves_provider_id() {
        let seed = DiveSeedContext::from_legacy(
            Some(("provider:123".into(), "Artist - Track".into())),
            Some("jazz".into()),
        );
        let json = serde_json::to_string(&seed).unwrap();
        let decoded: DiveSeedContext = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, seed);
        assert_eq!(decoded.track.unwrap().provider_track_id, "provider:123");
    }

    #[test]
    fn source_track_seed_retains_provider_identity_and_genres() {
        let track = crate::sources::Track {
            id: "ym:122782071".into(),
            title: "example".into(),
            artist: "artist".into(),
            duration_ms: 1000,
            release_year: None,
            thumbnail_url: None,
            avatar_url: None,
            artist_id: Some("8553938".into()),
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: vec!["local-indie".into()],
            tags: vec![],
            genre_source: Some("yandex".into()),
            genre_source_level: None,
            genre_confidence: Some(0.8),
            recording_mbid: None,
        };
        let seed = DiveSeedContext::from_track(Some(&track));
        assert_eq!(seed.track.unwrap().provider_track_id, "ym:122782071");
        assert_eq!(seed.artist_ids, vec!["8553938"]);
        assert_eq!(seed.genres, vec!["local-indie"]);
        assert_eq!(seed.genre_confidence, Some(0.8));
    }
}
