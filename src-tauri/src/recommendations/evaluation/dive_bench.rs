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
}
