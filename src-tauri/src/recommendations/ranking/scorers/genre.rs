use serde::{Deserialize, Serialize};

use crate::recommendations::intelligence::genre::{
    classify_genre, is_broad_genre, parent_broad_genre,
};
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::ranking::config::GenreMatchScores;
use crate::recommendations::ranking::features::CandidateFeatures;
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
            | ("breakcore", "drum and bass")
            | ("drum and bass", "breakcore")
            | ("drum and bass", "jungle")
            | ("jungle", "drum and bass")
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

fn classify_pair(candidate: &str, target: &str) -> GenreMatch {
    let (Some(candidate), Some(target)) = (classify_genre(candidate), classify_genre(target))
    else {
        return GenreMatch::Unknown;
    };

    if is_thematic_category(&candidate.name) && is_thematic_category(&target.name) {
        return GenreMatch::Thematic;
    }
    if candidate.name.eq_ignore_ascii_case(&target.name) {
        return GenreMatch::Exact;
    }
    if is_adjacent_genre(&candidate.name, &target.name) {
        return GenreMatch::Related;
    }

    let broad_match = (is_broad_genre(&candidate.name)
        && target
            .parent_broad
            .as_deref()
            .is_some_and(|parent| parent.eq_ignore_ascii_case(&candidate.name)))
        || (is_broad_genre(&target.name)
            && candidate
                .parent_broad
                .as_deref()
                .is_some_and(|parent| parent.eq_ignore_ascii_case(&target.name)));
    if broad_match {
        return GenreMatch::BroadMatch;
    }

    let candidate_is_known =
        is_broad_genre(&candidate.name) || parent_broad_genre(&candidate.name).is_some();
    let target_is_known =
        is_broad_genre(&target.name) || parent_broad_genre(&target.name).is_some();
    if candidate_is_known && target_is_known {
        GenreMatch::Mismatch
    } else {
        GenreMatch::Unknown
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

    fn evaluate_context(&self, candidate_genres: &[String], ctx: &RankingContext) -> ScorerOutput {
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
        candidate_genres: &[String],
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

        let mut best: Option<GenreMatch> = None;
        for candidate in candidate_genres {
            for (target, _) in target_genres {
                let pair = classify_pair(candidate, target);
                if best.map_or(true, |current| {
                    self.score_for(pair) > self.score_for(current)
                }) {
                    best = Some(pair);
                }
            }
        }
        let genre_match = best.unwrap_or(GenreMatch::Unknown);
        let confidence = if candidate_genres.is_empty() {
            0.0
        } else {
            match genre_match {
                GenreMatch::Exact => 0.85,
                GenreMatch::Related => 0.75,
                GenreMatch::Thematic => 0.65,
                GenreMatch::BroadMatch => 0.65,
                GenreMatch::Mismatch => 0.65,
                GenreMatch::Unknown => 0.25,
            }
        };
        let reasons = match genre_match {
            GenreMatch::Exact => vec!["Exact genre/microgenre match".to_string()],
            GenreMatch::Related => vec!["Related genre/microgenre match".to_string()],
            GenreMatch::Thematic => vec!["Shared thematic music category".to_string()],
            GenreMatch::BroadMatch => vec!["Broad genre family match".to_string()],
            GenreMatch::Mismatch => vec!["Known genre mismatch".to_string()],
            GenreMatch::Unknown => Vec::new(),
        };

        ScorerOutput {
            score: self.score_for(genre_match),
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

    fn tags(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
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
                0.55,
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
            assert_eq!(result.score, expected_score);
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
    fn thematic_categories_are_not_exact_musical_genre_matches() {
        for (candidate, target) in [
            (&["Video Game"][..], &["Video Game"][..]),
            (&["Game Soundtrack"][..], &["Soundtrack"][..]),
        ] {
            let result = evaluate(candidate, target);
            assert_eq!(result.genre_match, Some(GenreMatch::Thematic));
            assert_eq!(result.score, 0.55);
        }

        let unrelated_music = evaluate(&["Breakcore"], &["Video Game"]);
        assert_eq!(unrelated_music.genre_match, Some(GenreMatch::Unknown));
    }
}
