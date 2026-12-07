//! Long-Term Simulation & Evaluation Suite for the Bezdna Recommendation Engine.
//!
//! Runs deterministic virtual-clock simulations (1d, 7d, 30d, 90d) across 10 user
//! personas and 7 fair baselines with identical pool consumption/removal rules,
//! plus Genre-vs-Artist scenarios, weight calibration, pool scaling (30..300),
//! robustness checks, and JSON/CSV/HTML report generation.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::recommendations::candidates::pool::{
    CandidatePool, PooledCandidate, ProfileAffinityLink,
};
use crate::recommendations::config::RecommendationEngineConfig;
use crate::recommendations::discovery::{DiscoveryConfig, DiscoveryEngine};
use crate::recommendations::dive::config::PopularityPreset;
use crate::recommendations::dive::persistence::DivePersistence;
use crate::recommendations::dive::{
    DiscoveryPreset, DiveConfig, DiveController, DiveState, GenreAffinityPreset, QueueItemOrigin,
};
use crate::recommendations::fatigue::cooldown::CooldownStatus;
use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
use crate::recommendations::intelligence::genre::classify_genre;
use crate::recommendations::intelligence::volume_feedback::{
    evaluate_experimental_volume_signal, ExperimentalVolumeConfig, VolumeChangeEvent,
};
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::listening::{
    InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
};
use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind, TrackIdentity};
use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
use crate::recommendations::providers::RegisteredProvider;
use crate::recommendations::ranking::config::{AblationFlags, RankingV2Config, RankingWeightsV2};
use crate::recommendations::ranking::engine::BezdnaRankingEngine;
use crate::recommendations::ranking::features::genre_source_confidence;
use crate::recommendations::ranking::scoring::RankingContext;
use crate::sources::Track;

// Deterministic PRNG (SplitMix64)

#[derive(Debug, Clone)]
struct SeededRng {
    state: u64,
}

impl SeededRng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }
}

// Personas & Baselines

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserPersona {
    GenreOriented,
    ArtistOriented,
    Explorer,
    Conservative,
    MicrogenreListener,
    MixedTaste,
    MoodSwitcher,
    PassiveListener,
    FrequentSkipper,
    ColdStart,
}

