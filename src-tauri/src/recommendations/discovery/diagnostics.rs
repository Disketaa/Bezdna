/*! Diagnostics & explainability types for Discovery Engine. */

use serde::{Deserialize, Serialize};

use crate::recommendations::discovery::exploration::ExplorationMode;
use crate::recommendations::discovery::familiarity::FamiliarityCategory;
use crate::recommendations::fatigue::diagnostics::FatigueAdjustedItem;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryReason {
    FamiliarFavorite,
    NewCutFromKnownArtist,
    SimilarArtistDiscovery,
    GenreSceneDiscovery,
    AdjacentGenreBridge,
    ExperimentalExploration,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryDecision {
    pub item: FatigueAdjustedItem,
    pub category: FamiliarityCategory,
    pub reason: DiscoveryReason,
    pub fallback_state: String,
    pub confidence: f64,
    pub exploration_mode: ExplorationMode,
    pub novelty: f64,
    pub explanation: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryRejectionReason {
    ContextGate,
    RelevanceFloor,
    BufferLimit,
    #[serde(rename = "artist_diversity:consecutive")]
    ArtistDiversityConsecutive,
    #[serde(rename = "artist_diversity:short_window")]
    ArtistDiversityShortWindow,
    #[serde(rename = "artist_diversity:long_window")]
    ArtistDiversityLongWindow,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryRejection {
    pub item: FatigueAdjustedItem,
    pub category: FamiliarityCategory,
    pub reason: DiscoveryRejectionReason,
    pub fallback_state: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiscoveryDiagnostics {
    pub eligible_count: usize,
    pub selected_count: usize,
    pub familiar_track_count: usize,
    pub new_track_familiar_artist_count: usize,
    pub related_artist_count: usize,
    pub new_artist_count: usize,
    pub adjacent_genre_count: usize,
    pub experimental_count: usize,
    pub intentional_exploration_count: usize,
    pub forced_discovery_fatigue_count: usize,
    pub forced_discovery_no_familiar_count: usize,
    pub exploration_budget_utilization: f64,
    pub needs_candidate_replenishment: bool,
}
