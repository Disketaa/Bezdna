use serde::{Deserialize, Serialize};

use crate::recommendations::intelligence::genre::{
    classify_genre, is_broad_genre, parent_broad_genre,
};
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::ranking::config::GenreMatchScores;
use crate::recommendations::ranking::features::{CandidateFeatures, GenreEvidence};
use crate::recommendations::ranking::scorers::{CandidateScorer, ScorerOutput};
use crate::recommendations::ranking::scoring::RankingContext;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenreMatch {
    Exact,
    Related,
    Thematic,
    BroadMatch,
    Mismatch,
    Unknown,
}

pub struct GenreScorer {
    scores: GenreMatchScores,
}

fn is_adjacent_genre(a: &str, b: &str) -> bool {
    let pair = (a.to_lowercase(), b.to_lowercase());
    matches!(
        (pair.0.as_str(), pair.1.as_str()),
        ("breakcore", "idm")
            | ("idm", "breakcore")
            | ("breakcore", "jungle")
            | ("jungle", "breakcore")
            | ("breakcore", "drum and bass")
            | ("drum and bass", "breakcore")
            | ("breakcore", "drum & bass")
            | ("drum & bass", "breakcore")
            | ("drum and bass", "jungle")
            | ("jungle", "drum and bass")
            | ("drum & bass", "jungle")
            | ("jungle", "drum & bass")
            | ("ambient", "dark ambient")
            | ("dark ambient", "ambient")
            | ("ambient", "drone")
            | ("drone", "ambient")
            | ("ambient", "idm")
            | ("idm", "ambient")
            | ("trip hop", "downtempo")
            | ("downtempo", "trip hop")
    )
}

fn is_thematic_category(genre: &str) -> bool {
    matches!(
        genre.to_lowercase().as_str(),
        "video game"
            | "game soundtrack"
            | "soundtrack"
            | "original soundtrack"
            | "film score"
            | "movie soundtrack"
            | "television soundtrack"
            | "anime soundtrack"
    )
}

fn is_known_genre(genre: &crate::recommendations::intelligence::genre::ClassifiedGenre) -> bool {
    is_thematic_category(&genre.name)
        || is_broad_genre(&genre.name)
        || parent_broad_genre(&genre.name).is_some()
}

fn classify_pair(
    candidate: &crate::recommendations::intelligence::genre::ClassifiedGenre,
    target: &crate::recommendations::intelligence::genre::ClassifiedGenre,
) -> GenreMatch {
    if is_thematic_category(&candidate.name) && is_thematic_category(&target.name) {
        return GenreMatch::Thematic;
    }
    if is_thematic_category(&candidate.name) || is_thematic_category(&target.name) {
        return GenreMatch::Unknown;
    }
    if !is_known_genre(candidate) || !is_known_genre(target) {
        return GenreMatch::Unknown;
    }
    if candidate.name.eq_ignore_ascii_case(&target.name) {
        return if candidate.level == target.level
            && candidate.level == crate::recommendations::intelligence::genre::GenreLevel::Micro
        {
            GenreMatch::Exact
        } else {
            GenreMatch::BroadMatch
        };
    }
    if is_adjacent_genre(&candidate.name, &target.name) {
        return GenreMatch::Related;
    }

    let broad_match = (is_broad_genre(&candidate.name)
        && (target
            .parent_broad
            .as_deref()
            .is_some_and(|parent| parent.eq_ignore_ascii_case(&candidate.name))
            || target.name.eq_ignore_ascii_case(&candidate.name)))
        || (is_broad_genre(&target.name)
            && (candidate
                .parent_broad
                .as_deref()
                .is_some_and(|parent| parent.eq_ignore_ascii_case(&target.name))
                || candidate.name.eq_ignore_ascii_case(&target.name)));
    if broad_match {
        return GenreMatch::BroadMatch;
    }

    // Broad overlap for dance labeling and for electropop's secondary family.
    // House and electropop still have different specific musical identities.
    let a = candidate.name.to_ascii_lowercase();
    let b = target.name.to_ascii_lowercase();
    if matches!(
        (a.as_str(), b.as_str()),
        ("dance", "house" | "electronic")
            | ("house" | "electronic", "dance")
            | ("electropop", "electronic")
            | ("electronic", "electropop")
    ) {
        return GenreMatch::BroadMatch;
    }

    GenreMatch::Mismatch
}

