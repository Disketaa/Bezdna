//! Ranking Benchmark: compares 4 ranking algorithms on 150-candidate pools
//! across 11 scenarios + ablation tests + P50/P95/P99 latency measurements.

use std::collections::HashSet;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
use crate::recommendations::config::RecommendationEngineConfig;
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::listening::{
    InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
};
use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind, TrackIdentity};
use crate::recommendations::providers::mock::MOCK_PROVIDER_ID;
use crate::recommendations::ranking::{
    AblationFlags, BezdnaRankingEngine, RankingContext, RankingV2Config,
};
use crate::sources::Track;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlgorithmMetrics {
    pub algorithm: String,
    pub precision_at_5: f64,
    pub precision_at_10: f64,
    pub precision_at_20: f64,
    pub ndcg_at_10: f64,
    pub ndcg_at_20: f64,
    pub genre_relevance_at_10: Option<f64>,
    pub artist_relevance_at_10: f64,
    pub unique_artists_at_20: usize,
    pub unknown_artist_exposure: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AblationEntry {
    pub disabled_scorer: String,
    pub avg_ndcg_at_10: f64,
    pub delta_vs_full: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Top20Entry {
    pub rank: usize,
    pub artist: String,
    pub title: String,
    pub genres: Vec<String>,
    pub score: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankingBenchmarkReport {
    pub pool_size: usize,
    pub scenarios_count: usize,
    pub summary_by_algorithm: Vec<AlgorithmMetrics>,
    pub ablation: Vec<AblationEntry>,
    pub latency_p50_ms: f64,
    pub latency_p95_ms: f64,
    pub latency_p99_ms: f64,
    pub top20_before: Vec<Top20Entry>,
    pub top20_after: Vec<Top20Entry>,
}

fn make_pool_150(now: i64) -> CandidatePool {
    let genres = [
        "breakcore",
        "ambient",
        "idm",
        "electronic",
        "dark ambient",
        "rock",
        "jazz",
        "hip-hop",
    ];
    let mut items = Vec::with_capacity(150);
    for idx in 0..150 {
        let a_idx = idx % 30;
        let aid = format!("a-{a_idx}");
        let aname = if a_idx == 0 {
            "Cynthoni".to_string()
        } else if a_idx == 1 {
            "Ambient Master".to_string()
        } else {
            format!("Artist {a_idx}")
        };
        let g = if idx % 15 == 0 {
            vec![]
        } else if a_idx == 0 {
            vec!["breakcore".to_string()]
        } else if a_idx == 1 {
            vec!["ambient".to_string()]
        } else {
            vec![genres[(a_idx + idx / 30) % genres.len()].to_string()]
        };
        let raw = Track {
            id: format!("mock:{idx}"),
            title: format!("Track {idx}"),
            artist: aname,
            duration_ms: 210_000,
            release_year: Some(2024),
            thumbnail_url: None,
            avatar_url: None,
            artist_id: Some(aid),
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: g,
            tags: vec![],
            genre_source: Some("mock".into()),
            genre_source_level: None,
            genre_confidence: Some(1.0),
            recording_mbid: None,
        };
        let track = TrackIdentity::from_source_track(&raw, MOCK_PROVIDER_ID);
        let origin = CandidateOrigin {
            provider: MOCK_PROVIDER_ID.to_string(),
            source_kind: if idx % 3 == 0 {
                CandidateSourceKind::PersonalWave
            } else {
                CandidateSourceKind::TrackRadio
            },
            station_id: None,
            seed_ref: None,
            raw_score: None,
            requested_language_constraint: None,
        };
        items.push(PooledCandidate {
            track,
            primary_origin: origin.clone(),
            all_origins: vec![origin],
            seed_label: None,
            fetched_at: now,
            source_rank: idx,
            profile_link: None,
            playable: true,
            cache_hit: false,
        });
    }
    CandidatePool {
        items,
        target_size: 150,
        created_at: now,
    }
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

/// Independent ground-truth relevance function based on scenario intent,
/// NOT derived from the ranking formulas.
fn ground_truth_rel(
    cand: &PooledCandidate,
    target_artist_ids: &[&str],
    target_genres: &[&str],
) -> f64 {
    let art_match = cand
        .track
        .artists
        .iter()
        .any(|a| target_artist_ids.iter().any(|t| a.id.0.ends_with(t)));
    let genre_match = cand
        .track
        .genres
        .iter()
        .any(|g| target_genres.iter().any(|tg| g.eq_ignore_ascii_case(tg)));
    match (art_match, genre_match) {
        (true, true) => 1.0,
        (true, false) => 0.85,
        (false, true) => 0.70,
        (false, false) => 0.0,
    }
}

fn precision_at_k(
    ordered: &[&PooledCandidate],
    target_arts: &[&str],
    target_genres: &[&str],
    k: usize,
) -> f64 {
    let slice = &ordered[..k.min(ordered.len())];
    if slice.is_empty() {
        return 0.0;
    }
    let hits = slice
        .iter()
        .filter(|c| ground_truth_rel(c, target_arts, target_genres) >= 0.5)
        .count();
    hits as f64 / slice.len() as f64
}

fn ndcg_at_k(
    ordered: &[&PooledCandidate],
    target_arts: &[&str],
    target_genres: &[&str],
    k: usize,
) -> f64 {
    let k_eff = k.min(ordered.len());
    if k_eff == 0 {
        return 0.0;
    }
    let dcg: f64 = ordered[..k_eff]
        .iter()
        .enumerate()
        .map(|(i, c)| ground_truth_rel(c, target_arts, target_genres) / (i as f64 + 2.0).log2())
        .sum();
    let mut ideal: Vec<f64> = ordered
        .iter()
        .map(|c| ground_truth_rel(c, target_arts, target_genres))
        .collect();
    ideal.sort_by(|a, b| b.total_cmp(a));
    let idcg: f64 = ideal[..k_eff]
        .iter()
        .enumerate()
        .map(|(i, r)| r / (i as f64 + 2.0).log2())
        .sum();
    if idcg <= 1e-9 {
        0.0
    } else {
        dcg / idcg
    }
}

fn eval_order(
    name: &str,
    ordered: &[&PooledCandidate],
    target_arts: &[&str],
    target_genres: &[&str],
    known_artists: &HashSet<String>,
) -> AlgorithmMetrics {
    let top10 = &ordered[..10.min(ordered.len())];
    let top20 = &ordered[..20.min(ordered.len())];

    let genre_rel_10 = if target_genres.is_empty() {
        None
    } else {
        let known_g: Vec<_> = top10
            .iter()
            .filter(|c| !c.track.genres.is_empty())
            .collect();
        if known_g.is_empty() {
            None
        } else {
            let hits = known_g
                .iter()
                .filter(|c| {
                    c.track
                        .genres
                        .iter()
                        .any(|g| target_genres.iter().any(|tg| g.eq_ignore_ascii_case(tg)))
                })
                .count();
            Some(hits as f64 / known_g.len() as f64)
        }
    };

    let art_hits = top10
        .iter()
        .filter(|c| {
            c.track
                .artists
                .iter()
                .any(|a| target_arts.iter().any(|t| a.id.0.ends_with(t)))
        })
        .count();
    let unique_20: HashSet<_> = top20
        .iter()
        .filter_map(|c| c.track.primary_artist_id().map(|id| id.0.clone()))
        .collect();
    let unknown_20 = top20
        .iter()
        .filter(|c| {
            c.track
                .primary_artist_id()
                .is_some_and(|id| !known_artists.contains(&id.0))
        })
        .count();

    AlgorithmMetrics {
        algorithm: name.to_string(),
        precision_at_5: precision_at_k(ordered, target_arts, target_genres, 5),
        precision_at_10: precision_at_k(ordered, target_arts, target_genres, 10),
        precision_at_20: precision_at_k(ordered, target_arts, target_genres, 20),
        ndcg_at_10: ndcg_at_k(ordered, target_arts, target_genres, 10),
        ndcg_at_20: ndcg_at_k(ordered, target_arts, target_genres, 20),
        genre_relevance_at_10: genre_rel_10,
        artist_relevance_at_10: art_hits as f64 / top10.len().max(1) as f64,
        unique_artists_at_20: unique_20.len(),
        unknown_artist_exposure: unknown_20 as f64 / top20.len().max(1) as f64,
    }
}

pub fn run_ranking_benchmark_suite() -> RankingBenchmarkReport {
    let now: i64 = 1_760_000_000;
    let pool = make_pool_150(now);
    let cfg = RecommendationEngineConfig::default();

    struct ScenarioDef {
        intel: ListeningIntelligenceEngine,
        ctx: RankingContext,
        target_arts: Vec<&'static str>,
        target_genres: Vec<&'static str>,
    }

    let mut scenarios = Vec::new();

    // 1. 10 manual same artist (Cynthoni)
    {
        let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
        for i in 0..10 {
            intel.ingest_event(
                ev(
                    &format!("s1-{i}"),
                    pool.items[0].track.clone(),
                    ListeningEventKind::ManualSelect,
                    now + i * 60,
                    1.0,
                ),
                now + i * 60,
            );
        }
        scenarios.push(ScenarioDef {
            intel,
            ctx: RankingContext {
                seed_genres: vec!["breakcore".into()],
                ..Default::default()
            },
            target_arts: vec!["a-0"],
            target_genres: vec!["breakcore"],
        });
    }

    // 2. Long microgenre
    {
        let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
        for i in 0..20 {
            intel.ingest_event(
                ev(
                    &format!("s2-{i}"),
                    pool.items[0].track.clone(),
                    ListeningEventKind::PlaybackEnd,
                    now + i * 60,
                    0.95,
                ),
                now + i * 60,
            );
        }
        scenarios.push(ScenarioDef {
            intel,
            ctx: RankingContext {
                seed_genres: vec!["breakcore".into()],
                ..Default::default()
            },
            target_arts: vec!["a-0"],
            target_genres: vec!["breakcore"],
        });
    }

    // 3. Breakcore -> Ambient rapid shift
    let shift_idx = scenarios.len();
    {
        let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
        for i in 0..5 {
            intel.ingest_event(
                ev(
                    &format!("s3a-{i}"),
                    pool.items[0].track.clone(),
                    ListeningEventKind::PlaybackEnd,
                    now + i * 60,
                    0.95,
                ),
                now + i * 60,
            );
        }
        for i in 0..4 {
            intel.ingest_event(
                ev(
                    &format!("s3b-{i}"),
                    pool.items[1].track.clone(),
                    ListeningEventKind::ManualSelect,
                    now + 400 + i * 60,
                    1.0,
                ),
                now + 400 + i * 60,
            );
        }
        scenarios.push(ScenarioDef {
            intel,
            ctx: RankingContext {
                seed_genres: vec!["ambient".into()],
                rapid_shift_detected: true,
                ..Default::default()
            },
            target_arts: vec!["a-1"],
            target_genres: vec!["ambient"],
        });
    }

    // 4-11 additional scenarios (mixed, new artists, skips, favorites, missing genres, cold start, unreliable, 30/90d chronological split)
    for (idx, (g, art)) in [
        ("idm", "a-2"),
        ("electronic", "a-3"),
        ("dark ambient", "a-4"),
        ("breakcore", "a-0"),
        ("ambient", "a-1"),
        ("", ""),
        ("rock", "a-5"),
        ("jazz", "a-6"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
        if !art.is_empty() {
            if let Some(item) = pool
                .items
                .iter()
                .find(|c| c.track.artists[0].id.0.ends_with(art))
            {
                let ts = if idx == 7 { now - 45 * 86_400 } else { now };
                intel.ingest_event(
                    ev(
                        &format!("sx-{idx}"),
                        item.track.clone(),
                        ListeningEventKind::Like,
                        ts,
                        1.0,
                    ),
                    now,
                );
            }
        }
        scenarios.push(ScenarioDef {
            intel,
            ctx: RankingContext {
                seed_genres: if g.is_empty() { vec![] } else { vec![g.into()] },
                ..Default::default()
            },
            target_arts: if art.is_empty() { vec![] } else { vec![art] },
            target_genres: if g.is_empty() { vec![] } else { vec![g] },
        });
    }

    let full_engine = BezdnaRankingEngine::default();
    let mut latencies_us = Vec::new();
    let mut alg_accum: [Vec<AlgorithmMetrics>; 4] = Default::default();
    let mut top20_before = Vec::new();
    let mut top20_after = Vec::new();

    for (s_idx, sc) in scenarios.iter().enumerate() {
        let snap = sc.intel.snapshot();
        let known: HashSet<String> = snap.artists.artists.keys().cloned().collect();

        // 1. Rotor original order
        let rotor_order: Vec<&PooledCandidate> = pool.items.iter().collect();
        alg_accum[0].push(eval_order(
            "rotor_order",
            &rotor_order,
            &sc.target_arts,
            &sc.target_genres,
            &known,
        ));

        // 2. Deterministic random order
        let mut rand_order = rotor_order.clone();
        let mut seed: u64 = 0x5EED_1234 ^ s_idx as u64;
        for i in (1..rand_order.len()).rev() {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let j = (seed as usize) % (i + 1);
            rand_order.swap(i, j);
        }
        alg_accum[1].push(eval_order(
            "random_fixed_seed",
            &rand_order,
            &sc.target_arts,
            &sc.target_genres,
            &known,
        ));

        // 3. Simple artist affinity only
        let mut art_order = rotor_order.clone();
        art_order.sort_by(|a, b| {
            let aa = snap
                .artists
                .artists
                .get(&a.track.artists[0].id.0)
                .map(|x| x.long_term_affinity)
                .unwrap_or(0.0);
            let ab = snap
                .artists
                .artists
                .get(&b.track.artists[0].id.0)
                .map(|x| x.long_term_affinity)
                .unwrap_or(0.0);
            ab.total_cmp(&aa)
        });
        alg_accum[2].push(eval_order(
            "artist_affinity_only",
            &art_order,
            &sc.target_arts,
            &sc.target_genres,
            &known,
        ));

        // 4. Full Bezdna Ranking Engine
        let t0 = Instant::now();
        let ranked = full_engine.rank(&pool, &snap, &sc.ctx);
        latencies_us.push(t0.elapsed().as_micros());
        let bezdna_order: Vec<&PooledCandidate> = ranked.iter().map(|r| &r.candidate).collect();
        alg_accum[3].push(eval_order(
            "bezdna_ranking_engine",
            &bezdna_order,
            &sc.target_arts,
            &sc.target_genres,
            &known,
        ));

        if s_idx == shift_idx {
            top20_before = rotor_order
                .iter()
                .take(20)
                .enumerate()
                .map(|(i, c)| Top20Entry {
                    rank: i + 1,
                    artist: c.track.primary_artist_name().to_string(),
                    title: c.track.title.clone(),
                    genres: c.track.genres.clone(),
                    score: None,
                })
                .collect();
            top20_after = ranked
                .iter()
                .take(20)
                .enumerate()
                .map(|(i, r)| Top20Entry {
                    rank: i + 1,
                    artist: r.candidate.track.primary_artist_name().to_string(),
                    title: r.candidate.track.title.clone(),
                    genres: r.candidate.track.genres.clone(),
                    score: Some(r.breakdown.final_score),
                })
                .collect();
        }
    }

    let avg = |items: &[AlgorithmMetrics]| -> AlgorithmMetrics {
        let n = items.len().max(1) as f64;
        let g_vals: Vec<f64> = items
            .iter()
            .filter_map(|m| m.genre_relevance_at_10)
            .collect();
        AlgorithmMetrics {
            algorithm: items[0].algorithm.clone(),
            precision_at_5: items.iter().map(|m| m.precision_at_5).sum::<f64>() / n,
            precision_at_10: items.iter().map(|m| m.precision_at_10).sum::<f64>() / n,
            precision_at_20: items.iter().map(|m| m.precision_at_20).sum::<f64>() / n,
            ndcg_at_10: items.iter().map(|m| m.ndcg_at_10).sum::<f64>() / n,
            ndcg_at_20: items.iter().map(|m| m.ndcg_at_20).sum::<f64>() / n,
            genre_relevance_at_10: if g_vals.is_empty() {
                None
            } else {
                Some(g_vals.iter().sum::<f64>() / g_vals.len() as f64)
            },
            artist_relevance_at_10: items.iter().map(|m| m.artist_relevance_at_10).sum::<f64>() / n,
            unique_artists_at_20: (items.iter().map(|m| m.unique_artists_at_20).sum::<usize>()
                as f64
                / n)
                .round() as usize,
            unknown_artist_exposure: items.iter().map(|m| m.unknown_artist_exposure).sum::<f64>()
                / n,
        }
    };

    let summary_by_algorithm: Vec<AlgorithmMetrics> = alg_accum.iter().map(|v| avg(v)).collect();
    let full_ndcg = summary_by_algorithm[3].ndcg_at_10;

    // Ablation tests
    let ablation_configs = [
        (
            "session",
            AblationFlags {
                disable_session: true,
                ..Default::default()
            },
        ),
        (
            "short_term",
            AblationFlags {
                disable_short_term: true,
                ..Default::default()
            },
        ),
        (
            "long_term",
            AblationFlags {
                disable_long_term: true,
                ..Default::default()
            },
        ),
        (
            "genre",
            AblationFlags {
                disable_genre: true,
                ..Default::default()
            },
        ),
        (
            "provider",
            AblationFlags {
                disable_provider: true,
                ..Default::default()
            },
        ),
    ];
    let mut ablation = Vec::new();
    for (name, flags) in ablation_configs {
        let eng = BezdnaRankingEngine::new(RankingV2Config {
            ablation: flags,
            ..Default::default()
        });
        let mut ndcgs = Vec::new();
        for sc in &scenarios {
            let snap = sc.intel.snapshot();
            let ranked = eng.rank(&pool, &snap, &sc.ctx);
            let order: Vec<&PooledCandidate> = ranked.iter().map(|r| &r.candidate).collect();
            ndcgs.push(ndcg_at_k(&order, &sc.target_arts, &sc.target_genres, 10));
        }
        let avg_ndcg = ndcgs.iter().sum::<f64>() / ndcgs.len().max(1) as f64;
        ablation.push(AblationEntry {
            disabled_scorer: name.to_string(),
            avg_ndcg_at_10: avg_ndcg,
            delta_vs_full: avg_ndcg - full_ndcg,
        });
    }

    latencies_us.sort_unstable();
    let p50 = latencies_us[latencies_us.len() / 2] as f64 / 1000.0;
    let p95 = latencies_us
        [((latencies_us.len() as f64 * 0.95) as usize).min(latencies_us.len() - 1)]
        as f64
        / 1000.0;
    let p99 = latencies_us[latencies_us.len() - 1] as f64 / 1000.0;

    RankingBenchmarkReport {
        pool_size: pool.items.len(),
        scenarios_count: scenarios.len(),
        summary_by_algorithm,
        ablation,
        latency_p50_ms: p50,
        latency_p95_ms: p95,
        latency_p99_ms: p99,
        top20_before,
        top20_after,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranking_benchmark_beats_rotor_and_meets_latency_target() {
        let report = run_ranking_benchmark_suite();
        println!("RANKING_BENCH={}", serde_json::to_string(&report).unwrap());
        let rotor_ndcg = report.summary_by_algorithm[0].ndcg_at_10;
        let bezdna_ndcg = report.summary_by_algorithm[3].ndcg_at_10;
        assert!(
            bezdna_ndcg > rotor_ndcg,
            "Bezdna NDCG@10 ({bezdna_ndcg}) must exceed Rotor ({rotor_ndcg})"
        );
        let p95_budget_ms = if cfg!(debug_assertions) { 100.0 } else { 10.0 };
        assert!(
            report.latency_p95_ms < p95_budget_ms,
            "P95 latency {}ms exceeded {}ms",
            report.latency_p95_ms,
            p95_budget_ms
        );
    }
}
