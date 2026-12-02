use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::sync::Semaphore;

use crate::db::{now_epoch, Database};
use crate::error::AppError;
use crate::recommendations::ranking::RankedCandidate;
use crate::recommendations::types::{
    jaccard_tokens, normalize_artist, normalize_title, token_set, CandidateDebug, RadioTrackItem,
    VersionFlags,
};
use crate::sources::{MusicSource, Track};

const MATCH_CACHE_TTL_SECS: i64 = 60 * 60 * 24 * 7; // 7 days
const NEGATIVE_CACHE_TTL_SECS: i64 = 60 * 60 * 12; // 12 hours

fn track_provider(track: &Track) -> &'static str {
    if track.id.starts_with("ym:") {
        "yandex"
    } else {
        "soundcloud"
    }
}

#[derive(Clone)]
pub struct TrackMatcher {
    db: Database,
    min_confidence: f64,
}

impl TrackMatcher {
    pub fn new(db: Database, min_confidence: f64) -> Self {
        Self {
            db,
            min_confidence: min_confidence.clamp(0.4, 0.95),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn match_candidate(
        &self,
        source: &dyn MusicSource,
        artist: &str,
        title: &str,
        canonical_key: &str,
        recording_mbid: Option<&str>,
        expected_duration_ms: Option<u64>,
        verify_stream: bool,
    ) -> Result<Option<Track>, AppError> {
        if let Some(cached) = self.get_cached_mapping(canonical_key, recording_mbid)? {
            match cached {
                Some(track)
                    if !matches!((recording_mbid, track.recording_mbid.as_deref()), (Some(expected), Some(actual)) if expected != actual)
                        && score_track_match(artist, title, expected_duration_ms, &track)
                            .is_some_and(|score| score >= self.min_confidence) =>
                {
                    return Ok(Some(track))
                }
                None => return Ok(None),
                _ => {}
            }
        }

        let query = format!("{artist} {title}");
        let results = match source.search(&query, 10).await {
            Ok(r) => r,
            Err(err) => {
                tracing::debug!(error = %err, key = %canonical_key, "provider search failed");
                return Ok(None);
            }
        };

        let mut scored: Vec<(Track, f64)> = results
            .iter()
            .filter_map(|tr| {
                if matches!((recording_mbid, tr.recording_mbid.as_deref()), (Some(expected), Some(actual)) if expected != actual) {
                    return None;
                }
                score_track_match(artist, title, expected_duration_ms, tr)
                    .filter(|&s| s >= self.min_confidence)
                    .map(|s| (tr.clone(), s))
            })
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));

        // Try top candidates and verify that the selected source can play them.
        for (candidate_track, conf) in scored.into_iter().take(3) {
            if verify_stream && source.resolve(&candidate_track.id).await.is_err() {
                continue;
            }
            self.put_matched(
                canonical_key,
                recording_mbid,
                track_provider(&candidate_track),
                &candidate_track,
                conf,
            )?;
            return Ok(Some(candidate_track));
        }

        self.put_failed(canonical_key, recording_mbid, "soundcloud")?;
        Ok(None)
    }