fn genre_specificity(genre: &crate::recommendations::intelligence::genre::ClassifiedGenre) -> f64 {
    match genre.level {
        crate::recommendations::intelligence::genre::GenreLevel::Broad => 0.6,
        crate::recommendations::intelligence::genre::GenreLevel::Micro => 1.0,
    }
}

fn match_priority(genre_match: GenreMatch) -> u8 {
    match genre_match {
        GenreMatch::Exact => 5,
        GenreMatch::Related => 4,
        GenreMatch::Thematic => 3,
        GenreMatch::BroadMatch => 2,
        GenreMatch::Mismatch => 1,
        GenreMatch::Unknown => 0,
    }
}

fn match_confidence(genre_match: GenreMatch) -> f64 {
    match genre_match {
        GenreMatch::Exact => 0.85,
        GenreMatch::Related => 0.75,
        GenreMatch::Thematic | GenreMatch::Mismatch => 0.65,
        GenreMatch::BroadMatch => 0.50,
        GenreMatch::Unknown => 0.0,
    }
}

impl GenreScorer {
    pub fn new(scores: GenreMatchScores) -> Self {
        Self { scores }
    }

    fn score_for(&self, genre_match: GenreMatch) -> f64 {
        let score = match genre_match {
            GenreMatch::Exact => self.scores.exact,
            GenreMatch::Related => self.scores.related,
            GenreMatch::Thematic => self.scores.thematic,
            GenreMatch::BroadMatch => self.scores.broad_match,
            GenreMatch::Mismatch => self.scores.mismatch,
            GenreMatch::Unknown => self.scores.unknown,
        };
        score.clamp(0.0, 1.0)
    }

    fn evaluate_context(
        &self,
        candidate_genres: &[GenreEvidence],
        ctx: &RankingContext,
    ) -> ScorerOutput {
        if ctx.seed_genres.is_empty() {
            return self.evaluate(candidate_genres, &[]);
        }
        let target_genres = if ctx.precomputed_target_genres.is_empty() {
            ctx.seed_genres
                .iter()
                .filter_map(|genre| classify_genre(genre).map(|classified| (classified.name, 1.0)))
                .collect::<Vec<_>>()
        } else {
            ctx.precomputed_target_genres.clone()
        };
        self.evaluate(candidate_genres, &target_genres)
    }

