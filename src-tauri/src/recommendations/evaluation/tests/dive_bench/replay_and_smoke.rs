use super::*;

#[test]
fn phase7_genre_replay() {
    use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
    use crate::recommendations::discovery::{DiscoveryConfig, DiscoveryEngine};
    use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
    use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind};
    use crate::recommendations::ranking::config::RankingV2Config;
    use crate::recommendations::ranking::engine::BezdnaRankingEngine;
    use crate::recommendations::ranking::scorers::genre::GenreMatch;
    use crate::recommendations::ranking::scoring::RankingContext;
    use std::collections::HashSet;

    /* Labels and pools are synthetic; titles identify the motivating cases.
    None means there is insufficient evidence for a binary compatibility label. */
    #[allow(clippy::type_complexity)]
    let scenarios: &[(&str, &[&str], &[(&[&str], Option<bool>)])] = &[
        (
            "Телепорт",
            &["Rnb", "ruspop"],
            &[
                (&["r&b"], Some(true)),
                (&["Russian Pop"], Some(true)),
                (&["rusrock"], Some(false)),
                (&["rusrap"], Some(false)),
            ],
        ),
        (
            "последнее лето",
            &["local-indie"],
            &[
                (&["Local Indie"], Some(true)),
                (&["Indie"], Some(true)),
                (&["breakbeatgenre"], Some(false)),
                (&["unmapped fixture"], None),
            ],
        ),
        (
            "Aria Math",
            &["videogame", "Ambient"],
            &[
                (&["video game music"], None),
                (&["Dark Ambient"], Some(true)),
                (&["128 BPM", "4/4", "English", "single"], None),
                (&[], None),
            ],
        ),
        (
            "Russian rap",
            &["rusrap"],
            &[
                (&["Russian Rap"], Some(true)),
                (&["Rap"], Some(true)),
                (&["rusrock"], Some(false)),
                (&["ruspop"], Some(false)),
            ],
        ),
        (
            "Electronic/instrumental",
            &["House"],
            &[
                (&["Dance", "Electropop"], Some(true)),
                (&["Electronic"], Some(true)),
                (&["House"], Some(true)),
                (&["Classical"], Some(false)),
                (&["Electronic", "IDM"], Some(true)),
                (&["Electropop"], Some(false)),
            ],
        ),
        (
            "Electronic/Dance",
            &["Electronic"],
            &[
                (&["Dance"], Some(true)),
                (&["breakbeatgenre"], Some(true)),
                (&["Electropop"], Some(true)),
                (&["Classical"], Some(false)),
            ],
        ),
    ];
    let now = 1_760_000_000;
    let target = 2;
    let snap = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
    let ranker = BezdnaRankingEngine::new(RankingV2Config::default());
    let fatigue = FatigueEngine::new(FatigueConfig::default());
    let origin = CandidateOrigin {
        provider: MOCK_PROVIDER_ID.into(),
        source_kind: CandidateSourceKind::PersonalWave,
        station_id: None,
        seed_ref: None,
        raw_score: None,
        requested_language_constraint: None,
    };
    for (scenario, anchor, cases) in scenarios {
        let (tracks, _) = mock_catalog(cases.len());
        let items = tracks
            .into_iter()
            .zip(*cases)
            .enumerate()
            .map(|(source_rank, (mut track, (genres, _)))| {
                track.genres = genres.iter().map(|genre| (*genre).into()).collect();
                PooledCandidate {
                    track,
                    primary_origin: origin.clone(),
                    all_origins: vec![origin.clone()],
                    seed_label: None,
                    fetched_at: now,
                    source_rank,
                    profile_link: None,
                    playable: true,
                    cache_hit: false,
                }
            })
            .collect();
        let pool = CandidatePool {
            items,
            target_size: cases.len(),
            created_at: now,
        };
        let ctx = RankingContext {
            seed_genres: anchor.iter().map(|genre| (*genre).into()).collect(),
            ..Default::default()
        };
        let ranked = ranker.rank(&pool, &snap, &ctx);
        let mut labels = vec![GenreMatch::Unknown; cases.len()];
        for item in &ranked {
            labels[item.candidate.source_rank] =
                item.breakdown.context_compatibility.genre_match.unwrap();
        }
        let adjusted = fatigue.apply_strict(
            ranked,
            &HashSet::new(),
            &snap.explicit_dislikes,
            cases.len(),
            now,
        );
        let discovery_input = adjusted.items.len();
        let result = DiscoveryEngine::new(DiscoveryConfig::default())
            .select_with_projected_artists(
                adjusted,
                &snap,
                target,
                Default::default(),
                Default::default(),
                Some(Vec::new()),
            );
        let accepted: Vec<_> = result
            .decisions
            .iter()
            .map(|decision| {
                (
                    decision.item.item.candidate.source_rank,
                    decision.item.item.breakdown.final_score,
                    decision.fallback_state.as_str(),
                )
            })
            .collect();
        let false_mismatches = labels
            .iter()
            .zip(*cases)
            .filter(|(actual, (_, expected))| {
                **actual == GenreMatch::Mismatch && *expected == Some(true)
            })
            .count();
        let false_acceptances = accepted
            .iter()
            .filter(|(index, _, _)| cases[*index].1 == Some(false))
            .count();
        assert_eq!(false_mismatches, 0, "{scenario}");
        assert_eq!(false_acceptances, 0, "{scenario}");
        if *scenario == "Aria Math" {
            assert!(accepted
                .iter()
                .any(|(index, _, tier)| *index == 0 && *tier == "Degraded"));
        }
        assert_eq!(accepted.len(), target, "{scenario}");
        assert!(
            accepted
                .iter()
                .any(|(_, _, tier)| matches!(*tier, "AdjacentGenre" | "BroadGenre")),
            "{scenario}"
        );
        for (label, (_, expected)) in labels.iter().zip(*cases) {
            match expected {
                Some(true) => assert!(
                    matches!(
                        label,
                        GenreMatch::Exact | GenreMatch::Related | GenreMatch::BroadMatch
                    ),
                    "{scenario}: {label:?}"
                ),
                Some(false) => assert_eq!(label, &GenreMatch::Mismatch, "{scenario}"),
                None => assert!(
                    matches!(label, GenreMatch::Unknown | GenreMatch::Thematic),
                    "{scenario}: {label:?}"
                ),
            }
        }
        let context_pass = discovery_input - result.rejections.iter().filter(|rejection| {
            matches!(rejection.reason,
                crate::recommendations::discovery::diagnostics::DiscoveryRejectionReason::ContextGate)
        }).count();
        println!("{scenario} {labels:?} context_pass={context_pass} eligible={} false_mismatches={false_mismatches} false_acceptances={false_acceptances} selected={accepted:?}",
            result.diagnostics.eligible_count);
    }
}

