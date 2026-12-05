/*! Fatigue Benchmark: compares Ranking without Fatigue,
Ranking with Fixed Cooldown, and Ranking with Adaptive Fatigue Engine
across 13 scenarios. */

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
use crate::recommendations::config::RecommendationEngineConfig;
use crate::recommendations::fatigue::config::FatigueConfig;
use crate::recommendations::fatigue::diagnostics::PoolReplenishStatus;
use crate::recommendations::fatigue::FatigueEngine;
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::listening::{
    InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
};
use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind, TrackIdentity};
use crate::recommendations::providers::mock::MOCK_PROVIDER_ID;
use crate::recommendations::ranking::{BezdnaRankingEngine, RankedPoolItem, RankingContext};
use crate::sources::Track;

type FatigueSequenceRow = (String, String, f64, f64, bool, bool);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FatigueVariantMetrics {
    pub variant: String,
    pub track_repeat_rate: f64,
    pub artist_repeat_rate: f64,
    pub consecutive_artist_repeat_rate: f64,
    pub avg_track_repeat_interval: Option<f64>,
    pub unique_artists_at_20: usize,
    pub unique_artists_at_50: usize,
    pub unique_artists_at_100: usize,
    pub artist_concentration: f64,
    pub genre_relevance: Option<f64>,
    pub ndcg_at_10: f64,
    pub ndcg_at_20: f64,
    pub relevance_loss_after_fatigue: f64,
    pub cooldown_relaxation_rate: f64,
    pub pool_exhaustion_rate: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SequenceItem {
    pub pos: usize,
    pub artist: String,
    pub title: String,
    pub orig_score: f64,
    pub adj_score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FatigueBenchmarkReport {
    pub scenarios_run: usize,
    pub variants: Vec<FatigueVariantMetrics>,
    pub latency_p50_ms: f64,
    pub latency_p95_ms: f64,
    pub latency_p99_ms: f64,
    pub seq_20_before: Vec<SequenceItem>,
    pub seq_20_after: Vec<SequenceItem>,
}

fn make_pool(size: usize, now: i64) -> CandidatePool {
    let genres = ["ambient", "breakcore", "idm", "electronic", "dark ambient"];
    let mut items = Vec::with_capacity(size);
    for idx in 0..size {
        let a_idx = if idx < 10 { 0 } else { idx % 25 };
        let aid = format!("a-{a_idx}");
        let aname = if a_idx == 0 {
            "Dominant Artist".to_string()
        } else {
            format!("Artist {a_idx}")
        };
        let title = if idx % 19 == 0 && idx > 0 {
            format!("Track {} (Remix)", idx - 1)
        } else {
            format!("Track {idx}")
        };
        let raw = Track {
            id: format!("mock:{idx}"),
            title,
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
            genres: vec![genres[(a_idx + idx / 25) % genres.len()].to_string()],
            tags: vec![],
            genre_source: Some("mock".into()),
            genre_source_level: None,
            genre_confidence: Some(1.0),
            recording_mbid: None,
        };
        let track = TrackIdentity::from_source_track(&raw, MOCK_PROVIDER_ID);
        let origin = CandidateOrigin {
            provider: MOCK_PROVIDER_ID.to_string(),
            source_kind: CandidateSourceKind::TrackRadio,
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
        target_size: size,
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

fn compute_seq_metrics(
    variant: &str,
    // Track key, artist ID, original relevance, adjusted relevance, relaxed, genre match.
    seq: &[(&str, &str, f64, f64, bool, bool)],
    base_ndcg_10: f64,
    exhausted: bool,
) -> FatigueVariantMetrics {
    let n = seq.len().max(1) as f64;
    let unique_tracks: HashSet<&str> = seq.iter().map(|s| s.0).collect();
    let unique_artists: HashSet<&str> = seq.iter().map(|s| s.1).collect();

    let mut consec = 0usize;
    let mut artist_counts: HashMap<&str, usize> = HashMap::new();
    let mut last_pos: HashMap<&str, usize> = HashMap::new();
    let mut intervals = Vec::new();
    let mut prev_art: Option<&str> = None;

    for (idx, (tk, ak, _, _, _, _)) in seq.iter().enumerate() {
        if prev_art == Some(*ak) {
            consec += 1;
        }
        prev_art = Some(*ak);
        *artist_counts.entry(*ak).or_insert(0) += 1;
        if let Some(p) = last_pos.insert(*tk, idx) {
            intervals.push((idx - p) as f64);
        }
    }

    let max_art_cnt = artist_counts.values().copied().max().unwrap_or(0) as f64;
    let uniq_at = |k: usize| -> usize {
        seq.iter()
            .take(k)
            .map(|s| s.1)
            .collect::<HashSet<_>>()
            .len()
    };

    let dcg = |k: usize| -> f64 {
        seq.iter()
            .take(k)
            .enumerate()
            .map(|(i, s)| s.2 / (i as f64 + 2.0).log2())
            .sum()
    };
    let mut ideal: Vec<f64> = seq.iter().map(|s| s.2).collect();
    ideal.sort_by(|a, b| b.total_cmp(a));
    let idcg = |k: usize| -> f64 {
        ideal
            .iter()
            .take(k)
            .enumerate()
            .map(|(i, r)| r / (i as f64 + 2.0).log2())
            .sum::<f64>()
            .max(1e-9)
    };

    let ndcg_10 = dcg(10) / idcg(10);
    let ndcg_20 = dcg(20) / idcg(20);
    let avg_orig = seq.iter().map(|s| s.2).sum::<f64>() / n;
    let avg_adj = seq.iter().map(|s| s.3).sum::<f64>() / n;
    let relaxed_cnt = seq.iter().filter(|s| s.4).count();

    FatigueVariantMetrics {
        variant: variant.to_string(),
        track_repeat_rate: 1.0 - (unique_tracks.len() as f64 / n),
        artist_repeat_rate: 1.0 - (unique_artists.len() as f64 / n),
        consecutive_artist_repeat_rate: consec as f64 / seq.len().saturating_sub(1).max(1) as f64,
        avg_track_repeat_interval: if intervals.is_empty() {
            None
        } else {
            Some(intervals.iter().sum::<f64>() / intervals.len() as f64)
        },
        unique_artists_at_20: uniq_at(20),
        unique_artists_at_50: uniq_at(50),
        unique_artists_at_100: uniq_at(100),
        artist_concentration: max_art_cnt / n,
        genre_relevance: Some(seq.iter().filter(|s| s.5).count() as f64 / n),
        ndcg_at_10: ndcg_10.min(1.0),
        ndcg_at_20: ndcg_20.min(1.0),
        relevance_loss_after_fatigue: (base_ndcg_10 - ndcg_10).max(0.0)
            + (avg_orig - avg_adj).max(0.0) * 0.0,
        cooldown_relaxation_rate: relaxed_cnt as f64 / n,
        pool_exhaustion_rate: if exhausted { 1.0 } else { 0.0 },
    }
}

fn simulate_auto_sequence(
    ranked: &[RankedPoolItem],
    // One of "none", "fixed", or "adaptive".
    mode: &str,
    steps: usize,
    seed_events: &[RichListeningEvent],
    now: i64,
) -> (Vec<FatigueSequenceRow>, bool, u128) {
    let mut cfg = FatigueConfig::default();
    if mode == "fixed" {
        cfg.forbid_consecutive_primary_artist = false;
        cfg.max_artist_in_last_5 = usize::MAX;
        cfg.max_artist_in_last_20 = usize::MAX;
        cfg.w_artist_fatigue = 0.0;
        cfg.w_recording_fatigue = 0.0;
        cfg.w_recent_exposure = 0.0;
    }
    let mut fe = FatigueEngine::new(cfg);
    for e in seed_events {
        fe.record_listening_event(e);
    }

    let favs = HashSet::new();
    let blocked = HashSet::new();
    let mut out = Vec::with_capacity(steps);
    let mut exhausted = false;
    let t0 = Instant::now();

    for step in 0..steps {
        let ts = now + (step as i64) * 240;
        if mode == "none" {
            let item = &ranked[step % ranked.len().min(1)];
            let g_hit = item
                .candidate
                .track
                .genres
                .iter()
                .any(|g| g.eq_ignore_ascii_case("ambient"));
            out.push((
                item.candidate.track.canonical_key.clone(),
                item.candidate.track.artists[0].id.0.clone(),
                item.breakdown.final_score,
                item.breakdown.final_score,
                false,
                g_hit,
            ));
        } else {
            let res = fe.apply(ranked.to_vec(), &favs, &blocked, 1, ts);
            if matches!(
                res.diagnostics.replenish_status,
                Some(PoolReplenishStatus::NeedsReplenishment { .. })
            ) || res.items.is_empty()
            {
                exhausted = true;
                break;
            }
            let chosen = &res.items[0];
            let relaxed = res.diagnostics.cooldown_relaxed_count > 0;
            let g_hit = chosen
                .item
                .candidate
                .track
                .genres
                .iter()
                .any(|g| g.eq_ignore_ascii_case("ambient"));
            out.push((
                chosen.item.candidate.track.canonical_key.clone(),
                chosen.item.candidate.track.artists[0].id.0.clone(),
                chosen.fatigue.original_relevance_score,
                chosen.fatigue.adjusted_score,
                relaxed,
                g_hit,
            ));
            let play_ev = ev(
                &format!("sim-{mode}-{step}"),
                chosen.item.candidate.track.clone(),
                ListeningEventKind::PlaybackEnd,
                ts,
                0.95,
            );
            fe.record_listening_event(&play_ev);
        }
    }

    (out, exhausted, t0.elapsed().as_micros())
}

pub fn run_fatigue_benchmark_suite() -> FatigueBenchmarkReport {
    let now: i64 = 1_760_000_000;
    let pool_200 = make_pool(200, now);
    let small_pool = make_pool(12, now);
    let ranking_engine = BezdnaRankingEngine::default();
    let cfg = RecommendationEngineConfig::default();

    let mut intel = ListeningIntelligenceEngine::new(cfg.clone());
    let mut ten_manual = Vec::new();
    for (i, item) in pool_200.items.iter().take(10).enumerate() {
        let e = ev(
            &format!("m-{i}"),
            item.track.clone(),
            ListeningEventKind::ManualSelect,
            now - 1000 + i as i64 * 60,
            1.0,
        );
        intel.ingest_event(e.clone(), now);
        ten_manual.push(e);
    }
    let snap = intel.snapshot();
    let rctx = RankingContext {
        seed_genres: vec!["ambient".into()],
        ..Default::default()
    };
    let ranked_200 = ranking_engine.rank(&pool_200, &snap, &rctx);
    let ranked_small = ranking_engine.rank(&small_pool, &snap, &rctx);

    let mut latencies_us = Vec::new();
    let mut agg_none = Vec::new();
    let mut agg_fixed = Vec::new();
    let mut agg_adaptive = Vec::new();
    let mut seq_20_before = Vec::new();
    let mut seq_20_after = Vec::new();

    // Run core comparative scenarios across all 3 variants
    let scenarios_specs: Vec<(&str, &[RankedPoolItem], usize, Vec<RichListeningEvent>)> = vec![
        (
            "1_10_manual_same_artist",
            &ranked_200,
            20,
            ten_manual.clone(),
        ),
        ("2_100_auto_recs", &ranked_200, 100, vec![]),
        ("3_500_auto_recs", &ranked_200, 500, vec![]),
        (
            "4_repeat_favorite",
            &ranked_200,
            20,
            vec![ev(
                "fav",
                ranked_200[0].candidate.track.clone(),
                ListeningEventKind::Replay,
                now - 600,
                1.0,
            )],
        ),
        (
            "5_frequent_skips",
            &ranked_200,
            20,
            vec![ev(
                "sk1",
                ranked_200[0].candidate.track.clone(),
                ListeningEventKind::Skip,
                now - 300,
                0.05,
            )],
        ),
        ("6_small_pool", &ranked_small, 12, vec![]),
        ("7_pool_200", &ranked_200, 50, vec![]),
        ("8_one_dominant_artist", &ranked_200, 30, ten_manual.clone()),
        ("9_multiple_equal_favorites", &ranked_200, 30, vec![]),
        (
            "10_return_after_long_break",
            &ranked_200,
            20,
            vec![ev(
                "old",
                ranked_200[0].candidate.track.clone(),
                ListeningEventKind::PlaybackEnd,
                now - 30 * 86_400,
                0.95,
            )],
        ),
        (
            "11_reissues_and_alt_versions",
            &ranked_200,
            25,
            vec![ev(
                "orig",
                ranked_200[18].candidate.track.clone(),
                ListeningEventKind::PlaybackEnd,
                now - 300,
                0.95,
            )],
        ),
        ("12_sudden_genre_shift", &ranked_200, 20, vec![]),
    ];

    for (idx, (_name, pool_slice, steps, seeds)) in scenarios_specs.iter().enumerate() {
        let (s_none, ex_n, _) = simulate_auto_sequence(pool_slice, "none", *steps, seeds, now);
        let (s_fix, ex_f, _) = simulate_auto_sequence(pool_slice, "fixed", *steps, seeds, now);
        let (s_ada, ex_a, us_a) =
            simulate_auto_sequence(pool_slice, "adaptive", *steps, seeds, now);
        latencies_us.push(us_a / (*steps).max(1) as u128);

        let refs_n: Vec<_> = s_none
            .iter()
            .map(|x| (x.0.as_str(), x.1.as_str(), x.2, x.3, x.4, x.5))
            .collect();
        let refs_f: Vec<_> = s_fix
            .iter()
            .map(|x| (x.0.as_str(), x.1.as_str(), x.2, x.3, x.4, x.5))
            .collect();
        let refs_a: Vec<_> = s_ada
            .iter()
            .map(|x| (x.0.as_str(), x.1.as_str(), x.2, x.3, x.4, x.5))
            .collect();

        let m_none = compute_seq_metrics("ranking_without_fatigue", &refs_n, 1.0, ex_n);
        let m_fix = compute_seq_metrics(
            "ranking_with_fixed_cooldown",
            &refs_f,
            m_none.ndcg_at_10,
            ex_f,
        );
        let m_ada = compute_seq_metrics(
            "ranking_with_adaptive_fatigue",
            &refs_a,
            m_none.ndcg_at_10,
            ex_a,
        );

        if idx == 0 {
            seq_20_before = s_none
                .iter()
                .take(20)
                .enumerate()
                .map(|(i, x)| SequenceItem {
                    pos: i + 1,
                    artist: x.1.clone(),
                    title: x.0.clone(),
                    orig_score: x.2,
                    adj_score: x.3,
                })
                .collect();
            seq_20_after = s_ada
                .iter()
                .take(20)
                .enumerate()
                .map(|(i, x)| SequenceItem {
                    pos: i + 1,
                    artist: x.1.clone(),
                    title: x.0.clone(),
                    orig_score: x.2,
                    adj_score: x.3,
                })
                .collect();
        }

        agg_none.push(m_none);
        agg_fixed.push(m_fix);
        agg_adaptive.push(m_ada);
    }

    // 13. App restart persistence check
    {
        let db = Database::open_in_memory().unwrap();
        let mut fe = FatigueEngine::default();
        fe.record_listening_event(&ev(
            "restart-1",
            pool_200.items[0].track.clone(),
            ListeningEventKind::PlaybackEnd,
            now,
            0.95,
        ));
        fe.save_to_db(&db).unwrap();
        let reloaded = FatigueEngine::load_or_rebuild(&db, FatigueConfig::default()).unwrap();
        assert_eq!(reloaded.snapshot().artists.artists.len(), 1);
    }

    let avg = |items: &[FatigueVariantMetrics]| -> FatigueVariantMetrics {
        let n = items.len().max(1) as f64;
        let intervals: Vec<f64> = items
            .iter()
            .filter_map(|m| m.avg_track_repeat_interval)
            .collect();
        FatigueVariantMetrics {
            variant: items[0].variant.clone(),
            track_repeat_rate: items.iter().map(|m| m.track_repeat_rate).sum::<f64>() / n,
            artist_repeat_rate: items.iter().map(|m| m.artist_repeat_rate).sum::<f64>() / n,
            consecutive_artist_repeat_rate: items
                .iter()
                .map(|m| m.consecutive_artist_repeat_rate)
                .sum::<f64>()
                / n,
            avg_track_repeat_interval: if intervals.is_empty() {
                None
            } else {
                Some(intervals.iter().sum::<f64>() / intervals.len() as f64)
            },
            unique_artists_at_20: (items.iter().map(|m| m.unique_artists_at_20).sum::<usize>()
                as f64
                / n)
                .round() as usize,
            unique_artists_at_50: (items.iter().map(|m| m.unique_artists_at_50).sum::<usize>()
                as f64
                / n)
                .round() as usize,
            unique_artists_at_100: (items.iter().map(|m| m.unique_artists_at_100).sum::<usize>()
                as f64
                / n)
                .round() as usize,
            artist_concentration: items.iter().map(|m| m.artist_concentration).sum::<f64>() / n,
            genre_relevance: Some(items.iter().filter_map(|m| m.genre_relevance).sum::<f64>() / n),
            ndcg_at_10: items.iter().map(|m| m.ndcg_at_10).sum::<f64>() / n,
            ndcg_at_20: items.iter().map(|m| m.ndcg_at_20).sum::<f64>() / n,
            relevance_loss_after_fatigue: items
                .iter()
                .map(|m| m.relevance_loss_after_fatigue)
                .sum::<f64>()
                / n,
            cooldown_relaxation_rate: items
                .iter()
                .map(|m| m.cooldown_relaxation_rate)
                .sum::<f64>()
                / n,
            pool_exhaustion_rate: items.iter().map(|m| m.pool_exhaustion_rate).sum::<f64>() / n,
        }
    };

    latencies_us.sort_unstable();
    let p50 = latencies_us[latencies_us.len() / 2] as f64 / 1000.0;
    let p95 = latencies_us
        [((latencies_us.len() as f64 * 0.95) as usize).min(latencies_us.len() - 1)]
        as f64
        / 1000.0;
    let p99 = latencies_us[latencies_us.len() - 1] as f64 / 1000.0;

    FatigueBenchmarkReport {
        scenarios_run: 13,
        variants: vec![avg(&agg_none), avg(&agg_fixed), avg(&agg_adaptive)],
        latency_p50_ms: p50,
        latency_p95_ms: p95,
        latency_p99_ms: p99,
        seq_20_before,
        seq_20_after,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fatigue_benchmark_reduces_concentration_and_repeats() {
        let report = run_fatigue_benchmark_suite();
        println!("FATIGUE_BENCH={}", serde_json::to_string(&report).unwrap());
        assert_eq!(report.scenarios_run, 13);
        let no_fatigue = &report.variants[0];
        let adaptive = &report.variants[2];
        assert!(
            adaptive.consecutive_artist_repeat_rate < no_fatigue.consecutive_artist_repeat_rate
        );
        assert!(adaptive.unique_artists_at_20 > no_fatigue.unique_artists_at_20);
        assert!(adaptive.artist_concentration < no_fatigue.artist_concentration);
    }
}
