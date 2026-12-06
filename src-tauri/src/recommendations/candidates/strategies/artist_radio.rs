use async_trait::async_trait;

use crate::recommendations::candidates::expansion::ArtistNodeRole;
use crate::recommendations::candidates::pool::ProfileAffinityLink;
use crate::recommendations::candidates::strategies::{
    artist_seed_cache_key, constrained_radio_with_fallback, join_up_to_4, wrap_candidates,
    CandidateStrategy, RadioSeed, StrategyContext, StrategyOutput,
};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::models::ArtistIdentity;
use crate::recommendations::providers::{ProviderCapabilities, RegisteredProvider};

pub struct ArtistRadioStrategy;

impl ArtistRadioStrategy {
    fn candidate_seeds(
        ctx: &StrategyContext,
        provider_id: Option<&str>,
    ) -> Vec<(ArtistIdentity, ProfileAffinityLink)> {
        let max_seeds = ctx.adaptation.artist_radio_max_seeds.max(1);
        let mut pool: Vec<(ArtistIdentity, ProfileAffinityLink)> = Vec::new();
        let mut seen_ids = std::collections::HashSet::new();

        let mut push_artist = |artist: &ArtistIdentity, link: ProfileAffinityLink| -> bool {
            if pool.len() >= max_seeds {
                return true;
            }
            let ext_id = provider_id.and_then(|pid| {
                artist
                    .external_refs
                    .iter()
                    .find(|r| r.provider == pid)
                    .map(|r| r.external_id.as_str())
            });
            if let Some(id) = ext_id {
                if ctx
                    .adaptation
                    .exhausted_scopes
                    .contains(&format!("artist_radio:{id}"))
                {
                    return false;
                }
            } else if provider_id.is_some() {
                return false;
            }
            if provider_id.is_none() || seen_ids.insert(artist.id.0.clone()) {
                pool.push((artist.clone(), link));
            }
            pool.len() >= max_seeds
        };

        let expanded_iter = ctx
            .expanded_artists
            .iter()
            .filter(|node| !matches!(node.role, ArtistNodeRole::SeedArtist))
            .map(|node| {
                let link = ProfileAffinityLink {
                    long_term_affinity: node.artist_affinity,
                    short_term_affinity: 0.0,
                    session_affinity: 0.0,
                    matched_via: node
                        .proof
                        .as_ref()
                        .map(|p| format!("{}:{}", p.relation, p.from_artist_id))
                        .unwrap_or_else(|| "similar_artists".into()),
                    additional_similar_artist_ids: Vec::new(),
                };
                (&node.identity, link)
            });

        if ctx.adaptation.prefer_diverse_artists {
            for (artist, link) in expanded_iter {
                if push_artist(artist, link) {
                    return pool;
                }
            }
        }
        for (artist, link) in &ctx.seed_artists {
            if push_artist(artist, link.clone()) {
                return pool;
            }
        }
        if !ctx.adaptation.prefer_diverse_artists && ctx.adaptation.depth_level >= 1 {
            for node in ctx
                .expanded_artists
                .iter()
                .filter(|node| !matches!(node.role, ArtistNodeRole::SeedArtist))
            {
                let link = ProfileAffinityLink {
                    long_term_affinity: node.artist_affinity,
                    short_term_affinity: 0.0,
                    session_affinity: 0.0,
                    matched_via: node
                        .proof
                        .as_ref()
                        .map(|p| format!("{}:{}", p.relation, p.from_artist_id))
                        .unwrap_or_else(|| "similar_artists".into()),
                    additional_similar_artist_ids: Vec::new(),
                };
                if push_artist(&node.identity, link) {
                    return pool;
                }
            }
        }
        pool
    }
}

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
        let seeds = Self::candidate_seeds(ctx, None);
        artist_seed_cache_key(&seeds)
            .map(|key| format!("strat:artist_radio:{}:{key}", ctx.russian_radio))
    }

    fn target_scopes(&self, ctx: &StrategyContext, provider_id: &str) -> Vec<String> {
        Self::candidate_seeds(ctx, Some(provider_id))
            .into_iter()
            .filter_map(|(artist, _)| {
                artist
                    .external_refs
                    .iter()
                    .find(|r| r.provider == provider_id)
                    .map(|r| format!("artist_radio:{}", r.external_id))
            })
            .collect()
    }

    fn all_scopes_exhausted(&self, ctx: &StrategyContext, provider_id: &str) -> bool {
        let has_any_provider_seed = ctx
            .seed_artists
            .iter()
            .map(|(a, _)| a)
            .chain(ctx.expanded_artists.iter().map(|n| &n.identity))
            .any(|a| a.external_refs.iter().any(|r| r.provider == provider_id));
        has_any_provider_seed && Self::candidate_seeds(ctx, Some(provider_id)).is_empty()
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
        let seeds = Self::candidate_seeds(ctx, Some(provider.id));
        if seeds.is_empty() {
            return Ok(StrategyOutput {
                candidates: all,
                api_requests: 0,
                error: None,
            });
        }
        let per_seed = (limit / seeds.len()).max(5);
        if ctx.russian_radio {
            for (artist, link) in seeds {
                let Some(ext) = artist
                    .external_refs
                    .iter()
                    .find(|r| r.provider == provider.id)
                else {
                    continue;
                };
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
                all.extend(wrap_candidates(
                    items,
                    Some(artist.name.clone()),
                    Some(link.clone()),
                    ctx.now,
                ));
                if stop {
                    break;
                }
            }
        } else {
            let futs: Vec<_> = seeds
                .into_iter()
                .filter_map(|(artist, link)| {
                    let ext_id = artist
                        .external_refs
                        .iter()
                        .find(|r| r.provider == provider.id)?
                        .external_id
                        .clone();
                    Some(async move {
                        let res = provider
                            .recommendations
                            .artist_radio(&ext_id, per_seed)
                            .await;
                        (artist, link, res)
                    })
                })
                .collect();
            for (artist, link, res) in join_up_to_4(futs).await {
                match res {
                    Ok(cands) => {
                        reqs += 1;
                        all.extend(wrap_candidates(
                            cands,
                            Some(artist.name.clone()),
                            Some(link.clone()),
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
                        reqs += 1;
                        errors.push(err.to_string());
                    }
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
