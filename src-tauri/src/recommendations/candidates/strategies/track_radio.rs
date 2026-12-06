use async_trait::async_trait;

use crate::recommendations::candidates::strategies::{
    constrained_radio_with_fallback, join_up_to_4, wrap_candidates, CandidateStrategy, RadioSeed,
    StrategyContext, StrategyOutput,
};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::providers::{ProviderCapabilities, RegisteredProvider};

pub struct TrackRadioStrategy;

impl TrackRadioStrategy {
    fn selected_seeds(ctx: &StrategyContext) -> Vec<(&str, &str)> {
        let max_seeds = ctx.adaptation.track_radio_max_seeds.max(1);
        ctx.seed_tracks
            .iter()
            .filter(|(id, _)| {
                !ctx.adaptation
                    .exhausted_scopes
                    .contains(&format!("track_radio:{id}"))
            })
            .take(max_seeds)
            .map(|(id, label)| (id.as_str(), label.as_str()))
            .collect()
    }
}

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
        let seeds = Self::selected_seeds(ctx);
        if seeds.is_empty() {
            return None;
        }
        if seeds.len() == 1 && ctx.adaptation.track_radio_max_seeds <= 1 {
            return Some(format!(
                "strat:track_radio:{}:{}",
                ctx.russian_radio, seeds[0].0
            ));
        }
        let ids: Vec<&str> = seeds.into_iter().map(|(id, _)| id).collect();
        Some(format!(
            "strat:track_radio:{}:{}",
            ctx.russian_radio,
            ids.join(",")
        ))
    }

    fn target_scopes(&self, ctx: &StrategyContext, _provider_id: &str) -> Vec<String> {
        Self::selected_seeds(ctx)
            .into_iter()
            .map(|(id, _)| format!("track_radio:{id}"))
            .collect()
    }

    fn all_scopes_exhausted(&self, ctx: &StrategyContext, _provider_id: &str) -> bool {
        !ctx.seed_tracks.is_empty() && Self::selected_seeds(ctx).is_empty()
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
        let seeds = Self::selected_seeds(ctx);
        if seeds.is_empty() {
            return Ok(StrategyOutput {
                candidates: Vec::new(),
                api_requests: 0,
                error: None,
            });
        }
        if seeds.len() == 1 {
            let (seed_id, label) = seeds[0];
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
            return Ok(StrategyOutput {
                candidates: wrap_candidates(cands, Some(label.to_string()), None, ctx.now),
                api_requests,
                error,
            });
        }

        let per_seed = (limit / seeds.len()).max(10);
        let mut all = Vec::new();
        let mut reqs = 0usize;
        let mut errors = Vec::new();
        let futs: Vec<_> = seeds
            .into_iter()
            .map(|(seed_id, label)| async move {
                if ctx.russian_radio {
                    let (items, requests, error, _) = constrained_radio_with_fallback(
                        provider.recommendations.as_ref(),
                        RadioSeed::Track(seed_id),
                        per_seed,
                    )
                    .await;
                    (label, requests, Ok(items), error)
                } else {
                    match provider
                        .recommendations
                        .track_radio(seed_id, per_seed)
                        .await
                    {
                        Ok(items) => (label, 1, Ok(items), None),
                        Err(err) => (label, 1, Err(err), None),
                    }
                }
            })
            .collect();
        for (label, requests, res, extra_err) in join_up_to_4(futs).await {
            if let Some(err) = extra_err {
                errors.push(err);
            }
            match res {
                Ok(cands) => {
                    reqs += requests;
                    all.extend(wrap_candidates(
                        cands,
                        Some(label.to_string()),
                        None,
                        ctx.now,
                    ));
                }
                Err(
                    err @ (RecommendationError::Cancelled
                    | RecommendationError::CallCancelled
                    | RecommendationError::CallBudgetExhausted
                    | RecommendationError::RateLimited { .. }
                    | RecommendationError::AuthRequired { .. }),
                ) => {
                    if all.is_empty() {
                        return Err(err);
                    }
                    errors.push(err.to_string());
                }
                Err(err) => {
                    reqs += requests;
                    errors.push(err.to_string());
                }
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
