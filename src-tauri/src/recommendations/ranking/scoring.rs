/*! ScoreBreakdown, EffectiveWeights, and RankingContext for . */

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use crate::recommendations::candidates::pool::PooledCandidate;
use crate::recommendations::intelligence::genre::classify_genre;
use crate::recommendations::models::{CandidateSourceKind, ExternalRef};
use crate::recommendations::ranking::config::{
    AblationFlags, AdaptiveWeightMode, RankingWeightsV2,
};
use crate::recommendations::ranking::features::CandidateFeatures;
use crate::recommendations::ranking::scorers::genre::GenreMatch;

#[derive(Debug, Clone, Default)]
pub struct RankingContext {
    pub seed_genres: Vec<String>,
    pub anchor_track_id: Option<String>,
    pub anchor_artist_ids: Vec<String>,
    pub anchor_artist_refs: Vec<ExternalRef>,
    pub rapid_shift_detected: bool,
    pub source_list_sizes: std::collections::HashMap<String, usize>,
    pub precomputed_target_genres: Vec<(String, f64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompatibilityState {
    ConfirmedCompatible,
    RelationshipBackedConflict,
    Uncertain,
    #[default]
    InsufficientMetadata,
    ConfirmedMismatch,
}

fn default_neutral_unit() -> f64 {
    0.5
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextCompatibility {
    pub score: f64,
    pub genre_compatibility: f64,
    pub artist_relationship: f64,
    pub seed_relationship: f64,
    #[serde(default = "default_neutral_unit")]
    pub track_relationship: f64,
    #[serde(default)]
    pub genre_confidence: f64,
    #[serde(default)]
    pub artist_confidence: f64,
    #[serde(default)]
    pub track_confidence: f64,
    #[serde(default)]
    pub seed_confidence: f64,
    pub confidence: f64,
    pub genre_match: Option<GenreMatch>,
    #[serde(default)]
    pub evidence_state: CompatibilityState,
}

impl ContextCompatibility {
    pub fn calculate(
        genre_compatibility: f64,
        artist_relationship: f64,
        seed_relationship: f64,
        genre_confidence: f64,
        artist_confidence: f64,
        seed_confidence: f64,
        genre_match: Option<GenreMatch>,
    ) -> Self {
        /* Preserve compatibility with callers that supply combined seed evidence
        (TrackRadio / ArtistRadio / GenreRadio) through `seed_relationship`. */
        let inferred_track_rel = if seed_confidence >= 0.90 && seed_relationship >= 0.98 {
            seed_relationship
        } else {
            0.5
        };
        let inferred_track_conf = if seed_confidence >= 0.90 && seed_relationship >= 0.98 {
            seed_confidence
        } else {
            0.0
        };
        Self::evaluate(
            genre_compatibility,
            artist_relationship,
            inferred_track_rel,
            seed_relationship,
            genre_confidence,
            artist_confidence,
            inferred_track_conf,
            seed_confidence,
            genre_match,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn evaluate(
        genre_compatibility: f64,
        artist_relationship: f64,
        track_relationship: f64,
        seed_relationship: f64,
        genre_confidence: f64,
        artist_confidence: f64,
        track_confidence: f64,
        seed_confidence: f64,
        genre_match: Option<GenreMatch>,
    ) -> Self {
        let genre_compatibility = clamp_unit(genre_compatibility, 0.5);
        let artist_relationship = clamp_unit(artist_relationship, 0.5);
        let track_relationship = clamp_unit(track_relationship, 0.5);
        let seed_relationship = clamp_unit(seed_relationship, 0.5);

        let genre_confidence = clamp_unit(genre_confidence, 0.0);
        let artist_confidence = clamp_unit(artist_confidence, 0.0);
        let track_confidence = clamp_unit(track_confidence, 0.0);
        let seed_confidence = clamp_unit(seed_confidence, 0.0);

        /* Combine independent channel confidences without letting absent channels
        dilute confirmed evidence or double-count a single origin across track/artist & seed. */
        let independent_seed_conf =
            if track_confidence >= seed_confidence || artist_confidence >= seed_confidence {
                0.0
            } else {
                seed_confidence
            };
        let confidence = (1.0
            - (1.0 - genre_confidence)
                * (1.0 - artist_confidence)
                * (1.0 - track_confidence)
                * (1.0 - independent_seed_conf))
            .clamp(0.0, 1.0);

        let w_genre = 0.60 * genre_confidence;
        let w_artist = 0.55 * artist_confidence;
        let w_track = 0.65 * track_confidence;
        let w_seed = 0.45 * independent_seed_conf;
        let w_sum = w_genre + w_artist + w_track + w_seed;

        let score = if w_sum <= 1e-9 {
            0.5
        } else {
            ((w_genre * genre_compatibility
                + w_artist * artist_relationship
                + w_track * track_relationship
                + w_seed * seed_relationship)
                / w_sum)
                .clamp(0.0, 1.0)
        };

        let has_artist_rel = artist_confidence >= 0.35 && artist_relationship >= 0.70;
        let has_track_rel = track_confidence >= 0.50 && track_relationship >= 0.70;
        let has_strong_seed_rel = seed_confidence >= 0.50 && seed_relationship >= 0.75;
        let has_relationship = has_artist_rel || has_track_rel || has_strong_seed_rel;
        let has_genre_radio_rel = seed_confidence >= 0.35 && seed_relationship >= 0.60;
        let strong_unlinked_micro_conflict = !has_artist_rel && genre_confidence >= 0.25;

        let evidence_state = if genre_match == Some(GenreMatch::Mismatch) {
            if has_artist_rel || (has_relationship && !strong_unlinked_micro_conflict) {
                CompatibilityState::RelationshipBackedConflict
            } else if genre_confidence >= 0.15 {
                CompatibilityState::ConfirmedMismatch
            } else {
                CompatibilityState::InsufficientMetadata
            }
        } else if (has_artist_rel
            || (has_relationship
                && !matches!(genre_match, None | Some(GenreMatch::Unknown))
                && (score >= 0.45 || genre_match != Some(GenreMatch::Mismatch))))
            || (matches!(genre_match, Some(GenreMatch::Exact | GenreMatch::Related))
                && confidence >= 0.15)
            || (has_genre_radio_rel
                && !matches!(genre_match, Some(GenreMatch::Mismatch))
                && confidence >= 0.15)
        {
            CompatibilityState::ConfirmedCompatible
        } else if has_track_rel
            || (confidence >= 0.15
                && matches!(
                    genre_match,
                    Some(GenreMatch::BroadMatch | GenreMatch::Thematic)
                ))
        {
            CompatibilityState::Uncertain
        } else {
            CompatibilityState::InsufficientMetadata
        };

        Self {
            score,
            genre_compatibility,
            artist_relationship,
            seed_relationship,
            track_relationship,
            genre_confidence,
            artist_confidence,
            track_confidence,
            seed_confidence,
            confidence,
            genre_match,
            evidence_state,
        }
    }

    pub fn has_confirmed_relationship(&self) -> bool {
        (self.artist_confidence >= 0.35 && self.artist_relationship >= 0.70)
            || (self.track_confidence >= 0.50 && self.track_relationship >= 0.70)
            || (self.seed_confidence >= 0.50 && self.seed_relationship >= 0.75)
    }
}

impl Default for ContextCompatibility {
    fn default() -> Self {
        Self::evaluate(
            0.5,
            0.5,
            0.5,
            0.5,
            0.0,
            0.0,
            0.0,
            0.0,
            Some(GenreMatch::Unknown),
        )
    }
}

fn clamp_unit(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        fallback
    }
}

pub(crate) fn has_anchor_context(ctx: &RankingContext) -> bool {
    ctx.anchor_track_id.is_some()
        || !ctx.anchor_artist_ids.is_empty()
        || !ctx.anchor_artist_refs.is_empty()
        || !ctx.seed_genres.is_empty()
}

fn parse_entity_ref<'a>(raw: &'a str, kind: &str) -> (Option<&'a str>, &'a str) {
    let bzd_prefix = format!("bzd:{kind}:");
    if let Some(rest) = raw.strip_prefix(&bzd_prefix) {
        if let Some((provider, ext_id)) = rest.split_once(':') {
            if !provider.is_empty() && !ext_id.is_empty() {
                return (Some(provider), ext_id);
            }
        }
    }
    if let Some(id) = raw.strip_prefix("ym:") {
        return (Some("yandex"), id);
    }
    if let Some(id) = raw.strip_prefix("sc:") {
        return (Some("soundcloud"), id);
    }
    (None, raw)
}

fn entity_ref_matches(anchor: &str, provider: &str, seed_ref: &str, kind: &str) -> bool {
    if anchor == seed_ref {
        return true;
    }
    let (anchor_prov, anchor_id) = parse_entity_ref(anchor, kind);
    let (cand_prov, cand_id) = parse_entity_ref(seed_ref, kind);
    if anchor_id.is_empty() || anchor_id != cand_id {
        return false;
    }
    let eff_cand_prov = cand_prov.unwrap_or(provider);
    anchor_prov.map_or(true, |ap| ap == eff_cand_prov)
}

fn anchor_artist_matches_seed(ctx: &RankingContext, provider: &str, seed_ref: &str) -> bool {
    let (parsed_prov, _) = parse_entity_ref(seed_ref, "artist");
    let effective_provider = parsed_prov.unwrap_or(provider);
    ctx.anchor_artist_refs.iter().any(|anchor| {
        anchor.provider == effective_provider
            && entity_ref_matches(&anchor.external_id, effective_provider, seed_ref, "artist")
    }) || ctx
        .anchor_artist_ids
        .iter()
        .any(|anchor_id| entity_ref_matches(anchor_id, effective_provider, seed_ref, "artist"))
}

pub fn artist_relationship(
    features: &CandidateFeatures,
    ctx: &RankingContext,
    _genre_match: Option<GenreMatch>,
) -> (f64, f64) {
    if ctx.anchor_artist_ids.is_empty() && ctx.anchor_artist_refs.is_empty() {
        return (0.5, 0.0);
    }

    let anchor_ids: HashSet<_> = ctx.anchor_artist_ids.iter().map(String::as_str).collect();
    if features.artist_ids.iter().any(|artist_id| {
        anchor_ids.contains(artist_id.as_str()) || anchor_artist_matches_seed(ctx, "", artist_id)
    }) {
        return (1.0, 1.0);
    }
    if features.similar_artist_source_ids.iter().any(|artist_id| {
        anchor_ids.contains(artist_id.as_str()) || anchor_artist_matches_seed(ctx, "", artist_id)
    }) {
        return (0.85, 0.85);
    }

    let mut best: Option<(f64, f64)> = None;
    for origin in &features.origins {
        let Some(seed_ref) = origin.seed_ref.as_deref() else {
            continue;
        };
        if !anchor_artist_matches_seed(ctx, &origin.provider, seed_ref) {
            continue;
        }
        let evidence = match origin.source_kind {
            CandidateSourceKind::ArtistRadio => Some((0.95, 1.0)),
            CandidateSourceKind::SimilarArtists => Some((0.85, 0.85)),
            CandidateSourceKind::ArtistPopular | CandidateSourceKind::ArtistDiscography => {
                Some((0.85, 0.85))
            }
            _ => None,
        };
        if let Some(ev) = evidence {
            if best.map_or(true, |cur| ev.0 > cur.0) {
                best = Some(ev);
            }
        }
    }
    best.unwrap_or((0.5, 0.0))
}

pub fn track_relationship(features: &CandidateFeatures, ctx: &RankingContext) -> (f64, f64) {
    let Some(anchor_track_id) = ctx.anchor_track_id.as_deref() else {
        return (0.5, 0.0);
    };
    let mut best: Option<(f64, f64)> = None;
    for origin in &features.origins {
        if origin.source_kind == CandidateSourceKind::TrackRadio {
            if let Some(seed_ref) = origin.seed_ref.as_deref() {
                if entity_ref_matches(anchor_track_id, &origin.provider, seed_ref, "track") {
                    let ev = (1.0, 1.0);
                    if best.map_or(true, |cur| ev.0 > cur.0) {
                        best = Some(ev);
                    }
                }
            }
        }
    }
    best.unwrap_or((0.5, 0.0))
}

pub fn seed_relationship(
    features: &CandidateFeatures,
    ctx: &RankingContext,
    genre_match: Option<GenreMatch>,
) -> (f64, f64) {
    if !has_anchor_context(ctx) {
        return (0.5, 0.0);
    }

    let anchor_artist_match = ctx.anchor_artist_ids.iter().any(|anchor_id| {
        features
            .artist_ids
            .iter()
            .any(|candidate_id| candidate_id == anchor_id)
            || features
                .similar_artist_source_ids
                .iter()
                .any(|source_id| source_id == anchor_id)
    });
    let mut seen_origins = HashSet::new();
    let mut best: Option<(f64, f64)> = None;
    for origin in &features.origins {
        if !seen_origins.insert((
            origin.provider.as_str(),
            origin.source_kind,
            origin.seed_ref.as_deref(),
        )) {
            continue;
        }

        let evidence = match origin.source_kind {
            CandidateSourceKind::TrackRadio
                if ctx.anchor_track_id.as_deref().is_some_and(|anchor_id| {
                    origin.seed_ref.as_deref().is_some_and(|seed_ref| {
                        entity_ref_matches(anchor_id, &origin.provider, seed_ref, "track")
                    })
                }) =>
            {
                Some((1.0, 1.0))
            }
            CandidateSourceKind::ArtistRadio
                if !anchor_artist_match
                    && origin.seed_ref.as_deref().is_some_and(|seed_ref| {
                        anchor_artist_matches_seed(ctx, &origin.provider, seed_ref)
                    }) =>
            {
                Some((0.95, 1.0))
            }
            CandidateSourceKind::SimilarArtists
                if !anchor_artist_match
                    && origin.seed_ref.as_deref().is_some_and(|seed_ref| {
                        anchor_artist_matches_seed(ctx, &origin.provider, seed_ref)
                    }) =>
            {
                Some((0.85, 0.85))
            }
            CandidateSourceKind::ArtistPopular | CandidateSourceKind::ArtistDiscography
                if !anchor_artist_match
                    && origin.seed_ref.as_deref().is_some_and(|seed_ref| {
                        anchor_artist_matches_seed(ctx, &origin.provider, seed_ref)
                    }) =>
            {
                Some((0.85, 0.85))
            }
            CandidateSourceKind::GenreRadio
                if genre_match != Some(GenreMatch::Mismatch)
                    && origin.seed_ref.as_deref().is_some_and(|seed_ref| {
                        classify_genre(seed_ref).is_some_and(|seed| {
                            ctx.seed_genres.iter().any(|genre| {
                                classify_genre(genre).is_some_and(|genre| genre.name == seed.name)
                            })
                        })
                    }) =>
            {
                Some((0.65, 0.65))
            }
            /* PersonalWave reflects user taste rather than anchor compatibility, so it
            supplies zero anchor-seed confidence here. */
            _ => None,
        };
        if let Some(evidence) = evidence {
            if best.map_or(true, |current| evidence.0 > current.0) {
                best = Some(evidence);
            }
        }
    }
    best.unwrap_or((0.5, 0.0))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EffectiveWeights {
    pub mode: AdaptiveWeightMode,
    pub session: f64,
    pub short_term: f64,
    pub long_term: f64,
    pub genre: f64,
    pub provider: f64,
}

impl EffectiveWeights {
    pub fn compute(
        base: &RankingWeightsV2,
        mode: AdaptiveWeightMode,
        ablation: &AblationFlags,
    ) -> Self {
        let (ms, mst, mlt, mg, mp) = match mode {
            AdaptiveWeightMode::ColdStart => (0.10, 0.10, 0.10, 0.30, 0.40),
            AdaptiveWeightMode::EstablishedProfile => (1.0, 1.0, 1.15, 1.0, 0.8),
            AdaptiveWeightMode::StableSession => (1.0, 1.0, 1.0, 1.0, 1.0),
            AdaptiveWeightMode::RapidPreferenceShift => (1.65, 1.15, 0.55, 1.15, 0.7),
            AdaptiveWeightMode::LowConfidenceSession => (0.65, 1.10, 1.15, 1.15, 1.0),
        };

        let mut s = if ablation.disable_session {
            0.0
        } else {
            base.session * ms
        };
        let mut st = if ablation.disable_short_term {
            0.0
        } else {
            base.short_term * mst
        };
        let mut lt = if ablation.disable_long_term {
            0.0
        } else {
            base.long_term * mlt
        };
        let mut g = if ablation.disable_genre {
            0.0
        } else {
            base.genre * mg
        };
        let mut p = if ablation.disable_provider {
            0.0
        } else {
            base.provider * mp
        };

        let sum = (s + st + lt + g + p).max(1e-9);
        s /= sum;
        st /= sum;
        lt /= sum;
        g /= sum;
        p /= sum;

        Self {
            mode,
            session: s,
            short_term: st,
            long_term: lt,
            genre: g,
            provider: p,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoreBreakdownV2 {
    pub final_score: f64,
    pub session_score: f64,
    pub short_term_score: f64,
    pub long_term_score: f64,
    pub genre_score: f64,
    pub provider_score: f64,
    pub confidence: f64,
    #[serde(default)]
    pub context_compatibility: ContextCompatibility,
    pub effective_weights: EffectiveWeights,
    pub missing_features: Vec<String>,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankedPoolItem {
    pub candidate: PooledCandidate,
    pub breakdown: ScoreBreakdownV2,
}

#[cfg(test)]
#[path = "tests/scoring.rs"]
mod tests;
