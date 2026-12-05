/*! Configuration for Infinite Dive Controller. */

use serde::{Deserialize, Serialize};

/// User-facing popularity preference for Dive recommendations.
///
/// - `Niche` — prefers artists with smaller monthly audiences.
/// - `Balanced` — current engine behavior, no popularity shift.
/// - `Popular` — prefers artists with larger monthly audiences.
///
/// Popularity is a soft ranking factor, not a filter. Unknown popularity is neutral.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PopularityPreset {
    #[default]
    Balanced,
    Niche,
    Popular,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GenreAffinityPreset {
    Broad,
    #[default]
    Balanced,
    Strict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryPreset {
    Familiar,
    #[default]
    Balanced,
    Exploratory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LanguageAffinityPreset {
    Flexible,
    Balanced,
    #[default]
    SourceLanguage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DiveConfig {
    /** Feature flag: when true, DiveController manages adaptive Dive playback;
    when false, legacy RecommendationEngine remains active. */
    pub use_infinite_dive: bool,
    /** Experimental Russian Rotor retrieval, which may change the account's last wave. */
    pub experimental_russian_rotor: bool,
    /** Target candidate pool size (100-300). */
    pub target_pool_size: usize,
    /** Number of upcoming Dive tracks maintained in the queue buffer (3-5). */
    pub buffer_size: usize,
    /** Async pool refill threshold when viable candidates drop below this count. */
    pub refill_threshold: usize,
    /** Minimum seconds between automatic background refills to prevent API storms. */
    pub min_refill_cooldown_secs: i64,
    /** Maximum retries on transient refill failures. */
    pub max_retries: u32,
    /** Base exponential backoff in milliseconds. */
    pub base_backoff_ms: u64,
    /** Per-request timeout in milliseconds. */
    pub request_timeout_ms: u64,
    /** User-facing popularity preference for Dive recommendations. */
    pub popularity_preset: PopularityPreset,
    pub genre_affinity_preset: GenreAffinityPreset,
    pub discovery_preset: DiscoveryPreset,
    pub language_affinity_preset: LanguageAffinityPreset,
}

impl Default for DiveConfig {
    fn default() -> Self {
        Self {
            use_infinite_dive: false,
            experimental_russian_rotor: false,
            target_pool_size: 150,
            buffer_size: 4,
            refill_threshold: 8,
            min_refill_cooldown_secs: 30,
            max_retries: 3,
            base_backoff_ms: 300,
            request_timeout_ms: 4_000,
            popularity_preset: PopularityPreset::Balanced,
            genre_affinity_preset: GenreAffinityPreset::Balanced,
            discovery_preset: DiscoveryPreset::Balanced,
            language_affinity_preset: LanguageAffinityPreset::SourceLanguage,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_dive_configs_default_new_presets_to_balanced() {
        let config: DiveConfig = serde_json::from_str(r#"{"use_infinite_dive":true}"#).unwrap();
        assert!(config.use_infinite_dive);
        assert!(!config.experimental_russian_rotor);
        assert_eq!(config.genre_affinity_preset, GenreAffinityPreset::Balanced);
        assert_eq!(config.discovery_preset, DiscoveryPreset::Balanced);
        assert_eq!(
            config.language_affinity_preset,
            LanguageAffinityPreset::SourceLanguage
        );
    }

    #[test]
    fn presets_round_trip_in_persisted_config() {
        let config = DiveConfig {
            genre_affinity_preset: GenreAffinityPreset::Strict,
            discovery_preset: DiscoveryPreset::Exploratory,
            experimental_russian_rotor: true,
            ..DiveConfig::default()
        };
        let json = serde_json::to_string(&config).unwrap();
        assert!(json.contains("\"experimental_russian_rotor\":true"));
        let restored: DiveConfig = serde_json::from_str(&json).unwrap();
        assert!(restored.experimental_russian_rotor);
        assert_eq!(restored.genre_affinity_preset, GenreAffinityPreset::Strict);
        assert_eq!(restored.discovery_preset, DiscoveryPreset::Exploratory);
    }
}
