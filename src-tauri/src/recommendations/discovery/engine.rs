/*! Discovery Engine: context-gated selection over Fatigue-adjusted
recommendations without mutating user taste profiles or bypassing Fatigue. */

use crate::recommendations::discovery::artist_graph::DiscoveryArtistGraph;
use crate::recommendations::discovery::confidence::evaluate_discovery_confidence;
use crate::recommendations::discovery::config::DiscoveryConfig;
use crate::recommendations::discovery::diagnostics::{
    DiscoveryDecision, DiscoveryDiagnostics, DiscoveryReason, DiscoveryRejection,
    DiscoveryRejectionReason,
};
use crate::recommendations::discovery::exploration::ExplorationMode;
use crate::recommendations::discovery::familiarity::{classify_familiarity, FamiliarityCategory};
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
    BroadGenre,
    FamiliarAfterCooldown,
    Degraded,
}

#[derive(Clone)]
pub struct DiscoveryEngine {
    config: DiscoveryConfig,
    graph: DiscoveryArtistGraph,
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
    if confidence >= min_confidence && context.genre_match == Some(GenreMatch::Related) {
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
    if confidence >= min_confidence && context.genre_match == Some(GenreMatch::BroadMatch) {
        return FallbackTier::BroadGenre;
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
        Self { config, graph }
    }

    pub fn graph_mut(&mut self) -> &mut DiscoveryArtistGraph {
        &mut self.graph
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

        let exploration_mode = if snap.timescales.session.interactions.len() >= 8 {
            ExplorationMode::Targeted
        } else {
            ExplorationMode::Balanced
        };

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
                let cat = classify_familiarity(&item.item.candidate.track, snap, &self.graph);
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
                let conf_res = evaluate_discovery_confidence(&item, cat, &self.graph, &self.config);
                if !conf_res.passes_relevance_floor {
                    rejections.push(DiscoveryRejection {
                        item,
                        category: cat,
                        reason: DiscoveryRejectionReason::RelevanceFloor,
                        fallback_state: Some(format!("{fallback_tier:?}")),
                    });
                    return None;
                }
                let novelty = user_novelty_score(cat);
                let combined = (item.fatigue.adjusted_score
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
                    conf: conf_res.confidence,
                    novelty,
                    combined,
                    context_tier,
                    fallback_tier,
                })
            })
            .collect();
        let eligible_count = pool.len();

        let mut selected = Vec::with_capacity(limit.min(pool.len()));
        let mut diag = DiscoveryDiagnostics::default();

        while selected.len() < limit && !pool.is_empty() {
            let best_idx = pool
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    !projected.as_ref().is_some_and(|previous| {
                        diversity
                            .check(previous, &c.item.item.candidate.track)
                            .is_err()
                    })
                })
                .max_by(|(_, a), (_, b)| {
                    b.fallback_tier
                        .cmp(&a.fallback_tier)
                        .then_with(|| a.context_tier.cmp(&b.context_tier))
                        .then_with(|| a.combined.total_cmp(&b.combined))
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
                reason, exploration_mode, chosen.conf, chosen.novelty
            );

            selected.push(DiscoveryDecision {
                item: chosen.item,
                category: chosen.cat,
                reason,
                fallback_state: format!("{:?}", chosen.fallback_tier),
                confidence: chosen.conf,
                exploration_mode,
                novelty: chosen.novelty,
                explanation,
            });
        }
        rejections.extend(pool.into_iter().map(|candidate| DiscoveryRejection {
            reason: match projected.as_ref().and_then(|previous| {
                diversity
                    .check(previous, &candidate.item.item.candidate.track)
                    .err()
            }) {
                Some(
                    crate::recommendations::dive::artist_diversity::ArtistDiversityRejection::Consecutive,
                ) => DiscoveryRejectionReason::ArtistDiversityConsecutive,
                Some(
                    crate::recommendations::dive::artist_diversity::ArtistDiversityRejection::ShortWindow,
                ) => DiscoveryRejectionReason::ArtistDiversityShortWindow,
                Some(
                    crate::recommendations::dive::artist_diversity::ArtistDiversityRejection::LongWindow,
                ) => DiscoveryRejectionReason::ArtistDiversityLongWindow,
                None => DiscoveryRejectionReason::BufferLimit,
            },
            item: candidate.item,
            category: candidate.cat,
            fallback_state: Some(format!("{:?}", candidate.fallback_tier)),
        }));

        diag.eligible_count = eligible_count;
        diag.selected_count = selected.len();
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
#[path = "tests/engine/mod.rs"]
mod tests;
