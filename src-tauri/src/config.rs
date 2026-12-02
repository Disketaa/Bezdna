use std::path::PathBuf;

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::error::AppError;

pub const DEFAULT_LISTENBRAINZ_API_URL: &str = "https://api.listenbrainz.org";
pub const DEFAULT_LISTENBRAINZ_LABS_URL: &str = "https://labs.api.listenbrainz.org";
pub const DEFAULT_MUSICBRAINZ_API_URL: &str = "https://musicbrainz.org/ws/2";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub sources: SourcesConfig,
    pub listenbrainz: ListenBrainzConfig,
    pub radio: RadioConfig,
    pub search: SearchConfig,
    pub audio: AudioConfig,
}

/// Playback/seek tuning. Defaults are conservative and match the values the
/// engine used before these knobs were configurable.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    /// Extra MP3 frames (1152 samples each) decoded before a seek target and
    /// then discarded, so the decoder always starts on a clean frame.
    pub seek_preroll_frames: u8,
    /// Fade-in length applied by the output source after a seek, in milliseconds.
    pub seek_fade_in_ms: u32,
    /// Extra bytes requested before a progressive seek target so the demuxer can
    /// resynchronise on a frame boundary.
    pub seek_range_margin_bytes: u64,
    /// Number of 512 KiB blocks read ahead of playback.
    pub prefetch_blocks: usize,
    /// PCM ring capacity in seconds.
    pub ring_seconds: u32,
    /// Output waits for this much buffered audio after a seek.
    pub seek_fill_ms: u32,
    /// Output waits for this much buffered audio at track start.
    pub start_fill_ms: u32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            seek_preroll_frames: 2,
            seek_fade_in_ms: 8,
            seek_range_margin_bytes: 4096,
            prefetch_blocks: 2,
            ring_seconds: 12,
            seek_fill_ms: 0,
            start_fill_ms: 1000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchConfig {
    pub yandex_timeout_ms: u64,
    pub soundcloud_timeout_ms: u64,
    pub show_previews: bool,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            yandex_timeout_ms: 3000,
            soundcloud_timeout_ms: 4000,
            show_previews: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub log_level: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SourcesConfig {
    /// Optional proxy for source resolution and stream downloads, e.g.
    /// `http://user:pass@host:port` or `socks5://host:port`.
    pub proxy: Option<String>,
    /// Enable Yandex Music as catalog, recommendation, and playback source.
    pub yandex_enabled: bool,
    /// Enable SoundCloud in search, recommendations, playback, and fallback.
    pub soundcloud_enabled: bool,
    /// Enable external ListenBrainz recommendation provider.
    pub listenbrainz_enabled: bool,
}

impl Default for SourcesConfig {
    fn default() -> Self {
        Self {
            proxy: None,
            yandex_enabled: true,
            soundcloud_enabled: false,
            listenbrainz_enabled: false,
        }
    }
}

impl SourcesConfig {
    pub fn is_provider_enabled(&self, provider: &str) -> bool {
        match provider {
            "yandex" => self.yandex_enabled,
            "soundcloud" => self.soundcloud_enabled,
            "listenbrainz" => self.listenbrainz_enabled,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ListenBrainzConfig {
    /// Optional ListenBrainz user token (only needed for /1/explore/lb-radio and /1/metadata/lookup).
    /// Core discovery works without any account or token.
    pub user_token: Option<String>,
    pub api_url: String,
    pub labs_url: String,
    pub musicbrainz_url: String,
    pub enable_labs_endpoints: bool,
    pub cache_ttl_secs: u64,
    pub max_concurrency: usize,
    pub max_retries: u32,
    pub base_backoff_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RankingWeightsConfig {
    pub seed_similarity: f64,
    pub long_term_affinity: f64,
    pub session_affinity: f64,
    pub novelty: f64,
    pub genre_relevance: f64,
    pub popularity_alignment: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FeedbackWeightsConfig {
    pub like: f64,
    pub manual_replay: f64,
    pub add_to_playlist: f64,
    pub listen_90: f64,
    pub listen_50: f64,
    pub early_skip: f64,
    pub dislike: f64,
    pub more_like_this: f64,
    pub less_like_this: f64,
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
    pub ranking: RankingWeightsConfig,
    pub feedback: FeedbackWeightsConfig,
    pub cooldown_days: u32,
    pub ignored_penalty: f64,
    pub mmr_lambda: f64,
    pub max_artist_in_window: usize,
    pub artist_window_size: usize,
    pub no_consecutive_same_artist: bool,
    pub long_term_half_life_days: f64,
    pub session_half_life_mins: f64,
    pub confidence_k: f64,
    pub default_discovery_depth: u8,
    pub api_budget_per_generation: usize,
    pub prefetch_ahead: usize,
    pub match_concurrency: usize,
    pub min_match_confidence: f64,
    /// Minimum genre relevance (0..1) a candidate must show to the active
    /// genre before it is allowed into the queue. Prevents unrelated tracks
    /// from leaking across radio sessions. Only enforced when a genre context
    /// exists (GenreRadio / DeepDiscovery).
    pub min_genre_relevance: f64,
    /// Softmax temperature for stochastic weighted sampling during ranking.
    /// 0.0 = deterministic (pure MMR argmax); higher = more exploration.
    pub ranking_temperature: f64,
    /// Target fraction of new recordings vs the previous generation (0..1).
    pub regeneration_new_ratio: f64,
    /// Enable stochastic weighted sampling (weighted without replacement).
    pub stochastic_sampling: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            log_level: "info".to_string(),
        }
    }
}

impl Default for ListenBrainzConfig {
    fn default() -> Self {
        Self {
            user_token: None,
            api_url: DEFAULT_LISTENBRAINZ_API_URL.to_string(),
            labs_url: DEFAULT_LISTENBRAINZ_LABS_URL.to_string(),
            musicbrainz_url: DEFAULT_MUSICBRAINZ_API_URL.to_string(),
            enable_labs_endpoints: true,
            cache_ttl_secs: 60 * 60 * 24 * 7,
            max_concurrency: 4,
            max_retries: 3,
            base_backoff_ms: 400,
        }
    }
}

impl Default for RankingWeightsConfig {
    fn default() -> Self {
        Self {
            seed_similarity: 0.30,
            long_term_affinity: 0.20,
            session_affinity: 0.20,
            novelty: 0.15,
            genre_relevance: 0.10,
            popularity_alignment: 0.05,
        }
    }
}

impl Default for FeedbackWeightsConfig {
    fn default() -> Self {
        Self {
            like: 5.0,
            manual_replay: 3.0,
            add_to_playlist: 3.0,
            listen_90: 1.5,
            listen_50: 0.5,
            early_skip: -2.0,
            dislike: -5.0,
            more_like_this: 2.5,
            less_like_this: -2.5,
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
            ranking: RankingWeightsConfig::default(),
            feedback: FeedbackWeightsConfig::default(),
            cooldown_days: 30,
            ignored_penalty: 0.35,
            mmr_lambda: 0.65,
            max_artist_in_window: 2,
            artist_window_size: 10,
            no_consecutive_same_artist: true,
            long_term_half_life_days: 30.0,
            session_half_life_mins: 45.0,
            confidence_k: 3.0,
            default_discovery_depth: 50,
            api_budget_per_generation: 22,
            prefetch_ahead: 2,
            match_concurrency: 3,
            min_match_confidence: 0.62,
            min_genre_relevance: 0.35,
            ranking_temperature: 0.30,
            regeneration_new_ratio: 0.80,
            stochastic_sampling: true,
        }
    }
}

impl Config {
    pub fn project_dirs() -> Option<ProjectDirs> {
        ProjectDirs::from("com", "Bezdna", "Bezdna")
    }

    pub fn config_path() -> Option<PathBuf> {
        Self::project_dirs().map(|dirs| dirs.config_dir().join("config.toml"))
    }

    pub fn db_path() -> Option<PathBuf> {
        Self::project_dirs().map(|dirs| dirs.data_local_dir().join("bezdna.db"))
    }

    pub fn dive_trace_path() -> Option<PathBuf> {
        Self::project_dirs().map(|dirs| dirs.data_local_dir().join("logs").join("dive-trace.jsonl"))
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

    pub fn save(&self) -> Result<(), AppError> {
        let Some(path) = Self::config_path() else {
            return Err(AppError::Config(
                "could not resolve configuration directory".to_string(),
            ));
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = toml::to_string_pretty(self)
            .map_err(|err| AppError::Config(format!("serialize config: {err}")))?;
        std::fs::write(&path, body)?;
        Ok(())
    }

    pub fn proxy(&self) -> Option<String> {
        std::env::var("BEZDNA_PROXY")
            .ok()
            .or_else(|| std::env::var("YTDLP_PROXY").ok())
            .or_else(|| self.sources.proxy.clone())
            .filter(|proxy| !proxy.trim().is_empty())
    }

    pub fn listenbrainz_token(&self) -> Option<String> {
        std::env::var("BEZDNA_LISTENBRAINZ_TOKEN")
            .ok()
            .or_else(|| std::env::var("LISTENBRAINZ_TOKEN").ok())
            .or_else(|| self.listenbrainz.user_token.clone())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    pub fn validate(&self) -> Result<(), AppError> {
        let sum =
            self.radio.w_track + self.radio.w_artist + self.radio.w_personal + self.radio.w_explore;
        if sum <= 0.0 || !sum.is_finite() {
            return Err(AppError::Config(
                "radio weights must sum to a positive finite number".to_string(),
            ));
        }
        let r = &self.radio.ranking;
        let rank_sum = r.seed_similarity
            + r.long_term_affinity
            + r.session_affinity
            + r.novelty
            + r.genre_relevance
            + r.popularity_alignment;
        if rank_sum <= 0.0 || !rank_sum.is_finite() {
            return Err(AppError::Config(
                "ranking weights must sum to a positive finite number".to_string(),
            ));
        }
        if !(0.0..=1.0).contains(&self.radio.mmr_lambda) {
            return Err(AppError::Config(
                "mmr_lambda must be between 0.0 and 1.0".to_string(),
            ));
        }
        if !(0.0..=1.0).contains(&self.radio.min_match_confidence) {
            return Err(AppError::Config(
                "min_match_confidence must be between 0.0 and 1.0".to_string(),
            ));
        }
        if !(0.0..=1.0).contains(&self.radio.min_genre_relevance) {
            return Err(AppError::Config(
                "min_genre_relevance must be between 0.0 and 1.0".to_string(),
            ));
        }
        if !(0.0..=1.0).contains(&self.radio.regeneration_new_ratio) {
            return Err(AppError::Config(
                "regeneration_new_ratio must be between 0.0 and 1.0".to_string(),
            ));
        }
        if self.radio.ranking_temperature < 0.0 || !self.radio.ranking_temperature.is_finite() {
            return Err(AppError::Config(
                "ranking_temperature must be a non-negative finite number".to_string(),
            ));
        }
        Ok(())
    }
}
