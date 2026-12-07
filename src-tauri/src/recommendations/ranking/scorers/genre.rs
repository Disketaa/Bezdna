use serde::{Deserialize, Serialize};

use crate::recommendations::intelligence::genre::{
    classify_genre, is_broad_genre, ClassifiedGenre, GenreLevel,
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

fn classify_pair(candidate: &ClassifiedGenre, target: &ClassifiedGenre) -> GenreMatch {
    if candidate.level == GenreLevel::Thematic && target.level == GenreLevel::Thematic {
        return GenreMatch::Thematic;
    }
    if candidate.level == GenreLevel::Thematic || target.level == GenreLevel::Thematic {
        return GenreMatch::Unknown;
    }
    if candidate.name.eq_ignore_ascii_case(&target.name) {
        return if candidate.level == GenreLevel::Micro {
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

    /* Broad overlap for dance labeling and for electropop's secondary family.
    House and electropop still have different specific musical identities. */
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

fn genre_specificity(genre: &ClassifiedGenre) -> f64 {
    match genre.level {
        GenreLevel::Broad | GenreLevel::Thematic => 0.6,
        GenreLevel::Micro => 1.0,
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
            return ScorerOutput {
                score: 0.5,
                confidence: 0.0,
                available: false,
                reasons: Vec::new(),
                genre_match: Some(GenreMatch::Unknown),
            };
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
                /* Compare provenance before specificity. An equally sourced
                compatible tag can explain the track despite other genres. */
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
        /* Use precomputed targets when available to avoid repeating genre
        normalization across every candidate in the pool. */
        self.evaluate_context(&f.direct_genres, ctx)
    }
}

#[cfg(test)]
#[path = "../tests/genre_scorer.rs"]
mod tests;
