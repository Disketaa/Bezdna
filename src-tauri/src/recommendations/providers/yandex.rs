//! Yandex Music adapter for CatalogProvider, RecommendationCandidateProvider,
//! and TrackResolver over the existing `YandexSource`.

use std::sync::Arc;

use async_trait::async_trait;

use crate::recommendations::error::RecommendationError;
use crate::recommendations::models::{
    ArtistIdentity, CandidateSourceKind, RecommendationCandidate, TrackIdentity,
};
use crate::recommendations::providers::{
    make_candidate, strip_provider_prefix, CatalogProvider, ProviderCapabilities,
    RecommendationCandidateProvider, TrackResolver,
};
use crate::sources::yandex::YandexSource;
use crate::sources::{MusicSource, StreamInfo};

pub const YANDEX_PROVIDER_ID: &str = "yandex";

#[derive(Clone)]
pub struct YandexRecommendationProvider {
    source: Arc<YandexSource>,
}

impl YandexRecommendationProvider {
    pub fn new(source: Arc<YandexSource>) -> Self {
        Self { source }
    }

    pub fn capabilities_static() -> ProviderCapabilities {
        ProviderCapabilities {
            personal_wave: true,
            track_radio: true,
            artist_radio: true,
            genre_radio: true,
            similar_artists: true,
            artist_popular_tracks: true,
            artist_discography: true,
            new_releases: true,
            catalog_search: true,
            stream_resolve: true,
        }
    }

    fn map_err(&self, err: crate::error::AppError) -> RecommendationError {
        let msg = err.to_string();
        if msg.contains("sign in") || msg.contains("HTTP 401") {
            RecommendationError::AuthRequired {
                provider: YANDEX_PROVIDER_ID.to_string(),
            }
        } else if msg.contains("HTTP 429") {
            RecommendationError::RateLimited {
                provider: YANDEX_PROVIDER_ID.to_string(),
            }
        } else {
            RecommendationError::ProviderUnavailable {
                provider: YANDEX_PROVIDER_ID.to_string(),
                message: msg,
            }
        }
    }

    async fn rotor_candidates(
        &self,
        station_id: &str,
        source_kind: CandidateSourceKind,
        seed_ref: Option<String>,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        let tracks = self
            .source
            .rotor_station_tracks(station_id)
            .await
            .map_err(|e| self.map_err(e))?;

        Ok(tracks
            .into_iter()
            .take(limit)
            .map(|t| {
                let playable = t.playable;
                let identity = TrackIdentity::from_source_track(&t, YANDEX_PROVIDER_ID);
                make_candidate(
                    identity,
                    YANDEX_PROVIDER_ID,
                    source_kind,
                    Some(station_id.to_string()),
                    seed_ref.clone(),
                    playable,
                )
            })
            .collect())
    }
}

