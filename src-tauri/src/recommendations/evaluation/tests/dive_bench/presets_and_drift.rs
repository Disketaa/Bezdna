use super::*;

#[test]
fn test_d_genre_drift_100_steps() {
    use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
    use crate::recommendations::discovery::{DiscoveryConfig, DiscoveryEngine};
    use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
    use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind};
    use crate::recommendations::ranking::config::RankingV2Config;
    use crate::recommendations::ranking::engine::BezdnaRankingEngine;
    use crate::recommendations::ranking::scoring::RankingContext;
    use std::collections::HashSet;

    let chain = [
        "breakcore",
        "jungle",
        "drum and bass",
        "electronic",
        "trap",
        "african hip-hop",
    ];
    let (tracks, _) = mock_catalog(200);
    let mut intel = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default());
    let ranker = BezdnaRankingEngine::new(RankingV2Config::default());
    let mut fatigue = FatigueEngine::new(FatigueConfig::default());
    let mut discovery = DiscoveryEngine::new(DiscoveryConfig::default());
    let ctx = RankingContext {
        seed_genres: vec!["breakcore".into()],
        ..Default::default()
    };
    let origin = CandidateOrigin {
        provider: MOCK_PROVIDER_ID.into(),
        source_kind: CandidateSourceKind::PersonalWave,
        station_id: None,
        seed_ref: None,
        raw_score: None,
        requested_language_constraint: None,
    };
    let mut drift = 0;
    let mut reference_drift = 0;
    for step in 0..100 {
        let now = 1_760_000_000 + step as i64 * 210;
        let offered_genre = chain[(step / 20 + 1).min(chain.len() - 1)];
        let mut offered = tracks[step * 2].clone();
        offered.genres = vec![offered_genre.into()];
        let mut alternative = tracks[step * 2 + 1].clone();
        alternative.genres = vec!["breakcore".into()];
        reference_drift += usize::from(offered_genre == "african hip-hop");
        let items = [offered, alternative]
            .into_iter()
            .enumerate()
            .map(|(source_rank, track)| PooledCandidate {
                track,
                primary_origin: origin.clone(),
                all_origins: vec![origin.clone()],
                seed_label: None,
                fetched_at: now,
                source_rank,
                profile_link: None,
                playable: true,
                cache_hit: false,
            })
            .collect();
        let pool = CandidatePool {
            items,
            target_size: 2,
            created_at: now,
        };
        let snap = intel.snapshot();
        let ranked = ranker.rank(&pool, &snap, &ctx);
        let adjusted = fatigue.apply(ranked, &HashSet::new(), &HashSet::new(), 2, now);
        let result = discovery.select(adjusted, &snap, 1);
        let chosen = result
            .decisions
            .first()
            .unwrap_or_else(|| panic!("no recommendation at step {step}"));
        let track = chosen.item.item.candidate.track.clone();
        drift += usize::from(track.genres.iter().any(|g| g == "african hip-hop"));
        let event = ev(
            &format!("drift-{step}"),
            track,
            ListeningEventKind::PlaybackEnd,
            now,
            0.95,
        );
        assert!(matches!(
            intel.ingest_event(event.clone(), now),
            crate::recommendations::listening::EventAcceptResult::Accepted { .. }
        ));
        fatigue.record_listening_event(&event);
    }
    println!("TEST_D African Hip-Hop: gated={drift}/100, provider-order reference={reference_drift}/100 (not historical baseline)");
    assert_eq!(reference_drift, 20);
    assert_eq!(
        drift, 0,
        "African Hip-Hop selected despite relevant alternatives"
    );
}

