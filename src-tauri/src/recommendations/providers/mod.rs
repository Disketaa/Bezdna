//! Provider traits and capability descriptors for the Bezdna Recommendation Engine.
//!
//! Separates Catalog Provider, Recommendation Candidate Provider, and Track Resolver
//! so the core engine never depends on a specific music service (Yandex, Audius,
//! Audiomack, SoundCloud, or offline Mock providers).

pub mod mock;
pub mod yandex;

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::recommendations::error::RecommendationError;
use crate::recommendations::models::{
    ArtistIdentity, BezdnaTrackId, CandidateOrigin, CandidateSourceKind, RecommendationCandidate,
    TrackIdentity,
};
use crate::sources::StreamInfo;

/** Capability flags advertised by a provider so the engine knows which
candidate & catalog operations are supported at runtime. */
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProviderCapabilities {
    pub personal_wave: bool,
    pub track_radio: bool,
    pub artist_radio: bool,
    pub genre_radio: bool,
    pub similar_artists: bool,
    pub artist_popular_tracks: bool,
    pub artist_discography: bool,
    pub new_releases: bool,
    pub catalog_search: bool,
    pub stream_resolve: bool,
}

impl ProviderCapabilities {
    pub fn supports(&self, kind: CandidateSourceKind) -> bool {
        match kind {
            CandidateSourceKind::PersonalWave => self.personal_wave,
            CandidateSourceKind::TrackRadio => self.track_radio,
            CandidateSourceKind::ArtistRadio => self.artist_radio,
            CandidateSourceKind::GenreRadio => self.genre_radio,
            CandidateSourceKind::SimilarArtists => self.similar_artists,
            CandidateSourceKind::ArtistPopular => self.artist_popular_tracks,
            CandidateSourceKind::ArtistDiscography => self.artist_discography,
            CandidateSourceKind::NewReleases => self.new_releases,
            CandidateSourceKind::CatalogSearch => self.catalog_search,
            CandidateSourceKind::ExternalRecommendation | CandidateSourceKind::Mock => true,
        }
    }
}

/** A provider may opt into paginated artist catalog retrieval. */
#[derive(Debug)]
pub enum CatalogPage<T> {
    Unsupported,
    Page {
        items: T,
        next_cursor: Option<String>,
    },
}

/** Search and metadata lookup in a music catalog. */
#[async_trait]
pub trait CatalogProvider: Send + Sync {
    fn provider_id(&self) -> &'static str;
    fn capabilities(&self) -> ProviderCapabilities;

    async fn search_tracks(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<TrackIdentity>, RecommendationError>;

    async fn get_track(
        &self,
        external_track_id: &str,
    ) -> Result<Option<TrackIdentity>, RecommendationError>;

    async fn get_artist_popular(
        &self,
        external_artist_id: &str,
    ) -> Result<Vec<TrackIdentity>, RecommendationError>;

    async fn get_artist_discography(
        &self,
        external_artist_id: &str,
    ) -> Result<Vec<TrackIdentity>, RecommendationError>;

    /** Fetch at most `limit` discography tracks. `None` starts a traversal;
    subsequent cursors are opaque and valid only for the same provider and artist.
    Ordering and cursor stability across catalog mutations are provider-defined.
    A missing next cursor means exhaustion, even when the page is full or empty.
    `limit` must be positive. Provider failures are returned as errors. */
    async fn get_artist_discography_page(
        &self,
        _external_artist_id: &str,
        _cursor: Option<&str>,
        _limit: usize,
    ) -> Result<CatalogPage<Vec<TrackIdentity>>, RecommendationError> {
        Ok(CatalogPage::Unsupported)
    }

    async fn get_similar_artists(
        &self,
        external_artist_id: &str,
    ) -> Result<Vec<ArtistIdentity>, RecommendationError>;

    async fn get_new_releases(
        &self,
        limit: usize,
    ) -> Result<Vec<TrackIdentity>, RecommendationError>;

    /** Monthly listeners for an artist from the provider's stats endpoint.
    Returns `None` when popularity is unknown — treated as neutral in ranking. */
    async fn artist_monthly_listeners(
        &self,
        external_artist_id: &str,
    ) -> Result<Option<u64>, RecommendationError> {
        let _ = external_artist_id;
        Ok(None)
    }
}

/** Candidate generation from recommendation feeds, stations, and waves. */
#[async_trait]
pub trait RecommendationCandidateProvider: Send + Sync {
    fn provider_id(&self) -> &'static str;
    fn capabilities(&self) -> ProviderCapabilities;

    fn genre_radio_station_id(&self, _normalized_genre: &str) -> Option<String> {
        None
    }

    /** Constrained calls must issue at most one HTTP request and never fall back. */
    fn supports_russian_radio(&self) -> bool {
        false
    }

    /** True when delegated calls are counted by the recovery budget wrapper. */
    fn call_budget_instrumented(&self) -> bool {
        false
    }

    async fn russian_track_radio(
        &self,
        _id: &str,
        _limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        Err(RecommendationError::InvalidSeed(
            "language-constrained radio unsupported".into(),
        ))
    }

    async fn russian_artist_radio(
        &self,
        _id: &str,
        _limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
        Err(RecommendationError::InvalidSeed(
            "language-constrained radio unsupported".into(),
        ))
    }

    async fn personal_wave(
        &self,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError>;

    async fn track_radio(
        &self,
        external_track_id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError>;

    async fn artist_radio(
        &self,
        external_artist_id: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError>;

    async fn genre_radio(
        &self,
        genre: &str,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, RecommendationError>;
}

/** Resolves a provider track identifier into a playable stream URL. */
#[async_trait]
pub trait TrackResolver: Send + Sync {
    fn provider_id(&self) -> &'static str;

    async fn resolve_stream(
        &self,
        external_track_id: &str,
    ) -> Result<StreamInfo, RecommendationError>;
}

/** Combined bundle for a registered provider so the engine can wire catalog,
candidate generation, and playback resolution uniformly. */
#[derive(Clone)]
pub struct RegisteredProvider {
    pub id: &'static str,
    pub enabled: bool,
    pub catalog: Arc<dyn CatalogProvider>,
    pub recommendations: Arc<dyn RecommendationCandidateProvider>,
    pub resolver: Arc<dyn TrackResolver>,
}

pub fn make_candidate(
    track: TrackIdentity,
    provider: &str,
    source_kind: CandidateSourceKind,
    station_id: Option<String>,
    seed_ref: Option<String>,
    playable: bool,
) -> RecommendationCandidate {
    RecommendationCandidate {
        track,
        origin: CandidateOrigin {
            provider: provider.to_string(),
            source_kind,
            station_id,
            seed_ref,
            raw_score: None,
            requested_language_constraint: None,
        },
        extra_origins: Vec::new(),
        playable,
        popularity_score: None,
    }
}

pub fn strip_provider_prefix<'a>(external_id: &'a str, prefix: &str) -> &'a str {
    external_id.strip_prefix(prefix).unwrap_or(external_id)
}

pub fn bezdna_id_to_external(id: &BezdnaTrackId, provider: &str) -> Option<String> {
    let prefix = format!("bzd:track:{provider}:");
    id.0.strip_prefix(&prefix).map(str::to_string)
}
