//! Storage repository for Recommendation Engine tables.
//!
//! Wraps `crate::db::Database` and provides typed access to:
//! - listening_history
//! - feedback_events
//! - artist_stats & artist_provider_links
//! - session_contexts
//! - resolved_metadata_cache
//! - recommendation_sources

use rusqlite::params;

use crate::db::{now_epoch, Database};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::models::{
    ArtistIdentity, CandidateOrigin, ListeningEvent, RecommendationContext, TrackIdentity,
    UserFeedback,
};

#[derive(Debug, Clone)]
pub struct ArtistStatsRecord {
    pub artist_id: String,
    pub normalized_name: String,
    pub display_name: String,
    pub play_count: u64,
    pub skip_count: u64,
    pub like_count: u64,
    pub dislike_count: u64,
    pub total_listened_ms: u64,
    pub avg_completion_ratio: f64,
    pub last_played_at: Option<i64>,
}

#[derive(Clone)]
pub struct RecommendationStorage {
    db: Database,
}

impl RecommendationStorage {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub fn record_listening_event(
        &self,
        event: &ListeningEvent,
    ) -> Result<(), RecommendationError> {
        let provider = event
            .track
            .external_refs
            .first()
            .map(|r| r.provider.as_str())
            .unwrap_or("unknown");
        let provider_track_id = event
            .track
            .external_refs
            .first()
            .map(|r| r.external_id.as_str());
        let source_channel = event
            .origin
            .as_ref()
            .map(|o| format!("{:?}", o.source_kind));

        self.db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO listening_history
                        (canonical_key, provider_track_id, artist, title, actual_listened_ms,
                         duration_ms, completion_ratio, radio_mode, was_discovery, played_at,
                         session_id, provider, source_channel)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?10, ?11, ?12)",
                    params![
                        event.track.canonical_key,
                        provider_track_id,
                        event.track.primary_artist_name(),
                        event.track.title,
                        event.actual_listened_ms as i64,
                        event.duration_ms as i64,
                        event.completion_ratio,
                        event.session_id.as_deref(),
                        event.played_at,
                        event.session_id.as_deref(),
                        provider,
                        source_channel,
                    ],
                )?;
                Ok(())
            })
            .map_err(|e| RecommendationError::Storage(e.to_string()))
    }

    pub fn record_user_feedback(&self, fb: &UserFeedback) -> Result<(), RecommendationError> {
        let provider = fb
            .track
            .external_refs
            .first()
            .map(|r| r.provider.as_str())
            .unwrap_or("unknown");

        self.db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO feedback_events
                        (canonical_key, artist, title, event_type, raw_weight, effective_weight,
                         actual_listened_ms, duration_ms, created_at, session_id, provider)
                     VALUES (?1, ?2, ?3, ?4, 0.0, 0.0, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        fb.track.canonical_key,
                        fb.track.primary_artist_name(),
                        fb.track.title,
                        fb.feedback_type.as_str(),
                        fb.actual_listened_ms.map(|v| v as i64),
                        fb.track.duration_ms.map(|v| v as i64),
                        fb.created_at,
                        fb.session_id.as_deref(),
                        provider,
                    ],
                )?;
                Ok(())
            })
            .map_err(|e| RecommendationError::Storage(e.to_string()))
    }

    pub fn upsert_artist_stats(
        &self,
        stats: &ArtistStatsRecord,
    ) -> Result<(), RecommendationError> {
        let now = now_epoch();
        self.db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO artist_stats
                        (artist_id, normalized_name, display_name, play_count, skip_count,
                         like_count, dislike_count, total_listened_ms, avg_completion_ratio,
                         last_played_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                     ON CONFLICT(artist_id) DO UPDATE SET
                        normalized_name = excluded.normalized_name,
                        display_name = excluded.display_name,
                        play_count = excluded.play_count,
                        skip_count = excluded.skip_count,
                        like_count = excluded.like_count,
                        dislike_count = excluded.dislike_count,
                        total_listened_ms = excluded.total_listened_ms,
                        avg_completion_ratio = excluded.avg_completion_ratio,
                        last_played_at = excluded.last_played_at,
                        updated_at = excluded.updated_at",
                    params![
                        stats.artist_id,
                        stats.normalized_name,
                        stats.display_name,
                        stats.play_count as i64,
                        stats.skip_count as i64,
                        stats.like_count as i64,
                        stats.dislike_count as i64,
                        stats.total_listened_ms as i64,
                        stats.avg_completion_ratio,
                        stats.last_played_at,
                        now,
                    ],
                )?;
                Ok(())
            })
            .map_err(|e| RecommendationError::Storage(e.to_string()))
    }

    pub fn link_artist_identity(
        &self,
        artist: &ArtistIdentity,
        confidence: f64,
    ) -> Result<(), RecommendationError> {
        let now = now_epoch();
        self.db
            .with_conn_mut(|conn| {
                let tx = conn.transaction()?;
                for ext in &artist.external_refs {
                    tx.execute(
                        "INSERT INTO artist_provider_links
                            (bezdna_artist_id, provider, external_artist_id, display_name, confidence, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                         ON CONFLICT(provider, external_artist_id) DO UPDATE SET
                            bezdna_artist_id = excluded.bezdna_artist_id,
                            display_name = excluded.display_name,
                            confidence = excluded.confidence,
                            updated_at = excluded.updated_at",
                        params![
                            artist.id.0,
                            ext.provider,
                            ext.external_id,
                            artist.name,
                            confidence,
                            now,
                        ],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .map_err(|e| RecommendationError::Storage(e.to_string()))
    }

    pub fn save_session_context(
        &self,
        ctx: &RecommendationContext,
    ) -> Result<(), RecommendationError> {
        let now = now_epoch();
        let seed_json = serde_json::to_string(&ctx.mode).unwrap_or_else(|_| "{}".into());
        let recent_tracks =
            serde_json::to_string(&ctx.recent_track_ids).unwrap_or_else(|_| "[]".into());
        let recent_artists =
            serde_json::to_string(&ctx.recent_artist_ids).unwrap_or_else(|_| "[]".into());
        self.db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO session_contexts
                        (session_id, mode_key, seed_json, discovery_depth,
                         recent_track_ids_json, recent_artist_ids_json, started_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
                     ON CONFLICT(session_id) DO UPDATE SET
                        mode_key = excluded.mode_key,
                        seed_json = excluded.seed_json,
                        discovery_depth = excluded.discovery_depth,
                        recent_track_ids_json = excluded.recent_track_ids_json,
                        recent_artist_ids_json = excluded.recent_artist_ids_json,
                        updated_at = excluded.updated_at",
                    params![
                        ctx.session_id,
                        ctx.mode.mode_key(),
                        seed_json,
                        ctx.discovery_depth as i64,
                        recent_tracks,
                        recent_artists,
                        now,
                    ],
                )?;
                Ok(())
            })
            .map_err(|e| RecommendationError::Storage(e.to_string()))
    }

    pub fn cache_resolved_metadata(
        &self,
        track: &TrackIdentity,
        ttl_secs: i64,
    ) -> Result<(), RecommendationError> {
        let Some(ext) = track.external_refs.first() else {
            return Ok(());
        };
        let now = now_epoch();
        let meta_json = serde_json::to_string(track)
            .map_err(|e| RecommendationError::Storage(e.to_string()))?;
        let genres_json = serde_json::to_string(&track.genres).unwrap_or_else(|_| "[]".into());
        self.db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO resolved_metadata_cache
                        (bezdna_track_id, provider, external_track_id, metadata_json,
                         genres_json, version_kind, resolved_at, expires_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(provider, external_track_id) DO UPDATE SET
                        bezdna_track_id = excluded.bezdna_track_id,
                        metadata_json = excluded.metadata_json,
                        genres_json = excluded.genres_json,
                        version_kind = excluded.version_kind,
                        resolved_at = excluded.resolved_at,
                        expires_at = excluded.expires_at",
                    params![
                        track.id.0,
                        ext.provider,
                        ext.external_id,
                        meta_json,
                        genres_json,
                        track.version_kind.as_str(),
                        now,
                        now + ttl_secs.max(60),
                    ],
                )?;
                Ok(())
            })
            .map_err(|e| RecommendationError::Storage(e.to_string()))
    }

    pub fn record_recommendation_source(
        &self,
        session_id: &str,
        track_id: &str,
        origin: &CandidateOrigin,
        final_score: Option<f64>,
    ) -> Result<(), RecommendationError> {
        let now = now_epoch();
        let source_kind = serde_json::to_string(&origin.source_kind)
            .unwrap_or_else(|_| "\"unknown\"".into())
            .trim_matches('"')
            .to_string();
        self.db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO recommendation_sources
                        (session_id, bezdna_track_id, provider, source_kind, station_id,
                         seed_ref, raw_score, final_score, was_played, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9)",
                    params![
                        session_id,
                        track_id,
                        origin.provider,
                        source_kind,
                        origin.station_id,
                        origin.seed_ref,
                        origin.raw_score,
                        final_score,
                        now,
                    ],
                )?;
                Ok(())
            })
            .map_err(|e| RecommendationError::Storage(e.to_string()))
    }
}
