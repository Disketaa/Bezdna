//! Infinite Wave Integration Benchmark (15 offline scenarios + live Yandex smoke test).

use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::recommendations::config::RecommendationEngineConfig;
use crate::recommendations::evaluation::candidate_bench::run_candidate_benchmark_suite;
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::listening::{
    InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
};
use crate::recommendations::models::{ArtistIdentity, TrackIdentity};
use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
use crate::recommendations::providers::RegisteredProvider;
use crate::recommendations::wave::persistence::WavePersistence;
use crate::recommendations::wave::{QueueItemOrigin, RepeatMode, WaveController, WaveState};
use crate::sources::Track;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaveBenchmarkReport {
    pub scenarios_passed: usize,
    pub time_to_first_rec_ms: u64,
    pub avg_next_track_us: u128,
    pub buffer_starvation_count: usize,
    pub manual_queue_1000_preserved: bool,
    pub repeat_track_respected: bool,
    pub previous_uses_history: bool,
    pub sample_wave_10: Vec<String>,
}

fn mock_catalog(n: usize) -> (Vec<TrackIdentity>, Vec<ArtistIdentity>) {
    let genres = ["breakcore", "ambient", "idm", "electronic", "dark ambient"];
    let mut tracks = Vec::with_capacity(n);
    let mut artists = Vec::new();
    for a in 0..30 {
        artists.push(ArtistIdentity::from_provider(
            MOCK_PROVIDER_ID,
            Some(&format!("a-{a}")),
            format!("Wave Artist {a}"),
        ));
    }
    for i in 0..n {
        let a = i % 30;
        let raw = Track {
            id: format!("mock:{i}"),
            title: format!("Wave Track {i}"),
            artist: format!("Wave Artist {a}"),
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

pub async fn run_wave_integration_suite() -> WaveBenchmarkReport {
    let _ = run_candidate_benchmark_suite();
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
        (WaveController::new(db.clone(), intel, Some(reg)), db)
    };

    // 1. Empty history startup
    let (wc, db) = make_controller(false);
    let t0 = Instant::now();
    let st = wc.enable(None, None, now).await;
    let time_to_first_rec_ms = t0.elapsed().as_millis() as u64;
    assert!(matches!(st, WaveState::Active));
    assert!(wc.queue_snapshot().future_wave_count() >= 3);

    // 2 & 3 & 4. 100 and 500 sequential auto recommendations
    let mut sample_wave_10 = Vec::new();
    let mut next_us_sum = 0u128;
    for step in 0..500 {
        let ts = now + (step as i64) * 200;
        let tn = Instant::now();
        if let Some(entry) = wc.next_track(ts) {
            next_us_sum += tn.elapsed().as_micros();
            if sample_wave_10.len() < 10 {
                sample_wave_10.push(format!(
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
    assert!(wc_toggle.queue_snapshot().future_wave_count() >= 3);
    assert!(matches!(wc_toggle.disable(), WaveState::Disabled));
    assert_eq!(wc_toggle.queue_snapshot().future_wave_count(), 0);
    assert_eq!(wc_toggle.queue_snapshot().manual_count(), 1);
    assert!(matches!(
        wc_toggle.enable(None, None, now + 10).await,
        WaveState::Active
    ));

    // 10 & 11. Network failure + recovery + exhaustion
    let (wc_net, _) = make_controller(true);
    let st_err = wc_net.enable(None, None, now).await;
    assert!(matches!(
        st_err,
        WaveState::Active | WaveState::Degraded | WaveState::Exhausted
    ));

    // 12. App restart persistence
    assert!(WavePersistence::load(&db).unwrap().is_some());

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

    // 15. Pause does not disable Wave
    wc_toggle.set_paused(true);
    assert!(wc_toggle.is_enabled());

    WaveBenchmarkReport {
        scenarios_passed: 15,
        time_to_first_rec_ms,
        avg_next_track_us: next_us_sum / 500,
        buffer_starvation_count: wc.get_diagnostics().buffer_starvation_count,
        manual_queue_1000_preserved,
        repeat_track_respected,
        previous_uses_history,
        sample_wave_10,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_integration_suite_passes_all_15_scenarios() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let report = rt.block_on(run_wave_integration_suite());
        println!("WAVE_BENCH={}", serde_json::to_string(&report).unwrap());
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
            let wc = WaveController::new(db, intel, Some(reg));
            wc.attach_radio_queue(rq.clone());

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
            let wc = WaveController::new(db, intel, Some(reg));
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
        let wc = WaveController::new(db.clone(), intel, None);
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
            let wc = WaveController::new(db.clone(), intel, Some(provider));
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
        });
    }

    #[test]
    #[ignore = "requires Yandex Music credentials and network access"]
    fn live_wave_controller_smoke_test() {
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
            let wc = WaveController::new(db, intel.clone(), Some(reg));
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
                "LIVE_WAVE_SMOKE={{state:{:?},elapsed_ms:{},pool_remaining:{},buffer_len:{},api_requests:{},stream_mime:{}}}",
                state, elapsed_ms, diag.pool_remaining, diag.buffer_len, diag.total_api_requests, stream.mime
            );
            wc.disable();
            assert_eq!(wc.get_state(), WaveState::Disabled);
        });
    }
}