#[test]
fn candidate_pool_does_not_schedule_multiple_recording_versions() {
    use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
    use crate::recommendations::discovery::{DiscoveryConfig, DiscoveryEngine};
    use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
    use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind, TrackVersionKind};
    use crate::recommendations::ranking::config::RankingV2Config;
    use crate::recommendations::ranking::engine::BezdnaRankingEngine;
    use crate::recommendations::ranking::scoring::RankingContext;
    use crate::recommendations::types::canonical_track_key;
    use std::collections::HashSet;

    let original = mock_catalog(1).0.remove(0);
    let origin = CandidateOrigin {
        provider: MOCK_PROVIDER_ID.into(),
        source_kind: CandidateSourceKind::PersonalWave,
        station_id: None,
        seed_ref: None,
        raw_score: None,
        requested_language_constraint: None,
    };
    let items = ["Song", "Song (Club Remix)", "Song (Radio Remix)"]
        .into_iter()
        .enumerate()
        .map(|(index, title)| {
            let mut track = original.clone();
            track.title = title.into();
            track.canonical_key = canonical_track_key(track.primary_artist_name(), title);
            if index > 0 {
                track.version_kind = TrackVersionKind::Remix;
                track.canonical_key.push_str("::remix");
            }
            PooledCandidate {
                track,
                primary_origin: origin.clone(),
                all_origins: vec![origin.clone()],
                seed_label: None,
                fetched_at: 100,
                source_rank: index,
                profile_link: None,
                playable: true,
                cache_hit: false,
            }
        })
        .collect();
    let pool = CandidatePool {
        items,
        target_size: 3,
        created_at: 100,
    };
    let snap = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
    let ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(
        &pool,
        &snap,
        &RankingContext::default(),
    );
    let adjusted = FatigueEngine::new(FatigueConfig::default()).apply(
        ranked,
        &HashSet::new(),
        &HashSet::new(),
        3,
        100,
    );
    let result = DiscoveryEngine::new(DiscoveryConfig::default()).select(adjusted, &snap, 3);
    assert_eq!(result.decisions.len(), 1);
    assert_eq!(
        result
            .rejections
            .iter()
            .filter(|r| r.fallback_state.as_deref() == Some("recording_already_scheduled"))
            .count(),
        2
    );
}

#[test]
fn test_e_unknown_genre_confirmed_artist_relationship() {
    use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
    use crate::recommendations::discovery::{DiscoveryConfig, DiscoveryEngine};
    use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
    use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind};
    use crate::recommendations::ranking::config::RankingV2Config;
    use crate::recommendations::ranking::engine::BezdnaRankingEngine;
    use crate::recommendations::ranking::scorers::genre::GenreMatch;
    use crate::recommendations::ranking::scoring::RankingContext;
    use std::collections::HashSet;

    let (mut tracks, _) = mock_catalog(2);
    tracks[0].genres.clear();
    tracks[1].genres.clear();
    let linked_key = tracks[0].canonical_key.clone();
    let unlinked_key = tracks[1].canonical_key.clone();
    let anchor_artist = tracks[0].primary_artist_id().unwrap().0.clone();
    let ctx = RankingContext {
        seed_genres: vec!["breakcore".into()],
        anchor_artist_ids: vec![anchor_artist],
        ..Default::default()
    };
    let origin = CandidateOrigin {
        provider: MOCK_PROVIDER_ID.into(),
        source_kind: CandidateSourceKind::PersonalWave,
        station_id: None,
        seed_ref: None,
        raw_score: None,
        requested_language_constraint: None,
    };
    let items = tracks
        .into_iter()
        .enumerate()
        .map(|(source_rank, track)| PooledCandidate {
            track,
            primary_origin: origin.clone(),
            all_origins: vec![origin.clone()],
            seed_label: None,
            fetched_at: 1_760_000_000,
            source_rank,
            profile_link: None,
            playable: true,
            cache_hit: false,
        })
        .collect();
    let pool = CandidatePool {
        items,
        target_size: 2,
        created_at: 1_760_000_000,
    };
    let snap = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
    let ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(&pool, &snap, &ctx);
    let linked = ranked
        .iter()
        .find(|r| r.candidate.track.canonical_key == linked_key)
        .unwrap();
    assert_eq!(
        linked.breakdown.context_compatibility.genre_match,
        Some(GenreMatch::Unknown)
    );
    assert!(linked.breakdown.context_compatibility.artist_relationship > 0.5);
    let adjusted = FatigueEngine::new(FatigueConfig::default()).apply(
        ranked,
        &HashSet::new(),
        &HashSet::new(),
        2,
        1_760_000_000,
    );
    let result = DiscoveryEngine::new(DiscoveryConfig::default()).select(adjusted, &snap, 2);
    assert!(result
        .decisions
        .iter()
        .any(|d| d.item.item.candidate.track.canonical_key == linked_key));
    assert!(result.rejections.iter().any(|r| r.item.item.candidate.track.canonical_key == unlinked_key && matches!(r.reason, crate::recommendations::discovery::diagnostics::DiscoveryRejectionReason::ContextGate)));
}

