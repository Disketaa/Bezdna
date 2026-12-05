//! Track language enrichment through LRCLIB lyrics metadata.
//!
//! LRCLIB responses are matched against the requested artist, title, version
//! and duration before detection. Only the detected language, its confidence
//! and an instrumental/unknown status are cached; lyrics are never persisted.

use std::collections::HashSet;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;

use crate::recommendations::models::TrackVersionKind;
use crate::recommendations::types::{
    jaccard_tokens, normalize_artist, normalize_title, token_set, VersionFlags,
};

const LRCLIB_SEARCH_URL: &str = "https://lrclib.net/api/search";
const LRCLIB_USER_AGENT: &str = "Bezdna/1.1 (Dive language enrichment)";
const MIN_LANGUAGE_LETTERS: usize = 80;
const MIN_DISTINCT_WORDS: usize = 12;
const MIN_LANGUAGE_CONFIDENCE: f64 = 0.8;
const MAX_DURATION_DELTA_MS: u64 = 5_000;
/* Duration alone cannot disambiguate vocal and instrumental versions: the
score can differ by up to five points within the accepted duration window. */
const PLAUSIBLE_SCORE_GAP: i64 = 5;

/** Lifetime of a persisted language observation. */
pub const LANGUAGE_CACHE_TTL_SECS: i64 = 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageStatus {
    /** A reliable language was detected. */
    Known,
    /** LRCLIB reports the track as instrumental. */
    Instrumental,
    /** No reliable language (missing or low-confidence lyrics). */
    Unknown,
}

impl LanguageStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Known => "known",
            Self::Instrumental => "instrumental",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "known" => Some(Self::Known),
            "instrumental" => Some(Self::Instrumental),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

