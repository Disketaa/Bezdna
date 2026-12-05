use async_trait::async_trait;

use crate::recommendations::candidates::strategies::{
    artist_seed_cache_key, constrained_radio_with_fallback, wrap_candidates, CandidateStrategy,
    RadioSeed, StrategyContext, StrategyOutput,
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
        artist_seed_cache_key(&ctx.seed_artists[..ctx.seed_artists.len().min(2)])
            .map(|key| format!("strat:artist_radio:{}:{key}", ctx.russian_radio))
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
        let mut all = Vec::new();
        let mut reqs = 0;
        let mut errors = Vec::new();
        let seeds: Vec<_> = ctx.seed_artists.iter().take(2).collect();
        if seeds.is_empty() {
            return Ok(StrategyOutput {
                candidates: all,
                api_requests: 0,
                error: None,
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
            let (result, stop) = if ctx.russian_radio {
                let (items, requests, error, stop) = constrained_radio_with_fallback(
                    provider.recommendations.as_ref(),
                    RadioSeed::Artist(&ext.external_id),
                    per_seed,
                )
                .await;
                reqs += requests;
                if let Some(error) = error {
                    errors.push(error);
                }
                (Some(items), stop)
            } else {
                reqs += 1;
                (
                    provider
                        .recommendations
                        .artist_radio(&ext.external_id, per_seed)
                        .await
                        .ok(),
                    false,
                )
            };
            if let Some(cands) = result {
                all.extend(wrap_candidates(
                    cands,
                    Some(artist.name.clone()),
                    Some(link.clone()),
                    ctx.now,
                ));
            }
            if stop {
                break;
            }
        }
        all.truncate(limit);
        Ok(StrategyOutput {
            candidates: all,
            api_requests: reqs,
            error: (!errors.is_empty()).then(|| errors.join("; ")),
        })
    }
}
