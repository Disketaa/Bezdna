use std::path::PathBuf;

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::error::AppError;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub sources: SourcesConfig,
    #[allow(dead_code)]
    pub lastfm: LastfmConfig,
    pub radio: RadioConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub log_level: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SourcesConfig {
    #[allow(dead_code)]
    pub search_limit: usize,
    /// Optional proxy for source resolution and stream downloads, e.g.
    /// `http://user:pass@host:port` or `socks5://host:port`.
    pub proxy: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[allow(dead_code)]
pub struct LastfmConfig {
    pub api_key: Option<String>,
    pub cache_ttl_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RadioConfig {
    pub w_track: f64,
    pub w_artist: f64,
    pub w_personal: f64,
    pub w_explore: f64,
    #[allow(dead_code)]
    pub exclude_recent: usize,
    #[allow(dead_code)]
    pub seed: u64,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            log_level: "info".to_string(),
        }
    }
}

impl Default for SourcesConfig {
    fn default() -> Self {
        Self {
            search_limit: 10,
            proxy: None,
        }
    }
}

impl Default for LastfmConfig {
    fn default() -> Self {
        Self {
            api_key: None,
            cache_ttl_secs: 60 * 60 * 24 * 7,
        }
    }
}

impl Default for RadioConfig {
    fn default() -> Self {
        Self {
            w_track: 0.35,
            w_artist: 0.25,
            w_personal: 0.15,
            w_explore: 0.10,
            exclude_recent: 50,
            seed: 0x5EED_1234,
        }
    }
}

impl Config {
    pub fn config_path() -> Option<PathBuf> {
        ProjectDirs::from("com", "MusicStreamer", "MusicStreamer")
            .map(|dirs| dirs.config_dir().join("config.toml"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            tracing::warn!("could not resolve config directory; using defaults");
            return Self::default();
        };

        match std::fs::read_to_string(&path) {
            Ok(contents) => match toml::from_str::<Config>(&contents) {
                Ok(config) => config,
                Err(err) => {
                    tracing::warn!(error = %err, "invalid config file; using defaults");
                    Self::default()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(err) => {
                tracing::warn!(error = %err, "failed to read config; using defaults");
                Self::default()
            }
        }
    }

    pub fn proxy(&self) -> Option<String> {
        std::env::var("MUSICSTREAMER_PROXY")
            .ok()
            .or_else(|| std::env::var("YTDLP_PROXY").ok())
            .or_else(|| self.sources.proxy.clone())
            .filter(|proxy| !proxy.trim().is_empty())
    }

    pub fn validate(&self) -> Result<(), AppError> {
        let sum =
            self.radio.w_track + self.radio.w_artist + self.radio.w_personal + self.radio.w_explore;
        if sum <= 0.0 || !sum.is_finite() {
            return Err(AppError::Config(
                "radio weights must sum to a positive finite number".to_string(),
            ));
        }
        Ok(())
    }
}
