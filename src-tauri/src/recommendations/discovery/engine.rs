/*! Discovery Engine: controlled exploration over Fatigue-adjusted
recommendations without mutating user taste profiles or bypassing Fatigue. */

use std::collections::{HashMap, VecDeque};

use crate::recommendations::discovery::artist_graph::DiscoveryArtistGraph;
use crate::recommendations::discovery::confidence::evaluate_discovery_confidence;
use crate::recommendations::discovery::config::DiscoveryConfig;
use crate::recommendations::discovery::diagnostics::{
    DiscoveryDecision, DiscoveryDiagnostics, DiscoveryReason, DiscoveryRejection,
    DiscoveryRejectionReason,
};
use crate::recommendations::discovery::exploration::AdaptiveExplorationState;
use crate::recommendations::discovery::familiarity::{classify_familiarity, FamiliarityCategory};
use crate::recommendations::discovery::feedback::ProgressiveArtistDiscovery;
use crate::recommendations::discovery::novelty::user_novelty_score;
use crate::recommendations::dive::{DiscoveryPreset, GenreAffinityPreset};
use crate::recommendations::fatigue::cooldown::CooldownStatus;
use crate::recommendations::fatigue::diagnostics::FatigueAdjustedItem;
use crate::recommendations::fatigue::FatigueResult;
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::models::CandidateSourceKind;
use crate::recommendations::ranking::scorers::genre::GenreMatch;
use crate::recommendations::ranking::scoring::{CompatibilityState, ContextCompatibility};

pub struct DiscoveryResult {
    pub decisions: Vec<DiscoveryDecision>,
    pub rejections: Vec<DiscoveryRejection>,
    pub diagnostics: DiscoveryDiagnostics,
}

