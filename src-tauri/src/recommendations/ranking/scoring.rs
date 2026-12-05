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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextCompatibility {
    pub score: f64,
    pub genre_compatibility: f64,
    pub artist_relationship: f64,
    pub seed_relationship: f64,
    pub confidence: f64,
    pub genre_match: Option<GenreMatch>,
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
        let genre_compatibility = clamp_unit(genre_compatibility, 0.5);
        let artist_relationship = clamp_unit(artist_relationship, 0.5);
        let seed_relationship = clamp_unit(seed_relationship, 0.5);
        let confidence = (0.60 * clamp_unit(genre_confidence, 0.0)
            + 0.25 * clamp_unit(artist_confidence, 0.0)
            + 0.15 * clamp_unit(seed_confidence, 0.0))
        .clamp(0.0, 1.0);
        let score =
            (0.60 * genre_compatibility + 0.25 * artist_relationship + 0.15 * seed_relationship)
                .clamp(0.0, 1.0);

        Self {
            score,
            genre_compatibility,
            artist_relationship,
            seed_relationship,
            confidence,
            genre_match,
        }
    }
}

impl Default for ContextCompatibility {
    fn default() -> Self {
        Self::calculate(0.5, 0.5, 0.5, 0.0, 0.0, 0.0, Some(GenreMatch::Unknown))
    }
}

fn clamp_unit(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        fallback
    }
}

fn has_anchor_context(ctx: &RankingContext) -> bool {
    ctx.anchor_track_id.is_some()
        || !ctx.anchor_artist_ids.is_empty()
        || !ctx.anchor_artist_refs.is_empty()
        || !ctx.seed_genres.is_empty()
}

pub fn artist_relationship(
    features: &CandidateFeatures,
    ctx: &RankingContext,
    genre_match: Option<GenreMatch>,
) -> (f64, f64) {
    if genre_match == Some(GenreMatch::Mismatch) {
        return (0.5, 0.0);
    }
    if ctx.anchor_artist_ids.is_empty() {
        return (0.5, 0.0);
    }

    let anchor_ids: HashSet<_> = ctx.anchor_artist_ids.iter().map(String::as_str).collect();
    if features
        .artist_ids
        .iter()
        .any(|artist_id| anchor_ids.contains(artist_id.as_str()))
    {
        return (1.0, 1.0);
    }
    if features
        .similar_artist_source_ids
        .iter()
        .any(|artist_id| anchor_ids.contains(artist_id.as_str()))
    {
        return (0.85, 0.85);
    }
    (0.5, 0.0)
}

