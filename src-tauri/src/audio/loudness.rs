//! Intelligent ITU-R BS.1770 / EBU R128 loudness normalization and
//! 4x-oversampled stereo-linked lookahead true-peak limiter.
//!
//! Real-time safety:
//! - [`LoudnessAnalyzer`] runs on the decoder / prefetch threads (never on the
//!   audio output callback thread).
//! - [`AudioDspProcessor`] (smooth gain stage + [`TruePeakLimiter`]) runs in
//!   [`super::ring_buffer::RingOutputSource`] with all buffers pre-allocated
//!   at construction time: zero heap allocations, zero locks, and zero DB
//!   queries during audio rendering.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use ebur128::{EbuR128, Mode};
use serde::{Deserialize, Serialize};

pub const LOUDNESS_ALGORITHM_VERSION: u32 = 1;
pub const DEFAULT_TARGET_LUFS: f32 = -14.0;
pub const DEFAULT_TRUE_PEAK_CEILING_DBTP: f32 = -1.0;
pub const DEFAULT_MAX_GAIN_DB: f32 = 12.0;

pub const MAX_CHANNELS: usize = 8;
const OVERSAMPLE_TAPS: usize = 12;
const OVERSAMPLE_PHASES: usize = 4;
const MAX_LOOKAHEAD_FRAMES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    pub normalization_enabled: bool,
    pub target_lufs: f32,
    pub prevent_clipping: bool,
    pub max_gain_db: f32,
    pub ceiling_dbtp: f32,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            normalization_enabled: true,
            target_lufs: DEFAULT_TARGET_LUFS,
            prevent_clipping: true,
            max_gain_db: DEFAULT_MAX_GAIN_DB,
            ceiling_dbtp: DEFAULT_TRUE_PEAK_CEILING_DBTP,
        }
    }
}

impl AudioSettings {
    pub fn sanitized(mut self) -> Self {
        if !self.target_lufs.is_finite() {
            self.target_lufs = DEFAULT_TARGET_LUFS;
        }
        self.target_lufs = self.target_lufs.clamp(-30.0, -5.0);

        if !self.max_gain_db.is_finite() {
            self.max_gain_db = DEFAULT_MAX_GAIN_DB;
        }
        self.max_gain_db = self.max_gain_db.clamp(0.0, 24.0);

        if !self.ceiling_dbtp.is_finite() {
            self.ceiling_dbtp = DEFAULT_TRUE_PEAK_CEILING_DBTP;
        }
        self.ceiling_dbtp = self.ceiling_dbtp.clamp(-6.0, 0.0);
        self
    }
}

/// Lock-free atomic mirror of [`AudioSettings`] shared with the audio output thread.
pub struct AtomicLoudnessSettings {
    normalization_enabled: AtomicBool,
    target_lufs_bits: AtomicU32,
    prevent_clipping: AtomicBool,
    max_gain_db_bits: AtomicU32,
    ceiling_dbtp_bits: AtomicU32,
}

impl AtomicLoudnessSettings {
    pub fn new(settings: AudioSettings) -> Arc<Self> {
        let s = settings.sanitized();
        Arc::new(Self {
            normalization_enabled: AtomicBool::new(s.normalization_enabled),
            target_lufs_bits: AtomicU32::new(s.target_lufs.to_bits()),
            prevent_clipping: AtomicBool::new(s.prevent_clipping),
            max_gain_db_bits: AtomicU32::new(s.max_gain_db.to_bits()),
            ceiling_dbtp_bits: AtomicU32::new(s.ceiling_dbtp.to_bits()),
        })
    }

    pub fn update(&self, settings: AudioSettings) {
        let s = settings.sanitized();
        self.normalization_enabled
            .store(s.normalization_enabled, Ordering::Release);
        self.target_lufs_bits
            .store(s.target_lufs.to_bits(), Ordering::Release);
        self.prevent_clipping
            .store(s.prevent_clipping, Ordering::Release);
        self.max_gain_db_bits
            .store(s.max_gain_db.to_bits(), Ordering::Release);
        self.ceiling_dbtp_bits
            .store(s.ceiling_dbtp.to_bits(), Ordering::Release);
    }

