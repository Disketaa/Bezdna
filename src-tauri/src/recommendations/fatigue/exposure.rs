/*! Exposure tracking: distinguishes Candidate Pool inclusion (0 exposure)
from shown, buffered, and actually listened tracks, with normalized decay. */

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::recommendations::fatigue::recovery::{recover_load, saturate_load};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExposureKind {
    Shown,
    Buffered,
    Listened,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExposureRecord {
    pub shown_count: u32,
    pub buffered_count: u32,
    pub listened_count: u32,
    pub exposure_load: f64,
    pub last_exposed_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExposureTracker {
    pub records: HashMap<String, ExposureRecord>,
}

impl ExposureTracker {
    /** Records an exposure event. Candidate Pool generation must NOT call this. */
    pub fn record(
        &mut self,
        canonical_key: &str,
        kind: ExposureKind,
        now: i64,
        half_life_secs: f64,
    ) {
        let entry = self.records.entry(canonical_key.to_string()).or_default();
        entry.exposure_load = recover_load(
            entry.exposure_load,
            entry.last_exposed_at,
            now,
            half_life_secs,
        );
        let weight = match kind {
            ExposureKind::Shown => 0.4,
            ExposureKind::Buffered => 0.25,
            ExposureKind::Listened => 1.0,
        };
        match kind {
            ExposureKind::Shown => entry.shown_count += 1,
            ExposureKind::Buffered => entry.buffered_count += 1,
            ExposureKind::Listened => entry.listened_count += 1,
        }
        entry.exposure_load += weight;
        entry.last_exposed_at = now.max(entry.last_exposed_at);
    }

    pub fn normalized_exposure_fatigue(
        &self,
        canonical_key: &str,
        now: i64,
        half_life_secs: f64,
    ) -> f64 {
        let Some(rec) = self.records.get(canonical_key) else {
            return 0.0;
        };
        let load = recover_load(rec.exposure_load, rec.last_exposed_at, now, half_life_secs);
        saturate_load(load, 2.5)
    }

    pub fn prune_stale(&mut self, now: i64, max_age_secs: i64) {
        self.records
            .retain(|_, r| now.saturating_sub(r.last_exposed_at) <= max_age_secs);
    }
}
