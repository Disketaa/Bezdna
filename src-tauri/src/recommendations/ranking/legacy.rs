use std::collections::HashSet;

use crate::config::RadioConfig;
use crate::db::now_epoch;
use crate::recommendations::exploration::{ExplorationEngine, PopularityPreference};
use crate::recommendations::history::HistoryStore;
use crate::recommendations::profile::{ExplicitTrackState, TasteProfileStore};
use crate::recommendations::types::{
    normalize_tag, CandidateChannel, CandidateProvenance, DiscoveryTier, PopularityTier, RadioMode,
    RecommendationCandidate, RecommendationExplanation, RecommendationReasonKind, ScoreBreakdown,
};

#[derive(Debug, Clone)]
pub struct RankedCandidate {
    pub candidate: RecommendationCandidate,
    pub score: f64,
    pub popularity_tier: Option<PopularityTier>,
    pub was_unheard: bool,
    pub explanation: RecommendationExplanation,
    /** Number of times this track has been displayed to the user (all-time). */
    pub exposure_count: u32,
    /** Which pipeline stage produced this candidate (primary vs catalog fallback). */
    pub fallback_stage: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelaxationStage {
    Strict,
    RelaxCooldownTo7Days,
    RelaxCooldownTo1Day,
}

pub struct Ranker;

impl Ranker {
    pub fn rank_candidates(
        candidates: Vec<RecommendationCandidate>,
        profile: &TasteProfileStore,
        history: &HistoryStore,
        mode: &RadioMode,
        config: &RadioConfig,
        min_desired: usize,
        exclude_keys: &HashSet<String>,
    ) -> Vec<RankedCandidate> {
        let now = now_epoch();
        let pop_pref = ExplorationEngine::popularity_preference(profile);
        let pool_pop_bounds = compute_pool_popularity_bounds(&candidates);

        let stages = [
            RelaxationStage::Strict,
            RelaxationStage::RelaxCooldownTo7Days,
            RelaxationStage::RelaxCooldownTo1Day,
        ];

        let mut selected_ranked = Vec::new();
        for stage in stages {
            let mut ranked = Self::score_with_stage(
                &candidates,
                profile,
                history,
                mode,
                config,
                &pop_pref,
                pool_pop_bounds,
                stage,
                now,
                exclude_keys,
            );
            ranked.sort_by(|a, b| b.score.total_cmp(&a.score));
            selected_ranked = ranked;
            if selected_ranked.len() >= min_desired {
                break;
            }
        }
        selected_ranked
    }

