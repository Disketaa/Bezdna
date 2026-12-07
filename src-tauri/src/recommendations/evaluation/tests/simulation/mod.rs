use super::*;
use crate::recommendations::language::LanguageHint;

mod benchmarks;
mod representative_cases;
use representative_cases::*;
mod holdout;
mod regression;
mod starvation;

#[test]
#[ignore = "long-running Day30 performance measurement"]
fn simulation_day30_journal_performance() {
    use std::hash::{Hash, Hasher};
    let catalog = build_simulation_catalog(60, 10);
    let mut trace = Vec::new();
    let started = Instant::now();
    let mut row = simulate_single_run_with_snapshot_mode(
        SimulationHorizon::Day30,
        BaselineAlgorithm::FullBezdnaDive,
        UserPersona::MixedTaste,
        101,
        &catalog,
        None,
        None,
        None,
        false,
        Some(&mut trace),
    );
    let elapsed = started.elapsed();
    row.avg_step_us = 0.0;
    let mut digest = std::collections::hash_map::DefaultHasher::new();
    trace.hash(&mut digest);
    println!(
        "Day30 wall={elapsed:?} trace_hash={} row={}",
        digest.finish(),
        serde_json::to_string(&row).unwrap()
    );
}

fn compare_snapshot_modes(horizon: SimulationHorizon, algorithm: BaselineAlgorithm) {
    let catalog = build_simulation_catalog(60, 10);
    let mut traces = [Vec::new(), Vec::new()];
    let mut rows = Vec::new();
    for (full, trace) in [true, false].into_iter().zip(traces.iter_mut()) {
        let started = Instant::now();
        let mut row = simulate_single_run_with_snapshot_mode(
            horizon,
            algorithm,
            UserPersona::MixedTaste,
            101,
            &catalog,
            None,
            None,
            None,
            full,
            Some(trace),
        );
        println!(
            "{horizon:?} {algorithm:?} full_snapshot={full}: {:?}, avg_step_us={}",
            started.elapsed(),
            row.avg_step_us
        );
        row.avg_step_us = 0.0;
        rows.push(serde_json::to_value(row).unwrap());
    }
    assert_eq!(traces[0], traces[1]);
    assert_eq!(rows[0], rows[1]);
}

#[test]
fn simulation_snapshot_equivalence() {
    for algorithm in [
        BaselineAlgorithm::RankingOnly,
        BaselineAlgorithm::RankingFixedCooldown,
        BaselineAlgorithm::RankingAdaptiveFatigue,
        BaselineAlgorithm::FullBezdnaDive,
    ] {
        compare_snapshot_modes(SimulationHorizon::Day1, algorithm);
    }
}

#[test]
#[ignore = "long-running representative performance comparison"]
fn simulation_snapshot_long_comparison() {
    compare_snapshot_modes(SimulationHorizon::Day30, BaselineAlgorithm::FullBezdnaDive);
}

#[test]
fn simulation_baselines_are_deterministic() {
    let catalog = build_simulation_catalog(60, 10);
    for &algorithm in BaselineAlgorithm::all() {
        let run = || {
            simulate_single_run(
                SimulationHorizon::Day1,
                algorithm,
                UserPersona::MixedTaste,
                101,
                &catalog,
                None,
                None,
            )
        };
        let mut first = run();
        let mut second = run();
        first.avg_step_us = 0.0;
        second.avg_step_us = 0.0;
        assert_eq!(
            serde_json::to_value(first).unwrap(),
            serde_json::to_value(second).unwrap()
        );
    }
}

#[test]
#[ignore = "full evaluation: Day1/Day7/Day30, all personas x algorithms, 2 seeds; run explicitly, preferably --release"]
fn simulation_full_evaluation_suite() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let report = rt.block_on(run_full_simulation_suite());
    let full_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("evaluation_reports");

    assert!(!report.baseline_summaries.is_empty());
    assert!(!report.detailed_rows.is_empty());
    assert!(full_dir.join("simulation_report.json").exists());
    assert!(full_dir.join("simulation_report.csv").exists());
    assert!(full_dir.join("simulation_report.html").exists());

    assert!(report.robustness.api_error_graceful);
    assert!(report.robustness.missing_genre_safe);
    assert!(report.robustness.unplayable_filtered);
    assert!(report.robustness.rapid_toggle_consistent);
    assert!(report.robustness.manual_queue_1000_preserved);
    assert!(report.robustness.sqlite_restart_preserved);
    assert!(report.robustness.volume_feedback_disabled_by_default);
    assert!((report.robustness.volume_feedback_boost_signal - 0.2).abs() < 1e-6);
    assert_eq!(report.robustness.volume_feedback_decrease_signal, 0.0);

    println!("=== BASELINE SUMMARY ===");
    for s in &report.baseline_summaries {
        println!(
            "[{}] {:30} | accept={:.1}% skip={:.1}% genre={:.1}% tr_rep={:.1}% ar_rep={:.1}% consec={:.1}% uniq_ar={:.1} new_ar={:.1}% intent={:.1}% forced={:.1}% starv={:.1}% step={:.1}us",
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
            s.starvation_rate * 100.0,
            s.avg_step_us,
        );
    }
    println!("=== GENRE VS ARTIST ===");
    println!("{:?}", report.genre_vs_artist);
    println!("=== CALIBRATION ===");
    for c in &report.calibration {
        println!("{:?}", c);
    }
    println!("=== POOL SCALING (DEBUG) ===");
    for p in &report.pool_scaling {
        println!("{:?}", p);
    }
    println!("=== ROBUSTNESS ===");
    println!("{:?}", report.robustness);
    println!("Reports written to: {}", full_dir.display());
}

