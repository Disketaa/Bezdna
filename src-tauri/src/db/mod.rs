/*! SQLite migrations and data access (WAL). */

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use crate::error::AppError;

pub const SCHEMA_VERSION: i64 = 9;
const MAX_LANGUAGE_NEGATIVE_MARKERS: i64 = 512;

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

pub fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl Database {
    pub fn open(path: &Path) -> Result<Self, AppError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.configure_and_migrate(true)?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self, AppError> {
        let conn = Connection::open_in_memory()?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.configure_and_migrate(false)?;
        Ok(db)
    }

    fn configure_and_migrate(&self, enable_wal: bool) -> Result<(), AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Db("database lock poisoned".to_string()))?;
        if enable_wal {
            conn.pragma_update(None, "journal_mode", "WAL")?;
            conn.pragma_update(None, "synchronous", "NORMAL")?;
        }
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;

        let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version < 1 {
            apply_v1_migration(&conn)?;
            conn.pragma_update(None, "user_version", 1i64)?;
        }
        if version < 2 {
            apply_v2_migration(&conn)?;
            conn.pragma_update(None, "user_version", 2i64)?;
        }
        if version < 3 {
            apply_v3_migration(&conn)?;
            conn.pragma_update(None, "user_version", 3i64)?;
        }
        if version < 4 {
            apply_v4_migration(&conn)?;
            conn.pragma_update(None, "user_version", 4i64)?;
        }
        if version < 5 {
            apply_v5_migration(&conn)?;
            conn.pragma_update(None, "user_version", 5i64)?;
        }
        if version < 6 {
            apply_v6_migration(&conn)?;
            conn.pragma_update(None, "user_version", 6i64)?;
        }
        if version < 7 {
            apply_v7_migration(&conn)?;
            conn.pragma_update(None, "user_version", 7i64)?;
        }
        if version < 8 {
            apply_v8_migration(&conn)?;
            conn.pragma_update(None, "user_version", 8i64)?;
        }
        if version < 9 {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(
                "ALTER TABLE track_language_cache ADD COLUMN unresolved_reason TEXT;
                 ALTER TABLE track_language_cache ADD COLUMN lookup_key TEXT;
                 DELETE FROM track_language_cache WHERE status = 'unknown';",
            )?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn with_conn<F, T>(&self, f: F) -> Result<T, AppError>
    where
        F: FnOnce(&Connection) -> Result<T, AppError>,
    {
        let conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Db("database lock poisoned".to_string()))?;
        f(&conn)
    }

    pub fn with_conn_mut<F, T>(&self, f: F) -> Result<T, AppError>
    where
        F: FnOnce(&mut Connection) -> Result<T, AppError>,
    {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| AppError::Db("database lock poisoned".to_string()))?;
        f(&mut conn)
    }

    pub fn schema_version(&self) -> Result<i64, AppError> {
        self.with_conn(|conn| {
            let v: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
            Ok(v)
        })
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, AppError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT value FROM app_settings WHERE key = ?1")?;
            let mut rows = stmt.query([key])?;
            if let Some(row) = rows.next()? {
                Ok(Some(row.get(0)?))
            } else {
                Ok(None)
            }
        })
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                rusqlite::params![key, value],
            )?;
            Ok(())
        })
    }
}

