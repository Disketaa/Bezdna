//! Diagnostics for Phase 5 Fatigue Engine.

use serde::{Deserialize, Serialize};

use crate::recommendations::fatigue::cooldown::CooldownStatus;
use crate::recommendations::ranking::scoring::RankedPoolItem;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelaxationLevel {
    Strict,
    RelaxConsecutiveArtist,
    RelaxWindow5,
    RelaxWindow20,
    RelaxCooldowns,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PoolReplenishStatus {
    Sufficient,
    NeedsReplenishment { reason: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FatigueBreakdown {
    pub original_relevance_score: f64,
    pub adjusted_score: f64,
    pub track_fatigue: f64,
    pub artist_fatigue: f64,
    pub recording_fatigue: f64,
    pub recent_exposure_fatigue: f64,
    pub total_fatigue_penalty: f64,
    pub cooldown_status: CooldownStatus,
    pub recovery_secs: i64,
    pub penalty_reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FatigueAdjustedItem {
    pub item: RankedPoolItem,
    pub fatigue: FatigueBreakdown,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FatigueDiagnostics {
    pub input_count: usize,
    pub output_count: usize,
    pub cooldown_blocked_count: usize,
    pub cooldown_relaxed_count: usize,
    pub artist_cap_deferred_count: usize,
    pub max_relaxation_used: Option<RelaxationLevel>,
    pub replenish_status: Option<PoolReplenishStatus>,
}