#[test]
fn dive_discovery_preset_changes_actual_selection_without_bypassing_gate() {
    use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
    use crate::recommendations::discovery::DiscoveryEngine;
    use crate::recommendations::dive::{DiscoveryPreset, GenreAffinityPreset};
    use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
    use crate::recommendations::intelligence::timescale::DecayedScore;
    use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind};
    use crate::recommendations::ranking::config::RankingV2Config;
    use crate::recommendations::ranking::engine::BezdnaRankingEngine;
    use crate::recommendations::ranking::scorers::genre::GenreMatch;
    use crate::recommendations::ranking::scoring::{ContextCompatibility, RankingContext};
    use std::collections::HashSet;

    let (tracks, _) = mock_catalog(2);
    let familiar_key = tracks[0].canonical_key.clone();
    let new_key = tracks[1].canonical_key.clone();
    let origin = CandidateOrigin {
        provider: MOCK_PROVIDER_ID.into(),
        source_kind: CandidateSourceKind::PersonalWave,
        station_id: None,
        seed_ref: None,
        raw_score: None,
        requested_language_constraint: None,
    };
    let items = tracks
        .into_iter()
        .enumerate()
        .map(|(source_rank, track)| PooledCandidate {
            track,
            primary_origin: origin.clone(),
            all_origins: vec![origin.clone()],
            seed_label: None,
            fetched_at: 100,
            source_rank,
            profile_link: None,
            playable: true,
            cache_hit: false,
        })
        .collect();
    let pool = CandidatePool {
        items,
        target_size: 2,
        created_at: 100,
    };
    let mut snap =
        ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
    snap.timescales
        .long_term
        .tracks
        .insert(familiar_key.clone(), DecayedScore::default());
    let mut ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(
        &pool,
        &snap,
        &RankingContext::default(),
    );
    for item in &mut ranked {
        item.breakdown.final_score = 0.8;
        item.breakdown.context_compatibility =
            ContextCompatibility::calculate(1.0, 0.5, 0.5, 1.0, 0.0, 0.0, Some(GenreMatch::Exact));
    }
    let adjusted = || {
        FatigueEngine::new(FatigueConfig::default()).apply(
            ranked.clone(),
            &HashSet::new(),
            &HashSet::new(),
            2,
            100,
        )
    };
    let config = crate::recommendations::discovery::config::DiscoveryConfig::default();
    let select = |preset| {
        DiscoveryEngine::new(config.clone())
            .select_with_presets(adjusted(), &snap, 1, GenreAffinityPreset::Balanced, preset)
            .decisions[0]
            .item
            .item
            .candidate
            .track
            .canonical_key
            .clone()
    };
    assert_eq!(select(DiscoveryPreset::Familiar), familiar_key);
    assert_eq!(select(DiscoveryPreset::Exploratory), new_key);
    let baseline = DiscoveryEngine::new(config.clone()).select(adjusted(), &snap, 1);
    let balanced = DiscoveryEngine::new(config).select_with_presets(
        adjusted(),
        &snap,
        1,
        GenreAffinityPreset::Balanced,
        DiscoveryPreset::Balanced,
    );
    assert_eq!(
        baseline.decisions[0]
            .item
            .item
            .candidate
            .track
            .canonical_key,
        balanced.decisions[0]
            .item
            .item
            .candidate
            .track
            .canonical_key
    );
}