    #[inline]
    pub fn load(&self) -> AudioSettings {
        AudioSettings {
            normalization_enabled: self.normalization_enabled.load(Ordering::Acquire),
            target_lufs: f32::from_bits(self.target_lufs_bits.load(Ordering::Acquire)),
            prevent_clipping: self.prevent_clipping.load(Ordering::Acquire),
            max_gain_db: f32::from_bits(self.max_gain_db_bits.load(Ordering::Acquire)),
            ceiling_dbtp: f32::from_bits(self.ceiling_dbtp_bits.load(Ordering::Acquire)),
        }
    }
}

#[inline]
pub fn db_to_linear(db: f32) -> f32 {
    10.0f32.powf(db * 0.05)
}

#[inline]
pub fn linear_to_db(linear: f32) -> f64 {
    if linear <= 1e-12 {
        -120.0
    } else {
        20.0 * (linear as f64).log10()
    }
}

/// Compute normalization gain in dB from measured loudness & active duration.
pub fn compute_normalization_gain_db(
    integrated_lufs: f64,
    short_term_lufs: f64,
    active_secs: f64,
    settings: AudioSettings,
) -> f32 {
    if !settings.normalization_enabled {
        return 0.0;
    }
    let s = settings.sanitized();

    // Conservative positive gain cap based on how much active audio we have seen.
    // Prevents quiet/silent intros from causing huge amplification before a drop.
    let progressive_max_pos = if active_secs >= 12.0 {
        s.max_gain_db
    } else if active_secs >= 6.0 {
        let t = ((active_secs - 6.0) / 6.0) as f32;
        6.0 + t * (s.max_gain_db - 6.0).max(0.0)
    } else if active_secs >= 2.0 {
        let t = ((active_secs - 2.0) / 4.0) as f32;
        2.0 + t * 4.0
    } else {
        2.0
    }
    .min(s.max_gain_db);

    let mut gain_db = if !integrated_lufs.is_finite() || integrated_lufs <= -55.0 {
        // Near-silent intro or ungated silence: do not boost.
        0.0
    } else {
        (s.target_lufs - integrated_lufs as f32).clamp(-36.0, progressive_max_pos)
    };

    // Sudden loud section protection: if short-term loudness exceeds target + 3 dB,
    // immediately pull down gain to avoid slamming the limiter.
    if short_term_lufs.is_finite() && short_term_lufs > -55.0 {
        let st_over = short_term_lufs as f32 - s.target_lufs;
        if st_over > 3.0 {
            let st_gain =
                (s.target_lufs - short_term_lufs as f32).clamp(-36.0, progressive_max_pos);
            gain_db = gain_db.min(st_gain);
        }
    }

    gain_db
}

#[derive(Debug, Clone, Copy)]
pub struct LoudnessSnapshot {
    pub integrated_lufs: f64,
    pub short_term_lufs: f64,
    pub max_true_peak_dbtp: f64,
    pub analyzed_duration_ms: u64,
    pub active_secs: f64,
    pub is_complete: bool,
}

/// Streaming ITU-R BS.1770 / EBU R128 analyzer (decoder/prefetch thread only).
pub struct LoudnessAnalyzer {
    ebur: EbuR128,
    sample_rate: u32,
    channels: u16,
    total_frames: u64,
    active_frames: u64,
    frames_since_eval: u64,
    eval_interval_frames: u64,
    max_true_peak_linear: f64,
    last_gain_db: f32,
    had_seek: bool,
    is_complete: bool,
}

impl LoudnessAnalyzer {
    pub fn new(sample_rate: u32, channels: u16) -> Option<Self> {
        let ch = channels.max(1) as u32;
        let sr = sample_rate.max(8000);
        let ebur = EbuR128::new(ch, sr, Mode::I | Mode::S | Mode::TRUE_PEAK).ok()?;
        Some(Self {
            ebur,
            sample_rate: sr,
            channels: channels.max(1),
            total_frames: 0,
            active_frames: 0,
            frames_since_eval: 0,
            // Re-evaluate roughly every 500 ms initially, 1000 ms later.
            eval_interval_frames: (sr / 2) as u64,
            max_true_peak_linear: 0.0,
            last_gain_db: 0.0,
            had_seek: false,
            is_complete: false,
        })
    }