#[test]
fn simulation_release_perf() {
    let scaling = run_pool_scaling_benchmark();
    println!("=== POOL SCALING PERF ===");
    for p in &scaling {
        println!(
            "pool={} avg={:.1}us p95={:.1}us",
            p.pool_size, p.avg_step_us, p.p95_step_us
        );
    }
    assert_eq!(scaling.len(), 5);
}

fn synth_decision_or_rejection(
    id: &str,
    artist_id: &str,
    compat_score: f64,
    reason: Option<crate::recommendations::discovery::diagnostics::DiscoveryRejectionReason>,
) -> (
    crate::recommendations::discovery::diagnostics::DiscoveryDecision,
    Option<crate::recommendations::discovery::diagnostics::DiscoveryRejection>,
) {
    use crate::recommendations::discovery::diagnostics::{
        DiscoveryDecision, DiscoveryReason, DiscoveryRejection,
    };
    use crate::recommendations::discovery::exploration::ExplorationMode;
    use crate::recommendations::discovery::familiarity::FamiliarityCategory;
    use crate::recommendations::ranking::config::RankingV2Config;
    use crate::recommendations::ranking::engine::BezdnaRankingEngine;
    use crate::recommendations::ranking::scoring::RankingContext;

    let raw = Track {
        id: format!("ym:{id}"),
        title: format!("Title {id}"),
        artist: format!("Artist {artist_id}"),
        duration_ms: 200_000,
        release_year: Some(2022),
        thumbnail_url: None,
        avatar_url: None,
        artist_id: Some(artist_id.to_string()),
        artist_credits: vec![],
        permalink_url: None,
        playable: true,
        unavailable_kind: None,
        unavailable_reason: None,
        genres: vec!["electronic".into()],
        tags: vec![],
        genre_source: Some("yandex".into()),
        genre_source_level: None,
        genre_confidence: Some(0.9),
        recording_mbid: None,
    };
    let track = TrackIdentity::from_source_track(&raw, "yandex");
    let origin = CandidateOrigin {
        provider: "yandex".into(),
        source_kind: CandidateSourceKind::TrackRadio,
        seed_ref: Some("1".into()),
        station_id: None,
        raw_score: None,
        requested_language_constraint: None,
    };
    let cand = PooledCandidate {
        track,
        primary_origin: origin.clone(),
        all_origins: vec![origin],
        seed_label: None,
        fetched_at: 1_750_000_000,
        source_rank: 0,
        profile_link: None,
        playable: true,
        cache_hit: false,
    };
    let intel = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
    let snap = intel.snapshot();
    let ranker = BezdnaRankingEngine::new(RankingV2Config::default());
    let pool = CandidatePool {
        items: vec![cand],
        target_size: 10,
        created_at: 1_750_000_000,
    };
    let ranked = ranker.rank(&pool, &snap, &RankingContext::default());
    let fatigue = FatigueEngine::new(FatigueConfig::default());
    let mut fat_item = fatigue
        .apply(ranked, &HashSet::new(), &HashSet::new(), 1, 1_750_000_000)
        .items
        .into_iter()
        .next()
        .unwrap();
    fat_item.item.breakdown.context_compatibility.score = compat_score;
    fat_item.item.breakdown.final_score = compat_score;
    let dec = DiscoveryDecision {
        item: fat_item.clone(),
        category: FamiliarityCategory::RelatedArtist,
        reason: DiscoveryReason::SimilarArtistDiscovery,
        fallback_state: "Primary".into(),
        confidence: 0.8,
        exploration_mode: ExplorationMode::Balanced,
        novelty: 1.0,
        explanation: "test".into(),
    };
    let rej = reason.map(|r| DiscoveryRejection {
        item: fat_item,
        category: FamiliarityCategory::RelatedArtist,
        reason: r,
        fallback_state: Some("test".into()),
    });
    (dec, rej)
}
