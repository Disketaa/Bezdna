//! Adaptive Exploration: dynamically adjusts exploration intensity based on
//! user reactions to discoveries, direction switches, and graph confidence.

use serde::{Deserialize, Serialize};

use crate::recommendations::discovery::config::DiscoveryConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExplorationMode {
    Conservative,
    Balanced,
    Exploratory,
    Targeted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdaptiveExplorationState {
    pub current_ratio: f64,
    pub mode: ExplorationMode,
    pub discovery_accepts: u32,
    pub discovery_skips: u32,
    pub recent_genre_skips: u32,
}

impl AdaptiveExplorationState {
    pub fn new(cfg: &DiscoveryConfig) -> Self {
        Self {
            current_ratio: cfg.base_exploration_ratio,
            mode: ExplorationMode::Balanced,
            discovery_accepts: 0,
            discovery_skips: 0,
            recent_genre_skips: 0,
        }
    }

    pub fn acceptance_rate(&self) -> f64 {
        let total = self.discovery_accepts + self.discovery_skips;
        if total == 0 {
            0.5
        } else {
            self.discovery_accepts as f64 / total as f64
        }
    }

    pub fn record_discovery_reaction(
        &mut self,
        positive: bool,
        is_manual_discography_browse: bool,
        cfg: &DiscoveryConfig,
    ) {
        if positive {
            self.discovery_accepts += 1;
            self.recent_genre_skips = 0;
            let boost = if is_manual_discography_browse {
                0.06
            } else {
                0.04
            };
            self.current_ratio = (self.current_ratio + boost)
                .clamp(cfg.min_exploration_ratio, cfg.max_exploration_ratio);
        } else {
            self.discovery_skips += 1;
            self.recent_genre_skips += 1;
            // A single skip never collapses exploration or suppresses a genre
            let drop = if self.recent_genre_skips >= 3 {
                0.05
            } else {
                0.015
            };
            self.current_ratio = (self.current_ratio - drop)
                .clamp(cfg.min_exploration_ratio, cfg.max_exploration_ratio);
        }
        self.refresh_mode(false, false);
    }

    pub fn refresh_mode(&mut self, strong_session_focus: bool, low_graph_confidence: bool) {
        self.mode = if strong_session_focus || low_graph_confidence {
            ExplorationMode::Targeted
        } else if self.current_ratio >= 0.45 {
            ExplorationMode::Exploratory
        } else if self.current_ratio <= 0.18 {
            ExplorationMode::Conservative
        } else {
            ExplorationMode::Balanced
        };
    }

    /// Computes soft target shares scaled by current exploration intensity,
    /// always keeping non-zero room for discovery even in Conservative mode.
    pub fn effective_shares(&self, cfg: &DiscoveryConfig) -> (f64, f64, f64, f64, f64) {
        let new_artist_total = self
            .current_ratio
            .clamp(cfg.min_exploration_ratio, cfg.max_exploration_ratio);
        let familiar_total = (1.0 - new_artist_total).max(0.10);

        let fam_base = (cfg.share_familiar_track + cfg.share_new_track_familiar_artist).max(1e-6);
        let fam_track = familiar_total * (cfg.share_familiar_track / fam_base);
        let new_tr_fam = familiar_total * (cfg.share_new_track_familiar_artist / fam_base);

        let disc_base =
            (cfg.share_related_new_artist + cfg.share_adjacent_genre + cfg.share_experimental)
                .max(1e-6);
        let rel_art = new_artist_total * (cfg.share_related_new_artist / disc_base);
        let adj_g = new_artist_total * (cfg.share_adjacent_genre / disc_base);
        let exp = new_artist_total * (cfg.share_experimental / disc_base);

        (fam_track, new_tr_fam, rel_art, adj_g, exp)
    }
}
