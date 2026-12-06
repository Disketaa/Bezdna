/*! Bezdna Ranking Engine (provider-independent, zero network I/O). */

use std::collections::HashMap;

use crate::recommendations::candidates::pool::CandidatePool;
use crate::recommendations::intelligence::cold_start::ColdStartStage;
use crate::recommendations::intelligence::genre::classify_genre;
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::ranking::config::{AdaptiveWeightMode, RankingV2Config};
use crate::recommendations::ranking::explanation::build_reasons;
use crate::recommendations::ranking::features::CandidateFeatures;
use crate::recommendations::ranking::scorers::genre::GenreMatch;
use crate::recommendations::ranking::scorers::genre::GenreScorer;
use crate::recommendations::ranking::scorers::long_term::LongTermScorer;
use crate::recommendations::ranking::scorers::provider::ProviderScorer;
use crate::recommendations::ranking::scorers::session::SessionScorer;
use crate::recommendations::ranking::scorers::short_term::ShortTermScorer;
use crate::recommendations::ranking::scorers::CandidateScorer;
use crate::recommendations::ranking::scoring::{
    artist_relationship, has_anchor_context, seed_relationship, track_relationship,
    ContextCompatibility, EffectiveWeights, RankedPoolItem, RankingContext, ScoreBreakdownV2,
};

pub struct BezdnaRankingEngine {
    #[cfg(test)]
    pub(crate) ranked_candidates: std::sync::atomic::AtomicUsize,
    config: RankingV2Config,
    session_scorer: SessionScorer,
    short_term_scorer: ShortTermScorer,
    long_term_scorer: LongTermScorer,
    genre_scorer: GenreScorer,
    provider_scorer: ProviderScorer,
}

impl BezdnaRankingEngine {
    pub fn new(config: RankingV2Config) -> Self {
        let genre_scorer = GenreScorer::new(config.genre_match_scores.clone());
        Self {
            #[cfg(test)]
            ranked_candidates: std::sync::atomic::AtomicUsize::new(0),
            config,
            session_scorer: SessionScorer,
            short_term_scorer: ShortTermScorer,
            long_term_scorer: LongTermScorer,
            genre_scorer,
            provider_scorer: ProviderScorer,
        }
    }

    pub fn detect_weight_mode(
        &self,
        snap: &UserTasteSnapshot,
        ctx: &RankingContext,
    ) -> AdaptiveWeightMode {
        if matches!(snap.cold_start_stage, ColdStartStage::EmptyProfile) {
            return AdaptiveWeightMode::ColdStart;
        }
        if ctx.rapid_shift_detected {
            return AdaptiveWeightMode::RapidPreferenceShift;
        }
        let sess_len = snap.timescales.session.interactions.len();
        if sess_len == 0 || sess_len < 3 {
            AdaptiveWeightMode::LowConfidenceSession
        } else if matches!(snap.cold_start_stage, ColdStartStage::EstablishedProfile) {
            AdaptiveWeightMode::EstablishedProfile
        } else {
            AdaptiveWeightMode::StableSession
        }
    }