pub fn seed_relationship(
    features: &CandidateFeatures,
    ctx: &RankingContext,
    genre_match: Option<GenreMatch>,
) -> (f64, f64) {
    if genre_match == Some(GenreMatch::Mismatch) {
        return (0.5, 0.0);
    }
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
                if ctx.anchor_track_id.as_deref() == origin.seed_ref.as_deref() =>
            {
                Some((1.0, 1.0))
            }
            CandidateSourceKind::ArtistRadio
                if !anchor_artist_match
                    && ctx.anchor_artist_refs.iter().any(|anchor| {
                        anchor.provider == origin.provider
                            && Some(anchor.external_id.as_str()) == origin.seed_ref.as_deref()
                    }) =>
            {
                Some((0.95, 1.0))
            }
            CandidateSourceKind::ArtistPopular | CandidateSourceKind::ArtistDiscography
                if !anchor_artist_match
                    && ctx.anchor_artist_refs.iter().any(|anchor| {
                        anchor.provider == origin.provider
                            && Some(anchor.external_id.as_str()) == origin.seed_ref.as_deref()
                    }) =>
            {
                Some((0.85, 0.85))
            }
            CandidateSourceKind::GenreRadio
                if genre_match == Some(GenreMatch::Unknown)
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
            CandidateSourceKind::PersonalWave => Some((0.25, 1.0)),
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
mod tests {
    use super::*;
    use crate::recommendations::models::CandidateOrigin;

    fn features(
        artist_ids: &[&str],
        similar_artist_source_ids: &[&str],
        origins: Vec<CandidateOrigin>,
    ) -> CandidateFeatures {
        CandidateFeatures {
            track_key: "track".into(),
            artist_ids: artist_ids.iter().map(|id| (*id).into()).collect(),
            similar_artist_source_ids: similar_artist_source_ids
                .iter()
                .map(|id| (*id).into())
                .collect(),
            origins,
            direct_genres: Vec::new(),
            broad_genres: Vec::new(),
            session_artist_raw: 0.0,
            session_track_raw: 0.0,
            short_term_artist_raw: 0.0,
            short_term_track_raw: 0.0,
            long_term_artist_raw: 0.0,
            long_term_track_raw: 0.0,
            artist_confidence: 0.0,
            is_known_artist: false,
            similar_artist_proof_affinity: 0.0,
            source_rank: 0,
            source_kind: CandidateSourceKind::Mock,
            missing_features: Vec::new(),
        }
    }

    fn origin(source_kind: CandidateSourceKind, seed_ref: Option<&str>) -> CandidateOrigin {
        CandidateOrigin {
            provider: "yandex".into(),
            source_kind,
            station_id: None,
            seed_ref: seed_ref.map(str::to_string),
            raw_score: None,
            requested_language_constraint: None,
        }
    }

    #[test]
    fn context_compatibility_uses_the_defined_formula() {
        let compatibility = ContextCompatibility::calculate(
            1.0,
            0.8,
            0.4,
            0.7,
            0.5,
            0.3,
            Some(GenreMatch::Thematic),
        );

        assert!((compatibility.score - 0.86).abs() < f64::EPSILON);
        assert!((compatibility.confidence - 0.59).abs() < f64::EPSILON);
        assert_eq!(compatibility.genre_match, Some(GenreMatch::Thematic));
    }

    #[test]
    fn context_compatibility_clamps_components_and_handles_non_finite_values() {
        let clamped = ContextCompatibility::calculate(-1.0, 2.0, 0.5, f64::NAN, 1.0, -1.0, None);
        assert_eq!(clamped.genre_compatibility, 0.0);
        assert_eq!(clamped.artist_relationship, 1.0);
        assert_eq!(clamped.seed_relationship, 0.5);
        assert_eq!(clamped.score, 0.325);
        assert_eq!(clamped.confidence, 0.25);

        let non_finite = ContextCompatibility::calculate(
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            0.0,
            0.0,
            0.0,
            None,
        );
        assert_eq!(non_finite.score, 0.5);
        assert!((0.0..=1.0).contains(&non_finite.score));
    }

    #[test]
    fn artist_relationship_requires_confirmed_identity_or_expansion_proof() {
        let ctx = RankingContext {
            anchor_artist_ids: vec!["bzd:artist:yandex:anchor".into()],
            ..RankingContext::default()
        };
        assert_eq!(
            artist_relationship(
                &features(&["bzd:artist:yandex:anchor"], &[], Vec::new()),
                &ctx,
                None,
            ),
            (1.0, 1.0)
        );
        assert_eq!(
            artist_relationship(
                &features(&[], &["bzd:artist:yandex:anchor"], Vec::new()),
                &ctx,
                None,
            ),
            (0.85, 0.85)
        );
        assert_eq!(
            artist_relationship(
                &features(&["bzd:artist:yandex:other"], &[], Vec::new()),
                &ctx,
                None,
            ),
            (0.5, 0.0)
        );
    }

    #[test]
    fn unverified_genre_radio_seed_cannot_supply_relationship_evidence() {
        let ctx = RankingContext {
            seed_genres: vec!["Obscure Microgenre".into()],
            ..RankingContext::default()
        };
        let candidate = features(
            &[],
            &[],
            vec![origin(
                CandidateSourceKind::GenreRadio,
                Some("obscure microgenre"),
            )],
        );
        assert_eq!(
            seed_relationship(&candidate, &ctx, Some(GenreMatch::Unknown)),
            (0.5, 0.0)
        );
    }

    #[test]
    fn seed_relationship_confirms_matching_radio_seeds_without_double_counting() {
        let ctx = RankingContext {
            anchor_track_id: Some("ym:anchor-track".into()),
            anchor_artist_ids: vec!["bzd:artist:yandex:anchor".into()],
            anchor_artist_refs: vec![ExternalRef::new("yandex", "anchor")],
            seed_genres: vec!["Breakcore".into()],
            ..RankingContext::default()
        };
        let track_radio = features(
            &[],
            &[],
            vec![origin(
                CandidateSourceKind::TrackRadio,
                Some("ym:anchor-track"),
            )],
        );
        assert_eq!(seed_relationship(&track_radio, &ctx, None), (1.0, 1.0));

        let artist_radio = origin(CandidateSourceKind::ArtistRadio, Some("anchor"));
        let artist_radio_features = features(&[], &[], vec![artist_radio.clone(), artist_radio]);
        assert_eq!(
            seed_relationship(&artist_radio_features, &ctx, None),
            (0.95, 1.0)
        );

        let same_artist = features(
            &["bzd:artist:yandex:anchor"],
            &[],
            vec![origin(CandidateSourceKind::ArtistRadio, Some("anchor"))],
        );
        assert_eq!(seed_relationship(&same_artist, &ctx, None), (0.5, 0.0));
    }

    #[test]
    fn personal_wave_is_not_high_seed_evidence_and_no_anchor_is_neutral() {
        let personal_wave = features(
            &[],
            &[],
            vec![origin(CandidateSourceKind::PersonalWave, None)],
        );
        let with_anchor = RankingContext {
            seed_genres: vec!["Breakcore".into()],
            ..RankingContext::default()
        };
        assert_eq!(
            seed_relationship(&personal_wave, &with_anchor, None),
            (0.25, 1.0)
        );
        assert_eq!(
            seed_relationship(&personal_wave, &RankingContext::default(), None),
            (0.5, 0.0)
        );
    }

    #[test]
    fn source_relationships_do_not_override_a_confirmed_genre_mismatch() {
        let ctx = RankingContext {
            anchor_track_id: Some("ym:anchor-track".into()),
            anchor_artist_ids: vec!["bzd:artist:yandex:anchor".into()],
            ..RankingContext::default()
        };
        let candidate = features(
            &[],
            &["bzd:artist:yandex:anchor"],
            vec![origin(
                CandidateSourceKind::TrackRadio,
                Some("ym:anchor-track"),
            )],
        );

        assert_eq!(
            artist_relationship(&candidate, &ctx, Some(GenreMatch::Mismatch)),
            (0.5, 0.0)
        );
        assert_eq!(
            seed_relationship(&candidate, &ctx, Some(GenreMatch::Mismatch)),
            (0.5, 0.0)
        );
        assert_eq!(
            seed_relationship(&candidate, &ctx, Some(GenreMatch::Unknown)),
            (1.0, 1.0)
        );
    }
}
