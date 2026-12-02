use async_trait::async_trait;

use crate::recommendations::candidates::strategies::{
    wrap_candidates, CandidateStrategy, StrategyContext, StrategyOutput,
};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::providers::{ProviderCapabilities, RegisteredProvider};

pub struct ArtistRadioStrategy;

#[async_trait]
impl CandidateStrategy for ArtistRadioStrategy {
    fn name(&self) -> &'static str {
        "artist_radio"
    }

    fn default_share(&self) -> f64 {
        0.15
    }

    fn is_supported(&self, caps: &ProviderCapabilities) -> bool {
        caps.artist_radio
    }

    fn cache_key(&self, ctx: &StrategyContext) -> Option<String> {
        ctx.seed_artists.first().and_then(|(a, _)| {
            a.external_refs
                .first()
                .map(|r| format!("strat:artist_radio:{}:{}", r.provider, r.external_id))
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
        let seeds: Vec<_> = ctx.seed_artists.iter().take(2).collect();
        if seeds.is_empty() {
            return Ok(StrategyOutput {
                candidates: all,
                api_requests: 0,
            });
        }
        let per_seed = (limit / seeds.len()).max(5);
        for (artist, link) in seeds {
            let Some(ext) = artist
                .external_refs
                .iter()
                .find(|r| r.provider == provider.id)
            else {
                continue;
            };
            reqs += 1;
            if let Ok(cands) = provider
                .recommendations
                .artist_radio(&ext.external_id, per_seed)
                .await
            {
                all.extend(wrap_candidates(
                    cands,
                    Some(artist.name.clone()),
                    Some(link.clone()),
                    ctx.now,
                ));
            }
        }
        Ok(StrategyOutput {
            candidates: all,
            api_requests: reqs,
        })
    }
}
