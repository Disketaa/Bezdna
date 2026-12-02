//! Progressive Artist Discovery: gradual onboarding of new artists.
//!
//! Auto-play alone does not prove interest; explicit/positive engagement
//! promotes a new artist step-by-step from `NewArtist` to `FamiliarArtist`
//! without dumping their entire discography at once.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::recommendations::discovery::config::DiscoveryConfig;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProgressiveArtistState {
    pub positive_reactions: u32,
    pub negative_reactions: u32,
    pub auto_plays: u32,
    pub adopted: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProgressiveArtistDiscovery {
    pub states: HashMap<String, ProgressiveArtistState>,
    pub adopted_artists: HashSet<String>,
}

impl ProgressiveArtistDiscovery {
    pub fn record_reaction(
        &mut self,
        artist_id: &str,
        explicit_positive: bool,
        negative: bool,
        auto_played_only: bool,
        cfg: &DiscoveryConfig,
    ) -> bool {
        let st = self.states.entry(artist_id.to_string()).or_default();
        if auto_played_only {
            st.auto_plays += 1;
            return false;
        }
        if explicit_positive {
            st.positive_reactions += 1;
            if st.positive_reactions >= cfg.artist_adoption_threshold && !st.adopted {
                st.adopted = true;
                self.adopted_artists.insert(artist_id.to_string());
                return true; // newly graduated to FamiliarArtist
            }
        } else if negative {
            st.negative_reactions += 1;
        }
        false
    }

    /// Priority boost for secondary tracks of a newly liked artist (capped so
    /// we never dump their entire discography at once).
    pub fn progressive_boost(&self, artist_id: &str) -> f64 {
        let Some(st) = self.states.get(artist_id) else {
            return 0.0;
        };
        if st.adopted {
            0.08
        } else if st.positive_reactions > 0 {
            0.12
        } else if st.negative_reactions >= 2 {
            -0.15
        } else {
            0.0
        }
    }
}
