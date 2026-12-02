//! Persistence & SQLite history rebuild for Listening Intelligence.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::recommendations::config::RecommendationEngineConfig;
use crate::recommendations::error::RecommendationError;
use crate::recommendations::intelligence::artist::ArtistIntelligenceStore;
use crate::recommendations::intelligence::cold_start::{ColdStartStage, YandexFavoritesSeed};
use crate::recommendations::intelligence::timescale::MultiTimescaleProfile;
use crate::recommendations::intelligence::LikeRecord;
use crate::recommendations::listening::{
    InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
};
use crate::recommendations::models::{ArtistIdentity, TrackIdentity};
use crate::recommendations::storage::{ArtistStatsRecord, RecommendationStorage};
use crate::sources::Track;

pub const PROFILE_MODEL_VERSION: u32 = 1;
const SNAPSHOT_SETTING_KEY: &str = "listening_intelligence_snapshot_v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserTasteSnapshot {
    pub model_version: u32,
    pub cold_start_stage: ColdStartStage,
    pub timescales: MultiTimescaleProfile,
    pub artists: ArtistIntelligenceStore,
    pub explicit_dislikes: HashSet<String>,
    pub track_repeat_counts: HashMap<String, u32>,
    pub untagged_events: u64,
    pub total_meaningful_events: u64,
    pub favorites_seed: Option<YandexFavoritesSeed>,
    #[serde(default)]
    pub liked_tracks: HashMap<String, LikeRecord>,
}

pub struct ProfilePersistence;

impl ProfilePersistence {
    pub fn save_snapshot(
        db: &Database,
        snapshot: &UserTasteSnapshot,
    ) -> Result<(), RecommendationError> {
        let json = serde_json::to_string(snapshot)
            .map_err(|e| RecommendationError::Storage(e.to_string()))?;
        db.set_setting(SNAPSHOT_SETTING_KEY, &json)
            .map_err(|e| RecommendationError::Storage(e.to_string()))?;

        let storage = RecommendationStorage::new(db.clone());
        for artist in snapshot.artists.artists.values() {
            let record = ArtistStatsRecord {
                artist_id: artist.artist_id.0.clone(),
                normalized_name: artist.display_name.to_lowercase(),
                display_name: artist.display_name.clone(),
                play_count: artist.play_count,
                skip_count: artist.skip_count,
                like_count: artist.like_count,
                dislike_count: 0,
                total_listened_ms: artist.total_listened_ms,
                avg_completion_ratio: artist.completion_rate(),
                last_played_at: artist.last_interacted_at,
            };
            storage.upsert_artist_stats(&record)?;
            if !artist.external_refs.is_empty() {
                let identity = ArtistIdentity {
                    id: artist.artist_id.clone(),
                    name: artist.display_name.clone(),
                    normalized_name: artist.display_name.to_lowercase(),
                    external_refs: artist.external_refs.clone(),
                };
                storage.link_artist_identity(&identity, artist.confidence_score)?;
            }
        }
        Ok(())
    }

    pub fn load_snapshot(db: &Database) -> Result<Option<UserTasteSnapshot>, RecommendationError> {
        let raw = db
            .get_setting(SNAPSHOT_SETTING_KEY)
            .map_err(|e| RecommendationError::Storage(e.to_string()))?;
        let Some(json) = raw else {
            return Ok(None);
        };
        match serde_json::from_str::<UserTasteSnapshot>(&json) {
            Ok(snap) if snap.model_version == PROFILE_MODEL_VERSION => Ok(Some(snap)),
            _ => Ok(None),
        }
    }

    /// Reconstructs `RichListeningEvent` items from SQLite `listening_history`
    /// and `feedback_events` for offline profile rebuilds.
    pub fn load_history_events(
        db: &Database,
        config: &RecommendationEngineConfig,
    ) -> Result<Vec<RichListeningEvent>, RecommendationError> {
        let cutoff =
            crate::db::now_epoch() - config.profile_timescales.long_term_window_days * 86_400;
        let mut events = Vec::new();

        db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, canonical_key, provider_track_id, artist, title,
                        actual_listened_ms, duration_ms, completion_ratio,
                        played_at, session_id, provider
                 FROM listening_history
                 WHERE played_at >= ?1
                 ORDER BY played_at ASC",
            )?;
            let rows = stmt.query_map([cutoff], |row| {
                let id: i64 = row.get(0)?;
                let _key: String = row.get(1)?;
                let ext_id: Option<String> = row.get(2)?;
                let artist: String = row.get(3)?;
                let title: String = row.get(4)?;
                let listened_ms: i64 = row.get(5)?;
                let duration_ms: i64 = row.get(6)?;
                let ratio: f64 = row.get(7)?;
                let played_at: i64 = row.get(8)?;
                let session_id: Option<String> = row.get(9)?;
                let provider: Option<String> = row.get(10)?;
                Ok((
                    id,
                    ext_id,
                    artist,
                    title,
                    listened_ms.max(0) as u64,
                    duration_ms.max(0) as u64,
                    ratio,
                    played_at,
                    session_id,
                    provider,
                ))
            })?;

            for row in rows {
                let (
                    id,
                    ext_id,
                    artist,
                    title,
                    listened_ms,
                    duration_ms,
                    ratio,
                    played_at,
                    session_id,
                    provider,
                ) = row?;
                let prov = provider.unwrap_or_else(|| "yandex".to_string());
                let raw_track = Track {
                    id: ext_id.unwrap_or_else(|| format!("hist:{id}")),
                    title,
                    artist,
                    duration_ms,
                    release_year: None,
                    thumbnail_url: None,
                    avatar_url: None,
                    artist_id: None,
                    permalink_url: None,
                    playable: true,
                    unavailable_kind: None,
                    unavailable_reason: None,
                    genres: vec![],
                    tags: vec![],
                    genre_source: None,
                    genre_confidence: None,
                    recording_mbid: None,
                };
                let track = TrackIdentity::from_source_track(&raw_track, &prov);
                let kind = if ratio < 0.15 {
                    ListeningEventKind::Skip
                } else {
                    ListeningEventKind::PlaybackEnd
                };
                events.push(RichListeningEvent {
                    playback_id: Some(format!("hist-pb-{id}")),
                    event_id: format!("hist-evt-{id}"),
                    kind,
                    artists: track.artists.clone(),
                    track,
                    origin: PlaybackOrigin::External,
                    session_id,
                    started_at: played_at,
                    ended_at: played_at,
                    actual_listened_ms: listened_ms,
                    duration_ms,
                    completion_ratio: ratio,
                    interruption: InterruptionReason::None,
                });
            }
            Ok(())
        })
        .map_err(|e| RecommendationError::Storage(e.to_string()))?;

        Ok(events)
    }
}
