use async_trait::async_trait;

use crate::recommendations::candidates::expansion::ArtistNodeRole;
use crate::recommendations::candidates::pool::ProfileAffinityLink;
use crate::recommendations::candidates::strategies::{
    wrap_tracks, CandidateStrategy, StrategyContext, StrategyOutput,
};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::models::CandidateSourceKind;
use crate::recommendations::providers::{ProviderCapabilities, RegisteredProvider};

pub struct SimilarArtistsStrategy;

#[async_trait]
impl CandidateStrategy for SimilarArtistsStrategy {
    fn name(&self) -> &'static str {
        "similar_artists"
    }

    fn default_share(&self) -> f64 {
        0.20
    }

    fn is_supported(&self, caps: &ProviderCapabilities) -> bool {
        caps.similar_artists && caps.artist_popular_tracks
    }

    fn cache_key(&self, ctx: &StrategyContext) -> Option<String> {
        ctx.expanded_artists.first().map(|a| {
            format!(
                "strat:similar_artists:{}:{}",
                a.identity.id.0,
                ctx.expanded_artists.len()
            )
        })
    }

    async fn execute(
        &self,
        provider: &RegisteredProvider,
        ctx: &StrategyContext,
        limit: usize,
    ) -> Result<StrategyOutput, RecommendationError> {
        let mut all = Vec::new();
        let mut reqs = 0;

        let similar_nodes: Vec<_> = ctx
            .expanded_artists
            .iter()
            .filter(|a| !matches!(a.role, ArtistNodeRole::SeedArtist))
            .take(4)
            .collect();

        for node in similar_nodes {
            if all.len() >= limit {
                break;
            }
            let Some(ext) = node
                .identity
                .external_refs
                .iter()
                .find(|r| r.provider == provider.id)
            else {
                continue;
            };
            reqs += 1;
            if let Ok(tracks) = provider.catalog.get_artist_popular(&ext.external_id).await {
                let link = ProfileAffinityLink {
                    long_term_affinity: node.artist_affinity,
                    short_term_affinity: 0.0,
                    session_affinity: 0.0,
                    matched_via: node
                        .proof
                        .as_ref()
                        .map(|p| format!("{}:{}", p.relation, p.from_artist_id))
                        .unwrap_or_else(|| "similar_artists".into()),
                };
                all.extend(wrap_tracks(
                    tracks,
                    provider.id,
                    CandidateSourceKind::SimilarArtists,
                    Some(ext.external_id.clone()),
                    Some(node.identity.name.clone()),
                    Some(link),
                    ctx.now,
                ));
            }
        }

        all.truncate(limit);
        Ok(StrategyOutput {
            candidates: all,
            api_requests: reqs,
        })
    }
}
