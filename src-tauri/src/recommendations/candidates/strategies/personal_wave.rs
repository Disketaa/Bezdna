use async_trait::async_trait;

use crate::recommendations::candidates::strategies::{
    wrap_candidates, CandidateStrategy, StrategyContext, StrategyOutput,
};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::providers::{ProviderCapabilities, RegisteredProvider};

pub struct PersonalWaveStrategy;

#[async_trait]
impl CandidateStrategy for PersonalWaveStrategy {
    fn name(&self) -> &'static str {
        "personal_wave"
    }

    fn default_share(&self) -> f64 {
        0.20
    }

    fn is_supported(&self, caps: &ProviderCapabilities) -> bool {
        caps.personal_wave
    }

    fn cache_key(&self, _ctx: &StrategyContext) -> Option<String> {
        None
    }

    fn target_scopes(&self, ctx: &StrategyContext, _provider_id: &str) -> Vec<String> {
        vec![format!("personal_wave:{}", ctx.adaptation.depth_level)]
    }

    fn all_scopes_exhausted(&self, ctx: &StrategyContext, _provider_id: &str) -> bool {
        ctx.adaptation
            .exhausted_scopes
            .contains(&format!("personal_wave:{}", ctx.adaptation.depth_level))
    }

    async fn execute(
        &self,
        provider: &RegisteredProvider,
        ctx: &StrategyContext,
        limit: usize,
    ) -> Result<StrategyOutput, RecommendationError> {
        let cands = provider.recommendations.personal_wave(limit).await?;
        Ok(StrategyOutput {
            candidates: wrap_candidates(cands, Some("Personal Wave".into()), None, ctx.now),
            api_requests: 1,
            error: None,
        })
    }
}