    pub fn mark_seek(&mut self) {
        self.had_seek = true;
    }

    pub fn can_mark_complete(&self) -> bool {
        !self.had_seek && self.total_frames > 0
    }

    pub fn mark_complete(&mut self) {
        if self.can_mark_complete() {
            self.is_complete = true;
        }
    }

    pub fn is_complete(&self) -> bool {
        self.is_complete
    }

    pub fn analyzed_duration_ms(&self) -> u64 {
        (self.total_frames as u128 * 1000 / self.sample_rate as u128) as u64
    }

    pub fn active_secs(&self) -> f64 {
        self.active_frames as f64 / self.sample_rate as f64
    }

    /// Feed interleaved `f32` PCM samples.
    pub fn push_interleaved(&mut self, samples: &[f32]) {
        let ch = self.channels as usize;
        if ch == 0 || samples.len() < ch {
            return;
        }
        let usable = samples.len() - (samples.len() % ch);
        let slice = &samples[..usable];
        let _ = self.ebur.add_frames_f32(slice);
        let frames = (usable / ch) as u64;
        self.total_frames += frames;
        self.frames_since_eval += frames;

        // Track active (non-silent) frames using a -50 dBFS peak/RMS gate
        // so silent intros don't inflate confidence.
        let mut sum_sq = 0.0f64;
        for &s in slice {
            let v = s as f64;
            sum_sq += v * v;
        }
        let rms = (sum_sq / slice.len() as f64).sqrt();
        if rms > 0.00316 {
            // > -50 dBFS
            self.active_frames += frames;
        }

        for c in 0..self.channels as u32 {
            if let Ok(tp) = self.ebur.true_peak(c) {
                if tp > self.max_true_peak_linear {
                    self.max_true_peak_linear = tp;
                }
            }
        }
    }

    pub fn snapshot(&self) -> LoudnessSnapshot {
        let integrated_lufs = self.ebur.loudness_global().unwrap_or(f64::NEG_INFINITY);
        let short_term_lufs = self.ebur.loudness_shortterm().unwrap_or(f64::NEG_INFINITY);
        let max_true_peak_dbtp = if self.max_true_peak_linear > 1e-12 {
            20.0 * self.max_true_peak_linear.log10()
        } else {
            -120.0
        };
        LoudnessSnapshot {
            integrated_lufs,
            short_term_lufs,
            max_true_peak_dbtp,
            analyzed_duration_ms: self.analyzed_duration_ms(),
            active_secs: self.active_secs(),
            is_complete: self.is_complete,
        }
    }

    /// Returns `Some(new_gain_db)` when the progressive estimate should be updated.
    pub fn maybe_update_gain(&mut self, settings: AudioSettings, force: bool) -> Option<f32> {
        if !force && self.frames_since_eval < self.eval_interval_frames {
            return None;
        }
        self.frames_since_eval = 0;
        if self.active_secs() >= 10.0 {
            self.eval_interval_frames = self.sample_rate as u64;
        }

        let snap = self.snapshot();
        let next_db = compute_normalization_gain_db(
            snap.integrated_lufs,
            snap.short_term_lufs,
            snap.active_secs,
            settings,
        );

        let diff = next_db - self.last_gain_db;
        // Deadband of 0.5 dB for upward/minor adjustments; allow quicker downward
        // adjustments (>= 0.35 dB) if a loud section arrives.
        if force || diff <= -0.35 || diff.abs() >= 0.5 {
            self.last_gain_db = next_db;
            Some(next_db)
        } else {
            None
        }
    }
}

