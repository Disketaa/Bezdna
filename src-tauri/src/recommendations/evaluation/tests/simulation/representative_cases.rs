use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ContextGateOutcome {
    Passed,
    Rejected,
    NotEvaluated,
}

#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
pub(super) struct ConfusionMatrix {
    pub(super) tp: usize,
    pub(super) fp: usize,
    pub(super) tn: usize,
    pub(super) fn_count: usize,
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
pub(super) struct CaseEvaluationMetrics {
    pub(super) case_name: String,
    pub(super) buffer_capacity: usize,
    pub(super) total_candidates: usize,
    pub(super) gate_evaluated: usize,
    pub(super) gate_not_evaluated: usize,
    ranking_p5: Option<f64>,
    ranking_p10: Option<f64>,
    pub(super) gate_acceptance: Option<f64>,
    pub(super) gate_cm: ConfusionMatrix,
    pub(super) gate_far: Option<f64>,
    pub(super) gate_frr: Option<f64>,
    pub(super) sel_precision: Option<f64>,
    pub(super) sel_cm: ConfusionMatrix,
    pub(super) cap_omitted_relevant: usize,
    pub(super) not_evaluated_relevant: usize,
    pub(super) sel_far: Option<f64>,
    pub(super) sel_frr: Option<f64>,
    pub(super) filled: usize,
    pub(super) starved: bool,
    pub(super) artist_diversity: Option<f64>,
    pub(super) comp_dups: usize,
    pub(super) novelty: Option<f64>,
    pub(super) mean_compat: Option<f64>,
    pub(super) req_per_eligible: Option<f64>,
}

pub(super) fn fmt_opt(val: Option<f64>) -> String {
    val.map_or_else(|| "N/A".to_string(), |v| format!("{v:.2}"))
}

pub(super) fn opt_ratio(num: usize, den: usize) -> Option<f64> {
    (den > 0).then(|| num as f64 / den as f64)
}

pub(super) fn evaluate_case_metrics(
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

pub(super) struct LabeledCand {
    pub(super) cand: PooledCandidate,
    pub(super) relevant: bool,
    pub(super) label: &'static str,
}

pub(super) struct CaseSpec {
    pub(super) name: &'static str,
    pub(super) anchor: TrackIdentity,
    pub(super) seed_genres: Vec<&'static str>,
    pub(super) candidates: Vec<LabeledCand>,
    pub(super) provider_requests: usize,
}

pub(super) fn rep_track(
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

pub(super) fn rep_cand(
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

pub(super) fn rep_cand_multi(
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

pub(super) fn evaluate_representative_cases(verbose: bool) -> Vec<CaseEvaluationMetrics> {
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

pub(super) fn evaluate_case_specs(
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
