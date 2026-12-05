/*! Offline deterministic mock provider for unit tests and benchmarks. */

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;

use crate::recommendations::error::RecommendationError;
use crate::recommendations::models::{
    ArtistIdentity, CandidateSourceKind, RecommendationCandidate, TrackIdentity,
};
use crate::recommendations::providers::{
    make_candidate, CatalogPage, CatalogProvider, ProviderCapabilities,
    RecommendationCandidateProvider, TrackResolver,
};
use crate::sources::StreamInfo;

pub const MOCK_PROVIDER_ID: &str = "mock";

pub struct MockMusicProvider {
    pub tracks: Vec<TrackIdentity>,
    pub artists: Vec<ArtistIdentity>,
    pub capabilities: ProviderCapabilities,
    pub fail_next: AtomicBool,
    pub api_requests: AtomicUsize,
}

impl MockMusicProvider {
    pub fn new(tracks: Vec<TrackIdentity>, artists: Vec<ArtistIdentity>) -> Self {
        Self {
            tracks,
            artists,
            capabilities: ProviderCapabilities {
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
            },
            fail_next: AtomicBool::new(false),
            api_requests: AtomicUsize::new(0),
        }
    }

    pub fn request_count(&self) -> usize {
        self.api_requests.load(Ordering::Relaxed)
    }

    pub fn set_fail_next(&self, fail: bool) {
        self.fail_next.store(fail, Ordering::Release);
    }

    fn record_call(&self) -> Result<(), RecommendationError> {
        self.api_requests.fetch_add(1, Ordering::Relaxed);
        if self.fail_next.swap(false, Ordering::AcqRel) {
            return Err(RecommendationError::ProviderUnavailable {
                provider: MOCK_PROVIDER_ID.to_string(),
                message: "simulated provider failure".to_string(),
            });
        }
        Ok(())
    }
}

#[async_trait]
impl CatalogProvider for MockMusicProvider {
    fn provider_id(&self) -> &'static str {
        MOCK_PROVIDER_ID
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities
    }

    async fn search_tracks(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        self.record_call()?;
        let q = query.to_lowercase();
        Ok(self
            .tracks
            .iter()
            .filter(|t| {
                t.title.to_lowercase().contains(&q)
                    || t.primary_artist_name().to_lowercase().contains(&q)
                    || t.genres.iter().any(|g| g.to_lowercase().contains(&q))
            })
            .take(limit)
            .cloned()
            .collect())
    }

    async fn get_track(
        &self,
        external_track_id: &str,
    ) -> Result<Option<TrackIdentity>, RecommendationError> {
        self.record_call()?;
        Ok(self
            .tracks
            .iter()
            .find(|t| {
                t.provider_track_id(MOCK_PROVIDER_ID) == Some(external_track_id)
                    || t.id.0 == external_track_id
            })
            .cloned())
    }

    async fn get_artist_popular(
        &self,
        external_artist_id: &str,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        self.record_call()?;
        Ok(self
            .tracks
            .iter()
            .filter(|t| {
                t.artists.iter().any(|a| {
                    a.external_refs
                        .iter()
                        .any(|r| r.external_id == external_artist_id)
                        || a.id.0 == external_artist_id
                })
            })
            .cloned()
            .collect())
    }

    async fn get_artist_discography(
        &self,
        external_artist_id: &str,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        self.get_artist_popular(external_artist_id).await
    }

    async fn get_artist_discography_page(
        &self,
        external_artist_id: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<CatalogPage<Vec<TrackIdentity>>, RecommendationError> {
        if limit == 0 {
            return Err(RecommendationError::InvalidSeed(
                "page limit must be positive".into(),
            ));
        }
        let offset = match cursor {
            None => 0,
            Some(value) => value.parse::<usize>().map_err(|_| {
                RecommendationError::InvalidSeed("invalid mock catalog cursor".into())
            })?,
        };
        self.record_call()?;
        let mut matches = self
            .tracks
            .iter()
            .filter(|t| {
                t.artists.iter().any(|a| {
                    a.external_refs
                        .iter()
                        .any(|r| r.external_id == external_artist_id)
                        || a.id.0 == external_artist_id
                })
            })
            .skip(offset);
        let items: Vec<_> = matches.by_ref().take(limit).cloned().collect();
        let next_cursor = if matches.next().is_some() {
            Some((offset + items.len()).to_string())
        } else {
            None
        };
        Ok(CatalogPage::Page { items, next_cursor })
    }

    async fn get_similar_artists(
        &self,
        external_artist_id: &str,
    ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
        self.record_call()?;
        Ok(self
            .artists
            .iter()
            .filter(|a| {
                !a.external_refs
                    .iter()
                    .any(|r| r.external_id == external_artist_id)
                    && a.id.0 != external_artist_id
            })
            .take(5)
            .cloned()
            .collect())
    }

    async fn get_new_releases(
        &self,
        limit: usize,
    ) -> Result<Vec<TrackIdentity>, RecommendationError> {
        self.record_call()?;
        Ok(self.tracks.iter().take(limit).cloned().collect())
    }

    async fn artist_monthly_listeners(
        &self,
        external_artist_id: &str,
    ) -> Result<Option<u64>, RecommendationError> {
        self.record_call()?;
        // Look up the artist's monthly listeners from the track catalog.
        for track in &self.tracks {
            for artist in &track.artists {
                if artist
                    .external_refs
                    .iter()
                    .any(|r| r.external_id == external_artist_id)
                    || artist.id.0 == external_artist_id
                {
                    return Ok(track.monthly_listeners);
                }
            }
        }
        Ok(None)
    }
}

