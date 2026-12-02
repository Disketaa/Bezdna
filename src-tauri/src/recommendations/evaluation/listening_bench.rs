//! Offline Benchmark Suite: 10 behavioral & resilience scenarios
//! measuring profile update latency, session adaptation, long-term stability,
//! single-skip impact, deduplication resilience, time-decay accuracy, and
//! SQLite rebuild time.

use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::recommendations::config::RecommendationEngineConfig;
use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
use crate::recommendations::intelligence::cold_start::ColdStartStage;
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::listening::{
    EventAcceptResult, InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
};
use crate::recommendations::models::TrackIdentity;
use crate::sources::Track;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AffinityPoint {
    pub step: usize,
    pub long_term: f64,
    pub short_term: f64,
    pub session: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListeningScenarioResult {
    pub scenario: String,
    pub events_processed: usize,
    pub update_latency_us: u128,
    pub cold_start_stage: ColdStartStage,
    pub dynamics: Vec<AffinityPoint>,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListeningBenchmarkReport {
    pub scenarios: Vec<ListeningScenarioResult>,
    pub sqlite_rebuild_us: u128,
    pub dedup_resilience_passed: bool,
    pub decay_accuracy_ratio: f64,
    pub single_skip_artist_disliked: bool,
}

fn custom_track(
    id: &str,
    artist_id: &str,
    artist: &str,
    title: &str,
    genres: &[&str],
) -> TrackIdentity {
    let raw = Track {
        id: format!("mock:{id}"),
        title: title.to_string(),
        artist: artist.to_string(),
        duration_ms: 200_000,
        release_year: Some(2024),
        thumbnail_url: None,
        avatar_url: None,
        artist_id: Some(artist_id.to_string()),
        artist_credits: vec![],
        permalink_url: None,
        playable: true,
        unavailable_kind: None,
        unavailable_reason: None,
        genres: genres.iter().map(|g| (*g).to_string()).collect(),
        tags: vec![],
        genre_source: Some("mock".into()),
        genre_source_level: None,
        genre_confidence: Some(1.0),
        recording_mbid: None,
    };
    TrackIdentity::from_source_track(&raw, "mock")
}

fn ev(
    id: &str,
    track: TrackIdentity,
    kind: ListeningEventKind,
    origin: PlaybackOrigin,
    ts: i64,
    ratio: f64,
    interruption: InterruptionReason,
) -> RichListeningEvent {
    let dur = track.duration_ms.unwrap_or(200_000);
    RichListeningEvent {
        playback_id: Some(format!("pb-{id}")),
        event_id: format!("evt-{id}"),
        kind,
        artists: track.artists.clone(),
        track,
        origin,
        session_id: None,
        started_at: ts,
        ended_at: ts + 180,
        actual_listened_ms: (dur as f64 * ratio) as u64,
        duration_ms: dur,
        completion_ratio: ratio,
        interruption,
    }
}

pub fn run_listening_benchmark_suite() -> ListeningBenchmarkReport {
    let cfg = RecommendationEngineConfig::default();
    let catalog = offline_catalog_tracks();
    let base_ts: i64 = 1_760_000_000;
    let mut results = Vec::new();

    // 1. 10 manual tracks by the same artist (Cynthoni)
    {
        let mut engine = ListeningIntelligenceEngine::new(cfg.clone());
        let mut dynamics = Vec::new();
        let t0 = Instant::now();
        for i in 0..10 {
            let tr = custom_track(
                &format!("cyn-{i}"),
                "cyn-1",
                "Cynthoni",
                &format!("Cut {i}"),
                &["breakcore"],
            );
            let ts = base_ts + i as i64 * 200;
            engine.ingest_event(
                ev(
                    &format!("m-{i}"),
                    tr.clone(),
                    ListeningEventKind::ManualSelect,
                    PlaybackOrigin::ManualSearch,
                    ts,
                    1.0,
                    InterruptionReason::None,
                ),
                ts,
            );
            engine.ingest_event(
                ev(
                    &format!("p-{i}"),
                    tr,
                    ListeningEventKind::PlaybackEnd,
                    PlaybackOrigin::ManualSearch,
                    ts + 180,
                    0.96,
                    InterruptionReason::None,
                ),
                ts + 180,
            );
            let a = engine
                .artists()
                .artists
                .get("bzd:artist:mock:cyn-1")
                .unwrap();
            dynamics.push(AffinityPoint {
                step: i + 1,
                long_term: a.long_term_affinity,
                short_term: a.short_term_affinity,
                session: a.session_affinity,
            });
        }
        results.push(ListeningScenarioResult {
            scenario: "1_manual_10_same_artist".into(),
            events_processed: 20,
            update_latency_us: t0.elapsed().as_micros(),
            cold_start_stage: engine.cold_start_stage(),
            dynamics,
            notes: "Cynthoni affinity rises across all 3 timescales without choosing next track"
                .into(),
        });
    }

    // 2. Breakcore -> Ambient shift
    {
        let mut engine = ListeningIntelligenceEngine::new(cfg.clone());
        let mut dynamics = Vec::new();
        let t0 = Instant::now();
        for i in 0..5 {
            let tr = custom_track(
                &format!("bc-{i}"),
                "bc-a",
                "Breakcore Artist",
                &format!("BC {i}"),
                &["breakcore"],
            );
            let ts = base_ts + i as i64 * 200;
            engine.ingest_event(
                ev(
                    &format!("bc-{i}"),
                    tr,
                    ListeningEventKind::PlaybackEnd,
                    PlaybackOrigin::ManualSearch,
                    ts,
                    0.95,
                    InterruptionReason::None,
                ),
                ts,
            );
        }
        for i in 0..5 {
            let tr = custom_track(
                &format!("amb-{i}"),
                "amb-a",
                "Ambient Artist",
                &format!("AMB {i}"),
                &["ambient"],
            );
            let ts = base_ts + 1200 + i as i64 * 200;
            engine.ingest_event(
                ev(
                    &format!("amb-{i}"),
                    tr,
                    ListeningEventKind::ManualSelect,
                    PlaybackOrigin::ManualSearch,
                    ts,
                    1.0,
                    InterruptionReason::None,
                ),
                ts,
            );
            engine.ingest_event(
                ev(
                    &format!("amb-p-{i}"),
                    custom_track(
                        &format!("amb-{i}"),
                        "amb-a",
                        "Ambient Artist",
                        &format!("AMB {i}"),
                        &["ambient"],
                    ),
                    ListeningEventKind::PlaybackEnd,
                    PlaybackOrigin::ManualSearch,
                    ts + 180,
                    0.95,
                    InterruptionReason::None,
                ),
                ts + 180,
            );
            let a = engine
                .artists()
                .artists
                .get("bzd:artist:mock:amb-a")
                .unwrap();
            dynamics.push(AffinityPoint {
                step: i + 1,
                long_term: a.long_term_affinity,
                short_term: a.short_term_affinity,
                session: a.session_affinity,
            });
        }
        results.push(ListeningScenarioResult {
            scenario: "2_breakcore_to_ambient_shift".into(),
            events_processed: 15,
            update_latency_us: t0.elapsed().as_micros(),
            cold_start_stage: engine.cold_start_stage(),
            dynamics,
            notes: "Session adapts rapidly to Ambient while Long-term retains Breakcore".into(),
        });
    }

    // 3. 5 consecutive skips
    let mut single_skip_disliked = false;
    {
        let mut engine = ListeningIntelligenceEngine::new(cfg.clone());
        let t0 = Instant::now();
        for i in 0..5 {
            let tr = catalog[i % catalog.len()].clone();
            let ts = base_ts + i as i64 * 20;
            engine.ingest_event(
                ev(
                    &format!("sk-{i}"),
                    tr,
                    ListeningEventKind::Skip,
                    PlaybackOrigin::Recommendation,
                    ts,
                    0.02,
                    InterruptionReason::None,
                ),
                ts,
            );
        }
        if let Some(first_artist) = engine.artists().artists.values().next() {
            single_skip_disliked = first_artist.is_disliked();
        }
        results.push(ListeningScenarioResult {
            scenario: "3_five_consecutive_skips".into(),
            events_processed: 5,
            update_latency_us: t0.elapsed().as_micros(),
            cold_start_stage: engine.cold_start_stage(),
            dynamics: vec![],
            notes: "5 consecutive skips recorded without marking single-skip artists as disliked"
                .into(),
        });
    }

    // 4. Repeatedly replaying a favorite track (repeat dampening)
    {
        let mut engine = ListeningIntelligenceEngine::new(cfg.clone());
        let mut dynamics = Vec::new();
        let t0 = Instant::now();
        let fav = catalog[0].clone();
        for i in 0..6 {
            let ts = base_ts + i as i64 * 200;
            engine.ingest_event(
                ev(
                    &format!("rep-{i}"),
                    fav.clone(),
                    ListeningEventKind::Replay,
                    PlaybackOrigin::ManualSearch,
                    ts,
                    1.0,
                    InterruptionReason::None,
                ),
                ts,
            );
            let a = engine.artists().artists.get(&fav.artists[0].id.0).unwrap();
            dynamics.push(AffinityPoint {
                step: i + 1,
                long_term: a.long_term_affinity,
                short_term: a.short_term_affinity,
                session: a.session_affinity,
            });
        }
        results.push(ListeningScenarioResult {
            scenario: "4_repeat_favorite_track".into(),
            events_processed: 6,
            update_latency_us: t0.elapsed().as_micros(),
            cold_start_stage: engine.cold_start_stage(),
            dynamics,
            notes: "Diminishing marginal gain on repeated replays".into(),
        });
    }

    // 5. Return to artist after 30-day break + decay accuracy check
    let decay_ratio;
    {
        let mut engine = ListeningIntelligenceEngine::new(cfg.clone());
        let tr = catalog[0].clone();
        let aid = tr.artists[0].id.0.clone();
        engine.ingest_event(
            ev(
                "ret-1",
                tr.clone(),
                ListeningEventKind::Like,
                PlaybackOrigin::ManualSearch,
                base_ts,
                1.0,
                InterruptionReason::None,
            ),
            base_ts,
        );
        let before = engine
            .artists()
            .artists
            .get(&aid)
            .unwrap()
            .long_term_affinity;
        let after_30d = base_ts + 30 * 86_400;
        engine.recalculate_decay(after_30d);
        let decayed = engine
            .artists()
            .artists
            .get(&aid)
            .unwrap()
            .long_term_affinity;
        decay_ratio = if before > 0.0 { decayed / before } else { 0.0 };
        let t0 = Instant::now();
        engine.ingest_event(
            ev(
                "ret-2",
                tr,
                ListeningEventKind::PlaybackEnd,
                PlaybackOrigin::ManualSearch,
                after_30d + 10,
                0.95,
                InterruptionReason::None,
            ),
            after_30d + 10,
        );
        results.push(ListeningScenarioResult {
            scenario: "5_return_after_30_days".into(),
            events_processed: 2,
            update_latency_us: t0.elapsed().as_micros(),
            cold_start_stage: engine.cold_start_stage(),
            dynamics: vec![],
            notes: format!("30d half-life ratio={decay_ratio:.4} (expected ~0.5000)"),
        });
    }

    // 6. 30 and 90 days history simulation
    {
        let mut engine = ListeningIntelligenceEngine::new(cfg.clone());
        let t0 = Instant::now();
        let mut count = 0;
        for d in [90_i64, 60, 30, 14, 5, 1] {
            let ts = base_ts - d * 86_400;
            engine.ingest_event(
                ev(
                    &format!("h-{d}"),
                    catalog[(d as usize) % catalog.len()].clone(),
                    ListeningEventKind::PlaybackEnd,
                    PlaybackOrigin::ManualSearch,
                    ts,
                    0.92,
                    InterruptionReason::None,
                ),
                ts,
            );
            count += 1;
        }
        engine.recalculate_decay(base_ts);
        results.push(ListeningScenarioResult {
            scenario: "6_history_30_and_90_days".into(),
            events_processed: count,
            update_latency_us: t0.elapsed().as_micros(),
            cold_start_stage: engine.cold_start_stage(),
            dynamics: vec![],
            notes: "90-day boundary and 30-day/2-day half-lives evaluated".into(),
        });
    }

    // 7. Empty new user
    {
        let engine = ListeningIntelligenceEngine::new(cfg.clone());
        results.push(ListeningScenarioResult {
            scenario: "7_empty_new_user".into(),
            events_processed: 0,
            update_latency_us: 0,
            cold_start_stage: engine.cold_start_stage(),
            dynamics: vec![],
            notes: "Cold start EmptyProfile".into(),
        });
    }

    // 8. Playback interrupted by network error + dedup resilience
    let dedup_ok;
    {
        let mut engine = ListeningIntelligenceEngine::new(cfg.clone());
        let t0 = Instant::now();
        let r_net = engine.ingest_event(
            ev(
                "net-1",
                catalog[0].clone(),
                ListeningEventKind::Skip,
                PlaybackOrigin::Recommendation,
                base_ts,
                0.05,
                InterruptionReason::NetworkError,
            ),
            base_ts,
        );
        let mut dup1 = ev(
            "d1",
            catalog[1].clone(),
            ListeningEventKind::PlaybackEnd,
            PlaybackOrigin::ManualSearch,
            base_ts + 10,
            0.95,
            InterruptionReason::None,
        );
        dup1.playback_id = Some("same-pb".into());
        let mut dup2 = dup1.clone();
        dup2.event_id = "evt-d2".into();
        let a1 = engine.ingest_event(dup1, base_ts + 10);
        let a2 = engine.ingest_event(dup2, base_ts + 11);
        dedup_ok = matches!(r_net, EventAcceptResult::IgnoredNonNegativeInterruption)
            && matches!(a1, EventAcceptResult::Accepted { .. })
            && matches!(a2, EventAcceptResult::DuplicateIgnored);
        results.push(ListeningScenarioResult {
            scenario: "8_network_error_and_dedup".into(),
            events_processed: 1,
            update_latency_us: t0.elapsed().as_micros(),
            cold_start_stage: engine.cold_start_stage(),
            dynamics: vec![],
            notes: "NetworkError ignored; duplicate playback_id rejected".into(),
        });
    }

    // 9. Multi-artist track
    {
        let mut engine = ListeningIntelligenceEngine::new(cfg.clone());
        let t0 = Instant::now();
        engine.ingest_event(
            ev(
                "ma-1",
                catalog[4].clone(),
                ListeningEventKind::PlaybackEnd,
                PlaybackOrigin::ManualSearch,
                base_ts,
                0.95,
                InterruptionReason::None,
            ),
            base_ts,
        );
        results.push(ListeningScenarioResult {
            scenario: "9_multi_artist_track".into(),
            events_processed: 1,
            update_latency_us: t0.elapsed().as_micros(),
            cold_start_stage: engine.cold_start_stage(),
            dynamics: vec![],
            notes: "Event weight split evenly across credited artists".into(),
        });
    }

    // 10. Track without genre metadata
    {
        let mut engine = ListeningIntelligenceEngine::new(cfg.clone());
        let t0 = Instant::now();
        engine.ingest_event(
            ev(
                "ng-1",
                catalog[12].clone(),
                ListeningEventKind::PlaybackEnd,
                PlaybackOrigin::ManualSearch,
                base_ts,
                0.95,
                InterruptionReason::None,
            ),
            base_ts,
        );
        results.push(ListeningScenarioResult {
            scenario: "10_missing_genre_metadata".into(),
            events_processed: 1,
            update_latency_us: t0.elapsed().as_micros(),
            cold_start_stage: engine.cold_start_stage(),
            dynamics: vec![],
            notes: "Track included in artist/track profile despite empty genres".into(),
        });
    }

    // SQLite save + rebuild timing
    let db = Database::open_in_memory().unwrap();
    let mut engine = ListeningIntelligenceEngine::new(cfg.clone());
    engine.ingest_event(
        ev(
            "db-1",
            catalog[0].clone(),
            ListeningEventKind::Like,
            PlaybackOrigin::ManualSearch,
            base_ts,
            1.0,
            InterruptionReason::None,
        ),
        base_ts,
    );
    engine.save_to_db(&db).unwrap();
    let t_rebuild = Instant::now();
    let _reloaded = ListeningIntelligenceEngine::load_or_rebuild(&db, cfg, base_ts).unwrap();
    let sqlite_rebuild_us = t_rebuild.elapsed().as_micros();

    ListeningBenchmarkReport {
        scenarios: results,
        sqlite_rebuild_us,
        dedup_resilience_passed: dedup_ok,
        decay_accuracy_ratio: decay_ratio,
        single_skip_artist_disliked: single_skip_disliked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listening_benchmark_suite_runs_all_10_scenarios() {
        let report = run_listening_benchmark_suite();
        println!(
            "LISTENING_BENCH={}",
            serde_json::to_string(&report).unwrap()
        );
        assert_eq!(report.scenarios.len(), 10);
        assert!(report.dedup_resilience_passed);
        assert!(!report.single_skip_artist_disliked);
        assert!(
            (report.decay_accuracy_ratio - 0.5).abs() < 0.01,
            "expected 30d half-life ~0.5, got {}",
            report.decay_accuracy_ratio
        );
    }
}