    /// Resolves up to `target_count` verified playable tracks from ranked candidates
    /// using bounded concurrency, skipping unavailable recordings without interrupting playback.
    pub async fn resolve_batch_bounded(
        &self,
        source: Arc<dyn MusicSource>,
        ranked: Vec<RankedCandidate>,
        target_count: usize,
        concurrency: usize,
        cancel: Arc<AtomicBool>,
    ) -> Vec<RadioTrackItem> {
        let sem = Arc::new(Semaphore::new(concurrency.clamp(1, 6)));
        let mut resolved = Vec::with_capacity(target_count);
        let mut idx = 0usize;

        while resolved.len() < target_count && idx < ranked.len() {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            let remaining = target_count - resolved.len();
            let batch_size = (remaining + 3)
                .min(ranked.len() - idx)
                .min(concurrency.max(2) * 2);
            let slice = &ranked[idx..idx + batch_size];
            idx += batch_size;

            let mut handles = Vec::with_capacity(slice.len());
            for item in slice {
                let item = item.clone();
                let source = Arc::clone(&source);
                let sem = Arc::clone(&sem);
                let matcher = self.clone();
                let cancel_flag = Arc::clone(&cancel);
                handles.push(tokio::spawn(async move {
                    let _permit = sem.acquire().await.ok()?;
                    if cancel_flag.load(Ordering::Acquire) {
                        return None;
                    }
                    // Native catalog candidates skip external recording matching:
                    // they already exist in the playback catalog. The stream is
                    // still verified below for availability/DRM.
                    let track = if let Some(native) = item.candidate.native_track.clone() {
                        if !native.playable {
                            tracing::info!(
                                track_id = %native.id,
                                reason = native.unavailable_reason.as_deref().unwrap_or("unavailable"),
                                "skipping unavailable native catalog candidate"
                            );
                            return None;
                        }
                        if source.resolve(&native.id).await.is_err() {
                            return None;
                        }
                        let _ = matcher.put_matched(
                            &item.candidate.canonical_key,
                            item.candidate.recording_mbid.as_deref(),
                            track_provider(&native),
                            &native,
                            1.0,
                        );
                        native
                    } else {
                        matcher
                            .match_candidate(
                                source.as_ref(),
                                &item.candidate.artist,
                                &item.candidate.title,
                                &item.candidate.canonical_key,
                                item.candidate.recording_mbid.as_deref(),
                                item.candidate.duration_ms,
                                true,
                            )
                            .await
                            .ok()
                            .flatten()?
                    };
                    if !track.playable {
                        tracing::info!(
                            track_id = %track.id,
                            reason = track.unavailable_reason.as_deref().unwrap_or("unavailable"),
                            "skipping unavailable matched recommendation track"
                        );
                        return None;
                    }
                    if let Err(err) = source.resolve(&track.id).await {
                        tracing::warn!(
                            track_id = %track.id,
                            artist = %item.candidate.artist,
                            title = %item.candidate.title,
                            reason = %err,
                            "skipping unplayable track in recommendation queue"
                        );
                        if !err.is_transient_source_error() {
                            let _ = matcher.put_failed(
                                &item.candidate.canonical_key,
                                item.candidate.recording_mbid.as_deref(),
                                track_provider(&track),
                            );
                        }
                        return None;
                    }
                    let debug = CandidateDebug {
                        provider: if item.candidate.native_track.is_some() {
                            track_provider(&track).to_string()
                        } else {
                            "listenbrainz".to_string()
                        },
                        channel: item.explanation.channel,
                        fallback_stage: item.fallback_stage.clone(),
                        genre_relevance: item.explanation.scores.genre_relevance,
                        artist_affinity: item.explanation.scores.long_term_affinity,
                        novelty: item.explanation.scores.novelty,
                        exposure_count: item.exposure_count,
                        final_score: item.explanation.scores.final_score,
                    };
                    let mut track = track;
                    // Candidate tags lack per-tag provenance, so do not promote them
                    // into playback-track genres or tags.
                    if track.recording_mbid.is_none() {
                        track.recording_mbid = item.candidate.recording_mbid.clone();
                    }
                    Some(RadioTrackItem {
                        track,
                        canonical_key: item.candidate.canonical_key,
                        recording_mbid: item.candidate.recording_mbid,
                        artist_mbid: item.candidate.artist_mbid,
                        tags: item.candidate.tags,
                        discovery_tier: item.candidate.tier,
                        popularity_tier: item.popularity_tier,
                        explanation: item.explanation,
                        was_unheard: item.was_unheard,
                        debug: Some(debug),
                    })
                }));
            }

            for h in handles {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(Some(matched_item)) = h.await {
                    if !resolved
                        .iter()
                        .any(|r: &RadioTrackItem| r.track.id == matched_item.track.id)
                    {
                        resolved.push(matched_item);
                        if resolved.len() >= target_count {
                            break;
                        }
                    }
                }
            }
        }

        resolved
    }

