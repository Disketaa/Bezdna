use async_trait::async_trait;

use crate::recommendations::candidates::strategies::{
    wrap_candidates, CandidateStrategy, StrategyContext, StrategyOutput,
};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::providers::{ProviderCapabilities, RegisteredProvider};

pub struct TrackRadioStrategy;

#[async_trait]
impl CandidateStrategy for TrackRadioStrategy {
    fn name(&self) -> &'static str {
        "track_radio"
    }

    fn default_share(&self) -> f64 {
        0.20
    }

    fn is_supported(&self, caps: &ProviderCapabilities) -> bool {
        caps.track_radio
    }

    fn cache_key(&self, ctx: &StrategyContext) -> Option<String> {
        ctx.seed_tracks
            .first()
            .map(|(id, _)| format!("strat:track_radio:{id}"))
    }

    async fn execute(
        &self,
        provider: &RegisteredProvider,
        ctx: &StrategyContext,
        limit: usize,
    ) -> Result<StrategyOutput, RecommendationError> {
        let Some((seed_id, label)) = ctx.seed_tracks.first() else {
            return Ok(StrategyOutput {
                candidates: Vec::new(),
                api_requests: 0,
            });
        };
        let cands = provider.recommendations.track_radio(seed_id, limit).await?;
        Ok(StrategyOutput {
            candidates: wrap_candidates(cands, Some(label.clone()), None, ctx.now),
            api_requests: 1,
        })
    }
}
