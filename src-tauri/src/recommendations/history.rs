use rusqlite::params;

use crate::db::Database;
use crate::error::AppError;

#[derive(Debug, Clone)]
pub struct ExposureSnapshot {
    pub recommended_count: u32,
    pub played_count: u32,
    pub ignored_count: u32,
    pub last_recommended_at: i64,
    pub last_discovered_at: Option<i64>,
}

#[derive(Clone)]
pub struct HistoryStore {
    db: Database,
}

impl HistoryStore {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub fn get_exposure(&self, canonical_key: &str) -> Result<Option<ExposureSnapshot>, AppError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT recommended_count, played_count, ignored_count, last_recommended_at, last_discovered_at
                 FROM exposure_history WHERE canonical_key = ?1",
            )?;
            let mut rows = stmt.query([canonical_key])?;
            if let Some(row) = rows.next()? {
                Ok(Some(ExposureSnapshot {
                    recommended_count: row.get::<_, i64>(0)?.max(0) as u32,
                    played_count: row.get::<_, i64>(1)?.max(0) as u32,
                    ignored_count: row.get::<_, i64>(2)?.max(0) as u32,
                    last_recommended_at: row.get(3)?,
                    last_discovered_at: row.get(4)?,
                }))
            } else {
                Ok(None)
            }
        })
    }

    pub fn record_exposure_batch(
        &self,
        items: &[(String, String)],
        mark_discovered: bool,
        now: i64,
    ) -> Result<(), AppError> {
        self.record_exposure_batch_ctx(items, mark_discovered, now, "", 0)
    }

    /// Records that candidates were displayed to the user. `context` is the
    /// active genre/mode label and `generation_id` the batch counter, so
    /// regeneration can reason about previously displayed (not just played)
    /// tracks.
    pub fn record_exposure_batch_ctx(
        &self,
        items: &[(String, String)],
        mark_discovered: bool,
        now: i64,
        context: &str,
        generation_id: u64,
    ) -> Result<(), AppError> {
        if items.is_empty() {
            return Ok(());
        }
        self.db.with_conn_mut(|conn| {
            let tx = conn.transaction()?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO exposure_history
                        (canonical_key, normalized_artist, recommended_count, played_count, ignored_count,
                         first_recommended_at, last_recommended_at, last_discovered_at, context, generation_id)
                     VALUES (?1, ?2, 1, 0, 1, ?3, ?3, ?4, ?5, ?6)
                     ON CONFLICT(canonical_key) DO UPDATE SET
                        recommended_count = recommended_count + 1,
                        ignored_count = ignored_count + 1,
                        last_recommended_at = excluded.last_recommended_at,
                        context = excluded.context,
                        generation_id = excluded.generation_id,
                        last_discovered_at = COALESCE(excluded.last_discovered_at, exposure_history.last_discovered_at)",
                )?;
                let disc_ts = if mark_discovered { Some(now) } else { None };
                for (key, norm_artist) in items {
                    stmt.execute(params![key, norm_artist, now, disc_ts, context, generation_id as i64])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Returns canonical keys recommended within the most recent `limit`
    /// generations for a given context, newest first. Used to exclude the
    /// previous generation's picks from the next one (cross-generation
    /// diversity).
    pub fn recent_generation_keys(
        &self,
        context: &str,
        limit: u32,
    ) -> Result<Vec<String>, AppError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT canonical_key FROM exposure_history
                 WHERE context = ?1 AND generation_id > 0
                 ORDER BY generation_id DESC, last_recommended_at DESC
                 LIMIT ?2",
            )?;
            let rows =
                stmt.query_map([context, &limit.to_string()], |row| row.get::<_, String>(0))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    /// Keys from the single most recent generation for a context (the batch
    /// that should be excluded from the next regeneration).
    pub fn previous_generation_keys(&self, context: &str) -> Result<Vec<String>, AppError> {
        self.db.with_conn(|conn| {
            let max_gen: Option<i64> = conn
                .query_row(
                    "SELECT MAX(generation_id) FROM exposure_history WHERE context = ?1",
                    [context],
                    |r| r.get(0),
                )
                .ok()
                .flatten();
            let Some(gen) = max_gen else {
                return Ok(Vec::new());
            };
            if gen <= 0 {
                return Ok(Vec::new());
            }
            let mut stmt = conn.prepare(
                "SELECT canonical_key FROM exposure_history
                 WHERE context = ?1 AND generation_id = ?2",
            )?;
            let rows =
                stmt.query_map([context, &gen.to_string()], |row| row.get::<_, String>(0))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    pub fn mark_exposure_played(
        &self,
        canonical_key: &str,
        was_discovery: bool,
        now: i64,
    ) -> Result<(), AppError> {
        let disc_ts = if was_discovery { Some(now) } else { None };
        self.db.with_conn(|conn| {
            conn.execute(
                "UPDATE exposure_history
                 SET played_count = played_count + 1,
                     ignored_count = MAX(0, ignored_count - 1),
                     last_discovered_at = COALESCE(?2, last_discovered_at)
                 WHERE canonical_key = ?1",
                params![canonical_key, disc_ts],
            )?;
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_listening_history(
        &self,
        canonical_key: &str,
        provider_track_id: Option<&str>,
        artist: &str,
        title: &str,
        actual_listened_ms: u64,
        duration_ms: u64,
        radio_mode: Option<&str>,
        was_discovery: bool,
        now: i64,
    ) -> Result<(), AppError> {
        let ratio = if duration_ms > 0 {
            (actual_listened_ms as f64 / duration_ms as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO listening_history
                    (canonical_key, provider_track_id, artist, title, actual_listened_ms,
                     duration_ms, completion_ratio, radio_mode, was_discovery, played_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    canonical_key,
                    provider_track_id,
                    artist,
                    title,
                    actual_listened_ms as i64,
                    duration_ms as i64,
                    ratio,
                    radio_mode,
                    if was_discovery { 1 } else { 0 },
                    now
                ],
            )?;
            Ok(())
        })
    }

    pub fn total_listening_events(&self) -> Result<usize, AppError> {
        self.db.with_conn(|conn| {
            let count: i64 =
                conn.query_row("SELECT COUNT(*) FROM listening_history", [], |r| r.get(0))?;
            Ok(count.max(0) as usize)
        })
    }
}