    /** Ranks `pool` deterministically with zero network requests and without
    modifying or regenerating the underlying `CandidatePool`. */
    pub fn rank(
        &self,
        pool: &CandidatePool,
        snap: &UserTasteSnapshot,
        ctx: &RankingContext,
    ) -> Vec<RankedPoolItem> {
        #[cfg(test)]
        self.ranked_candidates
            .fetch_add(pool.items.len(), std::sync::atomic::Ordering::Relaxed);
        let mut enriched_ctx = ctx.clone();
        if enriched_ctx.source_list_sizes.is_empty() {
            let mut counts: HashMap<String, usize> = HashMap::new();
            for item in &pool.items {
                *counts
                    .entry(format!("{:?}", item.primary_origin.source_kind))
                    .or_insert(0) += 1;
            }
            enriched_ctx.source_list_sizes = counts;
        }
        if enriched_ctx.precomputed_target_genres.is_empty() {
            enriched_ctx.precomputed_target_genres = enriched_ctx
                .seed_genres
                .iter()
                .filter_map(|g| classify_genre(g).map(|c| (c.name, 1.0)))
                .collect();
        }

        let mode = self.detect_weight_mode(snap, &enriched_ctx);
        let weights = EffectiveWeights::compute(&self.config.weights, mode, &self.config.ablation);

        let mut ranked: Vec<RankedPoolItem> = pool
            .items
            .iter()
            .map(|cand| {
                let features = CandidateFeatures::extract(cand, snap);
                let s_out = self.session_scorer.score(&features, &enriched_ctx, snap);
                let st_out = self.short_term_scorer.score(&features, &enriched_ctx, snap);
                let lt_out = self.long_term_scorer.score(&features, &enriched_ctx, snap);
                let g_out = self.genre_scorer.score(&features, &enriched_ctx, snap);
                let p_out = self.provider_scorer.score(&features, &enriched_ctx, snap);
                let (artist_score, artist_confidence) =
                    artist_relationship(&features, &enriched_ctx, g_out.genre_match);
                let (track_score, track_confidence) = track_relationship(&features, &enriched_ctx);
                let (seed_score, seed_confidence) =
                    seed_relationship(&features, &enriched_ctx, g_out.genre_match);
                let context_compatibility = ContextCompatibility::evaluate(
                    g_out.score,
                    artist_score,
                    track_score,
                    seed_score,
                    g_out.confidence,
                    artist_confidence,
                    track_confidence,
                    seed_confidence,
                    g_out.genre_match,
                );

                let base_score = weights.session * s_out.score
                    + weights.short_term * st_out.score
                    + weights.long_term * lt_out.score
                    + weights.genre * g_out.score
                    + weights.provider * p_out.score;
                /* Anchor-linked candidates with neutral profile history still outrank
                unrelated profile familiarity and broad genre overlap. Low-confidence
                broad genre conflicts receive a smaller bounded bonus. */
                let final_score = if has_anchor_context(&enriched_ctx)
                    && context_compatibility.has_confirmed_relationship()
                {
                    if context_compatibility.genre_match != Some(GenreMatch::Mismatch) {
                        (0.70 * base_score + 0.30 * context_compatibility.score).clamp(0.0, 1.0)
                    } else if context_compatibility.genre_confidence < 0.25 {
                        (0.82 * base_score + 0.18 * context_compatibility.score).clamp(0.0, 1.0)
                    } else {
                        base_score
                    }
                } else {
                    base_score
                };

                let overall_confidence = (weights.session * s_out.confidence
                    + weights.short_term * st_out.confidence
                    + weights.long_term * lt_out.confidence
                    + weights.genre * g_out.confidence
                    + weights.provider * p_out.confidence)
                    .clamp(0.0, 1.0);

                let mut extra_reasons = Vec::new();
                extra_reasons.extend(lt_out.reasons);
                extra_reasons.extend(g_out.reasons);

                let reasons = build_reasons(
                    &features,
                    s_out.score,
                    st_out.score,
                    lt_out.score,
                    g_out.score,
                    g_out.available,
                    extra_reasons,
                );

                RankedPoolItem {
                    candidate: cand.clone(),
                    breakdown: ScoreBreakdownV2 {
                        final_score,
                        session_score: s_out.score,
                        short_term_score: st_out.score,
                        long_term_score: lt_out.score,
                        genre_score: g_out.score,
                        provider_score: p_out.score,
                        confidence: overall_confidence,
                        context_compatibility,
                        effective_weights: weights.clone(),
                        missing_features: features.missing_features,
                        reasons,
                    },
                }
            })
            .collect();

        // Stable deterministic tie-breaking sort
        ranked.sort_by(|a, b| {
            b.breakdown
                .final_score
                .total_cmp(&a.breakdown.final_score)
                .then_with(|| a.candidate.source_rank.cmp(&b.candidate.source_rank))
                .then_with(|| {
                    a.candidate
                        .track
                        .canonical_key
                        .cmp(&b.candidate.track.canonical_key)
                })
        });

        ranked
    }
}

