//! SQLite migrations and data access (WAL).

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use crate::error::AppError;

pub const SCHEMA_VERSION: i64 = 5;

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
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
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
}