#[test]
fn dive_genre_preset_changes_actual_selection_and_preserves_gate() {
    use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
    use crate::recommendations::discovery::{DiscoveryConfig, DiscoveryEngine};
    use crate::recommendations::dive::{DiscoveryPreset, GenreAffinityPreset};
    use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
    use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind};
    use crate::recommendations::ranking::config::RankingV2Config;
    use crate::recommendations::ranking::engine::BezdnaRankingEngine;
    use crate::recommendations::ranking::scorers::genre::GenreMatch;
    use crate::recommendations::ranking::scoring::{ContextCompatibility, RankingContext};
    use std::collections::HashSet;

    let (tracks, _) = mock_catalog(3);
    let exact_key = tracks[0].canonical_key.clone();
    let related_key = tracks[1].canonical_key.clone();
    let mismatch_key = tracks[2].canonical_key.clone();
    let origin = CandidateOrigin {
        provider: MOCK_PROVIDER_ID.into(),
        source_kind: CandidateSourceKind::PersonalWave,
        station_id: None,
        seed_ref: None,
        raw_score: None,
        requested_language_constraint: None,
    };
    let items = tracks
        .into_iter()
        .enumerate()
        .map(|(source_rank, track)| PooledCandidate {
            track,
            primary_origin: origin.clone(),
            all_origins: vec![origin.clone()],
            seed_label: None,
            fetched_at: 100,
            source_rank,
            profile_link: None,
            playable: true,
            cache_hit: false,
        })
        .collect();
    let pool = CandidatePool {
        items,
        target_size: 3,
        created_at: 100,
    };
    let snap = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
    let mut ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(
        &pool,
        &snap,
        &RankingContext::default(),
    );
    for item in &mut ranked {
        item.breakdown.final_score = 0.8;
        let key = &item.candidate.track.canonical_key;
        let (compatibility, genre_match) = if *key == exact_key {
            (0.9, GenreMatch::Exact)
        } else if *key == related_key {
            (0.6, GenreMatch::Related)
        } else {
            (0.1, GenreMatch::Mismatch)
        };
        item.breakdown.context_compatibility = ContextCompatibility {
            score: 0.8,
            genre_compatibility: compatibility,
            artist_relationship: 0.8,
            seed_relationship: 0.8,
            confidence: 1.0,
            genre_match: Some(genre_match),
            ..ContextCompatibility::default()
        };
    }
    let adjusted = || {
        FatigueEngine::new(FatigueConfig::default()).apply(
            ranked.clone(),
            &HashSet::new(),
            &HashSet::new(),
            3,
            100,
        )
    };
    for (preset, expected) in [
        (GenreAffinityPreset::Strict, &exact_key),
        (GenreAffinityPreset::Broad, &related_key),
    ] {
        let result = DiscoveryEngine::new(DiscoveryConfig::default()).select_with_presets(
            adjusted(),
            &snap,
            1,
            preset,
            DiscoveryPreset::Balanced,
        );
        assert_eq!(
            &result.decisions[0].item.item.candidate.track.canonical_key,
            expected
        );
        assert!(result.rejections.iter().any(|r| r.item.item.candidate.track.canonical_key == mismatch_key
            && matches!(r.reason, crate::recommendations::discovery::diagnostics::DiscoveryRejectionReason::ContextGate)));
    }
    let original = DiscoveryEngine::new(DiscoveryConfig::default()).select(adjusted(), &snap, 1);
    let balanced = DiscoveryEngine::new(DiscoveryConfig::default()).select_with_presets(
        adjusted(),
        &snap,
        1,
        GenreAffinityPreset::Balanced,
        DiscoveryPreset::Balanced,
    );
    assert_eq!(
        original.decisions[0]
            .item
            .item
            .candidate
            .track
            .canonical_key,
        balanced.decisions[0]
            .item
            .item
            .candidate
            .track
            .canonical_key
    );
}

#[test]
fn dive_integration_suite_passes_all_15_scenarios() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let report = rt.block_on(run_dive_integration_suite());
    println!("DIVE_BENCH={}", serde_json::to_string(&report).unwrap());
    assert_eq!(report.scenarios_passed, 15);
    assert!(report.manual_queue_1000_preserved);
    assert!(report.repeat_track_respected);
    assert!(report.previous_uses_history);
}

#[test]
fn small_pool_does_not_trigger_refill_storm_or_mutate_radio_queue() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let (tracks, artists) = mock_catalog(14);
        let db = Database::open_in_memory().unwrap();
        let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            RecommendationEngineConfig::default(),
        )));
        let mock = Arc::new(MockMusicProvider::new(tracks, artists));
        let reg = Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        });
        let rq = crate::queue::RadioQueue::new(50);
        let wc = DiveController::new(db, intel, Some(reg));
        wc.attach_radio_queue(rq.clone());
        wc.set_language_affinity_preset(
            crate::recommendations::dive::LanguageAffinityPreset::Flexible,
        )
        .unwrap();

        let now = 1_760_000_000;
        wc.enable(None, None, now).await;
        let refills_after_init = wc.get_diagnostics().refill_count;
        // Calling refill_if_needed immediately after enable must NOT trigger an API storm
        wc.refill_if_needed(None, None, now + 5).await;
        assert_eq!(wc.get_diagnostics().refill_count, refills_after_init);
        assert!(rq.snapshot(false).items.is_empty());
        assert!(wc.queue_snapshot().items.len() >= 3);
    });
}