    fn get_cached_mapping(
        &self,
        canonical_key: &str,
        recording_mbid: Option<&str>,
    ) -> Result<Option<Option<Track>>, AppError> {
        let now = now_epoch();
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT status, track_json, expires_at FROM provider_track_mappings
                 WHERE (?2 IS NOT NULL AND recording_mbid = ?2)
                    OR (?2 IS NULL AND canonical_key = ?1 AND recording_mbid IS NULL)
                 ORDER BY updated_at DESC LIMIT 1",
            )?;
            let mut rows = stmt.query(rusqlite::params![canonical_key, recording_mbid])?;
            if let Some(row) = rows.next()? {
                let status: String = row.get(0)?;
                let track_json: Option<String> = row.get(1)?;
                let expires_at: i64 = row.get(2)?;
                if expires_at > now {
                    if status == "matched" {
                        if let Some(json) = track_json {
                            if let Ok(track) = serde_json::from_str::<Track>(&json) {
                                return Ok(Some(Some(track)));
                            }
                        }
                    } else if status == "failed" {
                        return Ok(Some(None));
                    }
                }
            }
            Ok(None)
        })
    }

    fn put_matched(
        &self,
        canonical_key: &str,
        recording_mbid: Option<&str>,
        provider: &str,
        track: &Track,
        confidence: f64,
    ) -> Result<(), AppError> {
        let now = now_epoch();
        let expires = now + MATCH_CACHE_TTL_SECS;
        let json = serde_json::to_string(track)?;
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO provider_track_mappings
                    (canonical_key, provider, status, provider_track_id, track_json, confidence, updated_at, expires_at, recording_mbid)
                 VALUES (?1, ?2, 'matched', ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(canonical_key) DO UPDATE SET
                    provider = excluded.provider,
                    status = 'matched',
                    provider_track_id = excluded.provider_track_id,
                    track_json = excluded.track_json,
                    confidence = excluded.confidence,
                    updated_at = excluded.updated_at,
                    expires_at = excluded.expires_at,
                    recording_mbid = COALESCE(excluded.recording_mbid, provider_track_mappings.recording_mbid)",
                rusqlite::params![
                    canonical_key,
                    provider,
                    track.id,
                    json,
                    confidence,
                    now,
                    expires,
                    recording_mbid
                ],
            )?;
            Ok(())
        })
    }

    fn put_failed(
        &self,
        canonical_key: &str,
        recording_mbid: Option<&str>,
        provider: &str,
    ) -> Result<(), AppError> {
        let now = now_epoch();
        let expires = now + NEGATIVE_CACHE_TTL_SECS;
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO provider_track_mappings
                    (canonical_key, provider, status, provider_track_id, track_json, confidence, updated_at, expires_at, recording_mbid)
                 VALUES (?1, ?2, 'failed', NULL, NULL, 0.0, ?3, ?4, ?5)
                 ON CONFLICT(canonical_key) DO UPDATE SET
                    provider = excluded.provider,
                    status = 'failed',
                    provider_track_id = NULL,
                    track_json = NULL,
                    confidence = 0.0,
                    updated_at = excluded.updated_at,
                    expires_at = excluded.expires_at,
                    recording_mbid = COALESCE(excluded.recording_mbid, provider_track_mappings.recording_mbid)",
                rusqlite::params![canonical_key, provider, now, expires, recording_mbid],
            )?;
            Ok(())
        })
    }
}

pub fn select_best_match(
    expected_artist: &str,
    expected_title: &str,
    expected_duration_ms: Option<u64>,
    candidates: &[Track],
) -> Option<(Track, f64)> {
    let mut best: Option<(Track, f64)> = None;
    for tr in candidates {
        if let Some(score) =
            score_track_match(expected_artist, expected_title, expected_duration_ms, tr)
        {
            if score >= 0.62 && best.as_ref().map_or(true, |(_, b_score)| score > *b_score) {
                best = Some((tr.clone(), score));
            }
        }
    }
    best
}