#[test]
#[ignore = "requires Yandex Music credentials and network access"]
fn live_dive_controller_smoke_test() {
    use crate::recommendations::providers::yandex::{
        YandexRecommendationProvider, YANDEX_PROVIDER_ID,
    };
    use crate::recommendations::providers::TrackResolver;
    use crate::sources::yandex::YandexSource;

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let db = Database::open_in_memory().unwrap();
        let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            RecommendationEngineConfig::default(),
        )));
        let source = Arc::new(YandexSource::new().expect("yandex source"));
        let prov = Arc::new(YandexRecommendationProvider::new(source));
        let reg = Arc::new(RegisteredProvider {
            id: YANDEX_PROVIDER_ID,
            enabled: true,
            catalog: prov.clone(),
            recommendations: prov.clone(),
            resolver: prov.clone(),
        });
        let wc = DiveController::new(db, intel.clone(), Some(reg));
        let now = crate::db::now_epoch();
        let t0 = Instant::now();
        let state = wc.enable(None, Some("electronic".into()), now).await;
        let elapsed_ms = t0.elapsed().as_millis();
        let diag = wc.get_diagnostics();
        assert!(diag.buffer_len >= 3);

        // Verify real stream resolution for the first buffered Yandex track
        let first = wc.queue_snapshot().current_track().cloned().expect("first buffered track");
        let ext_id = first
            .track
            .provider_track_id(YANDEX_PROVIDER_ID)
            .expect("yandex track id");
        let stream = prov.resolve_stream(ext_id).await.expect("live stream resolve");
        assert!(!stream.url.is_empty());

        // Verify real playback + Like reaction updates ListeningIntelligence & Fatigue
        wc.on_playback_event(
            ev("live-play", first.track.clone(), ListeningEventKind::PlaybackEnd, now + 180, 0.95),
            None,
            now + 180,
        );
        wc.on_playback_event(
            ev("live-like", first.track, ListeningEventKind::Like, now + 185, 1.0),
            None,
            now + 185,
        );
        assert!(!intel.lock().unwrap().artists().artists.is_empty());

        println!(
            "LIVE_DIVE_SMOKE={{state:{:?},elapsed_ms:{},pool_remaining:{},buffer_len:{},api_requests:{},stream_mime:{}}}",
            state, elapsed_ms, diag.pool_remaining, diag.buffer_len, diag.total_api_requests, stream.mime
        );
        wc.disable();
        assert_eq!(wc.get_state(), DiveState::Disabled);
    });
}