#[test]
fn queued_track_is_excluded_after_repeated_refill() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let (tracks, artists) = mock_catalog(40);
        let db = Database::open_in_memory().unwrap();
        let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            RecommendationEngineConfig::default(),
        )));
        let mock = Arc::new(MockMusicProvider::new(tracks, artists));
        let reg = Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        });
        let wc = DiveController::new(db, intel, Some(reg));
        wc.set_language_affinity_preset(
            crate::recommendations::dive::LanguageAffinityPreset::Flexible,
        )
        .unwrap();

        let now = 1_760_000_000;
        wc.enable(None, None, now).await;
        let first = wc.take_buffered_track(now).expect("first recommendation");
        let key = crate::recommendations::models::TrackIdentity::from_source_track(
            &first,
            MOCK_PROVIDER_ID,
        )
        .canonical_key;
        let excluded = std::collections::HashSet::from([key]);
        let mut found_alternative = false;
        for offset in 1..=12 {
            wc.refill_if_needed(None, None, now + offset * 120).await;
            if let Some(track) = wc.take_buffered_track_excluding(now + offset * 120, &excluded) {
                found_alternative = true;
                let candidate = crate::recommendations::models::TrackIdentity::from_source_track(
                    &track,
                    MOCK_PROVIDER_ID,
                );
                assert!(!excluded.contains(&candidate.canonical_key));
            }
        }
        assert!(found_alternative);
    });
}

#[test]
fn playback_snapshots_commit_together_and_retry_after_failure() {
    let db = Database::open_in_memory().unwrap();
    let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        RecommendationEngineConfig::default(),
    )));
    let wc = DiveController::new(db.clone(), intel, None);
    db.with_conn(|conn| {
        conn.execute_batch("CREATE TRIGGER reject_fatigue BEFORE INSERT ON app_settings WHEN NEW.key = 'fatigue_state_v1' BEGIN SELECT RAISE(ABORT, 'injected failure'); END;")?;
        Ok(())
    }).unwrap();
    let (tracks, _) = mock_catalog(1);
    let event = ev(
        "atomic",
        tracks[0].clone(),
        ListeningEventKind::PlaybackEnd,
        1_760_000_000,
        0.9,
    );
    wc.on_playback_event(event.clone(), None, 1_760_000_180);
    assert!(db
        .get_setting("listening_intelligence_snapshot_v1")
        .unwrap()
        .is_none());
    assert!(db.get_setting("fatigue_state_v1").unwrap().is_none());
    db.with_conn(|conn| {
        conn.execute_batch("DROP TRIGGER reject_fatigue")?;
        Ok(())
    })
    .unwrap();
    wc.on_playback_event(event, None, 1_760_000_180);
    assert!(db
        .get_setting("listening_intelligence_snapshot_v1")
        .unwrap()
        .is_some());
    assert!(db.get_setting("fatigue_state_v1").unwrap().is_some());
}

#[test]
fn buffered_exposure_is_recorded_only_after_queue_acceptance() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let db = Database::open_in_memory().unwrap();
        let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            RecommendationEngineConfig::default(),
        )));
        let (tracks, artists) = mock_catalog(40);
        let mock = Arc::new(MockMusicProvider::new(tracks, artists));
        let provider = Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        });
        let wc = DiveController::new(db.clone(), intel, Some(provider));
        wc.set_language_affinity_preset(
            crate::recommendations::dive::LanguageAffinityPreset::Flexible,
        )
        .unwrap();

        let now = 1_760_000_000;
        wc.enable(None, None, now).await;
        let track = wc.take_buffered_track(now).unwrap();
        assert!(db.get_setting("fatigue_state_v1").unwrap().is_none());
        wc.record_buffered_track(&track, "entry-1", now).unwrap();
        wc.record_buffered_track(&track, "entry-1", now).unwrap();
        let snapshot =
            crate::recommendations::fatigue::persistence::FatiguePersistence::load_snapshot(&db)
                .unwrap()
                .unwrap();
        let key = crate::recommendations::models::TrackIdentity::from_source_track(&track, "local")
            .canonical_key;
        assert_eq!(snapshot.exposure.records[&key].buffered_count, 1);
        let restored = crate::recommendations::fatigue::FatigueEngine::load_or_rebuild(
            &db,
            crate::recommendations::fatigue::FatigueConfig::default(),
        )
        .unwrap();
        let identity = crate::recommendations::models::TrackIdentity::from_source_track(
            &track,
            crate::recommendations::models::provider_for_track_id(&track.id),
        );
        assert!(matches!(
            restored.cooldown_status(&identity, false, now + 60),
            crate::recommendations::fatigue::CooldownStatus::Clear
        ));
    });
}
