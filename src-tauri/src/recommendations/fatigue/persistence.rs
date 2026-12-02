//! SQLite persistence and history rebuild for Fatigue Engine.

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::recommendations::config::RecommendationEngineConfig;
use crate::recommendations::error::RecommendationError;
use crate::recommendations::fatigue::artist::ArtistFatigueStore;
use crate::recommendations::fatigue::config::FatigueConfig;
use crate::recommendations::fatigue::exposure::ExposureTracker;
use crate::recommendations::fatigue::track::TrackFatigueStore;
use crate::recommendations::intelligence::persistence::ProfilePersistence;
use crate::recommendations::listening::ListeningEventKind;

pub const FATIGUE_MODEL_VERSION: u32 = 1;
pub(crate) const FATIGUE_SETTING_KEY: &str = "fatigue_state_v1";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FatigueSnapshot {
    pub model_version: u32,
    pub tracks: TrackFatigueStore,
    pub artists: ArtistFatigueStore,
    pub exposure: ExposureTracker,
}

pub struct FatiguePersistence;

impl FatiguePersistence {
    pub fn save_snapshot(db: &Database, snap: &FatigueSnapshot) -> Result<(), RecommendationError> {
        let json =
            serde_json::to_string(snap).map_err(|e| RecommendationError::Storage(e.to_string()))?;
        db.set_setting(FATIGUE_SETTING_KEY, &json)
            .map_err(|e| RecommendationError::Storage(e.to_string()))
    }

    pub fn load_snapshot(db: &Database) -> Result<Option<FatigueSnapshot>, RecommendationError> {
        let raw = db
            .get_setting(FATIGUE_SETTING_KEY)
            .map_err(|e| RecommendationError::Storage(e.to_string()))?;
        let Some(json) = raw else {
            return Ok(None);
        };
        match serde_json::from_str::<FatigueSnapshot>(&json) {
            Ok(s) if s.model_version == FATIGUE_MODEL_VERSION => Ok(Some(s)),
            _ => Ok(None),
        }
    }

    pub fn rebuild_from_history(
        db: &Database,
        cfg: &FatigueConfig,
    ) -> Result<FatigueSnapshot, RecommendationError> {
        let events =
            ProfilePersistence::load_history_events(db, &RecommendationEngineConfig::default())?;
        let mut tracks = TrackFatigueStore::default();
        let mut artists = ArtistFatigueStore::default();
        let exposure = ExposureTracker::default();

        for ev in events {
            let ts = ev.ended_at.max(ev.started_at);
            let is_skip = matches!(ev.kind, ListeningEventKind::Skip);
            let is_replay = matches!(ev.kind, ListeningEventKind::Replay);
            tracks.record_play(
                &ev.track,
                ev.actual_listened_ms,
                is_skip,
                is_replay,
                ts,
                cfg.track_recovery_half_life_secs,
            );
            artists.record_play(
                ev.effective_artists(),
                cfg.guest_artist_weight,
                ts,
                cfg.artist_recovery_half_life_secs,
            );
        }

        Ok(FatigueSnapshot {
            model_version: FATIGUE_MODEL_VERSION,
            tracks,
            artists,
            exposure,
        })
    }
}