#[async_trait]
impl CatalogProvider for YandexRecommendationProvider {
    fn provider_id(&self) -> &'static str {
        YANDEX_PROVIDER_ID
    }

    fn capabilities(&self) -> ProviderCapabilities {
        Self::capabilities_static()
    }

    async fn search_tracks(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        let tracks = self
            .source
            .search(query, limit)
            .await
            .map_err(|e| self.map_err(e))?;
        Ok(tracks
            .iter()
            .map(|t| TrackIdentity::from_source_track(t, YANDEX_PROVIDER_ID))
            .collect())
    }

    async fn get_track(
        &self,
        external_track_id: &str,
    ) -> Result<Option<TrackIdentity>, RecommendationError> {
        let raw_id = strip_provider_prefix(external_track_id, "ym:");
        let track = self
            .source
            .track_metadata(raw_id)
            .await
            .map_err(|e| self.map_err(e))?;
        Ok(track.map(|t| TrackIdentity::from_source_track(&t, YANDEX_PROVIDER_ID)))
    }

    async fn get_artist_popular(
        &self,
        external_artist_id: &str,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        let raw_id = strip_provider_prefix(external_artist_id, "ym:");
        let tracks = self
            .source
            .artist_popular_tracks(raw_id)
            .await
            .map_err(|e| self.map_err(e))?;
        Ok(tracks
            .iter()
            .map(|t| TrackIdentity::from_source_track(t, YANDEX_PROVIDER_ID))
            .collect())
    }

    async fn get_artist_discography(
        &self,
        external_artist_id: &str,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        let raw_id = strip_provider_prefix(external_artist_id, "ym:");
        let tracks = self
            .source
            .artist_recent_tracks(raw_id)
            .await
            .map_err(|e| self.map_err(e))?;
        Ok(tracks
            .iter()
            .map(|t| TrackIdentity::from_source_track(t, YANDEX_PROVIDER_ID))
            .collect())
    }

    async fn get_similar_artists(
        &self,
        external_artist_id: &str,
    ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
        let raw_id = strip_provider_prefix(external_artist_id, "ym:");
        let artists = self
            .source
            .similar_artists(raw_id)
            .await
            .map_err(|e| self.map_err(e))?;
        Ok(artists
            .into_iter()
            .map(|a| ArtistIdentity::from_provider(YANDEX_PROVIDER_ID, Some(&a.id), a.name))
            .collect())
    }

    async fn get_new_releases(&self, limit: usize) -> Result<Vec<TrackIdentity>, RecommendationError> {
        let tracks = self
            .source
            .new_releases(limit)
            .await
            .map_err(|e| self.map_err(e))?;
        Ok(tracks
            .iter()
            .map(|t| TrackIdentity::from_source_track(t, YANDEX_PROVIDER_ID))
            .collect())
    }
}

#[async_trait]
impl RecommendationCandidateProvider for YandexRecommendationProvider {
    fn provider_id(&self) -> &'static str {
        YANDEX_PROVIDER_ID
    }

    fn capabilities(&self) -> ProviderCapabilities {
        Self::capabilities_static()
    }

    async fn personal_wave(
        &self,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.rotor_candidates(
            "user:onyourwave",
            CandidateSourceKind::PersonalWave,
            None,
            limit,
        )
        .await
    }

    async fn track_radio(
        &self,
        external_track_id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        let raw_id = strip_provider_prefix(external_track_id, "ym:");
        if raw_id.is_empty() || !raw_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(RecommendationError::InvalidSeed(format!(
                "invalid Yandex track ID: {external_track_id}"
            )));
        }
        let station = format!("track:{raw_id}");
        self.rotor_candidates(
            &station,
            CandidateSourceKind::TrackRadio,
            Some(external_track_id.to_string()),
            limit,
        )
        .await
    }

    async fn artist_radio(
        &self,
        external_artist_id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        let raw_id = strip_provider_prefix(external_artist_id, "ym:");
        if raw_id.is_empty() || !raw_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(RecommendationError::InvalidSeed(format!(
                "invalid Yandex artist ID: {external_artist_id}"
            )));
        }
        let station = format!("artist:{raw_id}");
        self.rotor_candidates(
            &station,
            CandidateSourceKind::ArtistRadio,
            Some(external_artist_id.to_string()),
            limit,
        )
        .await
    }

    async fn genre_radio(
        &self,
        genre: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        let clean = genre.trim().to_lowercase();
        if clean.is_empty() {
            return Err(RecommendationError::InvalidSeed(
                "genre cannot be empty".into(),
            ));
        }
        let station = format!("genre:{clean}");
        self.rotor_candidates(
            &station,
            CandidateSourceKind::GenreRadio,
            Some(clean),
            limit,
        )
        .await
    }
}

#[async_trait]
impl TrackResolver for YandexRecommendationProvider {
    fn provider_id(&self) -> &'static str {
        YANDEX_PROVIDER_ID
    }

    async fn resolve_stream(
        &self,
        external_track_id: &str,
    ) -> Result<StreamInfo, RecommendationError> {
        let prefixed = if external_track_id.starts_with("ym:") {
            external_track_id.to_string()
        } else {
            format!("ym:{external_track_id}")
        };
        self.source
            .resolve(&prefixed)
            .await
            .map_err(|e| self.map_err(e))
    }
}
