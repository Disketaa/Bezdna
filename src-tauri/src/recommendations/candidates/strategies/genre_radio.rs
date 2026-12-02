use async_trait::async_trait;

use crate::recommendations::candidates::strategies::{
    wrap_candidates, CandidateStrategy, StrategyContext, StrategyOutput,
};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::providers::{ProviderCapabilities, RegisteredProvider};

pub struct GenreRadioStrategy;

#[async_trait]
impl CandidateStrategy for GenreRadioStrategy {
    fn name(&self) -> &'static str {
        "genre_radio"
    }

    fn default_share(&self) -> f64 {
        0.10
    }

    fn is_supported(&self, caps: &ProviderCapabilities) -> bool {
        caps.genre_radio
    }

    fn cache_key(&self, ctx: &StrategyContext) -> Option<String> {
        ctx.seed_genres
            .first()
            .filter(|(g, _)| !g.trim().is_empty())
            .map(|(g, _)| format!("strat:genre_radio:{}", g.to_lowercase()))
    }

    async fn execute(
        &self,
        provider: &RegisteredProvider,
        ctx: &StrategyContext,
        limit: usize,
    ) -> Result<StrategyOutput, RecommendationError> {
        let Some((genre, _)) = ctx
            .seed_genres
            .first()
            .filter(|(g, _)| !g.trim().is_empty())
        else {
            return Ok(StrategyOutput {
                candidates: Vec::new(),
                api_requests: 0,
            });
        };
        let cands = provider.recommendations.genre_radio(genre, limit).await?;
        Ok(StrategyOutput {
            candidates: wrap_candidates(cands, Some(genre.to_string()), None, ctx.now),
            api_requests: 1,
        })
    }
}
