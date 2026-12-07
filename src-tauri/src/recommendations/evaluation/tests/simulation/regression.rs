use super::*;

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
