use super::*;

fn track(
    artist: &str,
    title: &str,
    duration: f64,
    instrumental: bool,
    lyrics: Option<&str>,
) -> LrclibTrack {
    LrclibTrack {
        track_name: title.to_string(),
        artist_name: artist.to_string(),
        duration: Some(duration),
        instrumental,
        plain_lyrics: lyrics.map(str::to_string),
        synced_lyrics: None,
    }
}

const ENGLISH: &str = "There was a time when every road seemed open before us, and all the small \
    adventures of the world were waiting beyond the quiet streets of our old town. \
    We followed the river through the fields and watched the birds return at sunset.";

#[test]
fn language_detection_rejects_short_repetitive_and_returns_confidence() {
    assert!(detect_language("hello").is_err());
    assert!(detect_language(&"hello ".repeat(100)).is_err());
    let (language, confidence) = detect_language(ENGLISH).unwrap();
    assert_eq!(language, "eng");
    assert!(confidence >= MIN_LANGUAGE_CONFIDENCE);
}

#[test]
fn language_detection_ignores_synced_timestamps() {
    let synced = ENGLISH
        .split_whitespace()
        .enumerate()
        .map(|(index, word)| format!("[{index:02}:00.00] {word}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(detect_language(&synced).unwrap().0, "eng");
}

#[test]
fn matching_accepts_same_recording_and_rejects_different_metadata() {
    let request = LanguageRequest::new("Artist", "Song", Some(200_000));
    let tracks = vec![
        track("Other Artist", "Song", 200.0, false, Some(ENGLISH)),
        track("Artist", "Different Song", 200.0, false, Some(ENGLISH)),
        track("Artist", "Song", 260.0, false, Some(ENGLISH)),
        track("Artist", "Song", 200.0, true, Some(ENGLISH)),
        track("Artist", "Song", 201.0, false, Some(ENGLISH)),
    ];
    assert_eq!(
        classify_search_response(&request, &tracks),
        LookupOutcome::Unresolved(UnresolvedReason::AmbiguousMatch)
    );
    assert!(matches!(
        classify_search_response(&request, &tracks[4..]),
        LookupOutcome::Resolved(_)
    ));
    assert!(tracks[..3]
        .iter()
        .all(|track| match_score(&request, track).is_none()));
}

#[test]
fn matching_keeps_remix_separate_from_original() {
    let original = LanguageRequest::new("Artist", "Song", Some(200_000));
    let remix = LanguageRequest::new("Artist", "Song (Remix)", Some(200_000));
    let tracks = [
        track("Artist", "Song", 200.0, false, Some(ENGLISH)),
        track("Artist", "Song (Remix)", 200.0, false, Some(ENGLISH)),
    ];
    assert!(match_score(&original, &tracks[0]).is_some());
    assert!(match_score(&original, &tracks[1]).is_none());
    assert!(match_score(&remix, &tracks[0]).is_none());
    assert!(match_score(&remix, &tracks[1]).is_some());
}

#[test]
fn radio_edit_is_not_merged_with_unmarked_recording() {
    let original = LanguageRequest::new("One-T", "The Magic Key", Some(228_700));
    let edit = track(
        "One-T",
        "The Magic Key (Radio Edit; 2022 Remaster)",
        229.433,
        false,
        Some(ENGLISH),
    );
    assert_eq!(
        normalize_title(&original.title),
        normalize_title(&edit.track_name)
    );
    assert!(match_score(&original, &edit).is_none());
    let requested_edit = LanguageRequest::new("One-T", &edit.track_name, Some(229_433));
    assert!(match_score(&requested_edit, &edit).is_some());
    assert!(match_score(
        &requested_edit,
        &track("One-T", "The Magic Key", 228.7, false, Some(ENGLISH))
    )
    .is_none());
}

#[test]
fn re_edit_is_not_accepted_as_original_by_fuzzy_matching() {
    let original = LanguageRequest::new("Icona Pop", "I Love It", Some(157_150));
    let edit = track(
        "Icona Pop",
        "I Love It (feat. Charli XCX) [I Don't Care 2022 Re-Edit]",
        152.672,
        false,
        Some(ENGLISH),
    );
    assert!(titles_match(&original.title, &edit.track_name));
    assert!(match_score(&original, &edit).is_none());
}

#[test]
fn instrumental_is_distinct_from_unknown() {
    let request = LanguageRequest::new("Artist", "Song", Some(200_000));
    let tracks = vec![track("Artist", "Song", 200.0, true, None)];
    assert_eq!(
        classify_search_response(&request, &tracks),
        LookupOutcome::Resolved(LanguageHint::instrumental())
    );

    let no_lyrics = vec![track("Artist", "Song", 200.0, false, None)];
    assert_eq!(
        classify_search_response(&request, &no_lyrics),
        LookupOutcome::Unresolved(UnresolvedReason::NoLyrics)
    );
}

#[test]
fn retry_after_accepts_seconds_and_http_date() {
    assert_eq!(parse_retry_after("42"), Some(42));
    assert!(parse_retry_after("Wed, 21 Oct 2015 07:28:00 GMT").is_some());
    assert_eq!(parse_retry_after("bad value"), None);
}

#[test]
fn plain_failure_falls_back_to_synced_and_low_confidence_is_explicit() {
    let request = LanguageRequest::new("Artist", "Song", Some(200_000));
    let mut candidate = track("Artist", "Song", 200.0, false, Some("hello"));
    candidate.synced_lyrics = Some(ENGLISH.to_string());
    assert!(matches!(
        classify_search_response(&request, &[candidate]),
        LookupOutcome::Resolved(_)
    ));
    let low = vec![track("Artist", "Song", 200.0, false, Some("hello"))];
    assert_eq!(
        classify_search_response(&request, &low),
        LookupOutcome::Unresolved(UnresolvedReason::LowConfidence)
    );
}

#[test]
fn tied_vocal_and_instrumental_records_are_ambiguous_but_exact_duplicates_are_not() {
    let request = LanguageRequest::new("Artist", "Song", Some(200_000));
    let vocal = track("Artist", "Song", 200.0, false, Some(ENGLISH));
    let instrumental = track("Artist", "Song", 200.0, true, None);
    assert_eq!(
        classify_search_response(&request, &[vocal.clone(), instrumental]),
        LookupOutcome::Unresolved(UnresolvedReason::AmbiguousMatch)
    );
    assert!(matches!(
        classify_search_response(&request, &[vocal.clone(), vocal.clone()]),
        LookupOutcome::Resolved(_)
    ));
}

#[test]
fn vocal_instrumental_conflict_is_not_hidden_by_duration_score() {
    let request = LanguageRequest::new("Artist", "Song", Some(200_000));
    let vocal = track("Artist", "Song", 200.0, false, Some(ENGLISH));
    let instrumental = track("Artist", "Song", 202.0, true, None);
    assert_eq!(
        classify_search_response(&request, &[vocal, instrumental]),
        LookupOutcome::Unresolved(UnresolvedReason::AmbiguousMatch)
    );
}

#[test]
fn weak_instrumental_alternative_does_not_veto_exact_vocal() {
    let request = LanguageRequest::new("The Artist", "The Song", Some(200_000));
    let vocal = track("The Artist", "The Song", 200.0, false, Some(ENGLISH));
    let weak = track("The Artist", "The Song Extra", 200.0, true, None);
    assert!(match_score(&request, &weak).is_some());
    assert_eq!(
        classify_search_response(&request, &[vocal, weak]),
        LookupOutcome::Resolved(LanguageHint::known(
            "eng",
            detect_language(ENGLISH).unwrap().1
        ))
    );
}

#[test]
fn equivalent_duplicates_with_fractional_duration_and_missing_lyrics_resolve() {
    let request = LanguageRequest::new("Artist", "Song", Some(200_000));
    let empty = track("Artist", "Song", 200.0, false, None);
    let vocal = track("ARTIST", "SONG", 200.4, false, Some(ENGLISH));
    assert!(matches!(
        classify_search_response(&request, &[empty, vocal]),
        LookupOutcome::Resolved(LanguageHint {
            status: LanguageStatus::Known,
            ..
        })
    ));
}

#[test]
fn tied_conflicting_detected_languages_are_ambiguous() {
    let request = LanguageRequest::new("Artist", "Song", Some(200_000));
    let english = track("Artist", "Song", 200.0, false, Some(ENGLISH));
    let russian_text = "Это была долгая дорога через тихие поля и старые дома, где вечерний ветер приносил воспоминания о друзьях и теплых летних днях. Мы шли вдоль реки и слушали птиц.";
    let russian = track("Artist", "Song", 200.0, false, Some(russian_text));
    assert_eq!(
        classify_search_response(&request, &[english, russian]),
        LookupOutcome::Unresolved(UnresolvedReason::AmbiguousMatch)
    );
}

#[test]
fn known_language_requires_a_confirmed_status() {
    assert_eq!(
        LanguageHint::known("rus", 0.9).known_language(),
        Some("rus")
    );
    assert_eq!(LanguageHint::instrumental().known_language(), None);
    assert_eq!(LanguageHint::unknown().known_language(), None);
}