    #[allow(clippy::too_many_arguments)]
    fn score_with_stage(
        candidates: &[RecommendationCandidate],
        profile: &TasteProfileStore,
        history: &HistoryStore,
        mode: &RadioMode,
        config: &RadioConfig,
        pop_pref: &PopularityPreference,
        pool_pop_bounds: Option<(f64, f64)>,
        stage: RelaxationStage,
        now: i64,
        exclude_keys: &HashSet<String>,
    ) -> Vec<RankedCandidate> {
        let cooldown_secs = match stage {
            RelaxationStage::Strict => config.cooldown_days as i64 * 86_400,
            RelaxationStage::RelaxCooldownTo7Days => 7 * 86_400,
            RelaxationStage::RelaxCooldownTo1Day => 86_400,
        };

        let target_genre = match mode {
            RadioMode::GenreRadio { genre } => Some(normalize_tag(genre)),
            RadioMode::DeepDiscovery {
                seed_genre: Some(g),
            } => Some(normalize_tag(g)),
            _ => None,
        };

        let mut out = Vec::new();
        for cand in candidates {
            /* Cross-generation diversity: exclude the previous generation's
            displayed keys (except as a last-resort relaxation) so
            regeneration does not replay the same batch. */
            if exclude_keys.contains(&cand.canonical_key)
                && stage != RelaxationStage::RelaxCooldownTo1Day
            {
                continue;
            }
            // Hard exclusions: never ignore explicit dislikes or active-session repeats
            if profile.is_seen_in_session(&cand.canonical_key, cand.recording_mbid.as_deref()) {
                continue;
            }
            let track_pref = profile.get_track_pref(&cand.canonical_key).ok().flatten();
            if let Some(ref pref) = track_pref {
                if pref.explicit_state == ExplicitTrackState::Disliked {
                    continue;
                }
                if stage == RelaxationStage::Strict
                    && (pref.explicit_state == ExplicitTrackState::Liked || pref.play_count > 0)
                {
                    continue;
                }
            }

            let exposure = history.get_exposure(&cand.canonical_key).ok().flatten();
            if let Some(ref exp) = exposure {
                if let Some(last_disc) = exp.last_discovered_at {
                    if now - last_disc < cooldown_secs {
                        continue;
                    }
                }
            }

            let seed_similarity = if cand.provenances.is_empty() {
                None
            } else {
                let best = cand
                    .provenances
                    .iter()
                    .map(|p| p.calibrated_similarity)
                    .fold(0.0_f64, f64::max);
                let unique_channels: HashSet<CandidateChannel> =
                    cand.provenances.iter().map(|p| p.channel).collect();
                let multi_bonus =
                    ((unique_channels.len().saturating_sub(1)) as f64 * 0.06).min(0.12);
                Some((best + multi_bonus).clamp(0.0, 1.0))
            };

            let lt_artist = profile
                .long_term_artist_affinity(&cand.artist, now)
                .ok()
                .flatten();
            let lt_tags = profile
                .long_term_tag_affinity(&cand.tags, now)
                .ok()
                .flatten();
            let long_term_affinity = match (lt_artist, lt_tags) {
                (Some(a), Some(t)) => Some(0.6 * a + 0.4 * t),
                (Some(a), None) => Some(a),
                (None, Some(t)) => Some(t),
                (None, None) => None,
            };

            let session_affinity = profile.session_affinity(&cand.artist, &cand.tags, now);

            let was_unheard = track_pref.as_ref().map_or(true, |p| p.play_count == 0)
                && exposure.as_ref().map_or(true, |e| e.played_count == 0);
            let mut novelty: f64 = if was_unheard { 0.85 } else { 0.25 };
            if lt_artist.is_none() {
                novelty = (novelty + 0.15).min(1.0);
            }
            if matches!(mode, RadioMode::DeepDiscovery { .. })
                && cand.tier == DiscoveryTier::Experimental
            {
                novelty = (novelty + 0.10).min(1.0);
            }

            let genre_relevance = compute_genre_relevance(cand, target_genre.as_deref());
            /* Genre isolation gate: when a genre context is active, reject
            candidates without sufficient evidence of relevance. Popularity
            and availability cannot override this — it runs before scoring. */
            if target_genre.is_some() {
                let ok = genre_relevance.is_some_and(|g| g >= config.min_genre_relevance);
                if !ok {
                    continue;
                }
            }
            let (popularity_tier, popularity_alignment) =
                compute_popularity_alignment(cand, pool_pop_bounds, pop_pref, mode);

            let mut repetition_penalty = 0.0;
            if let Some(ref exp) = exposure {
                if exp.ignored_count > 0 {
                    repetition_penalty +=
                        config.ignored_penalty * (exp.ignored_count.min(3) as f64);
                }
                if exp.played_count > 0 {
                    repetition_penalty += 0.20;
                }
            }

            /* Strong penalty for globally overexposed recordings (displayed many
            times across generations), so the same track stops dominating. */
            let exposure_count = exposure.as_ref().map_or(0, |e| e.recommended_count);
            let overexposure_penalty = (exposure_count as f64 * 0.05).min(0.60);

            let mut negative_feedback_penalty = 0.0;
            if let Some(ref pref) = track_pref {
                if pref.skip_count > 0 && pref.explicit_state != ExplicitTrackState::Liked {
                    negative_feedback_penalty += 0.25 * (pref.skip_count.min(3) as f64);
                }
            }
            if let Some(lt_a) = lt_artist {
                if lt_a < 0.35 {
                    negative_feedback_penalty += (0.35 - lt_a) * 0.8;
                }
            }

            let w = &config.ranking;
            let features: [(Option<f64>, f64); 6] = [
                (seed_similarity, w.seed_similarity),
                (long_term_affinity, w.long_term_affinity),
                (session_affinity, w.session_affinity),
                (Some(novelty), w.novelty),
                (genre_relevance, w.genre_relevance),
                (popularity_alignment, w.popularity_alignment),
            ];
            let mut weighted_sum = 0.0;
            let mut weight_total = 0.0;
            for (val_opt, weight) in features {
                if let Some(val) = val_opt {
                    weighted_sum += val * weight;
                    weight_total += weight;
                }
            }
            let base_score = if weight_total > 0.0 {
                weighted_sum / weight_total
            } else {
                0.5
            };
            let final_score = (base_score
                - repetition_penalty
                - negative_feedback_penalty
                - overexposure_penalty)
                .clamp(-1.0, 1.5);

            let breakdown = ScoreBreakdown {
                seed_similarity,
                long_term_affinity,
                session_affinity,
                novelty: Some(novelty),
                genre_relevance,
                popularity_alignment,
                repetition_penalty,
                negative_feedback_penalty,
                overexposure_penalty,
                final_score,
            };

            let explanation = build_explanation(cand, &breakdown, was_unheard, lt_artist.is_none());
            let fallback_stage = fallback_stage_for(&cand.provenances);

            out.push(RankedCandidate {
                candidate: cand.clone(),
                score: final_score,
                popularity_tier,
                was_unheard,
                explanation,
                exposure_count,
                fallback_stage,
            });
        }
        out
    }
}

fn compute_genre_relevance(
    cand: &RecommendationCandidate,
    target_genre: Option<&str>,
) -> Option<f64> {
    if let Some(target) = target_genre {
        // Exact tag evidence is the only strong signal.
        if cand.tags.iter().any(|t| normalize_tag(t) == target) {
            return Some(1.0);
        }
        // Adjacent-genre provenance is a weaker but acceptable signal.
        if cand
            .provenances
            .iter()
            .any(|p| p.channel == CandidateChannel::AdjacentGenre)
        {
            return Some(0.60);
        }
        /* A candidate that merely has *some* tags but none matching the target
        is not relevant enough — return a low value so the gate rejects it. */
        if !cand.tags.is_empty() {
            return Some(0.20);
        }
        return None;
    }
    if cand.tags.is_empty() {
        None
    } else {
        Some(0.65)
    }
}

fn compute_pool_popularity_bounds(candidates: &[RecommendationCandidate]) -> Option<(f64, f64)> {
    let mut min_log = f64::INFINITY;
    let mut max_log = f64::NEG_INFINITY;
    for c in candidates {
        if let Some(pop) = raw_popularity_metric(c) {
            let l = (1.0 + pop as f64).ln();
            if l < min_log {
                min_log = l;
            }
            if l > max_log {
                max_log = l;
            }
        }
    }
    if min_log.is_finite() && max_log.is_finite() {
        Some((min_log, max_log))
    } else {
        None
    }
}

fn raw_popularity_metric(c: &RecommendationCandidate) -> Option<u64> {
    c.total_user_count.or(c.total_listen_count)
}

fn compute_popularity_alignment(
    cand: &RecommendationCandidate,
    bounds: Option<(f64, f64)>,
    pop_pref: &PopularityPreference,
    mode: &RadioMode,
) -> (Option<PopularityTier>, Option<f64>) {
    let Some(raw) = raw_popularity_metric(cand) else {
        return (None, None);
    };
    let tier = PopularityTier::from_listen_stats(cand.total_user_count, cand.total_listen_count);
    let Some(tier) = tier else {
        return (None, None);
    };

    let rel_norm = match bounds {
        Some((min_l, max_l)) if (max_l - min_l) > 0.25 => {
            let l = (1.0 + raw as f64).ln();
            ((l - min_l) / (max_l - min_l)).clamp(0.0, 1.0)
        }
        _ => 0.5,
    };

    let mut alignment = pop_pref.alignment_for(tier);
    if matches!(mode, RadioMode::DeepDiscovery { .. }) {
        alignment = 0.65 * alignment + 0.35 * (1.0 - rel_norm);
    } else {
        alignment = 0.75 * alignment + 0.25 * (1.0 - (rel_norm - 0.45).abs());
    }
    (Some(tier), Some(alignment.clamp(0.0, 1.0)))
}

fn build_explanation(
    cand: &RecommendationCandidate,
    scores: &ScoreBreakdown,
    was_unheard: bool,
    unfamiliar_artist: bool,
) -> RecommendationExplanation {
    let best_prov = cand
        .provenances
        .iter()
        .max_by(|a, b| a.calibrated_similarity.total_cmp(&b.calibrated_similarity))
        .cloned()
        .unwrap_or_else(|| crate::recommendations::types::CandidateProvenance {
            channel: CandidateChannel::GenreDiscovery,
            seed_label: "Discovery".to_string(),
            hop_distance: 1,
            calibrated_similarity: 0.5,
            path: vec![],
        });

    let mut evidence = Vec::new();
    for p in cand.provenances.iter().take(2) {
        if !p.path.is_empty() {
            evidence.push(p.path.join(" → "));
        }
    }
    if !cand.tags.is_empty() {
        evidence.push(format!(
            "Tags: {}",
            cand.tags
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    let (kind, summary) = match best_prov.channel {
        CandidateChannel::RecordingDiscovery => (
            RecommendationReasonKind::SimilarToLikedTrack,
            format!("Similar to {}", best_prov.seed_label),
        ),
        CandidateChannel::ArtistDiscovery => {
            if unfamiliar_artist
                && was_unheard
                && scores.long_term_affinity.is_some_and(|v| v > 0.58)
            {
                (
                    RecommendationReasonKind::UnfamiliarMatchingTaste,
                    format!(
                        "Discovering unfamiliar artist related to {}",
                        best_prov.seed_label
                    ),
                )
            } else {
                (
                    RecommendationReasonKind::RelatedToFavoriteArtist,
                    format!("Related to {}", best_prov.seed_label),
                )
            }
        }
        CandidateChannel::AdjacentGenre => (
            RecommendationReasonKind::NeighboringGenre,
            format!("Exploring adjacent genre: {}", best_prov.seed_label),
        ),
        CandidateChannel::GraphExploration => (
            RecommendationReasonKind::DeepCatalogCut,
            format!("Graph discovery via {}", best_prov.seed_label),
        ),
        CandidateChannel::CachedFallback => (
            RecommendationReasonKind::CachedDiscovery,
            format!("Cached discovery for {}", best_prov.seed_label),
        ),
        CandidateChannel::SoundCloudRelated => (
            RecommendationReasonKind::SimilarToLikedTrack,
            format!("Related to {}", best_prov.seed_label),
        ),
        CandidateChannel::SoundCloudArtistCatalog => (
            RecommendationReasonKind::RelatedToFavoriteArtist,
            format!("More from {}", best_prov.seed_label),
        ),
        CandidateChannel::SoundCloudTagDiscovery => (
            RecommendationReasonKind::GenreSceneExploration,
            format!("Exploring {} scene", best_prov.seed_label),
        ),
        CandidateChannel::GenreDiscovery => {
            if unfamiliar_artist && scores.session_affinity.is_some_and(|s| s > 0.58) {
                (
                    RecommendationReasonKind::UnfamiliarMatchingTaste,
                    format!("Discovering unfamiliar {} artist", best_prov.seed_label),
                )
            } else {
                (
                    RecommendationReasonKind::GenreSceneExploration,
                    format!("Exploring {} scene", best_prov.seed_label),
                )
            }
        }
    };

    RecommendationExplanation {
        kind,
        summary,
        evidence,
        channel: best_prov.channel,
        tier: cand.tier,
        scores: scores.clone(),
    }
}

fn fallback_stage_for(provenances: &[CandidateProvenance]) -> String {
    let channel = provenances
        .iter()
        .map(|p| p.channel)
        .max_by_key(|c| match c {
            CandidateChannel::SoundCloudRelated
            | CandidateChannel::SoundCloudArtistCatalog
            | CandidateChannel::SoundCloudTagDiscovery => 3,
            CandidateChannel::CachedFallback => 2,
            CandidateChannel::GraphExploration | CandidateChannel::AdjacentGenre => 1,
            _ => 0,
        });
    match channel {
        Some(CandidateChannel::SoundCloudArtistCatalog) => "catalog_artist".to_string(),
        Some(CandidateChannel::SoundCloudRelated) => "catalog_related".to_string(),
        Some(CandidateChannel::SoundCloudTagDiscovery) => "catalog_tag".to_string(),
        Some(CandidateChannel::CachedFallback) => "cached_fallback".to_string(),
        Some(CandidateChannel::GraphExploration) => "graph".to_string(),
        Some(CandidateChannel::AdjacentGenre) => "adjacent_genre".to_string(),
        _ => "primary".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::recommendations::types::CandidateProvenance;

    fn make_candidate(
        artist: &str,
        title: &str,
        sim: Option<f64>,
        users: Option<u64>,
    ) -> RecommendationCandidate {
        RecommendationCandidate {
            canonical_key: crate::recommendations::types::canonical_track_key(artist, title),
            recording_mbid: None,
            artist_mbid: None,
            artist: artist.to_string(),
            title: title.to_string(),
            normalized_artist: crate::recommendations::types::normalize_artist(artist),
            normalized_title: crate::recommendations::types::normalize_title(title),
            duration_ms: Some(200_000),
            total_listen_count: users.map(|u| u * 6),
            total_user_count: users,
            catalog_rank: Some(3),
            tags: vec!["breakcore".to_string()],
            related_artists: Vec::new(),
            related_recordings: Vec::new(),
            provenances: sim
                .map(|s| {
                    vec![CandidateProvenance {
                        channel: CandidateChannel::RecordingDiscovery,
                        seed_label: "Seed".to_string(),
                        hop_distance: 1,
                        calibrated_similarity: s,
                        path: vec![],
                    }]
                })
                .unwrap_or_default(),
            tier: DiscoveryTier::Close,
            native_track: None,
        }
    }

    #[test]
    fn missing_metadata_redistributes_weights_instead_of_penalizing() {
        let db = Database::open_in_memory().unwrap();
        let store = TasteProfileStore::new(db.clone(), RadioConfig::default());
        let hist = HistoryStore::new(db);
        let c_full = make_candidate("Artist A", "Track 1", Some(0.8), Some(5_000));
        let c_sparse = make_candidate("Artist B", "Track 2", Some(0.8), None);
        let ranked = Ranker::rank_candidates(
            vec![c_full, c_sparse],
            &store,
            &hist,
            &RadioMode::ForYou,
            &RadioConfig::default(),
            2,
            &HashSet::new(),
        );
        assert_eq!(ranked.len(), 2);
        assert!((ranked[0].score - ranked[1].score).abs() < 0.25);
    }

    #[test]
    fn explicitly_disliked_tracks_are_never_recommended_even_on_relaxation() {
        let db = Database::open_in_memory().unwrap();
        let store = TasteProfileStore::new(db.clone(), RadioConfig::default());
        let hist = HistoryStore::new(db);
        store
            .apply_feedback_persistence(
                "Artist Bad",
                "Bad Track",
                None,
                None,
                &[],
                crate::recommendations::types::FeedbackType::Dislike,
                -5.0,
                -5.0,
                None,
                None,
                None,
                None,
                now_epoch(),
            )
            .unwrap();

        let bad = make_candidate("Artist Bad", "Bad Track", Some(0.99), Some(2_000));
        let good = make_candidate("Artist Good", "Good Track", Some(0.60), Some(2_000));
        let ranked = Ranker::rank_candidates(
            vec![bad, good],
            &store,
            &hist,
            &RadioMode::ForYou,
            &RadioConfig::default(),
            5,
            &HashSet::new(),
        );
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].candidate.artist, "Artist Good");
    }
}
