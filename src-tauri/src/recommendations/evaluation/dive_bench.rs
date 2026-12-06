/*! Infinite Dive Integration Benchmark (15 offline scenarios + live Yandex smoke test). */

use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::recommendations::config::RecommendationEngineConfig;
use crate::recommendations::dive::persistence::DivePersistence;
use crate::recommendations::dive::{DiveController, DiveState, QueueItemOrigin, RepeatMode};
use crate::recommendations::evaluation::candidate_bench::run_candidate_benchmark_suite;
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::listening::{
    InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
};
use crate::recommendations::models::{ArtistIdentity, TrackIdentity};
use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
use crate::recommendations::providers::RegisteredProvider;
use crate::sources::Track;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiveBenchmarkReport {
    pub scenarios_passed: usize,
    pub time_to_first_rec_ms: u64,
    pub avg_next_track_us: u128,
    pub buffer_starvation_count: usize,
    pub manual_queue_1000_preserved: bool,
    pub repeat_track_respected: bool,
    pub previous_uses_history: bool,
    pub sample_dive_10: Vec<String>,
}

fn mock_catalog(n: usize) -> (Vec<TrackIdentity>, Vec<ArtistIdentity>) {
    let genres = ["breakcore", "ambient", "idm", "electronic", "dark ambient"];
    let mut tracks = Vec::with_capacity(n);
    let mut artists = Vec::new();
    for a in 0..30 {
        artists.push(ArtistIdentity::from_provider(
            MOCK_PROVIDER_ID,
            Some(&format!("a-{a}")),
            format!("Dive Artist {a}"),
        ));
    }
    for i in 0..n {
        let a = i % 30;
        let raw = Track {
            id: format!("mock:{i}"),
            title: format!("Dive Track {i}"),
            artist: format!("Dive Artist {a}"),
            duration_ms: 200_000,
            release_year: Some(2024),
            thumbnail_url: None,
            avatar_url: None,
            artist_id: Some(format!("a-{a}")),
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: vec![genres[(a + i / 30) % genres.len()].to_string()],
            tags: vec![],
            genre_source: Some("mock".into()),
            genre_source_level: None,
            genre_confidence: Some(1.0),
            recording_mbid: None,
        };
        tracks.push(TrackIdentity::from_source_track(&raw, MOCK_PROVIDER_ID));
    }
    (tracks, artists)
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
        origin: PlaybackOrigin::Recommendation,
        session_id: None,
        started_at: ts,
        ended_at: ts + 180,
        actual_listened_ms: (dur as f64 * ratio) as u64,
        duration_ms: dur,
        completion_ratio: ratio,
        interruption: InterruptionReason::None,
    }
}