/** Result of a language lookup. `language` is only set for `Known` status. */
#[derive(Debug, Clone, PartialEq)]
pub struct LanguageHint {
    pub status: LanguageStatus,
    pub language: Option<String>,
    pub confidence: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnresolvedReason {
    NoMatch,
    AmbiguousMatch,
    NoLyrics,
    LowConfidence,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LookupOutcome {
    Resolved(LanguageHint),
    Unresolved(UnresolvedReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LookupFailure {
    RateLimited { retry_after_secs: Option<u64> },
    Timeout,
    Temporary,
    Malformed,
}

impl LanguageHint {
    pub fn known(language: impl Into<String>, confidence: f64) -> Self {
        Self {
            status: LanguageStatus::Known,
            language: Some(language.into()),
            confidence: Some(confidence),
        }
    }

    pub fn instrumental() -> Self {
        Self {
            status: LanguageStatus::Instrumental,
            language: None,
            confidence: None,
        }
    }

    pub fn unknown() -> Self {
        Self {
            status: LanguageStatus::Unknown,
            language: None,
            confidence: None,
        }
    }

    pub fn from_parts(
        status: LanguageStatus,
        language: Option<String>,
        confidence: Option<f64>,
    ) -> Self {
        Self {
            status,
            language: language.filter(|lang| !lang.trim().is_empty()),
            confidence,
        }
    }

    /** Confirmed language usable by affinity ranking. Instrumental and unknown
    tracks stay neutral. */
    pub fn known_language(&self) -> Option<&str> {
        (self.status == LanguageStatus::Known)
            .then_some(self.language.as_deref())
            .flatten()
    }
}

/** Metadata used to find the matching LRCLIB record. */
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageRequest {
    pub artist: String,
    pub title: String,
    pub duration_ms: Option<u64>,
    pub version_kind: TrackVersionKind,
}

impl LanguageRequest {
    pub fn new(
        artist: impl Into<String>,
        title: impl Into<String>,
        duration_ms: Option<u64>,
    ) -> Self {
        let title = title.into();
        let flags = VersionFlags::from_text(&title);
        Self {
            artist: artist.into(),
            version_kind: TrackVersionKind::from_flags(&flags, &title),
            title,
            duration_ms,
        }
    }
}

/** Testable boundary around the LRCLIB request. */
#[async_trait]
pub trait LanguageLookup: Send + Sync {
    async fn lookup(&self, request: &LanguageRequest) -> Result<LookupOutcome, LookupFailure>;
}

#[derive(Clone)]
pub struct LrclibClient {
    http: reqwest::Client,
}

impl LrclibClient {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .user_agent(LRCLIB_USER_AGENT)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { http }
    }
}

impl Default for LrclibClient {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl LanguageLookup for LrclibClient {
    async fn lookup(&self, request: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
        let response = self
            .http
            .get(LRCLIB_SEARCH_URL)
            .query(&[
                ("artist_name", request.artist.as_str()),
                ("track_name", request.title.as_str()),
            ])
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    LookupFailure::Timeout
                } else {
                    LookupFailure::Temporary
                }
            })?;

        let status = response.status();
        if status.as_u16() == 404 {
            return Ok(LookupOutcome::Unresolved(UnresolvedReason::NoMatch));
        }
        if status.as_u16() == 429 {
            let retry_after_secs = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(parse_retry_after);
            return Err(LookupFailure::RateLimited { retry_after_secs });
        }
        if !status.is_success() {
            return Err(LookupFailure::Temporary);
        }
        let body = response.text().await.map_err(|error| {
            if error.is_timeout() {
                LookupFailure::Timeout
            } else {
                LookupFailure::Temporary
            }
        })?;
        let tracks: Vec<LrclibTrack> =
            serde_json::from_str(&body).map_err(|_| LookupFailure::Malformed)?;
        Ok(classify_search_response(request, &tracks))
    }
}

#[derive(Debug, Clone, Deserialize)]
struct LrclibTrack {
    #[serde(rename = "trackName")]
    track_name: String,
    #[serde(rename = "artistName")]
    artist_name: String,
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    #[serde(rename = "plainLyrics", default)]
    plain_lyrics: Option<String>,
    #[serde(rename = "syncedLyrics", default)]
    synced_lyrics: Option<String>,
}

fn classify_search_response(request: &LanguageRequest, tracks: &[LrclibTrack]) -> LookupOutcome {
    let matching: Vec<_> = tracks
        .iter()
        .filter_map(|track| match_score(request, track).map(|score| (score, track)))
        .collect();
    let Some(best_score) = matching.iter().map(|(score, _)| *score).max() else {
        return LookupOutcome::Unresolved(UnresolvedReason::NoMatch);
    };
    let best_instrumental = matching
        .iter()
        .find(|(score, _)| *score == best_score)
        .unwrap()
        .1
        .instrumental;
    /* A weak metadata match must not veto an exact recording, but a small
    duration advantage alone cannot resolve a vocal/instrumental conflict. */
    if matching
        .iter()
        .filter(|(score, _)| best_score - score <= PLAUSIBLE_SCORE_GAP)
        .any(|(_, track)| track.instrumental != best_instrumental)
    {
        return LookupOutcome::Unresolved(UnresolvedReason::AmbiguousMatch);
    }
    let best: Vec<_> = matching
        .iter()
        .filter(|(score, _)| *score == best_score)
        .map(|(_, track)| *track)
        .collect();
    /* Same-language duplicates are harmless. Only reject a tied set when its
    recording identity or vocal/instrumental status conflicts. */
    if best
        .iter()
        .any(|track| track.instrumental != best[0].instrumental)
        || best.iter().any(|track| {
            normalize_title(&track.track_name) != normalize_title(&best[0].track_name)
                || normalize_artist(&track.artist_name) != normalize_artist(&best[0].artist_name)
                || match (track.duration, best[0].duration) {
                    (Some(a), Some(b)) => (a - b).abs() > 2.0,
                    (None, None) => false,
                    _ => true,
                }
        })
    {
        return LookupOutcome::Unresolved(UnresolvedReason::AmbiguousMatch);
    }
    if !best[0].instrumental {
        let detected: Vec<_> = best
            .iter()
            .filter_map(|track| {
                let plain = track
                    .plain_lyrics
                    .as_deref()
                    .filter(|text| !text.trim().is_empty());
                let synced = track
                    .synced_lyrics
                    .as_deref()
                    .filter(|text| !text.trim().is_empty());
                plain
                    .and_then(|text| detect_language(text).ok())
                    .or_else(|| synced.and_then(|text| detect_language(text).ok()))
            })
            .collect();
        if detected.windows(2).any(|pair| pair[0].0 != pair[1].0) {
            return LookupOutcome::Unresolved(UnresolvedReason::AmbiguousMatch);
        }
    }
    let best = best
        .iter()
        .copied()
        .find(|track| {
            track
                .plain_lyrics
                .as_deref()
                .is_some_and(|text| detect_language(text).is_ok())
                || track
                    .synced_lyrics
                    .as_deref()
                    .is_some_and(|text| detect_language(text).is_ok())
        })
        .unwrap_or(best[0]);
    if best.instrumental {
        return LookupOutcome::Resolved(LanguageHint::instrumental());
    }
    let plain = best
        .plain_lyrics
        .as_deref()
        .filter(|text| !text.trim().is_empty());
    let synced = best
        .synced_lyrics
        .as_deref()
        .filter(|text| !text.trim().is_empty());
    if let Some(text) = plain {
        if let Ok((language, confidence)) = detect_language(text) {
            return LookupOutcome::Resolved(LanguageHint::known(language, confidence));
        }
    }
    if let Some(text) = synced {
        if let Ok((language, confidence)) = detect_language(text) {
            return LookupOutcome::Resolved(LanguageHint::known(language, confidence));
        }
    }
    LookupOutcome::Unresolved(if plain.is_none() && synced.is_none() {
        UnresolvedReason::NoLyrics
    } else {
        UnresolvedReason::LowConfidence
    })
}

fn parse_retry_after(value: &str) -> Option<u64> {
    if let Ok(seconds) = value.trim().parse::<u64>() {
        return Some(seconds);
    }
    let (weekday, rest) = value.trim().split_once(", ")?;
    if !["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].contains(&weekday) {
        return None;
    }
    let mut parts = rest.split_whitespace();
    let day = parts.next()?.parse::<u32>().ok()?;
    let month = match parts.next()? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year = parts.next()?.parse::<i32>().ok()?;
    let mut time = parts.next()?.split(':');
    if parts.next()? != "GMT" || parts.next().is_some() {
        return None;
    }
    let (h, m, s) = (
        time.next()?.parse::<u64>().ok()?,
        time.next()?.parse::<u64>().ok()?,
        time.next()?.parse::<u64>().ok()?,
    );
    if time.next().is_some() || h > 23 || m > 59 || s > 60 || day == 0 || day > 31 {
        return None;
    }
    let y = year - i32::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u32;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp as u32 + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let target = (era as i64 * 146097 + doe as i64 - 719468)
        .checked_mul(86400)?
        .checked_add((h * 3600 + m * 60 + s) as i64)?
        .max(0) as u64;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(target.saturating_sub(now))
}

/** Returns a positive match score when the LRCLIB record describes the same
recording. Version and duration mismatches are rejected outright. */
fn match_score(request: &LanguageRequest, track: &LrclibTrack) -> Option<i64> {
    /* Shared title normalization removes radio-edit tags, but an explicitly
    edited recording cannot be identified as the unmarked version by duration. */
    let requested_title = request.title.to_lowercase();
    let found_title = track.track_name.to_lowercase();
    if ["radio edit", "re-edit"]
        .iter()
        .any(|tag| requested_title.contains(tag) != found_title.contains(tag))
    {
        return None;
    }
    if !artists_match(&request.artist, &track.artist_name)
        || !titles_match(&request.title, &track.track_name)
    {
        return None;
    }

    let response_flags = VersionFlags::from_text(&track.track_name);
    let response_kind = TrackVersionKind::from_flags(&response_flags, &track.track_name);
    let version_matches = if request.version_kind == TrackVersionKind::Instrumental {
        track.instrumental
            && (response_kind == TrackVersionKind::Instrumental
                || response_kind == TrackVersionKind::Original)
    } else {
        response_kind == request.version_kind
    };
    if !version_matches {
        return None;
    }

    let exact = normalize_artist(&request.artist) == normalize_artist(&track.artist_name)
        && normalize_title(&request.title) == normalize_title(&track.track_name);
    if request.duration_ms.is_none() && !exact {
        return None;
    }
    if request.duration_ms.is_some() && track.duration.is_none() && !exact {
        return None;
    }
    let mut score = if exact { 40 } else { 0 };
    if let (Some(requested), Some(found)) = (request.duration_ms, track.duration) {
        if !found.is_finite() || found < 0.0 {
            return None;
        }
        let found_ms = (found * 1000.0).round() as i64;
        let delta = (requested as i64 - found_ms).unsigned_abs();
        if delta > MAX_DURATION_DELTA_MS {
            return None;
        }
        score += 20 - (delta / 1000) as i64;
    }
    Some(score)
}

fn artists_match(requested: &str, found: &str) -> bool {
    let requested = normalize_artist(requested);
    let found = normalize_artist(found);
    text_matches(&requested, &found, 0.6)
}

fn titles_match(requested: &str, found: &str) -> bool {
    let requested = normalize_title(requested);
    let found = normalize_title(found);
    text_matches(&requested, &found, 0.75)
}

fn text_matches(requested: &str, found: &str, min_jaccard: f64) -> bool {
    if requested.is_empty() || found.is_empty() {
        return false;
    }
    if requested == found {
        return true;
    }
    let requested_tokens = token_set(requested);
    let found_tokens = token_set(found);
    let shorter = requested.len().min(found.len());
    if shorter >= 3
        && requested_tokens.len() >= 2
        && found_tokens.len() >= 2
        && (requested.contains(found) || found.contains(requested))
    {
        return true;
    }
    jaccard_tokens(&requested_tokens, &found_tokens) >= min_jaccard
}

/** Detects a language with the same reliability thresholds used by the former
Yandex lyrics path. Short, repetitive or low-confidence text stays unknown. */
pub fn detect_language(text: &str) -> Result<(String, f64), &'static str> {
    let text = strip_synced_tags(text);
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    if letters < MIN_LANGUAGE_LETTERS {
        return Err("lyrics contain fewer than 80 letters");
    }
    let words: HashSet<String> = text
        .split(|c: char| !c.is_alphabetic())
        .filter(|word| word.chars().count() >= 2)
        .map(str::to_lowercase)
        .collect();
    if words.len() < MIN_DISTINCT_WORDS {
        return Err("lyrics contain fewer than 12 distinct words");
    }
    let info = whatlang::detect(&text).ok_or("language detector returned no result")?;
    if info.confidence() < MIN_LANGUAGE_CONFIDENCE {
        return Err("language detection confidence below 0.8");
    }
    Ok((info.lang().code().to_string(), info.confidence()))
}

fn strip_synced_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_bracket = false;
    let mut in_angle = false;
    for ch in text.chars() {
        match ch {
            '[' => in_bracket = true,
            ']' if in_bracket => {
                in_bracket = false;
                out.push(' ');
            }
            '<' => in_angle = true,
            '>' if in_angle => {
                in_angle = false;
                out.push(' ');
            }
            _ if !in_bracket && !in_angle => out.push(ch),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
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

    const ENGLISH: &str =
        "There was a time when every road seemed open before us, and all the small \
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
}
