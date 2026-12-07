use super::*;

#[test]
fn play_generations_supersede_queued_and_resolving_requests() {
    let (tx, rx) = std::sync::mpsc::channel();
    let engine = AudioEngine {
        tx,
        play_generation: Arc::new(Mutex::new(0)),
        startup_active: Arc::new(AtomicBool::new(false)),
        loudness_settings: AtomicLoudnessSettings::new(AudioSettings::default()),
    };
    let play = |seq: u64| EngineCommand::Play {
        track_id: seq.to_string(),
        url: String::new(),
        duration_ms: 0,
        is_hls: false,
        prefetched: None,
        prefetched_bytes: None,
        prefetched_total: None,
        crossfade_ms: 1000,
        play_seq: seq,
    };
    let first = engine.begin_play();
    engine.send_play(play(1), first);
    let second = engine.begin_play();
    engine.send_play(play(1), first);
    engine.send(EngineCommand::Pause);
    engine.send_play(play(2), second);
    let (_, queued_generation) = rx.try_recv().unwrap();
    assert_ne!(
        queued_generation,
        Some(*engine.play_generation.lock().unwrap())
    );
    assert!(matches!(rx.try_recv().unwrap().0, EngineCommand::Pause));
    assert!(matches!(
        rx.try_recv().unwrap().0,
        EngineCommand::Play { play_seq: 2, .. }
    ));
    assert!(rx.try_recv().is_err());

    engine.send(EngineCommand::Stop);
    assert!(!engine.is_current_play(second));
    engine.send_play(play(2), second);
    assert!(matches!(rx.try_recv().unwrap().0, EngineCommand::Stop));
    assert!(rx.try_recv().is_err());
    let third = engine.begin_play();
    engine.send_play(play(3), third);
    assert!(matches!(
        rx.try_recv().unwrap().0,
        EngineCommand::Play { play_seq: 3, .. }
    ));
}

#[test]
fn prefetch_slot_rejects_stale_requests_and_expired_links() {
    let slot = PrefetchSlot::new();
    let entry = |id: &str, valid_until| PrefetchEntry {
        playback_entry_id: id.into(),
        track_id: id.into(),
        url: "https://example.test/audio".into(),
        is_hls: false,
        hls: None,
        progressive: Some(vec![1, 2, 3]),
        progressive_total: None,
        valid_until,
    };
    let old = slot.begin();
    let current = slot.begin();
    assert!(slot.set_if_current(current, entry("b", None)));
    assert!(!slot.set_if_current(old, entry("a", None)));
    assert_eq!(
        slot.take_if_matches("b", Some("b")).unwrap().progressive,
        Some(vec![1, 2, 3])
    );
    let generation = slot.begin();
    assert!(slot.set_if_current(generation, entry("expired", Some(Instant::now()))));
    assert!(slot.current_track_id().is_none());
    assert!(slot.take_if_matches("expired", Some("expired")).is_none());
    let generation = slot.begin();
    assert!(slot.take_if_matches("playing", Some("playing")).is_none());
    assert!(!slot.set_if_current(generation, entry("late", None)));
    let generation = slot.begin();
    assert!(slot.set_if_current(generation, entry("same-track", None)));
    assert!(slot
        .take_if_matches("same-track", Some("another-occurrence"))
        .is_none());
}

#[test]
fn hls_url_detection_handles_query_strings_and_hosts() {
    assert!(is_hls_url(
        "https://playback.media-streaming.soundcloud.cloud/aac_96k/x.m3u8?Policy=abc&Signature=xyz"
    ));
    assert!(is_hls_url("https://cf-hls-media.sndcdn.com/media/0/10/seg"));
    assert!(is_hls_url("https://example.com/playlist/track.json?x=1"));
    assert!(!is_hls_url(
        "https://cf-media.sndcdn.com/track.mp3?Policy=abc"
    ));
}
