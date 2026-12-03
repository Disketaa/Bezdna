//! SQLite persistence for WaveController state & config.

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::recommendations::error::RecommendationError;
use crate::recommendations::wave::config::WaveConfig;
use crate::recommendations::wave::state::{WaveSeedContext, WaveState};

const WAVE_STATE_KEY: &str = "wave_controller_state_v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WavePersistedState {
    pub config: WaveConfig,
    pub state: WaveState,
    #[serde(default)]
    pub seed: WaveSeedContext,
}

pub struct WavePersistence;

impl WavePersistence {
    pub fn save(db: &Database, persisted: &WavePersistedState) -> Result<(), RecommendationError> {
        let json = serde_json::to_string(persisted)
            .map_err(|e| RecommendationError::Storage(e.to_string()))?;
        db.set_setting(WAVE_STATE_KEY, &json)
            .map_err(|e| RecommendationError::Storage(e.to_string()))
    }

    pub fn load(db: &Database) -> Result<Option<WavePersistedState>, RecommendationError> {
        let raw = db
            .get_setting(WAVE_STATE_KEY)
            .map_err(|e| RecommendationError::Storage(e.to_string()))?;
        let Some(json) = raw else {
            return Ok(None);
        };
        Ok(serde_json::from_str::<WavePersistedState>(&json).ok())
    }
}
