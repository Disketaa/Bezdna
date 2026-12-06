use async_trait::async_trait;

use crate::recommendations::candidates::strategies::{
    wrap_tracks, CandidateStrategy, StrategyContext, StrategyOutput,
};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::models::CandidateSourceKind;
use crate::recommendations::providers::{ProviderCapabilities, RegisteredProvider};

pub struct NewReleasesStrategy;

#[async_trait]
impl CandidateStrategy for NewReleasesStrategy {
    fn name(&self) -> &'static str {
        "new_releases"
    }

    fn default_share(&self) -> f64 {
        0.05
    }

    fn is_supported(&self, caps: &ProviderCapabilities) -> bool {
        caps.new_releases
    }

    fn cache_key(&self, _ctx: &StrategyContext) -> Option<String> {
        Some("strat:new_releases".to_string())
    }

    fn target_scopes(&self, _ctx: &StrategyContext, _provider_id: &str) -> Vec<String> {
        vec!["new_releases".to_string()]
    }

    fn all_scopes_exhausted(&self, ctx: &StrategyContext, _provider_id: &str) -> bool {
        ctx.adaptation.exhausted_scopes.contains("new_releases")
    }

    async fn execute(
        &self,
        provider: &RegisteredProvider,
        ctx: &StrategyContext,
        limit: usize,
    ) -> Result<StrategyOutput, RecommendationError> {
        let tracks = provider.catalog.get_new_releases(limit).await?;
        Ok(StrategyOutput {
            candidates: wrap_tracks(
                tracks,
                provider.id,
                CandidateSourceKind::NewReleases,
                None,
                Some("New Releases".into()),
                None,
                ctx.now,
            ),
            api_requests: 1,
            error: None,
        })
    }
}
