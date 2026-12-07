use super::*;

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
