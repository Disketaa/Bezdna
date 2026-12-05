//! Asynchronous per-track genre resolution with SQLite caching.
//!
//! Playback must never wait on genre metadata. The enricher resolves genres
//! from existing source metadata and, when a recording MBID is available,
//! provider recording tags. Results, including unsuccessful lookups, are cached
//! in SQLite and concurrent requests for the same inputs are de-duplicated.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tokio::sync::Mutex as AsyncMutex;

use crate::db::{now_epoch, Database};
use crate::genre::merge_raw_tags;
use crate::recommendations::intelligence::genre::{
    classify_genre, verified_genre_labels, GenreLevel,
};
use crate::recommendations::models::TrackIdentity;
use crate::recommendations::ranking::features::genre_source_confidence;
use crate::recommendations::types::RecommendationProvider;
use crate::sources::GenreSourceLevel;

const POSITIVE_TTL_SECS: i64 = 60 * 60 * 24 * 30; // 30 days
const NEGATIVE_TTL_SECS: i64 = 60 * 60 * 12; // 12 hours
const CACHE_VERSION: &str = "genre-v5";

type InflightMap = Arc<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>;

/// Resolved genre metadata for a single track, returned to the frontend.
#[derive(Debug, Clone, Serialize)]
pub struct ResolvedGenre {
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    pub source: String,
    pub confidence: Option<f64>,
    pub recording_mbid: Option<String>,
}

impl ResolvedGenre {
    fn unknown(tags: Vec<String>) -> Self {
        Self {
            genres: Vec::new(),
            tags,
            source: crate::sources::Track::UNKNOWN_GENRE_SOURCE.to_string(),
            confidence: None,
            recording_mbid: None,
        }
    }
}

/// Returns `true` when the list contains at least one recognized microgenre.
///
/// Broad categories (e.g. `Electronic`) and unmapped labels do not count: they
/// are not specific enough to drive a contextual genre comparison.
pub fn has_microgenre(genres: &[String]) -> bool {
    genres
        .iter()
        .filter_map(|genre| classify_genre(genre))
        .any(|classified| classified.level == GenreLevel::Micro)
}

/// Decides whether genre metadata is too weak for contextual comparison.
///
/// A candidate needs enrichment when it has no genres, only broad categories,
/// or genres that come exclusively from a weak source (artist-level metadata or
/// an explicit low confidence). Reliable microgenres are left alone.
pub fn genres_need_enrichment(
    genres: &[String],
    source_level: Option<GenreSourceLevel>,
    source: Option<&str>,
    confidence: Option<f64>,
) -> bool {
    let normalized = verified_genre_labels(genres);
    if normalized.is_empty() {
        return true;
    }
    if !has_microgenre(&normalized) {
        return true;
    }
    genre_source_confidence(source_level, source, confidence) < 0.5
}

/// Candidate-level helper used by the Dive controller before selecting tracks
/// for asynchronous metadata refinement.
pub fn needs_enrichment(track: &TrackIdentity) -> bool {
    genres_need_enrichment(
        &track.genres,
        track.genre_source_level,
        track.genre_source.as_deref(),
        track.genre_confidence,
    )
}

#[derive(Clone)]
pub struct GenreEnricher {
    db: Database,
    inflight: InflightMap,
}

