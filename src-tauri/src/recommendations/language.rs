//! Track language enrichment through LRCLIB lyrics metadata.
//!
//! LRCLIB responses are matched against the requested artist, title, version
//! and duration before detection. Only the detected language, its confidence
//! and an instrumental/unknown status are cached; lyrics are never persisted.

use std::collections::HashSet;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;

use crate::error::AppError;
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

/// Lifetime of a persisted language observation.
pub const LANGUAGE_CACHE_TTL_SECS: i64 = 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageStatus {
    /// A reliable language was detected.
    Known,
    /// LRCLIB reports the track as instrumental.
    Instrumental,
    /// No reliable language (missing or low-confidence lyrics).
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

/// Result of a language lookup. `language` is only set for `Known` status.
#[derive(Debug, Clone, PartialEq)]
pub struct LanguageHint {
    pub status: LanguageStatus,
    pub language: Option<String>,
    pub confidence: Option<f64>,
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

    /// Confirmed language usable by affinity ranking. Instrumental and unknown
    /// tracks stay neutral.
    pub fn known_language(&self) -> Option<&str> {
        (self.status == LanguageStatus::Known)
            .then_some(self.language.as_deref())
            .flatten()
    }
}

/// Metadata used to find the matching LRCLIB record.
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

/// Testable boundary around the LRCLIB request.
#[async_trait]
pub trait LanguageLookup: Send + Sync {
    async fn lookup(&self, request: &LanguageRequest) -> Result<LanguageHint, AppError>;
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
    async fn lookup(&self, request: &LanguageRequest) -> Result<LanguageHint, AppError> {
        let response = self
            .http
            .get(LRCLIB_SEARCH_URL)
            .query(&[
                ("artist_name", request.artist.as_str()),
                ("track_name", request.title.as_str()),
            ])
            .send()
            .await
            .map_err(|error| AppError::Source(format!("LRCLIB request failed: {error}")))?;

        let status = response.status();
        if status.as_u16() == 404 {
            return Ok(LanguageHint::unknown());
        }
        if !status.is_success() {
            return Err(AppError::Source(format!(
                "LRCLIB returned HTTP {status}"
            )));
        }
        let body = response
            .text()
            .await
            .map_err(|error| AppError::Source(format!("LRCLIB read failed: {error}")))?;
        let tracks: Vec<LrclibTrack> = serde_json::from_str(&body)
            .map_err(|error| AppError::Source(format!("invalid LRCLIB response: {error}")))?;
        Ok(classify_search_response(request, &tracks))
    }
}

#[derive(Debug, Deserialize)]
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

fn classify_search_response(request: &LanguageRequest, tracks: &[LrclibTrack]) -> LanguageHint {
    let Some(best) = select_best_match(request, tracks) else {
        return LanguageHint::unknown();
    };
    if best.instrumental {
        return LanguageHint::instrumental();
    }
    let Some(text) = best
        .plain_lyrics
        .as_deref()
        .filter(|text| !text.trim().is_empty())
        .or_else(|| best.synced_lyrics.as_deref().filter(|text| !text.trim().is_empty()))
    else {
        return LanguageHint::unknown();
    };
    match detect_language(text) {
        Ok((language, confidence)) => LanguageHint::known(language, confidence),
        Err(_) => LanguageHint::unknown(),
    }
}

fn select_best_match<'a>(
    request: &LanguageRequest,
    tracks: &'a [LrclibTrack],
) -> Option<&'a LrclibTrack> {
    tracks
        .iter()
        .filter_map(|track| match_score(request, track).map(|score| (score, track)))
        .max_by_key(|(score, _)| *score)
        .map(|(_, track)| track)
}

/// Returns a positive match score when the LRCLIB record describes the same
/// recording. Version and duration mismatches are rejected outright.
fn match_score(request: &LanguageRequest, track: &LrclibTrack) -> Option<i64> {
    if !artists_match(&request.artist, &track.artist_name)
        || !titles_match(&request.title, &track.track_name)
    {
        return None;
    }

    let response_flags = VersionFlags::from_text(&track.track_name);
    let response_kind = TrackVersionKind::from_flags(&response_flags, &track.track_name);
    let version_matches = if request.version_kind == TrackVersionKind::Instrumental {
        track.instrumental || response_kind == TrackVersionKind::Instrumental
    } else {
        response_kind == request.version_kind
    };
    if !version_matches {
        return None;
    }

    let mut score = 0i64;
    // Prefer the vocal record when both a vocal and an instrumental match exist,
    // but keep the instrumental record usable when it is the only match.
    if track.instrumental && request.version_kind != TrackVersionKind::Instrumental {
        score -= 10;
    }
    if normalize_artist(&request.artist) == normalize_artist(&track.artist_name) {
        score += 20;
    }
    if normalize_title(&request.title) == normalize_title(&track.track_name) {
        score += 20;
    }
    if let (Some(requested), Some(found)) = (request.duration_ms, track.duration) {
        if !found.is_finite() || found < 0.0 {
            return None;
        }
        let found_ms = (found * 1000.0).round() as i64;
        let delta = (requested as i64 - found_ms).unsigned_abs();
        if delta > MAX_DURATION_DELTA_MS {
            return None;
        }
        score -= (delta / 1000) as i64;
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

/// Detects a language with the same reliability thresholds used by the former
/// Yandex lyrics path. Short, repetitive or low-confidence text stays unknown.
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
        let best = select_best_match(&request, &tracks).unwrap();
        assert_eq!(best.artist_name, "Artist");
        assert_eq!(best.track_name, "Song");
        assert!(!best.instrumental);
        assert_eq!(best.duration, Some(201.0));
    }

    #[test]
    fn matching_keeps_remix_separate_from_original() {
        let original = LanguageRequest::new("Artist", "Song", Some(200_000));
        let remix = LanguageRequest::new("Artist", "Song (Remix)", Some(200_000));
        let tracks = vec![
            track("Artist", "Song", 200.0, false, Some(ENGLISH)),
            track("Artist", "Song (Remix)", 200.0, false, Some(ENGLISH)),
        ];
        assert_eq!(
            select_best_match(&original, &tracks).unwrap().track_name,
            "Song"
        );
        assert_eq!(
            select_best_match(&remix, &tracks).unwrap().track_name,
            "Song (Remix)"
        );
    }

    #[test]
    fn instrumental_is_distinct_from_unknown() {
        let request = LanguageRequest::new("Artist", "Song", Some(200_000));
        let tracks = vec![track("Artist", "Song", 200.0, true, None)];
        assert_eq!(
            classify_search_response(&request, &tracks).status,
            LanguageStatus::Instrumental
        );

        let no_lyrics = vec![track("Artist", "Song", 200.0, false, None)];
        assert_eq!(
            classify_search_response(&request, &no_lyrics).status,
            LanguageStatus::Unknown
        );
    }

    #[test]
    fn known_language_requires_a_confirmed_status() {
        assert_eq!(LanguageHint::known("rus", 0.9).known_language(), Some("rus"));
        assert_eq!(LanguageHint::instrumental().known_language(), None);
        assert_eq!(LanguageHint::unknown().known_language(), None);
    }
}
