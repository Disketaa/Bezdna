use super::*;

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