fn preset_adjustment(
    genre: GenreAffinityPreset,
    discovery: DiscoveryPreset,
    context: &ContextCompatibility,
    category: FamiliarityCategory,
) -> f64 {
    let genre_signal = if matches!(context.genre_match, None | Some(GenreMatch::Unknown))
        || !context.genre_compatibility.is_finite()
    {
        0.0
    } else {
        (context.genre_compatibility.clamp(0.0, 1.0) - 0.5) * 2.0
    };
    let genre_bias = match genre {
        GenreAffinityPreset::Balanced => 0.0,
        GenreAffinityPreset::Strict => 0.1 * genre_signal,
        GenreAffinityPreset::Broad => -0.1 * genre_signal,
    };
    let familiarity = match category {
        FamiliarityCategory::FamiliarTrack => -1.0,
        FamiliarityCategory::NewTrackFamiliarArtist => -0.5,
        FamiliarityCategory::RelatedArtist => 0.25,
        FamiliarityCategory::NewArtist => 0.5,
        FamiliarityCategory::AdjacentGenre | FamiliarityCategory::UnexploredTerritory => 1.0,
    };
    genre_bias
        + match discovery {
            DiscoveryPreset::Balanced => 0.0,
            DiscoveryPreset::Familiar => -0.15 * familiarity,
            DiscoveryPreset::Exploratory => 0.15 * familiarity,
        }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum QuotaBucket {
    FamiliarTrack,
    NewTrackFamiliarArtist,
    RelatedOrNewArtist,
    AdjacentGenre,
    Experimental,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ContextTier {
    Acceptable,
    Preferred,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FallbackTier {
    StrongContext,
    TrackRadio,
    ArtistRadio,
    GenreRadio,
    UnknownWithRelationship,
    AdjacentGenre,
    RelationshipBackedConflict,
    FamiliarAfterCooldown,
    Degraded,
}

impl QuotaBucket {
    fn from_category(cat: FamiliarityCategory) -> Self {
        match cat {
            FamiliarityCategory::FamiliarTrack => Self::FamiliarTrack,
            FamiliarityCategory::NewTrackFamiliarArtist => Self::NewTrackFamiliarArtist,
            FamiliarityCategory::RelatedArtist | FamiliarityCategory::NewArtist => {
                Self::RelatedOrNewArtist
            }
            FamiliarityCategory::AdjacentGenre => Self::AdjacentGenre,
            FamiliarityCategory::UnexploredTerritory => Self::Experimental,
        }
    }
}

#[derive(Clone)]
pub struct DiscoveryEngine {
    config: DiscoveryConfig,
    graph: DiscoveryArtistGraph,
    exploration: AdaptiveExplorationState,
    progressive: ProgressiveArtistDiscovery,
    recent_is_discovery: VecDeque<bool>,
}

fn min_context_confidence(config: &DiscoveryConfig) -> f64 {
    if config.min_context_confidence_for_gate.is_finite() {
        config.min_context_confidence_for_gate.clamp(0.0, 1.0)
    } else {
        0.15
    }
}

fn has_confirmed_context_relationship(context: &ContextCompatibility) -> bool {
    context.has_confirmed_relationship()
        || (context.seed_confidence >= 0.50 && context.seed_relationship >= 0.60)
}

fn has_known_genre_match(context: &ContextCompatibility) -> bool {
    !matches!(context.genre_match, Some(GenreMatch::Unknown) | None)
}

fn effective_genre_confidence(context: &ContextCompatibility, total_confidence: f64) -> f64 {
    if context.genre_confidence.is_finite() && context.genre_confidence > 0.0 {
        context.genre_confidence.clamp(0.0, 1.0)
    } else if !has_confirmed_context_relationship(context) {
        total_confidence
    } else {
        0.0
    }
}

fn is_confirmed_mismatch(context: &ContextCompatibility, min_confidence: f64) -> bool {
    if context.evidence_state == CompatibilityState::ConfirmedMismatch {
        return true;
    }
    if context.genre_match != Some(GenreMatch::Mismatch) {
        return false;
    }
    if has_confirmed_context_relationship(context) {
        return false;
    }
    let confidence = if context.confidence.is_finite() {
        context.confidence.clamp(0.0, 1.0)
    } else {
        0.0
    };
    effective_genre_confidence(context, confidence) >= min_confidence
}

fn context_selection_tier(
    context: &ContextCompatibility,
    category: FamiliarityCategory,
    explicit_preference: bool,
    anchor_is_informative: bool,
    config: &DiscoveryConfig,
) -> Option<ContextTier> {
    let confidence = if context.confidence.is_finite() {
        context.confidence.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let min_confidence = min_context_confidence(config);
    let has_relationship = has_confirmed_context_relationship(context);
    let explicit_familiar_fallback = explicit_preference
        && category == FamiliarityCategory::FamiliarTrack
        && context.genre_match != Some(GenreMatch::Mismatch);

    /* Never allow familiarity, popularity, or quota deficits to override a
    confirmed musical mismatch when no anchor relationship supports it. */
    if is_confirmed_mismatch(context, min_confidence) {
        return None;
    }

    let score = if context.score.is_finite() {
        context.score.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let min_compatibility = if config.min_context_compatibility.is_finite() {
        config.min_context_compatibility.clamp(0.0, 1.0)
    } else {
        0.45
    };
    let preferred_compatibility = if config.preferred_context_compatibility.is_finite() {
        config
            .preferred_context_compatibility
            .clamp(min_compatibility, 1.0)
    } else {
        0.65_f64.max(min_compatibility)
    };

    /* Valid artist or track relationships remain eligible even with a genre tag
    mismatch, though they stay in Acceptable below clean context matches. */
    if has_relationship && context.genre_match == Some(GenreMatch::Mismatch) {
        return Some(ContextTier::Acceptable);
    }

    if anchor_is_informative
        && !explicit_familiar_fallback
        && !has_known_genre_match(context)
        && !has_relationship
    {
        return None;
    }
    if confidence < min_confidence {
        return if anchor_is_informative && !explicit_familiar_fallback && !has_relationship {
            None
        } else {
            Some(ContextTier::Acceptable)
        };
    }

    if score >= preferred_compatibility
        && (context.genre_match != Some(GenreMatch::Related) || has_relationship || score >= 0.80)
    {
        Some(ContextTier::Preferred)
    } else if score >= min_compatibility || explicit_familiar_fallback || has_relationship {
        Some(ContextTier::Acceptable)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn fallback_tier(
    context: &ContextCompatibility,
    category: FamiliarityCategory,
    cooldown_status: &CooldownStatus,
    has_track_radio_origin: bool,
    has_artist_radio_origin: bool,
    has_genre_radio_origin: bool,
    config: &DiscoveryConfig,
) -> FallbackTier {
    let confidence = if context.confidence.is_finite() {
        context.confidence.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let score = if context.score.is_finite() {
        context.score.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let min_confidence = min_context_confidence(config);
    let min_compatibility = if config.min_context_compatibility.is_finite() {
        config.min_context_compatibility.clamp(0.0, 1.0)
    } else {
        0.45
    };
    let preferred_compatibility = if config.preferred_context_compatibility.is_finite() {
        config
            .preferred_context_compatibility
            .clamp(min_compatibility, 1.0)
    } else {
        0.65_f64.max(min_compatibility)
    };
    let has_relationship = has_confirmed_context_relationship(context);

    if has_relationship && context.genre_match == Some(GenreMatch::Mismatch) {
        return FallbackTier::RelationshipBackedConflict;
    }

    let strong_genre_corroborated = !matches!(
        context.genre_match,
        Some(GenreMatch::Mismatch | GenreMatch::Unknown | GenreMatch::Thematic) | None
    ) && (has_relationship
        || (has_genre_radio_origin && context.genre_match != Some(GenreMatch::BroadMatch))
        || (context.genre_match == Some(GenreMatch::Exact) && confidence >= 0.70)
        || (context.genre_match == Some(GenreMatch::Related)
            && score > preferred_compatibility
            && confidence >= 0.70));
    if confidence >= min_confidence && score >= preferred_compatibility && strong_genre_corroborated
    {
        return FallbackTier::StrongContext;
    }
    if confidence >= min_confidence
        && has_track_radio_origin
        && (context.track_relationship >= 0.75 || context.seed_relationship >= 0.75)
    {
        return FallbackTier::TrackRadio;
    }
    if confidence >= min_confidence
        && has_artist_radio_origin
        && context.artist_relationship >= 0.75
    {
        return FallbackTier::ArtistRadio;
    }
    if confidence >= min_confidence
        && has_genre_radio_origin
        && context.genre_compatibility >= min_compatibility
        && !matches!(
            context.genre_match,
            Some(GenreMatch::Mismatch | GenreMatch::Unknown) | None
        )
    {
        return FallbackTier::GenreRadio;
    }
    if confidence >= min_confidence
        && matches!(
            context.genre_match,
            Some(GenreMatch::Related | GenreMatch::BroadMatch)
        )
    {
        return FallbackTier::AdjacentGenre;
    }
    if confidence >= min_confidence
        && context.genre_match == Some(GenreMatch::Unknown)
        && (context.artist_relationship >= 0.75
            || context.track_relationship >= 0.75
            || context.seed_relationship >= 0.60)
    {
        return FallbackTier::UnknownWithRelationship;
    }
    if category == FamiliarityCategory::FamiliarTrack
        && matches!(cooldown_status, CooldownStatus::Clear)
        && context.genre_match != Some(GenreMatch::Mismatch)
        && score >= min_compatibility
    {
        return FallbackTier::FamiliarAfterCooldown;
    }
    FallbackTier::Degraded
}

impl DiscoveryEngine {
    pub fn new(config: DiscoveryConfig) -> Self {
        let graph = DiscoveryArtistGraph::new(config.artist_graph_cache_cap);
        let exploration = AdaptiveExplorationState::new(&config);
        Self {
            config,
            graph,
            exploration,
            progressive: ProgressiveArtistDiscovery::default(),
            recent_is_discovery: VecDeque::with_capacity(20),
        }
    }

    pub fn graph_mut(&mut self) -> &mut DiscoveryArtistGraph {
        &mut self.graph
    }

    pub fn exploration(&self) -> &AdaptiveExplorationState {
        &self.exploration
    }

    pub fn progressive(&self) -> &ProgressiveArtistDiscovery {
        &self.progressive
    }

    pub fn record_reaction(
        &mut self,
        artist_id: &str,
        is_discovery: bool,
        positive: bool,
        negative: bool,
        auto_played_only: bool,
        is_manual_discography_browse: bool,
    ) -> bool {
        let adopted = self.progressive.record_reaction(
            artist_id,
            positive,
            negative,
            auto_played_only,
            &self.config,
        );
        if is_discovery && !auto_played_only {
            self.exploration.record_discovery_reaction(
                positive,
                is_manual_discography_browse,
                &self.config,
            );
        }
        adopted
    }

    pub fn select(
        &mut self,
        fatigue_res: FatigueResult,
        snap: &UserTasteSnapshot,
        limit: usize,
    ) -> DiscoveryResult {
        self.select_with_presets(
            fatigue_res,
            snap,
            limit,
            GenreAffinityPreset::Balanced,
            DiscoveryPreset::Balanced,
        )
    }

    pub fn select_with_presets(
        &mut self,
        fatigue_res: FatigueResult,
        snap: &UserTasteSnapshot,
        limit: usize,
        genre_preset: GenreAffinityPreset,
        discovery_preset: DiscoveryPreset,
    ) -> DiscoveryResult {
        self.select_with_projected_artists(
            fatigue_res,
            snap,
            limit,
            genre_preset,
            discovery_preset,
            None,
        )
    }

    pub(crate) fn select_with_projected_artists(
        &mut self,
        fatigue_res: FatigueResult,
        snap: &UserTasteSnapshot,
        limit: usize,
        genre_preset: GenreAffinityPreset,
        discovery_preset: DiscoveryPreset,
        mut projected: Option<Vec<crate::recommendations::models::TrackIdentity>>,
    ) -> DiscoveryResult {
        use crate::recommendations::dive::artist_diversity::ArtistDiversityPolicy;
        let diversity = ArtistDiversityPolicy::default();
        let seed_artist_ids: Vec<String> = snap
            .artists
            .artists
            .values()
            .filter(|a| a.session_affinity > 0.0 || a.short_term_affinity > 0.0)
            .map(|a| a.artist_id.0.clone())
            .take(3)
            .collect();

        for item in &fatigue_res.items {
            self.graph
                .ingest_candidate_context(&item.item.candidate, &seed_artist_ids);
        }

        let strong_session = snap.timescales.session.interactions.len() >= 8;
        self.exploration.refresh_mode(strong_session, false);

        let (q_fam, q_new_tr_fam, q_rel_art, q_adj, q_exp) =
            self.exploration.effective_shares(&self.config);
        let acceptance = self.exploration.acceptance_rate();
        let context_confidence_floor = min_context_confidence(&self.config);
        let anchor_is_informative = fatigue_res.items.iter().any(|item| {
            let context = &item.item.breakdown.context_compatibility;
            let confidence = context.confidence;
            confidence.is_finite()
                && ((confidence >= context_confidence_floor && has_known_genre_match(context))
                    || has_confirmed_context_relationship(context))
        });

        struct ScoredCand {
            item: FatigueAdjustedItem,
            cat: FamiliarityCategory,
            bucket: QuotaBucket,
            conf: f64,
            novelty: f64,
            combined: f64,
            context_tier: ContextTier,
            fallback_tier: FallbackTier,
        }

        let mut rejections = Vec::new();
        let mut pool: Vec<ScoredCand> = fatigue_res
            .items
            .into_iter()
            .filter_map(|item| {
                let cat = classify_familiarity(
                    &item.item.candidate.track,
                    snap,
                    &self.graph,
                    &self.progressive.adopted_artists,
                );
                let explicit_preference = snap
                    .liked_tracks
                    .contains_key(&item.item.candidate.track.canonical_key);
                let Some(context_tier) = context_selection_tier(
                    &item.item.breakdown.context_compatibility,
                    cat,
                    explicit_preference,
                    anchor_is_informative,
                    &self.config,
                ) else {
                    rejections.push(DiscoveryRejection {
                        item,
                        category: cat,
                        reason: DiscoveryRejectionReason::ContextGate,
                        fallback_state: Some("context_gate".into()),
                    });
                    return None;
                };
                let has_origin = |kind| {
                    item.item.candidate.primary_origin.source_kind == kind
                        || item
                            .item
                            .candidate
                            .all_origins
                            .iter()
                            .any(|origin| origin.source_kind == kind)
                };
                let fallback_tier = fallback_tier(
                    &item.item.breakdown.context_compatibility,
                    cat,
                    &item.fatigue.cooldown_status,
                    has_origin(CandidateSourceKind::TrackRadio),
                    has_origin(CandidateSourceKind::ArtistRadio)
                        || has_origin(CandidateSourceKind::SimilarArtists),
                    has_origin(CandidateSourceKind::GenreRadio),
                    &self.config,
                );
                let conf_res = evaluate_discovery_confidence(
                    &item,
                    cat,
                    &self.graph,
                    acceptance,
                    &self.config,
                );
                if !conf_res.passes_relevance_floor {
                    rejections.push(DiscoveryRejection {
                        item,
                        category: cat,
                        reason: DiscoveryRejectionReason::RelevanceFloor,
                        fallback_state: Some(format!("{fallback_tier:?}")),
                    });
                    return None;
                }
                let prog_boost = item
                    .item
                    .candidate
                    .track
                    .primary_artist_id()
                    .map(|id| self.progressive.progressive_boost(&id.0))
                    .unwrap_or(0.0);
                let novelty = user_novelty_score(cat);
                let combined = (item.fatigue.adjusted_score
                    + prog_boost
                    + preset_adjustment(
                        genre_preset,
                        discovery_preset,
                        &item.item.breakdown.context_compatibility,
                        cat,
                    ))
                .clamp(0.0, 1.2);
                Some(ScoredCand {
                    item,
                    cat,
                    bucket: QuotaBucket::from_category(cat),
                    conf: conf_res.confidence,
                    novelty,
                    combined,
                    context_tier,
                    fallback_tier,
                })
            })
            .collect();
        let eligible_count = pool.len();

        let target_for = |b: QuotaBucket| -> f64 {
            let share = match b {
                QuotaBucket::FamiliarTrack => q_fam,
                QuotaBucket::NewTrackFamiliarArtist => q_new_tr_fam,
                QuotaBucket::RelatedOrNewArtist => q_rel_art,
                QuotaBucket::AdjacentGenre => q_adj,
                QuotaBucket::Experimental => q_exp,
            };
            (limit as f64) * share
        };

        let mut counts: HashMap<QuotaBucket, usize> = HashMap::new();
        let mut new_artist_batch_counts: HashMap<String, usize> = HashMap::new();
        let mut selected = Vec::with_capacity(limit.min(pool.len()));
        let mut diag = DiscoveryDiagnostics::default();
        let recent_disc = self.recent_is_discovery.iter().filter(|&&d| d).count();
        let recent_len = self.recent_is_discovery.len();
        let mut new_artist_slots_used = 0usize;

        while selected.len() < limit && !pool.is_empty() {
            let has_familiar_left = pool.iter().any(|c| {
                projected.as_ref().map_or(true, |previous| {
                    diversity
                        .check(previous, &c.item.item.candidate.track)
                        .is_ok()
                }) && matches!(
                    c.cat,
                    FamiliarityCategory::FamiliarTrack
                        | FamiliarityCategory::NewTrackFamiliarArtist
                )
            });
            let total_window = (recent_len + selected.len() + 1) as f64;
            let disc_so_far = (recent_disc + new_artist_slots_used + 1) as f64;
            let would_exceed_budget =
                (disc_so_far / total_window) > self.config.max_exploration_ratio;
            let best_idx = pool
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    if projected.as_ref().is_some_and(|previous| {
                        diversity
                            .check(previous, &c.item.item.candidate.track)
                            .is_err()
                    }) {
                        return false;
                    }
                    let is_new_art = matches!(
                        c.cat,
                        FamiliarityCategory::RelatedArtist
                            | FamiliarityCategory::NewArtist
                            | FamiliarityCategory::AdjacentGenre
                            | FamiliarityCategory::UnexploredTerritory
                    );
                    if is_new_art && has_familiar_left && would_exceed_budget {
                        return false;
                    }
                    /* Progressive Artist Discovery: do not dump multiple tracks of an
                    unadopted new artist in a single batch. */
                    if is_new_art {
                        if let Some(aid) = c.item.item.candidate.track.primary_artist_id() {
                            if !self.progressive.adopted_artists.contains(&aid.0)
                                && new_artist_batch_counts.get(&aid.0).copied().unwrap_or(0) >= 1
                            {
                                return false;
                            }
                        }
                    }
                    true
                })
                .max_by(|(_, a), (_, b)| {
                    let deficit_a = (target_for(a.bucket)
                        - *counts.get(&a.bucket).unwrap_or(&0) as f64)
                        .max(0.0);
                    let deficit_b = (target_for(b.bucket)
                        - *counts.get(&b.bucket).unwrap_or(&0) as f64)
                        .max(0.0);
                    let compat_a = a.item.item.breakdown.context_compatibility.score;
                    let compat_b = b.item.item.breakdown.context_compatibility.score;
                    let score_a = a.combined + 0.05 * deficit_a.min(1.5) * compat_a;
                    let score_b = b.combined + 0.05 * deficit_b.min(1.5) * compat_b;
                    b.fallback_tier
                        .cmp(&a.fallback_tier)
                        .then_with(|| a.context_tier.cmp(&b.context_tier))
                        .then_with(|| score_a.total_cmp(&score_b))
                })
                .map(|(i, _)| i);

            let Some(idx) = best_idx else { break };
            let chosen = pool.remove(idx);
            if let Some(previous) = &mut projected {
                previous.push(chosen.item.item.candidate.track.clone());
            }
            let mut remaining = Vec::with_capacity(pool.len());
            for candidate in pool.drain(..) {
                if crate::recommendations::fatigue::track::TrackFatigueStore::same_recording(
                    &chosen.item.item.candidate.track,
                    &candidate.item.item.candidate.track,
                ) {
                    rejections.push(DiscoveryRejection {
                        item: candidate.item,
                        category: candidate.cat,
                        reason: DiscoveryRejectionReason::BufferLimit,
                        fallback_state: Some("recording_already_scheduled".into()),
                    });
                } else {
                    remaining.push(candidate);
                }
            }
            pool = remaining;
            *counts.entry(chosen.bucket).or_insert(0) += 1;

            let is_new_chosen = matches!(
                chosen.cat,
                FamiliarityCategory::RelatedArtist
                    | FamiliarityCategory::NewArtist
                    | FamiliarityCategory::AdjacentGenre
                    | FamiliarityCategory::UnexploredTerritory
            );
            if self.recent_is_discovery.len() >= 20 {
                self.recent_is_discovery.pop_front();
            }
            self.recent_is_discovery.push_back(is_new_chosen);
            if is_new_chosen {
                new_artist_slots_used += 1;
                if has_familiar_left && !would_exceed_budget {
                    diag.intentional_exploration_count += 1;
                } else if !has_familiar_left {
                    diag.forced_discovery_no_familiar_count += 1;
                } else {
                    diag.forced_discovery_fatigue_count += 1;
                }
                if let Some(aid) = chosen.item.item.candidate.track.primary_artist_id() {
                    *new_artist_batch_counts.entry(aid.0.clone()).or_insert(0) += 1;
                }
            }

            let reason = match chosen.cat {
                FamiliarityCategory::FamiliarTrack => {
                    diag.familiar_track_count += 1;
                    DiscoveryReason::FamiliarFavorite
                }
                FamiliarityCategory::NewTrackFamiliarArtist => {
                    diag.new_track_familiar_artist_count += 1;
                    DiscoveryReason::NewCutFromKnownArtist
                }
                FamiliarityCategory::RelatedArtist => {
                    diag.related_artist_count += 1;
                    DiscoveryReason::SimilarArtistDiscovery
                }
                FamiliarityCategory::NewArtist => {
                    diag.new_artist_count += 1;
                    DiscoveryReason::GenreSceneDiscovery
                }
                FamiliarityCategory::AdjacentGenre => {
                    diag.adjacent_genre_count += 1;
                    DiscoveryReason::AdjacentGenreBridge
                }
                FamiliarityCategory::UnexploredTerritory => {
                    diag.experimental_count += 1;
                    DiscoveryReason::ExperimentalExploration
                }
            };

            let explanation = format!(
                "{:?} ({:?}, conf={:.2}, novelty={:.2})",
                reason, self.exploration.mode, chosen.conf, chosen.novelty
            );

            selected.push(DiscoveryDecision {
                item: chosen.item,
                category: chosen.cat,
                reason,
                fallback_state: format!("{:?}", chosen.fallback_tier),
                confidence: chosen.conf,
                exploration_mode: self.exploration.mode,
                novelty: chosen.novelty,
                explanation,
            });
        }
        rejections.extend(pool.into_iter().map(|candidate| DiscoveryRejection {
            reason: match projected.as_ref().and_then(|previous| diversity.check(previous, &candidate.item.item.candidate.track).err()) {
                Some(crate::recommendations::dive::artist_diversity::ArtistDiversityRejection::Consecutive) => DiscoveryRejectionReason::ArtistDiversityConsecutive,
                Some(crate::recommendations::dive::artist_diversity::ArtistDiversityRejection::ShortWindow) => DiscoveryRejectionReason::ArtistDiversityShortWindow,
                Some(crate::recommendations::dive::artist_diversity::ArtistDiversityRejection::LongWindow) => DiscoveryRejectionReason::ArtistDiversityLongWindow,
                None => DiscoveryRejectionReason::BufferLimit,
            },
            item: candidate.item,
            category: candidate.cat,
            fallback_state: Some(format!("{:?}", candidate.fallback_tier)),
        }));

        diag.eligible_count = eligible_count;
        diag.selected_count = selected.len();
        let new_disc = diag.related_artist_count
            + diag.new_artist_count
            + diag.adjacent_genre_count
            + diag.experimental_count;
        diag.exploration_budget_utilization = if selected.is_empty() {
            0.0
        } else {
            new_disc as f64 / selected.len() as f64
        };
        diag.needs_candidate_replenishment = selected.len() < limit;

        DiscoveryResult {
            decisions: selected,
            rejections,
            diagnostics: diag,
        }
    }
}

impl Default for DiscoveryEngine {
    fn default() -> Self {
        Self::new(DiscoveryConfig::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::ranking::scorers::genre::GenreMatch;

    #[test]
    fn composition_restrictions_hold_in_every_fallback_tier() {
        use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
        use crate::recommendations::config::RecommendationEngineConfig;
        use crate::recommendations::fatigue::diagnostics::PoolReplenishStatus;
        use crate::recommendations::fatigue::persistence::FatigueSnapshot;
        use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
        use crate::recommendations::intelligence::ListeningIntelligenceEngine;
        use crate::recommendations::models::{
            ArtistIdentity, CandidateOrigin, TrackIdentity, TrackVersionKind,
        };
        use crate::recommendations::ranking::{
            config::RankingV2Config, engine::BezdnaRankingEngine, scoring::RankingContext,
        };
        use std::collections::HashSet;

        let template =
            crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);
        let mut original = template.clone();
        original.canonical_key = "original".into();
        original.title = "Song".into();
        original.version_kind = TrackVersionKind::Original;
        let mut remix = original.clone();
        remix.canonical_key = "remix".into();
        remix.title = "Song (Club Remix)".into();
        remix.version_kind = TrackVersionKind::Remix;
        let mut unrelated = template;
        unrelated.canonical_key = "unrelated".into();
        unrelated.title = "Another Song".into();
        unrelated.artists = vec![ArtistIdentity::from_provider(
            "test",
            Some("other"),
            "Other",
        )];

        let played_at = 100;
        let now = played_at + 1;
        let config = FatigueConfig::default();
        let mut history = FatigueSnapshot::default();
        history.tracks.record_play(
            &original,
            1_000,
            false,
            false,
            played_at,
            config.track_recovery_half_life_secs,
        );
        let cold = FatigueEngine::new(config.clone());
        let hot = FatigueEngine::from_snapshot(config, history);
        assert!(matches!(
            hot.cooldown_status(&remix, false, now),
            CooldownStatus::Active { ref reason, .. } if reason == "recording_cooldown"
        ));
        assert_eq!(
            hot.cooldown_status(&unrelated, false, now),
            CooldownStatus::Clear
        );

        for tier in [
            FallbackTier::StrongContext,
            FallbackTier::TrackRadio,
            FallbackTier::ArtistRadio,
            FallbackTier::GenreRadio,
            FallbackTier::AdjacentGenre,
            FallbackTier::UnknownWithRelationship,
            FallbackTier::RelationshipBackedConflict,
            FallbackTier::FamiliarAfterCooldown,
            FallbackTier::Degraded,
        ] {
            let mut context = ContextCompatibility::default();
            let source = match tier {
                FallbackTier::TrackRadio => CandidateSourceKind::TrackRadio,
                FallbackTier::ArtistRadio => CandidateSourceKind::ArtistRadio,
                FallbackTier::GenreRadio => CandidateSourceKind::GenreRadio,
                _ => CandidateSourceKind::Mock,
            };
            match tier {
                FallbackTier::StrongContext => {
                    context.score = 0.9;
                    context.confidence = 1.0;
                    context.genre_match = Some(GenreMatch::Exact);
                }
                FallbackTier::TrackRadio | FallbackTier::UnknownWithRelationship => {
                    context.confidence = 1.0;
                    context.genre_match = Some(GenreMatch::Unknown);
                    context.seed_relationship = 0.8;
                    context.seed_confidence = 1.0;
                }
                FallbackTier::ArtistRadio => {
                    context.confidence = 1.0;
                    context.genre_match = Some(GenreMatch::Unknown);
                    context.artist_relationship = 0.8;
                    context.artist_confidence = 1.0;
                }
                FallbackTier::RelationshipBackedConflict => {
                    context.score = 0.60;
                    context.confidence = 0.85;
                    context.genre_compatibility = 0.15;
                    context.genre_confidence = 0.65;
                    context.genre_match = Some(GenreMatch::Mismatch);
                    context.artist_relationship = 0.85;
                    context.artist_confidence = 0.85;
                    context.evidence_state = CompatibilityState::RelationshipBackedConflict;
                }
                FallbackTier::GenreRadio | FallbackTier::AdjacentGenre => {
                    context.confidence = 1.0;
                    context.genre_match = Some(GenreMatch::BroadMatch);
                    context.genre_compatibility = 0.55;
                    context.genre_confidence = 0.50;
                }
                FallbackTier::FamiliarAfterCooldown | FallbackTier::Degraded => {}
            }
            let mut snap =
                ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
            let mut discovery = DiscoveryEngine::default();
            for track in [&original, &remix, &unrelated] {
                if tier == FallbackTier::FamiliarAfterCooldown {
                    snap.timescales
                        .long_term
                        .tracks
                        .insert(track.canonical_key.clone(), Default::default());
                }
                discovery
                    .progressive
                    .adopted_artists
                    .extend(track.artists.iter().map(|artist| artist.id.0.clone()));
            }
            let run = |fatigue: &FatigueEngine, tracks: &[(&TrackIdentity, f64)], limit| {
                let origin = CandidateOrigin {
                    provider: "test".into(),
                    source_kind: source,
                    station_id: None,
                    seed_ref: None,
                    raw_score: None,
                    requested_language_constraint: None,
                };
                let pool = CandidatePool {
                    items: tracks
                        .iter()
                        .enumerate()
                        .map(|(i, &(track, _))| PooledCandidate {
                            track: track.clone(),
                            primary_origin: origin.clone(),
                            all_origins: vec![origin.clone()],
                            seed_label: None,
                            fetched_at: now,
                            source_rank: i,
                            profile_link: None,
                            playable: true,
                            cache_hit: false,
                        })
                        .collect(),
                    target_size: tracks.len(),
                    created_at: now,
                };
                let mut ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(
                    &pool,
                    &snap,
                    &RankingContext::default(),
                );
                for item in &mut ranked {
                    item.breakdown.final_score = tracks[item.candidate.source_rank].1;
                    item.breakdown.context_compatibility = context.clone();
                }
                let adjusted = fatigue.apply(ranked, &HashSet::new(), &HashSet::new(), limit, now);
                let diagnostics = adjusted.diagnostics.clone();
                (
                    discovery.clone().select(adjusted, &snap, limit),
                    diagnostics,
                )
            };
            let assert_selected = |result: &DiscoveryResult, keys: &[&str]| {
                assert_eq!(result.decisions.len(), keys.len(), "{tier:?}");
                for (decision, key) in result.decisions.iter().zip(keys) {
                    assert_eq!(
                        &decision.item.item.candidate.track.canonical_key, key,
                        "{tier:?}"
                    );
                    assert_eq!(decision.fallback_state, format!("{tier:?}"));
                }
            };
            let assert_scheduled = |result: &DiscoveryResult| {
                assert_eq!(result.rejections.len(), 1, "{tier:?}");
                let rejected = &result.rejections[0];
                assert_eq!(rejected.item.item.candidate.track.canonical_key, "remix");
                assert!(matches!(
                    rejected.reason,
                    DiscoveryRejectionReason::BufferLimit
                ));
                assert_eq!(
                    rejected.fallback_state.as_deref(),
                    Some("recording_already_scheduled")
                );
            };
            let original = (&original, 0.95);
            let remix = (&remix, 0.85);
            let unrelated = (&unrelated, 0.75);

            let (control, _) = run(&cold, &[remix, unrelated], 2);
            assert_selected(&control, &["remix", "unrelated"]);

            let (scheduled, _) = run(&cold, &[original, remix, unrelated], 3);
            assert_selected(&scheduled, &["original", "unrelated"]);
            assert_scheduled(&scheduled);
            let (starved, _) = run(&cold, &[original, remix], 2);
            assert_selected(&starved, &["original"]);
            assert_scheduled(&starved);
            assert!(
                starved.diagnostics.needs_candidate_replenishment,
                "{tier:?}"
            );

            let (cooled, fatigue) = run(&hot, &[remix, unrelated], 2);
            assert_selected(&cooled, &["unrelated"]);
            assert_eq!(fatigue.cooldown_blocked_count, 1, "{tier:?}");
            assert_eq!(fatigue.cooldown_relaxed_count, 0, "{tier:?}");
            let (starved, fatigue) = run(&hot, &[remix], 1);
            assert_selected(&starved, &[]);
            assert_eq!(fatigue.cooldown_blocked_count, 1, "{tier:?}");
            assert!(matches!(
                fatigue.replenish_status,
                Some(PoolReplenishStatus::NeedsReplenishment { .. })
            ));
            assert!(
                starved.diagnostics.needs_candidate_replenishment,
                "{tier:?}"
            );
        }
    }

    #[test]
    fn diversity_in_discovery_and_fallback_comparison() {
        use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
        use crate::recommendations::config::RecommendationEngineConfig;
        use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
        use crate::recommendations::intelligence::ListeningIntelligenceEngine;
        use crate::recommendations::models::{
            ArtistIdentity, CandidateOrigin, CandidateSourceKind,
        };
        use crate::recommendations::ranking::{
            config::RankingV2Config, engine::BezdnaRankingEngine, scoring::RankingContext,
        };
        use std::collections::{HashMap, HashSet};
        for scenario in ["A", "B", "C", "E"] {
            let template =
                crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);
            let origin = CandidateOrigin {
                provider: "test".into(),
                source_kind: CandidateSourceKind::TrackRadio,
                station_id: None,
                seed_ref: None,
                raw_score: None,
                requested_language_constraint: None,
            };
            let items = (0..20)
                .map(|i| {
                    let mut track = template.clone();
                    let artist = if scenario == "C" || i < 8 {
                        "A".to_string()
                    } else if scenario == "B" && i < 16 {
                        "B".to_string()
                    } else {
                        format!("tail-{i}")
                    };
                    track.artists = vec![ArtistIdentity::from_provider(
                        "test",
                        Some(&artist),
                        &artist,
                    )];
                    if scenario == "E" && (i == 8 || i == 9) {
                        let mut collaborator =
                            ArtistIdentity::from_provider("other", Some("linked-a"), "alias A");
                        collaborator.link_external_ref(
                            crate::recommendations::models::ExternalRef::new("test", "A"),
                        );
                        track.artists.push(collaborator.clone());
                        track.artists.push(collaborator);
                    }
                    track.title = format!("Song {i}");
                    track.canonical_key = format!("track-{i}");
                    PooledCandidate {
                        track,
                        primary_origin: origin.clone(),
                        all_origins: vec![origin.clone()],
                        seed_label: None,
                        fetched_at: 100,
                        source_rank: i,
                        profile_link: None,
                        playable: true,
                        cache_hit: false,
                    }
                })
                .collect();
            let pool = CandidatePool {
                items,
                target_size: 20,
                created_at: 100,
            };
            let snap =
                ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
            let mut ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(
                &pool,
                &snap,
                &RankingContext::default(),
            );
            for item in &mut ranked {
                item.breakdown.final_score = 0.95 - item.candidate.source_rank as f64 * 0.02;
            }
            let config = FatigueConfig {
                forbid_consecutive_primary_artist: false,
                max_artist_in_last_5: usize::MAX,
                max_artist_in_last_20: usize::MAX,
                ..FatigueConfig::default()
            };
            let adjusted =
                FatigueEngine::new(config).apply(ranked, &HashSet::new(), &HashSet::new(), 20, 100);
            let anchor = pool.items[0].track.clone();
            let before_input = FatigueResult {
                items: adjusted.items.clone(),
                diagnostics: adjusted.diagnostics.clone(),
            };
            let mut baseline_engine = DiscoveryEngine::default();
            baseline_engine.progressive.adopted_artists.extend(
                pool.items
                    .iter()
                    .flat_map(|item| item.track.artists.iter().map(|artist| artist.id.0.clone())),
            );
            let mut modified_engine = baseline_engine.clone();
            let before = baseline_engine.select_with_projected_artists(
                before_input,
                &snap,
                10,
                GenreAffinityPreset::Balanced,
                DiscoveryPreset::Balanced,
                None,
            );
            let after = modified_engine.select_with_projected_artists(
                adjusted,
                &snap,
                10,
                GenreAffinityPreset::Balanced,
                DiscoveryPreset::Balanced,
                Some(vec![anchor.clone()]),
            );
            let mut history = vec![anchor];
            let policy =
                crate::recommendations::dive::artist_diversity::ArtistDiversityPolicy::default();
            for decision in &after.decisions {
                assert!(policy
                    .check(&history, &decision.item.item.candidate.track)
                    .is_ok());
                history.push(decision.item.item.candidate.track.clone());
            }
            if scenario == "A" {
                assert_eq!(after.decisions.len(), 10);
            }
            if scenario == "C" {
                assert!(after.decisions.is_empty());
                assert!(after.diagnostics.needs_candidate_replenishment);
            }
            assert!(before.decisions.windows(2).any(|w| w[0]
                .item
                .item
                .candidate
                .track
                .primary_artist_id()
                == w[1].item.item.candidate.track.primary_artist_id()));
            assert!(after.rejections.iter().any(|r| matches!(
                r.reason,
                DiscoveryRejectionReason::ArtistDiversityConsecutive
                    | DiscoveryRejectionReason::ArtistDiversityShortWindow
                    | DiscoveryRejectionReason::ArtistDiversityLongWindow
            )));
            for (name, result) in [("before", &before), ("after", &after)] {
                let mut counts = HashMap::<String, usize>::new();
                let mut streak = 0;
                let mut longest = 0;
                let mut last = String::new();
                let mut relevance = 0.0;
                for d in &result.decisions {
                    let artist = d.item.item.candidate.track.primary_artist_name().to_owned();
                    *counts.entry(artist.clone()).or_default() += 1;
                    streak = if last == artist { streak + 1 } else { 1 };
                    longest = longest.max(streak);
                    last = artist;
                    relevance += d.item.item.breakdown.final_score;
                }
                println!("{scenario} {name}: selected={} unique={} concentration={} longest={} mean_relevance={:.3} fill={}/10 starvation={} requests=0", result.decisions.len(), counts.len(), counts.values().max().copied().unwrap_or(0), longest, relevance / result.decisions.len().max(1) as f64, result.decisions.len(), result.diagnostics.needs_candidate_replenishment);
            }
        }
    }

    #[test]
    fn discovery_respects_artist_cap_and_actual_buffer_need() {
        use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
        use crate::recommendations::config::RecommendationEngineConfig;
        use crate::recommendations::fatigue::diagnostics::PoolReplenishStatus;
        use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
        use crate::recommendations::intelligence::ListeningIntelligenceEngine;
        use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind};
        use crate::recommendations::ranking::{
            config::RankingV2Config, engine::BezdnaRankingEngine, scoring::RankingContext,
        };
        use std::collections::HashSet;

        let track =
            crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);
        let origin = CandidateOrigin {
            provider: "test".into(),
            source_kind: CandidateSourceKind::Mock,
            station_id: None,
            seed_ref: None,
            raw_score: None,
            requested_language_constraint: None,
        };
        let items = (0..2)
            .map(|i| {
                let mut track = track.clone();
                track.title = format!("Distinct song {i}");
                track.canonical_key = format!("distinct-{i}");
                PooledCandidate {
                    track,
                    primary_origin: origin.clone(),
                    all_origins: vec![origin.clone()],
                    seed_label: None,
                    fetched_at: 100,
                    source_rank: i,
                    profile_link: None,
                    playable: true,
                    cache_hit: false,
                }
            })
            .collect();
        let pool = CandidatePool {
            items,
            target_size: 2,
            created_at: 100,
        };
        let snap =
            ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
        let mut ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(
            &pool,
            &snap,
            &RankingContext::default(),
        );
        for item in &mut ranked {
            item.breakdown.final_score = 0.9;
        }
        let strict = FatigueEngine::new(FatigueConfig::default()).apply_strict(
            ranked.clone(),
            &HashSet::new(),
            &HashSet::new(),
            2,
            100,
        );
        assert_eq!(strict.items.len(), 1);
        assert!(matches!(
            strict.diagnostics.replenish_status,
            Some(PoolReplenishStatus::NeedsReplenishment { .. })
        ));
        let relaxed = FatigueEngine::new(FatigueConfig::default()).apply(
            ranked.clone(),
            &HashSet::new(),
            &HashSet::new(),
            2,
            100,
        );
        assert_eq!(relaxed.items.len(), 2);
        assert!(relaxed.diagnostics.max_relaxation_used.is_some());
        let config = FatigueConfig {
            forbid_consecutive_primary_artist: false,
            max_artist_in_last_5: usize::MAX,
            max_artist_in_last_20: usize::MAX,
            ..FatigueConfig::default()
        };
        let adjusted =
            FatigueEngine::new(config).apply(ranked, &HashSet::new(), &HashSet::new(), 2, 100);
        let mut single = FatigueResult {
            items: adjusted.items.clone(),
            diagnostics: adjusted.diagnostics.clone(),
        };
        single.diagnostics.replenish_status = Some(PoolReplenishStatus::NeedsReplenishment {
            reason: "larger pool request".into(),
        });
        let result = DiscoveryEngine::default().select(single, &snap, 1);
        assert_eq!(result.decisions.len(), 1);
        assert!(!result.diagnostics.needs_candidate_replenishment);
        let result = DiscoveryEngine::default().select(adjusted, &snap, 2);
        assert_eq!(result.decisions.len(), 1);
        assert!(result.diagnostics.needs_candidate_replenishment);
    }

    #[test]
    fn dive_preset_adjustments_are_independent_and_balanced_is_neutral() {
        let exact =
            ContextCompatibility::calculate(1.0, 0.5, 0.5, 1.0, 0.0, 0.0, Some(GenreMatch::Exact));
        let unknown = ContextCompatibility::default();
        let familiar = FamiliarityCategory::FamiliarTrack;
        let new = FamiliarityCategory::NewArtist;
        assert_eq!(
            preset_adjustment(
                GenreAffinityPreset::Balanced,
                DiscoveryPreset::Balanced,
                &exact,
                familiar
            ),
            0.0
        );
        assert!(
            preset_adjustment(
                GenreAffinityPreset::Strict,
                DiscoveryPreset::Balanced,
                &exact,
                familiar
            ) > 0.0
        );
        assert!(
            preset_adjustment(
                GenreAffinityPreset::Broad,
                DiscoveryPreset::Balanced,
                &exact,
                familiar
            ) < 0.0
        );
        assert_eq!(
            preset_adjustment(
                GenreAffinityPreset::Strict,
                DiscoveryPreset::Balanced,
                &unknown,
                familiar
            ),
            0.0
        );
        assert!(
            preset_adjustment(
                GenreAffinityPreset::Balanced,
                DiscoveryPreset::Familiar,
                &exact,
                familiar
            ) > preset_adjustment(
                GenreAffinityPreset::Balanced,
                DiscoveryPreset::Familiar,
                &exact,
                new
            )
        );
        assert!(
            preset_adjustment(
                GenreAffinityPreset::Balanced,
                DiscoveryPreset::Exploratory,
                &exact,
                familiar
            ) < preset_adjustment(
                GenreAffinityPreset::Balanced,
                DiscoveryPreset::Exploratory,
                &exact,
                new
            )
        );
    }

    #[test]
    fn test_f_indie_anchor_gates_unrelated_genres_but_keeps_adjacent_candidates() {
        let config = DiscoveryConfig::default();
        let indie_rock =
            ContextCompatibility::calculate(1.0, 0.5, 0.5, 1.0, 0.0, 0.0, Some(GenreMatch::Exact));
        let alternative = ContextCompatibility::calculate(
            0.75,
            0.5,
            0.5,
            1.0,
            0.0,
            0.0,
            Some(GenreMatch::Related),
        );
        let russian_hip_hop = ContextCompatibility::calculate(
            0.15,
            0.5,
            0.5,
            1.0,
            0.0,
            0.0,
            Some(GenreMatch::Mismatch),
        );

        assert_eq!(
            context_selection_tier(
                &indie_rock,
                FamiliarityCategory::FamiliarTrack,
                false,
                true,
                &config,
            ),
            Some(ContextTier::Preferred)
        );
        assert_eq!(
            context_selection_tier(
                &alternative,
                FamiliarityCategory::NewArtist,
                false,
                true,
                &config,
            ),
            Some(ContextTier::Acceptable)
        );
        assert_eq!(
            context_selection_tier(
                &russian_hip_hop,
                FamiliarityCategory::NewArtist,
                false,
                true,
                &config,
            ),
            None
        );
    }

    #[test]
    fn test_h_familiar_artist_affinity_without_anchor_link_does_not_override_mismatch() {
        let config = DiscoveryConfig::default();
        let house_by_unrelated_familiar_artist = ContextCompatibility::evaluate(
            0.15,
            0.5,
            0.5,
            0.5,
            1.0,
            0.0,
            0.0,
            0.0,
            Some(GenreMatch::Mismatch),
        );

        assert!(
            house_by_unrelated_familiar_artist.confidence >= config.min_context_confidence_for_gate
        );
        assert!(house_by_unrelated_familiar_artist.score < config.min_context_compatibility);
        assert_eq!(
            context_selection_tier(
                &house_by_unrelated_familiar_artist,
                FamiliarityCategory::NewTrackFamiliarArtist,
                false,
                true,
                &config,
            ),
            None
        );
    }

    #[test]
    fn confirmed_artist_or_track_relationship_stays_eligible_as_conflict_fallback() {
        let config = DiscoveryConfig::default();
        let mismatch_with_origin_relationship = ContextCompatibility::calculate(
            0.45,
            1.0,
            1.0,
            1.0,
            1.0,
            1.0,
            Some(GenreMatch::Mismatch),
        );

        assert_eq!(
            mismatch_with_origin_relationship.evidence_state,
            CompatibilityState::RelationshipBackedConflict
        );
        assert_eq!(
            context_selection_tier(
                &mismatch_with_origin_relationship,
                FamiliarityCategory::RelatedArtist,
                false,
                true,
                &config,
            ),
            Some(ContextTier::Acceptable)
        );
        assert_eq!(
            fallback_tier(
                &mismatch_with_origin_relationship,
                FamiliarityCategory::RelatedArtist,
                &CooldownStatus::Clear,
                false,
                true,
                false,
                &config,
            ),
            FallbackTier::RelationshipBackedConflict
        );
    }

    #[test]
    fn familiarity_popularity_and_quotas_never_override_confirmed_mismatch() {
        use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
        use crate::recommendations::config::RecommendationEngineConfig;
        use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
        use crate::recommendations::intelligence::timescale::DecayedScore;
        use crate::recommendations::intelligence::ListeningIntelligenceEngine;
        use crate::recommendations::models::{ArtistIdentity, CandidateOrigin};
        use crate::recommendations::ranking::{
            config::RankingV2Config, engine::BezdnaRankingEngine, scoring::RankingContext,
        };
        use std::collections::HashSet;

        let tracks = crate::recommendations::evaluation::fixtures::offline_catalog_tracks();
        let mut familiar_mismatch = tracks[0].clone();
        familiar_mismatch.canonical_key = "fam-mismatch".into();
        familiar_mismatch.artists = vec![ArtistIdentity::from_provider(
            "yandex",
            Some("unrelated-fam"),
            "Slipknot",
        )];
        familiar_mismatch.genres = vec!["metal".into()];

        let mut compatible = tracks[1].clone();
        compatible.canonical_key = "compat-new".into();
        compatible.artists = vec![ArtistIdentity::from_provider(
            "yandex",
            Some("compat-art"),
            "Brian Eno",
        )];
        compatible.genres = vec!["ambient".into()];

        let origin = CandidateOrigin {
            provider: "yandex".into(),
            source_kind: CandidateSourceKind::PersonalWave,
            station_id: None,
            seed_ref: None,
            raw_score: None,
            requested_language_constraint: None,
        };
        let pool = CandidatePool {
            items: vec![familiar_mismatch.clone(), compatible]
                .into_iter()
                .enumerate()
                .map(|(i, track)| PooledCandidate {
                    track,
                    primary_origin: origin.clone(),
                    all_origins: vec![origin.clone()],
                    seed_label: None,
                    fetched_at: 100,
                    source_rank: i,
                    profile_link: None,
                    playable: true,
                    cache_hit: false,
                })
                .collect(),
            target_size: 2,
            created_at: 100,
        };
        let mut snap =
            ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
        snap.liked_tracks.insert(
            familiar_mismatch.canonical_key.clone(),
            crate::recommendations::intelligence::LikeRecord {
                weight: 1.0,
                timestamp: 100,
                artist_shares: vec![("unrelated-fam".into(), 1.0)],
                genres: vec!["metal".into()],
            },
        );
        snap.timescales.long_term.tracks.insert(
            familiar_mismatch.canonical_key.clone(),
            DecayedScore::default(),
        );

        let ctx = RankingContext {
            seed_genres: vec!["ambient".into()],
            ..RankingContext::default()
        };
        let mut ranked =
            BezdnaRankingEngine::new(RankingV2Config::default()).rank(&pool, &snap, &ctx);
        for item in &mut ranked {
            if item.candidate.track.canonical_key == "fam-mismatch" {
                item.breakdown.final_score = 0.99;
                item.breakdown.provider_score = 1.0;
            } else {
                item.breakdown.final_score = 0.55;
            }
        }
        let adjusted = FatigueEngine::new(FatigueConfig::default()).apply(
            ranked,
            &HashSet::new(),
            &HashSet::new(),
            2,
            100,
        );
        let res = DiscoveryEngine::default().select(adjusted, &snap, 2);

        assert!(res
            .decisions
            .iter()
            .all(|d| d.item.item.candidate.track.canonical_key != "fam-mismatch"));
        assert!(res.rejections.iter().any(|r| {
            r.item.item.candidate.track.canonical_key == "fam-mismatch"
                && matches!(r.reason, DiscoveryRejectionReason::ContextGate)
        }));
    }

    #[test]
    fn uninformative_context_does_not_block_candidates() {
        let config = DiscoveryConfig::default();

        assert_eq!(
            context_selection_tier(
                &ContextCompatibility::default(),
                FamiliarityCategory::UnexploredTerritory,
                false,
                false,
                &config,
            ),
            Some(ContextTier::Acceptable)
        );
    }

    #[test]
    fn explicit_likes_do_not_override_confirmed_genre_mismatch() {
        let config = DiscoveryConfig::default();
        let low_context = ContextCompatibility::calculate(
            0.15,
            0.5,
            0.5,
            1.0,
            0.0,
            0.0,
            Some(GenreMatch::Mismatch),
        );

        assert_eq!(
            context_selection_tier(
                &low_context,
                FamiliarityCategory::FamiliarTrack,
                true,
                true,
                &config,
            ),
            None
        );
        assert_eq!(
            context_selection_tier(
                &low_context,
                FamiliarityCategory::UnexploredTerritory,
                true,
                true,
                &config,
            ),
            None
        );
        assert_eq!(
            context_selection_tier(
                &ContextCompatibility::default(),
                FamiliarityCategory::FamiliarTrack,
                true,
                true,
                &config,
            ),
            Some(ContextTier::Acceptable)
        );
    }

    #[test]
    fn unknown_genres_require_a_confirmed_relationship_when_anchor_is_informative() {
        let config = DiscoveryConfig::default();
        let unknown_without_relationship = ContextCompatibility::default();
        let unknown_with_artist_relationship = ContextCompatibility::calculate(
            0.5,
            1.0,
            0.5,
            0.0,
            1.0,
            0.0,
            Some(GenreMatch::Unknown),
        );

        assert_eq!(
            context_selection_tier(
                &unknown_without_relationship,
                FamiliarityCategory::UnexploredTerritory,
                false,
                true,
                &config,
            ),
            None
        );
        assert!(context_selection_tier(
            &unknown_with_artist_relationship,
            FamiliarityCategory::RelatedArtist,
            false,
            true,
            &config,
        )
        .is_some());
    }

    #[test]
    fn fallback_tier_respects_track_artist_genre_adjacency_unknown_and_familiar_order() {
        let config = DiscoveryConfig::default();
        let strongly_relevant =
            ContextCompatibility::calculate(1.0, 0.5, 0.5, 1.0, 0.0, 0.0, Some(GenreMatch::Exact));
        let track_radio = ContextCompatibility::calculate(
            0.5,
            0.5,
            1.0,
            0.0,
            0.0,
            1.0,
            Some(GenreMatch::Unknown),
        );
        let artist_radio = ContextCompatibility::calculate(
            0.5,
            1.0,
            0.5,
            0.0,
            1.0,
            0.0,
            Some(GenreMatch::Unknown),
        );
        let genre_radio = ContextCompatibility::calculate(
            0.55,
            0.5,
            0.5,
            1.0,
            0.0,
            0.0,
            Some(GenreMatch::BroadMatch),
        );
        let adjacent = genre_radio.clone();
        let unknown_with_link = ContextCompatibility::calculate(
            0.4,
            0.5,
            0.65,
            0.25,
            0.0,
            0.65,
            Some(GenreMatch::Unknown),
        );
        let familiar = ContextCompatibility::default();

        let tiers = [
            fallback_tier(
                &strongly_relevant,
                FamiliarityCategory::NewArtist,
                &CooldownStatus::Clear,
                false,
                false,
                false,
                &config,
            ),
            fallback_tier(
                &track_radio,
                FamiliarityCategory::NewArtist,
                &CooldownStatus::Clear,
                true,
                false,
                false,
                &config,
            ),
            fallback_tier(
                &artist_radio,
                FamiliarityCategory::RelatedArtist,
                &CooldownStatus::Clear,
                false,
                true,
                false,
                &config,
            ),
            fallback_tier(
                &genre_radio,
                FamiliarityCategory::NewArtist,
                &CooldownStatus::Clear,
                false,
                false,
                true,
                &config,
            ),
            fallback_tier(
                &adjacent,
                FamiliarityCategory::AdjacentGenre,
                &CooldownStatus::Clear,
                false,
                false,
                false,
                &config,
            ),
            fallback_tier(
                &unknown_with_link,
                FamiliarityCategory::RelatedArtist,
                &CooldownStatus::Clear,
                false,
                false,
                false,
                &config,
            ),
            fallback_tier(
                &familiar,
                FamiliarityCategory::FamiliarTrack,
                &CooldownStatus::Clear,
                false,
                false,
                false,
                &config,
            ),
        ];

        assert_eq!(
            tiers,
            [
                FallbackTier::StrongContext,
                FallbackTier::TrackRadio,
                FallbackTier::ArtistRadio,
                FallbackTier::GenreRadio,
                FallbackTier::AdjacentGenre,
                FallbackTier::UnknownWithRelationship,
                FallbackTier::FamiliarAfterCooldown,
            ]
        );
        assert!(FallbackTier::UnknownWithRelationship < FallbackTier::AdjacentGenre);
    }

    #[test]
    fn discovery_quotas_do_not_promote_weak_candidate_over_much_more_relevant_alternative() {
        use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
        use crate::recommendations::config::RecommendationEngineConfig;
        use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
        use crate::recommendations::intelligence::ListeningIntelligenceEngine;
        use crate::recommendations::models::{ArtistIdentity, CandidateOrigin};
        use crate::recommendations::ranking::{
            config::RankingV2Config, engine::BezdnaRankingEngine, scoring::RankingContext,
        };
        use std::collections::HashSet;

        let mut snap =
            ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
        let template =
            crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);

        let mut strong = template.clone();
        strong.canonical_key = "strong_rel".into();
        strong.artists = vec![ArtistIdentity::from_provider("test", Some("a1"), "Strong")];
        strong.genres = vec!["Ambient".into()];
        snap.timescales
            .long_term
            .tracks
            .insert("strong_rel".into(), Default::default());

        let mut weak = template;
        weak.canonical_key = "weak_disc".into();
        weak.artists = vec![ArtistIdentity::from_provider("test", Some("a2"), "Weak")];
        weak.genres = vec!["Electronic".into()];

        let origin = CandidateOrigin {
            provider: "test".into(),
            source_kind: CandidateSourceKind::GenreRadio,
            station_id: None,
            seed_ref: Some("Ambient".into()),
            raw_score: None,
            requested_language_constraint: None,
        };
        let pool = CandidatePool {
            items: vec![strong, weak]
                .into_iter()
                .enumerate()
                .map(|(i, track)| PooledCandidate {
                    track,
                    primary_origin: origin.clone(),
                    all_origins: vec![origin.clone()],
                    seed_label: None,
                    fetched_at: 100,
                    source_rank: i,
                    profile_link: None,
                    playable: true,
                    cache_hit: false,
                })
                .collect(),
            target_size: 2,
            created_at: 100,
        };
        let mut ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(
            &pool,
            &snap,
            &RankingContext::default(),
        );
        for item in &mut ranked {
            if item.candidate.track.canonical_key == "strong_rel" {
                item.breakdown.final_score = 0.72;
                item.breakdown.context_compatibility.score = 0.85;
                item.breakdown.context_compatibility.confidence = 0.85;
                item.breakdown.context_compatibility.genre_match = Some(GenreMatch::Exact);
            } else {
                item.breakdown.final_score = 0.50;
                item.breakdown.context_compatibility.score = 0.55;
                item.breakdown.context_compatibility.confidence = 0.50;
                item.breakdown.context_compatibility.genre_match = Some(GenreMatch::BroadMatch);
            }
        }
        let fat = FatigueEngine::new(FatigueConfig::default()).apply(
            ranked,
            &HashSet::new(),
            &HashSet::new(),
            2,
            100,
        );
        let res = DiscoveryEngine::default().select(fat, &snap, 1);
        assert_eq!(res.decisions.len(), 1);
        assert_eq!(
            res.decisions[0].item.item.candidate.track.canonical_key,
            "strong_rel"
        );
    }

    #[test]
    fn artist_graph_ignores_genre_radio_and_personal_wave_for_related_artist_edges() {
        use crate::recommendations::candidates::pool::PooledCandidate;
        use crate::recommendations::models::CandidateOrigin;

        let track =
            crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);
        let artist_id = track.primary_artist_id().unwrap().0.clone();
        let mut graph = DiscoveryArtistGraph::new(32);
        let genre_origin = CandidateOrigin {
            provider: "test".into(),
            source_kind: CandidateSourceKind::GenreRadio,
            station_id: None,
            seed_ref: Some("Ambient".into()),
            raw_score: None,
            requested_language_constraint: None,
        };
        let wave_origin = CandidateOrigin {
            provider: "test".into(),
            source_kind: CandidateSourceKind::PersonalWave,
            station_id: None,
            seed_ref: None,
            raw_score: None,
            requested_language_constraint: None,
        };
        let cand = PooledCandidate {
            track,
            primary_origin: genre_origin.clone(),
            all_origins: vec![genre_origin, wave_origin],
            seed_label: None,
            fetched_at: 100,
            source_rank: 0,
            profile_link: None,
            playable: true,
            cache_hit: false,
        };
        graph.ingest_candidate_context(&cand, &["seed_artist".into()]);
        assert!(graph.best_edge_to(&artist_id).is_none());
    }
}