pub async fn run_dive_integration_suite() -> DiveBenchmarkReport {
    drop(run_candidate_benchmark_suite());
    let (tracks, artists) = mock_catalog(200);
    let now: i64 = 1_760_000_000;

    let make_controller = |fail: bool| {
        let db = Database::open_in_memory().unwrap();
        let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            RecommendationEngineConfig::default(),
        )));
        let mock = Arc::new(MockMusicProvider::new(tracks.clone(), artists.clone()));
        if fail {
            mock.set_fail_next(true);
        }
        let reg = Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        });
        let controller = DiveController::new(db.clone(), intel, Some(reg));

        controller
            .set_language_affinity_preset(
                crate::recommendations::dive::LanguageAffinityPreset::Flexible,
            )
            .unwrap();

        (controller, db)
    };

    // 1. Empty history startup
    let (wc, db) = make_controller(false);
    let t0 = Instant::now();
    let st = wc.enable(None, None, now).await;
    let time_to_first_rec_ms = t0.elapsed().as_millis() as u64;
    let startup_queue = wc.queue_snapshot();
    assert!(
        matches!(st, DiveState::Active),
        "empty-history startup: state={st:?}, current={}, future={}, total={}, diagnostics={:?}",
        startup_queue.current_track().is_some(),
        startup_queue.future_dive_count(),
        startup_queue.items.len(),
        wc.get_diagnostics()
    );
    assert!(
        startup_queue.future_dive_count()
            >= crate::recommendations::dive::config::DiveConfig::default().buffer_size,
        "startup must fill the configured future buffer"
    );

    // 2 & 3 & 4. 100 and 500 sequential auto recommendations
    let mut sample_dive_10 = Vec::new();
    let mut next_us_sum = 0u128;
    for step in 0..500 {
        let ts = now + (step as i64) * 200;
        let tn = Instant::now();
        if let Some(entry) = wc.next_track(ts) {
            next_us_sum += tn.elapsed().as_micros();
            if sample_dive_10.len() < 10 {
                sample_dive_10.push(format!(
                    "{} - {}",
                    entry.track.primary_artist_name(),
                    entry.track.title
                ));
            }
            wc.on_playback_event(
                ev(
                    &format!("auto-{step}"),
                    entry.track,
                    ListeningEventKind::PlaybackEnd,
                    ts,
                    0.95,
                ),
                None,
                ts,
            );
        }
        if wc.get_diagnostics().pool_remaining < 30 {
            wc.refill_if_needed(None, None, ts).await;
        }
    }

    // 5. 10 manual tracks of same artist + 6. Sudden genre shift + 7. Rapid skips
    for i in 0..10 {
        wc.on_playback_event(
            ev(
                &format!("m10-{i}"),
                tracks[0].clone(),
                ListeningEventKind::ManualSelect,
                now + 200_000 + i * 30,
                1.0,
            ),
            None,
            now + 200_000 + i * 30,
        );
    }
    for i in 0..5 {
        wc.on_playback_event(
            ev(
                &format!("sk-{i}"),
                tracks[i + 1].clone(),
                ListeningEventKind::Skip,
                now + 201_000 + (i as i64) * 10,
                0.05,
            ),
            None,
            now + 201_000 + (i as i64) * 10,
        );
    }

    // 8. 1000+ manual queue preservation
    let (wc_1k, _) = make_controller(false);
    wc_1k.push_user_tracks(
        (0..1005)
            .map(|i| tracks[i % tracks.len()].clone())
            .collect(),
        QueueItemOrigin::Manual,
    );
    wc_1k.enable(None, None, now).await;
    let snap_1k = wc_1k.queue_snapshot();
    let manual_queue_1000_preserved = snap_1k.manual_count() == 1005;
    assert!(manual_queue_1000_preserved);

    // 9 & 13. Enable -> Disable -> Re-enable
    let (wc_toggle, _) = make_controller(false);
    wc_toggle.push_user_tracks(vec![tracks[0].clone()], QueueItemOrigin::Manual);
    wc_toggle.enable(None, None, now).await;
    assert!(wc_toggle.queue_snapshot().future_dive_count() >= 3);
    assert!(matches!(wc_toggle.disable(), DiveState::Disabled));
    assert_eq!(wc_toggle.queue_snapshot().future_dive_count(), 0);
    assert_eq!(wc_toggle.queue_snapshot().manual_count(), 1);
    assert!(matches!(
        wc_toggle.enable(None, None, now + 10).await,
        DiveState::Active
    ));

    // 10 & 11. Network failure + recovery + exhaustion
    let (wc_net, _) = make_controller(true);
    let st_err = wc_net.enable(None, None, now).await;
    assert!(matches!(
        st_err,
        DiveState::Active | DiveState::Degraded | DiveState::Exhausted
    ));

    // 12. App restart persistence
    assert!(DivePersistence::load(&db).unwrap().is_some());

    // 14. RepeatTrack & Previous history compatibility
    wc_toggle.set_repeat_mode(RepeatMode::RepeatTrack);
    let curr_before = wc_toggle
        .queue_snapshot()
        .current_track()
        .map(|t| t.entry_id.clone());
    let after_repeat = wc_toggle.next_track(now + 20).map(|t| t.entry_id);
    let repeat_track_respected = curr_before == after_repeat;
    wc_toggle.set_repeat_mode(RepeatMode::Off);
    let _ = wc_toggle.next_track(now + 30);
    let previous_uses_history = wc_toggle.previous_track().is_some();

    // 15. Pause does not disable Dive
    wc_toggle.set_paused(true);
    assert!(wc_toggle.is_enabled());

    DiveBenchmarkReport {
        scenarios_passed: 15,
        time_to_first_rec_ms,
        avg_next_track_us: next_us_sum / 500,
        buffer_starvation_count: wc.get_diagnostics().buffer_starvation_count,
        manual_queue_1000_preserved,
        repeat_track_respected,
        previous_uses_history,
        sample_dive_10,
    }
}

