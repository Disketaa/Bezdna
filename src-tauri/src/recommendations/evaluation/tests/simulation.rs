use super::*;
use crate::recommendations::language::LanguageHint;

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

#[test]
#[ignore = "representative parallelism experiment"]
fn simulation_parallelism_experiment() {
    let catalog = build_simulation_catalog(60, 10);
    let jobs = [
        (BaselineAlgorithm::RankingOnly, 101),
        (BaselineAlgorithm::RankingOnly, 202),
        (BaselineAlgorithm::FullBezdnaDive, 101),
        (BaselineAlgorithm::FullBezdnaDive, 202),
    ];
    let run = |(algorithm, seed)| {
        let mut trace = Vec::new();
        let row = simulate_single_run_with_snapshot_mode(
            SimulationHorizon::Day7,
            algorithm,
            UserPersona::MixedTaste,
            seed,
            &catalog,
            None,
            None,
            None,
            false,
            Some(&mut trace),
        );
        (row, trace)
    };
    let mut baseline = None;
    for workers in [1, 2, 4] {
        let started = Instant::now();
        let mut rows = Vec::new();
        for chunk in jobs.chunks(workers) {
            let results = std::thread::scope(|scope| {
                let handles: Vec<_> = chunk
                    .iter()
                    .copied()
                    .map(|job| scope.spawn(move || run(job)))
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap())
                    .collect::<Vec<_>>()
            });
            rows.extend(results);
        }
        let timings: Vec<_> = rows.iter().map(|(row, _)| row.avg_step_us).collect();
        println!(
            "workers={workers} wall={:?} avg_step_us={timings:?}",
            started.elapsed()
        );
        let normalized: Vec<_> = rows
            .into_iter()
            .map(|(mut row, trace)| {
                row.avg_step_us = 0.0;
                (serde_json::to_value(row).unwrap(), trace)
            })
            .collect();
        if let Some(expected) = &baseline {
            assert_eq!(&normalized, expected);
        } else {
            baseline = Some(normalized);
        }
    }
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
fn simulation_quick_evaluation() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let report = rt.block_on(run_quick_evaluation_suite());
    let quick_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("evaluation_reports_quick");

    assert!(!report.baseline_summaries.is_empty());
    assert!(!report.detailed_rows.is_empty());
    assert!(quick_dir.join("simulation_report.json").exists());
    assert!(quick_dir.join("simulation_report.csv").exists());
    assert!(quick_dir.join("simulation_report.html").exists());

    // Quick covers Day1 only: 10 personas x 7 algorithms = 70 detailed rows.
    assert_eq!(report.detailed_rows.len(), 70);
    assert!(report.detailed_rows.iter().all(|r| r.horizon == "1d"));
    assert!(report.baseline_summaries.iter().all(|s| s.horizon == "1d"));

    assert!(report.robustness.api_error_graceful);
    assert!(report.robustness.missing_genre_safe);
    assert!(report.robustness.unplayable_filtered);
    assert!(report.robustness.rapid_toggle_consistent);
    assert!(report.robustness.manual_queue_1000_preserved);
    assert!(report.robustness.sqlite_restart_preserved);
    assert!(report.robustness.volume_feedback_disabled_by_default);
    assert!((report.robustness.volume_feedback_boost_signal - 0.2).abs() < 1e-6);
    assert_eq!(report.robustness.volume_feedback_decrease_signal, 0.0);

    println!("=== QUICK EVALUATION (Day1, 10 personas x 7 algorithms, seed 101) ===");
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
    println!("Reports written to: {}", quick_dir.display());

    // Dive popularity preset evaluation (Niche / Balanced / Popular)
    let catalog = build_simulation_catalog(60, 10);

    // Catalog popularity distribution (before any gates).
    let mut cat_unknown = 0usize;
    let mut cat_niche = 0usize;
    let mut cat_mid = 0usize;
    let mut cat_popular = 0usize;
    let mut cat_listeners: Vec<u64> = Vec::new();
    for track in &catalog {
        match track.monthly_listeners {
            None => cat_unknown += 1,
            Some(l) if l < 50_000 => {
                cat_niche += 1;
                cat_listeners.push(l);
            }
            Some(l) if l <= 500_000 => {
                cat_mid += 1;
                cat_listeners.push(l);
            }
            Some(l) => {
                cat_popular += 1;
                cat_listeners.push(l);
            }
        }
    }
    cat_listeners.sort();
    let cat_median = if cat_listeners.is_empty() {
        0
    } else {
        cat_listeners[cat_listeners.len() / 2]
    };
    let cat_total = cat_unknown + cat_niche + cat_mid + cat_popular;

    println!();
    println!("=== CATALOG POPULARITY DISTRIBUTION (before Context Gate / Fatigue / Discovery) ===");
    println!(
        "  total={} unknown={} ({:.1}%) niche={} ({:.1}%) mid={} ({:.1}%) popular={} ({:.1}%) median={}",
        cat_total,
        cat_unknown,
        cat_unknown as f64 / cat_total as f64 * 100.0,
        cat_niche,
        cat_niche as f64 / cat_total as f64 * 100.0,
        cat_mid,
        cat_mid as f64 / cat_total as f64 * 100.0,
        cat_popular,
        cat_popular as f64 / cat_total as f64 * 100.0,
        cat_median
    );

    // Genre-popularity correlation for descriptive reference genres, not a seed.
    let seed_genres: &[&str] = &["ambient", "electronic"];
    let mut genre_popularity: std::collections::HashMap<String, (usize, usize, usize, usize)> =
        std::collections::HashMap::new();
    for track in &catalog {
        let tier = match track.monthly_listeners {
            None => "unknown",
            Some(l) if l < 50_000 => "niche",
            Some(l) if l <= 500_000 => "mid",
            Some(_) => "popular",
        };
        for g in &track.genres {
            let entry = genre_popularity.entry(g.clone()).or_default();
            match tier {
                "unknown" => entry.0 += 1,
                "niche" => entry.1 += 1,
                "mid" => entry.2 += 1,
                "popular" => entry.3 += 1,
                _ => {}
            }
        }
    }
    let mut genre_popularity_vec: Vec<_> = genre_popularity.into_iter().collect();
    // Sort by popular track count, descending.
    genre_popularity_vec.sort_by_key(|a| std::cmp::Reverse(a.1 .3));

    println!();
    println!("=== GENRE-POPULARITY CORRELATION (tracks per genre by popularity tier) ===");
    println!(
        "{:<25} {:>8} {:>8} {:>8} {:>10} {:>12}",
        "genre", "unknown", "niche", "mid", "popular", "reference?"
    );
    for (genre, (u, n, m, p)) in &genre_popularity_vec {
        let seed_match = seed_genres.iter().any(|sg| genre == *sg);
        println!(
            "{:<25} {:>8} {:>8} {:>8} {:>10} {:>12}",
            genre,
            u,
            n,
            m,
            p,
            if seed_match { "YES" } else { "no" }
        );
    }

    // Popular artists with seed genres.
    let popular_with_seed: usize = catalog
        .iter()
        .filter(|t| {
            t.monthly_listeners.is_some_and(|l| l > 500_000)
                && t.genres
                    .iter()
                    .any(|g| seed_genres.iter().any(|sg| g == *sg))
        })
        .count();
    let popular_total: usize = catalog
        .iter()
        .filter(|t| t.monthly_listeners.is_some_and(|l| l > 500_000))
        .count();
    println!();
    println!(
        "  Popular tracks with ambient/electronic genres: {}/{} ({:.1}%)",
        popular_with_seed,
        popular_total,
        if popular_total > 0 {
            popular_with_seed as f64 / popular_total as f64 * 100.0
        } else {
            0.0
        }
    );

    let preset_metrics = run_dive_popularity_preset_evaluation(&catalog, 0);
    let delayed = run_dive_popularity_preset_evaluation(&catalog, 10);
    let unavailable = run_dive_popularity_preset_evaluation(&catalog, usize::MAX);
    assert_eq!(preset_metrics.len(), 3);

    let niche = preset_metrics
        .iter()
        .find(|m| m.preset == "niche")
        .expect("niche");
    let balanced = preset_metrics
        .iter()
        .find(|m| m.preset == "balanced")
        .expect("balanced");
    let popular = preset_metrics
        .iter()
        .find(|m| m.preset == "popular")
        .expect("popular");

    println!();
    println!("=== DIVE POPULARITY PRESET EVALUATION (same shuffled pool, empty profile, no seed, 80 attempts) ===");
    println!(
        "{:<12} {:>14} {:>10} {:>10} {:>12} {:>12} {:>14} {:>16} {:>12}",
        "preset",
        "median_listeners",
        "niche%",
        "mid%",
        "popular%",
        "unknown%",
        "genre_match%",
        "avg_next_us",
        "starve"
    );
    for m in &preset_metrics {
        println!(
            "{:<12} {:>14} {:>9.1} {:>9.1} {:>11.1} {:>11.1} {:>13.1} {:>15} {:>11}",
            m.preset,
            m.median_listeners
                .map(|v| format!("{v:.0}"))
                .unwrap_or_else(|| "n/a".into()),
            m.pct_niche * 100.0,
            m.pct_mid * 100.0,
            m.pct_popular * 100.0,
            m.pct_unknown * 100.0,
            m.genre_match_rate * 100.0,
            m.avg_next_track_us,
            m.buffer_starvation
        );
    }

    // Regression: Balanced preserves current behavior (no extreme shifts).
    assert!(
        balanced.pct_unknown < 0.5,
        "balanced should have <50% unknown popularity"
    );

    println!(
        "  immediate median niche/balanced/popular: {:?} / {:?} / {:?}",
        niche.median_listeners, balanced.median_listeners, popular.median_listeners
    );
    for (label, rows) in [
        ("immediate", &preset_metrics),
        ("delay 10 attempts", &delayed),
        ("never", &unavailable),
    ] {
        for m in rows {
            println!("  {label}: {} tracks={}/{} cache_known={} median={:?} niche={:.1}% popular={:.1}% unknown={:.1}%", m.preset, m.total_tracks, m.attempts, m.cache_known, m.median_listeners, 100.0*m.pct_niche, 100.0*m.pct_popular, 100.0*m.pct_unknown);
        }
    }
    assert_eq!(
        unavailable[0].selected_ids, unavailable[1].selected_ids,
        "without enrichment niche must be neutral"
    );
    assert_eq!(
        unavailable[1].selected_ids, unavailable[2].selected_ids,
        "without enrichment popular must be neutral"
    );
    assert!(
        preset_metrics[0].selected_ids != preset_metrics[2].selected_ids,
        "enriched presets must affect selection"
    );
    assert!(
        niche.median_listeners < balanced.median_listeners
            && balanced.median_listeners < popular.median_listeners,
        "preset direction must differ from balanced"
    );
    for i in 0..3 {
        assert_eq!(
            &delayed[i].selected_ids[..9],
            &unavailable[i].selected_ids[..9],
            "pre-enrichment selections must match"
        );
    }
    assert!(delayed[0].cache_known > 0 && unavailable[0].cache_known == 0);

    // All presets must remain functional.
    for m in &preset_metrics {
        assert!(
            m.buffer_starvation < 80,
            "preset {} should not starve",
            m.preset
        );
        assert!(m.total_tracks > 0, "preset {} produced no tracks", m.preset);
    }
}

#[test]
fn simulation_language_affinity_evaluation() {
    use crate::recommendations::dive::{DiveSeedContext, LanguageAffinityPreset, SessionAnchor};
    use crate::recommendations::models::ExternalRef;

    let now = 1_750_000_000;
    let mut rng = SeededRng::new(775);
    let mut catalog = build_simulation_catalog(60, 10);
    let mut truth = HashMap::new();
    for (index, track) in catalog.iter_mut().enumerate() {
        let id = format!("ym:{}", 10_000 + index);
        track.external_refs.push(ExternalRef::new("yandex", &id));
        let language = match rng.next_u64() % 4 {
            0 => Some("rus"),
            1 => Some("eng"),
            2 => Some("spa"),
            _ => None,
        };
        truth.insert(track.canonical_key.clone(), (id, language));
    }
    let pool = build_pool_from_catalog(
        &catalog,
        &HashSet::new(),
        catalog.len(),
        &mut SeededRng::new(101),
        now,
    );
    let seed = DiveSeedContext::from_legacy(Some(("ym:999999".into(), "Anchor".into())), None);
    let mut results = Vec::new();
    for preset in [
        LanguageAffinityPreset::Flexible,
        LanguageAffinityPreset::Balanced,
        LanguageAffinityPreset::SourceLanguage,
    ] {
        let db = Database::open_in_memory().unwrap();
        let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            RecommendationEngineConfig::default(),
        )));
        let ctrl = DiveController::new(db, intel, None);
        {
            let mut g = ctrl.inner.lock().unwrap();
            g.config.language_affinity_preset = preset;
            g.state = DiveState::Active;
            g.pool = CandidatePool {
                items: pool.clone(),
                target_size: pool.len(),
                created_at: now,
            };
            g.seed = seed.clone();
            g.session_anchor = SessionAnchor::from_seed(&seed, now, 1);
            g.language_cache
                .insert("ym:999999".into(), (LanguageHint::known("rus", 0.95), now));
            for (id, language) in truth.values() {
                let hint = match language {
                    Some(language) => LanguageHint::known(*language, 0.95),
                    None => LanguageHint::unknown(),
                };
                g.language_cache.insert(id.clone(), (hint, now));
            }
        }
        let mut same = 0usize;
        let mut different = 0usize;
        let mut unknown = 0usize;
        for step in 0..30 {
            let step_now = now + step * 210;
            if let Some(entry) = ctrl.next_track(step_now) {
                let track = entry.track;
                match truth[&track.canonical_key].1 {
                    Some("rus") => same += 1,
                    Some(_) => different += 1,
                    None => unknown += 1,
                }
                ctrl.on_playback_event(
                    RichListeningEvent {
                        playback_id: Some(format!("lang-{preset:?}-{step}")),
                        event_id: format!("lang-event-{preset:?}-{step}"),
                        kind: ListeningEventKind::PlaybackEnd,
                        artists: track.artists.clone(),
                        track: track.clone(),
                        origin: PlaybackOrigin::Recommendation,
                        session_id: Some("lang-simulation".into()),
                        started_at: step_now,
                        ended_at: step_now + 180,
                        actual_listened_ms: 180_000,
                        duration_ms: track.duration_ms.unwrap_or(200_000),
                        completion_ratio: 0.95,
                        interruption: InterruptionReason::None,
                    },
                    None,
                    step_now + 180,
                );
            }
        }
        println!("language preset={preset:?} same={same} different={different} unknown={unknown}");
        assert!(same + different + unknown >= 20);
        results.push((same, different, unknown));
    }
    assert!(
        results[2].0 > results[0].0,
        "strong affinity should increase same-language recommendations: {results:?}"
    );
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContextGateOutcome {
    Passed,
    Rejected,
    NotEvaluated,
}

