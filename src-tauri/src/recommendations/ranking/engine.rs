//! Phase 4 Bezdna Ranking Engine (provider-independent, zero network I/O).

use std::collections::HashMap;

use crate::recommendations::candidates::pool::CandidatePool;
use crate::recommendations::intelligence::cold_start::ColdStartStage;
use crate::recommendations::intelligence::genre::classify_genre;
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::ranking::config::{AdaptiveWeightMode, RankingV2Config};
use crate::recommendations::ranking::explanation::build_reasons;
use crate::recommendations::ranking::features::CandidateFeatures;
use crate::recommendations::ranking::normalization::normalize_signed_affinity;
use crate::recommendations::ranking::scorers::genre::GenreScorer;
use crate::recommendations::ranking::scorers::long_term::LongTermScorer;
use crate::recommendations::ranking::scorers::provider::ProviderScorer;
use crate::recommendations::ranking::scorers::session::SessionScorer;
use crate::recommendations::ranking::scorers::short_term::ShortTermScorer;
use crate::recommendations::ranking::scorers::CandidateScorer;
use crate::recommendations::ranking::scoring::{
    EffectiveWeights, RankedPoolItem, RankingContext, ScoreBreakdownV2,
};

pub struct BezdnaRankingEngine {
    config: RankingV2Config,
    session_scorer: SessionScorer,
    short_term_scorer: ShortTermScorer,
    long_term_scorer: LongTermScorer,
    genre_scorer: GenreScorer,
    provider_scorer: ProviderScorer,
}

impl BezdnaRankingEngine {
    pub fn new(config: RankingV2Config) -> Self {
        Self {
            config,
            session_scorer: SessionScorer,
            short_term_scorer: ShortTermScorer,
            long_term_scorer: LongTermScorer,
            genre_scorer: GenreScorer,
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

    /// Ranks `pool` deterministically with zero network requests and without
    /// modifying or regenerating the underlying `CandidatePool`.
    pub fn rank(
        &self,
        pool: &CandidatePool,
        snap: &UserTasteSnapshot,
        ctx: &RankingContext,
    ) -> Vec<RankedPoolItem> {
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
            let mut target_direct: Vec<(String, f64)> = enriched_ctx
                .seed_genres
                .iter()
                .filter_map(|g| classify_genre(g).map(|c| (c.name, 1.0)))
                .collect();
            if target_direct.is_empty() {
                for (g, v) in &snap.timescales.session.genres {
                    if *v > 0.0 {
                        target_direct.push((g.clone(), normalize_signed_affinity(*v, 6.0)));
                    }
                }
            }
            if target_direct.is_empty() {
                for (g, s) in &snap.timescales.long_term.genres {
                    if s.value > 0.0 {
                        target_direct.push((g.clone(), normalize_signed_affinity(s.value, 10.0)));
                    }
                }
            }
            enriched_ctx.precomputed_target_broad = target_direct
                .iter()
                .filter_map(|(g, _)| classify_genre(g).and_then(|c| c.parent_broad))
                .collect();
            enriched_ctx.precomputed_target_genres = target_direct;
        }

        let mode = self.detect_weight_mode(snap, &enriched_ctx);
        let weights =
            EffectiveWeights::compute(&self.config.weights, mode, &self.config.ablation);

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

                let final_score = weights.session * s_out.score
                    + weights.short_term * st_out.score
                    + weights.long_term * lt_out.score
                    + weights.genre * g_out.score
                    + weights.provider * p_out.score;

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