#[async_trait]
impl RecommendationCandidateProvider for MockMusicProvider {
    fn provider_id(&self) -> &'static str {
        MOCK_PROVIDER_ID
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities
    }

    fn genre_radio_station_id(&self, normalized_genre: &str) -> Option<String> {
        let normalized = crate::genre::normalize_genre(normalized_genre)?;
        let supported = self.tracks.iter().any(|track| {
            track
                .genres
                .iter()
                .filter_map(|genre| crate::genre::normalize_genre(genre))
                .any(|genre| genre.eq_ignore_ascii_case(&normalized))
        });
        supported.then(|| normalized.to_lowercase())
    }

    async fn personal_wave(
        &self,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.record_call()?;
        Ok(self
            .tracks
            .iter()
            .take(limit)
            .cloned()
            .map(|t| {
                make_candidate(
                    t,
                    MOCK_PROVIDER_ID,
                    CandidateSourceKind::PersonalWave,
                    Some("mock:wave".into()),
                    None,
                    true,
                )
            })
            .collect())
    }

    async fn track_radio(
        &self,
        external_track_id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.record_call()?;
        Ok(self
            .tracks
            .iter()
            .filter(|t| t.provider_track_id(MOCK_PROVIDER_ID) != Some(external_track_id))
            .take(limit)
            .cloned()
            .map(|t| {
                make_candidate(
                    t,
                    MOCK_PROVIDER_ID,
                    CandidateSourceKind::TrackRadio,
                    Some(format!("mock:track:{external_track_id}")),
                    Some(external_track_id.to_string()),
                    true,
                )
            })
            .collect())
    }

    async fn artist_radio(
        &self,
        external_artist_id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.record_call()?;
        Ok(self
            .tracks
            .iter()
            .take(limit)
            .cloned()
            .map(|t| {
                make_candidate(
                    t,
                    MOCK_PROVIDER_ID,
                    CandidateSourceKind::ArtistRadio,
                    Some(format!("mock:artist:{external_artist_id}")),
                    Some(external_artist_id.to_string()),
                    true,
                )
            })
            .collect())
    }

    async fn genre_radio(
        &self,
        genre: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        self.record_call()?;
        let Some(normalized_genre) = crate::genre::normalize_genre(genre) else {
            return Ok(Vec::new());
        };
        let genre_key = normalized_genre.to_lowercase();
        Ok(self
            .tracks
            .iter()
            .filter(|track| {
                track
                    .genres
                    .iter()
                    .filter_map(|tag| crate::genre::normalize_genre(tag))
                    .any(|tag| tag.eq_ignore_ascii_case(&normalized_genre))
            })
            .take(limit)
            .cloned()
            .map(|t| {
                make_candidate(
                    t,
                    MOCK_PROVIDER_ID,
                    CandidateSourceKind::GenreRadio,
                    Some(format!("mock:genre:{genre_key}")),
                    Some(genre_key.clone()),
                    true,
                )
            })
            .collect())
    }
}

#[async_trait]
impl TrackResolver for MockMusicProvider {
    fn provider_id(&self) -> &'static str {
        MOCK_PROVIDER_ID
    }

    async fn resolve_stream(
        &self,
        external_track_id: &str,
    ) -> Result<StreamInfo, RecommendationError> {
        self.record_call()?;
        Ok(StreamInfo {
            url: format!("https://mock.local/stream/{external_track_id}.mp3"),
            mime: "audio/mpeg".to_string(),
        })
    }
}