pub fn score_track_match(
    expected_artist: &str,
    expected_title: &str,
    expected_duration_ms: Option<u64>,
    candidate: &Track,
) -> Option<f64> {
    if !candidate.playable {
        return None;
    }
    if candidate.duration_ms > 0 && candidate.duration_ms < 25_000 {
        return None;
    }

    let exp_flags = VersionFlags::from_text(&format!("{expected_artist} {expected_title}"));
    let cand_flags = VersionFlags::from_text(&format!("{} {}", candidate.artist, candidate.title));
    if cand_flags.has_unwanted_variant(&exp_flags)
        || VersionFlags::from_text(expected_title)
            .has_unwanted_variant(&VersionFlags::from_text(&candidate.title))
    {
        return None;
    }

    let duration_score = match expected_duration_ms.filter(|&d| d > 25_000) {
        Some(exp_ms) if candidate.duration_ms > 0 => {
            let ratio_diff = (candidate.duration_ms as f64 - exp_ms as f64).abs() / exp_ms as f64;
            if !durations_compatible(Some(exp_ms), Some(candidate.duration_ms)) {
                return None;
            }
            (1.0 - ratio_diff * 1.4).clamp(0.0, 1.0)
        }
        _ => 0.75,
    };

    let exp_norm_title = normalize_title(expected_title);
    let exp_norm_artist = normalize_artist(expected_artist);
    let cand_norm_title = normalize_title(&candidate.title);
    let cand_norm_artist = normalize_artist(&candidate.artist);

    if exp_norm_title.is_empty() || exp_norm_artist.is_empty() {
        return None;
    }

    let stripped_cand_title = strip_artist_prefix_from_title(&cand_norm_title, &exp_norm_artist);

    let title_sim = string_similarity(&exp_norm_title, &stripped_cand_title)
        .max(string_similarity(&exp_norm_title, &cand_norm_title));

    let artist_in_title = cand_norm_title.contains(&exp_norm_artist);
    let artist_sim = if artist_in_title {
        string_similarity(&exp_norm_artist, &cand_norm_artist).max(0.85)
    } else {
        string_similarity(&exp_norm_artist, &cand_norm_artist)
    };

    if title_sim < 0.45 || artist_sim < 0.35 {
        return None;
    }

    let combined = 0.50 * title_sim + 0.35 * artist_sim + 0.15 * duration_score;
    Some(combined.clamp(0.0, 1.0))
}

pub(crate) fn durations_compatible(expected: Option<u64>, actual: Option<u64>) -> bool {
    match (expected.filter(|&d| d > 0), actual.filter(|&d| d > 0)) {
        (Some(expected), Some(actual)) => {
            actual.abs_diff(expected) <= 10_000
                || (actual.abs_diff(expected) as f64 / expected as f64) <= 0.15
        }
        _ => true,
    }
}

