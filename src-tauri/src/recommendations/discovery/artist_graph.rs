/*! Discovery Artist Graph: tracks direct and indirect artist relations
from SimilarArtists, ArtistRadio, TrackRadio, GenreRadio, source overlaps,
and positive user interactions, with bounded cache & cycle prevention. */

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::recommendations::candidates::expansion::ExpandedArtist;
use crate::recommendations::candidates::pool::PooledCandidate;
use crate::recommendations::models::CandidateSourceKind;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtistGraphEdge {
    pub from_artist_id: String,
    pub to_artist_id: String,
    pub source: String,
    pub depth: u8,
    pub confidence: f64,
    pub is_direct: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiscoveryArtistGraph {
    edges_by_target: HashMap<String, Vec<ArtistGraphEdge>>,
    order: VecDeque<String>,
    cap: usize,
}

impl DiscoveryArtistGraph {
    pub fn new(cap: usize) -> Self {
        Self {
            edges_by_target: HashMap::new(),
            order: VecDeque::new(),
            cap: cap.max(32),
        }
    }

    pub fn add_edge(&mut self, edge: ArtistGraphEdge) {
        if edge.from_artist_id == edge.to_artist_id {
            return;
        }
        if !self.edges_by_target.contains_key(&edge.to_artist_id) {
            if self.order.len() >= self.cap {
                if let Some(old) = self.order.pop_front() {
                    self.edges_by_target.remove(&old);
                }
            }
            self.order.push_back(edge.to_artist_id.clone());
        }
        let list = self
            .edges_by_target
            .entry(edge.to_artist_id.clone())
            .or_default();
        if !list
            .iter()
            .any(|e| e.from_artist_id == edge.from_artist_id && e.source == edge.source)
        {
            list.push(edge);
        }
    }

    pub fn ingest_expanded(&mut self, expanded: &[ExpandedArtist]) {
        for node in expanded {
            if let Some(ref proof) = node.proof {
                self.add_edge(ArtistGraphEdge {
                    from_artist_id: proof.from_artist_id.clone(),
                    to_artist_id: node.identity.id.0.clone(),
                    source: format!("{}:{}", proof.provider, proof.relation),
                    depth: proof.depth,
                    confidence: if proof.depth <= 1 { 0.85 } else { 0.55 },
                    is_direct: proof.depth <= 1,
                });
            }
        }
    }

    pub fn ingest_candidate_context(&mut self, cand: &PooledCandidate, seed_artist_ids: &[String]) {
        let Some(target_id) = cand.track.primary_artist_id().map(|id| id.0.clone()) else {
            return;
        };
        for origin in &cand.all_origins {
            let (conf, is_direct) = match origin.source_kind {
                CandidateSourceKind::SimilarArtists => (0.85, true),
                CandidateSourceKind::ArtistRadio => (0.75, true),
                CandidateSourceKind::TrackRadio => (0.65, true),
                // Genre/profile origins do not establish an artist-to-artist graph edge.
                _ => continue,
            };
            if let Some(from) = seed_artist_ids.first() {
                self.add_edge(ArtistGraphEdge {
                    from_artist_id: from.clone(),
                    to_artist_id: target_id.clone(),
                    source: format!("{}:{:?}", origin.provider, origin.source_kind),
                    depth: if is_direct { 1 } else { 2 },
                    confidence: conf,
                    is_direct,
                });
            }
        }
    }

    pub fn best_edge_to(&self, artist_id: &str) -> Option<&ArtistGraphEdge> {
        self.edges_by_target.get(artist_id).and_then(|v| {
            v.iter()
                .max_by(|a, b| a.confidence.total_cmp(&b.confidence))
        })
    }
}