/// 4x-oversampled, stereo-linked lookahead true-peak limiter.
///
/// Uses a 4-phase, 12-tap-per-phase Kaiser-windowed sinc interpolation filter
/// for ITU-R BS.1770 style inter-sample peak detection, a 5 ms pre-allocated
/// circular lookahead delay line, an O(1) amortized monotonic min-gain deque,
/// and smooth exponential attack/release envelopes.
///
/// Bit-transparent (`gain == 1.0`) whenever all true peaks in the lookahead
/// window are at or below the ceiling.
pub struct TruePeakLimiter {
    channels: usize,
    lookahead_frames: usize,
    delay_buf: Vec<f32>,
    req_gain_ring: Vec<f32>,
    write_idx: usize,
    frame_idx: u64,
    // Fixed-capacity monotonic increasing deque of (frame_idx, required_gain)
    deque: [(u64, f32); MAX_LOOKAHEAD_FRAMES + 2],
    deque_head: usize,
    deque_len: usize,
    // Per-channel FIR history for 4x oversampling
    fir_hist: [[f32; OVERSAMPLE_TAPS]; MAX_CHANNELS],
    fir_pos: usize,
    polyphase: [[f32; OVERSAMPLE_TAPS]; OVERSAMPLE_PHASES],
    // Envelope state
    smoothed_gain: f32,
    attack_coeff: f32,
    release_coeff: f32,
}

impl TruePeakLimiter {
    pub fn new(sample_rate: u32, channels: u16) -> Self {
        let sr = sample_rate.max(8000) as f32;
        let ch = (channels as usize).clamp(1, MAX_CHANNELS);
        let lookahead_frames = ((sr * 0.005).round() as usize).clamp(16, MAX_LOOKAHEAD_FRAMES);

        // Attack reaches within 0.05 dB of target before peak exits delay line.
        let attack_tau = (lookahead_frames as f32 / 5.0).max(1.0);
        let attack_coeff = (-1.0 / attack_tau).exp();
        // Smooth 80 ms release avoids audible pumping.
        let release_coeff = (-1.0 / (sr * 0.080)).exp();

        Self {
            channels: ch,
            lookahead_frames,
            delay_buf: vec![0.0; lookahead_frames * ch],
            req_gain_ring: vec![1.0; lookahead_frames],
            write_idx: 0,
            frame_idx: 0,
            deque: [(0, 1.0); MAX_LOOKAHEAD_FRAMES + 2],
            deque_head: 0,
            deque_len: 0,
            fir_hist: [[0.0; OVERSAMPLE_TAPS]; MAX_CHANNELS],
            fir_pos: 0,
            polyphase: build_4x_polyphase_coeffs(),
            smoothed_gain: 1.0,
            attack_coeff,
            release_coeff,
        }
    }

    pub fn reset(&mut self) {
        self.delay_buf.fill(0.0);
        self.req_gain_ring.fill(1.0);
        self.write_idx = 0;
        self.frame_idx = 0;
        self.deque_head = 0;
        self.deque_len = 0;
        for hist in &mut self.fir_hist {
            hist.fill(0.0);
        }
        self.fir_pos = 0;
        self.smoothed_gain = 1.0;
    }

    #[inline]
    pub fn lookahead_frames(&self) -> usize {
        self.lookahead_frames
    }

    #[inline]
    fn push_deque(&mut self, idx: u64, gain: f32) {
        let cap = self.deque.len();
        while self.deque_len > 0 {
            let back_pos = (self.deque_head + self.deque_len - 1) % cap;
            if self.deque[back_pos].1 >= gain {
                self.deque_len -= 1;
            } else {
                break;
            }
        }
        let ins_pos = (self.deque_head + self.deque_len) % cap;
        self.deque[ins_pos] = (idx, gain);
        self.deque_len += 1;
    }

    #[inline]
    fn min_deque(&mut self, min_valid_idx: u64) -> f32 {
        let cap = self.deque.len();
        while self.deque_len > 0 && self.deque[self.deque_head].0 < min_valid_idx {
            self.deque_head = (self.deque_head + 1) % cap;
            self.deque_len -= 1;
        }
        if self.deque_len > 0 {
            self.deque[self.deque_head].1
        } else {
            1.0
        }
    }

