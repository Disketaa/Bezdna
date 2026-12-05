/*! SQLite persistence for DiveController state & config. */

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::recommendations::dive::config::DiveConfig;
use crate::recommendations::dive::state::{DiveSeedContext, DiveState};
use crate::recommendations::error::RecommendationError;

const DIVE_STATE_KEY: &str = "dive_controller_state_v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DivePersistedState {
    pub config: DiveConfig,
    pub state: DiveState,
    #[serde(default)]
    pub seed: DiveSeedContext,
}

pub struct DivePersistence;

impl DivePersistence {
    pub fn save(db: &Database, persisted: &DivePersistedState) -> Result<(), RecommendationError> {
        let json = serde_json::to_string(persisted)
            .map_err(|e| RecommendationError::Storage(e.to_string()))?;
        db.set_setting(DIVE_STATE_KEY, &json)
            .map_err(|e| RecommendationError::Storage(e.to_string()))
    }

    pub fn load(db: &Database) -> Result<Option<DivePersistedState>, RecommendationError> {
        let raw = db
            .get_setting(DIVE_STATE_KEY)
            .map_err(|e| RecommendationError::Storage(e.to_string()))?;
        let Some(json) = raw else {
            return Ok(None);
        };
        Ok(serde_json::from_str::<DivePersistedState>(&json).ok())
    }
}