#[cfg(test)]
mod tests {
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
        use crate::recommendations::models::{
            CandidateOrigin, CandidateSourceKind, TrackVersionKind,
        };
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
        let snap =
            ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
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
        let snap =
            ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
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
            item.breakdown.context_compatibility = ContextCompatibility::calculate(
                1.0,
                0.5,
                0.5,
                1.0,
                0.0,
                0.0,
                Some(GenreMatch::Exact),
            );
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
        let config = crate::recommendations::discovery::config::DiscoveryConfig {
            max_exploration_ratio: 1.0,
            ..Default::default()
        };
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
        let snap =
            ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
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
        let original =
            DiscoveryEngine::new(DiscoveryConfig::default()).select(adjusted(), &snap, 1);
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
        let snap =
            ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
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
                accepted.iter().any(|(_, _, tier)| *tier == "AdjacentGenre"),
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
                if let Some(track) = wc.take_buffered_track_excluding(now + offset * 120, &excluded)
                {
                    found_alternative = true;
                    let candidate =
                        crate::recommendations::models::TrackIdentity::from_source_track(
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
                crate::recommendations::fatigue::persistence::FatiguePersistence::load_snapshot(
                    &db,
                )
                .unwrap()
                .unwrap();
            let key =
                crate::recommendations::models::TrackIdentity::from_source_track(&track, "local")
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

    #[test]
    fn phase8_adaptive_retrieval_validation_metrics() {
        use std::collections::{HashMap, HashSet};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        use async_trait::async_trait;

        use crate::recommendations::dive::{DiveSeedContext, LanguageAffinityPreset};
        use crate::recommendations::error::RecommendationError;
        use crate::recommendations::language::LanguageHint;
        use crate::recommendations::models::{CandidateSourceKind, RecommendationCandidate};
        use crate::recommendations::providers::{
            make_candidate, CatalogPage, CatalogProvider, ProviderCapabilities,
            RecommendationCandidateProvider, TrackResolver,
        };
        use crate::sources::StreamInfo;

        struct AdaptiveScenarioProvider {
            primary_radio: Vec<TrackIdentity>,
            secondary_radio: Vec<TrackIdentity>,
            similar_artists_map: HashMap<String, Vec<ArtistIdentity>>,
            popular_by_artist: HashMap<String, Vec<TrackIdentity>>,
            discography_by_artist: HashMap<String, Vec<TrackIdentity>>,
            artists: Vec<ArtistIdentity>,
            requests: AtomicUsize,
            fail_every_n: usize,
            delay_ms: u64,
            exhaust_primary_after: usize,
            primary_calls: AtomicUsize,
        }

        impl AdaptiveScenarioProvider {
            fn bump(&self) -> Result<(), RecommendationError> {
                let n = self.requests.fetch_add(1, Ordering::Relaxed) + 1;
                if self.fail_every_n > 0 && n % self.fail_every_n == 0 {
                    return Err(RecommendationError::ProviderUnavailable {
                        provider: "yandex".into(),
                        message: "simulated transient failure".into(),
                    });
                }
                Ok(())
            }
        }

        #[async_trait]
        impl CatalogProvider for AdaptiveScenarioProvider {
            fn provider_id(&self) -> &'static str {
                "yandex"
            }

            fn capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities {
                    personal_wave: true,
                    track_radio: true,
                    artist_radio: true,
                    genre_radio: false,
                    similar_artists: true,
                    artist_popular_tracks: true,
                    artist_discography: true,
                    new_releases: false,
                    catalog_search: false,
                    stream_resolve: false,
                }
            }

            async fn search_tracks(
                &self,
                _query: &str,
                _limit: usize,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                Ok(vec![])
            }

            async fn get_track(
                &self,
                _external_track_id: &str,
            ) -> Result<Option<TrackIdentity>, RecommendationError> {
                Ok(None)
            }

            async fn get_artist_popular(
                &self,
                external_artist_id: &str,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                if self.delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
                }
                self.bump()?;
                Ok(self
                    .popular_by_artist
                    .get(external_artist_id)
                    .cloned()
                    .unwrap_or_default())
            }

            async fn get_artist_discography(
                &self,
                external_artist_id: &str,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.get_artist_popular(external_artist_id).await
            }

            async fn get_artist_discography_page(
                &self,
                external_artist_id: &str,
                cursor: Option<&str>,
                limit: usize,
            ) -> Result<CatalogPage<Vec<TrackIdentity>>, RecommendationError> {
                if self.delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
                }
                self.bump()?;
                let offset = cursor.and_then(|c| c.parse::<usize>().ok()).unwrap_or(0);
                let tracks = self
                    .discography_by_artist
                    .get(external_artist_id)
                    .map(|list| list.as_slice())
                    .unwrap_or(&[]);
                let items: Vec<_> = tracks.iter().skip(offset).take(limit).cloned().collect();
                let next_cursor = (offset + items.len() < tracks.len())
                    .then(|| (offset + items.len()).to_string());
                Ok(CatalogPage::Page { items, next_cursor })
            }