    /// Estimate 4x-oversampled true peak for one channel given its new input sample.
    #[inline]
    fn channel_true_peak(&mut self, ch_idx: usize, sample: f32) -> f32 {
        let hist = &mut self.fir_hist[ch_idx];
        hist[self.fir_pos] = sample;

        let mut max_peak = sample.abs();
        for phase in 0..OVERSAMPLE_PHASES {
            let coeffs = &self.polyphase[phase];
            let mut acc = 0.0f32;
            let mut p = self.fir_pos;
            for &c in coeffs {
                acc += hist[p] * c;
                p = if p == 0 { OVERSAMPLE_TAPS - 1 } else { p - 1 };
            }
            let a = acc.abs();
            if a > max_peak {
                max_peak = a;
            }
        }
        max_peak
    }

    /// Process one interleaved frame in-place. Zero allocations.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32], ceiling_linear: f32, enabled: bool) {
        let ch = self.channels.min(frame.len());
        if ch == 0 {
            return;
        }

        // Compute stereo-linked 4x oversampled true peak of the incoming frame.
        let mut linked_peak = 0.0f32;
        for (c, &s) in frame.iter().take(ch).enumerate() {
            let tp = self.channel_true_peak(c, s);
            if tp > linked_peak {
                linked_peak = tp;
            }
        }
        self.fir_pos = (self.fir_pos + 1) % OVERSAMPLE_TAPS;

        let req_gain = if enabled && linked_peak > ceiling_linear && ceiling_linear > 1e-6 {
            (ceiling_linear / linked_peak).clamp(0.0, 1.0)
        } else {
            1.0
        };

        let cur_idx = self.frame_idx;
        self.push_deque(cur_idx, req_gain);
        let min_valid_idx = cur_idx.saturating_sub(self.lookahead_frames as u64);
        let window_min_gain = self.min_deque(min_valid_idx);

        // Read delayed frame & its exact required gain from the circular buffer.
        let base = self.write_idx * self.channels;
        let out_req_gain = self.req_gain_ring[self.write_idx];

        if !enabled {
            self.smoothed_gain = 1.0;
            for (c, out_s) in frame.iter_mut().take(ch).enumerate() {
                std::mem::swap(&mut self.delay_buf[base + c], out_s);
            }
        } else {
            if window_min_gain < self.smoothed_gain {
                self.smoothed_gain =
                    window_min_gain + self.attack_coeff * (self.smoothed_gain - window_min_gain);
            } else {
                self.smoothed_gain =
                    window_min_gain + self.release_coeff * (self.smoothed_gain - window_min_gain);
            }
            // Safety clamp against the exact delayed frame's required gain
            // so overshoot is strictly <= 0 dB even for instantaneous impulses.
            let applied_gain = self.smoothed_gain.min(out_req_gain);
            for (c, out_s) in frame.iter_mut().take(ch).enumerate() {
                let delayed = self.delay_buf[base + c];
                self.delay_buf[base + c] = *out_s;
                *out_s = delayed * applied_gain;
            }
        }

        self.req_gain_ring[self.write_idx] = req_gain;
        self.write_idx = (self.write_idx + 1) % self.lookahead_frames;
        self.frame_idx += 1;
    }
}

/// Combined real-time DSP processor: smooth normalization gain + true-peak limiter.
pub struct AudioDspProcessor {
    channels: usize,
    current_gain: f32,
    gain_slew_coeff: f32,
    limiter: TruePeakLimiter,
    frame_buf: [f32; MAX_CHANNELS],
}

impl AudioDspProcessor {
    pub fn new(sample_rate: u32, channels: u16, initial_gain_db: f32) -> Self {
        let sr = sample_rate.max(8000) as f32;
        // ~180 ms smooth gain transition prevents clicks and abrupt jumps.
        let gain_slew_coeff = (-1.0 / (sr * 0.180)).exp();
        Self {
            channels: (channels as usize).clamp(1, MAX_CHANNELS),
            current_gain: db_to_linear(initial_gain_db),
            gain_slew_coeff,
            limiter: TruePeakLimiter::new(sample_rate, channels),
            frame_buf: [0.0; MAX_CHANNELS],
        }
    }

