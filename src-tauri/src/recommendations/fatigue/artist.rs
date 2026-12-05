/*! Artist Fatigue tracking: concentration across last 5, last 20, session,
24h, and 7d, with fractional weight for guest/featured artists. */

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::recommendations::fatigue::config::FatigueConfig;
use crate::recommendations::fatigue::recovery::{recover_load, saturate_load};
use crate::recommendations::models::ArtistIdentity;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArtistFatigueRecord {
    // Pairs of timestamp and weight: 1.0 for primary artists, 0.35 for guests.
    pub play_timestamps: VecDeque<(i64, f64)>,
    pub fatigue_load: f64,
    pub last_updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArtistFatigueStore {
    pub artists: HashMap<String, ArtistFatigueRecord>,
    pub recent_primary_artists: VecDeque<String>,
    pub recent_all_artists: VecDeque<Vec<(String, f64)>>,
}

impl ArtistFatigueStore {
    pub fn record_play(
        &mut self,
        artists: &[ArtistIdentity],
        guest_weight: f64,
        now: i64,
        half_life_secs: f64,
    ) {
        if artists.is_empty() {
            return;
        }
        let primary_id = artists[0].id.0.clone();
        if self.recent_primary_artists.len() >= 20 {
            self.recent_primary_artists.pop_front();
        }
        self.recent_primary_artists.push_back(primary_id);

        let mut weighted = Vec::with_capacity(artists.len());
        let mut seen_artist_ids = HashSet::with_capacity(artists.len());
        for (idx, a) in artists.iter().enumerate() {
            if !seen_artist_ids.insert(a.id.0.as_str()) {
                continue;
            }
            let w = if idx == 0 { 1.0 } else { guest_weight };
            weighted.push((a.id.0.clone(), w));

            let rec = self.artists.entry(a.id.0.clone()).or_default();
            rec.fatigue_load =
                recover_load(rec.fatigue_load, rec.last_updated_at, now, half_life_secs);
            rec.fatigue_load += w;
            rec.play_timestamps.push_back((now, w));
            while let Some(&(front_ts, _)) = rec.play_timestamps.front() {
                if now.saturating_sub(front_ts) > 7 * 86_400 {
                    rec.play_timestamps.pop_front();
                } else {
                    break;
                }
            }

            rec.last_updated_at = now.max(rec.last_updated_at);
        }

        if self.recent_all_artists.len() >= 20 {
            self.recent_all_artists.pop_front();
        }
        self.recent_all_artists.push_back(weighted);
    }

    pub fn artist_fatigue_score(
        &self,
        artists: &[ArtistIdentity],
        cfg: &FatigueConfig,
        now: i64,
    ) -> f64 {
        if artists.is_empty() {
            return 0.0;
        }
        let mut max_f: f64 = 0.0;
        for (idx, a) in artists.iter().enumerate() {
            let role_weight = if idx == 0 {
                1.0
            } else {
                cfg.guest_artist_weight
            };
            let Some(rec) = self.artists.get(&a.id.0) else {
                continue;
            };
            let load = recover_load(
                rec.fatigue_load,
                rec.last_updated_at,
                now,
                cfg.artist_recovery_half_life_secs,
            );
            let h24: f64 = rec
                .play_timestamps
                .iter()
                .filter(|(ts, _)| now.saturating_sub(*ts) <= 86_400)
                .map(|(_, w)| *w)
                .sum();
            let sat = saturate_load(load + 0.25 * h24, 4.0) * role_weight;
            if sat > max_f {
                max_f = sat;
            }
        }
        max_f
    }

    pub fn prune_stale(&mut self, now: i64, max_age_secs: i64) {
        self.artists
            .retain(|_, r| now.saturating_sub(r.last_updated_at) <= max_age_secs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;

    #[test]
    fn duplicate_artist_ids_are_counted_once_per_play() {
        let artist = offline_catalog_tracks().remove(0).artists.remove(0);
        let mut store = ArtistFatigueStore::default();
        store.record_play(&[artist.clone(), artist.clone()], 0.35, 100, 3_600.0);

        assert_eq!(store.artists[&artist.id.0].play_timestamps.len(), 1);
        assert_eq!(store.artists[&artist.id.0].fatigue_load, 1.0);
        assert_eq!(store.recent_all_artists[0].len(), 1);
    }
}
