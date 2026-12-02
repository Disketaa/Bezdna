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
use crate::genre::normalize_genres;
use crate::recommendations::types::RecommendationProvider;

const POSITIVE_TTL_SECS: i64 = 60 * 60 * 24 * 30; // 30 days
const NEGATIVE_TTL_SECS: i64 = 60 * 60 * 12; // 12 hours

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
        if recording_mbid.is_none_or(|id| id.trim().is_empty()) {
            return self.fallback(existing_genres, existing_tags, existing_source, None);
        }
        // Include source inputs and full version text; old name-only cache entries are unsafe.
        let key = format!(
            "genre-v4:{}",
            serde_json::json!([
                artist,
                title,
                duration_ms,
                existing_source,
                recording_mbid,
                existing_genres,
                existing_tags
            ])
        );

        if let Some(cached) = self.get_cached(&key) {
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

        if let Some(cached) = self.get_cached(&key) {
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
        let base_genres = normalize_genres(existing_genres.iter().cloned());
        let mut genres = base_genres;
        let mut source = if genres.is_empty() {
            crate::sources::Track::UNKNOWN_GENRE_SOURCE.to_string()
        } else {
            existing_source.unwrap_or("unknown").to_string()
        };
        let mut confidence = None;
        let mut resolved_mbid = recording_mbid.map(str::to_string);
        let mut tags = existing_tags.to_vec();
        let mut lookup_succeeded = false;

        let lookup = if let Some(mbid) = recording_mbid.filter(|id| !id.trim().is_empty()) {
            provider
                .recording_metadata_batch(&[mbid.to_string()], cancel)
                .await
        } else {
            Ok(Vec::new())
        };
        match lookup {
            Ok(rows) => {
                lookup_succeeded = true;
                if let Some(meta) = rows
                    .into_iter()
                    .find(|row| row.recording_mbid.as_deref() == recording_mbid)
                {
                    if !crate::recommendations::matching::durations_compatible(
                        duration_ms,
                        meta.duration_ms,
                    ) {
                        return (
                            self.fallback(existing_genres, existing_tags, existing_source, None),
                            true,
                        );
                    }
                    let normalized = normalize_genres(meta.tags.iter().cloned());
                    if !normalized.is_empty() {
                        // Recording-level metadata outranks uploader tags.
                        genres = normalized;
                        source = provider.name().to_string();
                        confidence = Some(0.8);
                    }
                    if resolved_mbid.is_none() {
                        resolved_mbid = meta.recording_mbid;
                    }
                    if tags.is_empty() {
                        tags = meta.tags;
                    }
                }
            }
            Err(err) => {
                tracing::debug!(error = %err, artist, title, "genre metadata lookup failed");
            }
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
        let genres = normalize_genres(existing_genres.iter().cloned());
        if genres.is_empty() {
            return ResolvedGenre::unknown(existing_tags.to_vec());
        }
        ResolvedGenre {
            genres,
            tags: existing_tags.to_vec(),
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
        let genres: Vec<String> = serde_json::from_str(&row.0).unwrap_or_default();
        let tags: Vec<String> = serde_json::from_str(&row.1).unwrap_or_default();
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
            false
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
    fn name_only_and_different_mbid_do_not_reuse_recording_tags() {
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
            assert!(unknown.genres.is_empty());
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

    #[test]
    fn real_client_constructs() {
        let db = Database::open_in_memory().unwrap();
        let cache = ResponseCache::new(db, 3600);
        let pool = HttpPool::new().unwrap();
        let client = ListenBrainzClient::new(&pool, ListenBrainzConfig::default(), None, cache);
        assert!(!client.has_token());
    }
}
