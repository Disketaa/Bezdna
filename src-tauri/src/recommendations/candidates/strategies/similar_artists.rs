use async_trait::async_trait;
use std::collections::{HashMap, HashSet};

use crate::recommendations::candidates::expansion::ArtistNodeRole;
use crate::recommendations::candidates::pool::ProfileAffinityLink;
use crate::recommendations::candidates::strategies::{
    join_up_to_4, wrap_tracks, CandidateStrategy, StrategyContext, StrategyOutput,
};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::models::CandidateSourceKind;
use crate::recommendations::providers::{ProviderCapabilities, RegisteredProvider};

pub struct SimilarArtistsStrategy;

impl SimilarArtistsStrategy {
    fn selected_nodes<'a>(
        ctx: &'a StrategyContext,
        provider_id: Option<&str>,
    ) -> Vec<&'a crate::recommendations::candidates::expansion::ExpandedArtist> {
        let max_reqs = ctx.adaptation.similar_artists_max_requests.max(1);
        let mut seen = HashSet::new();
        let mut nodes = Vec::new();
        for node in ctx
            .expanded_artists
            .iter()
            .filter(|a| !matches!(a.role, ArtistNodeRole::SeedArtist))
        {
            let ext_id = provider_id.and_then(|pid| {
                node.identity
                    .external_refs
                    .iter()
                    .find(|r| r.provider == pid)
                    .map(|r| r.external_id.as_str())
            });
            if let Some(id) = ext_id {
                if ctx
                    .adaptation
                    .exhausted_scopes
                    .contains(&format!("similar_artists:{id}"))
                {
                    continue;
                }
                if !seen.insert(id.to_string()) {
                    continue;
                }
            } else if provider_id.is_some() {
                continue;
            }
            nodes.push(node);
            if nodes.len() >= max_reqs {
                break;
            }
        }
        nodes
    }
}