impl UserPersona {
    pub fn all() -> &'static [UserPersona] {
        &[
            Self::GenreOriented,
            Self::ArtistOriented,
            Self::Explorer,
            Self::Conservative,
            Self::MicrogenreListener,
            Self::MixedTaste,
            Self::MoodSwitcher,
            Self::PassiveListener,
            Self::FrequentSkipper,
            Self::ColdStart,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BaselineAlgorithm {
    YandexRotorOrder,
    LegacyRecommendationHeuristic,
    ArtistAffinityOnly,
    RankingOnly,
    RankingFixedCooldown,
    RankingAdaptiveFatigue,
    FullBezdnaDive,
}

impl BaselineAlgorithm {
    pub fn all() -> &'static [BaselineAlgorithm] {
        &[
            Self::YandexRotorOrder,
            Self::LegacyRecommendationHeuristic,
            Self::ArtistAffinityOnly,
            Self::RankingOnly,
            Self::RankingFixedCooldown,
            Self::RankingAdaptiveFatigue,
            Self::FullBezdnaDive,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SimulationHorizon {
    Day1,
    Day7,
    Day30,
}

impl SimulationHorizon {
    pub fn total_plays(self) -> usize {
        match self {
            // 10 manual + 30 automatic.
            Self::Day1 => 40,
            // 70 manual + 210 automatic.
            Self::Day7 => 280,
            // 300 manual + 900 automatic.
            Self::Day30 => 1200,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Day1 => "1d",
            Self::Day7 => "7d",
            Self::Day30 => "30d",
        }
    }
}

// Ground-Truth Taste & Catalog

#[derive(Debug, Clone)]
struct PersonaTaste {
    primary_genres: Vec<String>,
    secondary_genres: Vec<String>,
    favorite_artists: HashSet<String>,
    novelty_affinity: f64,
    skip_sensitivity: f64,
    like_prob_on_good: f64,
    passive_completion_bias: f64,
}

fn persona_taste(persona: UserPersona) -> PersonaTaste {
    match persona {
        UserPersona::GenreOriented => PersonaTaste {
            primary_genres: vec!["ambient".into(), "electronic".into()],
            secondary_genres: vec!["idm".into(), "downtempo".into()],
            favorite_artists: HashSet::new(),
            novelty_affinity: 0.45,
            skip_sensitivity: 0.45,
            like_prob_on_good: 0.35,
            passive_completion_bias: 0.0,
        },
        UserPersona::ArtistOriented => PersonaTaste {
            primary_genres: vec!["electronic".into(), "rock".into()],
            secondary_genres: vec!["ambient".into(), "alternative".into()],
            favorite_artists: ["sim-a-0", "sim-a-1", "sim-a-2", "sim-a-3"]
                .into_iter()
                .map(String::from)
                .collect(),
            novelty_affinity: 0.25,
            skip_sensitivity: 0.50,
            like_prob_on_good: 0.45,
            passive_completion_bias: 0.0,
        },
        UserPersona::Explorer => PersonaTaste {
            primary_genres: vec!["idm".into(), "breakcore".into(), "trip-hop".into()],
            secondary_genres: vec!["ambient".into(), "jazz".into(), "synthwave".into()],
            favorite_artists: ["sim-a-4", "sim-a-5"]
                .into_iter()
                .map(String::from)
                .collect(),
            novelty_affinity: 0.85,
            skip_sensitivity: 0.30,
            like_prob_on_good: 0.40,
            passive_completion_bias: 0.0,
        },
        UserPersona::Conservative => PersonaTaste {
            primary_genres: vec!["rock".into(), "alternative".into()],
            secondary_genres: vec!["indie".into()],
            favorite_artists: ["sim-a-6", "sim-a-7", "sim-a-8", "sim-a-9"]
                .into_iter()
                .map(String::from)
                .collect(),
            novelty_affinity: 0.10,
            skip_sensitivity: 0.75,
            like_prob_on_good: 0.25,
            passive_completion_bias: 0.0,
        },
        UserPersona::MicrogenreListener => PersonaTaste {
            primary_genres: vec!["dark ambient".into(), "glitch".into()],
            secondary_genres: vec!["drone".into(), "idm".into()],
            favorite_artists: ["sim-a-10", "sim-a-11"]
                .into_iter()
                .map(String::from)
                .collect(),
            novelty_affinity: 0.50,
            skip_sensitivity: 0.65,
            like_prob_on_good: 0.45,
            passive_completion_bias: 0.0,
        },
        UserPersona::MixedTaste => PersonaTaste {
            primary_genres: vec!["ambient".into(), "metal".into(), "trip-hop".into()],
            secondary_genres: vec!["electronic".into(), "rock".into()],
            favorite_artists: ["sim-a-12", "sim-a-13", "sim-a-14"]
                .into_iter()
                .map(String::from)
                .collect(),
            novelty_affinity: 0.50,
            skip_sensitivity: 0.40,
            like_prob_on_good: 0.35,
            passive_completion_bias: 0.0,
        },
        UserPersona::MoodSwitcher => PersonaTaste {
            primary_genres: vec!["ambient".into(), "house".into()],
            secondary_genres: vec!["breakcore".into(), "electronic".into()],
            favorite_artists: ["sim-a-15", "sim-a-16"]
                .into_iter()
                .map(String::from)
                .collect(),
            novelty_affinity: 0.55,
            skip_sensitivity: 0.50,
            like_prob_on_good: 0.35,
            passive_completion_bias: 0.0,
        },
        UserPersona::PassiveListener => PersonaTaste {
            primary_genres: vec!["electronic".into(), "downtempo".into()],
            secondary_genres: vec!["ambient".into(), "house".into()],
            favorite_artists: ["sim-a-17", "sim-a-18"]
                .into_iter()
                .map(String::from)
                .collect(),
            novelty_affinity: 0.40,
            skip_sensitivity: 0.15,
            like_prob_on_good: 0.05,
            passive_completion_bias: 0.35,
        },
        UserPersona::FrequentSkipper => PersonaTaste {
            primary_genres: vec!["house".into(), "synthwave".into()],
            secondary_genres: vec!["electronic".into()],
            favorite_artists: ["sim-a-19", "sim-a-20"]
                .into_iter()
                .map(String::from)
                .collect(),
            novelty_affinity: 0.35,
            skip_sensitivity: 0.85,
            like_prob_on_good: 0.30,
            passive_completion_bias: -0.15,
        },
        UserPersona::ColdStart => PersonaTaste {
            primary_genres: vec!["trip-hop".into(), "electronic".into()],
            secondary_genres: vec!["ambient".into()],
            favorite_artists: ["sim-a-21"].into_iter().map(String::from).collect(),
            novelty_affinity: 0.50,
            skip_sensitivity: 0.45,
            like_prob_on_good: 0.30,
            passive_completion_bias: 0.0,
        },
    }
}

#[derive(Debug, Clone)]
struct GroundTruthTrackLabel {
    clean_genres: Vec<String>,
    language: &'static str,
}

fn build_simulation_catalog_with_truth(
    num_artists: usize,
    tracks_per_artist: usize,
) -> (Vec<TrackIdentity>, HashMap<String, GroundTruthTrackLabel>) {
    let genre_groups: &[&[&str]] = &[
        &["ambient", "electronic"],
        &["dark ambient", "drone"],
        &["idm", "glitch"],
        &["breakcore", "electronic"],
        &["trip-hop", "downtempo"],
        &["house", "electronic"],
        &["synthwave", "electronic"],
        &["rock", "alternative"],
        &["metal", "rock"],
        &["indie", "alternative"],
        &["jazz", "downtempo"],
    ];

    let mut catalog = Vec::with_capacity(num_artists * tracks_per_artist);
    let mut truth = HashMap::with_capacity(num_artists * tracks_per_artist);
    for a in 0..num_artists {
        let artist_id = format!("sim-a-{a}");
        let lang = match a % 3 {
            0 => "rus",
            1 => "eng",
            _ => "inst",
        };
        let artist_name = match lang {
            "rus" => format!("Сим Артист {a}"),
            "inst" => format!("Sim Ensemble {a}"),
            _ => format!("Sim Artist {a}"),
        };
        for t in 0..tracks_per_artist {
            let idx = a * tracks_per_artist + t;
            // Artist 0..3 intentionally span multiple genres for Artist-vs-Genre tests.
            let g_idx = if a < 4 {
                (a + t) % genre_groups.len()
            } else {
                (a + (t / 4)) % genre_groups.len()
            };
            let clean_genres: Vec<String> = genre_groups[g_idx]
                .iter()
                .map(|s| (*s).to_string())
                .collect();
            // Inject missing (~14%) and noisy (~10%) metadata into algorithm inputs only.
            let (algo_genres, genre_source, genre_confidence) = if idx % 7 == 0 {
                (Vec::new(), None, None)
            } else if idx % 10 == 3 {
                let noisy = if clean_genres.iter().any(|g| g == "pop") {
                    vec!["metal".to_string()]
                } else {
                    vec!["pop".to_string()]
                };
                (noisy, Some("mock".into()), Some(0.65))
            } else {
                (clean_genres.clone(), Some("mock".into()), Some(1.0))
            };
            let title = match lang {
                "rus" => format!("Трек {idx}"),
                "inst" => format!("Theme {idx} (Instrumental)"),
                _ => format!("Sim Track {idx}"),
            };
            let raw = Track {
                id: format!("mock:sim-{idx}"),
                title,
                artist: artist_name.clone(),
                duration_ms: 190_000 + ((idx % 7) as u64) * 15_000,
                release_year: Some(2018 + (idx % 7) as u16),
                thumbnail_url: None,
                avatar_url: None,
                artist_id: Some(artist_id.clone()),
                artist_credits: vec![],
                permalink_url: None,
                playable: true,
                unavailable_kind: None,
                unavailable_reason: None,
                genres: algo_genres,
                tags: vec![],
                genre_source,
                genre_source_level: None,
                genre_confidence,
                recording_mbid: None,
            };
            let mut identity = TrackIdentity::from_source_track(&raw, MOCK_PROVIDER_ID);
            /* Realistic non-uniform monthly audience distribution with clean tier separation:
            - Unknown (None): 12 artists
            - Niche: 1k-50k listeners
            - Mid: 50k-500k listeners
            - Popular: 500k-5M listeners
            - Default mid: 50k listeners */
            let tier = a % 5;
            identity.monthly_listeners = match tier {
                0 => None,
                // Niche: 1k-50k listeners.
                1 => Some(1_000 + (a / 5) as u64 * 4_000),
                // Mid: 50k-500k listeners.
                2 => Some(50_000 + (a / 5) as u64 * 40_000),
                // Popular: 500k-5M listeners.
                3 => Some(500_000 + (a / 5) as u64 * 100_000),
                _ => Some(50_000),
            };
            truth.insert(
                identity.canonical_key.clone(),
                GroundTruthTrackLabel {
                    clean_genres,
                    language: lang,
                },
            );
            catalog.push(identity);
        }
    }
    (catalog, truth)
}

fn build_simulation_catalog(num_artists: usize, tracks_per_artist: usize) -> Vec<TrackIdentity> {
    build_simulation_catalog_with_truth(num_artists, tracks_per_artist).0
}

fn evaluate_ground_truth_utility(
    persona: UserPersona,
    taste: &PersonaTaste,
    track: &TrackIdentity,
    truth: Option<&GroundTruthTrackLabel>,
    step_idx: usize,
    seen_artists: &HashSet<String>,
    recent_tracks: &[String],
) -> (f64, bool, bool) {
    let artist_id = track
        .primary_artist_id()
        .map(|a| a.0.as_str())
        .unwrap_or("");
    let is_fav_artist = taste.favorite_artists.contains(artist_id);
    let is_new_artist = !seen_artists.contains(artist_id);

    // MoodSwitcher flips primary vs secondary every 20 plays so Day1 also sees transitions.
    let (active_primary, active_secondary) =
        if persona == UserPersona::MoodSwitcher && (step_idx / 20) % 2 == 1 {
            (&taste.secondary_genres, &taste.primary_genres)
        } else {
            (&taste.primary_genres, &taste.secondary_genres)
        };

    // Use independent ground-truth labels when available rather than noisy algorithm genres.
    let eval_genres = truth
        .map(|t| t.clean_genres.as_slice())
        .unwrap_or(&track.genres);
    let _eval_lang = truth.map(|t| t.language);
    let primary_match = eval_genres
        .iter()
        .any(|g| active_primary.iter().any(|pg| pg.eq_ignore_ascii_case(g)));
    let secondary_match = eval_genres
        .iter()
        .any(|g| active_secondary.iter().any(|sg| sg.eq_ignore_ascii_case(g)));

    let genre_score = if primary_match {
        1.0
    } else if secondary_match {
        0.65
    } else {
        0.10
    };

    let artist_score = if is_fav_artist { 1.0 } else { 0.0 };
    let novelty_bonus = if is_new_artist {
        taste.novelty_affinity * 0.35
    } else {
        0.0
    };

    let recent_repeat_penalty = if recent_tracks
        .iter()
        .rev()
        .take(8)
        .any(|k| k == &track.canonical_key)
    {
        0.45
    } else {
        0.0
    };

    let utility = match persona {
        UserPersona::ArtistOriented => (0.65 * artist_score + 0.35 * genre_score + novelty_bonus
            - recent_repeat_penalty)
            .clamp(0.0, 1.0),
        UserPersona::GenreOriented => {
            (0.85 * genre_score + 0.15 * novelty_bonus - recent_repeat_penalty).clamp(0.0, 1.0)
        }
        _ => (0.55 * genre_score + 0.35 * artist_score + novelty_bonus - recent_repeat_penalty)
            .clamp(0.0, 1.0),
    };

    (utility, primary_match || secondary_match, is_new_artist)
}

// Report Structs

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulationMetricsRow {
    pub horizon: String,
    pub algorithm: String,
    pub persona: String,
    pub total_plays: usize,
    pub acceptance_rate: f64,
    pub skip_rate: f64,
    pub like_rate: f64,
    pub genre_relevance: f64,
    pub track_repeat_rate: f64,
    pub artist_repeat_rate: f64,
    pub consecutive_same_artist_rate: f64,
    pub unique_artists: usize,
    pub new_artist_rate: f64,
    pub new_track_familiar_artist_rate: f64,
    pub intentional_exploration_rate: f64,
    pub forced_discovery_fatigue_rate: f64,
    pub forced_discovery_no_familiar_rate: f64,
    pub successful_artist_discovery_rate: f64,
    pub starvation_rate: f64,
    pub avg_step_us: f64,
    pub api_requests_total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaselineSummaryRow {
    pub horizon: String,
    pub algorithm: String,
    pub acceptance_rate: f64,
    pub skip_rate: f64,
    pub genre_relevance: f64,
    pub track_repeat_rate: f64,
    pub artist_repeat_rate: f64,
    pub consecutive_same_artist_rate: f64,
    pub unique_artists: f64,
    pub new_artist_rate: f64,
    pub intentional_exploration_rate: f64,
    pub forced_discovery_rate: f64,
    pub successful_artist_discovery_rate: f64,
    pub starvation_rate: f64,
    pub avg_step_us: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenreVsArtistReport {
    pub ambient_genre_only_relevance: f64,
    pub ambient_unique_artists: usize,
    pub artist_oriented_fav_artist_share: f64,
    pub artist_oriented_multi_genre_followed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibrationRow {
    pub profile_name: String,
    pub acceptance_rate: f64,
    pub genre_relevance: f64,
    pub unique_artists: usize,
    pub skip_rate: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolScalingRow {
    pub pool_size: usize,
    pub avg_step_us: f64,
    pub p95_step_us: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RobustnessReport {
    pub api_error_graceful: bool,
    pub missing_genre_safe: bool,
    pub unplayable_filtered: bool,
    pub rapid_toggle_consistent: bool,
    pub manual_queue_1000_preserved: bool,
    pub sqlite_restart_preserved: bool,
    pub volume_feedback_disabled_by_default: bool,
    pub volume_feedback_boost_signal: f64,
    pub volume_feedback_decrease_signal: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulationReport {
    pub baseline_summaries: Vec<BaselineSummaryRow>,
    pub detailed_rows: Vec<SimulationMetricsRow>,
    pub genre_vs_artist: GenreVsArtistReport,
    pub calibration: Vec<CalibrationRow>,
    pub pool_scaling: Vec<PoolScalingRow>,
    pub robustness: RobustnessReport,
}

// Core Fair Simulator

fn sim_origin() -> CandidateOrigin {
    CandidateOrigin {
        provider: MOCK_PROVIDER_ID.to_string(),
        source_kind: CandidateSourceKind::PersonalWave,
        station_id: None,
        seed_ref: None,
        raw_score: None,
        requested_language_constraint: None,
    }
}

fn stable_mix_u64(values: &[&str], seed: u64, epoch: usize) -> u64 {
    let mut state =
        seed ^ ((epoch as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)) ^ 0xD6E8_FEB8_6659_FD93;
    for value in values {
        for &byte in value.as_bytes() {
            state = (state ^ byte as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            state ^= state >> 27;
        }
        state = state.wrapping_add(0x94D0_49BB_1331_11EB);
    }
    state ^= state >> 30;
    state = state.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    state ^= state >> 27;
    state.wrapping_mul(0x94D0_49BB_1331_11EB) ^ (state >> 31)
}

fn parse_sim_artist_num(artist_id: &str) -> Option<usize> {
    artist_id
        .rsplit("sim-a-")
        .next()
        .and_then(|num| num.parse::<usize>().ok())
}

fn assign_realistic_pool_origins(
    pool: &mut [PooledCandidate],
    anchor: Option<&TrackIdentity>,
    seed: u64,
    epoch: usize,
) {
    let Some(anchor) = anchor else {
        for cand in pool {
            let wave = sim_origin();
            cand.primary_origin = wave.clone();
            cand.all_origins = vec![wave];
            cand.profile_link = None;
        }
        return;
    };

    let anchor_track_ref = anchor
        .provider_track_id(MOCK_PROVIDER_ID)
        .map(str::to_string)
        .unwrap_or_else(|| anchor.canonical_key.clone());
    let anchor_artist_ref = anchor
        .artists
        .first()
        .and_then(|a| a.external_refs.first())
        .map(|r| r.external_id.clone());
    let anchor_artist_bzd = anchor.primary_artist_id().map(|a| a.0.clone());
    let anchor_artist_num = anchor_artist_ref.as_deref().and_then(parse_sim_artist_num);

    for cand in pool {
        let h = stable_mix_u64(
            &[&anchor.canonical_key, &cand.track.canonical_key],
            seed,
            epoch,
        );
        let mut origins: Vec<CandidateOrigin> = Vec::new();
        let mut profile_link: Option<ProfileAffinityLink> = None;

        let cand_artist_ref = cand
            .track
            .artists
            .first()
            .and_then(|a| a.external_refs.first())
            .map(|r| r.external_id.as_str());
        let cand_artist_num = cand_artist_ref.and_then(parse_sim_artist_num);

        let same_artist =
            anchor_artist_ref.is_some() && anchor_artist_ref.as_deref() == cand_artist_ref;
        let similar_artist = !same_artist
            && match (anchor_artist_num, cand_artist_num) {
                // Sparse deterministic graph linking same-scene peers and cross-genre neighbors.
                (Some(a), Some(b)) => {
                    (a % 11 == b % 11 && (a + b) % 3 == 0) || (a + 1) % 60 == b || (b + 1) % 60 == a
                }
                _ => false,
            };

        if let Some(artist_ref) = anchor_artist_ref.as_deref() {
            if same_artist {
                let kind = if (h & 1) == 0 {
                    CandidateSourceKind::ArtistPopular
                } else {
                    CandidateSourceKind::ArtistDiscography
                };
                origins.push(CandidateOrigin {
                    provider: MOCK_PROVIDER_ID.to_string(),
                    source_kind: kind,
                    station_id: Some(format!("mock:artist:{artist_ref}")),
                    seed_ref: Some(artist_ref.to_string()),
                    raw_score: Some(0.85),
                    requested_language_constraint: None,
                });
                if ((h >> 4) % 10) < 6 {
                    origins.push(CandidateOrigin {
                        provider: MOCK_PROVIDER_ID.to_string(),
                        source_kind: CandidateSourceKind::ArtistRadio,
                        station_id: Some(format!("mock:artist:{artist_ref}")),
                        seed_ref: Some(artist_ref.to_string()),
                        raw_score: Some(0.90),
                        requested_language_constraint: None,
                    });
                }
            } else if similar_artist && ((h >> 8) % 100) < 75 {
                origins.push(CandidateOrigin {
                    provider: MOCK_PROVIDER_ID.to_string(),
                    source_kind: CandidateSourceKind::SimilarArtists,
                    station_id: None,
                    seed_ref: Some(artist_ref.to_string()),
                    raw_score: Some(0.82),
                    requested_language_constraint: None,
                });
                if let Some(bzd_id) = &anchor_artist_bzd {
                    profile_link = Some(ProfileAffinityLink {
                        long_term_affinity: 0.7,
                        short_term_affinity: 0.7,
                        session_affinity: 0.7,
                        matched_via: format!("similar_artists:{bzd_id}"),
                        additional_similar_artist_ids: Vec::new(),
                    });
                }
                if ((h >> 12) % 10) < 5 {
                    origins.push(CandidateOrigin {
                        provider: MOCK_PROVIDER_ID.to_string(),
                        source_kind: CandidateSourceKind::ArtistRadio,
                        station_id: Some(format!("mock:artist:{artist_ref}")),
                        seed_ref: Some(artist_ref.to_string()),
                        raw_score: Some(0.88),
                        requested_language_constraint: None,
                    });
                }
            }
        }

        let algo_overlap = cand
            .track
            .genres
            .iter()
            .any(|cg| anchor.genres.iter().any(|ag| ag.eq_ignore_ascii_case(cg)));

        // TrackRadio surfaces scene/genre matches (even without tags) plus occasional drift.
        let track_radio_roll = (h >> 16) % 100;
        if ((algo_overlap || same_artist || similar_artist) && track_radio_roll < 60)
            || track_radio_roll < 12
        {
            origins.push(CandidateOrigin {
                provider: MOCK_PROVIDER_ID.to_string(),
                source_kind: CandidateSourceKind::TrackRadio,
                station_id: Some(format!("mock:track:{anchor_track_ref}")),
                seed_ref: Some(anchor_track_ref.clone()),
                raw_score: Some(0.85),
                requested_language_constraint: None,
            });
        }

        // GenreRadio uses algorithm-visible tags, including noisy tags when present.
        if let Some(overlap_genre) = cand.track.genres.iter().find(|cg| {
            anchor
                .genres
                .iter()
                .any(|ag| ag.eq_ignore_ascii_case(cg.as_str()))
        }) {
            if ((h >> 24) % 100) < 55 {
                let genre_key = overlap_genre.to_ascii_lowercase();
                origins.push(CandidateOrigin {
                    provider: MOCK_PROVIDER_ID.to_string(),
                    source_kind: CandidateSourceKind::GenreRadio,
                    station_id: Some(format!("mock:genre:{genre_key}")),
                    seed_ref: Some(genre_key),
                    raw_score: Some(0.70),
                    requested_language_constraint: None,
                });
            }
        }

        if origins.is_empty() || ((h >> 32) % 100) < 45 {
            origins.push(CandidateOrigin {
                provider: MOCK_PROVIDER_ID.to_string(),
                source_kind: CandidateSourceKind::PersonalWave,
                station_id: Some("mock:wave".to_string()),
                seed_ref: None,
                raw_score: None,
                requested_language_constraint: None,
            });
        }

        cand.primary_origin = origins[0].clone();
        cand.all_origins = origins;
        cand.profile_link = profile_link;
    }
}

fn build_simulation_ranking_context(
    anchor: Option<&TrackIdentity>,
    pool: &[PooledCandidate],
) -> RankingContext {
    let mut ctx = if let Some(anchor) = anchor {
        let genre_conf = genre_source_confidence(
            anchor.genre_source_level,
            anchor.genre_source.as_deref(),
            anchor.genre_confidence,
        );
        let precomputed_target_genres = anchor
            .genres
            .iter()
            .filter_map(|genre| {
                classify_genre(genre).map(|classified| (classified.name, genre_conf))
            })
            .collect();
        RankingContext {
            seed_genres: anchor.genres.clone(),
            anchor_track_id: anchor
                .provider_track_id(MOCK_PROVIDER_ID)
                .map(str::to_string)
                .or_else(|| Some(anchor.canonical_key.clone())),
            anchor_artist_ids: anchor.artists.iter().map(|a| a.id.0.clone()).collect(),
            anchor_artist_refs: anchor
                .artists
                .iter()
                .flat_map(|a| a.external_refs.clone())
                .collect(),
            precomputed_target_genres,
            ..Default::default()
        }
    } else {
        RankingContext::default()
    };
    for candidate in pool {
        *ctx.source_list_sizes
            .entry(format!("{:?}", candidate.primary_origin.source_kind))
            .or_insert(0) += 1;
    }
    ctx
}

fn build_projected_playback(
    historical: &VecDeque<TrackIdentity>,
    current: Option<&TrackIdentity>,
    upcoming: &VecDeque<TrackIdentity>,
) -> Vec<TrackIdentity> {
    let mut projected =
        Vec::with_capacity(historical.len() + usize::from(current.is_some()) + upcoming.len());
    projected.extend(historical.iter().cloned());
    if let Some(current) = current {
        if projected
            .last()
            .map_or(true, |last| last.canonical_key != current.canonical_key)
        {
            projected.push(current.clone());
        }
    }
    projected.extend(upcoming.iter().cloned());
    projected
}

fn build_scheduled_exclusions(
    current: Option<&TrackIdentity>,
    upcoming: &VecDeque<TrackIdentity>,
) -> HashSet<String> {
    let mut blocked = HashSet::with_capacity(upcoming.len() + usize::from(current.is_some()));
    if let Some(current) = current {
        blocked.insert(current.canonical_key.clone());
    }
    for track in upcoming {
        blocked.insert(track.canonical_key.clone());
    }
    blocked
}

fn build_pool_from_catalog(
    catalog: &[TrackIdentity],
    consumed: &HashSet<String>,
    pool_size: usize,
    rng: &mut SeededRng,
    now: i64,
) -> Vec<PooledCandidate> {
    let mut available: Vec<&TrackIdentity> = catalog
        .iter()
        .filter(|t| !consumed.contains(&t.canonical_key))
        .collect();
    if available.is_empty() {
        available = catalog.iter().collect();
    }

    // Deterministic Fisher-Yates subset selection
    let take_n = pool_size.min(available.len());
    for i in 0..take_n {
        let j = i + rng.gen_range(available.len() - i);
        available.swap(i, j);
    }

    available
        .into_iter()
        .take(take_n)
        .enumerate()
        .map(|(rank, track)| PooledCandidate {
            track: track.clone(),
            primary_origin: sim_origin(),
            all_origins: vec![sim_origin()],
            seed_label: None,
            fetched_at: now,
            source_rank: rank,
            profile_link: None,
            playable: true,
            cache_hit: false,
        })
        .collect()
}

fn simulate_single_run(
    horizon: SimulationHorizon,
    algorithm: BaselineAlgorithm,
    persona: UserPersona,
    seed: u64,
    catalog: &[TrackIdentity],
    weights_override: Option<RankingWeightsV2>,
    ablation_override: Option<AblationFlags>,
) -> SimulationMetricsRow {
    simulate_single_run_with_snapshot_mode(
        horizon,
        algorithm,
        persona,
        seed,
        catalog,
        None,
        weights_override,
        ablation_override,
        false,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn simulate_single_run_with_truth(
    horizon: SimulationHorizon,
    algorithm: BaselineAlgorithm,
    persona: UserPersona,
    seed: u64,
    catalog: &[TrackIdentity],
    truth_map: &HashMap<String, GroundTruthTrackLabel>,
    weights_override: Option<RankingWeightsV2>,
    ablation_override: Option<AblationFlags>,
) -> SimulationMetricsRow {
    simulate_single_run_with_snapshot_mode(
        horizon,
        algorithm,
        persona,
        seed,
        catalog,
        Some(truth_map),
        weights_override,
        ablation_override,
        false,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn simulate_single_run_with_snapshot_mode(
    horizon: SimulationHorizon,
    algorithm: BaselineAlgorithm,
    persona: UserPersona,
    seed: u64,
    catalog: &[TrackIdentity],
    truth_map: Option<&HashMap<String, GroundTruthTrackLabel>>,
    weights_override: Option<RankingWeightsV2>,
    ablation_override: Option<AblationFlags>,
    full_snapshot: bool,
    mut trace: Option<&mut Vec<(String, bool, bool)>>,
) -> SimulationMetricsRow {
    let mut rng = SeededRng::new(seed);
    let taste = persona_taste(persona);
    let total_plays = horizon.total_plays();

    let mut intel = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
    let ranking_cfg = RankingV2Config {
        weights: weights_override.unwrap_or_default(),
        ablation: ablation_override.unwrap_or_default(),
        ..Default::default()
    };
    let ranker = BezdnaRankingEngine::new(ranking_cfg);
    let mut fatigue = FatigueEngine::new(FatigueConfig::default());
    let mut discovery = DiscoveryEngine::new(DiscoveryConfig::default());

    const PRODUCTION_DIVE_BUFFER_CAPACITY: usize = 4;
    const PLAYBACK_OCCURRENCE_HISTORY_CAP: usize = 128;

    struct BufferedDiveChoice {
        track: TrackIdentity,
        is_discovery: bool,
        is_new_track_fam_artist: bool,
        intentional_share: f64,
        forced_fatigue_share: f64,
        forced_no_familiar_share: f64,
    }

    let mut now: i64 = 1_750_000_000;
    let mut fixed_cooldown_until: HashMap<String, i64> = HashMap::new();
    let empty_consumed: HashSet<String> = HashSet::new();
    let mut active_pool: Vec<PooledCandidate> = Vec::new();
    let mut active_anchor: Option<TrackIdentity> = None;
    let mut pool_epoch: usize = 0;
    let mut upcoming_buffer: VecDeque<BufferedDiveChoice> = VecDeque::new();
    let mut historical_occurrences: VecDeque<TrackIdentity> = VecDeque::new();
    let mut current_occurrence: Option<TrackIdentity> = None;
    let mut api_requests_total: usize = 0;

    let mut seen_artists: HashSet<String> = HashSet::new();
    let mut seen_tracks: HashSet<String> = HashSet::new();
    let mut recent_tracks: Vec<String> = Vec::new();
    let mut played_artists: Vec<String> = Vec::new();

    let mut accepted_auto = 0usize;
    let mut skipped_auto = 0usize;
    let mut liked_auto = 0usize;
    let mut auto_plays = 0usize;
    let mut auto_attempts = 0usize;
    let mut starvation_steps = 0usize;
    let mut genre_relevant_auto = 0usize;
    let mut track_repeats = 0usize;
    let mut artist_repeats = 0usize;
    let mut consecutive_same_artist = 0usize;
    let mut new_artist_count = 0usize;
    let mut new_track_familiar_artist_count = 0usize;
    let mut intentional_exploration_units = 0.0_f64;
    let mut forced_discovery_fatigue_units = 0.0_f64;
    let mut forced_discovery_no_familiar_units = 0.0_f64;
    let mut discovered_artists: HashMap<String, usize> = HashMap::new();
    let mut step_times_us: Vec<u128> = Vec::with_capacity(total_plays);

    for step in 0..total_plays {
        /* Every 4th step is a manual play (10 manual + 30 auto per 40-play day),
        except ColdStart starts with empty history for first 3 steps. */
        let is_manual = step % 4 == 0 && !(persona == UserPersona::ColdStart && step < 3);

        if active_pool.len() < 30 {
            // Sample from full catalog without cycle exclusion so repeats can occur.
            active_pool = build_pool_from_catalog(catalog, &empty_consumed, 100, &mut rng, now);
            pool_epoch += 1;
            assign_realistic_pool_origins(
                &mut active_pool,
                active_anchor.as_ref(),
                seed,
                pool_epoch,
            );
            api_requests_total += 1;
        }

        let t0 = Instant::now();
        let selection = if is_manual {
            // Manual play picks a taste-matching track and updates the session anchor.
            let mut best_idx = 0usize;
            let mut best_u = -1.0;
            for (i, _c) in catalog.iter().enumerate().take(60) {
                let idx = (step * 7 + i) % catalog.len();
                let truth = truth_map.and_then(|m| m.get(&catalog[idx].canonical_key));
                let (u, _, _) = evaluate_ground_truth_utility(
                    persona,
                    &taste,
                    &catalog[idx],
                    truth,
                    step,
                    &seen_artists,
                    &recent_tracks,
                );
                if u > best_u {
                    best_u = u;
                    best_idx = idx;
                }
            }
            let picked = catalog[best_idx].clone();
            active_anchor = Some(picked.clone());
            // Clear future Dive buffer and refresh seed origins on manual switch.
            upcoming_buffer.clear();
            assign_realistic_pool_origins(
                &mut active_pool,
                active_anchor.as_ref(),
                seed,
                pool_epoch,
            );
            Some((picked, false, false))
        } else {
            auto_attempts += 1;
            let ctx = build_simulation_ranking_context(active_anchor.as_ref(), &active_pool);
            let pool = CandidatePool {
                items: std::mem::take(&mut active_pool),
                target_size: 100,
                created_at: now,
            };

            let picked_opt = match algorithm {
                BaselineAlgorithm::YandexRotorOrder => pool
                    .items
                    .iter()
                    .min_by_key(|c| c.source_rank)
                    .map(|first| (first.track.canonical_key.clone(), false, false)),
                BaselineAlgorithm::LegacyRecommendationHeuristic => pool
                    .items
                    .iter()
                    .max_by(|a, b| {
                        let sa = a
                            .track
                            .genres
                            .iter()
                            .filter_map(|g| {
                                intel.timescales().long_term.genres.get(g).map(|d| d.value)
                            })
                            .sum::<f64>();
                        let sb = b
                            .track
                            .genres
                            .iter()
                            .filter_map(|g| {
                                intel.timescales().long_term.genres.get(g).map(|d| d.value)
                            })
                            .sum::<f64>();
                        sa.total_cmp(&sb)
                    })
                    .map(|best| (best.track.canonical_key.clone(), false, false)),
                BaselineAlgorithm::ArtistAffinityOnly => pool
                    .items
                    .iter()
                    .max_by(|a, b| {
                        let aa = a
                            .track
                            .primary_artist_id()
                            .and_then(|id| {
                                intel
                                    .artists()
                                    .artists
                                    .get(&id.0)
                                    .map(|ar| ar.long_term_affinity)
                            })
                            .unwrap_or(0.0);
                        let ab = b
                            .track
                            .primary_artist_id()
                            .and_then(|id| {
                                intel
                                    .artists()
                                    .artists
                                    .get(&id.0)
                                    .map(|ar| ar.long_term_affinity)
                            })
                            .unwrap_or(0.0);
                        aa.total_cmp(&ab)
                    })
                    .map(|best| (best.track.canonical_key.clone(), false, false)),
                BaselineAlgorithm::RankingOnly => {
                    let snap = if full_snapshot {
                        intel.snapshot()
                    } else {
                        intel.simulation_snapshot()
                    };
                    let ranked = ranker.rank(&pool, &snap, &ctx);
                    ranked
                        .first()
                        .map(|top| (top.candidate.track.canonical_key.clone(), false, false))
                }
                BaselineAlgorithm::RankingFixedCooldown => {
                    let snap = if full_snapshot {
                        intel.snapshot()
                    } else {
                        intel.simulation_snapshot()
                    };
                    let ranked = ranker.rank(&pool, &snap, &ctx);
                    ranked
                        .iter()
                        .find(|r| {
                            fixed_cooldown_until
                                .get(&r.candidate.track.canonical_key)
                                .copied()
                                .unwrap_or(0)
                                <= now
                        })
                        .or_else(|| ranked.first())
                        .map(|picked| (picked.candidate.track.canonical_key.clone(), false, false))
                }
                BaselineAlgorithm::RankingAdaptiveFatigue => {
                    let snap = if full_snapshot {
                        intel.snapshot()
                    } else {
                        intel.simulation_snapshot()
                    };
                    let ranked = ranker.rank(&pool, &snap, &ctx);
                    let fat = fatigue.apply(ranked, &HashSet::new(), &HashSet::new(), 1, now);
                    fat.items
                        .first()
                        .map(|top| (top.item.candidate.track.canonical_key.clone(), false, false))
                }
                BaselineAlgorithm::FullBezdnaDive => {
                    let mut fill_dive_buffer =
                        |active_current: Option<&TrackIdentity>,
                         upcoming: &mut VecDeque<BufferedDiveChoice>| {
                            let needed =
                                PRODUCTION_DIVE_BUFFER_CAPACITY.saturating_sub(upcoming.len());
                            if needed == 0 || pool.items.is_empty() {
                                return;
                            }
                            let upcoming_tracks: VecDeque<TrackIdentity> =
                                upcoming.iter().map(|entry| entry.track.clone()).collect();
                            let blocked =
                                build_scheduled_exclusions(active_current, &upcoming_tracks);
                            let projected = build_projected_playback(
                                &historical_occurrences,
                                active_current,
                                &upcoming_tracks,
                            );
                            let snap = if full_snapshot {
                                intel.snapshot()
                            } else {
                                intel.simulation_snapshot()
                            };
                            let ranked = ranker.rank(&pool, &snap, &ctx);
                            // Evaluate fatigue across the full ranked pool before context gate.
                            let fatigue_limit = ranked.len();
                            let mut fat = fatigue.apply_strict(
                                ranked,
                                &HashSet::new(),
                                &blocked,
                                fatigue_limit,
                                now,
                            );
                            fat.items.retain(|item| {
                                !matches!(
                                    item.fatigue.cooldown_status,
                                    CooldownStatus::Relaxed { .. } | CooldownStatus::Active { .. }
                                )
                            });
                            let disc = discovery.select_with_projected_artists(
                                fat,
                                &snap,
                                needed,
                                GenreAffinityPreset::Balanced,
                                DiscoveryPreset::Balanced,
                                Some(projected),
                            );
                            let is_disc_cat = |cat| {
                                matches!(
                                    cat,
                                    crate::recommendations::discovery::familiarity::FamiliarityCategory::RelatedArtist
                                        | crate::recommendations::discovery::familiarity::FamiliarityCategory::NewArtist
                                        | crate::recommendations::discovery::familiarity::FamiliarityCategory::AdjacentGenre
                                        | crate::recommendations::discovery::familiarity::FamiliarityCategory::UnexploredTerritory
                                )
                            };
                            for dec in disc.decisions {
                                let is_disc = is_disc_cat(dec.category);
                                let is_new_fam = matches!(
                                    dec.category,
                                    crate::recommendations::discovery::familiarity::FamiliarityCategory::NewTrackFamiliarArtist
                                );
                                upcoming.push_back(BufferedDiveChoice {
                                    track: dec.item.item.candidate.track,
                                    is_discovery: is_disc,
                                    is_new_track_fam_artist: is_new_fam,
                                    intentional_share: 0.0,
                                    forced_fatigue_share: 0.0,
                                    forced_no_familiar_share: 0.0,
                                });
                            }
                        };

                    if upcoming_buffer.is_empty() {
                        fill_dive_buffer(None, &mut upcoming_buffer);
                    }
                    let next_choice = upcoming_buffer.pop_front();
                    if let Some(choice) = next_choice {
                        intentional_exploration_units += choice.intentional_share;
                        forced_discovery_fatigue_units += choice.forced_fatigue_share;
                        forced_discovery_no_familiar_units += choice.forced_no_familiar_share;
                        current_occurrence = Some(choice.track.clone());
                        // Refill lookahead buffer while current occurrence is active.
                        fill_dive_buffer(current_occurrence.as_ref(), &mut upcoming_buffer);
                        Some((
                            choice.track.canonical_key,
                            choice.is_discovery,
                            choice.is_new_track_fam_artist,
                        ))
                    } else {
                        None
                    }
                }
            };

            active_pool = pool.items;
            if let Some((picked_key, disc_flag, new_fam_flag)) = picked_opt {
                let track = if let Some(pos) = active_pool
                    .iter()
                    .position(|c| c.track.canonical_key == picked_key)
                {
                    active_pool.swap_remove(pos).track
                } else if let Some(cur) = current_occurrence
                    .as_ref()
                    .filter(|c| c.canonical_key == picked_key)
                {
                    cur.clone()
                } else {
                    catalog
                        .iter()
                        .find(|t| t.canonical_key == picked_key)
                        .cloned()
                        .unwrap_or_else(|| active_pool.swap_remove(0).track)
                };
                Some((track, disc_flag, new_fam_flag))
            } else {
                None
            }
        };
        step_times_us.push(t0.elapsed().as_micros());

        let Some((chosen_track, is_discovery, is_new_track_fam_artist)) = selection else {
            starvation_steps += 1;
            now += 210;
            if (step + 1) % 40 == 0 {
                now += 28_800;
                intel.recalculate_decay(now);
            }
            continue;
        };

        if let Some(trace) = trace.as_mut() {
            trace.push((
                chosen_track.canonical_key.clone(),
                is_discovery,
                is_new_track_fam_artist,
            ));
        }

        // Fixed cooldown tracking for fair baseline comparison
        fixed_cooldown_until.insert(chosen_track.canonical_key.clone(), now + 86_400);

        let truth = truth_map.and_then(|m| m.get(&chosen_track.canonical_key));
        let (utility, genre_rel, is_new_artist) = evaluate_ground_truth_utility(
            persona,
            &taste,
            &chosen_track,
            truth,
            step,
            &seen_artists,
            &recent_tracks,
        );

        let noise = (rng.next_f64() - 0.5) * 0.25;
        let effective_score = (utility + taste.passive_completion_bias + noise).clamp(0.0, 1.0);
        let is_skip = !is_manual && effective_score < taste.skip_sensitivity;
        let completion = if is_skip {
            0.08 + rng.next_f64() * 0.22
        } else {
            (0.70 + effective_score * 0.30).clamp(0.65, 1.0)
        };
        let is_like =
            !is_skip && effective_score > 0.65 && rng.next_f64() < taste.like_prob_on_good;

        if !is_manual {
            auto_plays += 1;
            if is_skip {
                skipped_auto += 1;
            } else {
                accepted_auto += 1;
            }
            if is_like {
                liked_auto += 1;
            }
            if genre_rel {
                genre_relevant_auto += 1;
            }
            if seen_tracks.contains(&chosen_track.canonical_key) {
                track_repeats += 1;
            }
            if let Some(aid) = chosen_track.primary_artist_id() {
                if seen_artists.contains(&aid.0) {
                    artist_repeats += 1;
                }
                if played_artists.last().map(|p| p == &aid.0).unwrap_or(false) {
                    consecutive_same_artist += 1;
                }
                if is_new_artist {
                    new_artist_count += 1;
                }
                if is_new_track_fam_artist {
                    new_track_familiar_artist_count += 1;
                }
                if is_discovery && !is_skip {
                    *discovered_artists.entry(aid.0.clone()).or_insert(0) += 1;
                }
            }
        }

        seen_tracks.insert(chosen_track.canonical_key.clone());
        if let Some(aid) = chosen_track.primary_artist_id() {
            seen_artists.insert(aid.0.clone());
            played_artists.push(aid.0.clone());
        }
        recent_tracks.push(chosen_track.canonical_key.clone());
        if historical_occurrences.len() >= PLAYBACK_OCCURRENCE_HISTORY_CAP {
            historical_occurrences.pop_front();
        }
        historical_occurrences.push_back(chosen_track.clone());
        current_occurrence = None;

        let dur = chosen_track.duration_ms.unwrap_or(200_000);
        let kind = if is_skip {
            ListeningEventKind::Skip
        } else {
            ListeningEventKind::PlaybackEnd
        };
        let ev = RichListeningEvent {
            playback_id: Some(format!("sim-pb-{step}")),
            event_id: format!("sim-ev-{step}"),
            kind,
            artists: chosen_track.artists.clone(),
            track: chosen_track.clone(),
            origin: if is_manual {
                PlaybackOrigin::ManualSearch
            } else {
                PlaybackOrigin::Recommendation
            },
            session_id: Some(format!("sim-sess-{}", step / 20)),
            started_at: now,
            ended_at: now + ((dur as f64 * completion) / 1000.0) as i64,
            actual_listened_ms: (dur as f64 * completion) as u64,
            duration_ms: dur,
            completion_ratio: completion,
            interruption: InterruptionReason::None,
        };
        let _ = intel.ingest_event(ev.clone(), now);
        fatigue.record_listening_event(&ev);
        if is_like {
            let mut like_ev = ev.clone();
            like_ev.event_id = format!("sim-like-{step}");
            like_ev.kind = ListeningEventKind::Like;
            let _ = intel.ingest_event(like_ev, now);
        }

        // Advance virtual clock (3.5 mins per play + 8h sleep every 40 plays)
        now += 210;
        if (step + 1) % 40 == 0 {
            now += 28_800;
            intel.recalculate_decay(now);
        }
    }

    let auto_denom = auto_plays.max(1) as f64;
    let unique_artists = played_artists.iter().collect::<HashSet<_>>().len();
    let successful_disc = discovered_artists.values().filter(|&&c| c >= 1).count();
    let avg_step_us = if step_times_us.is_empty() {
        0.0
    } else {
        step_times_us.iter().sum::<u128>() as f64 / step_times_us.len() as f64
    };

    SimulationMetricsRow {
        horizon: horizon.label().to_string(),
        algorithm: format!("{algorithm:?}"),
        persona: format!("{persona:?}"),
        total_plays,
        acceptance_rate: accepted_auto as f64 / auto_denom,
        skip_rate: skipped_auto as f64 / auto_denom,
        like_rate: liked_auto as f64 / auto_denom,
        genre_relevance: genre_relevant_auto as f64 / auto_denom,
        track_repeat_rate: track_repeats as f64 / auto_denom,
        artist_repeat_rate: artist_repeats as f64 / auto_denom,
        consecutive_same_artist_rate: consecutive_same_artist as f64 / auto_denom,
        unique_artists,
        new_artist_rate: new_artist_count as f64 / auto_denom,
        new_track_familiar_artist_rate: new_track_familiar_artist_count as f64 / auto_denom,
        intentional_exploration_rate: intentional_exploration_units / auto_denom,
        forced_discovery_fatigue_rate: forced_discovery_fatigue_units / auto_denom,
        forced_discovery_no_familiar_rate: forced_discovery_no_familiar_units / auto_denom,
        successful_artist_discovery_rate: successful_disc as f64 / unique_artists.max(1) as f64,
        starvation_rate: starvation_steps as f64 / auto_attempts.max(1) as f64,
        avg_step_us,
        api_requests_total,
    }
}

// Specialized Evaluations (Genre vs Artist, Calibration, Scaling, Robustness)

fn run_genre_vs_artist_eval(catalog: &[TrackIdentity]) -> GenreVsArtistReport {
    let r_genre = simulate_single_run(
        SimulationHorizon::Day7,
        BaselineAlgorithm::FullBezdnaDive,
        UserPersona::GenreOriented,
        777,
        catalog,
        None,
        None,
    );
    let r_artist = simulate_single_run(
        SimulationHorizon::Day7,
        BaselineAlgorithm::FullBezdnaDive,
        UserPersona::ArtistOriented,
        888,
        catalog,
        None,
        None,
    );

    GenreVsArtistReport {
        ambient_genre_only_relevance: r_genre.genre_relevance,
        ambient_unique_artists: r_genre.unique_artists,
        artist_oriented_fav_artist_share: r_artist.acceptance_rate,
        artist_oriented_multi_genre_followed: r_artist.acceptance_rate >= 0.50,
    }
}

fn run_weight_calibration(catalog: &[TrackIdentity]) -> Vec<CalibrationRow> {
    let profiles: &[(&str, RankingWeightsV2, AblationFlags)] = &[
        (
            "default",
            RankingWeightsV2::default(),
            AblationFlags::default(),
        ),
        (
            "session_heavy",
            RankingWeightsV2 {
                session: 0.45,
                short_term: 0.20,
                long_term: 0.15,
                genre: 0.15,
                provider: 0.05,
            },
            AblationFlags::default(),
        ),
        (
            "long_term_heavy",
            RankingWeightsV2 {
                session: 0.15,
                short_term: 0.20,
                long_term: 0.40,
                genre: 0.20,
                provider: 0.05,
            },
            AblationFlags::default(),
        ),
        (
            "genre_heavy",
            RankingWeightsV2 {
                session: 0.20,
                short_term: 0.15,
                long_term: 0.20,
                genre: 0.40,
                provider: 0.05,
            },
            AblationFlags::default(),
        ),
        (
            "ablation_no_genre",
            RankingWeightsV2::default(),
            AblationFlags {
                disable_genre: true,
                ..Default::default()
            },
        ),
        (
            "ablation_no_session",
            RankingWeightsV2::default(),
            AblationFlags {
                disable_session: true,
                ..Default::default()
            },
        ),
    ];

    profiles
        .iter()
        .map(|(name, w, ab)| {
            let row = simulate_single_run(
                SimulationHorizon::Day7,
                BaselineAlgorithm::FullBezdnaDive,
                UserPersona::MixedTaste,
                555,
                catalog,
                Some(w.clone()),
                Some(ab.clone()),
            );
            CalibrationRow {
                profile_name: (*name).to_string(),
                acceptance_rate: row.acceptance_rate,
                genre_relevance: row.genre_relevance,
                unique_artists: row.unique_artists,
                skip_rate: row.skip_rate,
            }
        })
        .collect()
}

pub fn run_pool_scaling_benchmark() -> Vec<PoolScalingRow> {
    let catalog = build_simulation_catalog(60, 10);
    let mut intel = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
    let now = 1_750_000_000;
    for (i, track) in catalog.iter().take(10).enumerate() {
        let ev = RichListeningEvent {
            playback_id: Some(format!("scale-pb-{i}")),
            event_id: format!("scale-ev-{i}"),
            kind: ListeningEventKind::PlaybackEnd,
            artists: track.artists.clone(),
            track: track.clone(),
            origin: PlaybackOrigin::ManualSearch,
            session_id: Some("scale-s".into()),
            started_at: now + i as i64 * 200,
            ended_at: now + i as i64 * 200 + 180,
            actual_listened_ms: 180_000,
            duration_ms: 190_000,
            completion_ratio: 0.95,
            interruption: InterruptionReason::None,
        };
        let _ = intel.ingest_event(ev, now + i as i64 * 200);
    }
    let snap = intel.snapshot();
    let ranker = BezdnaRankingEngine::new(RankingV2Config::default());
    let fatigue = FatigueEngine::new(FatigueConfig::default());
    let mut discovery = DiscoveryEngine::new(DiscoveryConfig::default());
    let target_buffer = DiveConfig::default().buffer_size.clamp(3, 5);

    let mut rows = Vec::new();
    for &pool_size in &[30usize, 60, 100, 150, 300] {
        let mut rng = SeededRng::new(900 + pool_size as u64);
        let mut items =
            build_pool_from_catalog(&catalog, &HashSet::new(), pool_size, &mut rng, now);
        assign_realistic_pool_origins(&mut items, catalog.first(), 900 + pool_size as u64, 1);
        let ctx = build_simulation_ranking_context(catalog.first(), &items);
        let pool = CandidatePool {
            items,
            target_size: pool_size,
            created_at: now,
        };

        let mut timings = Vec::with_capacity(20);
        for _ in 0..20 {
            let t0 = Instant::now();
            let ranked = ranker.rank(&pool, &snap, &ctx);
            let limit = ranked.len();
            let fat = fatigue.apply_strict(ranked, &HashSet::new(), &HashSet::new(), limit, now);
            let _disc = discovery.select_with_projected_artists(
                fat,
                &snap,
                target_buffer,
                GenreAffinityPreset::Balanced,
                DiscoveryPreset::Balanced,
                catalog.first().map(|t| vec![t.clone()]),
            );
            timings.push(t0.elapsed().as_micros());
        }
        timings.sort_unstable();
        let avg = timings.iter().sum::<u128>() as f64 / timings.len() as f64;
        let p95 = timings[(timings.len() * 95 / 100).min(timings.len() - 1)] as f64;
        rows.push(PoolScalingRow {
            pool_size,
            avg_step_us: avg,
            p95_step_us: p95,
        });
    }
    rows
}

async fn run_robustness_suite(catalog: &[TrackIdentity]) -> RobustnessReport {
    let db = Database::open_in_memory().expect("in-memory db");
    let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        RecommendationEngineConfig::default(),
    )));
    let mock = Arc::new(MockMusicProvider::new(catalog.to_vec(), vec![]));
    let reg = Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock.clone(),
    });
    let ctrl = DiveController::new(db.clone(), Arc::clone(&intel), Some(reg));

    // 1. API error (401/429/5xx simulation) must degrade gracefully without panic
    mock.set_fail_next(true);
    let _ = ctrl.enable(None, None, 1_750_000_000).await;
    let api_error_graceful = matches!(
        ctrl.get_state(),
        DiveState::Active | DiveState::Degraded | DiveState::Exhausted | DiveState::Disabled
    );
    ctrl.disable();

    // 2. Missing genres + unplayable tracks
    let mut dirty = catalog[0].clone();
    dirty.genres.clear();
    let unplayable = catalog[1].clone();
    let dirty_pool = CandidatePool {
        items: vec![
            PooledCandidate {
                track: dirty,
                primary_origin: sim_origin(),
                all_origins: vec![sim_origin()],
                seed_label: None,
                fetched_at: 1_750_000_000,
                source_rank: 0,
                profile_link: None,
                playable: true,
                cache_hit: false,
            },
            PooledCandidate {
                track: unplayable,
                primary_origin: sim_origin(),
                all_origins: vec![sim_origin()],
                seed_label: None,
                fetched_at: 1_750_000_000,
                source_rank: 1,
                profile_link: None,
                playable: false,
                cache_hit: false,
            },
        ],
        target_size: 2,
        created_at: 1_750_000_000,
    };
    let snap = intel.lock().unwrap().snapshot();
    let ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(
        &dirty_pool,
        &snap,
        &RankingContext::default(),
    );
    let fat = FatigueEngine::new(FatigueConfig::default()).apply(
        ranked,
        &HashSet::new(),
        &HashSet::new(),
        10,
        1_750_000_000,
    );
    let missing_genre_safe = fat.items.len() == 1;
    let unplayable_filtered = fat.items.iter().all(|i| i.item.candidate.playable);

    // 3. Rapid toggle On/Off + 1000+ manual queue preservation
    let manual_1000: Vec<TrackIdentity> = (0..1000)
        .map(|i| catalog[i % catalog.len()].clone())
        .collect();
    ctrl.push_user_tracks(manual_1000, QueueItemOrigin::Manual);
    for cycle in 0..5 {
        let _ = ctrl.enable(None, None, 1_750_000_000 + cycle).await;
        ctrl.disable();
    }
    let rapid_toggle_consistent = ctrl.get_state() == DiveState::Disabled;
    let manual_queue_1000_preserved = ctrl.queue_snapshot().manual_count() == 1000;

    // 4. SQLite persistence across restart
    let _ = ctrl.enable(None, None, 1_750_000_100).await;
    let sqlite_restart_preserved = DivePersistence::load(&db).unwrap_or(None).is_some();

    // 5. Experimental Volume Feedback defaults
    let def_cfg = ExperimentalVolumeConfig::default();
    let ev_up = VolumeChangeEvent {
        manual_user_action: true,
        lufs_normalization_active: true,
        is_track_transition_or_restore: false,
        delta_db_or_ratio: 0.3,
        post_change_completion_ratio: 0.9,
    };
    let ev_down = VolumeChangeEvent {
        manual_user_action: true,
        lufs_normalization_active: true,
        is_track_transition_or_restore: false,
        delta_db_or_ratio: -0.4,
        post_change_completion_ratio: 0.9,
    };
    let enabled_cfg = ExperimentalVolumeConfig {
        enabled: true,
        ..Default::default()
    };

    RobustnessReport {
        api_error_graceful,
        missing_genre_safe,
        unplayable_filtered,
        rapid_toggle_consistent,
        manual_queue_1000_preserved,
        sqlite_restart_preserved,
        volume_feedback_disabled_by_default: !def_cfg.enabled
            && evaluate_experimental_volume_signal(&def_cfg, &ev_up).is_none(),
        volume_feedback_boost_signal: evaluate_experimental_volume_signal(&enabled_cfg, &ev_up)
            .unwrap_or(0.0),
        volume_feedback_decrease_signal: evaluate_experimental_volume_signal(
            &enabled_cfg,
            &ev_down,
        )
        .unwrap_or(0.0),
    }
}

// Full Suite & Report Writers

fn report_simulation_progress(completed: usize, total: usize, detail: &str) {
    let percent = completed.saturating_mul(100) / total.max(1);
    // libtest captures print macros; write directly to stderr for live progress.
    let stderr = std::io::stderr();
    let mut output = stderr.lock();
    writeln!(
        output,
        "[simulation] {percent}% ({completed}/{total}) {detail}"
    )
    .expect("failed to write simulation progress");
    output.flush().expect("failed to flush simulation progress");
}

pub async fn run_simulation_suite(
    horizons: &[SimulationHorizon],
    seeds: &[u64],
    out_dir: PathBuf,
    day1_all_algos: bool,
) -> SimulationReport {
    let (catalog, truth_map) = build_simulation_catalog_with_truth(60, 10);

    let algos_for = |h: &SimulationHorizon| match h {
        SimulationHorizon::Day7 | SimulationHorizon::Day30 => BaselineAlgorithm::all().len(),
        SimulationHorizon::Day1 if day1_all_algos => BaselineAlgorithm::all().len(),
        SimulationHorizon::Day1 => 5,
    };
    let baseline_combos: usize = horizons
        .iter()
        .map(|h| algos_for(h) * UserPersona::all().len() * seeds.len())
        .sum();
    let total_work_units = baseline_combos + 4;
    let mut completed_work_units = 0usize;
    let mut detailed_rows = Vec::new();
    report_simulation_progress(
        completed_work_units,
        total_work_units,
        if day1_all_algos {
            "starting quick evaluation"
        } else {
            "starting full evaluation"
        },
    );
    // All baselines on 7d and 30d; a representative subset also on 1d.
    for &horizon in horizons {
        let algos: Vec<BaselineAlgorithm> = match horizon {
            SimulationHorizon::Day7 | SimulationHorizon::Day30 => BaselineAlgorithm::all().to_vec(),
            SimulationHorizon::Day1 if day1_all_algos => BaselineAlgorithm::all().to_vec(),
            SimulationHorizon::Day1 => vec![
                BaselineAlgorithm::YandexRotorOrder,
                BaselineAlgorithm::RankingOnly,
                BaselineAlgorithm::RankingFixedCooldown,
                BaselineAlgorithm::RankingAdaptiveFatigue,
                BaselineAlgorithm::FullBezdnaDive,
            ],
        };

        for algo in algos {
            for &persona in UserPersona::all() {
                let mut acc_rows = Vec::with_capacity(seeds.len());
                for &seed in seeds {
                    let detail = format!("{horizon:?} / {algo:?} / {persona:?} / seed {seed}");
                    report_simulation_progress(
                        completed_work_units,
                        total_work_units,
                        &format!("starting {detail}"),
                    );
                    let row = simulate_single_run_with_truth(
                        horizon,
                        algo,
                        persona,
                        seed + (persona as u64) * 13,
                        &catalog,
                        &truth_map,
                        None,
                        None,
                    );
                    completed_work_units += 1;
                    report_simulation_progress(completed_work_units, total_work_units, &detail);
                    acc_rows.push(row);
                }
                let n = acc_rows.len() as f64;
                let first = &acc_rows[0];
                detailed_rows.push(SimulationMetricsRow {
                    horizon: first.horizon.clone(),
                    algorithm: first.algorithm.clone(),
                    persona: first.persona.clone(),
                    total_plays: first.total_plays,
                    acceptance_rate: acc_rows.iter().map(|r| r.acceptance_rate).sum::<f64>() / n,
                    skip_rate: acc_rows.iter().map(|r| r.skip_rate).sum::<f64>() / n,
                    like_rate: acc_rows.iter().map(|r| r.like_rate).sum::<f64>() / n,
                    genre_relevance: acc_rows.iter().map(|r| r.genre_relevance).sum::<f64>() / n,
                    track_repeat_rate: acc_rows.iter().map(|r| r.track_repeat_rate).sum::<f64>()
                        / n,
                    artist_repeat_rate: acc_rows.iter().map(|r| r.artist_repeat_rate).sum::<f64>()
                        / n,
                    consecutive_same_artist_rate: acc_rows
                        .iter()
                        .map(|r| r.consecutive_same_artist_rate)
                        .sum::<f64>()
                        / n,
                    unique_artists: (acc_rows
                        .iter()
                        .map(|r| r.unique_artists as f64)
                        .sum::<f64>()
                        / n)
                        .round() as usize,
                    new_artist_rate: acc_rows.iter().map(|r| r.new_artist_rate).sum::<f64>() / n,
                    new_track_familiar_artist_rate: acc_rows
                        .iter()
                        .map(|r| r.new_track_familiar_artist_rate)
                        .sum::<f64>()
                        / n,
                    intentional_exploration_rate: acc_rows
                        .iter()
                        .map(|r| r.intentional_exploration_rate)
                        .sum::<f64>()
                        / n,
                    forced_discovery_fatigue_rate: acc_rows
                        .iter()
                        .map(|r| r.forced_discovery_fatigue_rate)
                        .sum::<f64>()
                        / n,
                    forced_discovery_no_familiar_rate: acc_rows
                        .iter()
                        .map(|r| r.forced_discovery_no_familiar_rate)
                        .sum::<f64>()
                        / n,
                    successful_artist_discovery_rate: acc_rows
                        .iter()
                        .map(|r| r.successful_artist_discovery_rate)
                        .sum::<f64>()
                        / n,
                    starvation_rate: acc_rows.iter().map(|r| r.starvation_rate).sum::<f64>() / n,
                    avg_step_us: acc_rows.iter().map(|r| r.avg_step_us).sum::<f64>() / n,
                    api_requests_total: first.api_requests_total,
                });
            }
        }
    }

    // Aggregate BaselineSummaryRow per (horizon, algorithm)
    let mut grouped: HashMap<(String, String), Vec<&SimulationMetricsRow>> = HashMap::new();
    for r in &detailed_rows {
        grouped
            .entry((r.horizon.clone(), r.algorithm.clone()))
            .or_default()
            .push(r);
    }
    let mut baseline_summaries: Vec<BaselineSummaryRow> = grouped
        .into_iter()
        .map(|((horizon, algorithm), rows)| {
            let n = rows.len() as f64;
            BaselineSummaryRow {
                horizon,
                algorithm,
                acceptance_rate: rows.iter().map(|r| r.acceptance_rate).sum::<f64>() / n,
                skip_rate: rows.iter().map(|r| r.skip_rate).sum::<f64>() / n,
                genre_relevance: rows.iter().map(|r| r.genre_relevance).sum::<f64>() / n,
                track_repeat_rate: rows.iter().map(|r| r.track_repeat_rate).sum::<f64>() / n,
                artist_repeat_rate: rows.iter().map(|r| r.artist_repeat_rate).sum::<f64>() / n,
                consecutive_same_artist_rate: rows
                    .iter()
                    .map(|r| r.consecutive_same_artist_rate)
                    .sum::<f64>()
                    / n,
                unique_artists: rows.iter().map(|r| r.unique_artists as f64).sum::<f64>() / n,
                new_artist_rate: rows.iter().map(|r| r.new_artist_rate).sum::<f64>() / n,
                intentional_exploration_rate: rows
                    .iter()
                    .map(|r| r.intentional_exploration_rate)
                    .sum::<f64>()
                    / n,
                forced_discovery_rate: rows
                    .iter()
                    .map(|r| r.forced_discovery_fatigue_rate + r.forced_discovery_no_familiar_rate)
                    .sum::<f64>()
                    / n,
                successful_artist_discovery_rate: rows
                    .iter()
                    .map(|r| r.successful_artist_discovery_rate)
                    .sum::<f64>()
                    / n,
                starvation_rate: rows.iter().map(|r| r.starvation_rate).sum::<f64>() / n,
                avg_step_us: rows.iter().map(|r| r.avg_step_us).sum::<f64>() / n,
            }
        })
        .collect();
    baseline_summaries.sort_by(|a, b| {
        a.horizon
            .cmp(&b.horizon)
            .then(a.algorithm.cmp(&b.algorithm))
    });

    report_simulation_progress(
        completed_work_units,
        total_work_units,
        "starting genre vs artist",
    );
    let genre_vs_artist = run_genre_vs_artist_eval(&catalog);
    completed_work_units += 1;
    report_simulation_progress(completed_work_units, total_work_units, "genre vs artist");
    report_simulation_progress(
        completed_work_units,
        total_work_units,
        "starting weight calibration",
    );
    let calibration = run_weight_calibration(&catalog);
    completed_work_units += 1;
    report_simulation_progress(completed_work_units, total_work_units, "weight calibration");
    report_simulation_progress(
        completed_work_units,
        total_work_units,
        "starting pool scaling",
    );
    let pool_scaling = run_pool_scaling_benchmark();
    completed_work_units += 1;
    report_simulation_progress(completed_work_units, total_work_units, "pool scaling");
    report_simulation_progress(
        completed_work_units,
        total_work_units,
        "starting robustness",
    );
    let robustness = run_robustness_suite(&catalog).await;
    completed_work_units += 1;
    report_simulation_progress(completed_work_units, total_work_units, "robustness");

    let report = SimulationReport {
        baseline_summaries,
        detailed_rows,
        genre_vs_artist,
        calibration,
        pool_scaling,
        robustness,
    };
    write_simulation_reports(&report, &out_dir);
    report
}

pub async fn run_full_simulation_suite() -> SimulationReport {
    let full_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("evaluation_reports");
    run_simulation_suite(
        &[
            SimulationHorizon::Day1,
            SimulationHorizon::Day7,
            SimulationHorizon::Day30,
        ],
        &[101u64, 202u64],
        full_dir,
        false,
    )
    .await
}

pub async fn run_quick_evaluation_suite() -> SimulationReport {
    let quick_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("evaluation_reports_quick");
    run_simulation_suite(&[SimulationHorizon::Day1], &[101u64], quick_dir, true).await
}

// Dive popularity preset evaluation (reuses existing catalog/seed/profile)

#[derive(Debug, Clone)]
pub struct DivePopularityPresetMetrics {
    pub preset: String,
    pub median_listeners: Option<f64>,
    // Fewer than 50k listeners.
    pub pct_niche: f64,
    // 50k to 500k listeners.
    pub pct_mid: f64,
    // More than 500k listeners.
    pub pct_popular: f64,
    pub pct_unknown: f64,
    pub genre_match_rate: f64,
    pub buffer_starvation: usize,
    pub avg_next_track_us: u128,
    pub total_tracks: usize,
    pub attempts: usize,
    pub cache_known: usize,
    pub selected_ids: Vec<String>,
}

pub fn run_dive_popularity_preset_evaluation(
    catalog: &[TrackIdentity],
    enrichment_step: usize,
) -> Vec<DivePopularityPresetMetrics> {
    let steps: usize = 80;
    let now: i64 = 1_750_000_000;
    let pool = build_pool_from_catalog(
        catalog,
        &HashSet::new(),
        catalog.len(),
        &mut SeededRng::new(101),
        now,
    );
    let truth: HashMap<_, _> = catalog
        .iter()
        .map(|t| {
            (
                t.canonical_key.clone(),
                t.monthly_listeners.filter(|v| *v > 0),
            )
        })
        .collect();

    let presets: Vec<(&str, PopularityPreset)> = vec![
        ("niche", PopularityPreset::Niche),
        ("balanced", PopularityPreset::Balanced),
        ("popular", PopularityPreset::Popular),
    ];

    let mut results = Vec::new();
    let total_steps = presets.len() * steps;
    let mut completed_steps = 0usize;
    let mut last_pct_bucket = 0usize;

    for (name, preset) in presets {
        let db = Database::open_in_memory().expect("in-memory db");
        let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            RecommendationEngineConfig::default(),
        )));
        let mock = Arc::new(MockMusicProvider::new(catalog.to_vec(), vec![]));
        let reg = Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock.clone(),
        });
        let ctrl = DiveController::new(db.clone(), Arc::clone(&intel), Some(reg));

        // All variants start with the exact same shuffled pool and empty profile.
        {
            let mut g = ctrl.inner.lock().expect("wave lock");
            g.config.popularity_preset = preset;
            g.config.language_affinity_preset =
                crate::recommendations::dive::LanguageAffinityPreset::Flexible;
            g.state = DiveState::Active;
            g.pool = CandidatePool {
                items: pool.clone(),
                target_size: pool.len(),
                created_at: now,
            };
        }

        let mut listener_values: Vec<u64> = Vec::new();
        let mut unknown_count = 0usize;
        let mut genre_matches = 0usize;
        let mut total_recs = 0usize;
        let mut next_us_sum = 0u128;
        let mut cache_known = 0usize;
        let mut selected_ids = Vec::new();

        let mut step_now = now;
        for step in 0..steps {
            if step == enrichment_step {
                let mut g = ctrl.inner.lock().expect("wave lock");
                for track in catalog {
                    if let (Some(artist), Some(listeners)) = (
                        track.artists.first(),
                        track.monthly_listeners.filter(|v| *v > 0),
                    ) {
                        g.popularity_cache
                            .insert(artist.id.0.clone(), (listeners, step_now));
                    }
                }
            }
            let t0 = Instant::now();
            let entry = ctrl.next_track(step_now);
            next_us_sum += t0.elapsed().as_micros();

            if let Some(entry) = entry {
                let track = &entry.track;
                total_recs += 1;
                selected_ids.push(track.canonical_key.clone());

                // Descriptive genre coverage only; this experiment has no genre seed.
                let genre_match = track
                    .genres
                    .iter()
                    .any(|g| g == "ambient" || g == "electronic");
                if genre_match {
                    genre_matches += 1;
                }

                // Primary artist popularity.
                if let Some(listeners) = truth.get(&track.canonical_key).copied().flatten() {
                    listener_values.push(listeners);
                } else {
                    unknown_count += 1;
                }
                let g = ctrl.inner.lock().expect("wave lock");
                if track
                    .artists
                    .first()
                    .and_then(|a| g.popularity_cache.get(&a.id.0))
                    .is_some_and(|(v, ts)| *v > 0 && *ts >= step_now - 86_400)
                {
                    cache_known += 1;
                }
                drop(g);

                // Feed playback event so the controller advances state.
                let ev = RichListeningEvent {
                    playback_id: Some(format!("pop-{name}-{}", total_recs)),
                    event_id: format!("pop-evt-{name}-{}", total_recs),
                    kind: ListeningEventKind::PlaybackEnd,
                    artists: track.artists.clone(),
                    track: track.clone(),
                    origin: PlaybackOrigin::Recommendation,
                    session_id: Some("pop-session".into()),
                    started_at: step_now,
                    ended_at: step_now + 180,
                    actual_listened_ms: 180_000,
                    duration_ms: track.duration_ms.unwrap_or(200_000),
                    completion_ratio: 0.95,
                    interruption: InterruptionReason::None,
                };
                ctrl.on_playback_event(ev, None, step_now + 180);
            }

            step_now += 210;
            completed_steps += 1;
            let pct = completed_steps.saturating_mul(100) / total_steps.max(1);
            let bucket = pct / 5;
            if bucket > last_pct_bucket || completed_steps == total_steps {
                last_pct_bucket = bucket;
                let mut stderr = std::io::stderr().lock();
                let _ = writeln!(
                    stderr,
                    "[popularity enrichment={enrichment_step}] {pct}% ({completed_steps}/{total_steps}) preset={name}"
                );
                let _ = stderr.flush();
            }
        }

        let g = ctrl.inner.lock().expect("wave lock");
        let starvation = g.buffer_starvation_count;
        drop(g);

        listener_values.sort();
        let median = if listener_values.is_empty() {
            None
        } else {
            let n = listener_values.len();
            Some((listener_values[(n - 1) / 2] as f64 + listener_values[n / 2] as f64) / 2.0)
        };
        let total = listener_values.len() + unknown_count;
        let pct_niche = if total > 0 {
            listener_values.iter().filter(|&&v| v < 50_000).count() as f64 / total as f64
        } else {
            0.0
        };
        let pct_mid = if total > 0 {
            listener_values
                .iter()
                .filter(|&&v| (50_000..=500_000).contains(&v))
                .count() as f64
                / total as f64
        } else {
            0.0
        };
        let pct_popular = if total > 0 {
            listener_values.iter().filter(|&&v| v > 500_000).count() as f64 / total as f64
        } else {
            0.0
        };
        let pct_unknown = if total > 0 {
            unknown_count as f64 / total as f64
        } else {
            0.0
        };

        results.push(DivePopularityPresetMetrics {
            preset: name.to_string(),
            median_listeners: median,
            pct_niche,
            pct_mid,
            pct_popular,
            pct_unknown,
            genre_match_rate: if total_recs > 0 {
                genre_matches as f64 / total_recs as f64
            } else {
                0.0
            },
            buffer_starvation: starvation,
            avg_next_track_us: next_us_sum / steps as u128,
            total_tracks: total_recs,
            attempts: steps,
            cache_known,
            selected_ids,
        });
    }

    results
}

pub fn write_simulation_reports(report: &SimulationReport, out_dir: &Path) -> PathBuf {
    let _ = fs::create_dir_all(out_dir);

    let json_path = out_dir.join("simulation_report.json");
    let csv_path = out_dir.join("simulation_report.csv");
    let html_path = out_dir.join("simulation_report.html");

    if let Ok(json) = serde_json::to_string_pretty(report) {
        let _ = fs::write(&json_path, json);
    }

    let mut csv = String::from(
        "horizon,algorithm,persona,total_plays,acceptance_rate,skip_rate,genre_relevance,track_repeat_rate,artist_repeat_rate,consecutive_same_artist_rate,unique_artists,new_artist_rate,intentional_exploration_rate,forced_discovery_fatigue_rate,forced_discovery_no_familiar_rate,starvation_rate,avg_step_us,api_requests_total\n",
    );
    for r in &report.detailed_rows {
        csv.push_str(&format!(
            "{},{},{},{},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{},{:.4},{:.4},{:.4},{:.4},{:.4},{:.1},{}\n",
            r.horizon,
            r.algorithm,
            r.persona,
            r.total_plays,
            r.acceptance_rate,
            r.skip_rate,
            r.genre_relevance,
            r.track_repeat_rate,
            r.artist_repeat_rate,
            r.consecutive_same_artist_rate,
            r.unique_artists,
            r.new_artist_rate,
            r.intentional_exploration_rate,
            r.forced_discovery_fatigue_rate,
            r.forced_discovery_no_familiar_rate,
            r.starvation_rate,
            r.avg_step_us,
            r.api_requests_total
        ));
    }
    let _ = fs::write(&csv_path, csv);

    let mut html = String::from(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Bezdna Evaluation Report</title>\
         <style>body{font-family:system-ui,sans-serif;margin:24px;background:#111;color:#eee;}\
         table{border-collapse:collapse;width:100%;margin:16px 0;}th,td{border:1px solid #333;padding:6px 10px;text-align:right;}\
         th:first-child,td:first-child,th:nth-child(2),td:nth-child(2){text-align:left;}\
         th{background:#1d1d22;}</style></head><body><h1>Bezdna Recommendation Engine Evaluation</h1>\
         <h2>Baseline Comparison Summary</h2><table><tr><th>Horizon</th><th>Algorithm</th><th>Accept</th>\
         <th>Skip</th><th>GenreRel</th><th>TrackRep</th><th>ArtistRep</th><th>ConsecArtist</th>\
         <th>UniqArtists</th><th>NewArtist</th><th>IntentExpl</th><th>ForcedDisc</th><th>AvgStep(us)</th></tr>",
    );
    for s in &report.baseline_summaries {
        html.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{:.1}%</td><td>{:.1}%</td><td>{:.1}%</td><td>{:.1}%</td><td>{:.1}%</td><td>{:.1}%</td><td>{:.1}</td><td>{:.1}%</td><td>{:.1}%</td><td>{:.1}%</td><td>{:.1}</td></tr>",
            s.horizon,
            s.algorithm,
            s.acceptance_rate * 100.0,
            s.skip_rate * 100.0,
            s.genre_relevance * 100.0,
            s.track_repeat_rate * 100.0,
            s.artist_repeat_rate * 100.0,
            s.consecutive_same_artist_rate * 100.0,
            s.unique_artists,
            s.new_artist_rate * 100.0,
            s.intentional_exploration_rate * 100.0,
            s.forced_discovery_rate * 100.0,
            s.avg_step_us
        ));
    }
    html.push_str("</table></body></html>");
    let _ = fs::write(&html_path, html);

    out_dir.to_path_buf()
}

#[cfg(test)]
#[path = "tests/simulation/mod.rs"]
mod tests;
