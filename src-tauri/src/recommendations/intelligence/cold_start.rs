//! Cold Start & initial Yandex favorites seed handling.
//!
//! Imported favorites are kept strictly separate from real listening events.

use serde::{Deserialize, Serialize};

use crate::recommendations::models::{ArtistIdentity, TrackIdentity};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColdStartStage {
    EmptyProfile,
    LowConfidenceProfile,
    EstablishedProfile,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct YandexFavoritesSeed {
    pub enabled: bool,
    pub favorite_tracks: Vec<TrackIdentity>,
    pub favorite_artists: Vec<ArtistIdentity>,
}

pub fn classify_cold_start_stage(
    total_meaningful_events: u64,
    unique_artists_count: usize,
) -> ColdStartStage {
    if total_meaningful_events == 0 {
        ColdStartStage::EmptyProfile
    } else if total_meaningful_events < 10 || unique_artists_count < 3 {
        ColdStartStage::LowConfidenceProfile
    } else {
        ColdStartStage::EstablishedProfile
    }
}
