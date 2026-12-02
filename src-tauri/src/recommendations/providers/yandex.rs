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

#[cfg(test)]
mod live_tests {
    use super::*;
    use std::collections::HashSet;
    use std::time::Instant;

    #[derive(serde::Serialize)]
    struct EndpointProbe {
        name: &'static str,
        ok: bool,
        count: usize,
        unique_count: usize,
        playable_count: usize,
        with_genre_count: usize,
        latency_ms: u128,
        api_requests: usize,
        error: Option<String>,
    }

    #[test]
    #[ignore = "requires Yandex Music credentials and network access"]
    fn live_validate_yandex_capabilities() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let source = Arc::new(YandexSource::new().expect("yandex source"));
            let prov = YandexRecommendationProvider::new(source);

            let seed_tracks = prov.search_tracks("Boards of Canada", 3).await.unwrap_or_default();
            let seed_track_id = seed_tracks
                .first()
                .and_then(|t| t.provider_track_id(YANDEX_PROVIDER_ID))
                .unwrap_or("ym:60064")
                .to_string();
            let seed_artist_id = seed_tracks
                .first()
                .and_then(|t| t.artists.first())
                .and_then(|a| a.external_refs.first())
                .map(|r| r.external_id.clone())
                .unwrap_or_else(|| "41157".to_string());

            let mut probes = Vec::new();

            macro_rules! probe_cands {
                ($name:expr, $reqs:expr, $fut:expr) => {{
                    let t0 = Instant::now();
                    match $fut.await {
                        Ok(cands) => {
                            let unique: HashSet<_> = cands.iter().map(|c| c.track.canonical_key.clone()).collect();
                            let playable = cands.iter().filter(|c| c.playable).count();
                            let genres = cands.iter().filter(|c| !c.track.genres.is_empty()).count();
                            probes.push(EndpointProbe {
                                name: $name,
                                ok: true,
                                count: cands.len(),
                                unique_count: unique.len(),
                                playable_count: playable,
                                with_genre_count: genres,
                                latency_ms: t0.elapsed().as_millis(),
                                api_requests: $reqs,
                                error: None,
                            });
                        }
                        Err(e) => probes.push(EndpointProbe {
                            name: $name,
                            ok: false,
                            count: 0,
                            unique_count: 0,
                            playable_count: 0,
                            with_genre_count: 0,
                            latency_ms: t0.elapsed().as_millis(),
                            api_requests: $reqs,
                            error: Some(e.to_string()),
                        }),
                    }
                }};
            }

            probe_cands!("personal_wave", 1, prov.personal_wave(20));
            probe_cands!("track_radio", 1, prov.track_radio(&seed_track_id, 20));
            probe_cands!("artist_radio", 1, prov.artist_radio(&seed_artist_id, 20));
            probe_cands!("genre_radio", 1, prov.genre_radio("electronic", 20));

            let t0 = Instant::now();
            match prov.get_similar_artists(&seed_artist_id).await {
                Ok(arts) => probes.push(EndpointProbe {
                    name: "similar_artists",
                    ok: true,
                    count: arts.len(),
                    unique_count: arts.len(),
                    playable_count: arts.len(),
                    with_genre_count: 0,
                    latency_ms: t0.elapsed().as_millis(),
                    api_requests: 1,
                    error: None,
                }),
                Err(e) => probes.push(EndpointProbe {
                    name: "similar_artists",
                    ok: false,
                    count: 0,
                    unique_count: 0,
                    playable_count: 0,
                    with_genre_count: 0,
                    latency_ms: t0.elapsed().as_millis(),
                    api_requests: 1,
                    error: Some(e.to_string()),
                }),
            }

            for (name, fut_res) in [
                ("artist_popular_tracks", prov.get_artist_popular(&seed_artist_id).await),
                ("artist_discography", prov.get_artist_discography(&seed_artist_id).await),
                ("new_releases", prov.get_new_releases(20).await),
            ] {
                let t0 = Instant::now();
                let reqs = if name == "artist_popular_tracks" { 1 } else { 6 };
                match fut_res {
                    Ok(tr) => {
                        let unique: HashSet<_> = tr.iter().map(|t| t.canonical_key.clone()).collect();
                        let genres = tr.iter().filter(|t| !t.genres.is_empty()).count();
                        probes.push(EndpointProbe {
                            name,
                            ok: true,
                            count: tr.len(),
                            unique_count: unique.len(),
                            playable_count: tr.len(),
                            with_genre_count: genres,
                            latency_ms: t0.elapsed().as_millis(),
                            api_requests: reqs,
                            error: None,
                        });
                    }
                    Err(e) => probes.push(EndpointProbe {
                        name,
                        ok: false,
                        count: 0,
                        unique_count: 0,
                        playable_count: 0,
                        with_genre_count: 0,
                        latency_ms: t0.elapsed().as_millis(),
                        api_requests: reqs,
                        error: Some(e.to_string()),
                    }),
                }
            }

            println!("YANDEX_LIVE_VALIDATION={}", serde_json::to_string(&probes).unwrap());
        });
    }
}
