use async_trait::async_trait;

use crate::recommendations::candidates::strategies::{
    wrap_tracks, CandidateStrategy, StrategyContext, StrategyOutput,
};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::models::CandidateSourceKind;
use crate::recommendations::providers::{ProviderCapabilities, RegisteredProvider};

pub struct ArtistCatalogStrategy;

#[async_trait]
impl CandidateStrategy for ArtistCatalogStrategy {
    fn name(&self) -> &'static str {
        "artist_catalog"
    }

    fn default_share(&self) -> f64 {
        0.10
    }

    fn is_supported(&self, caps: &ProviderCapabilities) -> bool {
        caps.artist_popular_tracks || caps.artist_discography
    }

    fn cache_key(&self, ctx: &StrategyContext) -> Option<String> {
        ctx.seed_artists.first().and_then(|(a, _)| {
            a.external_refs
                .first()
                .map(|r| format!("strat:artist_catalog:{}:{}", r.provider, r.external_id))
        })
    }

    async fn execute(
        &self,
        provider: &RegisteredProvider,
        ctx: &StrategyContext,
        limit: usize,
    ) -> Result<StrategyOutput, RecommendationError> {
        let Some((artist, link)) = ctx.seed_artists.first() else {
            return Ok(StrategyOutput {
                candidates: Vec::new(),
                api_requests: 0,
            });
        };
        let Some(ext) = artist
            .external_refs
            .iter()
            .find(|r| r.provider == provider.id)
        else {
            return Ok(StrategyOutput {
                candidates: Vec::new(),
                api_requests: 0,
            });
        };

        let tracks = if provider.catalog.capabilities().artist_popular_tracks {
            provider
                .catalog
                .get_artist_popular(&ext.external_id)
                .await?
        } else {
            provider
                .catalog
                .get_artist_discography(&ext.external_id)
                .await?
        };
        let mut wrapped = wrap_tracks(
            tracks,
            provider.id,
            CandidateSourceKind::ArtistPopular,
            Some(ext.external_id.clone()),
            Some(artist.name.clone()),
            Some(link.clone()),
            ctx.now,
        );
        wrapped.truncate(limit);
        Ok(StrategyOutput {
            candidates: wrapped,
            api_requests: 1,
        })
    }
}
