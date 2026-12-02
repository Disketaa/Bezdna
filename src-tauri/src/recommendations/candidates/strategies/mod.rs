//! Modular Candidate Strategies for Candidate Engine.

pub mod artist_catalog;
pub mod artist_radio;
pub mod genre_radio;
pub mod new_releases;
pub mod personal_wave;
pub mod similar_artists;
pub mod track_radio;

use async_trait::async_trait;

use crate::recommendations::candidates::expansion::ExpandedArtist;
use crate::recommendations::candidates::pool::{PooledCandidate, ProfileAffinityLink};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::models::{
    ArtistIdentity, CandidateOrigin, CandidateSourceKind, RecommendationCandidate, TrackIdentity,
};
use crate::recommendations::providers::{ProviderCapabilities, RegisteredProvider};

#[derive(Debug, Clone)]
pub struct StrategyContext {
    pub session_id: String,
    pub seed_tracks: Vec<(String, String)>, // (provider_track_id, label)
    pub seed_artists: Vec<(ArtistIdentity, ProfileAffinityLink)>,
    pub seed_genres: Vec<(String, String)>, // (genre, matched_via)
    pub expanded_artists: Vec<ExpandedArtist>,
    pub now: i64,
}

pub struct StrategyOutput {
    pub candidates: Vec<PooledCandidate>,
    pub api_requests: usize,
}

#[async_trait]
pub trait CandidateStrategy: Send + Sync {
    fn name(&self) -> &'static str;
    fn default_share(&self) -> f64;
    fn is_supported(&self, caps: &ProviderCapabilities) -> bool;
    fn cache_key(&self, ctx: &StrategyContext) -> Option<String>;

    async fn execute(
        &self,
        provider: &RegisteredProvider,
        ctx: &StrategyContext,
        limit: usize,
    ) -> Result<StrategyOutput, RecommendationError>;
}

pub fn wrap_candidates(
    raw: Vec<RecommendationCandidate>,
    seed_label: Option<String>,
    profile_link: Option<ProfileAffinityLink>,
    now: i64,
) -> Vec<PooledCandidate> {
    raw.into_iter()
        .enumerate()
        .map(|(rank, c)| PooledCandidate {
            track: c.track,
            primary_origin: c.origin.clone(),
            all_origins: std::iter::once(c.origin).chain(c.extra_origins).collect(),
            seed_label: seed_label.clone(),
            fetched_at: now,
            source_rank: rank,
            profile_link: profile_link.clone(),
            playable: c.playable,
            cache_hit: false,
        })
        .collect()
}

pub fn wrap_tracks(
    tracks: Vec<TrackIdentity>,
    provider_id: &str,
    source_kind: CandidateSourceKind,
    seed_ref: Option<String>,
    seed_label: Option<String>,
    profile_link: Option<ProfileAffinityLink>,
    now: i64,
) -> Vec<PooledCandidate> {
    tracks
        .into_iter()
        .enumerate()
        .map(|(rank, track)| {
            let origin = CandidateOrigin {
                provider: provider_id.to_string(),
                source_kind,
                station_id: None,
                seed_ref: seed_ref.clone(),
                raw_score: None,
            };
            PooledCandidate {
                track,
                primary_origin: origin.clone(),
                all_origins: vec![origin],
                seed_label: seed_label.clone(),
                fetched_at: now,
                source_rank: rank,
                profile_link: profile_link.clone(),
                playable: true,
                cache_hit: false,
            }
        })
        .collect()
}
