/*! Discovery Confidence evaluation: novelty alone never overrides relevance. */

use crate::recommendations::discovery::artist_graph::DiscoveryArtistGraph;
use crate::recommendations::discovery::config::DiscoveryConfig;
use crate::recommendations::discovery::familiarity::FamiliarityCategory;
use crate::recommendations::fatigue::diagnostics::FatigueAdjustedItem;

#[derive(Debug, Clone)]
pub struct DiscoveryConfidenceResult {
    pub confidence: f64,
    pub passes_relevance_floor: bool,
    pub edge_confidence: f64,
}

pub fn evaluate_discovery_confidence(
    item: &FatigueAdjustedItem,
    category: FamiliarityCategory,
    graph: &DiscoveryArtistGraph,
    past_discovery_acceptance: f64,
    cfg: &DiscoveryConfig,
) -> DiscoveryConfidenceResult {
    let rel = item.fatigue.adjusted_score.clamp(0.0, 1.0);
    let genre_score = item.item.breakdown.genre_score;
    let session_score = item.item.breakdown.session_score;
    let missing_penalty = if item
        .item
        .breakdown
        .missing_features
        .iter()
        .any(|m| m == "track_genres")
    {
        0.08
    } else {
        0.0
    };

    let edge_confidence = item
        .item
        .candidate
        .track
        .primary_artist_id()
        .and_then(|id| graph.best_edge_to(&id.0))
        .map(|e| e.confidence)
        .unwrap_or(0.35);

    let raw_conf = (0.45 * rel
        + 0.20 * genre_score
        + 0.15 * edge_confidence
        + 0.10 * session_score
        + 0.10 * past_discovery_acceptance
        - missing_penalty)
        .clamp(0.0, 1.0);

    let floor = match category {
        FamiliarityCategory::AdjacentGenre | FamiliarityCategory::UnexploredTerritory => {
            cfg.min_experimental_relevance
        }
        FamiliarityCategory::RelatedArtist | FamiliarityCategory::NewArtist => {
            cfg.min_discovery_relevance
        }
        FamiliarityCategory::FamiliarTrack | FamiliarityCategory::NewTrackFamiliarArtist => 0.0,
    };

    DiscoveryConfidenceResult {
        confidence: raw_conf,
        passes_relevance_floor: item.fatigue.original_relevance_score >= floor,
        edge_confidence,
    }
}