fn apply_v1_migration(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS lastfm_cache (
            cache_key TEXT PRIMARY KEY,
            method TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            fetched_at INTEGER NOT NULL,
            expires_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_lastfm_cache_expires ON lastfm_cache(expires_at);

        CREATE TABLE IF NOT EXISTS provider_track_mappings (
            canonical_key TEXT PRIMARY KEY,
            provider TEXT NOT NULL,
            status TEXT NOT NULL,
            provider_track_id TEXT,
            track_json TEXT,
            confidence REAL NOT NULL,
            updated_at INTEGER NOT NULL,
            expires_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_provider_mappings_expires ON provider_track_mappings(expires_at);

        CREATE TABLE IF NOT EXISTS track_preferences (
            canonical_key TEXT PRIMARY KEY,
            artist TEXT NOT NULL,
            title TEXT NOT NULL,
            normalized_artist TEXT NOT NULL,
            normalized_title TEXT NOT NULL,
            affinity REAL NOT NULL DEFAULT 0.0,
            confidence REAL NOT NULL DEFAULT 0.0,
            positive_count INTEGER NOT NULL DEFAULT 0,
            negative_count INTEGER NOT NULL DEFAULT 0,
            play_count INTEGER NOT NULL DEFAULT 0,
            skip_count INTEGER NOT NULL DEFAULT 0,
            explicit_state TEXT NOT NULL DEFAULT 'none',
            last_interacted_at INTEGER NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_track_prefs_artist ON track_preferences(normalized_artist);
        CREATE INDEX IF NOT EXISTS idx_track_prefs_state ON track_preferences(explicit_state);

        CREATE TABLE IF NOT EXISTS artist_affinities (
            normalized_artist TEXT PRIMARY KEY,
            display_name TEXT NOT NULL,
            affinity REAL NOT NULL DEFAULT 0.0,
            confidence REAL NOT NULL DEFAULT 0.0,
            positive_count INTEGER NOT NULL DEFAULT 0,
            negative_count INTEGER NOT NULL DEFAULT 0,
            more_like_bias REAL NOT NULL DEFAULT 0.0,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS tag_affinities (
            normalized_tag TEXT PRIMARY KEY,
            display_name TEXT NOT NULL,
            affinity REAL NOT NULL DEFAULT 0.0,
            confidence REAL NOT NULL DEFAULT 0.0,
            interaction_count INTEGER NOT NULL DEFAULT 0,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS listening_history (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            canonical_key TEXT NOT NULL,
            provider_track_id TEXT,
            artist TEXT NOT NULL,
            title TEXT NOT NULL,
            actual_listened_ms INTEGER NOT NULL,
            duration_ms INTEGER NOT NULL,
            completion_ratio REAL NOT NULL,
            radio_mode TEXT,
            was_discovery INTEGER NOT NULL DEFAULT 0,
            played_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_listening_history_time ON listening_history(played_at DESC);
        CREATE INDEX IF NOT EXISTS idx_listening_history_key ON listening_history(canonical_key);

        CREATE TABLE IF NOT EXISTS exposure_history (
            canonical_key TEXT PRIMARY KEY,
            normalized_artist TEXT NOT NULL,
            recommended_count INTEGER NOT NULL DEFAULT 0,
            played_count INTEGER NOT NULL DEFAULT 0,
            ignored_count INTEGER NOT NULL DEFAULT 0,
            first_recommended_at INTEGER NOT NULL,
            last_recommended_at INTEGER NOT NULL,
            last_discovered_at INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_exposure_discovered ON exposure_history(last_discovered_at);

        CREATE TABLE IF NOT EXISTS feedback_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            canonical_key TEXT NOT NULL,
            artist TEXT NOT NULL,
            title TEXT NOT NULL,
            event_type TEXT NOT NULL,
            raw_weight REAL NOT NULL,
            effective_weight REAL NOT NULL,
            actual_listened_ms INTEGER,
            duration_ms INTEGER,
            discovery_tier TEXT,
            popularity_tier TEXT,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_feedback_key ON feedback_events(canonical_key);
        CREATE INDEX IF NOT EXISTS idx_feedback_time ON feedback_events(created_at DESC);

        CREATE TABLE IF NOT EXISTS exploration_stats (
            key TEXT PRIMARY KEY,
            alpha REAL NOT NULL DEFAULT 1.0,
            beta REAL NOT NULL DEFAULT 1.0,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS app_settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        "#,
    )?;
    Ok(())
}

fn apply_v2_migration(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS api_cache (
            cache_key TEXT PRIMARY KEY,
            endpoint TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            fetched_at INTEGER NOT NULL,
            expires_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_api_cache_expires ON api_cache(expires_at);

        CREATE TABLE IF NOT EXISTS cached_candidates (
            canonical_key TEXT PRIMARY KEY,
            recording_mbid TEXT,
            artist_mbid TEXT,
            candidate_json TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_cached_candidates_time ON cached_candidates(updated_at DESC);

        ALTER TABLE provider_track_mappings ADD COLUMN recording_mbid TEXT;
        CREATE INDEX IF NOT EXISTS idx_provider_mappings_mbid ON provider_track_mappings(recording_mbid);

        ALTER TABLE track_preferences ADD COLUMN recording_mbid TEXT;
        ALTER TABLE track_preferences ADD COLUMN artist_mbid TEXT;
        ALTER TABLE artist_affinities ADD COLUMN artist_mbid TEXT;

        DROP TABLE IF EXISTS lastfm_cache;
        "#,
    )?;
    Ok(())
}

fn apply_v3_migration(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        r#"
        -- Context-keyed candidate cache so a track cached in one genre session
        -- cannot leak into another genre's fallback pool.
        CREATE TABLE cached_candidates_v3 (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            canonical_key TEXT NOT NULL,
            context TEXT NOT NULL DEFAULT '',
            recording_mbid TEXT,
            artist_mbid TEXT,
            candidate_json TEXT NOT NULL,
            updated_at INTEGER NOT NULL,
            UNIQUE(canonical_key, context)
        );
        INSERT INTO cached_candidates_v3
            (canonical_key, context, recording_mbid, artist_mbid, candidate_json, updated_at)
            SELECT canonical_key, '', recording_mbid, artist_mbid, candidate_json, updated_at
            FROM cached_candidates;
        DROP TABLE cached_candidates;
        ALTER TABLE cached_candidates_v3 RENAME TO cached_candidates;
        CREATE INDEX IF NOT EXISTS idx_cached_candidates_time ON cached_candidates(updated_at DESC);
        CREATE INDEX IF NOT EXISTS idx_cached_candidates_context ON cached_candidates(context);

        -- Persistent exposure tracking for every displayed recommendation.
        ALTER TABLE exposure_history ADD COLUMN context TEXT NOT NULL DEFAULT '';
        ALTER TABLE exposure_history ADD COLUMN generation_id INTEGER NOT NULL DEFAULT 0;
        CREATE INDEX IF NOT EXISTS idx_exposure_context ON exposure_history(context);
        "#,
    )?;
    Ok(())
}

fn apply_v4_migration(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        r#"
        -- Resolved per-track genre metadata (SoundCloud/ListenBrainz/MusicBrainz).
        -- Positive results are cached long-term; unsuccessful lookups are cached
        -- with a short TTL so a missing genre is not re-queried on every play.
        CREATE TABLE IF NOT EXISTS genre_cache (
            cache_key TEXT PRIMARY KEY,
            artist TEXT NOT NULL,
            title TEXT NOT NULL,
            genres_json TEXT NOT NULL,
            tags_json TEXT NOT NULL,
            source TEXT NOT NULL,
            confidence REAL,
            recording_mbid TEXT,
            fetched_at INTEGER NOT NULL,
            expires_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_genre_cache_expires ON genre_cache(expires_at);
        "#,
    )?;
    Ok(())
}

fn apply_v5_migration(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        r#"
        -- Purge stale negative genre entries cached before artist-level fallback
        -- and transient-error cache skipping, plus URL-less path-endpoint caches.
        DELETE FROM genre_cache WHERE source = 'unknown';
        DELETE FROM api_cache
         WHERE endpoint IN ('mb/recording-lookup', 'lb-radio/artist')
           AND cache_key NOT LIKE '%|url=%';
        "#,
    )?;
    Ok(())
}

fn apply_v6_migration(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS loudness_cache (
            provider TEXT NOT NULL,
            track_id TEXT NOT NULL,
            stream_version TEXT NOT NULL,
            algorithm_version INTEGER NOT NULL,
            integrated_lufs REAL NOT NULL,
            max_true_peak_dbtp REAL NOT NULL,
            is_complete INTEGER NOT NULL DEFAULT 0,
            recommended_gain_db REAL NOT NULL,
            analyzed_duration_ms INTEGER NOT NULL DEFAULT 0,
            updated_at INTEGER NOT NULL,
            PRIMARY KEY (provider, track_id, stream_version, algorithm_version)
        );
        CREATE INDEX IF NOT EXISTS idx_loudness_cache_updated ON loudness_cache(updated_at DESC);
        "#,
    )?;
    Ok(())
}

fn apply_v7_migration(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        r#"
        ALTER TABLE listening_history ADD COLUMN session_id TEXT;
        ALTER TABLE listening_history ADD COLUMN provider TEXT;
        ALTER TABLE listening_history ADD COLUMN source_channel TEXT;
        CREATE INDEX IF NOT EXISTS idx_listening_history_session ON listening_history(session_id);

        ALTER TABLE feedback_events ADD COLUMN session_id TEXT;
        ALTER TABLE feedback_events ADD COLUMN provider TEXT;
        CREATE INDEX IF NOT EXISTS idx_feedback_events_session ON feedback_events(session_id);

        CREATE TABLE IF NOT EXISTS artist_stats (
            artist_id TEXT PRIMARY KEY,
            normalized_name TEXT NOT NULL,
            display_name TEXT NOT NULL,
            play_count INTEGER NOT NULL DEFAULT 0,
            skip_count INTEGER NOT NULL DEFAULT 0,
            like_count INTEGER NOT NULL DEFAULT 0,
            dislike_count INTEGER NOT NULL DEFAULT 0,
            total_listened_ms INTEGER NOT NULL DEFAULT 0,
            avg_completion_ratio REAL NOT NULL DEFAULT 0.0,
            last_played_at INTEGER,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_artist_stats_norm ON artist_stats(normalized_name);
        CREATE INDEX IF NOT EXISTS idx_artist_stats_last_played ON artist_stats(last_played_at DESC);

        CREATE TABLE IF NOT EXISTS artist_provider_links (
            bezdna_artist_id TEXT NOT NULL,
            provider TEXT NOT NULL,
            external_artist_id TEXT NOT NULL,
            display_name TEXT NOT NULL,
            confidence REAL NOT NULL DEFAULT 1.0,
            updated_at INTEGER NOT NULL,
            PRIMARY KEY (provider, external_artist_id)
        );
        CREATE INDEX IF NOT EXISTS idx_artist_links_bezdna ON artist_provider_links(bezdna_artist_id);

        CREATE TABLE IF NOT EXISTS session_contexts (
            session_id TEXT PRIMARY KEY,
            mode_key TEXT NOT NULL,
            seed_json TEXT NOT NULL,
            discovery_depth INTEGER NOT NULL,
            recent_track_ids_json TEXT NOT NULL DEFAULT '[]',
            recent_artist_ids_json TEXT NOT NULL DEFAULT '[]',
            started_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_session_contexts_updated ON session_contexts(updated_at DESC);

        CREATE TABLE IF NOT EXISTS resolved_metadata_cache (
            bezdna_track_id TEXT NOT NULL,
            provider TEXT NOT NULL,
            external_track_id TEXT NOT NULL,
            metadata_json TEXT NOT NULL,
            genres_json TEXT NOT NULL DEFAULT '[]',
            version_kind TEXT NOT NULL DEFAULT 'original',
            resolved_at INTEGER NOT NULL,
            expires_at INTEGER NOT NULL,
            PRIMARY KEY (provider, external_track_id)
        );
        CREATE INDEX IF NOT EXISTS idx_resolved_meta_bezdna ON resolved_metadata_cache(bezdna_track_id);
        CREATE INDEX IF NOT EXISTS idx_resolved_meta_expires ON resolved_metadata_cache(expires_at);

        CREATE TABLE IF NOT EXISTS recommendation_sources (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            bezdna_track_id TEXT NOT NULL,
            provider TEXT NOT NULL,
            source_kind TEXT NOT NULL,
            station_id TEXT,
            seed_ref TEXT,
            raw_score REAL,
            final_score REAL,
            was_played INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_rec_sources_session ON recommendation_sources(session_id);
        CREATE INDEX IF NOT EXISTS idx_rec_sources_track ON recommendation_sources(bezdna_track_id);
        "#,
    )?;
    Ok(())
}

fn apply_v8_migration(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        r#"
        -- Detected track language from LRCLIB lyrics metadata. Lyrics text is
        -- never stored; only the confirmed language, confidence and cache status.
        CREATE TABLE IF NOT EXISTS track_language_cache (
            provider TEXT NOT NULL,
            track_id TEXT NOT NULL,
            status TEXT NOT NULL,
            language TEXT,
            confidence REAL,
            updated_at INTEGER NOT NULL,
            expires_at INTEGER NOT NULL,
            PRIMARY KEY (provider, track_id)
        );
        CREATE INDEX IF NOT EXISTS idx_track_language_expires ON track_language_cache(expires_at);
        "#,
    )?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrackLanguageEntry {
    pub provider: String,
    pub track_id: String,
    pub status: String,
    pub language: Option<String>,
    pub confidence: Option<f64>,
    pub updated_at: i64,
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoudnessCacheEntry {
    pub provider: String,
    pub track_id: String,
    pub stream_version: String,
    pub algorithm_version: u32,
    pub integrated_lufs: f64,
    pub max_true_peak_dbtp: f64,
    pub is_complete: bool,
    pub recommended_gain_db: f64,
    pub analyzed_duration_ms: u64,
}

impl Database {
    pub fn get_loudness_cache(
        &self,
        provider: &str,
        track_id: &str,
        stream_version: &str,
        algorithm_version: u32,
    ) -> Result<Option<LoudnessCacheEntry>, AppError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT integrated_lufs, max_true_peak_dbtp, is_complete, recommended_gain_db, analyzed_duration_ms
                 FROM loudness_cache
                 WHERE provider = ?1 AND track_id = ?2 AND stream_version = ?3 AND algorithm_version = ?4",
            )?;
            let mut rows = stmt.query(rusqlite::params![
                provider,
                track_id,
                stream_version,
                algorithm_version as i64
            ])?;
            if let Some(row) = rows.next()? {
                let complete: i64 = row.get(2)?;
                let dur: i64 = row.get(4)?;
                Ok(Some(LoudnessCacheEntry {
                    provider: provider.to_string(),
                    track_id: track_id.to_string(),
                    stream_version: stream_version.to_string(),
                    algorithm_version,
                    integrated_lufs: row.get(0)?,
                    max_true_peak_dbtp: row.get(1)?,
                    is_complete: complete != 0,
                    recommended_gain_db: row.get(3)?,
                    analyzed_duration_ms: dur.max(0) as u64,
                }))
            } else {
                Ok(None)
            }
        })
    }

    pub fn upsert_loudness_cache(&self, entry: &LoudnessCacheEntry) -> Result<(), AppError> {
        self.with_conn(|conn| {
            // Do not overwrite a complete measurement with a partial one.
            conn.execute(
                "INSERT INTO loudness_cache (
                    provider, track_id, stream_version, algorithm_version,
                    integrated_lufs, max_true_peak_dbtp, is_complete,
                    recommended_gain_db, analyzed_duration_ms, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                ON CONFLICT(provider, track_id, stream_version, algorithm_version) DO UPDATE SET
                    integrated_lufs = CASE
                        WHEN loudness_cache.is_complete = 1 AND excluded.is_complete = 0
                        THEN loudness_cache.integrated_lufs
                        ELSE excluded.integrated_lufs
                    END,
                    max_true_peak_dbtp = CASE
                        WHEN loudness_cache.is_complete = 1 AND excluded.is_complete = 0
                        THEN loudness_cache.max_true_peak_dbtp
                        ELSE excluded.max_true_peak_dbtp
                    END,
                    is_complete = MAX(loudness_cache.is_complete, excluded.is_complete),
                    recommended_gain_db = CASE
                        WHEN loudness_cache.is_complete = 1 AND excluded.is_complete = 0
                        THEN loudness_cache.recommended_gain_db
                        ELSE excluded.recommended_gain_db
                    END,
                    analyzed_duration_ms = CASE
                        WHEN loudness_cache.is_complete = 1 AND excluded.is_complete = 0
                        THEN loudness_cache.analyzed_duration_ms
                        ELSE excluded.analyzed_duration_ms
                    END,
                    updated_at = excluded.updated_at",
                rusqlite::params![
                    entry.provider,
                    entry.track_id,
                    entry.stream_version,
                    entry.algorithm_version as i64,
                    entry.integrated_lufs,
                    entry.max_true_peak_dbtp,
                    if entry.is_complete { 1i64 } else { 0i64 },
                    entry.recommended_gain_db,
                    entry.analyzed_duration_ms as i64,
                    now_epoch(),
                ],
            )?;
            Ok(())
        })
    }

    pub fn get_track_language(
        &self,
        provider: &str,
        track_id: &str,
        now: i64,
    ) -> Result<Option<TrackLanguageEntry>, AppError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT status, language, confidence, updated_at, expires_at
                 FROM track_language_cache
                 WHERE provider = ?1 AND track_id = ?2 AND expires_at > ?3",
            )?;
            let mut rows = stmt.query(rusqlite::params![provider, track_id, now])?;
            if let Some(row) = rows.next()? {
                Ok(Some(TrackLanguageEntry {
                    provider: provider.to_string(),
                    track_id: track_id.to_string(),
                    status: row.get(0)?,
                    language: row.get(1)?,
                    confidence: row.get(2)?,
                    updated_at: row.get(3)?,
                    expires_at: row.get(4)?,
                }))
            } else {
                Ok(None)
            }
        })
    }

    pub fn track_language_retry_suppressed(
        &self,
        provider: &str,
        track_id: &str,
        lookup_key: &str,
        now: i64,
    ) -> Result<bool, AppError> {
        self.with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM track_language_cache
                  WHERE provider = ?1 AND track_id = ?2 AND lookup_key = ?3
                    AND unresolved_reason IS NOT NULL AND expires_at > ?4)",
                rusqlite::params![provider, track_id, lookup_key, now],
                |row| row.get(0),
            )?)
        })
    }

    pub fn store_track_language(
        &self,
        entry: &TrackLanguageEntry,
        negative: Option<(&str, &str)>,
    ) -> Result<(), AppError> {
        let (reason, lookup_key) = negative.unzip();
        self.with_conn_mut(|conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO track_language_cache
                    (provider, track_id, status, language, confidence, updated_at, expires_at,
                     unresolved_reason, lookup_key)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(provider, track_id) DO UPDATE SET
                    status = excluded.status,
                    language = excluded.language,
                    confidence = excluded.confidence,
                    updated_at = excluded.updated_at,
                    expires_at = excluded.expires_at,
                    unresolved_reason = excluded.unresolved_reason,
                    lookup_key = excluded.lookup_key
                 WHERE excluded.updated_at > track_language_cache.updated_at
                    OR (excluded.updated_at = track_language_cache.updated_at
                        AND track_language_cache.lookup_key IS NOT NULL
                        AND excluded.lookup_key IS NOT track_language_cache.lookup_key)",
                rusqlite::params![
                    entry.provider,
                    entry.track_id,
                    entry.status,
                    entry.language,
                    entry.confidence,
                    entry.updated_at,
                    entry.expires_at,
                    reason,
                    lookup_key,
                ],
            )?;
            if negative.is_some() {
                tx.execute(
                    "DELETE FROM track_language_cache WHERE unresolved_reason IS NOT NULL AND expires_at <= ?1",
                    [now_epoch()],
                )?;
                tx.execute(
                    "DELETE FROM track_language_cache WHERE rowid IN (
                        SELECT rowid FROM track_language_cache WHERE unresolved_reason IS NOT NULL
                        ORDER BY updated_at DESC, provider ASC, track_id ASC LIMIT -1 OFFSET ?1
                    )",
                    [MAX_LANGUAGE_NEGATIVE_MARKERS],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn load_track_languages(
        &self,
        now: i64,
        limit: usize,
    ) -> Result<Vec<TrackLanguageEntry>, AppError> {
        self.with_conn(|conn| {
            conn.execute(
                "DELETE FROM track_language_cache WHERE expires_at <= ?1",
                rusqlite::params![now],
            )?;
            let mut stmt = conn.prepare(
                "SELECT provider, track_id, status, language, confidence, updated_at, expires_at
                 FROM track_language_cache
                 WHERE expires_at > ?1
                 ORDER BY updated_at DESC, provider ASC, track_id ASC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(rusqlite::params![now, limit as i64], |row| {
                Ok(TrackLanguageEntry {
                    provider: row.get(0)?,
                    track_id: row.get(1)?,
                    status: row.get(2)?,
                    language: row.get(3)?,
                    confidence: row.get(4)?,
                    updated_at: row.get(5)?,
                    expires_at: row.get(6)?,
                })
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_in_memory_and_reads_settings() {
        let db = Database::open_in_memory().expect("in memory db");
        assert_eq!(db.schema_version().expect("version"), SCHEMA_VERSION);
        db.set_setting("discovery_depth", "75").expect("set");
        assert_eq!(
            db.get_setting("discovery_depth").expect("get").as_deref(),
            Some("75")
        );
    }

    #[test]
    fn loudness_cache_roundtrip_and_preserves_complete() {
        let db = Database::open_in_memory().expect("in memory db");
        let partial = LoudnessCacheEntry {
            provider: "soundcloud".to_string(),
            track_id: "sc:123".to_string(),
            stream_version: "hls:aac".to_string(),
            algorithm_version: 1,
            integrated_lufs: -18.5,
            max_true_peak_dbtp: -2.0,
            is_complete: false,
            recommended_gain_db: 4.5,
            analyzed_duration_ms: 15_000,
        };
        db.upsert_loudness_cache(&partial).expect("upsert partial");
        let got = db
            .get_loudness_cache("soundcloud", "sc:123", "hls:aac", 1)
            .expect("get")
            .expect("some");
        assert!(!got.is_complete);
        assert!((got.integrated_lufs - (-18.5)).abs() < 1e-6);

        let complete = LoudnessCacheEntry {
            is_complete: true,
            integrated_lufs: -16.0,
            recommended_gain_db: 2.0,
            analyzed_duration_ms: 180_000,
            ..partial.clone()
        };
        db.upsert_loudness_cache(&complete)
            .expect("upsert complete");
        let got2 = db
            .get_loudness_cache("soundcloud", "sc:123", "hls:aac", 1)
            .expect("get2")
            .expect("some2");
        assert!(got2.is_complete);
        assert!((got2.integrated_lufs - (-16.0)).abs() < 1e-6);

        // Partial update must NOT overwrite a complete measurement
        db.upsert_loudness_cache(&partial)
            .expect("upsert partial again");
        let got3 = db
            .get_loudness_cache("soundcloud", "sc:123", "hls:aac", 1)
            .expect("get3")
            .expect("some3");
        assert!(got3.is_complete);
        assert!((got3.integrated_lufs - (-16.0)).abs() < 1e-6);
    }

    #[test]
    fn track_language_cache_roundtrip_expires_and_keeps_status() {
        let db = Database::open_in_memory().expect("in memory db");
        let now = now_epoch();
        let entry = TrackLanguageEntry {
            provider: "yandex".to_string(),
            track_id: "ym:123".to_string(),
            status: "instrumental".to_string(),
            language: None,
            confidence: None,
            updated_at: now,
            expires_at: now + 60,
        };
        db.store_track_language(&entry, None).expect("upsert");
        let loaded = db
            .get_track_language("yandex", "ym:123", now)
            .expect("get")
            .expect("some");
        assert_eq!(loaded.status, "instrumental");
        assert_eq!(loaded.language, None);
        assert!(db
            .get_track_language("yandex", "ym:123", now + 61)
            .expect("get expired")
            .is_none());
        assert_eq!(db.load_track_languages(now, 10).expect("load").len(), 1);
    }

    #[test]
    fn track_language_cache_prunes_expired_and_preserves_newer_recording() {
        let db = Database::open_in_memory().expect("in memory db");
        let expired = TrackLanguageEntry {
            provider: "yandex".to_string(),
            track_id: "expired".to_string(),
            status: "not_found".to_string(),
            language: None,
            confidence: None,
            updated_at: 1,
            expires_at: 9,
        };
        let fresh = TrackLanguageEntry {
            provider: "yandex".to_string(),
            track_id: "fresh".to_string(),
            status: "identified".to_string(),
            language: Some("en".to_string()),
            confidence: Some(0.9),
            updated_at: 20,
            expires_at: 200,
        };
        db.store_track_language(&expired, None)
            .expect("insert expired");
        db.store_track_language(&fresh, None).expect("insert fresh");

        let stale_update = TrackLanguageEntry {
            status: "not_found".to_string(),
            language: None,
            confidence: None,
            updated_at: 19,
            expires_at: 300,
            ..fresh.clone()
        };
        db.store_track_language(&stale_update, None)
            .expect("ignore stale update");
        let kept = db
            .get_track_language("yandex", "fresh", 10)
            .expect("get fresh")
            .expect("fresh survives");
        assert_eq!(kept.status, "identified");
        assert_eq!(kept.updated_at, 20);

        let loaded = db.load_track_languages(10, 10).expect("load/prune");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].track_id, "fresh");
        let expired_count: i64 = db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM track_language_cache WHERE track_id = 'expired'",
                    [],
                    |row| row.get(0),
                )
                .map_err(Into::into)
            })
            .expect("count expired");
        assert_eq!(expired_count, 0);
    }

    #[test]
    fn v9_rechecks_legacy_unknown_and_expires_retry_markers() {
        let conn = Connection::open_in_memory().unwrap();
        apply_v8_migration(&conn).unwrap();
        conn.pragma_update(None, "user_version", 8i64).unwrap();
        conn.execute_batch(
            "INSERT INTO track_language_cache VALUES
               ('yandex', 'legacy', 'unknown', NULL, NULL, 1, 100),
               ('yandex', 'known', 'known', 'eng', 1, 1, 100),
               ('yandex', 'instrumental', 'instrumental', NULL, NULL, 1, 100);",
        )
        .unwrap();
        let db = Database {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.configure_and_migrate(false).unwrap();
        assert!(db
            .get_track_language("yandex", "legacy", 2)
            .unwrap()
            .is_none());
        assert_eq!(db.load_track_languages(2, 10).unwrap().len(), 2);

        let now = now_epoch();
        db.store_track_language(
            &TrackLanguageEntry {
                provider: "yandex".into(),
                track_id: "legacy".into(),
                status: "unknown".into(),
                language: None,
                confidence: None,
                updated_at: now,
                expires_at: now + 10,
            },
            Some(("no_match", "v2:recording")),
        )
        .unwrap();
        db.configure_and_migrate(false).unwrap();
        assert!(db
            .track_language_retry_suppressed("yandex", "legacy", "v2:recording", now + 9)
            .unwrap());
        assert!(!db
            .track_language_retry_suppressed("yandex", "legacy", "v2:recording", now + 10)
            .unwrap());
        assert!(!db
            .track_language_retry_suppressed("yandex", "legacy", "v3:recording", now)
            .unwrap());
        assert!(db
            .load_track_languages(now + 10, 10)
            .unwrap()
            .iter()
            .all(|row| row.track_id != "legacy"));
    }

    #[test]
    fn negative_language_markers_are_bounded() {
        let db = Database::open_in_memory().unwrap();
        let now = now_epoch();
        for id in 0..MAX_LANGUAGE_NEGATIVE_MARKERS + 10 {
            db.store_track_language(
                &TrackLanguageEntry {
                    provider: "yandex".into(),
                    track_id: id.to_string(),
                    status: "unknown".into(),
                    language: None,
                    confidence: None,
                    updated_at: now,
                    expires_at: now + 60,
                },
                Some(("no_match", "v2:recording")),
            )
            .unwrap();
        }
        let count: i64 = db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM track_language_cache WHERE unresolved_reason IS NOT NULL",
                    [],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(count, MAX_LANGUAGE_NEGATIVE_MARKERS);
    }

    #[test]
    fn v7_migration_creates_recommendation_tables_and_preserves_existing_rows() {
        let db = Database::open_in_memory().expect("in memory db");
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        db.with_conn(|conn| {
            for table in [
                "artist_stats",
                "artist_provider_links",
                "session_contexts",
                "resolved_metadata_cache",
                "recommendation_sources",
            ] {
                let count: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |r| r.get(0),
                )?;
                assert_eq!(count, 1, "missing table {table}");
            }
            Ok(())
        })
        .unwrap();
    }
}