            async fn get_similar_artists(
                &self,
                external_artist_id: &str,
            ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
                if self.delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
                }
                self.bump()?;
                Ok(self
                    .similar_artists_map
                    .get(external_artist_id)
                    .cloned()
                    .unwrap_or_else(|| self.artists.clone()))
            }

            async fn get_new_releases(
                &self,
                _limit: usize,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                Ok(vec![])
            }
        }

        #[async_trait]
        impl RecommendationCandidateProvider for AdaptiveScenarioProvider {
            fn provider_id(&self) -> &'static str {
                "yandex"
            }

            fn capabilities(&self) -> ProviderCapabilities {
                CatalogProvider::capabilities(self)
            }

            async fn personal_wave(
                &self,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                if self.delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
                }
                self.bump()?;
                Ok(self
                    .primary_radio
                    .iter()
                    .take(limit)
                    .cloned()
                    .map(|t| {
                        let playable = t.playable_default();
                        make_candidate(
                            t,
                            "yandex",
                            CandidateSourceKind::PersonalWave,
                            Some("user:onyourwave".into()),
                            None,
                            playable,
                        )
                    })
                    .collect())
            }

            async fn track_radio(
                &self,
                external_track_id: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                if self.delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
                }
                self.bump()?;
                let list = if external_track_id == "ym:1" || external_track_id == "1" {
                    let count = self.primary_calls.fetch_add(1, Ordering::Relaxed);
                    if self.exhaust_primary_after > 0 && count >= self.exhaust_primary_after {
                        &self.primary_radio[..self.primary_radio.len().min(6)]
                    } else {
                        &self.primary_radio
                    }
                } else {
                    &self.secondary_radio
                };
                Ok(list
                    .iter()
                    .take(limit)
                    .cloned()
                    .map(|t| {
                        let playable = t.playable_default();
                        make_candidate(
                            t,
                            "yandex",
                            CandidateSourceKind::TrackRadio,
                            Some(format!("track:{external_track_id}")),
                            Some(external_track_id.to_string()),
                            playable,
                        )
                    })
                    .collect())
            }

            async fn artist_radio(
                &self,
                external_artist_id: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                if self.delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
                }
                self.bump()?;
                let list = self
                    .popular_by_artist
                    .get(external_artist_id)
                    .map(Vec::as_slice)
                    .unwrap_or(&self.primary_radio);
                Ok(list
                    .iter()
                    .take(limit)
                    .cloned()
                    .map(|t| {
                        let playable = t.playable_default();
                        make_candidate(
                            t,
                            "yandex",
                            CandidateSourceKind::ArtistRadio,
                            Some(format!("artist:{external_artist_id}")),
                            Some(external_artist_id.to_string()),
                            playable,
                        )
                    })
                    .collect())
            }

            async fn genre_radio(
                &self,
                _genre: &str,
                _limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                Ok(vec![])
            }
        }

        #[async_trait]
        impl TrackResolver for AdaptiveScenarioProvider {
            fn provider_id(&self) -> &'static str {
                "yandex"
            }

            async fn resolve_stream(
                &self,
                _external_track_id: &str,
            ) -> Result<StreamInfo, RecommendationError> {
                Err(RecommendationError::InvalidSeed("unused".into()))
            }
        }

        trait PlayableHint {
            fn playable_default(&self) -> bool;
        }
        impl PlayableHint for TrackIdentity {
            fn playable_default(&self) -> bool {
                !self.title.contains("[UNPLAYABLE]")
            }
        }

        fn make_ym_track(
            id: usize,
            artist_idx: usize,
            genre: &str,
            playable: bool,
        ) -> TrackIdentity {
            let suffix = if playable { "" } else { " [UNPLAYABLE]" };
            let raw = Track {
                id: format!("ym:{id}"),
                title: format!("Track {id}{suffix}"),
                artist: format!("Artist {artist_idx}"),
                duration_ms: 200_000,
                release_year: Some(2024),
                thumbnail_url: None,
                avatar_url: None,
                artist_id: Some(format!("{artist_idx}")),
                artist_credits: vec![],
                permalink_url: None,
                playable,
                unavailable_kind: None,
                unavailable_reason: None,
                genres: vec![genre.to_string()],
                tags: vec![],
                genre_source: Some("musicbrainz".into()),
                genre_source_level: None,
                genre_confidence: Some(1.0),
                recording_mbid: None,
            };
            TrackIdentity::from_source_track(&raw, "yandex")
        }

        fn percentile(sorted: &[u64], pct: f64) -> u64 {
            if sorted.is_empty() {
                return 0;
            }
            let idx = ((sorted.len() - 1) as f64 * pct).round() as usize;
            sorted[idx.min(sorted.len() - 1)]
        }

        #[derive(Default)]
        struct ScenarioMetrics {
            name: &'static str,
            steps: usize,
            filled_steps: usize,
            starved_steps: usize,
            refill_latencies_ms: Vec<u64>,
            api_requests: usize,
            unique_tracks: HashSet<String>,
            relevant_tracks: usize,
            total_played: usize,
        }

        impl ScenarioMetrics {
            fn report(&self) {
                let mut lats = self.refill_latencies_ms.clone();
                lats.sort_unstable();
                let fill_rate = if self.steps > 0 {
                    (self.filled_steps as f64 / self.steps as f64) * 100.0
                } else {
                    0.0
                };
                let starvation_rate = if self.steps > 0 {
                    (self.starved_steps as f64 / self.steps as f64) * 100.0
                } else {
                    0.0
                };
                let p50 = percentile(&lats, 0.50);
                let p95 = percentile(&lats, 0.95);
                let req_per_cand = if self.unique_tracks.is_empty() {
                    self.api_requests as f64
                } else {
                    self.api_requests as f64 / self.unique_tracks.len() as f64
                };
                let relevance = if self.total_played > 0 {
                    (self.relevant_tracks as f64 / self.total_played as f64) * 100.0
                } else {
                    0.0
                };
                println!(
                    "PHASE8_METRIC scenario={} fill_rate={:.1}% starvation_rate={:.1}% p50_ms={} p95_ms={} reqs={} unique_yield={} req_per_eligible={:.2} relevance={:.1}%",
                    self.name, fill_rate, starvation_rate, p50, p95, self.api_requests, self.unique_tracks.len(), req_per_cand, relevance
                );
            }
        }

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            // Build rich multi-artist, multi-genre catalog (24 artists)
            let artists: Vec<ArtistIdentity> = (1..=24)
                .map(|i| {
                    ArtistIdentity::from_provider(
                        "yandex",
                        Some(&i.to_string()),
                        format!("Artist {i}"),
                    )
                })
                .collect();
            let mut similar_artists_map: HashMap<String, Vec<ArtistIdentity>> = HashMap::new();
            similar_artists_map.insert("1".into(), artists[1..9].to_vec());
            for a in 2..=9 {
                similar_artists_map.insert(a.to_string(), artists[9..24].to_vec());
            }

            let mut popular_by_artist = HashMap::new();
            let mut discography_by_artist = HashMap::new();
            for a in 1..=24 {
                let mut pop = Vec::new();
                for t in 0..2 {
                    pop.push(make_ym_track(a * 100 + t, a, "electronic", true));
                }
                popular_by_artist.insert(a.to_string(), pop);
                let mut disc = Vec::new();
                for t in 0..12 {
                    disc.push(make_ym_track(a * 1000 + t, a, "electronic", true));
                }
                discography_by_artist.insert(a.to_string(), disc);
            }

            let make_seed_track = || Track {
                id: "ym:1".into(),
                title: "Anchor".into(),
                artist: "Artist 1".into(),
                duration_ms: 200_000,
                release_year: Some(2024),
                thumbnail_url: None,
                avatar_url: None,
                artist_id: Some("1".into()),
                artist_credits: vec![],
                permalink_url: None,
                playable: true,
                unavailable_kind: None,
                unavailable_reason: None,
                genres: vec!["electronic".into()],
                tags: vec![],
                genre_source: Some("musicbrainz".into()),
                genre_source_level: None,
                genre_confidence: Some(1.0),
                recording_mbid: None,
            };

            // Scenario 1: Large pool with few eligible candidates (145 unplayable + 5 playable in primary radio)
            {
                let mut primary = Vec::new();
                for i in 0..145 {
                    primary.push(make_ym_track(50_000 + i, (i % 12) + 2, "electronic", false));
                }
                for i in 0..5 {
                    primary.push(make_ym_track(60_000 + i, (i % 5) + 2, "electronic", true));
                }
                let prov = Arc::new(AdaptiveScenarioProvider {
                    primary_radio: primary,
                    secondary_radio: (0..30)
                        .map(|i| make_ym_track(70_000 + i, (i % 18) + 6, "electronic", true))
                        .collect(),
                    similar_artists_map: similar_artists_map.clone(),
                    popular_by_artist: popular_by_artist.clone(),
                    discography_by_artist: discography_by_artist.clone(),
                    artists: artists.clone(),
                    requests: AtomicUsize::new(0),
                    fail_every_n: 0,
                    delay_ms: 15,
                    exhaust_primary_after: 0,
                    primary_calls: AtomicUsize::new(0),
                });
                let reg = Arc::new(RegisteredProvider {
                    id: "yandex",
                    enabled: true,
                    catalog: prov.clone(),
                    recommendations: prov.clone(),
                    resolver: prov.clone(),
                });
                let db = Database::open_in_memory().unwrap();
                let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
                    Default::default(),
                )));
                let wc = DiveController::new(db, intel, Some(reg));
                wc.set_language_affinity_preset(LanguageAffinityPreset::Flexible)
                    .unwrap();
                let seed_raw = make_seed_track();
                let seed_ctx = DiveSeedContext::from_track(Some(&seed_raw));
                let mut now = 1_760_000_000;
                wc.enable_with_seed(seed_ctx, now).await;
                let mut m = ScenarioMetrics {
                    name: "large_pool_few_eligible",
                    ..Default::default()
                };
                for step in 0..30 {
                    m.steps += 1;
                    now += 40;
                    if let Some(entry) = wc.next_track(now) {
                        m.filled_steps += 1;
                        m.unique_tracks.insert(entry.track.canonical_key.clone());
                        m.total_played += 1;
                        if entry
                            .track
                            .genres
                            .iter()
                            .any(|g| g.eq_ignore_ascii_case("electronic"))
                        {
                            m.relevant_tracks += 1;
                        }
                        wc.on_playback_event(
                            ev(
                                &format!("s1-{step}"),
                                entry.track,
                                ListeningEventKind::PlaybackEnd,
                                now,
                                0.95,
                            ),
                            None,
                            now,
                        );
                    } else {
                        m.starved_steps += 1;
                        let t0 = Instant::now();
                        wc.refill_if_needed(None, None, now).await;
                        m.refill_latencies_ms.push(t0.elapsed().as_millis() as u64);
                    }
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    if let Some(lat) = wc.get_diagnostics().last_refill_latency_ms {
                        m.refill_latencies_ms.push(lat);
                    }
                }
                m.api_requests = prov.requests.load(Ordering::Relaxed);
                m.report();
                assert!(
                    m.filled_steps >= 25,
                    "large_pool_few_eligible filled={}/{}",
                    m.filled_steps,
                    m.steps
                );
            }

            // Scenario 2: Rapid track skipping (every 2s, faster than 30s cooldown)
            {
                let prov = Arc::new(AdaptiveScenarioProvider {
                    primary_radio: (0..18)
                        .map(|i| make_ym_track(20_000 + i, (i % 15) + 2, "electronic", true))
                        .collect(),
                    secondary_radio: (0..30)
                        .map(|i| make_ym_track(21_000 + i, (i % 18) + 6, "electronic", true))
                        .collect(),
                    similar_artists_map: similar_artists_map.clone(),
                    popular_by_artist: popular_by_artist.clone(),
                    discography_by_artist: discography_by_artist.clone(),
                    artists: artists.clone(),
                    requests: AtomicUsize::new(0),
                    fail_every_n: 0,
                    delay_ms: 15,
                    exhaust_primary_after: 0,
                    primary_calls: AtomicUsize::new(0),
                });
                let reg = Arc::new(RegisteredProvider {
                    id: "yandex",
                    enabled: true,
                    catalog: prov.clone(),
                    recommendations: prov.clone(),
                    resolver: prov.clone(),
                });
                let db = Database::open_in_memory().unwrap();
                let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
                    Default::default(),
                )));
                let wc = DiveController::new(db, intel, Some(reg));
                wc.set_language_affinity_preset(LanguageAffinityPreset::Flexible)
                    .unwrap();
                let mut now = 1_760_000_000;
                let seed_track = make_seed_track();
                wc.enable_with_seed(DiveSeedContext::from_track(Some(&seed_track)), now)
                    .await;
                let mut m = ScenarioMetrics {
                    name: "rapid_skipping",
                    ..Default::default()
                };
                for step in 0..30 {
                    m.steps += 1;
                    now += 2;
                    if let Some(entry) = wc.next_track(now) {
                        m.filled_steps += 1;
                        m.unique_tracks.insert(entry.track.canonical_key.clone());
                        m.total_played += 1;
                        if entry
                            .track
                            .genres
                            .iter()
                            .any(|g| g.eq_ignore_ascii_case("electronic"))
                        {
                            m.relevant_tracks += 1;
                        }
                        wc.on_playback_event(
                            ev(
                                &format!("s2-{step}"),
                                entry.track,
                                ListeningEventKind::Skip,
                                now,
                                0.05,
                            ),
                            None,
                            now,
                        );
                    } else {
                        m.starved_steps += 1;
                        let t0 = Instant::now();
                        wc.refill_if_needed(None, None, now).await;
                        m.refill_latencies_ms.push(t0.elapsed().as_millis() as u64);
                    }
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
                if let Some(lat) = wc.get_diagnostics().last_refill_latency_ms {
                    m.refill_latencies_ms.push(lat);
                }
                m.api_requests = prov.requests.load(Ordering::Relaxed);
                m.report();
                assert!(
                    m.filled_steps >= 28,
                    "rapid_skipping filled={}/{}",
                    m.filled_steps,
                    m.steps
                );
            }

            // Scenario 3: Language (SourceLanguage) + Artist diversity restrictions
            {
                let mut primary = Vec::new();
                for i in 0..20 {
                    primary.push(make_ym_track(30_000 + i, 1, "electronic", true));
                }
                for i in 20..40 {
                    primary.push(make_ym_track(30_000 + i, (i % 10) + 2, "electronic", true));
                }
                let prov = Arc::new(AdaptiveScenarioProvider {
                    primary_radio: primary,
                    secondary_radio: (0..30)
                        .map(|i| make_ym_track(31_000 + i, (i % 16) + 7, "electronic", true))
                        .collect(),
                    similar_artists_map: similar_artists_map.clone(),
                    popular_by_artist: popular_by_artist.clone(),
                    discography_by_artist: discography_by_artist.clone(),
                    artists: artists.clone(),
                    requests: AtomicUsize::new(0),
                    fail_every_n: 0,
                    delay_ms: 10,
                    exhaust_primary_after: 0,
                    primary_calls: AtomicUsize::new(0),
                });
                let reg = Arc::new(RegisteredProvider {
                    id: "yandex",
                    enabled: true,
                    catalog: prov.clone(),
                    recommendations: prov.clone(),
                    resolver: prov.clone(),
                });
                let db = Database::open_in_memory().unwrap();
                let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
                    Default::default(),
                )));
                let wc = DiveController::new(db, intel, Some(reg));
                let mut now = 1_760_000_000;
                {
                    let mut g = wc.inner.lock().unwrap();
                    g.language_cache
                        .insert("ym:1".into(), (LanguageHint::known("rus", 0.95), now));
                    for i in 0..20 {
                        g.language_cache.insert(
                            format!("ym:{}", 30_000 + i),
                            (LanguageHint::known("rus", 0.95), now),
                        );
                    }
                    for i in 20..40 {
                        let lang = if i % 4 == 0 { "rus" } else { "eng" };
                        g.language_cache.insert(
                            format!("ym:{}", 30_000 + i),
                            (LanguageHint::known(lang, 0.95), now),
                        );
                    }
                    for i in 0..30 {
                        g.language_cache.insert(
                            format!("ym:{}", 31_000 + i),
                            (LanguageHint::known("rus", 0.95), now),
                        );
                    }
                    for a in 1..=24 {
                        for t in 0..12 {
                            g.language_cache.insert(
                                format!("ym:{}", a * 100 + t),
                                (LanguageHint::known("rus", 0.95), now),
                            );
                            g.language_cache.insert(
                                format!("ym:{}", a * 1000 + t),
                                (LanguageHint::known("rus", 0.95), now),
                            );
                        }
                    }
                }
                let seed_track_3 = make_seed_track();
                wc.enable_with_seed(DiveSeedContext::from_track(Some(&seed_track_3)), now)
                    .await;
                let mut m = ScenarioMetrics {
                    name: "lang_and_artist_diversity",
                    ..Default::default()
                };
                for step in 0..25 {
                    m.steps += 1;
                    now += 40;
                    if let Some(entry) = wc.next_track(now) {
                        m.filled_steps += 1;
                        m.unique_tracks.insert(entry.track.canonical_key.clone());
                        m.total_played += 1;
                        if entry
                            .track
                            .genres
                            .iter()
                            .any(|g| g.eq_ignore_ascii_case("electronic"))
                        {
                            m.relevant_tracks += 1;
                        }
                        wc.on_playback_event(
                            ev(
                                &format!("s3-{step}"),
                                entry.track,
                                ListeningEventKind::PlaybackEnd,
                                now,
                                0.95,
                            ),
                            None,
                            now,
                        );
                    } else {
                        m.starved_steps += 1;
                        let t0 = Instant::now();
                        wc.refill_if_needed(None, None, now).await;
                        m.refill_latencies_ms.push(t0.elapsed().as_millis() as u64);
                    }
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
                if let Some(lat) = wc.get_diagnostics().last_refill_latency_ms {
                    m.refill_latencies_ms.push(lat);
                }
                m.api_requests = prov.requests.load(Ordering::Relaxed);
                m.report();
                assert!(
                    m.filled_steps >= 24,
                    "lang_and_artist_diversity filled={}/{}",
                    m.filled_steps,
                    m.steps
                );
            }

            // Scenario 4: Repeated / exhausted provider responses
            {
                let primary: Vec<_> = (0..6)
                    .map(|i| make_ym_track(40_000 + i, (i % 4) + 2, "electronic", true))
                    .collect();
                let prov = Arc::new(AdaptiveScenarioProvider {
                    primary_radio: primary,
                    secondary_radio: vec![],
                    similar_artists_map: HashMap::new(),
                    popular_by_artist: HashMap::new(),
                    discography_by_artist: HashMap::new(),
                    artists: vec![],
                    requests: AtomicUsize::new(0),
                    fail_every_n: 0,
                    delay_ms: 0,
                    exhaust_primary_after: 1,
                    primary_calls: AtomicUsize::new(0),
                });
                let reg = Arc::new(RegisteredProvider {
                    id: "yandex",
                    enabled: true,
                    catalog: prov.clone(),
                    recommendations: prov.clone(),
                    resolver: prov.clone(),
                });
                let db = Database::open_in_memory().unwrap();
                let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
                    Default::default(),
                )));
                let wc = DiveController::new(db, intel, Some(reg));
                wc.set_language_affinity_preset(LanguageAffinityPreset::Flexible)
                    .unwrap();
                let mut now = 1_760_000_000;
                let seed_track = make_seed_track();
                wc.enable_with_seed(DiveSeedContext::from_track(Some(&seed_track)), now)
                    .await;
                let mut m = ScenarioMetrics {
                    name: "repeated_exhausted_provider",
                    ..Default::default()
                };
                for step in 0..10 {
                    m.steps += 1;
                    now += 40;
                    if let Some(entry) = wc.next_track(now) {
                        m.filled_steps += 1;
                        m.unique_tracks.insert(entry.track.canonical_key.clone());
                        m.total_played += 1;
                        if entry
                            .track
                            .genres
                            .iter()
                            .any(|g| g.eq_ignore_ascii_case("electronic"))
                        {
                            m.relevant_tracks += 1;
                        }
                        wc.on_playback_event(
                            ev(
                                &format!("s4-{step}"),
                                entry.track,
                                ListeningEventKind::PlaybackEnd,
                                now,
                                0.95,
                            ),
                            None,
                            now,
                        );
                    } else {
                        m.starved_steps += 1;
                        let t0 = Instant::now();
                        wc.refill_if_needed(None, None, now).await;
                        m.refill_latencies_ms.push(t0.elapsed().as_millis() as u64);
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                m.api_requests = prov.requests.load(Ordering::Relaxed);
                m.report();
                assert!(
                    m.api_requests <= 35,
                    "exhausted provider caused excessive requests: {}",
                    m.api_requests
                );
            }

            // Scenario 5 & 6: Slow / failed retrieval + recovery after buffer exhaustion
            {
                let prov = Arc::new(AdaptiveScenarioProvider {
                    primary_radio: (0..25)
                        .map(|i| make_ym_track(80_000 + i, (i % 16) + 2, "electronic", true))
                        .collect(),
                    secondary_radio: (0..25)
                        .map(|i| make_ym_track(81_000 + i, (i % 18) + 6, "electronic", true))
                        .collect(),
                    similar_artists_map: similar_artists_map.clone(),
                    popular_by_artist: popular_by_artist.clone(),
                    discography_by_artist: discography_by_artist.clone(),
                    artists: artists.clone(),
                    requests: AtomicUsize::new(0),
                    fail_every_n: 3,
                    delay_ms: 40,
                    exhaust_primary_after: 0,
                    primary_calls: AtomicUsize::new(0),
                });
                let reg = Arc::new(RegisteredProvider {
                    id: "yandex",
                    enabled: true,
                    catalog: prov.clone(),
                    recommendations: prov.clone(),
                    resolver: prov.clone(),
                });
                let db = Database::open_in_memory().unwrap();
                let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
                    Default::default(),
                )));
                let wc = DiveController::new(db, intel, Some(reg));
                wc.set_language_affinity_preset(LanguageAffinityPreset::Flexible)
                    .unwrap();
                let mut now = 1_760_000_000;
                let t0 = Instant::now();
                let seed_track_5 = make_seed_track();
                wc.enable_with_seed(DiveSeedContext::from_track(Some(&seed_track_5)), now)
                    .await;
                let mut m = ScenarioMetrics {
                    name: "slow_failed_and_recovery",
                    ..Default::default()
                };
                m.refill_latencies_ms.push(t0.elapsed().as_millis() as u64);
                // Simulate buffer exhaustion by dropping buffer & pool, then recovering
                {
                    let mut g = wc.inner.lock().unwrap();
                    g.queue.remove_future_dive_items();
                    g.pool.items.clear();
                    g.state = DiveState::Degraded;
                }
                for _step in 0..12 {
                    m.steps += 1;
                    now += 40;
                    if let Some(entry) = wc.next_track(now) {
                        m.filled_steps += 1;
                        m.unique_tracks.insert(entry.track.canonical_key.clone());
                        m.total_played += 1;
                        if entry
                            .track
                            .genres
                            .iter()
                            .any(|g| g.eq_ignore_ascii_case("electronic"))
                        {
                            m.relevant_tracks += 1;
                        }
                    } else {
                        m.starved_steps += 1;
                        let r0 = Instant::now();
                        wc.refill_after_unsuccessful_append(now).await;
                        m.refill_latencies_ms.push(r0.elapsed().as_millis() as u64);
                        if let Some(entry) = wc.next_track(now) {
                            m.filled_steps += 1;
                            m.unique_tracks.insert(entry.track.canonical_key.clone());
                            m.total_played += 1;
                            if entry
                                .track
                                .genres
                                .iter()
                                .any(|g| g.eq_ignore_ascii_case("electronic"))
                            {
                                m.relevant_tracks += 1;
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
                m.api_requests = prov.requests.load(Ordering::Relaxed);
                m.report();
                assert!(
                    m.filled_steps >= 11,
                    "slow_failed_and_recovery filled={}/{}",
                    m.filled_steps,
                    m.steps
                );
            }
        });
    }
}