#[async_trait]
impl CandidateStrategy for SimilarArtistsStrategy {
    fn name(&self) -> &'static str {
        "similar_artists"
    }

    fn default_share(&self) -> f64 {
        0.20
    }

    fn is_supported(&self, caps: &ProviderCapabilities) -> bool {
        caps.similar_artists && caps.artist_popular_tracks
    }

    fn cache_key(&self, ctx: &StrategyContext) -> Option<String> {
        let nodes: Vec<_> = Self::selected_nodes(ctx, None)
            .into_iter()
            .map(|node| (&node.identity, node.artist_affinity.to_bits(), &node.proof))
            .collect();
        if nodes.is_empty() {
            return None;
        }
        serde_json::to_string(&nodes).ok().map(|key| {
            format!(
                "strat:similar_artists:{}:{key}",
                ctx.adaptation.similar_artists_max_requests
            )
        })
    }

    fn target_scopes(&self, ctx: &StrategyContext, provider_id: &str) -> Vec<String> {
        Self::selected_nodes(ctx, Some(provider_id))
            .into_iter()
            .filter_map(|node| {
                node.identity
                    .external_refs
                    .iter()
                    .find(|r| r.provider == provider_id)
                    .map(|r| format!("similar_artists:{}", r.external_id))
            })
            .collect()
    }

    fn all_scopes_exhausted(&self, ctx: &StrategyContext, provider_id: &str) -> bool {
        let has_any = ctx.expanded_artists.iter().any(|node| {
            !matches!(node.role, ArtistNodeRole::SeedArtist)
                && node
                    .identity
                    .external_refs
                    .iter()
                    .any(|r| r.provider == provider_id)
        });
        has_any && Self::selected_nodes(ctx, Some(provider_id)).is_empty()
    }

    async fn execute(
        &self,
        provider: &RegisteredProvider,
        ctx: &StrategyContext,
        limit: usize,
    ) -> Result<StrategyOutput, RecommendationError> {
        let mut batches = Vec::new();
        let mut reqs = 0;
        let max_reqs = ctx.adaptation.similar_artists_max_requests.max(1);
        let mut errors = Vec::new();

        let nodes: Vec<_> = Self::selected_nodes(ctx, Some(provider.id))
            .into_iter()
            .take(max_reqs)
            .collect();
        if limit == 0 || nodes.is_empty() {
            return Ok(StrategyOutput {
                candidates: Vec::new(),
                api_requests: 0,
                error: None,
            });
        }
        let futs: Vec<_> = nodes
            .into_iter()
            .filter_map(|node| {
                let ext = node
                    .identity
                    .external_refs
                    .iter()
                    .find(|r| r.provider == provider.id)?;
                Some(async move {
                    let res = provider.catalog.get_artist_popular(&ext.external_id).await;
                    (node, ext.external_id.clone(), res)
                })
            })
            .collect();
        for (node, ext_id, res) in join_up_to_4(futs).await {
            match res {
                Ok(tracks) => {
                    reqs += 1;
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
                    batches.push(
                        wrap_tracks(
                            tracks,
                            provider.id,
                            CandidateSourceKind::SimilarArtists,
                            Some(ext_id),
                            Some(node.identity.name.clone()),
                            Some(link),
                            ctx.now,
                        )
                        .into_iter(),
                    );
                }
                Err(
                    err @ (RecommendationError::Cancelled
                    | RecommendationError::CallCancelled
                    | RecommendationError::CallBudgetExhausted
                    | RecommendationError::RateLimited { .. }
                    | RecommendationError::AuthRequired { .. }),
                ) => {
                    if batches.is_empty() {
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

        let mut all: Vec<crate::recommendations::candidates::pool::PooledCandidate> = Vec::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        while all.len() < limit {
            let mut progressed = false;
            for batch in &mut batches {
                let mut next = None;
                for candidate in batch.by_ref() {
                    let key = candidate.track.canonical_key.clone();
                    if let Some(&index) = seen.get(&key) {
                        let (mut merged, _) = crate::recommendations::candidates::deduplication::filter_and_deduplicate(
                            vec![all[index].clone(), candidate],
                            &Default::default(),
                        );
                        if let Some(item) = merged.pop() {
                            all[index] = item;
                        }
                    } else {
                        seen.insert(key, all.len());
                        next = Some(candidate);
                        break;
                    }
                }
                if let Some(candidate) = next {
                    all.push(candidate);
                    progressed = true;
                    if all.len() == limit {
                        break;
                    }
                }
            }
            if !progressed {
                break;
            }
        }
        let error = (!errors.is_empty() && all.is_empty()).then(|| errors.join("; "));
        Ok(StrategyOutput {
            candidates: all,
            api_requests: reqs,
            error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use crate::recommendations::candidates::expansion::{ArtistEdgeProof, ExpandedArtist};
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
    use crate::recommendations::models::ArtistIdentity;
    use crate::recommendations::providers::mock::MockMusicProvider;

    fn node(id: &str) -> ExpandedArtist {
        ExpandedArtist {
            identity: ArtistIdentity::from_provider("mock", Some(id), id),
            role: ArtistNodeRole::SimilarArtist,
            artist_affinity: 0.7,
            depth: 1,
            proof: Some(ArtistEdgeProof {
                from_artist_id: format!("seed-{id}"),
                relation: "related".into(),
                provider: "mock".into(),
                depth: 1,
            }),
        }
    }

    fn context(nodes: Vec<ExpandedArtist>) -> StrategyContext {
        StrategyContext {
            session_id: "test".into(),
            seed_tracks: vec![],
            seed_artists: vec![],
            seed_genres: vec![],
            expanded_artists: nodes,
            russian_radio: false,
            now: 42,
            adaptation: Default::default(),
        }
    }

    fn provider(
        tracks: Vec<crate::recommendations::models::TrackIdentity>,
    ) -> (RegisteredProvider, Arc<MockMusicProvider>) {
        let mock = Arc::new(MockMusicProvider::new(tracks, vec![]));
        (
            RegisteredProvider {
                id: "mock",
                enabled: true,
                catalog: mock.clone(),
                recommendations: mock.clone(),
                resolver: mock.clone(),
            },
            mock,
        )
    }

    #[tokio::test]
    async fn interleaves_unique_tracks_and_preserves_metadata() {
        let mut tracks = offline_catalog_tracks();
        // The first track belongs to both artists, and occurs twice in the first list.
        tracks[0].artists.push(node("a2").identity);
        tracks.insert(1, tracks[0].clone());
        let (provider, _) = provider(tracks);
        let output = SimilarArtistsStrategy
            .execute(&provider, &context(vec![node("a1"), node("a2")]), 4)
            .await
            .unwrap();
        assert_eq!(output.api_requests, 2);
        let candidates = output.candidates;
        assert_eq!(candidates.len(), 4);
        assert_eq!(
            candidates
                .iter()
                .map(|c| c.primary_origin.seed_ref.as_deref().unwrap())
                .collect::<Vec<_>>(),
            vec!["a1", "a2", "a1", "a2"]
        );
        assert_eq!(
            candidates.iter().map(|c| c.source_rank).collect::<Vec<_>>(),
            vec![0, 2, 2, 3]
        );
        assert_eq!(
            candidates
                .iter()
                .map(|c| &c.track.id.0)
                .collect::<HashSet<_>>()
                .len(),
            4
        );
        for c in &candidates {
            let artist = c.primary_origin.seed_ref.as_deref().unwrap();
            assert_eq!(c.primary_origin.provider, "mock");
            assert_eq!(
                c.primary_origin.source_kind,
                CandidateSourceKind::SimilarArtists
            );
            assert!(c.all_origins.contains(&c.primary_origin));
            assert_eq!(c.seed_label.as_deref(), Some(artist));
            assert_eq!(c.fetched_at, 42);
            let link = c.profile_link.as_ref().unwrap();
            assert_eq!(link.long_term_affinity, 0.7);
            assert_eq!(link.matched_via, format!("related:seed-{artist}"));
        }
        assert_eq!(candidates[0].all_origins.len(), 2);
    }

    #[tokio::test]
    async fn skips_unavailable_duplicate_and_seed_artists_and_handles_errors() {
        let (provider, mock) = provider(offline_catalog_tracks());
        mock.set_fail_next(true);
        let mut unavailable = node("missing");
        unavailable.identity.external_refs.clear();
        let mut seed = node("seed");
        seed.role = ArtistNodeRole::SeedArtist;
        let ctx = context(vec![
            seed,
            unavailable.clone(),
            unavailable.clone(),
            unavailable.clone(),
            unavailable,
            node("a1"),
            node("a1"),
            node("a2"),
            node("empty"),
            node("a3"),
            node("a4"),
        ]);
        let output = SimilarArtistsStrategy
            .execute(&provider, &ctx, 10)
            .await
            .unwrap();
        assert_eq!(output.api_requests, 4);
        assert_eq!(mock.request_count(), 4);
        assert_eq!(output.candidates.len(), 4);
        assert!(output
            .candidates
            .iter()
            .all(|c| matches!(c.primary_origin.seed_ref.as_deref(), Some("a2" | "a3"))));
    }

    #[tokio::test]
    async fn zero_limit_empty_inputs_and_short_batches() {
        let (provider, mock) = provider(offline_catalog_tracks());
        let ctx = context(vec![node("a1"), node("a2"), node("empty")]);
        let zero = SimilarArtistsStrategy
            .execute(&provider, &ctx, 0)
            .await
            .unwrap();
        assert!(zero.candidates.is_empty());
        assert_eq!(zero.api_requests, 0);
        assert_eq!(mock.request_count(), 0);
        let empty = SimilarArtistsStrategy
            .execute(&provider, &context(vec![]), 5)
            .await
            .unwrap();
        assert!(empty.candidates.is_empty());
        assert_eq!(empty.api_requests, 0);
        let one = SimilarArtistsStrategy
            .execute(&provider, &ctx, 1)
            .await
            .unwrap();
        assert_eq!(one.candidates.len(), 1);
        assert_eq!(one.api_requests, 3);
        let all = SimilarArtistsStrategy
            .execute(&provider, &ctx, 99)
            .await
            .unwrap();
        assert_eq!(all.candidates.len(), 4);
        assert_eq!(all.api_requests, 3);
    }
}
