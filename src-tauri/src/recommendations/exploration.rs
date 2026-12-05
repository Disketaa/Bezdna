use std::collections::HashMap;

use crate::recommendations::profile::TasteProfileStore;
use crate::recommendations::types::{DiscoveryTier, PopularityTier};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TierDistribution {
    pub close: f64,
    pub adjacent: f64,
    pub experimental: f64,
}

impl TierDistribution {
    pub fn normalized(self) -> Self {
        let c = self.close.max(0.0);
        let a = self.adjacent.max(0.0);
        let e = self.experimental.max(0.0);
        let sum = c + a + e;
        if sum <= 0.0 {
            return Self {
                close: 0.55,
                adjacent: 0.30,
                experimental: 0.15,
            };
        }
        Self {
            close: c / sum,
            adjacent: a / sum,
            experimental: e / sum,
        }
    }

    pub fn counts_for_queue(self, total: usize) -> (usize, usize, usize) {
        if total == 0 {
            return (0, 0, 0);
        }
        let norm = self.normalized();
        let mut close = (norm.close * total as f64).round() as usize;
        let mut adjacent = (norm.adjacent * total as f64).round() as usize;
        let mut experimental = (norm.experimental * total as f64).round() as usize;

        while close + adjacent + experimental > total {
            if close >= adjacent && close >= experimental && close > 0 {
                close -= 1;
            } else if adjacent >= experimental && adjacent > 0 {
                adjacent -= 1;
            } else if experimental > 0 {
                experimental = experimental.saturating_sub(1);
            }
        }
        while close + adjacent + experimental < total {
            if norm.adjacent >= norm.experimental {
                adjacent += 1;
            } else {
                experimental += 1;
            }
        }
        (close, adjacent, experimental)
    }
}

const ANCHORS: [(u8, TierDistribution); 5] = [
    (
        0,
        TierDistribution {
            close: 0.90,
            adjacent: 0.10,
            experimental: 0.00,
        },
    ),
    (
        25,
        TierDistribution {
            close: 0.75,
            adjacent: 0.20,
            experimental: 0.05,
        },
    ),
    (
        50,
        TierDistribution {
            close: 0.55,
            adjacent: 0.30,
            experimental: 0.15,
        },
    ),
    (
        75,
        TierDistribution {
            close: 0.35,
            adjacent: 0.40,
            experimental: 0.25,
        },
    ),
    (
        100,
        TierDistribution {
            close: 0.15,
            adjacent: 0.40,
            experimental: 0.45,
        },
    ),
];

/** Piecewise-linear interpolation across the 5 Discovery Depth presets (0..=100). */
pub fn interpolate_discovery_depth(depth: u8) -> TierDistribution {
    let d = depth.min(100);
    for pair in ANCHORS.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        if d >= x0 && d <= x1 {
            let t = (d - x0) as f64 / (x1 - x0) as f64;
            return TierDistribution {
                close: y0.close + (y1.close - y0.close) * t,
                adjacent: y0.adjacent + (y1.adjacent - y0.adjacent) * t,
                experimental: y0.experimental + (y1.experimental - y0.experimental) * t,
            }
            .normalized();
        }
    }
    ANCHORS[2].1
}

#[derive(Debug, Clone)]
pub struct PopularityPreference {
    pub mainstream: f64,
    pub moderate: f64,
    pub underground: f64,
}

impl PopularityPreference {
    pub fn alignment_for(&self, tier: PopularityTier) -> f64 {
        match tier {
            PopularityTier::Mainstream => self.mainstream,
            PopularityTier::Moderate => self.moderate,
            PopularityTier::Underground => self.underground,
        }
    }
}

pub struct ExplorationEngine;

impl ExplorationEngine {
    /** Computes exploration tier probabilities from `discovery_depth` and
    gently adapts using Beta posterior success rates from local feedback. */
    pub fn tier_distribution(depth: u8, profile: &TasteProfileStore) -> TierDistribution {
        let base = interpolate_discovery_depth(depth);
        let stats = profile.get_beta_stats("tier:").unwrap_or_default();
        Self::adapt_distribution(base, &stats)
    }