    pub fn reset(&mut self, initial_gain_db: f32) {
        self.current_gain = db_to_linear(initial_gain_db);
        self.limiter.reset();
    }

    pub fn set_immediate_gain_db(&mut self, gain_db: f32) {
        self.current_gain = db_to_linear(gain_db);
    }

    #[inline]
    pub fn lookahead_frames(&self) -> usize {
        self.limiter.lookahead_frames()
    }

    /// Process interleaved PCM samples in-place. Zero heap allocations.
    pub fn process_interleaved(
        &mut self,
        samples: &mut [f32],
        target_gain_db: f32,
        ceiling_dbtp: f32,
        prevent_clipping: bool,
    ) {
        let ch = self.channels;
        if ch == 0 {
            return;
        }
        let target_gain = db_to_linear(target_gain_db);
        let ceiling_linear = db_to_linear(ceiling_dbtp);
        let usable = samples.len() - (samples.len() % ch);

        for chunk in samples[..usable].chunks_exact_mut(ch) {
            self.current_gain =
                target_gain + self.gain_slew_coeff * (self.current_gain - target_gain);
            for (c, &s) in chunk.iter().enumerate() {
                self.frame_buf[c] = s * self.current_gain;
            }
            self.limiter
                .process_frame(&mut self.frame_buf[..ch], ceiling_linear, prevent_clipping);
            chunk.copy_from_slice(&self.frame_buf[..ch]);
        }
    }
}

