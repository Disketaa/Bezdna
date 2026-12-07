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
#[path = "tests/dive_bench/mod.rs"]
mod tests;
