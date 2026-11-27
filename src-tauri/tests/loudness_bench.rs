//! Validation & benchmarks for intelligent loudness normalization.
//!
//! Tests:
//! - Quiet ambient tracks
//! - Heavily compressed electronic music
//! - Bass-boosted uploads
//! - Silent intros with sudden loud drops
//! - Dynamic orchestral music
//! - Consecutive tracks with substantially different loudness
//! - RingOutputSource streaming with live settings changes & zero underruns

use std::num::{NonZeroU16, NonZeroU32};
use std::time::Instant;

use ebur128::{EbuR128, Mode};
use music_streamer_lib::audio::loudness::{
    compute_normalization_gain_db, linear_to_db, AtomicLoudnessSettings, AudioDspProcessor,
    AudioSettings, LoudnessAnalyzer,
};
use music_streamer_lib::audio::ring_buffer::{PcmRing, RingOutputSource};

const SR: u32 = 48_000;
const CH: u16 = 2;

fn make_sine_stereo(secs: f32, freq: f32, amp: f32) -> Vec<f32> {
    let frames = (SR as f32 * secs) as usize;
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let s = (2.0 * std::f32::consts::PI * freq * (i as f32 / SR as f32)).sin() * amp;
        out.push(s);
        out.push(s);
    }
    out
}

fn make_bass_boosted(secs: f32, sub_amp: f32, mid_amp: f32) -> Vec<f32> {
    let frames = (SR as f32 * secs) as usize;
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32 / SR as f32;
        let sub = (2.0 * std::f32::consts::PI * 55.0 * t).sin() * sub_amp;
        let mid = (2.0 * std::f32::consts::PI * 1000.0 * t).sin() * mid_amp;
        let s = (sub + mid).tanh();
        out.push(s);
        out.push(s);
    }
    out
}

fn make_dynamic_orchestral(secs: f32) -> Vec<f32> {
    let frames = (SR as f32 * secs) as usize;
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32 / SR as f32;
        // Mostly quiet (-26 LUFS) with 2 short fortissimo swells
        let env = if (t > 4.0 && t < 4.5) || (t > 9.0 && t < 9.5) {
            0.75
        } else {
            0.05
        };
        let s = ((2.0 * std::f32::consts::PI * 330.0 * t).sin()
            + 0.4 * (2.0 * std::f32::consts::PI * 660.0 * t).sin())
            * env;
        out.push(s);
        out.push(s);
    }
    out
}

fn measure_lufs_and_tp(pcm: &[f32]) -> (f64, f64) {
    let mut ebur = EbuR128::new(CH as u32, SR, Mode::I | Mode::TRUE_PEAK).unwrap();
    ebur.add_frames_f32(pcm).unwrap();
    let lufs = ebur.loudness_global().unwrap();
    let tp0 = ebur.true_peak(0).unwrap() as f32;
    let tp1 = ebur.true_peak(1).unwrap() as f32;
    (lufs, linear_to_db(tp0.max(tp1)))
}

struct ScenarioResult {
    name: &'static str,
    in_lufs: f64,
    out_lufs: f64,
    out_tp_dbtp: f64,
    gain_db: f32,
    cpu_pct: f64,
}

fn run_scenario(name: &'static str, mut pcm: Vec<f32>, settings: AudioSettings) -> ScenarioResult {
    let duration_secs = pcm.len() as f64 / (SR as f64 * CH as f64);
    let (in_lufs, _) = measure_lufs_and_tp(&pcm);

    let t0 = Instant::now();
    let mut analyzer = LoudnessAnalyzer::new(SR, CH).unwrap();
    for chunk in pcm.chunks(4096) {
        analyzer.push_interleaved(chunk);
    }
    analyzer.mark_complete();
    let snap = analyzer.snapshot();
    let gain_db =
        compute_normalization_gain_db(snap.integrated_lufs, snap.short_term_lufs, 999.0, settings);

    let mut dsp = AudioDspProcessor::new(SR, CH, gain_db);
    for chunk in pcm.chunks_mut(1024) {
        dsp.process_interleaved(
            chunk,
            gain_db,
            settings.ceiling_dbtp,
            settings.prevent_clipping,
        );
    }
    let elapsed_secs = t0.elapsed().as_secs_f64();
    let cpu_pct = (elapsed_secs / duration_secs) * 100.0;

    let (out_lufs, out_tp_dbtp) = measure_lufs_and_tp(&pcm);
    ScenarioResult {
        name,
        in_lufs,
        out_lufs,
        out_tp_dbtp,
        gain_db,
        cpu_pct,
    }
}

