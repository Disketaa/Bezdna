use super::*;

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
                        let current_occurrence = Some(track.clone());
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