/// Build 4-phase x 12-tap Kaiser-windowed sinc polyphase interpolation filter.
fn build_4x_polyphase_coeffs() -> [[f32; OVERSAMPLE_TAPS]; OVERSAMPLE_PHASES] {
    let mut table = [[0.0f32; OVERSAMPLE_TAPS]; OVERSAMPLE_PHASES];
    let beta = 5.0f64;
    let i0_beta = bessel_i0(beta);
    let half_span = (OVERSAMPLE_TAPS as f64) * 0.5;

    for (phase, row) in table.iter_mut().enumerate() {
        let frac = phase as f64 / OVERSAMPLE_PHASES as f64;
        let mut sum = 0.0f64;
        let mut raw = [0.0f64; OVERSAMPLE_TAPS];
        for (k, val) in raw.iter_mut().enumerate() {
            let t = (k as f64 - (half_span - 0.5)) - frac;
            let x = t / half_span;
            let win = if x.abs() >= 1.0 {
                0.0
            } else {
                bessel_i0(beta * (1.0 - x * x).sqrt()) / i0_beta
            };
            let sinc = if t.abs() < 1e-9 {
                1.0
            } else {
                let pi_t = std::f64::consts::PI * t;
                pi_t.sin() / pi_t
            };
            *val = sinc * win;
            sum += *val;
        }
        let inv = if sum.abs() > 1e-12 { 1.0 / sum } else { 1.0 };
        for (k, &v) in raw.iter().enumerate() {
            row[k] = (v * inv) as f32;
        }
    }
    table
}

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    let half_x_sq = 0.25 * x * x;
    for k in 1..20 {
        term *= half_x_sq / ((k * k) as f64);
        sum += term;
        if term < 1e-12 * sum {
            break;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gen_sine(sr: u32, ch: usize, secs: f32, freq: f32, amp: f32) -> Vec<f32> {
        let frames = (sr as f32 * secs) as usize;
        let mut out = Vec::with_capacity(frames * ch);
        for i in 0..frames {
            let s = (2.0 * std::f32::consts::PI * freq * (i as f32 / sr as f32)).sin() * amp;
            for _ in 0..ch {
                out.push(s);
            }
        }
        out
    }

    #[test]
    fn ebur128_measures_loudness_and_normalizes_quiet_and_loud_tracks() {
        let sr = 48_000;
        let settings = AudioSettings::default(); // -14 LUFS, +12 dB max, -1 dBTP

        // Quiet ambient sine (-28 LUFS approx)
        let quiet = gen_sine(sr, 2, 4.0, 440.0, 0.06);
        let mut a_quiet = LoudnessAnalyzer::new(sr, 2).unwrap();
        a_quiet.push_interleaved(&quiet);
        let snap_q = a_quiet.snapshot();
        assert!(snap_q.integrated_lufs < -22.0);
        let gain_q = compute_normalization_gain_db(
            snap_q.integrated_lufs,
            snap_q.short_term_lufs,
            15.0,
            settings,
        );
        assert!(gain_q > 8.0 && gain_q <= 12.0, "got quiet gain {gain_q}");

        // Loud compressed sine (-6 LUFS approx)
        let loud = gen_sine(sr, 2, 4.0, 440.0, 0.85);
        let mut a_loud = LoudnessAnalyzer::new(sr, 2).unwrap();
        a_loud.push_interleaved(&loud);
        let snap_l = a_loud.snapshot();
        assert!(snap_l.integrated_lufs > -10.0);
        let gain_l = compute_normalization_gain_db(
            snap_l.integrated_lufs,
            snap_l.short_term_lufs,
            15.0,
            settings,
        );
        assert!(gain_l < -4.0, "got loud gain {gain_l}");
    }

    #[test]
    fn silent_intro_does_not_over_amplify_before_drop() {
        let sr = 48_000;
        let settings = AudioSettings::default();
        let mut analyzer = LoudnessAnalyzer::new(sr, 2).unwrap();

        // 2s near-silence (-65 dBFS)
        let silence = gen_sine(sr, 2, 2.0, 100.0, 0.0005);
        analyzer.push_interleaved(&silence);
        let g1 = analyzer.maybe_update_gain(settings, true).unwrap_or(0.0);
        assert!(g1 <= 2.0, "silent intro must not boost > 2 dB, got {g1}");

        // Sudden loud drop (-5 dBFS)
        let drop = gen_sine(sr, 2, 4.0, 100.0, 0.85);
        analyzer.push_interleaved(&drop);
        let g2 = analyzer.maybe_update_gain(settings, true).unwrap();
        assert!(g2 < 0.0, "sudden loud drop must attenuate, got {g2}");
    }

    #[test]
    fn limiter_prevents_true_peak_overshoot_and_preserves_quiet_signal() {
        let sr = 48_000;
        let ceiling_db = -1.0;
        let ceiling_lin = db_to_linear(ceiling_db);

        // 1. Quiet signal below ceiling should pass through unchanged (after lookahead delay)
        let mut quiet = gen_sine(sr, 2, 0.5, 1000.0, 0.25);
        let orig = quiet.clone();
        let mut dsp = AudioDspProcessor::new(sr, 2, 0.0);
        let delay = dsp.lookahead_frames() * 2;
        dsp.process_interleaved(&mut quiet, 0.0, ceiling_db, true);
        let max_err = quiet[delay..]
            .iter()
            .zip(orig[..orig.len() - delay].iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_err < 1e-5,
            "quiet signal was altered: max_err={max_err}"
        );

        // 2. Hot signal (+6 dB above full scale) must be limited <= -1 dBTP
        let mut hot = gen_sine(sr, 2, 0.5, 997.0, 2.0);
        let mut dsp2 = AudioDspProcessor::new(sr, 2, 0.0);
        dsp2.process_interleaved(&mut hot, 0.0, ceiling_db, true);

        let mut ebur = EbuR128::new(2, sr, Mode::TRUE_PEAK).unwrap();
        ebur.add_frames_f32(&hot).unwrap();
        let tp0 = ebur.true_peak(0).unwrap() as f32;
        let tp1 = ebur.true_peak(1).unwrap() as f32;
        let max_tp = tp0.max(tp1);
        assert!(
            max_tp <= ceiling_lin * 1.01,
            "true peak {max_tp} exceeded ceiling {ceiling_lin}"
        );
    }
}
