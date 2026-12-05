/*! Offline Candidate Engine Benchmark Suite (12 scenarios). */

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::recommendations::candidates::diagnostics::SourceContribution;
use crate::recommendations::candidates::expansion::ArtistExpansionConfig;
use crate::recommendations::candidates::{CandidateEngine, SchedulerConfig};
use crate::recommendations::config::RecommendationEngineConfig;
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::listening::{
    InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
};
use crate::recommendations::models::{ArtistIdentity, TrackIdentity};
use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
use crate::recommendations::providers::{ProviderCapabilities, RegisteredProvider};
use crate::sources::Track;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateScenarioReport {
    pub scenario: String,
    pub pool_size: usize,
    pub unique_track_count: usize,
    pub unique_artist_count: usize,
    pub new_artist_count: usize,
    pub source_overlap: usize,
    pub duplicate_rate_before: f64,
    pub duplicate_rate_after: f64,
    pub genre_relevance: Option<f64>,
    pub unknown_genre_rate: f64,
    pub candidate_availability: f64,
    pub p50_latency_ms: u64,
    pub p95_latency_ms: u64,
    pub api_requests_count: usize,
    pub cache_hit_rate: Option<f64>,
    pub cpu_time_ms: Option<f64>,
    pub ram_bytes: Option<u64>,
    pub degraded: bool,
    pub source_contributions: Vec<SourceContribution>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolSampleItem {
    pub title: String,
    pub artist: String,
    pub primary_source: String,
    pub all_sources: Vec<String>,
    pub seed_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateBenchmarkReport {
    pub scenarios: Vec<CandidateScenarioReport>,
    pub sample_pool: Vec<PoolSampleItem>,
}

fn large_offline_catalog() -> (Vec<TrackIdentity>, Vec<ArtistIdentity>) {
    let genres = [
        "breakcore",
        "ambient",
        "idm",
        "electronic",
        "dark ambient",
        "trip hop",
        "rock",
        "jazz",
    ];
    let mut tracks = Vec::new();
    let mut artists = Vec::new();

    for a_idx in 0..30 {
        let aid = format!("art-{a_idx}");
        let aname = if a_idx == 0 {
            "Cynthoni".to_string()
        } else {
            format!("Mock Artist {a_idx}")
        };
        artists.push(ArtistIdentity::from_provider(
            MOCK_PROVIDER_ID,
            Some(&aid),
            &aname,
        ));
        for t_idx in 0..5 {
            let tid = a_idx * 5 + t_idx;
            let g = if a_idx == 29 {
                vec![] // missing genre artist
            } else {
                vec![genres[(a_idx + t_idx) % genres.len()].to_string()]
            };
            let title = if t_idx == 4 {
                format!("Track {tid} (Remix)")
            } else {
                format!("Track {tid}")
            };
            let raw = Track {
                id: format!("mock:{tid}"),
                title,
                artist: aname.clone(),
                duration_ms: 210_000,
                release_year: Some(2024),
                thumbnail_url: None,
                avatar_url: None,
                artist_id: Some(aid.clone()),
                artist_credits: vec![],
                permalink_url: None,
                playable: tid % 17 != 0,
                unavailable_kind: None,
                unavailable_reason: None,
                genres: g,
                tags: vec![],
                genre_source: Some("mock".into()),
                genre_source_level: None,
                genre_confidence: Some(1.0),
                recording_mbid: None,
            };
            tracks.push(TrackIdentity::from_source_track(&raw, MOCK_PROVIDER_ID));
        }
    }
    (tracks, artists)
}

fn ev(
    id: &str,
    track: TrackIdentity,
    kind: ListeningEventKind,
    ts: i64,
    ratio: f64,
) -> RichListeningEvent {
    let dur = track.duration_ms.unwrap_or(200_000);
    RichListeningEvent {
        playback_id: Some(format!("pb-{id}")),
        event_id: format!("evt-{id}"),
        kind,
        artists: track.artists.clone(),
        track,
        origin: PlaybackOrigin::ManualSearch,
        session_id: None,
        started_at: ts,
        ended_at: ts + 180,
        actual_listened_ms: (dur as f64 * ratio) as u64,
        duration_ms: dur,
        completion_ratio: ratio,
        interruption: InterruptionReason::None,
    }
}

fn provider_bundle(mock: Arc<MockMusicProvider>) -> Arc<RegisteredProvider> {
    Arc::new(RegisteredProvider {
        id: MOCK_PROVIDER_ID,
        enabled: true,
        catalog: mock.clone(),
        recommendations: mock.clone(),
        resolver: mock,
    })
}

async fn run_one(
    name: &str,
    intel: &ListeningIntelligenceEngine,
    provider: Arc<RegisteredProvider>,
    seed_track: Option<(String, String)>,
    seed_genre: Option<String>,
    now: i64,
) -> (CandidateScenarioReport, Vec<PoolSampleItem>) {
    let ce = CandidateEngine::new(
        SchedulerConfig {
            target_pool_size: 120,
            max_concurrency: 4,
            request_budget: 20,
            per_request_timeout_ms: 2000,
        },
        ArtistExpansionConfig::default(),
    );
    let snap = intel.snapshot();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut latencies = Vec::new();
    let mut last_pool = None;
    let mut last_diag = None;

    for run in 0..3 {
        let t0 = Instant::now();
        let (pool, diag) = ce
            .generate_pool(
                Arc::clone(&provider),
                &snap,
                seed_track.clone(),
                seed_genre.clone(),
                format!("bench-{name}-{run}"),
                now,
                &cancel,
            )
            .await;
        latencies.push(t0.elapsed().as_millis() as u64);
        last_pool = Some(pool);
        last_diag = Some(diag);
    }

    latencies.sort_unstable();
    let p50 = latencies[latencies.len() / 2];
    let p95 = latencies[latencies.len() - 1];
    let pool = last_pool.unwrap();
    let diag = last_diag.unwrap();

    let known_artists: HashSet<String> = snap.artists.artists.keys().cloned().collect();
    let new_artist_count = pool
        .items
        .iter()
        .filter_map(|c| c.track.primary_artist_id().map(|id| id.0.clone()))
        .collect::<HashSet<_>>()
        .difference(&known_artists)
        .count();

    let unknown_genres = pool
        .items
        .iter()
        .filter(|c| c.track.genres.is_empty())
        .count();
    let unknown_genre_rate = if pool.items.is_empty() {
        0.0
    } else {
        unknown_genres as f64 / pool.items.len() as f64
    };

    let genre_relevance = seed_genre.as_ref().and_then(|sg| {
        let known: Vec<_> = pool
            .items
            .iter()
            .filter(|c| !c.track.genres.is_empty())
            .collect();
        if known.is_empty() {
            None
        } else {
            let target = sg.to_lowercase();
            let hits = known
                .iter()
                .filter(|c| c.track.genres.iter().any(|g| g.to_lowercase() == target))
                .count();
            Some(hits as f64 / known.len() as f64)
        }
    });

    let avail = if pool.items.is_empty() {
        0.0
    } else {
        pool.items.iter().filter(|c| c.playable).count() as f64 / pool.items.len() as f64
    };

    let cache_hit_rate = {
        let total = diag.cache_hits + diag.cache_misses;
        if total == 0 {
            None
        } else {
            Some(diag.cache_hits as f64 / total as f64)
        }
    };

    let sample = pool
        .items
        .iter()
        .take(5)
        .map(|c| PoolSampleItem {
            title: c.track.title.clone(),
            artist: c.track.primary_artist_name().to_string(),
            primary_source: format!("{:?}", c.primary_origin.source_kind),
            all_sources: c
                .all_origins
                .iter()
                .map(|o| format!("{:?}", o.source_kind))
                .collect(),
            seed_label: c.seed_label.clone(),
        })
        .collect();

    let report = CandidateScenarioReport {
        scenario: name.to_string(),
        pool_size: diag.pool_size,
        unique_track_count: diag.unique_track_count,
        unique_artist_count: diag.unique_artist_count,
        new_artist_count,
        source_overlap: diag.source_overlap_count,
        duplicate_rate_before: diag.duplicate_rate_before,
        duplicate_rate_after: diag.duplicate_rate_after,
        genre_relevance,
        unknown_genre_rate,
        candidate_availability: avail,
        p50_latency_ms: p50,
        p95_latency_ms: p95,
        api_requests_count: diag.total_api_requests,
        cache_hit_rate,
        cpu_time_ms: None,
        ram_bytes: None,
        degraded: diag.degraded,
        source_contributions: diag.contributions,
    };
    (report, sample)
}

pub async fn run_candidate_benchmark_suite() -> CandidateBenchmarkReport {
    let (tracks, artists) = large_offline_catalog();
    let cfg = RecommendationEngineConfig::default();
    let now: i64 = 1_760_000_000;
    let mut reports = Vec::new();
    let sample_pool;

    // 1. Empty history
    {
        let intel = ListeningIntelligenceEngine::new(cfg.clone());
        let mock = Arc::new(MockMusicProvider::new(tracks.clone(), artists.clone()));
        let (r, _) = run_one(
            "1_empty_history",
            &intel,
            provider_bundle(mock),
            None,
            None,
            now,
        )
        .await;
        reports.push(r);
    }

    // 2. 10 manual listens of one artist (Cynthoni)
    {
        let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
        for i in 0..10 {
            let tr = tracks[i % 5].clone();
            intel.ingest_event(
                ev(
                    &format!("s2-{i}"),
                    tr,
                    ListeningEventKind::PlaybackEnd,
                    now + i as i64 * 100,
                    0.95,
                ),
                now + i as i64 * 100,
            );
        }
        let mock = Arc::new(MockMusicProvider::new(tracks.clone(), artists.clone()));
        let (r, s) = run_one(
            "2_ten_manual_same_artist",
            &intel,
            provider_bundle(mock),
            Some(("mock:0".into(), "Cynthoni - Track 0".into())),
            Some("breakcore".into()),
            now + 1000,
        )
        .await;
        sample_pool = s;
        reports.push(r);
    }

    // 3. 30 tracks of one microgenre
    {
        let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
        for i in 0..30 {
            let tr = tracks[(i * 5) % tracks.len()].clone();
            intel.ingest_event(
                ev(
                    &format!("s3-{i}"),
                    tr,
                    ListeningEventKind::PlaybackEnd,
                    now + i as i64 * 60,
                    0.92,
                ),
                now + i as i64 * 60,
            );
        }
        let mock = Arc::new(MockMusicProvider::new(tracks.clone(), artists.clone()));
        let (r, _) = run_one(
            "3_thirty_tracks_microgenre",
            &intel,
            provider_bundle(mock),
            None,
            Some("breakcore".into()),
            now + 2000,
        )
        .await;
        reports.push(r);
    }

    // 4. Breakcore -> Ambient shift
    {
        let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
        for i in 0..5 {
            intel.ingest_event(
                ev(
                    &format!("s4a-{i}"),
                    tracks[0].clone(),
                    ListeningEventKind::PlaybackEnd,
                    now + i as i64 * 60,
                    0.95,
                ),
                now + i as i64 * 60,
            );
        }
        for i in 0..5 {
            intel.ingest_event(
                ev(
                    &format!("s4b-{i}"),
                    tracks[5].clone(),
                    ListeningEventKind::ManualSelect,
                    now + 500 + i as i64 * 60,
                    1.0,
                ),
                now + 500 + i as i64 * 60,
            );
        }
        let mock = Arc::new(MockMusicProvider::new(tracks.clone(), artists.clone()));
        let (r, _) = run_one(
            "4_breakcore_to_ambient_shift",
            &intel,
            provider_bundle(mock),
            None,
            Some("ambient".into()),
            now + 900,
        )
        .await;
        reports.push(r);
    }

    // 5. Mixed taste
    {
        let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
        for i in 0..12 {
            intel.ingest_event(
                ev(
                    &format!("s5-{i}"),
                    tracks[(i * 11) % tracks.len()].clone(),
                    ListeningEventKind::PlaybackEnd,
                    now + i as i64 * 120,
                    0.9,
                ),
                now + i as i64 * 120,
            );
        }
        let mock = Arc::new(MockMusicProvider::new(tracks.clone(), artists.clone()));
        let (r, _) = run_one(
            "5_mixed_taste",
            &intel,
            provider_bundle(mock),
            None,
            None,
            now + 2000,
        )
        .await;
        reports.push(r);
    }

    // 6. Frequent skips
    {
        let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
        for (i, track) in tracks.iter().take(8).enumerate() {
            intel.ingest_event(
                ev(
                    &format!("s6-{i}"),
                    track.clone(),
                    ListeningEventKind::Skip,
                    now + i as i64 * 20,
                    0.05,
                ),
                now + i as i64 * 20,
            );
        }
        let mock = Arc::new(MockMusicProvider::new(tracks.clone(), artists.clone()));
        let (r, _) = run_one(
            "6_frequent_skips",
            &intel,
            provider_bundle(mock),
            None,
            None,
            now + 300,
        )
        .await;
        reports.push(r);
    }

    // 7. New obscure artist
    {
        let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
        intel.ingest_event(
            ev(
                "s7",
                tracks[120].clone(),
                ListeningEventKind::PlaybackEnd,
                now,
                0.95,
            ),
            now,
        );
        let mock = Arc::new(MockMusicProvider::new(tracks.clone(), artists.clone()));
        let (r, _) = run_one(
            "7_new_obscure_artist",
            &intel,
            provider_bundle(mock),
            None,
            None,
            now + 100,
        )
        .await;
        reports.push(r);
    }

    // 8. Missing genre metadata
    {
        let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
        intel.ingest_event(
            ev(
                "s8",
                tracks[145].clone(),
                ListeningEventKind::PlaybackEnd,
                now,
                0.95,
            ),
            now,
        );
        let mock = Arc::new(MockMusicProvider::new(tracks.clone(), artists.clone()));
        let (r, _) = run_one(
            "8_missing_genre_metadata",
            &intel,
            provider_bundle(mock),
            None,
            None,
            now + 100,
        )
        .await;
        reports.push(r);
    }

    // 9. One candidate source unavailable (genre_radio disabled)
    {
        let intel = ListeningIntelligenceEngine::new(cfg.clone());
        let mut mock = MockMusicProvider::new(tracks.clone(), artists.clone());
        mock.capabilities = ProviderCapabilities {
            genre_radio: false,
            ..mock.capabilities
        };
        let (r, _) = run_one(
            "9_unavailable_candidate_source",
            &intel,
            provider_bundle(Arc::new(mock)),
            None,
            None,
            now,
        )
        .await;
        reports.push(r);
    }

    // 10. Repetitive Rotor output (overlapping duplicates across strategies)
    {
        let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
        intel.ingest_event(
            ev("s10", tracks[0].clone(), ListeningEventKind::Like, now, 1.0),
            now,
        );
        let mock = Arc::new(MockMusicProvider::new(
            tracks.iter().take(15).cloned().collect(),
            artists.clone(),
        ));
        let (r, _) = run_one(
            "10_repetitive_rotor_output",
            &intel,
            provider_bundle(mock),
            Some(("mock:0".into(), "Cynthoni - Track 0".into())),
            None,
            now + 10,
        )
        .await;
        reports.push(r);
    }

    // 11. 30 and 90 days history
    {
        let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
        for d in [90_i64, 30, 7, 1] {
            let ts = now - d * 86_400;
            intel.ingest_event(
                ev(
                    &format!("s11-{d}"),
                    tracks[(d as usize) % tracks.len()].clone(),
                    ListeningEventKind::PlaybackEnd,
                    ts,
                    0.95,
                ),
                ts,
            );
        }
        intel.recalculate_decay(now);
        let mock = Arc::new(MockMusicProvider::new(tracks.clone(), artists.clone()));
        let (r, _) = run_one(
            "11_history_30_and_90_days",
            &intel,
            provider_bundle(mock),
            None,
            None,
            now,
        )
        .await;
        reports.push(r);
    }

    // 12. Slow connection & partial network errors
    {
        let intel = ListeningIntelligenceEngine::new(cfg.clone());
        let mock = Arc::new(MockMusicProvider::new(tracks, artists));
        mock.set_fail_next(true);
        let (r, _) = run_one(
            "12_partial_network_error",
            &intel,
            provider_bundle(mock),
            None,
            None,
            now,
        )
        .await;
        reports.push(r);
    }

    CandidateBenchmarkReport {
        scenarios: reports,
        sample_pool,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_benchmark_runs_all_12_scenarios() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let report = rt.block_on(run_candidate_benchmark_suite());
        println!(
            "CANDIDATE_BENCH={}",
            serde_json::to_string(&report).unwrap()
        );
        assert_eq!(report.scenarios.len(), 12);
        for s in &report.scenarios {
            assert!(s.pool_size > 0, "scenario {} had empty pool", s.scenario);
            assert!((s.duplicate_rate_after - 0.0).abs() < 1e-9);
        }
    }
}
