use super::*;

#[test]
fn ring_pushes_pops_flushes_and_detects_underrun() {
    let ch = NonZeroU16::new(2).unwrap();
    let sr = NonZeroU32::new(48000).unwrap();
    let ring = PcmRing::new(4096, ch, sr, None);
    assert!(ring.push(&[0.25, -0.25, 0.5, -0.5]));
    let mut src = RingOutputSource::new(ring.clone());

    assert_eq!(src.next(), Some(0.25));
    assert_eq!(src.next(), Some(-0.25));
    assert_eq!(src.next(), Some(0.5));
    assert_eq!(src.next(), Some(-0.5));
    assert_eq!(ring.underruns(), 0);

    // Before EOF, empty ring yields silence and records one underrun burst.
    assert_eq!(src.next(), Some(0.0));
    assert_eq!(src.next(), Some(0.0));
    assert_eq!(ring.underruns(), 1);

    // Flush resets buffer and updates played cursor.
    assert!(ring.push(&[1.0, 2.0]));
    ring.flush(96_000);
    assert_eq!(ring.played_ms(), 1000);
    assert_eq!(ring.buffered_samples(), 0);

    // EOF ends the iterator once buffer is empty.
    ring.set_eof();
    // Drain local batch from src first? `src` already drained local before underrun.
    assert_eq!(src.next(), None);
}

#[test]
fn flush_with_fade_ramps_output_after_seek() {
    let ch = NonZeroU16::new(2).unwrap();
    let sr = NonZeroU32::new(1000).unwrap();
    let ring = PcmRing::new(4096, ch, sr, None);
    let pcm = vec![1.0f32; 4000];
    assert!(ring.push(&pcm));
    let mut src = RingOutputSource::new(ring.clone());
    // Warm up so the first generation is already observed.
    for _ in 0..16 {
        let _ = src.next();
    }
    // 10 ms fade at 1 kHz stereo = 10 frames = 20 samples.
    ring.flush_with_fade(0, 10);
    assert!(ring.push(&pcm));
    let first = src.next().unwrap();
    assert!(
        first.abs() < 1e-6,
        "first sample after seek must be faded in"
    );
    let mut last = first;
    for _ in 0..40 {
        last = src.next().unwrap();
    }
    assert!(last > 0.9, "fade-in should reach unity, got {last}");
}

#[test]
fn tape_stop_decelerates_to_pause_and_resumes() {
    let ch = NonZeroU16::new(2).unwrap();
    let sr = NonZeroU32::new(44100).unwrap();
    let total_frames = 44100;
    let ring = PcmRing::new(total_frames * 2 + 1024, ch, sr, None);
    let mut pcm = Vec::with_capacity(total_frames * 2);
    for i in 0..total_frames {
        let s = ((i as f32) * 0.05).sin() * 0.8;
        pcm.push(s);
        pcm.push(s);
    }
    assert!(ring.push(&pcm));

    let mut src = RingOutputSource::new(ring.clone());
    // Warm normal playback
    for _ in 0..200 {
        assert!(src.next().is_some());
    }
    assert_eq!(ring.tape_mode(), TAPE_NORMAL);

    ring.request_tape_stop();
    // Run slightly longer than TAPE_STOP_SECS (0.42s = 18,522 frames = 37,044 samples)
    for _ in 0..42_000 {
        assert!(src.next().is_some());
    }
    assert_eq!(ring.tape_mode(), TAPE_PAUSED);
    // After reaching paused state, output is silence
    assert_eq!(src.next(), Some(0.0));
    assert_eq!(src.next(), Some(0.0));

    // Resuming ramps smoothly back to normal playback
    ring.request_tape_start();
    for _ in 0..16_000 {
        assert!(src.next().is_some());
    }
    assert_eq!(ring.tape_mode(), TAPE_NORMAL);
}

#[test]
fn crossfade_ramps_in_and_out_to_completion() {
    let ch = NonZeroU16::new(2).unwrap();
    let sr = NonZeroU32::new(1000).unwrap();
    // 1000 Hz stereo: 100 ms = 100 frames = 200 samples
    let ring = PcmRing::new(4096, ch, sr, None);
    let pcm = vec![1.0f32; 2000];
    assert!(ring.push(&pcm));

    let mut src = RingOutputSource::new_with_fade(ring.clone(), 100);
    // First frame starts at gain 0.0
    assert_eq!(src.next(), Some(0.0));
    assert_eq!(src.next(), Some(0.0));

    // Advance to end of 100ms fade-in (198 more samples)
    let mut last = 0.0;
    for _ in 0..198 {
        last = src.next().unwrap();
    }
    assert!(
        last > 0.98,
        "expected near-unity at end of fade-in, got {last}"
    );

    // Next sample is full unity
    assert!((src.next().unwrap() - 1.0).abs() < 1e-6);
    assert!((src.next().unwrap() - 1.0).abs() < 1e-6);

    // Trigger 50ms fade-out (50 frames = 100 samples)
    ring.request_fade_out(50);
    let first_out = src.next().unwrap();
    assert!((first_out - 1.0).abs() < 1e-6);
    for _ in 0..99 {
        assert!(src.next().is_some());
    }
    // After fade-out completes, iterator ends
    assert_eq!(src.next(), None);
}