fn strip_artist_prefix_from_title(cand_norm_title: &str, exp_norm_artist: &str) -> String {
    if let Some(rest) = cand_norm_title.strip_prefix(exp_norm_artist) {
        let trimmed = rest.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    cand_norm_title.to_string()
}

fn string_similarity(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let ta = token_set(a);
    let tb = token_set(b);
    let jaccard = jaccard_tokens(&ta, &tb);
    if a.contains(b) || b.contains(a) {
        jaccard.max(0.75)
    } else {
        jaccard
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sc_track(id: &str, artist: &str, title: &str, duration_ms: u64) -> Track {
        Track {
            id: id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            duration_ms,
            release_year: None,
            thumbnail_url: None,
            avatar_url: None,
            artist_id: None,
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: Vec::new(),
            tags: Vec::new(),
            genre_source: None,
            genre_source_level: None,
            genre_confidence: None,
            recording_mbid: None,
        }
    }

    #[test]
    fn skips_unavailable_search_candidates() {
        let mut blocked = sc_track("sc:1", "Aphex Twin", "Xtal", 294_000);
        blocked.playable = false;
        blocked.unavailable_reason = Some("DRM protected".to_string());
        let playable = sc_track("sc:2", "Aphex Twin", "Xtal (Official Audio)", 293_000);
        let matched =
            select_best_match("Aphex Twin", "Xtal", Some(294_000), &[blocked, playable]).unwrap();
        assert_eq!(matched.0.id, "sc:2");
    }

    #[test]
    fn rejects_nightcore_sped_up_remix_and_duration_mismatch() {
        let candidates = vec![
            sc_track(
                "sc:1",
                "Uploader",
                "Aphex Twin - Xtal (Nightcore Remix)",
                180_000,
            ),
            sc_track("sc:2", "Uploader", "Xtal (Sped Up)", 200_000),
            sc_track("sc:3", "Aphex Twin", "Xtal", 40_000),
            sc_track("sc:4", "Aphex Twin", "Xtal (Official Audio)", 293_000),
        ];

        let matched = select_best_match("Aphex Twin", "Xtal", Some(294_000), &candidates).unwrap();
        assert_eq!(matched.0.id, "sc:4");
        assert!(matched.1 > 0.85);
    }

    #[test]
    fn never_silently_substitutes_unrelated_track() {
        let candidates = vec![sc_track(
            "sc:99",
            "Completely Other",
            "Unrelated Song",
            200_000,
        )];
        assert!(
            select_best_match("Squarepusher", "Beep Street", Some(390_000), &candidates).is_none()
        );
    }

    #[test]
    fn rejects_large_duration_difference_and_missing_expected_version() {
        assert!(score_track_match(
            "Artist",
            "Song",
            Some(192_000),
            &sc_track("1", "Artist", "Song", 109_000)
        )
        .is_none());
        assert!(score_track_match(
            "Artist",
            "Song (Live)",
            Some(192_000),
            &sc_track("1", "Artist", "Song", 192_000)
        )
        .is_none());
    }

    #[test]
    fn matching_preserves_expected_versions_and_artist_name_behavior() {
        for title in [
            "Song (Live)",
            "Song (Remix)",
            "Song (Instrumental)",
            "Song (Sped Up)",
        ] {
            let candidate = sc_track("1", "Artist", title, 192_000);
            assert!(score_track_match("Artist", title, Some(192_000), &candidate).is_some());
            assert!(score_track_match("Artist", "Song", Some(192_000), &candidate).is_none());
            assert!(score_track_match(
                "Artist",
                title,
                Some(192_000),
                &sc_track("2", "Artist", "Song", 192_000)
            )
            .is_none());
        }
        // An artist name containing a version keyword is not a request for a cover.
        assert!(score_track_match(
            "Cover Band",
            "Song",
            Some(192_000),
            &sc_track("3", "Uploader", "Cover Band - Song", 192_000)
        )
        .is_some());
        assert!(score_track_match(
            "Artist",
            "Song",
            Some(192_000),
            &sc_track("4", "Artist", "Song (Official Audio)", 191_000)
        )
        .is_some());
    }

    #[test]
    fn caches_positive_and_negative_mappings_by_mbid_and_key() {
        let db = Database::open_in_memory().unwrap();
        let matcher = TrackMatcher::new(db, 0.62);
        let t = sc_track("sc:10", "Burial", "Archangel", 238_000);
        matcher
            .put_matched(
                "burial::archangel",
                Some("mbid-archangel"),
                "soundcloud",
                &t,
                0.95,
            )
            .unwrap();
        let hit = matcher
            .get_cached_mapping("other::key", Some("mbid-archangel"))
            .unwrap()
            .unwrap();
        assert_eq!(hit.unwrap().id, "sc:10");

        matcher
            .put_failed("unknown::missing", None, "soundcloud")
            .unwrap();
        let neg = matcher
            .get_cached_mapping("unknown::missing", None)
            .unwrap()
            .unwrap();
        assert!(neg.is_none());
    }
}