    pub fn adapt_distribution(
        base: TierDistribution,
        stats: &HashMap<String, (f64, f64)>,
    ) -> TierDistribution {
        let mean_for = |key: &str| -> f64 {
            let (a, b) = stats.get(key).copied().unwrap_or((2.0, 2.0));
            // Shrink toward 0.5 until enough observations accumulate
            (a + 1.0) / (a + b + 2.0)
        };
        let c_rate = mean_for("tier:close");
        let a_rate = mean_for("tier:adjacent");
        let e_rate = mean_for("tier:experimental");
        let avg = (c_rate + a_rate + e_rate) / 3.0;

        // Bounded ±0.08 adaptive shift so user's Discovery Depth remains primary control
        let shift = |rate: f64| ((rate - avg) * 0.25).clamp(-0.08, 0.08);
        TierDistribution {
            close: (base.close + shift(c_rate)).max(0.05),
            adjacent: (base.adjacent + shift(a_rate)).max(0.05),
            experimental: if base.experimental == 0.0 {
                0.0
            } else {
                (base.experimental + shift(e_rate)).max(0.0)
            },
        }
        .normalized()
    }

    /** Computes MMR lambda based on Discovery Depth (higher depth -> more diversity). */
    pub fn effective_mmr_lambda(base_lambda: f64, depth: u8) -> f64 {
        let d = depth.min(100) as f64 / 100.0;
        // Depth 0 -> base + 0.12 (more relevance), Depth 100 -> base - 0.15 (more diversity)
        (base_lambda + 0.12 - d * 0.27).clamp(0.40, 0.85)
    }

    /** Learns user preference across Mainstream / Moderate / Underground artists. */
    pub fn popularity_preference(profile: &TasteProfileStore) -> PopularityPreference {
        let stats = profile.get_beta_stats("pop:").unwrap_or_default();
        let rate = |key: &str| -> f64 {
            let (a, b) = stats.get(key).copied().unwrap_or((2.0, 2.0));
            (a / (a + b)).clamp(0.2, 0.9)
        };
        PopularityPreference {
            mainstream: rate("pop:mainstream"),
            moderate: rate("pop:moderate"),
            underground: rate("pop:underground"),
        }
    }

    /** Assigns discovery tier from provenance hop distance, channel, and catalog depth. */
    pub fn classify_tier(
        hop_distance: u8,
        is_adjacent_genre: bool,
        catalog_rank: Option<usize>,
    ) -> DiscoveryTier {
        if hop_distance >= 2 || is_adjacent_genre && catalog_rank.is_some_and(|r| r > 10) {
            DiscoveryTier::Experimental
        } else if is_adjacent_genre || (hop_distance == 1 && catalog_rank.is_some_and(|r| r > 6)) {
            DiscoveryTier::Adjacent
        } else {
            DiscoveryTier::Close
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_exact_presets_and_midpoints() {
        let d0 = interpolate_discovery_depth(0);
        assert!((d0.close - 0.90).abs() < 1e-6);
        assert!((d0.adjacent - 0.10).abs() < 1e-6);
        assert!((d0.experimental - 0.00).abs() < 1e-6);

        let d50 = interpolate_discovery_depth(50);
        assert!((d50.close - 0.55).abs() < 1e-6);
        assert!((d50.adjacent - 0.30).abs() < 1e-6);
        assert!((d50.experimental - 0.15).abs() < 1e-6);

        let d100 = interpolate_discovery_depth(100);
        assert!((d100.close - 0.15).abs() < 1e-6);
        assert!((d100.adjacent - 0.40).abs() < 1e-6);
        assert!((d100.experimental - 0.45).abs() < 1e-6);

        let d12 = interpolate_discovery_depth(12);
        assert!(d12.close < d0.close && d12.close > 0.75);
        assert!((d12.close + d12.adjacent + d12.experimental - 1.0).abs() < 1e-6);
    }

    #[test]
    fn adaptive_shift_respects_bounds_and_zero_experimental_at_depth_zero() {
        let mut stats = HashMap::new();
        stats.insert("tier:experimental".to_string(), (20.0, 1.0));
        stats.insert("tier:close".to_string(), (2.0, 10.0));
        let adapted = ExplorationEngine::adapt_distribution(interpolate_discovery_depth(0), &stats);
        assert_eq!(adapted.experimental, 0.0);

        let adapted50 =
            ExplorationEngine::adapt_distribution(interpolate_discovery_depth(50), &stats);
        assert!(adapted50.experimental > 0.15);
        assert!((adapted50.close + adapted50.adjacent + adapted50.experimental - 1.0).abs() < 1e-6);
    }
}
