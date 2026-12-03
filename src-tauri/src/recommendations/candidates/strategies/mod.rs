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

fn artist_seed_cache_key(seeds: &[(ArtistIdentity, ProfileAffinityLink)]) -> Option<String> {
    if seeds.is_empty() {
        return None;
    }
    let inputs: Vec<_> = seeds
        .iter()
        .map(|(artist, link)| {
            (
                artist,
                link.long_term_affinity.to_bits(),
                link.short_term_affinity.to_bits(),
                link.session_affinity.to_bits(),
                &link.matched_via,
            )
        })
        .collect();
    serde_json::to_string(&inputs).ok()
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

#[cfg(test)]
mod cache_key_tests {
    use super::*;
    use crate::recommendations::candidates::expansion::{
        ArtistEdgeProof, ArtistNodeRole, ExpandedArtist,
    };
    use crate::recommendations::candidates::strategies::artist_catalog::ArtistCatalogStrategy;
    use crate::recommendations::candidates::strategies::artist_radio::ArtistRadioStrategy;
    use crate::recommendations::candidates::strategies::similar_artists::SimilarArtistsStrategy;

    fn context() -> StrategyContext {
        let artist = ArtistIdentity::from_provider("mock", Some("a1"), "Artist");
        StrategyContext {
            session_id: "session".into(),
            seed_tracks: vec![],
            seed_artists: vec![(
                artist.clone(),
                ProfileAffinityLink {
                    long_term_affinity: 0.5,
                    short_term_affinity: 0.0,
                    session_affinity: 0.0,
                    matched_via: "profile".into(),
                    additional_similar_artist_ids: Vec::new(),
                },
            )],
            seed_genres: vec![],
            expanded_artists: vec![ExpandedArtist {
                identity: artist,
                role: ArtistNodeRole::NewArtist,
                artist_affinity: 0.5,
                depth: 1,
                proof: Some(ArtistEdgeProof {
                    from_artist_id: "anchor".into(),
                    relation: "similar_artists".into(),
                    provider: "mock".into(),
                    depth: 1,
                }),
            }],
            now: 1,
        }
    }

    #[test]
    fn artist_keys_include_all_consumed_seeds_and_affinities() {
        let original = context();
        for strategy in [
            &ArtistCatalogStrategy as &dyn CandidateStrategy,
            &ArtistRadioStrategy,
        ] {
            let key = strategy.cache_key(&original).unwrap();
            assert_eq!(Some(key.clone()), strategy.cache_key(&original));
            let mut changed = original.clone();
            changed.seed_artists[0].1.long_term_affinity = 0.75;
            assert_ne!(Some(key.clone()), strategy.cache_key(&changed));
            changed = original.clone();
            changed.seed_artists[0].0.external_refs[0].provider = "other".into();
            assert_ne!(Some(key), strategy.cache_key(&changed));
        }
        let mut changed = original.clone();
        changed.seed_artists.push(changed.seed_artists[0].clone());
        assert_ne!(
            ArtistRadioStrategy.cache_key(&original),
            ArtistRadioStrategy.cache_key(&changed)
        );
        assert_eq!(
            ArtistCatalogStrategy.cache_key(&original),
            ArtistCatalogStrategy.cache_key(&changed)
        );
    }

    #[test]
    fn similar_artist_key_includes_proof_affinity_and_order() {
        let original = context();
        let key = SimilarArtistsStrategy.cache_key(&original).unwrap();
        let mut changed = original.clone();
        changed.expanded_artists[0]
            .proof
            .as_mut()
            .unwrap()
            .from_artist_id = "other".into();
        assert_ne!(
            Some(key.clone()),
            SimilarArtistsStrategy.cache_key(&changed)
        );
        changed = original.clone();
        changed.expanded_artists[0].artist_affinity = 0.25;
        assert_ne!(
            Some(key.clone()),
            SimilarArtistsStrategy.cache_key(&changed)
        );
        changed = original.clone();
        let mut second = changed.expanded_artists[0].clone();
        second.identity = ArtistIdentity::from_provider("mock", Some("a2"), "Other");
        changed.expanded_artists.push(second);
        let forward = SimilarArtistsStrategy.cache_key(&changed);
        changed.expanded_artists.reverse();
        assert_ne!(forward, SimilarArtistsStrategy.cache_key(&changed));
        assert_eq!(Some(key), SimilarArtistsStrategy.cache_key(&original));
    }
}