impl GenreEnricher {
    pub fn new(db: Database) -> Self {
        Self {
            db,
            inflight: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn cached(
        &self,
        provider: &str,
        artist: &str,
        title: &str,
        duration_ms: Option<u64>,
        recording_mbid: Option<&str>,
    ) -> Option<ResolvedGenre> {
        let recording_mbid = recording_mbid.filter(|id| !id.trim().is_empty());
        let key = cache_key(provider, artist, title, duration_ms, recording_mbid);
        self.get_cached(&key)
    }

    /// Resolve genre metadata for a track. Never blocks playback: callers should
    /// invoke this in a spawned task and apply the result when it arrives.
    #[allow(clippy::too_many_arguments)]
    pub async fn resolve(
        &self,
        provider: &dyn RecommendationProvider,
        artist: &str,
        title: &str,
        duration_ms: Option<u64>,
        existing_source: Option<&str>,
        existing_genres: &[String],
        existing_tags: &[String],
        recording_mbid: Option<&str>,
        cancel: &Arc<std::sync::atomic::AtomicBool>,
    ) -> ResolvedGenre {
        if artist.trim().is_empty() || title.trim().is_empty() {
            return ResolvedGenre::unknown(existing_tags.to_vec());
        }
        if !provider.has_optional_auth() {
            return self.fallback(
                existing_genres,
                existing_tags,
                existing_source,
                recording_mbid,
            );
        }
        let recording_mbid = recording_mbid.filter(|id| !id.trim().is_empty());
        let key = cache_key(provider.name(), artist, title, duration_ms, recording_mbid);

        if let Some(cached) =
            self.cached(provider.name(), artist, title, duration_ms, recording_mbid)
        {
            return cached;
        }

        // De-duplicate concurrent lookups for the same track: the second caller
        // waits on the per-key lock, then re-reads the cache the first filled.
        let Some(inflight_guard) = InflightGuard::acquire(&self.inflight, &key) else {
            return self.fallback(
                existing_genres,
                existing_tags,
                existing_source,
                recording_mbid,
            );
        };
        let _permit = inflight_guard.lock.lock().await;

        if let Some(cached) =
            self.cached(provider.name(), artist, title, duration_ms, recording_mbid)
        {
            return cached;
        }

        let (resolved, should_cache) = self
            .resolve_uncached(
                provider,
                artist,
                title,
                duration_ms,
                existing_source,
                existing_genres,
                existing_tags,
                recording_mbid,
                cancel,
            )
            .await;

        if should_cache {
            self.put_cached(&key, artist, title, &resolved);
        }
        resolved
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_uncached(
        &self,
        provider: &dyn RecommendationProvider,
        artist: &str,
        title: &str,
        duration_ms: Option<u64>,
        existing_source: Option<&str>,
        existing_genres: &[String],
        existing_tags: &[String],
        recording_mbid: Option<&str>,
        cancel: &Arc<std::sync::atomic::AtomicBool>,
    ) -> (ResolvedGenre, bool) {
        // Start from existing source metadata (e.g. SoundCloud genre/tag_list).
        let base_genres = verified_genre_labels(existing_genres);
        let mut genres = base_genres;
        let mut source = if genres.is_empty() {
            crate::sources::Track::UNKNOWN_GENRE_SOURCE.to_string()
        } else {
            existing_source.unwrap_or("unknown").to_string()
        };
        let mut confidence = None;
        let mut resolved_mbid = recording_mbid.map(str::to_string);
        let mut tags = existing_tags.to_vec();
        merge_raw_tags(&mut tags, existing_genres);
        let mut lookup_succeeded = false;

        type ProviderGenreMetadata = (Option<String>, Vec<String>, String);
        let mut provider_meta: Option<ProviderGenreMetadata> = None;
        if let Some(mbid) = recording_mbid.filter(|id| !id.trim().is_empty()) {
            match provider
                .recording_metadata_batch(&[mbid.to_string()], cancel)
                .await
            {
                Ok(rows) => {
                    lookup_succeeded = true;
                    provider_meta = rows
                        .into_iter()
                        .find(|row| {
                            row.recording_mbid.as_deref() == Some(mbid)
                                && crate::recommendations::types::recording_identity_matches(
                                    artist,
                                    title,
                                    &row.artist,
                                    &row.title,
                                )
                                && duration_is_verified(duration_ms, row.duration_ms)
                        })
                        .map(|meta| (meta.recording_mbid, meta.tags, provider.name().to_string()));
                }
                Err(err) => {
                    tracing::debug!(error = %err, artist, title, "recording metadata lookup failed");
                }
            }
        }

        if let Some((_, batch_tags, _)) = &provider_meta {
            merge_raw_tags(&mut tags, batch_tags);
        }
        if provider_meta
            .as_ref()
            .map_or(true, |meta| verified_genre_labels(&meta.1).is_empty())
        {
            match provider
                .genre_metadata(artist, title, duration_ms, cancel)
                .await
            {
                Ok(meta) => {
                    lookup_succeeded = true;
                    provider_meta = meta
                        .filter(|meta| {
                            let identity_ok = recording_mbid
                                .filter(|id| !id.trim().is_empty())
                                .map_or(true, |id| meta.recording_mbid.as_deref() == Some(id));
                            identity_ok && duration_is_verified(duration_ms, meta.duration_ms)
                        })
                        .map(|meta| (meta.recording_mbid, meta.tags, meta.source.to_string()));
                }
                Err(err) => {
                    tracing::debug!(error = %err, artist, title, "genre metadata lookup failed");
                }
            }
        }

        if let Some((meta_mbid, meta_tags, meta_source)) = provider_meta {
            let normalized = verified_genre_labels(&meta_tags);
            if !normalized.is_empty() {
                // Never trade an exact microgenre for a broad category. A
                // provider may only return "Electronic" for a track we already
                // know is Breakcore; keeping the specific genre is strictly
                // more useful for contextual ranking.
                let downgrade = has_microgenre(&genres) && !has_microgenre(&normalized);
                if !downgrade {
                    genres = normalized;
                    source = meta_source;
                    confidence = Some(0.8);
                }
            }
            if resolved_mbid.is_none() {
                resolved_mbid = meta_mbid;
            }
            merge_raw_tags(&mut tags, &meta_tags);
        }

        if genres.is_empty() {
            return (ResolvedGenre::unknown(tags), lookup_succeeded);
        }

        (
            ResolvedGenre {
                genres,
                tags,
                source,
                confidence,
                recording_mbid: resolved_mbid,
            },
            lookup_succeeded,
        )
    }

    fn fallback(
        &self,
        existing_genres: &[String],
        existing_tags: &[String],
        existing_source: Option<&str>,
        recording_mbid: Option<&str>,
    ) -> ResolvedGenre {
        let genres = verified_genre_labels(existing_genres);
        let mut tags = existing_tags.to_vec();
        merge_raw_tags(&mut tags, existing_genres);
        if genres.is_empty() {
            return ResolvedGenre::unknown(tags);
        }
        ResolvedGenre {
            genres,
            tags,
            source: existing_source.unwrap_or("unknown").to_string(),
            confidence: None,
            recording_mbid: recording_mbid.map(str::to_string),
        }
    }

    fn get_cached(&self, key: &str) -> Option<ResolvedGenre> {
        let now = now_epoch();
        let row = self
            .db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT genres_json, tags_json, source, confidence, recording_mbid, expires_at
                     FROM genre_cache WHERE cache_key = ?1",
                )?;
                let mut rows = stmt.query([key])?;
                if let Some(row) = rows.next()? {
                    let genres_json: String = row.get(0)?;
                    let tags_json: String = row.get(1)?;
                    let source: String = row.get(2)?;
                    let confidence: Option<f64> = row.get(3)?;
                    let recording_mbid: Option<String> = row.get(4)?;
                    let expires_at: i64 = row.get(5)?;
                    Ok(Some((
                        genres_json,
                        tags_json,
                        source,
                        confidence,
                        recording_mbid,
                        expires_at,
                    )))
                } else {
                    Ok(None)
                }
            })
            .ok()
            .flatten()?;
        if row.5 <= now {
            return None;
        }
        let raw_genres: Vec<String> = serde_json::from_str(&row.0).unwrap_or_default();
        let genres = verified_genre_labels(&raw_genres);
        let mut tags: Vec<String> = serde_json::from_str(&row.1).unwrap_or_default();
        if raw_genres.iter().any(|tag| classify_genre(tag).is_none()) {
            merge_raw_tags(&mut tags, &raw_genres);
        }
        if genres.is_empty() {
            return Some(ResolvedGenre {
                recording_mbid: row.4,
                ..ResolvedGenre::unknown(tags)
            });
        }
        Some(ResolvedGenre {
            genres,
            tags,
            source: row.2,
            confidence: row.3,
            recording_mbid: row.4,
        })
    }

