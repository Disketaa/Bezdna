use async_trait::async_trait;

use crate::recommendations::candidates::strategies::{
    constrained_radio_with_fallback, wrap_candidates, CandidateStrategy, RadioSeed,
    StrategyContext, StrategyOutput,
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
            .map(|(id, _)| format!("strat:track_radio:{}:{id}", ctx.russian_radio))
    }

    fn cacheable(&self, _ctx: &StrategyContext, output: &StrategyOutput) -> bool {
        output.error.is_none()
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
                error: None,
            });
        };
        let (cands, api_requests, error) = if ctx.russian_radio {
            let (items, requests, error, _) = constrained_radio_with_fallback(
                provider.recommendations.as_ref(),
                RadioSeed::Track(seed_id),
                limit,
            )
            .await;
            (items, requests, error)
        } else {
            (
                provider.recommendations.track_radio(seed_id, limit).await?,
                1,
                None,
            )
        };
        Ok(StrategyOutput {
            candidates: wrap_candidates(cands, Some(label.clone()), None, ctx.now),
            api_requests,
            error,
        })
    }
}
