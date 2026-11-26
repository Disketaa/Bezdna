#![allow(dead_code)]

use std::path::PathBuf;

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::error::AppError;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub sources: SourcesConfig,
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
    /// Primary source: `soundcloud` (default) or `youtube`.
    pub primary: crate::sources::SourceKind,
    pub yt_dlp_path: Option<String>,
    pub search_limit: usize,
    /// Optional proxy for source resolution and stream downloads, e.g.
    /// `http://user:pass@host:port` or `socks5://host:port`.
    pub proxy: Option<String>,
    /// Pass cookies to yt-dlp from a browser (e.g. "firefox", "chrome", "edge").
    pub cookies_from_browser: Option<String>,
    /// Path to a cookies.txt file for yt-dlp.
    pub cookies_file: Option<String>,
    /// bgutil PO Token provider sidecar (YouTube only).
    pub pot: PotConfig,
}

/// Configuration of the bgutil PO Token provider sidecar.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PotConfig {
    /// Start the token server on app launch.
    pub enabled: bool,
    /// Directory of the bgutil server build. Defaults to the app data dir.
    pub server_dir: Option<String>,
    /// Port the token server listens on.
    pub port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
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
    pub exclude_recent: usize,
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
            primary: crate::sources::SourceKind::default(),
            yt_dlp_path: None,
            search_limit: 10,
            proxy: None,
            cookies_from_browser: None,
            cookies_file: None,
            pot: PotConfig::default(),
        }
    }
}

impl Default for PotConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            server_dir: None,
            port: crate::sources::pot::DEFAULT_PORT,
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

    pub fn lastfm_api_key(&self) -> Option<String> {
        std::env::var("LASTFM_API_KEY")
            .ok()
            .or_else(|| self.lastfm.api_key.clone())
            .filter(|key| !key.trim().is_empty())
    }

    pub fn yt_dlp_path(&self) -> PathBuf {
        self.sources
            .yt_dlp_path
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("yt-dlp"))
    }

    pub fn proxy(&self) -> Option<String> {
        std::env::var("YTDLP_PROXY")
            .ok()
            .or_else(|| self.sources.proxy.clone())
            .filter(|proxy| !proxy.trim().is_empty())
    }

    /// Directory of the bgutil token server, or `None` when not configured.
    pub fn pot_server_dir(&self) -> Option<PathBuf> {
        self.sources
            .pot
            .server_dir
            .as_ref()
            .map(PathBuf::from)
            .or_else(|| {
                ProjectDirs::from("com", "MusicStreamer", "MusicStreamer")
                    .map(|dirs| dirs.data_dir().join("bgutil").join("server"))
            })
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
