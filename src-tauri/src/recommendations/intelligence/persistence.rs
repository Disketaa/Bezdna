/*! Persistence & SQLite history rebuild for Listening Intelligence. */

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
pub(crate) const SNAPSHOT_SETTING_KEY: &str = "listening_intelligence_snapshot_v1";
pub type RecoveryJournal = (Vec<RichListeningEvent>, Option<YandexFavoritesSeed>);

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
    /** None denotes a legacy snapshot whose preexisting history is not replayable. */
    #[serde(default)]
    pub events: Option<Vec<RichListeningEvent>>,
    #[serde(default)]
    pub journal_complete: bool,
    #[serde(default)]
    pub journal_count: Option<usize>,
}

pub struct ProfilePersistence;

impl ProfilePersistence {
    /** Enrich individual journal entries only. Aggregates cannot establish which
    events contributed to them, so they must not be replayed or reassigned. */
    pub fn recover_event_metadata(
        db: &Database,
        events: &mut [RichListeningEvent],
    ) -> Result<(), RecommendationError> {
        const MIN_CONFIDENCE: f64 = 0.8;
        db.with_conn(|conn| {
            let mut mappings = conn.prepare(
                "SELECT track_json, recording_mbid FROM provider_track_mappings
                 WHERE canonical_key = ?1 AND provider = ?2 AND provider_track_id = ?3
                   AND status = 'matched' AND confidence >= ?4 AND confidence <= 1.0
                   AND expires_at > ?5",
            )?;
            let mut genres = conn.prepare(
                "SELECT genres_json, tags_json, source, confidence FROM genre_cache
                 WHERE recording_mbid = ?1 AND confidence >= ?2 AND confidence <= 1.0
                   AND source IN ('musicbrainz', 'listenbrainz') AND expires_at > ?3",
            )?;
            let now = crate::db::now_epoch();
            for event in events {
                if !event.track.genres.is_empty() {
                    continue;
                }
                let mut candidates = Vec::new();
                for reference in &event.track.external_refs {
                    if reference.provider.is_empty() || reference.external_id.is_empty() {
                        continue;
                    }
                    let rows = mappings.query_map(
                        rusqlite::params![
                            event.track.canonical_key,
                            reference.provider,
                            reference.external_id,
                            MIN_CONFIDENCE,
                            now
                        ],
                        |row| {
                            Ok((
                                row.get::<_, Option<String>>(0)?,
                                row.get::<_, Option<String>>(1)?,
                            ))
                        },
                    )?;
                    for row in rows {
                        let (json, mbid) = row?;
                        let Some(track) = json.and_then(|s| serde_json::from_str::<Track>(&s).ok())
                        else {
                            continue;
                        };
                        if track.id != reference.external_id {
                            continue;
                        }
                        if let (Some(a), Some(b)) = (&mbid, &track.recording_mbid) {
                            if a != b {
                                continue;
                            }
                        }
                        candidates.push((track, mbid));
                    }
                }
                if candidates.len() != 1 {
                    continue;
                }
                let (track, mbid) = candidates.pop().unwrap();
                if !track.genres.is_empty()
                    && track
                        .genre_confidence
                        .is_some_and(|c| (MIN_CONFIDENCE..=1.0).contains(&c))
                    && track
                        .genre_source
                        .as_deref()
                        .is_some_and(|s| !s.is_empty() && s != "unknown")
                {
                    event.track.genres = track.genres;
                    if event.track.tags.is_empty() {
                        event.track.tags = track.tags;
                    }
                    event.track.genre_source = track.genre_source;
                    event.track.genre_source_level = track.genre_source_level;
                    event.track.genre_confidence = track.genre_confidence;
                    continue;
                }
                let Some(mbid) = mbid.or(track.recording_mbid).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let rows = genres
                    .query_map(rusqlite::params![mbid, MIN_CONFIDENCE, now], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, f64>(3)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                if rows.len() != 1 {
                    continue;
                }
                let (raw_genres, raw_tags, source, confidence) = &rows[0];
                let Ok(recovered) = serde_json::from_str::<Vec<String>>(raw_genres) else {
                    continue;
                };
                if recovered.is_empty() || recovered.iter().any(|g| g.trim().is_empty()) {
                    continue;
                }
                let Ok(tags) = serde_json::from_str::<Vec<String>>(raw_tags) else {
                    continue;
                };
                event.track.genres = recovered;
                if event.track.tags.is_empty() {
                    event.track.tags = tags;
                }
                event.track.genre_source = Some(source.clone());
                event.track.genre_confidence = Some(*confidence);
            }
            Ok(())
        })
        .map_err(|e| RecommendationError::Storage(e.to_string()))
    }

    pub fn has_legacy_history(db: &Database) -> Result<bool, RecommendationError> {
        db.with_conn(|conn| Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM listening_history) OR EXISTS(SELECT 1 FROM feedback_events)",
            [], |row| row.get(0),
        )?)).map_err(|e| RecommendationError::Storage(e.to_string()))
    }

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
            Ok(snap)
                if snap.model_version == PROFILE_MODEL_VERSION
                    && (!snap.journal_complete
                        || (snap.events.is_some()
                            && snap.journal_count == snap.events.as_ref().map(Vec::len))) =>
            {
                Ok(Some(snap))
            }
            _ => Err(RecommendationError::Storage(
                "invalid or unsupported listening intelligence snapshot; preserving original"
                    .into(),
            )),
        }
    }

    /** Only a complete, explicitly counted journal can replace damaged aggregates. */
    pub fn load_recovery_journal(
        db: &Database,
    ) -> Result<Option<RecoveryJournal>, RecommendationError> {
        let Some(json) = db
            .get_setting(SNAPSHOT_SETTING_KEY)
            .map_err(|e| RecommendationError::Storage(e.to_string()))?
        else {
            return Ok(None);
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&json) else {
            return Ok(None);
        };
        if value.get("model_version").and_then(|v| v.as_u64()) != Some(PROFILE_MODEL_VERSION as u64)
            || value.get("journal_complete").and_then(|v| v.as_bool()) != Some(true)
        {
            return Ok(None);
        }
        let Some(raw_events) = value.get("events") else {
            return Ok(None);
        };
        let Ok(events) = serde_json::from_value::<Vec<RichListeningEvent>>(raw_events.clone())
        else {
            return Ok(None);
        };
        if value.get("journal_count").and_then(|v| v.as_u64()) != Some(events.len() as u64) {
            return Ok(None);
        }
        let favorites = match value.get("favorites_seed") {
            Some(v) => match serde_json::from_value(v.clone()) {
                Ok(seed) => seed,
                Err(_) => return Ok(None),
            },
            None => return Ok(None),
        };
        Ok(Some((events, favorites)))
    }

    /** Reconstructs `RichListeningEvent` items from SQLite `listening_history`
    and `feedback_events` for offline profile rebuilds. */
    pub fn load_history_events(
        db: &Database,
        config: &RecommendationEngineConfig,
    ) -> Result<Vec<RichListeningEvent>, RecommendationError> {
        let cutoff =
            crate::db::now_epoch() - config.profile_timescales.long_term_window_days * 86_400;
        Self::load_history_events_since(db, cutoff)
    }

    pub(crate) fn load_all_history_events(
        db: &Database,
    ) -> Result<Vec<RichListeningEvent>, RecommendationError> {
        Self::load_history_events_since(db, i64::MIN)
    }

    fn load_history_events_since(
        db: &Database,
        cutoff: i64,
    ) -> Result<Vec<RichListeningEvent>, RecommendationError> {
        let mut events = Vec::new();

        db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, canonical_key, provider_track_id, artist, title,
                        actual_listened_ms, duration_ms, completion_ratio,
                        played_at, session_id, provider
                 FROM listening_history
                 WHERE played_at >= ?1
                 ORDER BY played_at ASC, id ASC",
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
                let has_proven_ref = provider.as_ref().is_some_and(|p| !p.is_empty())
                    && ext_id.as_ref().is_some_and(|id| !id.is_empty());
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
                    artist_credits: vec![],
                    permalink_url: None,
                    playable: true,
                    unavailable_kind: None,
                    unavailable_reason: None,
                    genres: vec![],
                    tags: vec![],
                    genre_source: None,
                    genre_source_level: None,
                    genre_confidence: None,
                    recording_mbid: None,
                };
                let mut track = TrackIdentity::from_source_track(&raw_track, &prov);
                if !has_proven_ref {
                    track.external_refs.clear();
                }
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