impl Default for BezdnaRankingEngine {
    fn default() -> Self {
        Self::new(RankingV2Config::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::candidates::pool::PooledCandidate;
    use crate::recommendations::config::RecommendationEngineConfig;
    use crate::recommendations::intelligence::ListeningIntelligenceEngine;
    use crate::recommendations::models::{ArtistIdentity, CandidateOrigin, CandidateSourceKind};

    #[test]
    fn verified_anchor_relationship_outscores_unrelated_profile_familiarity_with_broad_genre() {
        let mut snap =
            ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
        snap.cold_start_stage = ColdStartStage::EstablishedProfile;
        let template =
            crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);
        let mut broad_fam = template.clone();
        broad_fam.canonical_key = "broad_fam".into();
        broad_fam.artists = vec![ArtistIdentity::from_provider(
            "test",
            Some("fam"),
            "Familiar Broad Artist",
        )];
        broad_fam.genres = vec!["Electronic".into()];

        let mut fam_artist_state =
            crate::recommendations::intelligence::artist::ArtistIntelligence::new(
                &broad_fam.artists[0],
            );
        fam_artist_state.long_term_affinity = 6.0;
        fam_artist_state.short_term_affinity = 4.0;
        fam_artist_state.confidence_score = 0.8;
        snap.artists
            .artists
            .insert(broad_fam.artists[0].id.0.clone(), fam_artist_state);

        let mut anchor_linked = template;
        anchor_linked.canonical_key = "anchor_linked".into();
        anchor_linked.artists = vec![ArtistIdentity::from_provider(
            "test",
            Some("linked"),
            "Anchor Linked Artist",
        )];
        anchor_linked.genres = vec!["Electronic".into()];

        let pool = CandidatePool {
            items: vec![
                PooledCandidate {
                    track: broad_fam,
                    primary_origin: CandidateOrigin {
                        provider: "test".into(),
                        source_kind: CandidateSourceKind::PersonalWave,
                        station_id: None,
                        seed_ref: None,
                        raw_score: None,
                        requested_language_constraint: None,
                    },
                    all_origins: Vec::new(),
                    seed_label: None,
                    fetched_at: 100,
                    source_rank: 0,
                    profile_link: None,
                    playable: true,
                    cache_hit: false,
                },
                PooledCandidate {
                    track: anchor_linked,
                    primary_origin: CandidateOrigin {
                        provider: "test".into(),
                        source_kind: CandidateSourceKind::TrackRadio,
                        station_id: None,
                        seed_ref: Some("seed-track".into()),
                        raw_score: None,
                        requested_language_constraint: None,
                    },
                    all_origins: Vec::new(),
                    seed_label: None,
                    fetched_at: 100,
                    source_rank: 1,
                    profile_link: None,
                    playable: true,
                    cache_hit: false,
                },
            ],
            target_size: 2,
            created_at: 100,
        };
        let ctx = RankingContext {
            anchor_track_id: Some("seed-track".into()),
            seed_genres: vec!["Electronic".into()],
            ..RankingContext::default()
        };
        let ranked = BezdnaRankingEngine::default().rank(&pool, &snap, &ctx);
        assert_eq!(ranked[0].candidate.track.canonical_key, "anchor_linked");
        assert!(ranked[0].breakdown.final_score > ranked[1].breakdown.final_score);
    }

    #[test]
    fn low_confidence_mismatch_with_verified_anchor_gets_bounded_bonus_while_unlinked_does_not() {
        use crate::recommendations::candidates::pool::ProfileAffinityLink;
        use crate::recommendations::models::TrackIdentity;
        use crate::sources::GenreSourceLevel;

        let snap =
            ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
        let make =
            |key: &str, aid: &str, genres: &[&str], level: GenreSourceLevel| -> TrackIdentity {
                let mut t = crate::recommendations::evaluation::fixtures::offline_catalog_tracks()
                    .remove(0);
                t.canonical_key = key.into();
                t.artists = vec![ArtistIdentity::from_provider("test", Some(aid), aid)];
                t.genres = genres.iter().map(|s| (*s).to_string()).collect();
                t.genre_source_level = Some(level);
                t
            };

        let anchor = make("anchor", "a0", &["Electronic"], GenreSourceLevel::Track);
        let clean = make("clean", "a1", &["Electronic"], GenreSourceLevel::Artist);
        let conflict_low = make(
            "conflict_low",
            "a2",
            &["Indie", "Pop"],
            GenreSourceLevel::Artist,
        );
        let conflict_high = make(
            "conflict_high",
            "a3",
            &["Black Metal"],
            GenreSourceLevel::Track,
        );
        let unlinked = make("unlinked", "a4", &["Black Metal"], GenreSourceLevel::Track);

        let pool = CandidatePool {
            items: vec![
                PooledCandidate {
                    track: clean,
                    primary_origin: CandidateOrigin {
                        provider: "test".into(),
                        source_kind: CandidateSourceKind::SimilarArtists,
                        station_id: None,
                        seed_ref: Some("a0".into()),
                        raw_score: None,
                        requested_language_constraint: None,
                    },
                    all_origins: Vec::new(),
                    seed_label: None,
                    fetched_at: 100,
                    source_rank: 0,
                    profile_link: Some(ProfileAffinityLink {
                        long_term_affinity: 0.7,
                        short_term_affinity: 0.7,
                        session_affinity: 0.7,
                        matched_via: format!("similar_artists:{}", anchor.artists[0].id.0),
                        additional_similar_artist_ids: Vec::new(),
                    }),
                    playable: true,
                    cache_hit: false,
                },
                PooledCandidate {
                    track: conflict_low,
                    primary_origin: CandidateOrigin {
                        provider: "test".into(),
                        source_kind: CandidateSourceKind::SimilarArtists,
                        station_id: None,
                        seed_ref: Some("a0".into()),
                        raw_score: None,
                        requested_language_constraint: None,
                    },
                    all_origins: Vec::new(),
                    seed_label: None,
                    fetched_at: 100,
                    source_rank: 1,
                    profile_link: Some(ProfileAffinityLink {
                        long_term_affinity: 0.7,
                        short_term_affinity: 0.7,
                        session_affinity: 0.7,
                        matched_via: format!("similar_artists:{}", anchor.artists[0].id.0),
                        additional_similar_artist_ids: Vec::new(),
                    }),
                    playable: true,
                    cache_hit: false,
                },
                PooledCandidate {
                    track: conflict_high,
                    primary_origin: CandidateOrigin {
                        provider: "test".into(),
                        source_kind: CandidateSourceKind::SimilarArtists,
                        station_id: None,
                        seed_ref: Some("a0".into()),
                        raw_score: None,
                        requested_language_constraint: None,
                    },
                    all_origins: Vec::new(),
                    seed_label: None,
                    fetched_at: 100,
                    source_rank: 1,
                    profile_link: Some(ProfileAffinityLink {
                        long_term_affinity: 0.7,
                        short_term_affinity: 0.7,
                        session_affinity: 0.7,
                        matched_via: format!("similar_artists:{}", anchor.artists[0].id.0),
                        additional_similar_artist_ids: Vec::new(),
                    }),
                    playable: true,
                    cache_hit: false,
                },
                PooledCandidate {
                    track: unlinked,
                    primary_origin: CandidateOrigin {
                        provider: "test".into(),
                        source_kind: CandidateSourceKind::PersonalWave,
                        station_id: None,
                        seed_ref: None,
                        raw_score: None,
                        requested_language_constraint: None,
                    },
                    all_origins: Vec::new(),
                    seed_label: None,
                    fetched_at: 100,
                    source_rank: 2,
                    profile_link: None,
                    playable: true,
                    cache_hit: false,
                },
            ],
            target_size: 4,
            created_at: 100,
        };
        let ctx = RankingContext {
            anchor_artist_ids: vec![anchor.artists[0].id.0.clone()],
            seed_genres: vec!["Electronic".into()],
            ..RankingContext::default()
        };
        let ranked = BezdnaRankingEngine::default().rank(&pool, &snap, &ctx);
        assert_eq!(ranked[0].candidate.track.canonical_key, "clean");
        assert_eq!(ranked[1].candidate.track.canonical_key, "conflict_low");
        assert_eq!(ranked[2].candidate.track.canonical_key, "conflict_high");
        assert_eq!(ranked[3].candidate.track.canonical_key, "unlinked");
        assert!(ranked[0].breakdown.final_score > ranked[1].breakdown.final_score);
        assert!(ranked[1].breakdown.final_score > ranked[2].breakdown.final_score);
        assert!(ranked[3].breakdown.final_score < 0.50);
    }
}