    fn evaluate(
        &self,
        candidate_genres: &[GenreEvidence],
        target_genres: &[(String, f64)],
    ) -> ScorerOutput {
        if target_genres.is_empty() {
            return ScorerOutput {
                score: 0.5,
                confidence: 0.0,
                available: false,
                reasons: Vec::new(),
                genre_match: Some(GenreMatch::Unknown),
            };
        }

        let mut best: Option<(GenreMatch, f64, f64)> = None;
        for candidate in candidate_genres {
            let Some(candidate_classified) = classify_genre(&candidate.genre) else {
                continue;
            };
            for (target, target_confidence) in target_genres {
                let Some(target_classified) = classify_genre(target) else {
                    continue;
                };
                let pair = classify_pair(&candidate_classified, &target_classified);
                if pair == GenreMatch::Unknown {
                    continue;
                }
                let source_strength =
                    candidate.confidence.clamp(0.0, 1.0) * target_confidence.clamp(0.0, 1.0);
                let evidence_strength = source_strength
                    * genre_specificity(&candidate_classified)
                    * genre_specificity(&target_classified);
                if evidence_strength <= 0.0 || !evidence_strength.is_finite() {
                    continue;
                }
                // Compare provenance before specificity. An equally sourced
                // compatible tag can explain the track despite other genres.
                let comparison_strength = if pair == GenreMatch::Thematic {
                    evidence_strength
                } else {
                    source_strength
                };
                let should_replace = best.map_or(true, |(current, strength, evidence)| {
                    (comparison_strength, match_priority(pair), evidence_strength)
                        > (strength, match_priority(current), evidence)
                });
                if should_replace {
                    best = Some((pair, comparison_strength, evidence_strength));
                }
            }
        }
        let (genre_match, _, evidence_strength) = best.unwrap_or((GenreMatch::Unknown, 0.0, 0.0));
        let configured_score = self.score_for(genre_match);
        let score = if genre_match == GenreMatch::Unknown {
            configured_score
        } else {
            0.5 + (configured_score - 0.5) * evidence_strength
        };
        let confidence = match_confidence(genre_match) * evidence_strength;
        let reasons = match genre_match {
            GenreMatch::Exact => vec!["Exact genre/microgenre match".to_string()],
            GenreMatch::Related => vec!["Related genre/microgenre match".to_string()],
            GenreMatch::Thematic => vec!["Shared thematic music category".to_string()],
            GenreMatch::BroadMatch => vec!["Broad genre family match".to_string()],
            GenreMatch::Mismatch => vec!["Known genre mismatch".to_string()],
            GenreMatch::Unknown => Vec::new(),
        };

        ScorerOutput {
            score,
            confidence,
            available: !candidate_genres.is_empty(),
            reasons,
            genre_match: Some(genre_match),
        }
    }
}

impl Default for GenreScorer {
    fn default() -> Self {
        Self::new(GenreMatchScores::default())
    }
}

