use std::collections::{BTreeSet, HashMap};

use crate::config::RadioConfig;
use crate::recommendations::exploration::TierDistribution;
use crate::recommendations::ranking::RankedCandidate;
use crate::recommendations::types::{normalize_tag, CandidateChannel, DiscoveryTier};

pub struct DiversityReranker;

impl DiversityReranker {
    /// Applies Maximal Marginal Relevance (MMR) with artist window constraints,
    /// tier quotas, and multi-channel diversity.
    ///
    /// Note: Candidate similarity here is estimated strictly from ListenBrainz/MusicBrainz
    /// metadata and collaborative relationships (artist identity, tag overlap, graph edges),
    /// NOT acoustic similarity.
    pub fn rerank(
        mut ranked: Vec<RankedCandidate>,
        target_count: usize,
        lambda: f64,
        tier_targets: TierDistribution,
        config: &RadioConfig,
        temperature: f64,
        seed: u64,
    ) -> Vec<RankedCandidate> {
        if ranked.is_empty() || target_count == 0 {
            return Vec::new();
        }
        let max_pick = target_count.min(ranked.len());
        let (q_close, q_adj, q_exp) = tier_targets.counts_for_queue(max_pick);
        let mut selected: Vec<RankedCandidate> = Vec::with_capacity(max_pick);
        let mut selected_tiers = (0usize, 0usize, 0usize);
        let mut channel_counts: HashMap<CandidateChannel, usize> = HashMap::new();

        let min_s = ranked.iter().map(|r| r.score).fold(f64::INFINITY, f64::min);
        let max_s = ranked
            .iter()
            .map(|r| r.score)
            .fold(f64::NEG_INFINITY, f64::max);
        let span = (max_s - min_s).max(1e-6);

        for pick in 0..max_pick {
            if ranked.is_empty() {
                break;
            }
            let best_idx = Self::pick_next_mmr(
                &ranked,
                &selected,
                &channel_counts,
                selected_tiers,
                (q_close, q_adj, q_exp),
                lambda,
                min_s,
                span,
                config,
                temperature,
                seed ^ (pick as u64).wrapping_mul(0x9E37_79B9),
                true,
            )
            .or_else(|| {
                Self::pick_next_mmr(
                    &ranked,
                    &selected,
                    &channel_counts,
                    selected_tiers,
                    (q_close, q_adj, q_exp),
                    lambda,
                    min_s,
                    span,
                    config,
                    temperature,
                    seed ^ (pick as u64).wrapping_mul(0x9E37_79B9),
                    false,
                )
            });

            let Some(idx) = best_idx else {
                break;
            };
            let chosen = ranked.remove(idx);
            match chosen.candidate.tier {
                DiscoveryTier::Close => selected_tiers.0 += 1,
                DiscoveryTier::Adjacent => selected_tiers.1 += 1,
                DiscoveryTier::Experimental => selected_tiers.2 += 1,
            }
            *channel_counts
                .entry(chosen.explanation.channel)
                .or_insert(0) += 1;
            selected.push(chosen);
        }

        selected
    }

    #[allow(clippy::too_many_arguments)]
    fn pick_next_mmr(
        pool: &[RankedCandidate],
        selected: &[RankedCandidate],
        channel_counts: &HashMap<CandidateChannel, usize>,
        selected_tiers: (usize, usize, usize),
        tier_targets: (usize, usize, usize),
        lambda: f64,
        min_s: f64,
        span: f64,
        config: &RadioConfig,
        temperature: f64,
        seed: u64,
        enforce_artist_constraints: bool,
    ) -> Option<usize> {
        let last_artist = selected
            .last()
            .map(|s| s.candidate.normalized_artist.as_str());
        let window_start = selected.len().saturating_sub(config.artist_window_size);
        let window_slice = &selected[window_start..];

        // Collect mmr scores for all eligible candidates.
        let mut scored: Vec<(usize, f64)> = Vec::with_capacity(pool.len());
        for (i, item) in pool.iter().enumerate() {
            if enforce_artist_constraints {
                if config.no_consecutive_same_artist
                    && last_artist == Some(item.candidate.normalized_artist.as_str())
                {
                    continue;
                }
                let artist_in_window = window_slice
                    .iter()
                    .filter(|s| s.candidate.normalized_artist == item.candidate.normalized_artist)
                    .count();
                if artist_in_window >= config.max_artist_in_window {
                    continue;
                }
            }

            let norm_rel = ((item.score - min_s) / span).clamp(0.0, 1.0);
            let max_sim = if selected.is_empty() {
                0.0
            } else {
                selected
                    .iter()
                    .map(|s| metadata_similarity(&item.candidate, &s.candidate))
                    .fold(0.0_f64, f64::max)
            };

            let tier_bonus = match item.candidate.tier {
                DiscoveryTier::Close if selected_tiers.0 < tier_targets.0 => 0.08,
                DiscoveryTier::Adjacent if selected_tiers.1 < tier_targets.1 => 0.10,
                DiscoveryTier::Experimental if selected_tiers.2 < tier_targets.2 => 0.12,
                _ => 0.0,
            };

            let ch_count = channel_counts
                .get(&item.explanation.channel)
                .copied()
                .unwrap_or(0);
            let channel_bonus = if ch_count == 0 { 0.06 } else { 0.0 };

            let mmr = lambda * norm_rel - (1.0 - lambda) * max_sim + tier_bonus + channel_bonus;
            scored.push((i, mmr));
        }

        if scored.is_empty() {
            return None;
        }

        // Deterministic argmax when temperature is ~0 or sampling disabled.
        if temperature <= 1e-6 || !config.stochastic_sampling {
            return scored
                .into_iter()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i);
        }

