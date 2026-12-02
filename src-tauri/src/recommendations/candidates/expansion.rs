//! Artist Expansion: graph traversal over provider-returned artist relations
//! with cycle prevention, depth control (default 1, configurable 2), and
//! request budgeting. Never uses artist names as unique IDs.

use std::collections::{HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::recommendations::models::ArtistIdentity;
use crate::recommendations::providers::CatalogProvider;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtistNodeRole {
    SeedArtist,
    SimilarArtist,
    PreviouslyListenedArtist,
    NewArtist,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtistEdgeProof {
    pub from_artist_id: String,
    pub relation: String,
    pub provider: String,
    pub depth: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExpandedArtist {
    pub identity: ArtistIdentity,
    pub role: ArtistNodeRole,
    pub artist_affinity: f64,
    pub depth: u8,
    pub proof: Option<ArtistEdgeProof>,
}

pub struct ArtistExpansionConfig {
    pub max_depth: u8,
    pub max_requests: usize,
    pub max_artists_total: usize,
}

impl Default for ArtistExpansionConfig {
    fn default() -> Self {
        Self {
            max_depth: 1,
            max_requests: 6,
            max_artists_total: 24,
        }
    }
}

pub struct ArtistExpander;

impl ArtistExpander {
    /// Expands seed artists via `CatalogProvider::get_similar_artists`,
    /// preventing cycles, duplicate requests, and unbounded graph growth.
    pub async fn expand(
        catalog: &dyn CatalogProvider,
        seeds: Vec<(ArtistIdentity, ArtistNodeRole, f64)>,
        known_listened_ids: &HashSet<String>,
        cfg: &ArtistExpansionConfig,
    ) -> (Vec<ExpandedArtist>, usize) {
        let mut visited: HashSet<String> = HashSet::new();
        let mut queue: VecDeque<ExpandedArtist> = VecDeque::new();
        let mut result: Vec<ExpandedArtist> = Vec::new();
        let mut requests = 0usize;

        for (identity, role, affinity) in seeds {
            if visited.insert(identity.id.0.clone()) {
                let node = ExpandedArtist {
                    identity,
                    role,
                    artist_affinity: affinity,
                    depth: 0,
                    proof: None,
                };
                queue.push_back(node.clone());
                result.push(node);
            }
        }

        let max_depth = cfg.max_depth.clamp(1, 2);
        while let Some(curr) = queue.pop_front() {
            if curr.depth >= max_depth
                || requests >= cfg.max_requests
                || result.len() >= cfg.max_artists_total
            {
                continue;
            }
            let Some(ext) = curr
                .identity
                .external_refs
                .iter()
                .find(|r| r.provider == catalog.provider_id())
            else {
                continue;
            };

            requests += 1;
            let Ok(similar) = catalog.get_similar_artists(&ext.external_id).await else {
                continue;
            };

            for sim in similar {
                if result.len() >= cfg.max_artists_total {
                    break;
                }
                if !visited.insert(sim.id.0.clone()) {
                    continue;
                }
                let role = if known_listened_ids.contains(&sim.id.0) {
                    ArtistNodeRole::PreviouslyListenedArtist
                } else {
                    ArtistNodeRole::NewArtist
                };
                let next_depth = curr.depth + 1;
                let node = ExpandedArtist {
                    identity: sim,
                    role,
                    artist_affinity: curr.artist_affinity * 0.5,
                    depth: next_depth,
                    proof: Some(ArtistEdgeProof {
                        from_artist_id: curr.identity.id.0.clone(),
                        relation: "similar_artists".to_string(),
                        provider: catalog.provider_id().to_string(),
                        depth: next_depth,
                    }),
                };
                if next_depth < max_depth {
                    queue.push_back(node.clone());
                }
                result.push(node);
            }
        }

        (result, requests)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::evaluation::fixtures::{
        offline_catalog_artists, offline_catalog_tracks,
    };
    use crate::recommendations::providers::mock::MockMusicProvider;

    #[test]
    fn expands_without_cycles_and_respects_budget() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let artists = offline_catalog_artists();
        let mock = MockMusicProvider::new(offline_catalog_tracks(), artists.clone());
        let known: HashSet<String> = [artists[1].id.0.clone()].into_iter().collect();

        let (expanded, reqs) = rt.block_on(ArtistExpander::expand(
            &mock,
            vec![(artists[0].clone(), ArtistNodeRole::SeedArtist, 10.0)],
            &known,
            &ArtistExpansionConfig {
                max_depth: 2,
                max_requests: 3,
                max_artists_total: 10,
            },
        ));

        assert!(reqs <= 3);
        assert!(expanded.len() <= 10);
        let unique_ids: HashSet<_> = expanded.iter().map(|a| a.identity.id.0.clone()).collect();
        assert_eq!(unique_ids.len(), expanded.len());
    }
}