#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
struct ConfusionMatrix {
    tp: usize,
    fp: usize,
    tn: usize,
    fn_count: usize,
}

impl ConfusionMatrix {
    fn far(&self) -> Option<f64> {
        let den = self.fp + self.tn;
        (den > 0).then(|| self.fp as f64 / den as f64)
    }

    fn frr(&self) -> Option<f64> {
        let den = self.tp + self.fn_count;
        (den > 0).then(|| self.fn_count as f64 / den as f64)
    }
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
struct CaseEvaluationMetrics {
    case_name: String,
    buffer_capacity: usize,
    total_candidates: usize,
    gate_evaluated: usize,
    gate_not_evaluated: usize,
    ranking_p5: Option<f64>,
    ranking_p10: Option<f64>,
    gate_acceptance: Option<f64>,
    gate_cm: ConfusionMatrix,
    gate_far: Option<f64>,
    gate_frr: Option<f64>,
    sel_precision: Option<f64>,
    sel_cm: ConfusionMatrix,
    cap_omitted_relevant: usize,
    not_evaluated_relevant: usize,
    sel_far: Option<f64>,
    sel_frr: Option<f64>,
    filled: usize,
    starved: bool,
    artist_diversity: Option<f64>,
    comp_dups: usize,
    novelty: Option<f64>,
    mean_compat: Option<f64>,
    req_per_eligible: Option<f64>,
}

fn fmt_opt(val: Option<f64>) -> String {
    val.map_or_else(|| "N/A".to_string(), |v| format!("{v:.2}"))
}

fn opt_ratio(num: usize, den: usize) -> Option<f64> {
    (den > 0).then(|| num as f64 / den as f64)
}

fn evaluate_case_metrics(
    case_name: &str,
    candidates_truth: &[(&str, bool)],
    ranked_keys: &[&str],
    disc: &crate::recommendations::discovery::DiscoveryResult,
    provider_requests: usize,
    buffer_capacity: usize,
) -> CaseEvaluationMetrics {
    use crate::recommendations::discovery::diagnostics::DiscoveryRejectionReason;
    use crate::recommendations::discovery::familiarity::FamiliarityCategory;
    use crate::recommendations::fatigue::track::TrackFatigueStore;

    let truth_map: HashMap<&str, bool> = candidates_truth.iter().copied().collect();
    let rank_k5 = 5.min(ranked_keys.len());
    let rank_rel5 = ranked_keys
        .iter()
        .take(5)
        .filter(|k| truth_map.get(**k).copied().unwrap_or(false))
        .count();
    let rank_k10 = 10.min(ranked_keys.len());
    let rank_rel10 = ranked_keys
        .iter()
        .take(10)
        .filter(|k| truth_map.get(**k).copied().unwrap_or(false))
        .count();

    let selected_keys: HashSet<&str> = disc
        .decisions
        .iter()
        .map(|d| d.item.item.candidate.track.canonical_key.as_str())
        .collect();
    let mut gate_outcome_by_key: HashMap<&str, ContextGateOutcome> = HashMap::new();
    for dec in &disc.decisions {
        gate_outcome_by_key.insert(
            dec.item.item.candidate.track.canonical_key.as_str(),
            ContextGateOutcome::Passed,
        );
    }
    let mut buffer_omitted_keys: HashSet<&str> = HashSet::new();
    for rej in &disc.rejections {
        let key = rej.item.item.candidate.track.canonical_key.as_str();
        if matches!(rej.reason, DiscoveryRejectionReason::ContextGate) {
            gate_outcome_by_key.insert(key, ContextGateOutcome::Rejected);
        } else {
            // Post-gate rejections passed ContextGate.
            gate_outcome_by_key.insert(key, ContextGateOutcome::Passed);
            if matches!(rej.reason, DiscoveryRejectionReason::BufferLimit) {
                buffer_omitted_keys.insert(key);
            }
        }
    }

    let mut gate_cm = ConfusionMatrix::default();
    let mut gate_evaluated = 0usize;
    let mut gate_not_evaluated = 0usize;
    let mut sel_cm = ConfusionMatrix::default();
    let mut cap_omitted_relevant = 0usize;
    let mut not_evaluated_relevant = 0usize;

    for &(key, relevant) in candidates_truth {
        let gate_outcome = gate_outcome_by_key
            .get(key)
            .copied()
            .unwrap_or(ContextGateOutcome::NotEvaluated);
        match gate_outcome {
            ContextGateOutcome::Passed => {
                gate_evaluated += 1;
                if relevant {
                    gate_cm.tp += 1;
                } else {
                    gate_cm.fp += 1;
                }
            }
            ContextGateOutcome::Rejected => {
                gate_evaluated += 1;
                if relevant {
                    gate_cm.fn_count += 1;
                } else {
                    gate_cm.tn += 1;
                }
            }
            ContextGateOutcome::NotEvaluated => {
                gate_not_evaluated += 1;
            }
        }

        let selected = selected_keys.contains(key);
        let buffer_omitted = buffer_omitted_keys.contains(key);
        match (relevant, selected) {
            (true, true) => sel_cm.tp += 1,
            (false, true) => sel_cm.fp += 1,
            (false, false) => sel_cm.tn += 1,
            (true, false) => {
                if buffer_omitted {
                    cap_omitted_relevant += 1;
                } else if gate_outcome == ContextGateOutcome::NotEvaluated {
                    not_evaluated_relevant += 1;
                } else {
                    sel_cm.fn_count += 1;
                }
            }
        }
    }

    let gate_eligible = gate_cm.tp + gate_cm.fp;
    let n_sel = disc.decisions.len();
    let unique_artists: HashSet<&str> = disc
        .decisions
        .iter()
        .filter_map(|d| {
            d.item
                .item
                .candidate
                .track
                .primary_artist_id()
                .map(|a| a.0.as_str())
        })
        .collect();
    let mut comp_dups = 0usize;
    for i in 0..n_sel {
        for j in (i + 1)..n_sel {
            if TrackFatigueStore::same_recording(
                &disc.decisions[i].item.item.candidate.track,
                &disc.decisions[j].item.item.candidate.track,
            ) {
                comp_dups += 1;
            }
        }
    }
    let novel_count = disc
        .decisions
        .iter()
        .filter(|d| {
            matches!(
                d.category,
                FamiliarityCategory::RelatedArtist
                    | FamiliarityCategory::NewArtist
                    | FamiliarityCategory::AdjacentGenre
                    | FamiliarityCategory::UnexploredTerritory
            )
        })
        .count();
    let sum_compat: f64 = disc
        .decisions
        .iter()
        .map(|d| d.item.item.breakdown.context_compatibility.score)
        .sum();

    CaseEvaluationMetrics {
        case_name: case_name.to_string(),
        buffer_capacity,
        total_candidates: candidates_truth.len(),
        gate_evaluated,
        gate_not_evaluated,
        ranking_p5: opt_ratio(rank_rel5, rank_k5),
        ranking_p10: opt_ratio(rank_rel10, rank_k10),
        gate_acceptance: opt_ratio(gate_eligible, gate_evaluated),
        gate_far: gate_cm.far(),
        gate_frr: gate_cm.frr(),
        gate_cm,
        sel_precision: opt_ratio(sel_cm.tp, n_sel),
        sel_far: sel_cm.far(),
        sel_frr: sel_cm.frr(),
        sel_cm,
        cap_omitted_relevant,
        not_evaluated_relevant,
        filled: n_sel,
        starved: n_sel == 0,
        artist_diversity: opt_ratio(unique_artists.len(), n_sel),
        comp_dups,
        novelty: opt_ratio(novel_count, n_sel),
        mean_compat: (n_sel > 0).then(|| sum_compat / n_sel as f64),
        req_per_eligible: opt_ratio(provider_requests, gate_eligible),
    }
}

struct LabeledCand {
    cand: PooledCandidate,
    relevant: bool,
    label: &'static str,
}

struct CaseSpec {
    name: &'static str,
    anchor: TrackIdentity,
    seed_genres: Vec<&'static str>,
    candidates: Vec<LabeledCand>,
    provider_requests: usize,
}

fn rep_track(
    id: &str,
    artist_id: &str,
    artist: &str,
    title: &str,
    genres: &[&str],
    confidence: Option<f64>,
) -> TrackIdentity {
    let raw = Track {
        id: format!("ym:{id}"),
        title: title.to_string(),
        artist: artist.to_string(),
        duration_ms: 210_000,
        release_year: Some(2022),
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
        genre_source: confidence.map(|_| "yandex".to_string()),
        genre_source_level: None,
        genre_confidence: confidence,
        recording_mbid: None,
    };
    TrackIdentity::from_source_track(&raw, "yandex")
}

fn rep_cand(
    track: TrackIdentity,
    kind: CandidateSourceKind,
    seed_ref: Option<&str>,
    rank: usize,
    relevant: bool,
    label: &'static str,
) -> LabeledCand {
    let origin = CandidateOrigin {
        provider: "yandex".into(),
        source_kind: kind,
        seed_ref: seed_ref.map(str::to_string),
        station_id: None,
        raw_score: None,
        requested_language_constraint: None,
    };
    LabeledCand {
        cand: PooledCandidate {
            track,
            primary_origin: origin.clone(),
            all_origins: vec![origin],
            seed_label: None,
            fetched_at: 1_750_000_000,
            source_rank: rank,
            profile_link: None,
            playable: true,
            cache_hit: false,
        },
        relevant,
        label,
    }
}

fn rep_cand_multi(
    track: TrackIdentity,
    origins: Vec<(CandidateSourceKind, Option<&str>)>,
    rank: usize,
    relevant: bool,
    label: &'static str,
) -> LabeledCand {
    let all_origins: Vec<CandidateOrigin> = origins
        .into_iter()
        .map(|(kind, seed_ref)| CandidateOrigin {
            provider: "yandex".into(),
            source_kind: kind,
            seed_ref: seed_ref.map(str::to_string),
            station_id: None,
            raw_score: None,
            requested_language_constraint: None,
        })
        .collect();
    let primary_origin = all_origins[0].clone();
    LabeledCand {
        cand: PooledCandidate {
            track,
            primary_origin,
            all_origins,
            seed_label: None,
            fetched_at: 1_750_000_000,
            source_rank: rank,
            profile_link: None,
            playable: true,
            cache_hit: false,
        },
        relevant,
        label,
    }
}

fn evaluate_representative_cases(verbose: bool) -> Vec<CaseEvaluationMetrics> {
    let make_track = rep_track;
    let make_cand = rep_cand;

    let cases = vec![
        CaseSpec {
            name: "ooes -> Russian indie/electronic",
            anchor: make_track(
                "100",
                "art-ooes",
                "ooes",
                "Ночь",
                &["electronic", "witch house"],
                Some(0.9),
            ),
            seed_genres: vec!["electronic", "witch house"],
            provider_requests: 4,
            candidates: vec![
                make_cand(
                    make_track(
                        "101",
                        "art-zhan",
                        "zhanulka",
                        "ты похож на кота",
                        &["indie", "pop"],
                        Some(0.8),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-ooes"),
                    0,
                    true,
                    "genre_mismatch_similar_artist",
                ),
                make_cand(
                    make_track(
                        "102",
                        "art-ic3",
                        "IC3PEAK",
                        "Смерти больше нет",
                        &["electronic", "witch house"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::TrackRadio,
                    Some("100"),
                    1,
                    true,
                    "exact_match",
                ),
                make_cand(
                    make_track(
                        "103",
                        "art-mol",
                        "Молчат Дома",
                        "Судно",
                        &["post-punk", "synth-pop"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::ArtistRadio,
                    Some("art-ooes"),
                    2,
                    true,
                    "adjacent_scene",
                ),
                make_cand(
                    make_track(
                        "104",
                        "art-pol",
                        "polnalyubvi",
                        "Кометы",
                        &["indie pop"],
                        Some(0.8),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-ooes"),
                    3,
                    true,
                    "similar_indie",
                ),
                make_cand(
                    make_track(
                        "105",
                        "art-kedr",
                        "Kedr Livanskiy",
                        "Ariadna",
                        &["electronic"],
                        Some(0.8),
                    ),
                    CandidateSourceKind::GenreRadio,
                    Some("electronic"),
                    4,
                    true,
                    "broad_electronic",
                ),
                make_cand(
                    make_track("106", "art-dk", "DK", "Лицемер", &[], None),
                    CandidateSourceKind::TrackRadio,
                    Some("100"),
                    5,
                    true,
                    "missing_metadata",
                ),
                make_cand(
                    make_track(
                        "107",
                        "art-ic3",
                        "IC3PEAK",
                        "Смерти больше нет (Remix)",
                        &["electronic"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::TrackRadio,
                    Some("100"),
                    6,
                    true,
                    "composition_dup",
                ),
                make_cand(
                    make_track(
                        "108",
                        "art-tim",
                        "Тимати",
                        "Баклажан",
                        &["electronic", "pop"],
                        Some(0.7),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    7,
                    false,
                    "misleading_tag_incompatible",
                ),
                make_cand(
                    make_track(
                        "109",
                        "art-kirk",
                        "Филипп Киркоров",
                        "Цвет настроения синий",
                        &["pop"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    8,
                    false,
                    "incompatible_pop",
                ),
                make_cand(
                    make_track(
                        "110",
                        "art-met",
                        "Metallica",
                        "Master of Puppets",
                        &["metal"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    9,
                    false,
                    "incompatible_metal",
                ),
            ],
        },
        CaseSpec {
            name: "Монеточка -> related Russian artists",
            anchor: make_track(
                "200",
                "art-mon",
                "Монеточка",
                "Каждый раз",
                &["indie pop", "pop"],
                Some(0.9),
            ),
            seed_genres: vec!["indie pop", "pop"],
            provider_requests: 4,
            candidates: vec![
                make_cand(
                    make_track(
                        "201",
                        "art-zem",
                        "Земфира",
                        "Искала",
                        &["rock", "rusrock"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-mon"),
                    0,
                    true,
                    "artist_rel_genre_mismatch",
                ),
                make_cand(
                    make_track(
                        "202",
                        "art-noize",
                        "Noize MC",
                        "Выход в город",
                        &["hip-hop", "rap"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-mon"),
                    1,
                    true,
                    "artist_rel_genre_mismatch",
                ),
                make_cand(
                    make_track(
                        "203",
                        "art-dt",
                        "Дайте танк (!)",
                        "Маленький",
                        &["indie rock", "rock"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-mon"),
                    2,
                    true,
                    "artist_rel_genre_mismatch",
                ),
                make_cand(
                    make_track(
                        "204",
                        "art-grech",
                        "Гречка",
                        "Люби меня люби",
                        &["indie pop"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::TrackRadio,
                    Some("200"),
                    3,
                    true,
                    "exact_match",
                ),
                make_cand(
                    make_track(
                        "205",
                        "art-kis",
                        "кис-кис",
                        "молчи",
                        &["pop-punk", "indie"],
                        Some(0.8),
                    ),
                    CandidateSourceKind::ArtistRadio,
                    Some("art-mon"),
                    4,
                    true,
                    "adjacent_indie",
                ),
                make_cand(
                    make_track("206", "art-al", "Алёна Швец", "Вино и сигареты", &[], None),
                    CandidateSourceKind::TrackRadio,
                    Some("200"),
                    5,
                    true,
                    "missing_metadata",
                ),
                make_cand(
                    make_track(
                        "207",
                        "art-cc",
                        "Cannibal Corpse",
                        "Hammer Smashed Face",
                        &["death metal"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    6,
                    false,
                    "incompatible_metal",
                ),
                make_cand(
                    make_track(
                        "208",
                        "art-basta",
                        "Баста",
                        "Сансара",
                        &["indie pop"],
                        Some(0.6),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    7,
                    false,
                    "misleading_tag_rap",
                ),
                make_cand(
                    make_track(
                        "209",
                        "art-moz",
                        "Mozart",
                        "Requiem",
                        &["classical"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    8,
                    false,
                    "incompatible_classical",
                ),
                make_cand(
                    make_track(
                        "210",
                        "art-lep",
                        "Григорий Лепс",
                        "Рюмка водки",
                        &["chanson"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    9,
                    false,
                    "incompatible_chanson",
                ),
            ],
        },
        CaseSpec {
            name: "Eminem -> English-language hip-hop",
            anchor: make_track(
                "300",
                "art-em",
                "Eminem",
                "Lose Yourself",
                &["hip-hop", "rap"],
                Some(0.95),
            ),
            seed_genres: vec!["hip-hop", "rap"],
            provider_requests: 3,
            candidates: vec![
                make_cand(
                    make_track(
                        "301",
                        "art-kend",
                        "Kendrick Lamar",
                        "HUMBLE.",
                        &["hip-hop", "rap"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-em"),
                    0,
                    true,
                    "exact_match",
                ),
                make_cand(
                    make_track(
                        "302",
                        "art-50",
                        "50 Cent",
                        "In Da Club",
                        &["hip-hop"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::ArtistRadio,
                    Some("art-em"),
                    1,
                    true,
                    "exact_match",
                ),
                make_cand(
                    make_track(
                        "303",
                        "art-dre",
                        "Dr. Dre",
                        "Still D.R.E.",
                        &["rap"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::TrackRadio,
                    Some("300"),
                    2,
                    true,
                    "exact_match",
                ),
                make_cand(
                    make_track(
                        "304",
                        "art-nas",
                        "Nas",
                        "N.Y. State of Mind",
                        &["boom bap"],
                        Some(0.8),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-em"),
                    3,
                    true,
                    "subgenre_mismatch",
                ),
                make_cand(
                    make_track("305", "art-jcole", "J. Cole", "No Role Modelz", &[], None),
                    CandidateSourceKind::TrackRadio,
                    Some("300"),
                    4,
                    true,
                    "missing_metadata",
                ),
                make_cand(
                    make_track(
                        "306",
                        "art-tay",
                        "Taylor Swift",
                        "Shake It Off",
                        &["pop"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    5,
                    false,
                    "incompatible_pop",
                ),
                make_cand(
                    make_track(
                        "307",
                        "art-bee",
                        "Beethoven",
                        "Symphony No. 5",
                        &["classical"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    6,
                    false,
                    "incompatible_classical",
                ),
                make_cand(
                    make_track(
                        "308",
                        "art-bill",
                        "Billie Eilish",
                        "bad guy",
                        &["hip-hop"],
                        Some(0.7),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    7,
                    false,
                    "misleading_tag",
                ),
                make_cand(
                    make_track(
                        "309",
                        "art-ramm",
                        "Rammstein",
                        "Du Hast",
                        &["industrial metal"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    8,
                    false,
                    "incompatible_metal",
                ),
                make_cand(
                    make_track(
                        "310",
                        "art-calv",
                        "Calvin Harris",
                        "Summer",
                        &["edm"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    9,
                    false,
                    "incompatible_edm",
                ),
            ],
        },
        CaseSpec {
            name: "Cynthoni -> Breakcore/Jungle",
            anchor: make_track(
                "400",
                "art-cyn",
                "Cynthoni",
                "Lvst",
                &["breakcore", "jungle"],
                Some(0.9),
            ),
            seed_genres: vec!["breakcore", "jungle"],
            provider_requests: 3,
            candidates: vec![
                make_cand(
                    make_track(
                        "401",
                        "art-sew",
                        "Sewerslvt",
                        "Mr. Kill Myself",
                        &["breakcore", "drum and bass"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-cyn"),
                    0,
                    true,
                    "exact_related",
                ),
                make_cand(
                    make_track(
                        "402",
                        "art-ven",
                        "Venetian Snares",
                        "Hajnal",
                        &["breakcore", "idm"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::ArtistRadio,
                    Some("art-cyn"),
                    1,
                    true,
                    "exact_related",
                ),
                make_cand(
                    make_track(
                        "403",
                        "art-mac",
                        "Machine Girl",
                        "Ghost",
                        &["jungle", "breakcore"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::TrackRadio,
                    Some("400"),
                    2,
                    true,
                    "exact_match",
                ),
                make_cand(
                    make_track(
                        "404",
                        "art-aphex",
                        "Aphex Twin",
                        "Vordhosbn",
                        &["idm"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::GenreRadio,
                    Some("breakcore"),
                    3,
                    true,
                    "adjacent_idm",
                ),
                make_cand(
                    make_track("405", "art-gors", "Goreshit", "o'er the flood", &[], None),
                    CandidateSourceKind::TrackRadio,
                    Some("400"),
                    4,
                    true,
                    "missing_metadata",
                ),
                make_cand(
                    make_track(
                        "406",
                        "art-tay2",
                        "Taylor Swift",
                        "Blank Space",
                        &["pop"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    5,
                    false,
                    "incompatible_pop",
                ),
                make_cand(
                    make_track(
                        "407",
                        "art-ed",
                        "Ed Sheeran",
                        "Shape of You",
                        &["breakcore"],
                        Some(0.6),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    6,
                    false,
                    "misleading_tag",
                ),
                make_cand(
                    make_track(
                        "408",
                        "art-cold",
                        "Coldplay",
                        "Yellow",
                        &["rock"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    7,
                    false,
                    "incompatible_rock",
                ),
                make_cand(
                    make_track(
                        "409",
                        "art-lud",
                        "Ludovico Einaudi",
                        "Nuvole Bianche",
                        &["classical"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    8,
                    false,
                    "incompatible_classical",
                ),
                make_cand(
                    make_track(
                        "410",
                        "art-drk",
                        "Drake",
                        "God's Plan",
                        &["hip-hop"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    9,
                    false,
                    "incompatible_hiphop",
                ),
            ],
        },
        CaseSpec {
            name: "C418 -> instrumental soundtracks",
            anchor: make_track(
                "500",
                "art-c418",
                "C418",
                "Sweden",
                &["soundtrack", "ambient"],
                Some(0.9),
            ),
            seed_genres: vec!["soundtrack", "ambient"],
            provider_requests: 3,
            candidates: vec![
                make_cand(
                    make_track(
                        "501",
                        "art-lena",
                        "Lena Raine",
                        "Pigstep",
                        &["soundtrack", "electronic"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-c418"),
                    0,
                    true,
                    "exact_soundtrack",
                ),
                make_cand(
                    make_track(
                        "502",
                        "art-eno",
                        "Brian Eno",
                        "An Ending (Ascent)",
                        &["ambient"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::ArtistRadio,
                    Some("art-c418"),
                    1,
                    true,
                    "exact_ambient",
                ),
                make_cand(
                    make_track(
                        "503",
                        "art-toby",
                        "Toby Fox",
                        "Fallen Down",
                        &["soundtrack"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::TrackRadio,
                    Some("500"),
                    2,
                    true,
                    "exact_soundtrack",
                ),
                make_cand(
                    make_track(
                        "504",
                        "art-gar",
                        "Gareth Coker",
                        "Ori",
                        &["orchestral", "classical"],
                        Some(0.8),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-c418"),
                    3,
                    true,
                    "adjacent_orchestral",
                ),
                make_cand(
                    make_track(
                        "505",
                        "art-chris",
                        "Christopher Larkin",
                        "Dirtmouth",
                        &[],
                        None,
                    ),
                    CandidateSourceKind::TrackRadio,
                    Some("500"),
                    4,
                    true,
                    "missing_metadata",
                ),
                make_cand(
                    make_track(
                        "506",
                        "art-slip",
                        "Slipknot",
                        "Duality",
                        &["metal"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    5,
                    false,
                    "incompatible_metal",
                ),
                make_cand(
                    make_track(
                        "507",
                        "art-lil",
                        "Lil Pump",
                        "Gucci Gang",
                        &["ambient"],
                        Some(0.6),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    6,
                    false,
                    "misleading_tag",
                ),
                make_cand(
                    make_track(
                        "508",
                        "art-em2",
                        "Eminem",
                        "Rap God",
                        &["hip-hop"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    7,
                    false,
                    "incompatible_hiphop",
                ),
                make_cand(
                    make_track(
                        "509",
                        "art-dua",
                        "Dua Lipa",
                        "Levitating",
                        &["pop"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    8,
                    false,
                    "incompatible_pop",
                ),
                make_cand(
                    make_track(
                        "510",
                        "art-skril",
                        "Skrillex",
                        "Bangarang",
                        &["dubstep"],
                        Some(0.9),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    9,
                    false,
                    "incompatible_dubstep",
                ),
            ],
        },
    ];

    evaluate_case_specs("REPRESENTATIVE EVALUATION CASES", &cases, verbose)
}

fn evaluate_case_specs(
    header: &str,
    cases: &[CaseSpec],
    verbose: bool,
) -> Vec<CaseEvaluationMetrics> {
    use crate::recommendations::ranking::config::RankingV2Config;
    use crate::recommendations::ranking::engine::BezdnaRankingEngine;
    use crate::recommendations::ranking::scoring::RankingContext;

    let ranker = BezdnaRankingEngine::new(RankingV2Config::default());
    let intel = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
    let snap = intel.snapshot();
    let mut baseline_snapshots = Vec::with_capacity(cases.len());

    if verbose {
        println!("=== {header} ===");
    }
    for case in cases {
        let ctx = RankingContext {
            anchor_track_id: Some(case.anchor.id.0.clone()),
            anchor_artist_ids: case
                .anchor
                .primary_artist_id()
                .map(|a| vec![a.0.clone()])
                .unwrap_or_default(),
            seed_genres: case.seed_genres.iter().map(|s| (*s).to_string()).collect(),
            ..Default::default()
        };

        let pool = CandidatePool {
            items: case.candidates.iter().map(|c| c.cand.clone()).collect(),
            target_size: 100,
            created_at: 1_750_000_000,
        };
        let ranked = ranker.rank(&pool, &snap, &ctx);

        let truth_by_key: HashMap<&str, (bool, &str)> = case
            .candidates
            .iter()
            .map(|c| (c.cand.track.canonical_key.as_str(), (c.relevant, c.label)))
            .collect();
        let candidates_truth: Vec<(&str, bool)> = case
            .candidates
            .iter()
            .map(|c| (c.cand.track.canonical_key.as_str(), c.relevant))
            .collect();
        let ranked_keys: Vec<&str> = ranked
            .iter()
            .map(|r| r.candidate.track.canonical_key.as_str())
            .collect();

        let fatigue = FatigueEngine::new(FatigueConfig::default());
        let mut discovery = DiscoveryEngine::new(DiscoveryConfig::default());
        let fat = fatigue.apply_strict(
            ranked.clone(),
            &HashSet::new(),
            &HashSet::new(),
            ranked.len().max(1),
            1_750_000_000,
        );
        let buffer_capacity = DiveConfig::default().buffer_size.clamp(3, 5);
        let disc = discovery.select_with_projected_artists(
            fat,
            &snap,
            buffer_capacity,
            GenreAffinityPreset::Balanced,
            DiscoveryPreset::Balanced,
            Some(vec![case.anchor.clone()]),
        );

        let m = evaluate_case_metrics(
            case.name,
            &candidates_truth,
            &ranked_keys,
            &disc,
            case.provider_requests,
            buffer_capacity,
        );
        assert_eq!(
            m.gate_evaluated + m.gate_not_evaluated,
            case.candidates.len(),
            "every candidate must be accounted for"
        );

        if verbose {
            println!(
                "CASE [{}]: RankP@5={} RankP@10={} | GateAcc={} GateCM(TP={},FP={},TN={},FN={}) GateEval={}/{} NotEval={} GateFAR={} GateFRR={} | SelPrec={} SelCM(TP={},FP={},TN={},FN={},CapOmitRel={},NotEvalRel={}) SelFAR={} SelFRR={} | fill={}/{} starved={} artist_div={} comp_dups={} novelty={} compat={} req/elig={}",
                m.case_name,
                fmt_opt(m.ranking_p5),
                fmt_opt(m.ranking_p10),
                fmt_opt(m.gate_acceptance),
                m.gate_cm.tp,
                m.gate_cm.fp,
                m.gate_cm.tn,
                m.gate_cm.fn_count,
                m.gate_evaluated,
                m.total_candidates,
                m.gate_not_evaluated,
                fmt_opt(m.gate_far),
                fmt_opt(m.gate_frr),
                fmt_opt(m.sel_precision),
                m.sel_cm.tp,
                m.sel_cm.fp,
                m.sel_cm.tn,
                m.sel_cm.fn_count,
                m.cap_omitted_relevant,
                m.not_evaluated_relevant,
                fmt_opt(m.sel_far),
                fmt_opt(m.sel_frr),
                m.filled,
                m.buffer_capacity,
                m.starved,
                fmt_opt(m.artist_diversity),
                m.comp_dups,
                fmt_opt(m.novelty),
                fmt_opt(m.mean_compat),
                fmt_opt(m.req_per_eligible),
            );
            for rej in &disc.rejections {
                let (_, lbl) = truth_by_key[rej.item.item.candidate.track.canonical_key.as_str()];
                println!(
                    "  REJECTED [{}] ({}): reason={:?} score={:.2} compat={:.2} genre_match={:?}",
                    rej.item.item.candidate.track.primary_artist_name(),
                    lbl,
                    rej.reason,
                    rej.item.item.breakdown.final_score,
                    rej.item.item.breakdown.context_compatibility.score,
                    rej.item.item.breakdown.context_compatibility.genre_match,
                );
            }
            for dec in &disc.decisions {
                let (rel, lbl) = truth_by_key[dec.item.item.candidate.track.canonical_key.as_str()];
                println!(
                    "  ACCEPTED [{}] (relevant={} {}): score={:.2} compat={:.2} genre_match={:?}",
                    dec.item.item.candidate.track.primary_artist_name(),
                    rel,
                    lbl,
                    dec.item.item.breakdown.final_score,
                    dec.item.item.breakdown.context_compatibility.score,
                    dec.item.item.breakdown.context_compatibility.genre_match,
                );
            }
        }
        baseline_snapshots.push(m);
    }
    baseline_snapshots
}

#[derive(Debug, Clone, Deserialize)]
struct FrozenHoldoutManifest {
    freeze_version: String,
    scenarios: Vec<FrozenHoldoutScenario>,
}

#[derive(Debug, Clone, Deserialize)]
struct FrozenHoldoutScenario {
    name: String,
    anchor_id: String,
    candidates: Vec<FrozenHoldoutLabel>,
}

#[derive(Debug, Clone, Deserialize)]
struct FrozenHoldoutLabel {
    track_id: String,
    artist: String,
    title: String,
    relevant: bool,
    label: String,
}

#[test]
fn phase9_4_holdout_benchmark() {
    let frozen_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("recommendations")
        .join("evaluation")
        .join("baselines")
        .join("phase9_4_holdout_labels.json");
    let frozen_json = fs::read_to_string(&frozen_path).expect("frozen Phase 9.4 holdout labels");
    let frozen: FrozenHoldoutManifest =
        serde_json::from_str(&frozen_json).expect("valid frozen holdout manifest");
    assert_eq!(frozen.freeze_version, "phase9_4_holdout_v1");

    let holdout_cases = vec![
        CaseSpec {
            name: "Radiohead -> Art/Electronic/Indie scene",
            anchor: rep_track(
                "8100",
                "art-radiohead",
                "Radiohead",
                "Everything In Its Right Place",
                &["art rock", "electronic"],
                Some(0.90),
            ),
            seed_genres: vec!["art rock", "electronic"],
            provider_requests: 4,
            candidates: vec![
                rep_cand(
                    rep_track(
                        "8101",
                        "art-thom",
                        "Thom Yorke",
                        "Dawn Chorus",
                        &["electronic", "ambient"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-radiohead"),
                    0,
                    true,
                    "cross_genre_solo_project",
                ),
                rep_cand(
                    rep_track(
                        "8102",
                        "art-portis",
                        "Portishead",
                        "Roads",
                        &["trip-hop", "downtempo"],
                        Some(0.90),
                    ),
                    CandidateSourceKind::ArtistRadio,
                    Some("art-radiohead"),
                    1,
                    true,
                    "cross_genre_artist_radio_trip_hop",
                ),
                rep_cand(
                    rep_track(
                        "8103",
                        "art-bjork",
                        "Bjork",
                        "Joga",
                        &["art pop", "electronic"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-radiohead"),
                    2,
                    true,
                    "cross_genre_similar_art_pop",
                ),
                rep_cand(
                    rep_track(
                        "8104",
                        "art-moderat",
                        "Moderat",
                        "Bad Kingdom",
                        &["electronic", "idm"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::TrackRadio,
                    Some("8100"),
                    3,
                    true,
                    "track_radio_electronic",
                ),
                rep_cand(
                    rep_track("8105", "art-afp", "Atoms for Peace", "Ingenue", &[], None),
                    CandidateSourceKind::TrackRadio,
                    Some("8100"),
                    4,
                    true,
                    "missing_metadata_track_radio",
                ),
                rep_cand(
                    rep_track(
                        "8106",
                        "art-aphex-h",
                        "Aphex Twin",
                        "Alberto Balsalm",
                        &["idm", "electronic"],
                        Some(0.90),
                    ),
                    CandidateSourceKind::GenreRadio,
                    Some("electronic"),
                    5,
                    true,
                    "genre_radio_electronic",
                ),
                rep_cand(
                    rep_track(
                        "8107",
                        "art-lp",
                        "Linkin Park",
                        "In the End",
                        &["nu metal", "rock"],
                        Some(0.90),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    6,
                    false,
                    "mismatched_nu_metal",
                ),
                rep_cand(
                    rep_track(
                        "8108",
                        "art-ari",
                        "Ariana Grande",
                        "7 rings",
                        &["pop", "r&b"],
                        Some(0.90),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    7,
                    false,
                    "mismatched_mainstream_pop",
                ),
                rep_cand(
                    rep_track(
                        "8109",
                        "art-maksim",
                        "МакSим",
                        "Знаешь ли ты",
                        &["electronic", "pop"],
                        Some(0.65),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    8,
                    false,
                    "misleading_electronic_pop",
                ),
                rep_cand(
                    rep_track(
                        "8110",
                        "art-slip",
                        "Slipknot",
                        "Duality",
                        &["metal"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    9,
                    false,
                    "mismatched_metal",
                ),
            ],
        },
        CaseSpec {
            name: "Burial -> UK garage/dubstep",
            anchor: rep_track(
                "8200",
                "art-burial",
                "Burial",
                "Archangel",
                &["dubstep", "uk garage"],
                Some(0.90),
            ),
            seed_genres: vec!["dubstep", "uk garage"],
            provider_requests: 4,
            candidates: vec![
                rep_cand_multi(
                    rep_track(
                        "8201",
                        "art-fourtet",
                        "Four Tet",
                        "Two Thousand and Seventeen",
                        &["electronic", "ambient"],
                        Some(0.85),
                    ),
                    vec![
                        (CandidateSourceKind::TrackRadio, Some("8200")),
                        (CandidateSourceKind::SimilarArtists, Some("art-burial")),
                    ],
                    0,
                    true,
                    "mixed_provenance_track_and_similar",
                ),
                rep_cand(
                    rep_track(
                        "8202",
                        "art-jamiexx",
                        "Jamie xx",
                        "Gosh",
                        &["uk garage", "electronic"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::ArtistRadio,
                    Some("art-burial"),
                    1,
                    true,
                    "exact_uk_garage",
                ),
                rep_cand_multi(
                    rep_track(
                        "8203",
                        "art-fp",
                        "Floating Points",
                        "Ratio",
                        &["electronic", "idm"],
                        Some(0.85),
                    ),
                    vec![
                        (CandidateSourceKind::GenreRadio, Some("electronic")),
                        (CandidateSourceKind::PersonalWave, None),
                    ],
                    2,
                    true,
                    "mixed_genre_radio_electronic",
                ),
                rep_cand(
                    rep_track(
                        "8204",
                        "art-kimbie",
                        "Mount Kimbie",
                        "Made to Stray",
                        &["dubstep"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::TrackRadio,
                    Some("8200"),
                    3,
                    true,
                    "exact_dubstep",
                ),
                rep_cand(
                    rep_track(
                        "8205",
                        "art-jamiexx",
                        "Jamie xx",
                        "Gosh (Live Remix)",
                        &["uk garage"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::TrackRadio,
                    Some("8200"),
                    4,
                    true,
                    "composition_dup_live_remix",
                ),
                rep_cand(
                    rep_track("8206", "art-zomby", "Zomby", "Natalia's Song", &[], None),
                    CandidateSourceKind::TrackRadio,
                    Some("8200"),
                    5,
                    true,
                    "missing_metadata_track_radio",
                ),
                rep_cand(
                    rep_track(
                        "8207",
                        "art-krid",
                        "Егор Крид",
                        "Самая самая",
                        &["electronic", "pop"],
                        Some(0.65),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    6,
                    false,
                    "misleading_pop_electronic",
                ),
                rep_cand(
                    rep_track(
                        "8208",
                        "art-ramm",
                        "Rammstein",
                        "Du Hast",
                        &["industrial metal"],
                        Some(0.90),
                    ),
                    CandidateSourceKind::TrackRadio,
                    Some("8200"),
                    7,
                    false,
                    "unlinked_track_radio_drift_metal",
                ),
                rep_cand(
                    rep_track(
                        "8209",
                        "art-nile",
                        "Nile",
                        "Sacrifice Unto Sebek",
                        &["death metal"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    8,
                    false,
                    "incompatible_death_metal",
                ),
                rep_cand(
                    rep_track(
                        "8210",
                        "art-zimmer",
                        "Hans Zimmer",
                        "Time",
                        &["soundtrack", "classical"],
                        Some(0.90),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    9,
                    false,
                    "incompatible_classical",
                ),
            ],
        },
        CaseSpec {
            name: "Tim Hecker -> Drone/Dark Ambient (Sparse)",
            anchor: rep_track(
                "8300",
                "art-hecker",
                "Tim Hecker",
                "Virgins",
                &["drone", "dark ambient"],
                Some(0.90),
            ),
            seed_genres: vec!["drone", "dark ambient"],
            provider_requests: 3,
            candidates: vec![
                rep_cand(
                    rep_track(
                        "8301",
                        "art-opn",
                        "Oneohtrix Point Never",
                        "Chrome Country",
                        &["ambient", "electronic"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-hecker"),
                    0,
                    true,
                    "similar_adjacent_ambient",
                ),
                rep_cand(
                    rep_track(
                        "8302",
                        "art-frost",
                        "Ben Frost",
                        "Theory of Machines",
                        &["dark ambient"],
                        Some(0.90),
                    ),
                    CandidateSourceKind::ArtistRadio,
                    Some("art-hecker"),
                    1,
                    true,
                    "exact_dark_ambient",
                ),
                rep_cand(
                    rep_track("8303", "art-grouper", "Grouper", "Heavy Water", &[], None),
                    CandidateSourceKind::TrackRadio,
                    Some("8300"),
                    2,
                    true,
                    "missing_metadata_track_radio",
                ),
                rep_cand(
                    rep_track(
                        "8304",
                        "art-bunny",
                        "Bad Bunny",
                        "Tití Me Preguntó",
                        &["hip-hop"],
                        Some(0.90),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    3,
                    false,
                    "sparse_incompatible_hiphop",
                ),
                rep_cand(
                    rep_track(
                        "8305",
                        "art-sabaton",
                        "Sabaton",
                        "Primo Victoria",
                        &["power metal"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    4,
                    false,
                    "sparse_incompatible_metal",
                ),
                rep_cand(
                    rep_track(
                        "8306",
                        "art-katy",
                        "Katy Perry",
                        "Firework",
                        &["pop"],
                        Some(0.90),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    5,
                    false,
                    "sparse_incompatible_pop",
                ),
            ],
        },
        CaseSpec {
            name: "Nujabes -> Instrumental Hip-Hop / Jazz",
            anchor: rep_track(
                "8400",
                "art-nujabes",
                "Nujabes",
                "Feather",
                &["hip-hop", "jazz"],
                Some(0.90),
            ),
            seed_genres: vec!["hip-hop", "jazz"],
            provider_requests: 4,
            candidates: vec![
                rep_cand_multi(
                    rep_track(
                        "8401",
                        "art-jdilla",
                        "J Dilla",
                        "Donuts (Outro)",
                        &["hip-hop", "instrumental"],
                        Some(0.85),
                    ),
                    vec![
                        (CandidateSourceKind::TrackRadio, Some("8400")),
                        (CandidateSourceKind::SimilarArtists, Some("art-nujabes")),
                    ],
                    0,
                    true,
                    "mixed_provenance_j_dilla",
                ),
                rep_cand(
                    rep_track(
                        "8402",
                        "art-uyama",
                        "Uyama Hiroto",
                        "Waltz for Life",
                        &["jazz", "downtempo"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::SimilarArtists,
                    Some("art-nujabes"),
                    1,
                    true,
                    "similar_artist_jazz_downtempo",
                ),
                rep_cand(
                    rep_track(
                        "8403",
                        "art-okawari",
                        "DJ Okawari",
                        "Flower Dance",
                        &["electronic", "ambient"],
                        Some(0.80),
                    ),
                    CandidateSourceKind::ArtistRadio,
                    Some("art-nujabes"),
                    2,
                    true,
                    "artist_radio_cross_genre",
                ),
                rep_cand(
                    rep_track("8404", "art-nomak", "Nomak", "Moon Flow", &[], None),
                    CandidateSourceKind::TrackRadio,
                    Some("8400"),
                    3,
                    true,
                    "missing_metadata_track_radio",
                ),
                rep_cand(
                    rep_track(
                        "8405",
                        "art-doom",
                        "MF DOOM",
                        "Coffin Nails",
                        &["hip-hop"],
                        Some(0.85),
                    ),
                    CandidateSourceKind::GenreRadio,
                    Some("hip-hop"),
                    4,
                    true,
                    "genre_radio_hip_hop",
                ),
                rep_cand(
                    rep_track(
                        "8406",
                        "art-behemoth",
                        "Behemoth",
                        "Ov Fire and the Void",
                        &["black metal"],
                        Some(0.90),
                    ),
                    CandidateSourceKind::TrackRadio,
                    Some("8400"),
                    5,
                    false,
                    "unlinked_track_radio_drift_black_metal",
                ),
                rep_cand(
                    rep_track(
                        "8407",
                        "art-bilan",
                        "Дима Билан",
                        "Невозможное возможно",
                        &["pop"],
                        Some(0.90),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    6,
                    false,
                    "incompatible_pop",
                ),
                rep_cand(
                    rep_track(
                        "8408",
                        "art-nirvana",
                        "Nirvana",
                        "Smells Like Teen Spirit",
                        &["grunge", "rock"],
                        Some(0.90),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    7,
                    false,
                    "incompatible_rock",
                ),
                rep_cand(
                    rep_track(
                        "8409",
                        "art-slip2",
                        "Slipknot",
                        "Psychosocial",
                        &["metal"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    8,
                    false,
                    "incompatible_metal",
                ),
                rep_cand(
                    rep_track(
                        "8410",
                        "art-beeth",
                        "Ludwig van Beethoven",
                        "Moonlight Sonata",
                        &["classical"],
                        Some(0.95),
                    ),
                    CandidateSourceKind::PersonalWave,
                    None,
                    9,
                    false,
                    "incompatible_classical",
                ),
            ],
        },
    ];

    assert_eq!(holdout_cases.len(), frozen.scenarios.len());
    for (case, frozen_case) in holdout_cases.iter().zip(frozen.scenarios.iter()) {
        assert_eq!(case.name, frozen_case.name);
        assert_eq!(
            case.anchor.provider_track_id("yandex"),
            Some(frozen_case.anchor_id.as_str())
        );
        assert_eq!(case.candidates.len(), frozen_case.candidates.len());
        for (cand, frozen_cand) in case.candidates.iter().zip(frozen_case.candidates.iter()) {
            assert_eq!(
                cand.cand.track.provider_track_id("yandex"),
                Some(frozen_cand.track_id.as_str())
            );
            assert_eq!(
                cand.cand.track.primary_artist_name(),
                frozen_cand.artist.as_str()
            );
            assert_eq!(cand.cand.track.title, frozen_cand.title);
            assert_eq!(cand.relevant, frozen_cand.relevant);
            assert_eq!(cand.label, frozen_cand.label.as_str());
        }
    }

    let metrics = evaluate_case_specs(
        "PHASE 9.4 INDEPENDENT HOLDOUT BENCHMARK",
        &holdout_cases,
        true,
    );
    let total_filled: usize = metrics.iter().map(|m| m.filled).sum();
    let total_cap: usize = metrics.iter().map(|m| m.buffer_capacity).sum();
    let starved_cases = metrics.iter().filter(|m| m.starved).count();
    let total_comp_dups: usize = metrics.iter().map(|m| m.comp_dups).sum();
    let sel_tp: usize = metrics.iter().map(|m| m.sel_cm.tp).sum();
    let sel_fp: usize = metrics.iter().map(|m| m.sel_cm.fp).sum();
    let gate_tp: usize = metrics.iter().map(|m| m.gate_cm.tp).sum();
    let gate_fp: usize = metrics.iter().map(|m| m.gate_cm.fp).sum();
    let gate_tn: usize = metrics.iter().map(|m| m.gate_cm.tn).sum();
    let gate_fn: usize = metrics.iter().map(|m| m.gate_cm.fn_count).sum();
    let gate_eval: usize = metrics.iter().map(|m| m.gate_evaluated).sum();

    let fill_rate = total_filled as f64 / total_cap as f64;
    let sel_prec = sel_tp as f64 / (sel_tp + sel_fp).max(1) as f64;
    let gate_acc = (gate_tp + gate_fp) as f64 / gate_eval.max(1) as f64;
    let gate_far = gate_fp as f64 / (gate_fp + gate_tn).max(1) as f64;
    let gate_frr = gate_fn as f64 / (gate_fn + gate_tp).max(1) as f64;
    println!(
        "HOLDOUT AGGREGATE: fill={}/{} ({:.1}%) | starved={}/{} | GateAcc={:.1}% | SelPrec={:.1}% | GateFAR={:.1}% | GateFRR={:.1}% | comp_dups={}",
        total_filled,
        total_cap,
        fill_rate * 100.0,
        starved_cases,
        metrics.len(),
        gate_acc * 100.0,
        sel_prec * 100.0,
        gate_far * 100.0,
        gate_frr * 100.0,
        total_comp_dups,
    );

    assert_eq!(total_comp_dups, 0);
    assert_eq!(starved_cases, 0);
    // Sparse pool case has only 3 relevant tracks and must not fill slot 4 with mismatch.
    assert_eq!(metrics[2].filled, 3);
    assert_eq!(metrics[2].sel_cm.fp, 0);
    assert!(sel_prec >= 0.85, "holdout sel_prec={sel_prec}");
    assert!(gate_far <= 0.20, "holdout gate_far={gate_far}");
    assert!(gate_frr <= 0.15, "holdout gate_frr={gate_frr}");
}

#[test]
fn phase9_4_audit_correlated_evidence_and_track_radio_threshold() {
    use crate::recommendations::ranking::config::RankingV2Config;
    use crate::recommendations::ranking::engine::BezdnaRankingEngine;
    use crate::recommendations::ranking::scorers::genre::GenreMatch;
    use crate::recommendations::ranking::scoring::{
        CompatibilityState, ContextCompatibility, RankingContext,
    };

    let ranker = BezdnaRankingEngine::new(RankingV2Config::default());
    let intel = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
    let snap = intel.snapshot();

    let anchor = rep_track(
        "9400",
        "art-anc94",
        "Anchor 94",
        "Breakcore Seed",
        &["breakcore"],
        Some(0.90),
    );
    let ctx = RankingContext {
        anchor_track_id: Some(anchor.id.0.clone()),
        anchor_artist_ids: vec![anchor.primary_artist_id().unwrap().0.clone()],
        seed_genres: vec!["breakcore".into()],
        ..Default::default()
    };

    // 1. Audit correlated evidence: single origin activating both artist & seed channels.
    let single_similar_exact = rep_cand(
        rep_track(
            "9401",
            "art-sim-ex",
            "Similar Exact",
            "Track",
            &["breakcore"],
            Some(0.90),
        ),
        CandidateSourceKind::SimilarArtists,
        Some("art-anc94"),
        0,
        true,
        "single_similar_exact",
    );
    let single_similar_mismatch = rep_cand(
        rep_track(
            "9402",
            "art-sim-mis",
            "Similar Mismatch",
            "Rock Track",
            &["rock"],
            Some(0.90),
        ),
        CandidateSourceKind::SimilarArtists,
        Some("art-anc94"),
        1,
        true,
        "single_similar_mismatch",
    );
    let mixed_track_genre_exact = rep_cand_multi(
        rep_track(
            "9403",
            "art-mix-tg",
            "Track+Genre Exact",
            "Track",
            &["breakcore"],
            Some(0.90),
        ),
        vec![
            (CandidateSourceKind::TrackRadio, Some("9400")),
            (CandidateSourceKind::GenreRadio, Some("breakcore")),
        ],
        2,
        true,
        "mixed_track_genre",
    );
    let mixed_sim_genre_exact = rep_cand_multi(
        rep_track(
            "9404",
            "art-mix-sg",
            "Sim+Genre Exact",
            "Track",
            &["breakcore"],
            Some(0.90),
        ),
        vec![
            (CandidateSourceKind::SimilarArtists, Some("art-anc94")),
            (CandidateSourceKind::GenreRadio, Some("breakcore")),
        ],
        3,
        true,
        "mixed_sim_genre",
    );

    let pool = CandidatePool {
        items: vec![
            single_similar_exact.cand,
            single_similar_mismatch.cand,
            mixed_track_genre_exact.cand,
            mixed_sim_genre_exact.cand,
        ],
        target_size: 10,
        created_at: 1_750_000_000,
    };
    let ranked = ranker.rank(&pool, &snap, &ctx);
    println!("=== PHASE 9.4 CORRELATED EVIDENCE AUDIT ===");
    for r in &ranked {
        let c = &r.breakdown.context_compatibility;
        println!(
            "  {}: origins={} | score={:.4} conf={:.4} state={:?} | genre={:.3}({:.3}) artist={:.3}({:.3}) track={:.3}({:.3}) seed={:.3}({:.3})",
            r.candidate.track.primary_artist_name(),
            r.candidate.all_origins.len(),
            c.score,
            c.confidence,
            c.evidence_state,
            c.genre_compatibility,
            c.genre_confidence,
            c.artist_relationship,
            c.artist_confidence,
            c.track_relationship,
            c.track_confidence,
            c.seed_relationship,
            c.seed_confidence,
        );
    }

    let sim_mis = ranked
        .iter()
        .find(|r| r.candidate.track.primary_artist_name() == "Similar Mismatch")
        .unwrap();
    // Assert observed double-counting behavior: single SimilarArtists origin feeds both artist_confidence and seed_confidence.
    assert!((sim_mis.breakdown.context_compatibility.artist_confidence - 0.85).abs() < 1e-9);
    assert!((sim_mis.breakdown.context_compatibility.seed_confidence - 0.85).abs() < 1e-9);

    let mix_tg = ranked
        .iter()
        .find(|r| r.candidate.track.primary_artist_name() == "Track+Genre Exact")
        .unwrap();
    // Assert TrackRadio suppresses non_track_seed_conf when track_confidence >= seed_confidence.
    assert!((mix_tg.breakdown.context_compatibility.track_confidence - 1.0).abs() < 1e-9);

    // 2. Audit TrackRadio mismatch confidence threshold discontinuity without changing production scoring.
    println!("=== PHASE 9.4 TRACK_RADIO MISMATCH CONFIDENCE AUDIT ===");
    let sweep = [0.10, 0.15, 0.2275, 0.249, 0.250, 0.325, 0.4225, 0.650];
    let mut states = Vec::new();
    for &g_conf in &sweep {
        let cc = ContextCompatibility::evaluate(
            0.0,
            0.5,
            1.0,
            1.0,
            g_conf,
            0.0,
            1.0,
            1.0,
            Some(GenreMatch::Mismatch),
        );
        println!(
            "  TrackRadio+Mismatch genre_conf={g_conf:.4} -> score={:.4} conf={:.4} state={:?}",
            cc.score, cc.confidence, cc.evidence_state
        );
        states.push((g_conf, cc.evidence_state));
    }
    // Assert exact step boundary at 0.25 in production evaluate().
    assert_eq!(states[3].1, CompatibilityState::RelationshipBackedConflict);
    assert_eq!(states[4].1, CompatibilityState::ConfirmedMismatch);
    // Assert broad-to-broad Yandex mismatch (0.65 * 0.65 * 0.6 * 0.6 = 0.1521) falls below 0.25.
    let cc_broad = ContextCompatibility::evaluate(
        0.0,
        0.5,
        1.0,
        1.0,
        0.65 * 0.65 * 0.6 * 0.6,
        0.0,
        1.0,
        1.0,
        Some(GenreMatch::Mismatch),
    );
    assert_eq!(
        cc_broad.evidence_state,
        CompatibilityState::RelationshipBackedConflict
    );
}

#[test]
fn phase9_4_multi_seed_quick_evaluation() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let quick_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("evaluation_reports_phase9_4_multiseed");
    let seeds = [101u64, 202u64, 303u64];
    let report = rt.block_on(run_simulation_suite(
        &[SimulationHorizon::Day1],
        &seeds,
        quick_dir,
        true,
    ));
    assert_eq!(report.detailed_rows.len(), 70);

    let full = report
        .baseline_summaries
        .iter()
        .find(|s| s.algorithm == "FullBezdnaDive")
        .expect("FullBezdnaDive summary");
    let raf = report
        .baseline_summaries
        .iter()
        .find(|s| s.algorithm == "RankingAdaptiveFatigue")
        .expect("RankingAdaptiveFatigue summary");

    println!("=== PHASE 9.4 MULTI-SEED QUICK EVALUATION (Day1, seeds 101/202/303) ===");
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
    println!(
        "PARITY DIFF (FullBezdnaDive vs RankingAdaptiveFatigue): accept={:+.1}% genre={:+.1}% tr_rep={:+.1}% consec={:+.1}% uniq_ar={:+.1} starv={:+.1}%",
        (full.acceptance_rate - raf.acceptance_rate) * 100.0,
        (full.genre_relevance - raf.genre_relevance) * 100.0,
        (full.track_repeat_rate - raf.track_repeat_rate) * 100.0,
        (full.consecutive_same_artist_rate - raf.consecutive_same_artist_rate) * 100.0,
        full.unique_artists - raf.unique_artists,
        (full.starvation_rate - raf.starvation_rate) * 100.0,
    );
    println!("--- PER-PERSONA (FullBezdnaDive vs RankingAdaptiveFatigue) ---");
    for &persona in UserPersona::all() {
        let pname = format!("{persona:?}");
        let f_row = report
            .detailed_rows
            .iter()
            .find(|r| r.algorithm == "FullBezdnaDive" && r.persona == pname)
            .unwrap();
        let r_row = report
            .detailed_rows
            .iter()
            .find(|r| r.algorithm == "RankingAdaptiveFatigue" && r.persona == pname)
            .unwrap();
        println!(
            "{:18} | Full: accept={:.1}% genre={:.1}% ar_rep={:.1}% uniq_ar={} starv={:.1}% | RAF: accept={:.1}% genre={:.1}% ar_rep={:.1}% uniq_ar={} starv={:.1}%",
            pname,
            f_row.acceptance_rate * 100.0,
            f_row.genre_relevance * 100.0,
            f_row.artist_repeat_rate * 100.0,
            f_row.unique_artists,
            f_row.starvation_rate * 100.0,
            r_row.acceptance_rate * 100.0,
            r_row.genre_relevance * 100.0,
            r_row.artist_repeat_rate * 100.0,
            r_row.unique_artists,
            r_row.starvation_rate * 100.0,
        );
    }
    let (catalog, truth_map) = build_simulation_catalog_with_truth(60, 10);
    println!("--- PER-SEED SUMMARY (FullBezdnaDive vs RankingAdaptiveFatigue) ---");
    for &seed in &seeds {
        for algo in [
            BaselineAlgorithm::FullBezdnaDive,
            BaselineAlgorithm::RankingAdaptiveFatigue,
        ] {
            let rows: Vec<_> = UserPersona::all()
                .iter()
                .map(|&p| {
                    simulate_single_run_with_truth(
                        SimulationHorizon::Day1,
                        algo,
                        p,
                        seed + (p as u64) * 13,
                        &catalog,
                        &truth_map,
                        None,
                        None,
                    )
                })
                .collect();
            let n = rows.len() as f64;
            println!(
                "seed={} {:24} | accept={:.1}% genre={:.1}% ar_rep={:.1}% uniq_ar={:.1} new_ar={:.1}% starv={:.1}%",
                seed,
                format!("{algo:?}"),
                rows.iter().map(|r| r.acceptance_rate).sum::<f64>() * 100.0 / n,
                rows.iter().map(|r| r.genre_relevance).sum::<f64>() * 100.0 / n,
                rows.iter().map(|r| r.artist_repeat_rate).sum::<f64>() * 100.0 / n,
                rows.iter().map(|r| r.unique_artists as f64).sum::<f64>() / n,
                rows.iter().map(|r| r.new_artist_rate).sum::<f64>() * 100.0 / n,
                rows.iter().map(|r| r.starvation_rate).sum::<f64>() * 100.0 / n,
            );
        }
    }
    assert_eq!(full.consecutive_same_artist_rate, 0.0);
}

#[test]
fn phase9_2_representative_evaluation_baseline() {
    let snapshots = evaluate_representative_cases(true);
    let snap_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("evaluation_reports_quick");
    let _ = fs::create_dir_all(&snap_dir);
    let snap_path = snap_dir.join("phase9_3_snapshot.json");
    if let Ok(json) = serde_json::to_string_pretty(&snapshots) {
        let _ = fs::write(&snap_path, json);
    }
}

#[test]
fn phase9_3_validation_against_frozen_baseline() {
    let baseline_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("recommendations")
        .join("evaluation")
        .join("baselines")
        .join("phase9_2_2_baseline_snapshot.json");
    let baseline_json =
        fs::read_to_string(&baseline_path).expect("frozen Phase 9.2.2 baseline snapshot");
    let before: Vec<CaseEvaluationMetrics> =
        serde_json::from_str(&baseline_json).expect("valid baseline JSON");
    let after = evaluate_representative_cases(false);
    assert_eq!(before.len(), after.len());

    let mut before_filled = 0usize;
    let mut before_cap = 0usize;
    let mut before_sel_tp = 0usize;
    let mut before_sel_fp = 0usize;
    let mut before_gate_fn = 0usize;
    let mut before_gate_tp = 0usize;
    let mut before_gate_fp = 0usize;
    let mut before_gate_tn = 0usize;

    let mut after_filled = 0usize;
    let mut after_cap = 0usize;
    let mut after_sel_tp = 0usize;
    let mut after_sel_fp = 0usize;
    let mut after_gate_fn = 0usize;
    let mut after_gate_tp = 0usize;
    let mut after_gate_fp = 0usize;
    let mut after_gate_tn = 0usize;
    let mut after_comp_dups = 0usize;

    println!("=== PHASE 9.3 VALIDATION VS FROZEN PHASE 9.2.2 BASELINE ===");
    for (b, a) in before.iter().zip(after.iter()) {
        assert_eq!(b.case_name, a.case_name);
        before_filled += b.filled;
        before_cap += b.buffer_capacity;
        before_sel_tp += b.sel_cm.tp;
        before_sel_fp += b.sel_cm.fp;
        before_gate_fn += b.gate_cm.fn_count;
        before_gate_tp += b.gate_cm.tp;
        before_gate_fp += b.gate_cm.fp;
        before_gate_tn += b.gate_cm.tn;

        after_filled += a.filled;
        after_cap += a.buffer_capacity;
        after_sel_tp += a.sel_cm.tp;
        after_sel_fp += a.sel_cm.fp;
        after_gate_fn += a.gate_cm.fn_count;
        after_gate_tp += a.gate_cm.tp;
        after_gate_fp += a.gate_cm.fp;
        after_gate_tn += a.gate_cm.tn;
        after_comp_dups += a.comp_dups;

        println!(
            "COMPARE [{}]: fill {}/{}->{}/{} | GateCM(TP={},FP={},TN={},FN={})->(TP={},FP={},TN={},FN={}) | SelPrec {}->{}",
            a.case_name,
            b.filled,
            b.buffer_capacity,
            a.filled,
            a.buffer_capacity,
            b.gate_cm.tp,
            b.gate_cm.fp,
            b.gate_cm.tn,
            b.gate_cm.fn_count,
            a.gate_cm.tp,
            a.gate_cm.fp,
            a.gate_cm.tn,
            a.gate_cm.fn_count,
            fmt_opt(b.sel_precision),
            fmt_opt(a.sel_precision),
        );
    }

    let before_fill_rate = before_filled as f64 / before_cap as f64;
    let before_sel_prec = before_sel_tp as f64 / (before_sel_tp + before_sel_fp) as f64;
    let before_gate_frr = before_gate_fn as f64 / (before_gate_fn + before_gate_tp) as f64;
    let before_gate_far = before_gate_fp as f64 / (before_gate_fp + before_gate_tn) as f64;

    let after_fill_rate = after_filled as f64 / after_cap as f64;
    let after_sel_prec = after_sel_tp as f64 / (after_sel_tp + after_sel_fp) as f64;
    let after_gate_frr = after_gate_fn as f64 / (after_gate_fn + after_gate_tp) as f64;
    let after_gate_far = after_gate_fp as f64 / (after_gate_fp + after_gate_tn) as f64;

    println!(
        "AGGREGATE: fill {:.1}%->{:.1}% | SelPrec {:.1}%->{:.1}% | GateFRR {:.1}%->{:.1}% | GateFAR {:.1}%->{:.1}% | comp_dups={}",
        before_fill_rate * 100.0,
        after_fill_rate * 100.0,
        before_sel_prec * 100.0,
        after_sel_prec * 100.0,
        before_gate_frr * 100.0,
        after_gate_frr * 100.0,
        before_gate_far * 100.0,
        after_gate_far * 100.0,
        after_comp_dups,
    );

    assert!(after_fill_rate >= 0.90, "buffer fill {after_fill_rate}");
    assert!(after_sel_prec >= 0.85, "sel prec {after_sel_prec}");
    assert!(after_gate_frr <= 0.20, "gate frr {after_gate_frr}");
    assert!(
        after_gate_far <= before_gate_far + 1e-9,
        "gate far regressed: {after_gate_far} > {before_gate_far}"
    );
    assert_eq!(after_comp_dups, 0);
}

#[test]
fn phase9_3_regression_cases_compatibility_and_fallbacks() {
    use crate::recommendations::intelligence::timescale::DecayedScore;
    use crate::recommendations::ranking::config::RankingV2Config;
    use crate::recommendations::ranking::engine::BezdnaRankingEngine;
    use crate::recommendations::ranking::scoring::RankingContext;

    let ranker = BezdnaRankingEngine::new(RankingV2Config::default());
    let intel = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
    let anchor = rep_track(
        "900",
        "art-anc",
        "Anchor",
        "Main",
        &["indie pop", "pop"],
        Some(0.9),
    );

    // Conflicting genre & artist relationship, misleading tag, familiar mismatch, missing genres.
    let sim_mismatch = rep_cand(
        rep_track(
            "901",
            "art-sim",
            "Similar Mismatch",
            "Rock Anthem",
            &["rock", "rusrock"],
            Some(0.9),
        ),
        CandidateSourceKind::SimilarArtists,
        Some("art-anc"),
        0,
        true,
        "conflict_rel",
    );
    let missing_rel = rep_cand(
        rep_track("902", "art-miss-rel", "NoTag Radio", "Untitled", &[], None),
        CandidateSourceKind::TrackRadio,
        Some("900"),
        1,
        true,
        "missing_rel",
    );
    let familiar_incompat = rep_cand(
        rep_track(
            "903",
            "art-fam-bad",
            "Metal Star",
            "Doom",
            &["metal"],
            Some(0.95),
        ),
        CandidateSourceKind::PersonalWave,
        None,
        2,
        false,
        "familiar_mismatch",
    );
    let misleading_broad = rep_cand(
        rep_track(
            "904",
            "art-mislead",
            "Wrong Broad",
            "Pop Bait",
            &["pop"],
            Some(0.6),
        ),
        CandidateSourceKind::PersonalWave,
        None,
        3,
        false,
        "misleading_broad",
    );
    let missing_unlinked = rep_cand(
        rep_track(
            "905",
            "art-miss-unlinked",
            "Random Empty",
            "Nothing",
            &[],
            None,
        ),
        CandidateSourceKind::PersonalWave,
        None,
        4,
        false,
        "missing_unlinked",
    );

    let fam_key = familiar_incompat.cand.track.canonical_key.clone();
    let _ = intel.snapshot();
    let mut snap = intel.snapshot();
    snap.liked_tracks.insert(
        fam_key.clone(),
        crate::recommendations::intelligence::LikeRecord {
            weight: 1.0,
            timestamp: 100,
            artist_shares: vec![("bzd:artist:yandex:art-fam-bad".into(), 1.0)],
            genres: vec!["metal".into()],
        },
    );
    snap.timescales
        .long_term
        .tracks
        .insert(fam_key.clone(), DecayedScore::default());

    let pool = CandidatePool {
        items: vec![
            sim_mismatch.cand.clone(),
            missing_rel.cand.clone(),
            familiar_incompat.cand.clone(),
            misleading_broad.cand.clone(),
            missing_unlinked.cand.clone(),
        ],
        target_size: 10,
        created_at: 1_750_000_000,
    };
    let ctx = RankingContext {
        anchor_track_id: Some(anchor.id.0.clone()),
        anchor_artist_ids: vec![anchor.primary_artist_id().unwrap().0.clone()],
        seed_genres: vec!["indie pop".into(), "pop".into()],
        ..Default::default()
    };
    let mut ranked = ranker.rank(&pool, &snap, &ctx);
    for item in &mut ranked {
        if item.candidate.track.canonical_key == fam_key {
            item.breakdown.final_score = 0.99;
            item.breakdown.provider_score = 1.0;
        }
    }
    let fat = FatigueEngine::new(FatigueConfig::default()).apply(
        ranked,
        &HashSet::new(),
        &HashSet::new(),
        5,
        1_750_000_000,
    );
    let res = DiscoveryEngine::new(DiscoveryConfig::default()).select(fat, &snap, 4);
    let keys: Vec<&str> = res
        .decisions
        .iter()
        .map(|d| d.item.item.candidate.track.canonical_key.as_str())
        .collect();
    assert!(keys.contains(&sim_mismatch.cand.track.canonical_key.as_str()));
    assert!(keys.contains(&missing_rel.cand.track.canonical_key.as_str()));
    assert!(!keys.contains(&fam_key.as_str()));
    assert!(!keys.contains(&missing_unlinked.cand.track.canonical_key.as_str()));

    /* Under an uninformative anchor (missing anchor genres and no relationships),
    uncertain/missing candidates enter Degraded fallback rather than ConfirmedMismatch. */
    let uninf_pool = CandidatePool {
        items: vec![missing_unlinked.cand.clone()],
        target_size: 4,
        created_at: 1_750_000_000,
    };
    let uninf_ranked = ranker.rank(&uninf_pool, &snap, &RankingContext::default());
    let uninf_fat = FatigueEngine::new(FatigueConfig::default()).apply(
        uninf_ranked,
        &HashSet::new(),
        &HashSet::new(),
        4,
        1_750_000_000,
    );
    let uninf_res = DiscoveryEngine::new(DiscoveryConfig::default()).select(uninf_fat, &snap, 4);
    assert_eq!(uninf_res.decisions.len(), 1);
    assert_eq!(uninf_res.decisions[0].fallback_state, "Degraded");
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

#[test]
fn phase9_2_2_metrics_empty_selection_returns_na_and_starved() {
    use crate::recommendations::discovery::diagnostics::{
        DiscoveryDiagnostics, DiscoveryRejectionReason,
    };
    use crate::recommendations::discovery::DiscoveryResult;

    let (_, r1) =
        synth_decision_or_rejection("1", "a1", 0.4, Some(DiscoveryRejectionReason::ContextGate));
    let (_, r2) =
        synth_decision_or_rejection("2", "a2", 0.3, Some(DiscoveryRejectionReason::ContextGate));
    let r1 = r1.unwrap();
    let r2 = r2.unwrap();
    let k1 = r1.item.item.candidate.track.canonical_key.clone();
    let k2 = r2.item.item.candidate.track.canonical_key.clone();
    let disc = DiscoveryResult {
        decisions: vec![],
        rejections: vec![r1, r2],
        diagnostics: DiscoveryDiagnostics::default(),
    };

    let m = evaluate_case_metrics(
        "empty",
        &[(k1.as_str(), true), (k2.as_str(), false)],
        &[k1.as_str(), k2.as_str()],
        &disc,
        3,
        4,
    );
    assert!(m.starved);
    assert_eq!(m.filled, 0);
    assert!(m.sel_precision.is_none());
    assert!(m.artist_diversity.is_none());
    assert!(m.novelty.is_none());
    assert!(m.mean_compat.is_none());
    assert!(m.req_per_eligible.is_none());
    assert_eq!(m.gate_cm.tn, 1);
    assert_eq!(m.gate_cm.fn_count, 1);
    assert_eq!(m.gate_frr, Some(1.0));
    assert_eq!(m.gate_far, Some(0.0));
}

#[test]
fn phase9_2_2_metrics_capacity_omission_not_counted_as_false_rejection() {
    use crate::recommendations::discovery::diagnostics::{
        DiscoveryDiagnostics, DiscoveryRejectionReason,
    };
    use crate::recommendations::discovery::DiscoveryResult;

    let (d1, _) = synth_decision_or_rejection("1", "a1", 0.9, None);
    let (_, r_buf) =
        synth_decision_or_rejection("2", "a2", 0.85, Some(DiscoveryRejectionReason::BufferLimit));
    let (_, r_gate) =
        synth_decision_or_rejection("3", "a3", 0.4, Some(DiscoveryRejectionReason::ContextGate));
    let r_buf = r_buf.unwrap();
    let r_gate = r_gate.unwrap();
    let k1 = d1.item.item.candidate.track.canonical_key.clone();
    let k2 = r_buf.item.item.candidate.track.canonical_key.clone();
    let k3 = r_gate.item.item.candidate.track.canonical_key.clone();
    let disc = DiscoveryResult {
        decisions: vec![d1],
        rejections: vec![r_buf, r_gate],
        diagnostics: DiscoveryDiagnostics::default(),
    };

    let m = evaluate_case_metrics(
        "cap_omit",
        &[
            (k1.as_str(), true),
            (k2.as_str(), true),
            (k3.as_str(), false),
        ],
        &[k1.as_str(), k2.as_str(), k3.as_str()],
        &disc,
        2,
        1,
    );
    // k2 passed ContextGate and was omitted due to BufferLimit, so it is NOT a false rejection.
    assert_eq!(m.gate_cm.tp, 2);
    assert_eq!(m.gate_cm.tn, 1);
    assert_eq!(m.cap_omitted_relevant, 1);
    assert_eq!(m.sel_cm.tp, 1);
    assert_eq!(m.sel_cm.fn_count, 0);
    assert_eq!(m.sel_frr, Some(0.0));
    assert_eq!(m.sel_far, Some(0.0));
}

#[test]
fn phase9_2_2_metrics_unevaluated_candidates_excluded_from_gate_cm() {
    use crate::recommendations::discovery::diagnostics::DiscoveryDiagnostics;
    use crate::recommendations::discovery::DiscoveryResult;

    let (d1, _) = synth_decision_or_rejection("1", "a1", 0.9, None);
    let (d2_uneval, _) = synth_decision_or_rejection("2", "a2", 0.8, None);
    let (d3_uneval, _) = synth_decision_or_rejection("3", "a3", 0.2, None);
    let k1 = d1.item.item.candidate.track.canonical_key.clone();
    let k2 = d2_uneval.item.item.candidate.track.canonical_key.clone();
    let k3 = d3_uneval.item.item.candidate.track.canonical_key.clone();
    let disc = DiscoveryResult {
        decisions: vec![d1],
        rejections: vec![],
        diagnostics: DiscoveryDiagnostics::default(),
    };

    let m = evaluate_case_metrics(
        "uneval",
        &[
            (k1.as_str(), true),
            (k2.as_str(), true),
            (k3.as_str(), false),
        ],
        &[k1.as_str(), k2.as_str(), k3.as_str()],
        &disc,
        1,
        4,
    );
    assert_eq!(m.gate_evaluated, 1);
    assert_eq!(m.gate_not_evaluated, 2);
    assert_eq!(m.not_evaluated_relevant, 1);
    assert_eq!(m.gate_cm.tp, 1);
    assert_eq!(m.gate_cm.fp, 0);
    assert_eq!(m.sel_cm.fn_count, 0);
    assert_eq!(m.gate_acceptance, Some(1.0));
}

#[test]
fn phase9_5_4_audit_anchor_mismatch_and_holdout() {
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
    use crate::recommendations::intelligence::cold_start::ColdStartStage;
    use crate::recommendations::models::ArtistIdentity;
    use crate::recommendations::ranking::scorers::genre::GenreMatch;
    use crate::recommendations::ranking::scoring::CompatibilityState;
    use crate::sources::GenreSourceLevel;

    let mut snap =
        ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
    snap.cold_start_stage = ColdStartStage::EstablishedProfile;

    let make_artist_track = |key: &str,
                             aid: &str,
                             name: &str,
                             genres: &[&str],
                             level: Option<GenreSourceLevel>,
                             conf: Option<f64>| {
        let mut t = offline_catalog_tracks().remove(0);
        t.canonical_key = key.into();
        t.artists = vec![ArtistIdentity::from_provider(
            MOCK_PROVIDER_ID,
            Some(aid),
            name,
        )];
        t.genres = genres.iter().map(|s| (*s).to_string()).collect();
        t.genre_source_level = level;
        t.genre_confidence = conf;
        t
    };

    let anchor = make_artist_track(
        "anchor",
        "art-anchor",
        "ooes",
        &["electronic"],
        Some(GenreSourceLevel::Artist),
        Some(0.35),
    );
    let broad_unlinked = make_artist_track(
        "broad_unlinked",
        "art-rhythm",
        "RhythmRebel",
        &["electronic"],
        Some(GenreSourceLevel::Artist),
        Some(0.35),
    );
    let verified_mismatch_broad = make_artist_track(
        "verified_mismatch_broad",
        "art-zhan",
        "zhanulka",
        &["indie", "pop"],
        Some(GenreSourceLevel::Artist),
        Some(0.35),
    );
    let verified_mismatch_track = make_artist_track(
        "verified_mismatch_track",
        "art-okawari",
        "DJ Okawari",
        &["electronic", "ambient"],
        Some(GenreSourceLevel::Track),
        Some(0.80),
    );

    let mut fam = crate::recommendations::intelligence::artist::ArtistIntelligence::new(
        &broad_unlinked.artists[0],
    );
    fam.long_term_affinity = 6.0;
    fam.short_term_affinity = 4.0;
    fam.confidence_score = 0.85;
    snap.artists
        .artists
        .insert(broad_unlinked.artists[0].id.0.clone(), fam);

    let pool = CandidatePool {
        items: vec![
            PooledCandidate {
                track: broad_unlinked,
                primary_origin: CandidateOrigin {
                    provider: MOCK_PROVIDER_ID.into(),
                    source_kind: CandidateSourceKind::PersonalWave,
                    station_id: None,
                    seed_ref: None,
                    raw_score: None,
                    requested_language_constraint: None,
                },
                all_origins: Vec::new(),
                seed_label: None,
                fetched_at: 100,
                source_rank: 0,
                profile_link: None,
                playable: true,
                cache_hit: false,
            },
            PooledCandidate {
                track: verified_mismatch_broad,
                primary_origin: CandidateOrigin {
                    provider: MOCK_PROVIDER_ID.into(),
                    source_kind: CandidateSourceKind::SimilarArtists,
                    station_id: None,
                    seed_ref: Some("art-anchor".into()),
                    raw_score: None,
                    requested_language_constraint: None,
                },
                all_origins: Vec::new(),
                seed_label: None,
                fetched_at: 100,
                source_rank: 1,
                profile_link: Some(ProfileAffinityLink {
                    long_term_affinity: 0.7,
                    short_term_affinity: 0.7,
                    session_affinity: 0.7,
                    matched_via: format!("similar_artists:{}", anchor.artists[0].id.0),
                    additional_similar_artist_ids: Vec::new(),
                }),
                playable: true,
                cache_hit: false,
            },
            PooledCandidate {
                track: verified_mismatch_track,
                primary_origin: CandidateOrigin {
                    provider: MOCK_PROVIDER_ID.into(),
                    source_kind: CandidateSourceKind::ArtistRadio,
                    station_id: None,
                    seed_ref: Some("art-anchor".into()),
                    raw_score: None,
                    requested_language_constraint: None,
                },
                all_origins: Vec::new(),
                seed_label: None,
                fetched_at: 100,
                source_rank: 2,
                profile_link: None,
                playable: true,
                cache_hit: false,
            },
        ],
        target_size: 3,
        created_at: 100,
    };
    let ctx = build_simulation_ranking_context(Some(&anchor), &pool.items);
    let ranked = BezdnaRankingEngine::default().rank(&pool, &snap, &ctx);
    println!("=== PHASE 9.5.4 ANCHOR + GENRE MISMATCH AUDIT ===");
    for r in &ranked {
        let cc = &r.breakdown.context_compatibility;
        println!(
            "{:24} | final={:.3} genre={:.3} match={:?} state={:?} artist_rel={:.2}({:.2}) g_conf={:.3} compat={:.3}",
            r.candidate.track.canonical_key,
            r.breakdown.final_score,
            r.breakdown.genre_score,
            cc.genre_match,
            cc.evidence_state,
            cc.artist_relationship,
            cc.artist_confidence,
            cc.genre_confidence,
            cc.score,
        );
        assert!(
            cc.genre_match != Some(GenreMatch::Mismatch)
                || cc.evidence_state == CompatibilityState::RelationshipBackedConflict
        );
    }
}

#[test]
fn phase9_6_1_starvation_and_cross_session_audit() {
    use crate::recommendations::discovery::diagnostics::DiscoveryRejectionReason;
    use crate::recommendations::fatigue::ExposureKind;

    let (catalog, truth_map) = build_simulation_catalog_with_truth(60, 10);

    // Part 1: Starvation root-cause breakdown on Day7 and Day30
    for horizon in [SimulationHorizon::Day7, SimulationHorizon::Day30] {
        let mut total_auto_attempts = 0usize;
        let mut total_starved = 0usize;
        let mut max_consec_starved = 0usize;
        let mut cause_cooldown = 0usize;
        let mut cause_context_gate = 0usize;
        let mut cause_diversity = 0usize;
        let mut cause_pool_empty = 0usize;

        for persona in [
            UserPersona::GenreOriented,
            UserPersona::MixedTaste,
            UserPersona::Explorer,
        ] {
            let mut rng = SeededRng::new(101 + (persona as u64) * 13);
            let taste = persona_taste(persona);
            let total_plays = horizon.total_plays();
            let mut intel = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
            let ranker = BezdnaRankingEngine::new(RankingV2Config::default());
            let mut fatigue = FatigueEngine::new(FatigueConfig::default());
            let mut discovery = DiscoveryEngine::new(DiscoveryConfig::default());

            let mut now: i64 = 1_750_000_000;
            let empty_consumed: HashSet<String> = HashSet::new();
            let mut active_pool: Vec<PooledCandidate> = Vec::new();
            let mut active_anchor: Option<TrackIdentity> = None;
            let mut pool_epoch: usize = 0;
            let mut upcoming_buffer: VecDeque<TrackIdentity> = VecDeque::new();
            let mut historical_occurrences: VecDeque<TrackIdentity> = VecDeque::new();
            let mut current_occurrence: Option<TrackIdentity> = None;
            let mut seen_artists: HashSet<String> = HashSet::new();
            let mut recent_tracks: Vec<String> = Vec::new();
            let mut consec_starved = 0usize;

            for step in 0..total_plays {
                let is_manual = step % 4 == 0 && !(persona == UserPersona::ColdStart && step < 3);
                if active_pool.len() < 30 {
                    active_pool =
                        build_pool_from_catalog(&catalog, &empty_consumed, 100, &mut rng, now);
                    pool_epoch += 1;
                    assign_realistic_pool_origins(
                        &mut active_pool,
                        active_anchor.as_ref(),
                        101,
                        pool_epoch,
                    );
                }
                let chosen_track = if is_manual {
                    let mut best_idx = 0usize;
                    let mut best_u = -1.0;
                    for (i, _) in catalog.iter().enumerate().take(60) {
                        let idx = (step * 7 + i) % catalog.len();
                        let truth = truth_map.get(&catalog[idx].canonical_key);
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
                    upcoming_buffer.clear();
                    assign_realistic_pool_origins(
                        &mut active_pool,
                        active_anchor.as_ref(),
                        101,
                        pool_epoch,
                    );
                    consec_starved = 0;
                    picked
                } else {
                    total_auto_attempts += 1;
                    let ctx =
                        build_simulation_ranking_context(active_anchor.as_ref(), &active_pool);
                    let pool = CandidatePool {
                        items: std::mem::take(&mut active_pool),
                        target_size: 100,
                        created_at: now,
                    };
                    let mut fill_buf =
                        |cur: Option<&TrackIdentity>,
                         up: &mut VecDeque<TrackIdentity>,
                         diag_out: &mut Option<&'static str>| {
                            let needed = 4usize.saturating_sub(up.len());
                            if needed == 0 {
                                return;
                            }
                            if pool.items.is_empty() {
                                *diag_out = Some("pool_empty");
                                return;
                            }
                            let blocked = build_scheduled_exclusions(cur, up);
                            let projected =
                                build_projected_playback(&historical_occurrences, cur, up);
                            let snap = intel.simulation_snapshot();
                            let ranked = ranker.rank(&pool, &snap, &ctx);
                            let mut fat = fatigue.apply_strict(
                                ranked,
                                &HashSet::new(),
                                &blocked,
                                pool.items.len(),
                                now,
                            );
                            let pre_cd = fat.items.len();
                            fat.items.retain(|item| {
                                !matches!(
                                    item.fatigue.cooldown_status,
                                    CooldownStatus::Relaxed { .. } | CooldownStatus::Active { .. }
                                )
                            });
                            if fat.items.is_empty() && pre_cd > 0 {
                                *diag_out = Some("cooldown");
                                return;
                            }
                            let disc = discovery.select_with_projected_artists(
                                fat,
                                &snap,
                                needed,
                                GenreAffinityPreset::Balanced,
                                DiscoveryPreset::Balanced,
                                Some(projected),
                            );
                            if disc.decisions.is_empty() {
                                let has_div = disc.rejections.iter().any(|r| {
                                    matches!(
                                        r.reason,
                                        DiscoveryRejectionReason::ArtistDiversityConsecutive
                                            | DiscoveryRejectionReason::ArtistDiversityShortWindow
                                            | DiscoveryRejectionReason::ArtistDiversityLongWindow
                                    )
                                });
                                *diag_out =
                                    Some(if has_div { "diversity" } else { "context_gate" });
                            }
                            for dec in disc.decisions {
                                up.push_back(dec.item.item.candidate.track);
                            }
                        };
                    let mut fail_cause = None;
                    if upcoming_buffer.is_empty() {
                        fill_buf(None, &mut upcoming_buffer, &mut fail_cause);
                    }
                    let picked = upcoming_buffer.pop_front();
                    if let Some(track) = picked {
                        current_occurrence = Some(track.clone());
                        let mut _ign = None;
                        fill_buf(current_occurrence.as_ref(), &mut upcoming_buffer, &mut _ign);
                        active_pool = pool.items;
                        if let Some(pos) = active_pool
                            .iter()
                            .position(|c| c.track.canonical_key == track.canonical_key)
                        {
                            active_pool.swap_remove(pos);
                        }
                        consec_starved = 0;
                        track
                    } else {
                        active_pool = pool.items;
                        total_starved += 1;
                        consec_starved += 1;
                        max_consec_starved = max_consec_starved.max(consec_starved);
                        match fail_cause {
                            Some("cooldown") => cause_cooldown += 1,
                            Some("diversity") => cause_diversity += 1,
                            Some("context_gate") => cause_context_gate += 1,
                            _ => cause_pool_empty += 1,
                        }
                        now += 210;
                        if (step + 1) % 40 == 0 {
                            now += 28_800;
                            intel.recalculate_decay(now);
                        }
                        continue;
                    }
                };

                let truth = truth_map.get(&chosen_track.canonical_key);
                let (utility, _, _) = evaluate_ground_truth_utility(
                    persona,
                    &taste,
                    &chosen_track,
                    truth,
                    step,
                    &seen_artists,
                    &recent_tracks,
                );
                let noise = (rng.next_f64() - 0.5) * 0.25;
                let effective_score =
                    (utility + taste.passive_completion_bias + noise).clamp(0.0, 1.0);
                let is_skip = !is_manual && effective_score < taste.skip_sensitivity;
                let completion = if is_skip { 0.15 } else { 0.90 };
                if let Some(aid) = chosen_track.primary_artist_id() {
                    seen_artists.insert(aid.0.clone());
                }
                recent_tracks.push(chosen_track.canonical_key.clone());
                if historical_occurrences.len() >= 128 {
                    historical_occurrences.pop_front();
                }
                historical_occurrences.push_back(chosen_track.clone());
                current_occurrence = None;
                let dur = chosen_track.duration_ms.unwrap_or(200_000);
                let ev = RichListeningEvent {
                    playback_id: Some(format!("st-pb-{step}")),
                    event_id: format!("st-ev-{step}"),
                    kind: if is_skip {
                        ListeningEventKind::Skip
                    } else {
                        ListeningEventKind::PlaybackEnd
                    },
                    artists: chosen_track.artists.clone(),
                    track: chosen_track,
                    origin: if is_manual {
                        PlaybackOrigin::ManualSearch
                    } else {
                        PlaybackOrigin::Recommendation
                    },
                    session_id: Some(format!("st-sess-{}", step / 20)),
                    started_at: now,
                    ended_at: now + ((dur as f64 * completion) / 1000.0) as i64,
                    actual_listened_ms: (dur as f64 * completion) as u64,
                    duration_ms: dur,
                    completion_ratio: completion,
                    interruption: InterruptionReason::None,
                };
                let _ = intel.ingest_event(ev.clone(), now);
                fatigue.record_listening_event(&ev);
                now += 210;
                if (step + 1) % 40 == 0 {
                    now += 28_800;
                    intel.recalculate_decay(now);
                }
            }
        }
        println!(
            "STARVATION AUDIT [{:?}]: starved={}/{} ({:.2}%) max_consec={} | causes: cooldown={} diversity={} context_gate={} pool_empty={}",
            horizon,
            total_starved,
            total_auto_attempts,
            total_starved as f64 * 100.0 / total_auto_attempts.max(1) as f64,
            max_consec_starved,
            cause_cooldown,
            cause_diversity,
            cause_context_gate,
            cause_pool_empty,
        );
    }

    // Part 2: Cross-session repetition from the same anchor
    let anchor = catalog[0].clone();
    let mut base_pool = build_pool_from_catalog(
        &catalog,
        &HashSet::new(),
        100,
        &mut SeededRng::new(777),
        1_750_000_000,
    );
    assign_realistic_pool_origins(&mut base_pool, Some(&anchor), 777, 1);
    let ctx = build_simulation_ranking_context(Some(&anchor), &base_pool);
    let pool = CandidatePool {
        items: base_pool,
        target_size: 100,
        created_at: 1_750_000_000,
    };
    let ranker = BezdnaRankingEngine::default();

    for (regime, gap_secs) in [
        ("buffered_only_10m", 600i64),
        ("listened_10m", 600i64),
        ("listened_7h", 7 * 3600i64),
        ("skipped_7h", 7 * 3600i64),
        ("skipped_24h", 24 * 3600i64),
    ] {
        let mut intel = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
        let mut fatigue = FatigueEngine::new(FatigueConfig::default());
        let mut discovery = DiscoveryEngine::new(DiscoveryConfig::default());
        let mut sessions: Vec<Vec<String>> = Vec::new();
        let mut now = 1_750_000_000i64;

        for s_idx in 0..5 {
            let mut seq = Vec::new();
            let mut blocked = HashSet::new();
            let mut projected = Vec::new();
            for step in 0..20 {
                let snap = intel.simulation_snapshot();
                let ranked = ranker.rank(&pool, &snap, &ctx);
                let mut fat =
                    fatigue.apply_strict(ranked, &HashSet::new(), &blocked, pool.items.len(), now);
                fat.items.retain(|item| {
                    !matches!(
                        item.fatigue.cooldown_status,
                        CooldownStatus::Relaxed { .. } | CooldownStatus::Active { .. }
                    )
                });
                let disc = discovery.select_with_projected_artists(
                    fat,
                    &snap,
                    1,
                    GenreAffinityPreset::Balanced,
                    DiscoveryPreset::Balanced,
                    Some(projected.clone()),
                );
                let Some(dec) = disc.decisions.first() else {
                    break;
                };
                let tr = dec.item.item.candidate.track.clone();
                blocked.insert(tr.canonical_key.clone());
                projected.push(tr.clone());
                seq.push(tr.canonical_key.clone());
                fatigue.record_exposure(&tr.canonical_key, ExposureKind::Buffered, now);
                if !regime.starts_with("buffered_only") {
                    let is_skip = regime.starts_with("skipped");
                    let ev = RichListeningEvent {
                        playback_id: Some(format!("cs-{s_idx}-{step}")),
                        event_id: format!("cs-ev-{s_idx}-{step}"),
                        kind: if is_skip {
                            ListeningEventKind::Skip
                        } else {
                            ListeningEventKind::PlaybackEnd
                        },
                        artists: tr.artists.clone(),
                        track: tr,
                        origin: PlaybackOrigin::Recommendation,
                        session_id: Some(format!("cs-sess-{s_idx}")),
                        started_at: now,
                        ended_at: now + 180,
                        actual_listened_ms: if is_skip { 10_000 } else { 180_000 },
                        duration_ms: 200_000,
                        completion_ratio: if is_skip { 0.05 } else { 0.90 },
                        interruption: InterruptionReason::None,
                    };
                    let _ = intel.ingest_event(ev.clone(), now);
                    fatigue.record_listening_event(&ev);
                }
                now += 210;
            }
            sessions.push(seq);
            now += gap_secs;
        }
        let s0 = &sessions[0];
        let s1 = &sessions[1];
        let overlap = |k: usize| {
            let a: HashSet<_> = s0.iter().take(k).collect();
            let b: HashSet<_> = s1.iter().take(k).collect();
            a.intersection(&b).count() as f64 / k.min(a.len()).max(1) as f64
        };
        let first_rep = sessions
            .iter()
            .skip(1)
            .filter(|s| s.first() == s0.first())
            .count() as f64
            / 4.0;
        let identical_seq = sessions.windows(2).filter(|w| w[0] == w[1]).count();
        println!(
            "CROSS-SESSION [{:18}] | len0={} len1={} | top5={:.0}% top10={:.0}% top20={:.0}% | first_rep={:.0}% identical_adj={}",
            regime,
            s0.len(),
            s1.len(),
            overlap(5) * 100.0,
            overlap(10) * 100.0,
            overlap(20) * 100.0,
            first_rep * 100.0,
            identical_seq,
        );
    }
}
