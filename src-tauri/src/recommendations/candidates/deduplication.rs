//! Filtering & Deduplication for Candidate Pool.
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
            let has_proof = |candidate: &PooledCandidate| {
                candidate.profile_link.as_ref().is_some_and(|link| {
                    link.matched_via
                        .strip_prefix("similar_artists:")
                        .is_some_and(|id| !id.is_empty())
                }) && std::iter::once(&candidate.primary_origin)
                    .chain(candidate.all_origins.iter())
                    .any(|origin| {
                        origin.source_kind
                            == crate::recommendations::models::CandidateSourceKind::SimilarArtists
                    })
            };
            if !has_proof(existing) && has_proof(&cand) {
                existing.profile_link = cand.profile_link.clone();
            } else if has_proof(existing) && has_proof(&cand) {
                let source = cand.profile_link.as_ref().unwrap();
                let target = existing.profile_link.as_mut().unwrap();
                let primary_id = target.matched_via.strip_prefix("similar_artists:").unwrap();
                for id in source
                    .matched_via
                    .strip_prefix("similar_artists:")
                    .into_iter()
                    .chain(
                        source
                            .additional_similar_artist_ids
                            .iter()
                            .map(String::as_str),
                    )
                {
                    if !id.is_empty()
                        && id != primary_id
                        && !target
                            .additional_similar_artist_ids
                            .iter()
                            .any(|existing| existing == id)
                    {
                        target.additional_similar_artist_ids.push(id.to_string());
                    }
                }
            }
            let same_primary_origin = same_origin(&existing.primary_origin, &cand.primary_origin);
            let candidate_cache_hit = cand.cache_hit;
            let candidate_fetched_at = cand.fetched_at;
            let mut merged_new_origin = false;
            for origin in std::iter::once(cand.primary_origin).chain(cand.all_origins) {
                if !existing.all_origins.iter().any(|o| same_origin(o, &origin)) {
                    existing.all_origins.push(origin);
                    merged_new_origin = true;
                }
            }
            if same_primary_origin {
                existing.cache_hit = candidate_cache_hit;
                existing.fetched_at = candidate_fetched_at;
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

fn same_origin(
    left: &crate::recommendations::models::CandidateOrigin,
    right: &crate::recommendations::models::CandidateOrigin,
) -> bool {
    left.provider == right.provider
        && left.source_kind == right.source_kind
        && left.station_id == right.station_id
        && left.seed_ref == right.seed_ref
        && left.requested_language_constraint == right.requested_language_constraint
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::candidates::pool::ProfileAffinityLink;
    use crate::recommendations::candidates::strategies::wrap_tracks;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
    use crate::recommendations::models::CandidateSourceKind;

    #[test]
    fn duplicate_preserves_similar_artist_proof_in_either_order() {
        let track = offline_catalog_tracks().remove(0);
        let link = ProfileAffinityLink {
            long_term_affinity: 0.5,
            short_term_affinity: 0.0,
            session_affinity: 0.0,
            matched_via: "similar_artists:bzd:artist:mock:a1".into(),
            additional_similar_artist_ids: Vec::new(),
        };
        let ordinary = wrap_tracks(
            vec![track.clone()],
            "mock",
            CandidateSourceKind::ArtistPopular,
            None,
            None,
            None,
            1,
        )
        .remove(0);
        let similar = wrap_tracks(
            vec![track],
            "mock",
            CandidateSourceKind::SimilarArtists,
            Some("a2".into()),
            None,
            Some(link),
            1,
        )
        .remove(0);
        for candidates in [
            vec![ordinary.clone(), similar.clone()],
            vec![similar.clone(), ordinary.clone()],
        ] {
            let (merged, stats) = filter_and_deduplicate(candidates, &FilterConfig::default());
            assert_eq!(stats.removed_duplicates, 1);
            assert_eq!(
                merged[0].profile_link.as_ref().unwrap().matched_via,
                "similar_artists:bzd:artist:mock:a1"
            );
            assert!(merged[0]
                .all_origins
                .iter()
                .any(|origin| origin.source_kind == CandidateSourceKind::SimilarArtists));
        }
    }

    #[test]
    fn duplicate_preserves_distinct_similar_artist_proofs() {
        let track = offline_catalog_tracks().remove(0);
        let candidate = |id: &str| {
            wrap_tracks(
                vec![track.clone()],
                "mock",
                CandidateSourceKind::SimilarArtists,
                Some(id.into()),
                None,
                Some(ProfileAffinityLink {
                    long_term_affinity: 0.5,
                    short_term_affinity: 0.0,
                    session_affinity: 0.0,
                    matched_via: format!("similar_artists:{id}"),
                    additional_similar_artist_ids: Vec::new(),
                }),
                1,
            )
            .remove(0)
        };
        for ids in [["a1", "a2", "a2"], ["a2", "a1", "a1"]] {
            let (merged, _) = filter_and_deduplicate(
                ids.into_iter().map(candidate).collect(),
                &FilterConfig::default(),
            );
            let link = merged[0].profile_link.as_ref().unwrap();
            assert_eq!(link.matched_via, format!("similar_artists:{}", ids[0]));
            assert_eq!(link.additional_similar_artist_ids, vec![ids[1].to_string()]);
        }
    }
}