impl CandidateScorer for GenreScorer {
    fn name(&self) -> &'static str {
        "genre"
    }

    fn score(
        &self,
        f: &CandidateFeatures,
        ctx: &RankingContext,
        _snap: &UserTasteSnapshot,
    ) -> ScorerOutput {
        // Use precomputed targets when available to avoid repeating genre
        // normalization across every candidate in the pool.
        self.evaluate_context(&f.direct_genres, ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(values: &[&str]) -> Vec<GenreEvidence> {
        values
            .iter()
            .map(|value| GenreEvidence {
                genre: (*value).to_string(),
                confidence: 1.0,
            })
            .collect()
    }

    fn evaluate(candidate: &[&str], target: &[&str]) -> ScorerOutput {
        let targets = target
            .iter()
            .map(|genre| ((*genre).to_string(), 1.0))
            .collect::<Vec<_>>();
        GenreScorer::default().evaluate(&tags(candidate), &targets)
    }

    #[test]
    fn returns_configured_scores_for_each_genre_match() {
        for (candidate, target, expected_match, expected_score) in [
            (
                &["Breakcore"][..],
                &["breakcore"][..],
                GenreMatch::Exact,
                1.0,
            ),
            (&["IDM"][..], &["Breakcore"][..], GenreMatch::Related, 0.75),
            (
                &["Electronic"][..],
                &["Breakcore"][..],
                GenreMatch::BroadMatch,
                0.53,
            ),
            (
                &["House"][..],
                &["Breakcore"][..],
                GenreMatch::Mismatch,
                0.15,
            ),
            (&[][..], &["Breakcore"][..], GenreMatch::Unknown, 0.40),
        ] {
            let result = evaluate(candidate, target);
            assert_eq!(result.genre_match, Some(expected_match));
            assert!((result.score - expected_score).abs() < f64::EPSILON);
        }
    }

    #[test]
    fn missing_anchor_genres_are_neutral_and_unknown_metadata_is_not_mismatch() {
        let no_anchor = GenreScorer::default().evaluate_context(
            &tags(&["House"]),
            &RankingContext {
                precomputed_target_genres: vec![("Breakcore".to_string(), 1.0)],
                ..RankingContext::default()
            },
        );
        assert_eq!(no_anchor.genre_match, Some(GenreMatch::Unknown));
        assert_eq!(no_anchor.score, 0.5);
        assert!(!no_anchor.available);

        let unclassified = evaluate(&["microgenre-x"], &["Breakcore"]);
        assert_eq!(unclassified.genre_match, Some(GenreMatch::Unknown));
        assert_eq!(unclassified.score, 0.40);
    }

    #[test]
    fn broad_and_microgenre_matches_keep_their_distinct_specificity() {
        let broad_mismatch = evaluate(&["Electronic"], &["Rap"]);
        assert_eq!(broad_mismatch.genre_match, Some(GenreMatch::Mismatch));

        let adjacent = evaluate(&["Breakcore"], &["Jungle"]);
        assert_eq!(adjacent.genre_match, Some(GenreMatch::Related));

        let broad_match = evaluate(&["Electronic"], &["Electronic"]);
        assert_eq!(broad_match.genre_match, Some(GenreMatch::BroadMatch));
        assert!(broad_match.score < 0.55);

        let exact = evaluate(&["Breakcore"], &["Breakcore"]);
        assert_eq!(exact.genre_match, Some(GenreMatch::Exact));
        assert_eq!(exact.score, 1.0);
    }

    #[test]
    fn unknown_genres_do_not_hide_a_known_mismatch() {
        let result = evaluate(&["microgenre-x", "Rap"], &["Breakcore"]);
        assert_eq!(result.genre_match, Some(GenreMatch::Mismatch));
    }

    #[test]
    fn provider_aliases_and_multiple_genres_preserve_match_signals() {
        for (candidate, anchor, expected) in [
            (&["rnb"][..], &["Rnb"][..], GenreMatch::BroadMatch),
            (&["rusrap"][..], &["rusrock"][..], GenreMatch::Mismatch),
            (
                &["Dance", "Electropop"][..],
                &["House"][..],
                GenreMatch::BroadMatch,
            ),
            (
                &["Electronic", "IDM"][..],
                &["House"][..],
                GenreMatch::BroadMatch,
            ),
            (
                &["House"][..],
                &["IDM", "Electronic"][..],
                GenreMatch::BroadMatch,
            ),
            (&["Electropop"][..], &["House"][..], GenreMatch::Mismatch),
            (&["Dance"][..], &["Electronic"][..], GenreMatch::BroadMatch),
            (
                &["breakbeatgenre"][..],
                &["Breakbeat"][..],
                GenreMatch::Exact,
            ),
            (
                &["videogame"][..],
                &["Video Game"][..],
                GenreMatch::Thematic,
            ),
        ] {
            assert_eq!(
                evaluate(candidate, anchor).genre_match,
                Some(expected),
                "{candidate:?} vs {anchor:?}"
            );
        }
    }

    #[test]
    fn weak_compatible_metadata_does_not_override_stronger_conflict() {
        let mut candidate = tags(&["IDM", "Electronic"]);
        candidate[1].confidence = 0.35;
        let result = GenreScorer::default().evaluate(&candidate, &[("House".into(), 1.0)]);
        assert_eq!(result.genre_match, Some(GenreMatch::Mismatch));
    }

    #[test]
    fn source_confidence_scales_genre_evidence() {
        let candidate = [GenreEvidence {
            genre: "Breakcore".into(),
            confidence: 0.35,
        }];
        let result = GenreScorer::default().evaluate(&candidate, &[("Breakcore".into(), 1.0)]);
        assert_eq!(result.genre_match, Some(GenreMatch::Exact));
        assert_eq!(result.score, 0.675);
        assert!((result.confidence - 0.2975).abs() < f64::EPSILON);
    }

    #[test]
    fn thematic_categories_are_not_exact_musical_genre_matches() {
        for (candidate, target) in [
            (&["Video Game"][..], &["Video Game"][..]),
            (&["Game Soundtrack"][..], &["Soundtrack"][..]),
        ] {
            let result = evaluate(candidate, target);
            assert_eq!(result.genre_match, Some(GenreMatch::Thematic));
            assert!((result.score - 0.518).abs() < f64::EPSILON);
        }

        let unrelated_music = evaluate(&["Breakcore"], &["Video Game"]);
        assert_eq!(unrelated_music.genre_match, Some(GenreMatch::Unknown));
    }
}
