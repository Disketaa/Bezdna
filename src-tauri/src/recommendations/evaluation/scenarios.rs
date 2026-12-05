/*! Reproducible offline simulation scenarios for benchmarking. */

use serde::{Deserialize, Serialize};

use crate::recommendations::evaluation::fixtures::{
    make_feedback, make_listening_event, offline_catalog_artists, offline_catalog_tracks,
};
use crate::recommendations::models::{
    ListeningEvent, RecommendationContext, RecommendationRequest, UserFeedback,
};
use crate::recommendations::types::{FeedbackType, RadioMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SimulationScenarioKind {
    ConsecutiveSameArtist10,
    LongSingleGenreSession,
    SuddenMoodShift,
    FrequentSkips,
    ReplayFavoriteTracks,
    History30And90Days,
    EmptyNewUserHistory,
}

impl SimulationScenarioKind {
    pub fn all() -> &'static [Self] {
        &[
            Self::ConsecutiveSameArtist10,
            Self::LongSingleGenreSession,
            Self::SuddenMoodShift,
            Self::FrequentSkips,
            Self::ReplayFavoriteTracks,
            Self::History30And90Days,
            Self::EmptyNewUserHistory,
        ]
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::ConsecutiveSameArtist10 => "consecutive_same_artist_10",
            Self::LongSingleGenreSession => "long_single_genre_session",
            Self::SuddenMoodShift => "sudden_mood_shift",
            Self::FrequentSkips => "frequent_skips",
            Self::ReplayFavoriteTracks => "replay_favorite_tracks",
            Self::History30And90Days => "history_30_and_90_days",
            Self::EmptyNewUserHistory => "empty_new_user_history",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SimulationScenario {
    pub kind: SimulationScenarioKind,
    pub description: &'static str,
    pub listening_history: Vec<ListeningEvent>,
    pub feedback_history: Vec<UserFeedback>,
    pub request: RecommendationRequest,
}

pub fn build_scenario(kind: SimulationScenarioKind) -> SimulationScenario {
    let tracks = offline_catalog_tracks();
    let artists = offline_catalog_artists();
    let base_ts: i64 = 1_760_000_000;

    match kind {
        SimulationScenarioKind::ConsecutiveSameArtist10 => {
            let history = (0..10)
                .map(|i| {
                    make_listening_event(
                        i,
                        tracks[i % 2].clone(),
                        base_ts - (10 - i as i64) * 300,
                        0.95,
                    )
                })
                .collect();
            SimulationScenario {
                kind,
                description: "10 consecutive tracks by the same artist",
                listening_history: history,
                feedback_history: vec![],
                request: RecommendationRequest {
                    context: RecommendationContext {
                        session_id: "sim-same-artist-10".into(),
                        mode: RadioMode::ArtistRadio {
                            artist: artists[0].name.clone(),
                        },
                        seed_tracks: vec![],
                        seed_artists: vec![artists[0].clone()],
                        seed_genres: vec![],
                        discovery_depth: 50,
                        recent_track_ids: vec![tracks[0].id.clone(), tracks[1].id.clone()],
                        recent_artist_ids: vec![artists[0].id.clone()],
                    },
                    limit: 10,
                    exclude_track_ids: Default::default(),
                    allow_explicit: true,
                },
            }
        }
        SimulationScenarioKind::LongSingleGenreSession => {
            let history = (0..25)
                .map(|i| {
                    make_listening_event(
                        i,
                        tracks[i % 5].clone(),
                        base_ts - (25 - i as i64) * 240,
                        0.9,
                    )
                })
                .collect();
            SimulationScenario {
                kind,
                description: "Extended listening session in a single genre (electronic)",
                listening_history: history,
                feedback_history: vec![],
                request: RecommendationRequest {
                    context: RecommendationContext {
                        session_id: "sim-long-genre".into(),
                        mode: RadioMode::GenreRadio {
                            genre: "electronic".into(),
                        },
                        seed_tracks: vec![],
                        seed_artists: vec![],
                        seed_genres: vec!["electronic".into()],
                        discovery_depth: 45,
                        recent_track_ids: vec![],
                        recent_artist_ids: vec![],
                    },
                    limit: 10,
                    exclude_track_ids: Default::default(),
                    allow_explicit: true,
                },
            }
        }
        SimulationScenarioKind::SuddenMoodShift => {
            let mut history: Vec<ListeningEvent> = (0..6)
                .map(|i| {
                    make_listening_event(
                        i,
                        tracks[10].clone(),
                        base_ts - (10 - i as i64) * 300,
                        0.92,
                    )
                })
                .collect();
            history.push(make_listening_event(
                99,
                tracks[8].clone(),
                base_ts - 60,
                1.0,
            ));
            SimulationScenario {
                kind,
                description: "Abrupt mood shift from ambient to heavy rock/metal",
                listening_history: history,
                feedback_history: vec![make_feedback(
                    tracks[8].clone(),
                    FeedbackType::Like,
                    base_ts - 30,
                )],
                request: RecommendationRequest {
                    context: RecommendationContext {
                        session_id: "sim-mood-shift".into(),
                        mode: RadioMode::TrackRadio {
                            artist: tracks[8].primary_artist_name().into(),
                            title: tracks[8].title.clone(),
                            track_id: tracks[8].provider_track_id("mock").map(str::to_string),
                        },
                        seed_tracks: vec![tracks[8].clone()],
                        seed_artists: vec![],
                        seed_genres: vec!["rock".into()],
                        discovery_depth: 50,
                        recent_track_ids: vec![tracks[8].id.clone()],
                        recent_artist_ids: vec![],
                    },
                    limit: 10,
                    exclude_track_ids: Default::default(),
                    allow_explicit: true,
                },
            }
        }
        SimulationScenarioKind::FrequentSkips => {
            let history = (0..8)
                .map(|i| {
                    make_listening_event(
                        i,
                        tracks[i % tracks.len()].clone(),
                        base_ts - i as i64 * 60,
                        0.08,
                    )
                })
                .collect();
            let feedback = (0..8)
                .map(|i| {
                    make_feedback(
                        tracks[i % tracks.len()].clone(),
                        FeedbackType::EarlySkip,
                        base_ts - i as i64 * 60,
                    )
                })
                .collect();
            SimulationScenario {
                kind,
                description: "Frequent early skips across candidates",
                listening_history: history,
                feedback_history: feedback,
                request: RecommendationRequest {
                    context: RecommendationContext {
                        session_id: "sim-frequent-skips".into(),
                        mode: RadioMode::ForYou,
                        seed_tracks: vec![],
                        seed_artists: vec![],
                        seed_genres: vec![],
                        discovery_depth: 60,
                        recent_track_ids: vec![],
                        recent_artist_ids: vec![],
                    },
                    limit: 10,
                    exclude_track_ids: Default::default(),
                    allow_explicit: true,
                },
            }
        }
        SimulationScenarioKind::ReplayFavoriteTracks => {
            let history = (0..6)
                .map(|i| make_listening_event(i, tracks[2].clone(), base_ts - i as i64 * 1200, 1.0))
                .collect();
            let feedback = vec![
                make_feedback(tracks[2].clone(), FeedbackType::Like, base_ts - 3600),
                make_feedback(tracks[2].clone(), FeedbackType::ManualReplay, base_ts - 600),
            ];
            SimulationScenario {
                kind,
                description: "Repeated replays of favorite tracks",
                listening_history: history,
                feedback_history: feedback,
                request: RecommendationRequest {
                    context: RecommendationContext {
                        session_id: "sim-replay-favorites".into(),
                        mode: RadioMode::ForYou,
                        seed_tracks: vec![tracks[2].clone()],
                        seed_artists: vec![],
                        seed_genres: vec![],
                        discovery_depth: 35,
                        recent_track_ids: vec![tracks[2].id.clone()],
                        recent_artist_ids: vec![],
                    },
                    limit: 10,
                    exclude_track_ids: Default::default(),
                    allow_explicit: true,
                },
            }
        }
        SimulationScenarioKind::History30And90Days => {
            let mut history = Vec::new();
            for d in [5_i64, 15, 30, 45, 75, 90] {
                history.push(make_listening_event(
                    d as usize,
                    tracks[(d as usize) % tracks.len()].clone(),
                    base_ts - d * 86_400,
                    0.88,
                ));
            }
            SimulationScenario {
                kind,
                description: "30-day and 90-day historical listening profile",
                listening_history: history,
                feedback_history: vec![],
                request: RecommendationRequest {
                    context: RecommendationContext {
                        session_id: "sim-history-30-90".into(),
                        mode: RadioMode::ForYou,
                        seed_tracks: vec![],
                        seed_artists: vec![],
                        seed_genres: vec![],
                        discovery_depth: 50,
                        recent_track_ids: vec![],
                        recent_artist_ids: vec![],
                    },
                    limit: 10,
                    exclude_track_ids: Default::default(),
                    allow_explicit: true,
                },
            }
        }
        SimulationScenarioKind::EmptyNewUserHistory => SimulationScenario {
            kind,
            description: "Cold-start empty history for a brand new user",
            listening_history: vec![],
            feedback_history: vec![],
            request: RecommendationRequest {
                context: RecommendationContext {
                    session_id: "sim-cold-start".into(),
                    mode: RadioMode::ForYou,
                    seed_tracks: vec![],
                    seed_artists: vec![],
                    seed_genres: vec![],
                    discovery_depth: 50,
                    recent_track_ids: vec![],
                    recent_artist_ids: vec![],
                },
                limit: 10,
                exclude_track_ids: Default::default(),
                allow_explicit: true,
            },
        },
    }
}