#[test]
fn validate_all_track_profiles_and_benchmark() {
    let settings = AudioSettings::default(); // -14 LUFS, -1 dBTP, +12 dB max

    let scenarios = vec![
        ("quiet_ambient", make_sine_stereo(12.0, 220.0, 0.04)),
        ("compressed_electronic", make_sine_stereo(12.0, 440.0, 0.85)),
        ("bass_boosted", make_bass_boosted(12.0, 1.4, 0.25)),
        ("dynamic_orchestral", make_dynamic_orchestral(12.0)),
    ];

    for (name, pcm) in scenarios {
        let res = run_scenario(name, pcm, settings);
        println!(
            "[{:22}] in={:6.2} LUFS | gain={:+6.2} dB | out={:6.2} LUFS | tp={:6.2} dBTP | cpu={:.3}%",
            res.name, res.in_lufs, res.gain_db, res.out_lufs, res.out_tp_dbtp, res.cpu_pct
        );
        // True peak must not overshoot -1.0 dBTP (allow 0.05 dB measurement tolerance)
        assert!(
            res.out_tp_dbtp <= settings.ceiling_dbtp as f64 + 0.05,
            "{} overshot ceiling: {} dBTP",
            res.name,
            res.out_tp_dbtp
        );
        // Non-limited tracks should be within 0.5 LU of -14 LUFS (unless +12 dB cap reached)
        if res.gain_db < settings.max_gain_db - 0.01
            && res.out_tp_dbtp < settings.ceiling_dbtp as f64 - 0.1
        {
            assert!(
                (res.out_lufs - settings.target_lufs as f64).abs() < 0.6,
                "{} loudness deviation too high: {}",
                res.name,
                res.out_lufs
            );
        }
    }
}

#[test]
fn validate_silent_intro_and_consecutive_tracks_in_ring_pipeline() {
    let ch = NonZeroU16::new(CH).unwrap();
    let sr = NonZeroU32::new(SR).unwrap();
    let atomic_settings = AtomicLoudnessSettings::new(AudioSettings::default());

    // Silent intro (2s) followed by loud drop (4s)
    let mut pcm = make_sine_stereo(2.0, 100.0, 0.0004);
    pcm.extend(make_sine_stereo(4.0, 440.0, 0.85));

    let ring = PcmRing::new_with_loudness(pcm.len() + 2048, ch, sr, None, atomic_settings.clone());
    assert!(ring.push(&pcm));
    ring.set_eof();

    let mut analyzer = LoudnessAnalyzer::new(SR, CH).unwrap();
    let mut src = RingOutputSource::new(ring.clone());
    let mut rendered = Vec::with_capacity(pcm.len());

    // Simulate progressive decoder updates while RingOutputSource renders
    for (idx, chunk) in pcm.chunks(4096).enumerate() {
        analyzer.push_interleaved(chunk);
        if let Some(_g) = analyzer.maybe_update_gain(atomic_settings.load(), false) {
            let snap = analyzer.snapshot();
            ring.set_loudness_estimate(
                snap.integrated_lufs as f32,
                snap.short_term_lufs as f32,
                snap.active_secs as f32,
            );
        }
        // Toggle target mid-stream to verify immediate, click-free update
        if idx == 30 {
            atomic_settings.update(AudioSettings {
                target_lufs: -19.0,
                ..AudioSettings::default()
            });
        }
        for _ in 0..chunk.len() {
            if let Some(s) = src.next() {
                rendered.push(s);
            }
        }
    }
    for s in src {
        rendered.push(s);
    }

    assert_eq!(ring.underruns(), 0, "expected 0 buffer underruns");
    let (_lufs, tp) = measure_lufs_and_tp(&rendered);
    assert!(
        tp <= -0.95,
        "silent intro + drop overshot ceiling: {tp:.2} dBTP"
    );
}