    fn put_cached(&self, key: &str, artist: &str, title: &str, resolved: &ResolvedGenre) {
        let now = now_epoch();
        let ttl = if resolved.genres.is_empty() {
            NEGATIVE_TTL_SECS
        } else {
            POSITIVE_TTL_SECS
        };
        let expires_at = now + ttl;
        let genres_json = serde_json::to_string(&resolved.genres).unwrap_or_else(|_| "[]".into());
        let tags_json = serde_json::to_string(&resolved.tags).unwrap_or_else(|_| "[]".into());
        let _ = self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO genre_cache
                    (cache_key, artist, title, genres_json, tags_json, source, confidence,
                     recording_mbid, fetched_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(cache_key) DO UPDATE SET
                    artist = excluded.artist,
                    title = excluded.title,
                    genres_json = excluded.genres_json,
                    tags_json = excluded.tags_json,
                    source = excluded.source,
                    confidence = excluded.confidence,
                    recording_mbid = excluded.recording_mbid,
                    fetched_at = excluded.fetched_at,
                    expires_at = excluded.expires_at",
                rusqlite::params![
                    key,
                    artist,
                    title,
                    genres_json,
                    tags_json,
                    resolved.source,
                    resolved.confidence,
                    resolved.recording_mbid,
                    now,
                    expires_at,
                ],
            )?;
            Ok(())
        });
    }
}

