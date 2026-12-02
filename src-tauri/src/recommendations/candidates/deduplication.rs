//! Filtering & Deduplication for Phase 3 Candidate Pool.
//!
//! Excludes unavailable tracks, explicitly blocked tracks, invalid/empty IDs,
//! and exact duplicates while preserving tracks with missing genres and keeping
//! originals distinct from remixes/alternative versions.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::recommendations::candidates::pool::PooledCandidate;

#[derive(Debug, Clone, Default)]
pub struct FilterConfig {
    pub blocked_track_keys: HashSet<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FilterStats {
    pub raw_count: usize,
    pub removed_unavailable: usize,
    pub removed_blocked: usize,
    pub removed_invalid_id: usize,
    pub removed_duplicates: usize,
    pub kept_count: usize,
    pub overlap_count: usize,
}

pub fn filter_and_deduplicate(
    raw: Vec<PooledCandidate>,
    cfg: &FilterConfig,
) -> (Vec<PooledCandidate>, FilterStats) {
    let mut stats = FilterStats {
        raw_count: raw.len(),
        ..Default::default()
    };

    let mut by_key: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<PooledCandidate> = Vec::with_capacity(raw.len());

    for cand in raw {
        if cand.track.id.0.trim().is_empty()
            || cand.track.canonical_key.trim().is_empty()
            || cand.track.external_refs.is_empty()
        {
            stats.removed_invalid_id += 1;
            continue;
        }
        if !cand.playable {
            stats.removed_unavailable += 1;
            continue;
        }
        if cfg.blocked_track_keys.contains(&cand.track.canonical_key) {
            stats.removed_blocked += 1;
            continue;
        }

        if let Some(&idx) = by_key.get(&cand.track.canonical_key) {
            stats.removed_duplicates += 1;
            let existing = &mut out[idx];
            let mut merged_new_origin = false;
            for origin in std::iter::once(cand.primary_origin).chain(cand.all_origins) {
                if !existing
                    .all_origins
                    .iter()
                    .any(|o| o.provider == origin.provider && o.source_kind == origin.source_kind)
                {
                    existing.all_origins.push(origin);
                    merged_new_origin = true;
                }
            }
            if merged_new_origin {
                stats.overlap_count += 1;
            }
            for ext in cand.track.external_refs {
                if !existing
                    .track
                    .external_refs
                    .iter()
                    .any(|e| e.provider == ext.provider && e.external_id == ext.external_id)
                {
                    existing.track.external_refs.push(ext);
                }
            }
            if existing.track.genres.is_empty() && !cand.track.genres.is_empty() {
                existing.track.genres = cand.track.genres;
            }
        } else {
            by_key.insert(cand.track.canonical_key.clone(), out.len());
            out.push(cand);
        }
    }

    stats.kept_count = out.len();
    (out, stats)
}
