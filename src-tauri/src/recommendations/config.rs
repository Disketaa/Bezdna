//! Recommendation engine configuration & centralized provider toggles.

use serde::{Deserialize, Serialize};

use crate::config::{Config, RadioConfig, SourcesConfig};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecommendationEngineConfig {
    pub sources: SourcesConfig,
    pub radio: RadioConfig,
}

impl Default for RecommendationEngineConfig {
    fn default() -> Self {
        Self {
            sources: SourcesConfig::default(),
            radio: RadioConfig::default(),
        }
    }
}

impl From<&Config> for RecommendationEngineConfig {
    fn from(cfg: &Config) -> Self {
        Self {
            sources: cfg.sources.clone(),
            radio: cfg.radio.clone(),
        }
    }
}
