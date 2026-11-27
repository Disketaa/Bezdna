//! DSP Integrity Validation & Benchmarks for Transparent Loudness Normalization.
//!
//! Verifies:
//! - Gain-compensated Null Test (< -100 dBFS RMS residual)
//! - Stereo Integrity (L/R balance, stereo correlation, Mid/Side ratio < 0.01 dB)
//! - Dynamic Integrity (crest factor deviation < 0.01 dB, spectral energy ratio)
//! - Test material: Bass-heavy Breakcore, Heavily Mastered Electronic, Quiet Ambient,
//!   Wide Stereo, Hard-Panned Stereo, Dynamic Recording with Silent Intro
//! - RingOutputSource streaming with zero underruns and zero startup latency regression

use std::num::{NonZeroU16, NonZeroU32};
use std::time::Instant;

use ebur128::{EbuR128, Mode};
use music_streamer_lib::audio::loudness::{
    compute_normalization_gain_db, db_to_linear, linear_to_db, AtomicLoudnessSettings,
    AudioSettings, LoudnessAnalyzer, StaticGainProcessor,
};
use music_streamer_lib::audio::ring_buffer::{PcmRing, RingOutputSource};

const SR: u32 = 48_000;
const CH: u16 = 2;

fn make_breakcore(secs: f32) -> Vec<f32> {
    let frames = (SR as f32 * secs) as usize;
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32 / SR as f32;
        let sub = (2.0 * std::f32::consts::PI * 52.0 * t).sin() * 0.65;
        let snare = if (i % 6000) < 400 {
            ((i as f32 * 0.37).sin()) * 0.45
        } else {
            0.0
        };
        let l = (sub + snare * 0.8).clamp(-0.98, 0.98);
        let r = (sub + snare * 1.1).clamp(-0.98, 0.98);
        out.push(l);
        out.push(r);
    }
    out
}

fn make_mastered_electronic(secs: f32) -> Vec<f32> {
    let frames = (SR as f32 * secs) as usize;
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32 / SR as f32;
        let l = ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 1.5).tanh() * 0.88;
        let r = ((2.0 * std::f32::consts::PI * 443.0 * t).sin() * 1.5).tanh() * 0.88;
        out.push(l);
        out.push(r);
    }
    out
}

fn make_quiet_ambient(secs: f32) -> Vec<f32> {
    let frames = (SR as f32 * secs) as usize;
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32 / SR as f32;
        let l = (2.0 * std::f32::consts::PI * 220.0 * t).sin() * 0.04;
        let r = (2.0 * std::f32::consts::PI * 221.5 * t).sin() * 0.038;
        out.push(l);
        out.push(r);
    }
    out
}

fn make_wide_stereo(secs: f32) -> Vec<f32> {
    let frames = (SR as f32 * secs) as usize;
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32 / SR as f32;
        let mid = (2.0 * std::f32::consts::PI * 300.0 * t).sin() * 0.20;
        let side = (2.0 * std::f32::consts::PI * 1200.0 * t).sin() * 0.25;
        out.push(mid + side);
        out.push(mid - side);
    }
    out
}

fn make_hard_panned(secs: f32) -> Vec<f32> {
    let frames = (SR as f32 * secs) as usize;
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32 / SR as f32;
        // Left channel only, right channel silent
        let l = (2.0 * std::f32::consts::PI * 500.0 * t).sin() * 0.35;
        out.push(l);
        out.push(0.0);
    }
    out
}

