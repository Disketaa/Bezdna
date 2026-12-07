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
fn identical_unverified_tags_supply_no_genre_confidence() {
    for raw in ["Obscure Microgenre", "late bus commute"] {
        let result = evaluate(&[raw], &[raw]);
        assert_eq!(result.genre_match, Some(GenreMatch::Unknown));
        assert_eq!(result.confidence, 0.0);
        assert_eq!(result.score, 0.40);
    }
}

#[test]
fn rnb_alias_stays_broad_even_with_full_source_confidence() {
    let result = evaluate(&["Rnb"], &["R&B"]);
    assert_eq!(result.genre_match, Some(GenreMatch::BroadMatch));
    assert!((result.confidence - 0.18).abs() < f64::EPSILON);
    assert!((result.score - 0.518).abs() < f64::EPSILON);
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