        // Weighted sampling without replacement: softmax over mmr/temperature.
        let max_mmr = scored
            .iter()
            .map(|(_, s)| *s)
            .fold(f64::NEG_INFINITY, f64::max);
        let weights: Vec<f64> = scored
            .iter()
            .map(|(_, s)| ((s - max_mmr) / temperature).exp())
            .collect();
        let total: f64 = weights.iter().sum();
        if total <= 0.0 {
            return scored
                .into_iter()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i);
        }
        let mut rng = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut roll = next_unit(&mut rng) * total;
        for ((idx, _), w) in scored.iter().zip(weights.iter()) {
            roll -= w;
            if roll <= 0.0 {
                return Some(*idx);
            }
        }
        scored.last().map(|(i, _)| *i)
    }
}

/** SplitMix64 step returning a value in [0, 1). */
fn next_unit(state: &mut u64) -> f64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

pub fn metadata_similarity(
    a: &crate::recommendations::types::RecommendationCandidate,
    b: &crate::recommendations::types::RecommendationCandidate,
) -> f64 {
    if a.normalized_artist == b.normalized_artist {
        return 0.88;
    }
    let mut sim = 0.0_f64;

    if let (Some(ma), Some(mb)) = (&a.recording_mbid, &b.recording_mbid) {
        if a.related_recordings.iter().any(|r| r == mb)
            || b.related_recordings.iter().any(|r| r == ma)
        {
            sim = sim.max(0.65);
        }
    }

    if a.related_artists
        .iter()
        .any(|ra| ra == &b.normalized_artist)
        || b.related_artists
            .iter()
            .any(|rb| rb == &a.normalized_artist)
    {
        sim = sim.max(0.55);
    }

    if !a.tags.is_empty() && !b.tags.is_empty() {
        let ta: BTreeSet<String> = a.tags.iter().map(|t| normalize_tag(t)).collect();
        let tb: BTreeSet<String> = b.tags.iter().map(|t| normalize_tag(t)).collect();
        let inter = ta.intersection(&tb).count() as f64;
        let union = ta.union(&tb).count() as f64;
        if union > 0.0 {
            sim = sim.max(0.45 * (inter / union));
        }
    }

    sim.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::exploration::interpolate_discovery_depth;
    use crate::recommendations::types::{
        CandidateProvenance, RecommendationCandidate, RecommendationExplanation,
        RecommendationReasonKind, ScoreBreakdown,
    };

    fn ranked_stub(artist: &str, title: &str, score: f64, ch: CandidateChannel) -> RankedCandidate {
        RankedCandidate {
            candidate: RecommendationCandidate {
                canonical_key: crate::recommendations::types::canonical_track_key(artist, title),
                recording_mbid: None,
                artist_mbid: None,
                artist: artist.to_string(),
                title: title.to_string(),
                normalized_artist: crate::recommendations::types::normalize_artist(artist),
                normalized_title: crate::recommendations::types::normalize_title(title),
                duration_ms: None,
                total_listen_count: None,
                total_user_count: None,
                catalog_rank: None,
                tags: vec!["ambient".to_string()],
                related_artists: vec![],
                related_recordings: vec![],
                provenances: vec![CandidateProvenance {
                    channel: ch,
                    seed_label: "Seed".to_string(),
                    hop_distance: 1,
                    calibrated_similarity: 0.8,
                    path: vec![],
                }],
                tier: DiscoveryTier::Close,
                native_track: None,
            },
            score,
            popularity_tier: None,
            was_unheard: true,
            explanation: RecommendationExplanation {
                kind: RecommendationReasonKind::GenreSceneExploration,
                summary: "Test".to_string(),
                evidence: vec![],
                channel: ch,
                tier: DiscoveryTier::Close,
                scores: ScoreBreakdown {
                    seed_similarity: Some(0.8),
                    long_term_affinity: None,
                    session_affinity: None,
                    novelty: Some(0.8),
                    genre_relevance: Some(0.8),
                    popularity_alignment: None,
                    repetition_penalty: 0.0,
                    negative_feedback_penalty: 0.0,
                    overexposure_penalty: 0.0,
                    final_score: score,
                },
            },
            exposure_count: 0,
            fallback_stage: "primary".to_string(),
        }
    }

    #[test]
    fn mmr_enforces_no_consecutive_same_artist_and_window_cap() {
        let pool = vec![
            ranked_stub("Artist A", "T1", 0.99, CandidateChannel::RecordingDiscovery),
            ranked_stub("Artist A", "T2", 0.98, CandidateChannel::RecordingDiscovery),
            ranked_stub("Artist A", "T3", 0.97, CandidateChannel::RecordingDiscovery),
            ranked_stub("Artist A", "T4", 0.96, CandidateChannel::RecordingDiscovery),
            ranked_stub("Artist B", "T1", 0.85, CandidateChannel::ArtistDiscovery),
            ranked_stub("Artist C", "T1", 0.80, CandidateChannel::GenreDiscovery),
            ranked_stub("Artist D", "T1", 0.78, CandidateChannel::AdjacentGenre),
            ranked_stub("Artist E", "T1", 0.76, CandidateChannel::GraphExploration),
        ];

        let reranked = DiversityReranker::rerank(
            pool,
            6,
            0.65,
            interpolate_discovery_depth(50),
            &RadioConfig::default(),
            0.0,
            0,
        );
        assert_eq!(reranked.len(), 6);
        for w in reranked.windows(2) {
            assert_ne!(
                w[0].candidate.normalized_artist,
                w[1].candidate.normalized_artist
            );
        }
        let artist_a_count = reranked
            .iter()
            .filter(|r| r.candidate.normalized_artist == "artist a")
            .count();
        assert!(artist_a_count <= 2);
    }
}