fn cache_key(
    provider: &str,
    artist: &str,
    title: &str,
    duration_ms: Option<u64>,
    recording_mbid: Option<&str>,
) -> String {
    let normalized_artist = crate::recommendations::types::normalize_artist(artist);
    let normalized_title = crate::recommendations::types::normalize_title(title);
    format!(
        "{CACHE_VERSION}:{}",
        serde_json::json!([
            provider,
            normalized_artist,
            normalized_title,
            duration_ms,
            recording_mbid
        ])
    )
}

fn duration_is_verified(expected: Option<u64>, actual: Option<u64>) -> bool {
    match (
        expected.filter(|&duration| duration > 0),
        actual.filter(|&duration| duration > 0),
    ) {
        (Some(_), None) => false,
        (expected, actual) => {
            crate::recommendations::matching::durations_compatible(expected, actual)
        }
    }
}

struct InflightGuard {
    inflight: InflightMap,
    key: String,
    lock: Arc<AsyncMutex<()>>,
}

impl InflightGuard {
    fn acquire(inflight: &InflightMap, key: &str) -> Option<Self> {
        let mut guard = inflight.lock().ok()?;
        let lock = guard
            .entry(key.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone();
        Some(Self {
            inflight: Arc::clone(inflight),
            key: key.to_string(),
            lock,
        })
    }
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.inflight.lock() {
            if let Some(current) = guard.get(&self.key) {
                if Arc::ptr_eq(current, &self.lock) && Arc::strong_count(&self.lock) <= 2 {
                    guard.remove(&self.key);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ListenBrainzConfig;
    use crate::http_pool::HttpPool;
    use crate::recommendations::cache::ResponseCache;
    use crate::recommendations::listenbrainz::ListenBrainzClient;
    use crate::recommendations::types::{ProviderGenreMeta, ProviderRecordingMeta};
    use async_trait::async_trait;
    use std::sync::atomic::AtomicBool;

    struct StubProvider {
        meta: Option<ProviderGenreMeta>,
        fail: bool,
    }

    #[async_trait]
    impl RecommendationProvider for StubProvider {
        fn name(&self) -> &'static str {
            "stub"
        }
        fn has_optional_auth(&self) -> bool {
            true
        }
        async fn tag_radio_recordings(
            &self,
            _t: &[String],
            _pb: u8,
            _pe: u8,
            _c: usize,
            _x: &Arc<AtomicBool>,
        ) -> Result<Vec<crate::recommendations::types::ProviderTagRecording>, crate::error::AppError>
        {
            Ok(Vec::new())
        }
        async fn artist_radio_recordings(
            &self,
            _a: &str,
            _m: crate::recommendations::types::LbRadioMode,
            _msa: usize,
            _mrpa: usize,
            _pb: u8,
            _pe: u8,
            _x: &Arc<AtomicBool>,
        ) -> Result<
            Vec<crate::recommendations::types::ProviderArtistRadioItem>,
            crate::error::AppError,
        > {
            Ok(Vec::new())
        }
        async fn similar_artists(
            &self,
            _a: &str,
            _l: usize,
            _x: &Arc<AtomicBool>,
        ) -> Result<Vec<crate::recommendations::types::ProviderArtistSim>, crate::error::AppError>
        {
            Ok(Vec::new())
        }
        async fn similar_recordings(
            &self,
            _r: &str,
            _l: usize,
            _x: &Arc<AtomicBool>,
        ) -> Result<Vec<crate::recommendations::types::ProviderRecordingSim>, crate::error::AppError>
        {
            Ok(Vec::new())
        }
        async fn similar_tags(
            &self,
            _t: &str,
            _l: usize,
            _x: &Arc<AtomicBool>,
        ) -> Result<Vec<crate::recommendations::types::ProviderTagSim>, crate::error::AppError>
        {
            Ok(Vec::new())
        }
        async fn recording_metadata_batch(
            &self,
            _r: &[String],
            _x: &Arc<AtomicBool>,
        ) -> Result<Vec<ProviderRecordingMeta>, crate::error::AppError> {
            if self.fail {
                return Err(crate::error::AppError::Other("unavailable".into()));
            }
            Ok(self
                .meta
                .iter()
                .map(|m| ProviderRecordingMeta {
                    recording_mbid: m.recording_mbid.clone(),
                    artist_mbid: None,
                    artist: "C418".into(),
                    title: "Sweden".into(),
                    duration_ms: Some(192_000),
                    release_year: None,
                    tags: m.tags.clone(),
                    total_listen_count: None,
                    total_user_count: None,
                    catalog_rank: None,
                })
                .collect())
        }
        async fn recording_popularity_batch(
            &self,
            _r: &[String],
            _x: &Arc<AtomicBool>,
        ) -> Result<Vec<crate::recommendations::types::ProviderPopularity>, crate::error::AppError>
        {
            Ok(Vec::new())
        }
        async fn resolve_artist_mbid(
            &self,
            _a: &str,
            _x: &Arc<AtomicBool>,
        ) -> Result<Option<(String, String)>, crate::error::AppError> {
            Ok(None)
        }
        async fn resolve_recording_mbid(
            &self,
            _a: &str,
            _t: &str,
            _x: &Arc<AtomicBool>,
        ) -> Result<Option<ProviderRecordingMeta>, crate::error::AppError> {
            Ok(None)
        }
        async fn browse_artist_recordings(
            &self,
            _a: &str,
            _n: &str,
            _l: usize,
            _o: usize,
            _x: &Arc<AtomicBool>,
        ) -> Result<Vec<ProviderRecordingMeta>, crate::error::AppError> {
            Ok(Vec::new())
        }
        async fn explore_lb_radio_prompt(
            &self,
            _p: &str,
            _m: crate::recommendations::types::LbRadioMode,
            _x: &Arc<AtomicBool>,
        ) -> Result<Vec<ProviderRecordingMeta>, crate::error::AppError> {
            Ok(Vec::new())
        }
        async fn genre_metadata(
            &self,
            _a: &str,
            _t: &str,
            _duration_ms: Option<u64>,
            _x: &Arc<AtomicBool>,
        ) -> Result<Option<ProviderGenreMeta>, crate::error::AppError> {
            if self.fail {
                return Err(crate::error::AppError::MusicBrainz {
                    code: 503,
                    message: "HTTP 503".to_string(),
                });
            }
            Ok(self.meta.clone())
        }
    }

    fn meta(tags: &[&str]) -> ProviderGenreMeta {
        ProviderGenreMeta {
            recording_mbid: Some("mbid-1".to_string()),
            duration_ms: Some(192_000),
            tags: tags.iter().map(|s| s.to_string()).collect(),
            source: "musicbrainz",
        }
    }

    #[test]
    fn enriches_and_caches_genres() {
        let pool = HttpPool::new().unwrap();
        pool.runtime().block_on(async {
            let db = Database::open_in_memory().unwrap();
            let enricher = GenreEnricher::new(db.clone());
            let provider = StubProvider {
                meta: Some(meta(&["ambient", "chill vibes", "IDM"])),
                fail: false,
            };
            let cancel = Arc::new(AtomicBool::new(false));

            let r = enricher
                .resolve(
                    &provider,
                    "C418",
                    "Sweden",
                    Some(192_000),
                    None,
                    &[],
                    &[],
                    Some("mbid-1"),
                    &cancel,
                )
                .await;
            assert_eq!(r.genres, vec!["Ambient".to_string(), "IDM".to_string()]);
            assert_eq!(r.source, "stub");

            // Second call is served from cache (provider would still return same).
            let r2 = enricher
                .resolve(
                    &provider,
                    "C418",
                    "Sweden",
                    Some(192_000),
                    None,
                    &[],
                    &[],
                    Some("mbid-1"),
                    &cancel,
                )
                .await;
            assert_eq!(r2.genres, r.genres);
            assert!(enricher.inflight.lock().unwrap().is_empty());
        });
    }

    #[test]
    fn resolves_and_caches_genres_without_an_input_mbid() {
        let pool = HttpPool::new().unwrap();
        pool.runtime().block_on(async {
            let db = Database::open_in_memory().unwrap();
            let enricher = GenreEnricher::new(db);
            let provider = StubProvider {
                meta: Some(meta(&[
                    "breakcore",
                    "Obscure Microgenre",
                    "late bus commute",
                ])),
                fail: false,
            };
            let cancel = Arc::new(AtomicBool::new(false));

            let resolved = enricher
                .resolve(
                    &provider,
                    "C418",
                    "Sweden",
                    Some(192_000),
                    None,
                    &[],
                    &["uploader note".into()],
                    None,
                    &cancel,
                )
                .await;

            assert_eq!(resolved.genres, vec!["Breakcore"]);
            assert_eq!(resolved.recording_mbid.as_deref(), Some("mbid-1"));
            let cached = enricher
                .cached(provider.name(), "C418", "Sweden", Some(192_000), None)
                .unwrap();
            assert_eq!(cached.genres, vec!["Breakcore"]);
            assert_eq!(
                cached.tags,
                [
                    "uploader note",
                    "breakcore",
                    "Obscure Microgenre",
                    "late bus commute"
                ]
            );
        });
    }

    #[test]
    fn no_mbid_uses_genre_lookup_but_different_mbid_does_not_reuse_tags() {
        let pool = HttpPool::new().unwrap();
        pool.runtime().block_on(async {
            let enricher = GenreEnricher::new(Database::open_in_memory().unwrap());
            let provider = StubProvider {
                meta: Some(meta(&["ambient"])),
                fail: false,
            };
            let cancel = Arc::new(AtomicBool::new(false));
            let matched = enricher
                .resolve(
                    &provider,
                    "C418",
                    "Sweden",
                    Some(192_000),
                    None,
                    &[],
                    &[],
                    Some("mbid-1"),
                    &cancel,
                )
                .await;
            assert!(!matched.genres.is_empty());
            let other = enricher
                .resolve(
                    &provider,
                    "C418",
                    "Sweden",
                    Some(192_000),
                    None,
                    &[],
                    &[],
                    Some("mbid-2"),
                    &cancel,
                )
                .await;
            assert!(other.genres.is_empty());
            let unknown = enricher
                .resolve(
                    &provider,
                    "C418",
                    "Sweden",
                    Some(192_000),
                    None,
                    &[],
                    &[],
                    None,
                    &cancel,
                )
                .await;
            assert_eq!(unknown.genres, vec!["Ambient"]);
            assert_eq!(unknown.recording_mbid.as_deref(), Some("mbid-1"));
        });
    }

    #[test]
    fn duration_mismatch_rejects_mbid_tags_and_isolates_cache() {
        let pool = HttpPool::new().unwrap();
        pool.runtime().block_on(async {
            let enricher = GenreEnricher::new(Database::open_in_memory().unwrap());
            let provider = StubProvider {
                meta: Some(meta(&["ambient"])),
                fail: false,
            };
            let cancel = Arc::new(AtomicBool::new(false));
            let resolve = |duration| {
                enricher.resolve(
                    &provider,
                    "C418",
                    "Sweden",
                    Some(duration),
                    None,
                    &[],
                    &[],
                    Some("mbid-1"),
                    &cancel,
                )
            };
            assert_eq!(resolve(192_000).await.genres, vec!["Ambient"]);
            let mismatch = resolve(109_000).await;
            assert!(mismatch.genres.is_empty());
            assert!(mismatch.tags.is_empty());
            assert!(mismatch.recording_mbid.is_none());
            assert_eq!(resolve(192_000).await.genres, vec!["Ambient"]);
        });
    }

    #[test]
    fn no_mbid_preserves_source_and_does_not_cache() {
        let pool = HttpPool::new().unwrap();
        pool.runtime().block_on(async {
            let db = Database::open_in_memory().unwrap();
            let enricher = GenreEnricher::new(db.clone());
            let provider = StubProvider {
                meta: None,
                fail: true,
            };
            let cancel = Arc::new(AtomicBool::new(false));

            let r = enricher
                .resolve(
                    &provider,
                    "Unknown",
                    "Track",
                    None,
                    None,
                    &[],
                    &[],
                    None,
                    &cancel,
                )
                .await;
            assert!(r.genres.is_empty());
            assert_eq!(r.source, "unknown");
            assert!(enricher.inflight.lock().unwrap().is_empty());
            let genres = vec!["rock".to_string()];
            let source = enricher
                .resolve(
                    &provider,
                    "Artist",
                    "Track",
                    None,
                    Some("yandex"),
                    &genres,
                    &[],
                    None,
                    &cancel,
                )
                .await;
            assert_eq!(source.source, "yandex");
            assert_eq!(source.genres, vec!["Rock"]);
            let unknown_source = enricher
                .resolve(
                    &provider,
                    "Artist",
                    "Track",
                    None,
                    None,
                    &genres,
                    &[],
                    None,
                    &cancel,
                )
                .await;
            assert_eq!(unknown_source.source, "unknown");
            let failed = enricher
                .resolve(
                    &provider,
                    "Artist",
                    "Track",
                    None,
                    Some("yandex"),
                    &genres,
                    &[],
                    Some("mbid-1"),
                    &cancel,
                )
                .await;
            assert_eq!(failed.source, "yandex");
            let count: i64 = db
                .with_conn(|conn| {
                    Ok(conn.query_row("SELECT COUNT(*) FROM genre_cache", [], |row| row.get(0))?)
                })
                .unwrap();
            assert_eq!(count, 0);
        });
    }

    #[test]
    fn transient_error_is_not_cached_negative() {
        let pool = HttpPool::new().unwrap();
        pool.runtime().block_on(async {
            let db = Database::open_in_memory().unwrap();
            let enricher = GenreEnricher::new(db.clone());
            let provider = StubProvider {
                meta: None,
                fail: true,
            };
            let cancel = Arc::new(AtomicBool::new(false));

            let r = enricher
                .resolve(
                    &provider,
                    "Dora",
                    "Doradura",
                    None,
                    None,
                    &[],
                    &[],
                    Some("mbid-1"),
                    &cancel,
                )
                .await;
            assert!(r.genres.is_empty());
            let key = format!(
                "genre-v4:{}",
                serde_json::json!([
                    "Dora",
                    "Doradura",
                    None::<u64>,
                    None::<String>,
                    Some("mbid-1"),
                    Vec::<String>::new(),
                    Vec::<String>::new()
                ])
            );
            assert!(enricher.get_cached(&key).is_none());
        });
    }

    fn candidate_track(
        genres: &[&str],
        source: Option<&str>,
        level: Option<GenreSourceLevel>,
        confidence: Option<f64>,
    ) -> TrackIdentity {
        let mut track = crate::recommendations::evaluation::fixtures::offline_catalog_tracks()
            .into_iter()
            .next()
            .expect("fixture track");
        track.genres = genres.iter().map(|genre| genre.to_string()).collect();
        track.genre_source = source.map(str::to_string);
        track.genre_source_level = level;
        track.genre_confidence = confidence;
        track
    }

    #[test]
    fn broad_electronic_candidate_needs_enrichment() {
        let track = candidate_track(
            &["Electronic"],
            Some("musicbrainz"),
            Some(GenreSourceLevel::Track),
            Some(1.0),
        );
        assert!(needs_enrichment(&track));
    }

    #[test]
    fn reliable_breakcore_candidate_does_not_need_enrichment() {
        let track = candidate_track(
            &["Breakcore"],
            Some("musicbrainz"),
            Some(GenreSourceLevel::Track),
            Some(1.0),
        );
        assert!(!needs_enrichment(&track));
    }

    #[test]
    fn weak_source_microgenre_still_needs_enrichment() {
        let track = candidate_track(
            &["Breakcore"],
            Some("musicbrainz_artist"),
            Some(GenreSourceLevel::Artist),
            Some(0.9),
        );
        assert!(needs_enrichment(&track));
    }

    #[test]
    fn missing_genres_need_enrichment() {
        assert!(needs_enrichment(&candidate_track(&[], None, None, None)));
    }

    #[test]
    fn broad_provider_genres_do_not_replace_existing_microgenre() {
        let pool = HttpPool::new().unwrap();
        pool.runtime().block_on(async {
            let enricher = GenreEnricher::new(Database::open_in_memory().unwrap());
            let provider = StubProvider {
                meta: Some(meta(&["electronic"])),
                fail: false,
            };
            let cancel = Arc::new(AtomicBool::new(false));
            let resolved = enricher
                .resolve(
                    &provider,
                    "C418",
                    "Sweden",
                    Some(192_000),
                    Some("soundcloud"),
                    &["Breakcore".to_string()],
                    &[],
                    Some("mbid-1"),
                    &cancel,
                )
                .await;
            assert_eq!(resolved.genres, vec!["Breakcore".to_string()]);
            assert_eq!(resolved.source, "soundcloud");
        });
    }

    #[test]
    fn real_client_constructs() {
        let db = Database::open_in_memory().unwrap();
        let cache = ResponseCache::new(db, 3600);
        let pool = HttpPool::new().unwrap();
        let client = ListenBrainzClient::new(&pool, ListenBrainzConfig::default(), None, cache);
        assert!(!client.has_token());
    }
}
