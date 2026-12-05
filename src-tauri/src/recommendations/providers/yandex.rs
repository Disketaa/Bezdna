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
use crate::sources::yandex::{RotorSeed, YandexSource};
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

    fn genre_station_id(genre: &str) -> Option<&'static str> {
        match crate::genre::normalize_genre(genre)?.as_str() {
            "Electronic" => Some("electronic"),
            _ => None,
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

    async fn russian_radio(
        &self,
        seed: RotorSeed<'_>,
        id: &str,
        kind: CandidateSourceKind,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        let page = self
            .source
            .rotor_session_new(seed)
            .await
            .map_err(|e| self.map_err(e))?;
        Ok(page
            .tracks
            .into_iter()
            .take(limit)
            .map(|track| {
                let playable = track.playable;
                let mut candidate = make_candidate(
                    TrackIdentity::from_source_track(&track, YANDEX_PROVIDER_ID),
                    YANDEX_PROVIDER_ID,
                    kind,
                    None,
                    Some(id.to_string()),
                    playable,
                );
                candidate.origin.requested_language_constraint =
                    Some(crate::recommendations::models::RetrievalLanguageConstraint::Russian);
                candidate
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

    async fn get_new_releases(
        &self,
        limit: usize,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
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

    async fn artist_monthly_listeners(
        &self,
        external_artist_id: &str,
    ) -> Result<Option<u64>, RecommendationError> {
        let raw_id = strip_provider_prefix(external_artist_id, "ym:");
        self.source
            .artist_monthly_listeners(raw_id)
            .await
            .map_err(|e| self.map_err(e))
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

    fn genre_radio_station_id(&self, normalized_genre: &str) -> Option<String> {
        Self::genre_station_id(normalized_genre).map(str::to_string)
    }

    fn supports_russian_radio(&self) -> bool {
        true
    }

    async fn russian_track_radio(
        &self,
        id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.russian_radio(
            RotorSeed::Track(id),
            id,
            CandidateSourceKind::TrackRadio,
            limit,
        )
        .await
    }

    async fn russian_artist_radio(
        &self,
        id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.russian_radio(
            RotorSeed::Artist(strip_provider_prefix(id, "ym:")),
            id,
            CandidateSourceKind::ArtistRadio,
            limit,
        )
        .await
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
        if genre.trim().is_empty() {
            return Err(RecommendationError::InvalidSeed(
                "genre cannot be empty".into(),
            ));
        }
        let Some(normalized) = crate::genre::normalize_genre(genre) else {
            tracing::debug!(genre, "skipping Yandex Genre Radio for unrecognized genre");
            return Ok(Vec::new());
        };
        let Some(station_genre_id) = Self::genre_station_id(&normalized) else {
            tracing::debug!(genre = %normalized, "skipping unsupported Yandex Genre Radio genre");
            return Ok(Vec::new());
        };
        let station = format!("genre:{station_genre_id}");
        self.rotor_candidates(
            &station,
            CandidateSourceKind::GenreRadio,
            Some(station_genre_id.to_string()),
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
mod tests {
    use super::*;

    #[test]
    fn yandex_genre_radio_requires_a_confirmed_station_mapping() {
        assert_eq!(
            crate::genre::normalize_genre("Video Game").as_deref(),
            Some("Video Game")
        );
        assert_eq!(
            YandexRecommendationProvider::genre_station_id("video game"),
            None
        );
        assert_eq!(
            YandexRecommendationProvider::genre_station_id("Breakcore"),
            None
        );
        assert_eq!(
            YandexRecommendationProvider::genre_station_id("Electronic"),
            Some("electronic")
        );

        let capabilities = YandexRecommendationProvider::capabilities_static();
        assert!(capabilities.track_radio);
        assert!(capabilities.artist_radio);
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

            let seed_tracks = prov
                .search_tracks("Boards of Canada", 3)
                .await
                .unwrap_or_default();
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
                            let unique: HashSet<_> = cands
                                .iter()
                                .map(|c| c.track.canonical_key.clone())
                                .collect();
                            let playable = cands.iter().filter(|c| c.playable).count();
                            let genres =
                                cands.iter().filter(|c| !c.track.genres.is_empty()).count();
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
                (
                    "artist_popular_tracks",
                    prov.get_artist_popular(&seed_artist_id).await,
                ),
                (
                    "artist_discography",
                    prov.get_artist_discography(&seed_artist_id).await,
                ),
                ("new_releases", prov.get_new_releases(20).await),
            ] {
                let t0 = Instant::now();
                let reqs = if name == "artist_popular_tracks" {
                    1
                } else {
                    6
                };
                match fut_res {
                    Ok(tr) => {
                        let unique: HashSet<_> =
                            tr.iter().map(|t| t.canonical_key.clone()).collect();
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

            println!(
                "YANDEX_LIVE_VALIDATION={}",
                serde_json::to_string(&probes).unwrap()
            );
        });
    }

    #[derive(serde::Serialize)]
    struct ArtistProbe {
        query: &'static str,
        artist_id: String,
        similar_ok: bool,
        similar_count: usize,
        popular_ok: bool,
        popular_count: usize,
        disco_ok: bool,
        disco_count: usize,
    }

    #[derive(serde::Serialize)]
    struct LivePoolSummary {
        artist_probes: Vec<ArtistProbe>,
        pool_size: usize,
        unique_tracks: usize,
        unique_artists: usize,
        reported_requests: usize,
        pool_latency_ms: u128,
        degraded: bool,
        contributions: Vec<crate::recommendations::candidates::diagnostics::SourceContribution>,
    }

    #[test]
    #[ignore = "requires Yandex Music credentials and network access"]
    fn live_validate_10_artists_and_full_pool() {
        use crate::recommendations::candidates::expansion::ArtistExpansionConfig;
        use crate::recommendations::candidates::{CandidateEngine, SchedulerConfig};
        use crate::recommendations::config::RecommendationEngineConfig;
        use crate::recommendations::intelligence::ListeningIntelligenceEngine;
        use crate::recommendations::listening::{
            InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
        };
        use crate::recommendations::providers::RegisteredProvider;
        use std::sync::atomic::AtomicBool;

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let source = Arc::new(YandexSource::new().expect("yandex source"));
            let prov = Arc::new(YandexRecommendationProvider::new(source));

            let queries = [
                "Boards of Canada",
                "Aphex Twin",
                "Radiohead",
                "Portishead",
                "Deftones",
                "Massive Attack",
                "Burial",
                "Nils Frahm",
                "Bicep",
                "Daft Punk",
            ];
            let mut artist_probes = Vec::new();
            let mut seed_track_opt = None;
            let mut intel = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
            let now = crate::db::now_epoch();

            for (idx, q) in queries.iter().enumerate() {
                let tracks = prov.search_tracks(q, 3).await.unwrap_or_default();
                let Some(first) = tracks.first() else {
                    continue;
                };
                if seed_track_opt.is_none() {
                    if let Some(tid) = first.provider_track_id(YANDEX_PROVIDER_ID) {
                        seed_track_opt = Some((
                            tid.to_string(),
                            format!("{} - {}", first.primary_artist_name(), first.title),
                        ));
                    }
                }
                let aid = first
                    .artists
                    .first()
                    .and_then(|a| a.external_refs.first())
                    .map(|r| r.external_id.clone())
                    .unwrap_or_default();
                if aid.is_empty() {
                    continue;
                }
                if idx < 2 {
                    intel.ingest_event(
                        RichListeningEvent {
                            playback_id: Some(format!("live-pb-{idx}")),
                            event_id: format!("live-evt-{idx}"),
                            kind: ListeningEventKind::PlaybackEnd,
                            artists: first.artists.clone(),
                            track: first.clone(),
                            origin: PlaybackOrigin::ManualSearch,
                            session_id: None,
                            started_at: now - 200,
                            ended_at: now - 10,
                            actual_listened_ms: 180_000,
                            duration_ms: 190_000,
                            completion_ratio: 0.95,
                            interruption: InterruptionReason::None,
                        },
                        now,
                    );
                }

                let sim = prov.get_similar_artists(&aid).await;
                let pop = prov.get_artist_popular(&aid).await;
                let disco = prov.get_artist_discography(&aid).await;
                artist_probes.push(ArtistProbe {
                    query: q,
                    artist_id: aid,
                    similar_ok: sim.is_ok(),
                    similar_count: sim.map(|v| v.len()).unwrap_or(0),
                    popular_ok: pop.is_ok(),
                    popular_count: pop.map(|v| v.len()).unwrap_or(0),
                    disco_ok: disco.is_ok(),
                    disco_count: disco.map(|v| v.len()).unwrap_or(0),
                });
            }

            let reg = Arc::new(RegisteredProvider {
                id: YANDEX_PROVIDER_ID,
                enabled: true,
                catalog: prov.clone(),
                recommendations: prov.clone(),
                resolver: prov.clone(),
            });
            let ce = CandidateEngine::new(
                SchedulerConfig {
                    target_pool_size: 150,
                    max_concurrency: 4,
                    request_budget: 25,
                    per_request_timeout_ms: 8_000,
                },
                ArtistExpansionConfig::default(),
            );
            let cancel = Arc::new(AtomicBool::new(false));
            let t0 = Instant::now();
            let (pool, diag) = ce
                .generate_pool(
                    reg,
                    &intel.snapshot(),
                    seed_track_opt,
                    Some("electronic".into()),
                    "live-pool-test".into(),
                    now,
                    &cancel,
                )
                .await;
            let pool_latency_ms = t0.elapsed().as_millis();

            let summary = LivePoolSummary {
                artist_probes,
                pool_size: pool.items.len(),
                unique_tracks: diag.unique_track_count,
                unique_artists: diag.unique_artist_count,
                reported_requests: diag.total_api_requests,
                pool_latency_ms,
                degraded: diag.degraded,
                contributions: diag.contributions,
            };
            println!(
                "YANDEX_LIVE_POOL={}",
                serde_json::to_string(&summary).unwrap()
            );
        });
    }
}