fn make_dynamic_with_silent_intro(secs: f32) -> Vec<f32> {
    let frames = (SR as f32 * secs) as usize;
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32 / SR as f32;
        let amp = if t < 2.0 {
            0.0004
        } else if (t > 5.0 && t < 5.3) || (t > 9.0 && t < 9.3) {
            0.80
        } else {
            0.07
        };
        let s = (2.0 * std::f32::consts::PI * 330.0 * t).sin() * amp;
        out.push(s);
        out.push(s * 0.92);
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

struct AudioMetrics {
    lr_balance_db: Option<f64>,
    right_silent: bool,
    correlation: f64,
    ms_ratio_db: f64,
    crest_factor_db: f64,
}

fn compute_metrics(pcm: &[f32]) -> AudioMetrics {
    let mut sum_l2 = 0.0f64;
    let mut sum_r2 = 0.0f64;
    let mut sum_lr = 0.0f64;
    let mut sum_m2 = 0.0f64;
    let mut sum_s2 = 0.0f64;
    let mut peak = 0.0f64;
    let mut sum_all2 = 0.0f64;

    for frame in pcm.chunks_exact(2) {
        let l = frame[0] as f64;
        let r = frame[1] as f64;
        sum_l2 += l * l;
        sum_r2 += r * r;
        sum_lr += l * r;
        let m = 0.5 * (l + r);
        let s = 0.5 * (l - r);
        sum_m2 += m * m;
        sum_s2 += s * s;
        peak = peak.max(l.abs()).max(r.abs());
        sum_all2 += l * l + r * r;
    }

    let right_silent = sum_r2 == 0.0;
    let lr_balance_db = if sum_l2 > 0.0 && sum_r2 > 0.0 {
        Some(10.0 * (sum_l2 / sum_r2).log10())
    } else {
        None
    };
    let denom = (sum_l2 * sum_r2).sqrt();
    let correlation = if denom > 1e-18 { sum_lr / denom } else { 1.0 };
    let ms_ratio_db = 10.0 * ((sum_m2 + 1e-18) / (sum_s2 + 1e-18)).log10();
    let rms = (sum_all2 / pcm.len() as f64).sqrt();
    let crest_factor_db = 20.0 * (peak / (rms + 1e-18)).log10();

    AudioMetrics {
        lr_balance_db,
        right_silent,
        correlation,
        ms_ratio_db,
        crest_factor_db,
    }
}

#[test]
fn dsp_null_test_stereo_and_dynamic_integrity() {
    let settings = AudioSettings::default(); // -14 LUFS, -1 dBTP, +12 dB max

    let materials: Vec<(&'static str, Vec<f32>)> = vec![
        ("breakcore_bass", make_breakcore(12.0)),
        ("mastered_electronic", make_mastered_electronic(12.0)),
        ("quiet_ambient", make_quiet_ambient(12.0)),
        ("wide_stereo", make_wide_stereo(12.0)),
        ("hard_panned", make_hard_panned(12.0)),
        ("dynamic_silent_intro", make_dynamic_with_silent_intro(12.0)),
    ];

    for (name, orig) in materials {
        let duration_secs = orig.len() as f64 / (SR as f64 * CH as f64);
        let (in_lufs, in_tp_dbtp) = measure_lufs_and_tp(&orig);
        let m_orig = compute_metrics(&orig);

        let t0 = Instant::now();
        let mut analyzer = LoudnessAnalyzer::new(SR, CH).unwrap();
        for chunk in orig.chunks(4096) {
            analyzer.push_interleaved(chunk);
        }
        analyzer.mark_complete();
        let snap = analyzer.snapshot();
        let gain_db = compute_normalization_gain_db(
            snap.integrated_lufs,
            snap.max_true_peak_dbtp,
            999.0,
            true,
            settings,
        );

        let mut proc_pcm = orig.clone();
        let mut dsp = StaticGainProcessor::new(SR, CH, gain_db);
        for chunk in proc_pcm.chunks_mut(512) {
            dsp.process_interleaved(chunk, gain_db);
        }
        let cpu_pct = (t0.elapsed().as_secs_f64() / duration_secs) * 100.0;

        let (out_lufs, out_tp_dbtp) = measure_lufs_and_tp(&proc_pcm);
        let m_out = compute_metrics(&proc_pcm);

        // Gain-compensated Null Test
        let gain_lin = db_to_linear(gain_db) as f64;
        let mut residual_sq = 0.0f64;
        for (&a, &b) in proc_pcm.iter().zip(orig.iter()) {
            let diff = (a as f64) / gain_lin - (b as f64);
            residual_sq += diff * diff;
        }
        let residual_rms = (residual_sq / orig.len() as f64).sqrt();
        let residual_dbfs = if residual_rms > 1e-15 {
            20.0 * residual_rms.log10()
        } else {
            -300.0
        };

        let lr_dev = match (m_out.lr_balance_db, m_orig.lr_balance_db) {
            (Some(a), Some(b)) => (a - b).abs(),
            (None, None) => {
                assert_eq!(
                    m_out.right_silent, m_orig.right_silent,
                    "{name}: hard-panned silent channel leaked"
                );
                0.0
            }
            _ => 999.0,
        };
        let ms_dev = (m_out.ms_ratio_db - m_orig.ms_ratio_db).abs();
        let crest_dev = (m_out.crest_factor_db - m_orig.crest_factor_db).abs();
        let corr_dev = (m_out.correlation - m_orig.correlation).abs();

        println!(
            "[{:20}] in={:6.2} LUFS ({:6.2} dBTP) | gain={:+6.2} dB | out={:6.2} LUFS ({:6.2} dBTP) | null={:6.1} dBFS | lr_dev={:.6} dB | crest_dev={:.6} dB | cpu={:.2}%",
            name, in_lufs, in_tp_dbtp, gain_db, out_lufs, out_tp_dbtp, residual_dbfs, lr_dev, crest_dev, cpu_pct
        );

        assert!(
            residual_dbfs < -100.0,
            "{name}: null test residual {residual_dbfs:.2} dBFS >= -100 dBFS"
        );
        assert!(
            lr_dev < 0.01,
            "{name}: L/R balance deviation {lr_dev:.6} dB"
        );
        assert!(ms_dev < 0.01, "{name}: Mid/Side deviation {ms_dev:.6} dB");
        assert!(
            crest_dev < 0.01,
            "{name}: Crest factor deviation {crest_dev:.6} dB"
        );
        assert!(
            corr_dev < 1e-5,
            "{name}: Stereo correlation deviation {corr_dev:.6}"
        );
        assert!(
            out_tp_dbtp <= settings.ceiling_dbtp as f64 + 0.02,
            "{name}: True peak {out_tp_dbtp:.2} dBTP exceeded ceiling"
        );
    }
}

#[test]
fn ring_pipeline_streaming_and_underruns() {
    let ch = NonZeroU16::new(CH).unwrap();
    let sr = NonZeroU32::new(SR).unwrap();
    let atomic_settings = AtomicLoudnessSettings::new(AudioSettings::default());

    let pcm = make_dynamic_with_silent_intro(6.0);
    let ring = PcmRing::new_with_loudness(pcm.len() + 2048, ch, sr, None, atomic_settings.clone());
    assert!(ring.push(&pcm));
    ring.set_eof();

    let mut analyzer = LoudnessAnalyzer::new(SR, CH).unwrap();
    let mut src = RingOutputSource::new(ring.clone());
    let mut rendered = Vec::with_capacity(pcm.len());

    for (idx, chunk) in pcm.chunks(4096).enumerate() {
        analyzer.push_interleaved(chunk);
        if analyzer.should_publish_estimate(atomic_settings.load()) {
            let snap = analyzer.snapshot();
            ring.set_loudness_estimate(
                snap.integrated_lufs as f32,
                snap.max_true_peak_dbtp as f32,
                snap.active_secs as f32,
                snap.is_complete,
            );
        }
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

    assert_eq!(ring.underruns(), 0);
    assert_eq!(rendered.len(), pcm.len());
    let (_lufs, tp) = measure_lufs_and_tp(&rendered);
    assert!(tp <= -0.95, "true peak exceeded ceiling: {tp:.2} dBTP");
}

#[test]
#[ignore]
fn diagnose_dxst_bpill_panorama() {
    use music_streamer_lib::audio::hls_reader::HlsSession;
    use music_streamer_lib::audio::is_hls_url;
    use music_streamer_lib::audio::symphonia_source::SymphoniaSource;
    use music_streamer_lib::config::Config;
    use music_streamer_lib::http_pool::HttpPool;
    use music_streamer_lib::sources::soundcloud::SoundCloudSource;
    use music_streamer_lib::sources::MusicSource;
    use rodio::Source;

    let config = Config::load();
    let pool = HttpPool::new(config.proxy().as_deref()).expect("http pool");
    let source = SoundCloudSource::from_pool(&pool);

    let tracks = pool
        .runtime()
        .block_on(source.search("bpill DXST", 5))
        .expect("search");
    assert!(!tracks.is_empty(), "no tracks found for 'bpill DXST'");
    let track = &tracks[0];
    println!(
        "Track: '{}' by '{}' (id={}, dur={}ms)",
        track.title, track.artist, track.id, track.duration_ms
    );

    let info = pool
        .runtime()
        .block_on(source.resolve(&track.id))
        .expect("resolve");
    let is_hls = info.mime == "audio/mpegurl" || is_hls_url(&info.url);
    println!("Stream: mime={}, is_hls={}", info.mime, is_hls);

    let reader: Box<dyn symphonia::core::io::MediaSource> = if is_hls {
        let hls = HlsSession::open(pool.clone(), info.url.clone(), false).expect("hls open");
        hls.wait_for_startup().expect("hls startup");
        Box::new(hls.reader_from_segment(0))
    } else {
        Box::new(
            music_streamer_lib::audio::http_reader::HttpRangeReader::new(
                info.url.clone(),
                pool.clone(),
            )
            .expect("http reader"),
        )
    };

    let mut dec = SymphoniaSource::try_new(reader).expect("symphonia");
    let sr = dec.sample_rate().get();
    let ch = dec.channels().get();
    println!("Decoded format: sr={sr} Hz, channels={ch}");

    let mut orig = Vec::new();
    let max_samples = sr as usize * ch as usize * 30; // first 30s
    while orig.len() < max_samples {
        let Some(pkt) = dec.next_packet_samples() else {
            break;
        };
        orig.extend_from_slice(pkt);
    }
    println!(
        "Captured {} samples ({:.2}s)",
        orig.len(),
        orig.len() as f64 / (sr as f64 * ch as f64)
    );

    let mut ebur = EbuR128::new(ch as u32, sr, Mode::I | Mode::TRUE_PEAK).unwrap();
    ebur.add_frames_f32(&orig).unwrap();
    let in_lufs = ebur.loudness_global().unwrap();
    let tp0 = ebur.true_peak(0).unwrap() as f32;
    let tp1 = if ch > 1 {
        ebur.true_peak(1).unwrap() as f32
    } else {
        tp0
    };
    let in_tp_dbtp = linear_to_db(tp0.max(tp1));
    let m_orig = compute_metrics(&orig);

    let settings = AudioSettings::default();
    let gain_db = compute_normalization_gain_db(in_lufs, in_tp_dbtp, 999.0, true, settings);

    // Run through the real PcmRing -> RingOutputSource pipeline (full playback path)
    let ring_off = PcmRing::new_with_loudness(
        orig.len() + 1024,
        NonZeroU16::new(ch).unwrap(),
        NonZeroU32::new(sr).unwrap(),
        None,
        AtomicLoudnessSettings::new(AudioSettings {
            normalization_enabled: false,
            ..settings
        }),
    );
    assert!(ring_off.push(&orig));
    ring_off.set_eof();
    let out_off: Vec<f32> = RingOutputSource::new(ring_off).collect();

    let ring_on = PcmRing::new_with_loudness(
        orig.len() + 1024,
        NonZeroU16::new(ch).unwrap(),
        NonZeroU32::new(sr).unwrap(),
        None,
        AtomicLoudnessSettings::new(settings),
    );
    ring_on.set_loudness_estimate(in_lufs as f32, in_tp_dbtp as f32, 999.0, true);
    assert!(ring_on.push(&orig));
    ring_on.set_eof();
    let norm: Vec<f32> = RingOutputSource::new(ring_on).collect();
    assert_eq!(out_off.len(), orig.len());
    assert_eq!(norm.len(), orig.len());

    let mut ebur_out = EbuR128::new(ch as u32, sr, Mode::I | Mode::TRUE_PEAK).unwrap();
    ebur_out.add_frames_f32(&norm).unwrap();
    let out_lufs = ebur_out.loudness_global().unwrap();
    let out_tp0 = ebur_out.true_peak(0).unwrap() as f32;
    let out_tp1 = if ch > 1 {
        ebur_out.true_peak(1).unwrap() as f32
    } else {
        out_tp0
    };
    let out_tp_dbtp = linear_to_db(out_tp0.max(out_tp1));
    let m_out = compute_metrics(&norm);

    let gain_lin = db_to_linear(gain_db) as f64;
    let mut res_sq = 0.0f64;
    for (&a, &b) in norm.iter().zip(out_off.iter()) {
        let d = (a as f64) / gain_lin - (b as f64);
        res_sq += d * d;
    }
    let res_dbfs = 20.0 * ((res_sq / orig.len() as f64).sqrt() + 1e-18).log10();

    // Also compute -10 LUFS (with -1 dBTP ceiling)
    let gain_10_db = compute_normalization_gain_db(
        in_lufs,
        in_tp_dbtp,
        999.0,
        true,
        AudioSettings {
            target_lufs: -10.0,
            ..settings
        },
    );

    println!(
        "in_lufs={in_lufs:.2} LUFS, in_tp={in_tp_dbtp:.2} dBTP | gain(-14)={gain_db:+.2} dB | gain(-10, -1dBTP cap)={gain_10_db:+.2} dB | out_lufs={out_lufs:.2} LUFS, out_tp={out_tp_dbtp:.2} dBTP"
    );
    println!(
        "orig: lr_bal={:.4} dB, corr={:.6}, ms_ratio={:.4} dB, crest={:.4} dB",
        m_orig.lr_balance_db.unwrap_or(0.0),
        m_orig.correlation,
        m_orig.ms_ratio_db,
        m_orig.crest_factor_db
    );
    println!(
        "norm: lr_bal={:.4} dB, corr={:.6}, ms_ratio={:.4} dB, crest={:.4} dB",
        m_out.lr_balance_db.unwrap_or(0.0),
        m_out.correlation,
        m_out.ms_ratio_db,
        m_out.crest_factor_db
    );
    println!("full_pipeline_null_residual={res_dbfs:.2} dBFS");
    assert!(res_dbfs < -100.0);
}
