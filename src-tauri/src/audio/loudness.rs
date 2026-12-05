//! Transparent ReplayGain-style ITU-R BS.1770 / EBU R128 loudness normalization.
//!
//! Design:
//! - Applies a single constant scalar gain (`10^(gain_db / 20)`) identically to
//!   every channel — zero dynamic compression, zero lookahead limiting, zero
//!   per-channel processing, zero spectral/phase alteration.
//! - Prevents clipping purely via true-peak headroom capping:
//!   `applied_gain_db = min(requested_gain_db, ceiling_dbtp - measured_true_peak_dbtp)`.
//! - K-weighting filters (`ebur128`) run strictly in [`LoudnessAnalyzer`] on the
//!   decoder/prefetch threads and never touch audible output PCM.
//! - [`StaticGainProcessor`] runs in [`super::ring_buffer::RingOutputSource`] with
//!   zero heap allocations, zero locks, and zero added latency.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use ebur128::{EbuR128, Mode};
use serde::{Deserialize, Serialize};

pub const LOUDNESS_ALGORITHM_VERSION: u32 = 2;
pub const DEFAULT_TARGET_LUFS: f32 = -14.0;
pub const DEFAULT_NORMALIZATION_STRENGTH: f32 = 0.25;
pub const DEFAULT_TRUE_PEAK_CEILING_DBTP: f32 = -1.0;
pub const DEFAULT_MAX_GAIN_DB: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    pub normalization_enabled: bool,
    pub target_lufs: f32,
    pub normalization_strength: f32,
    pub prevent_clipping: bool,
    pub max_gain_db: f32,
    pub ceiling_dbtp: f32,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            normalization_enabled: true,
            target_lufs: DEFAULT_TARGET_LUFS,
            normalization_strength: DEFAULT_NORMALIZATION_STRENGTH,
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

        if !self.normalization_strength.is_finite() {
            self.normalization_strength = DEFAULT_NORMALIZATION_STRENGTH;
        }
        self.normalization_strength = self.normalization_strength.clamp(0.0, 1.0);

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

/** Lock-free atomic mirror of [`AudioSettings`] shared with the audio output thread. */
pub struct AtomicLoudnessSettings {
    normalization_enabled: AtomicBool,
    target_lufs_bits: AtomicU32,
    normalization_strength_bits: AtomicU32,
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
            normalization_strength_bits: AtomicU32::new(s.normalization_strength.to_bits()),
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
        self.normalization_strength_bits
            .store(s.normalization_strength.to_bits(), Ordering::Release);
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
            normalization_strength: f32::from_bits(
                self.normalization_strength_bits.load(Ordering::Acquire),
            ),
            prevent_clipping: self.prevent_clipping.load(Ordering::Acquire),
            max_gain_db: f32::from_bits(self.max_gain_db_bits.load(Ordering::Acquire)),
            ceiling_dbtp: f32::from_bits(self.ceiling_dbtp_bits.load(Ordering::Acquire)),
        }
    }
}

#[inline]
pub fn db_to_linear(db: f32) -> f32 {
    if db == 0.0 {
        1.0
    } else {
        10.0f32.powf(db * 0.05)
    }
}

#[inline]
pub fn linear_to_db(linear: f32) -> f64 {
    if linear <= 1e-12 {
        -120.0
    } else {
        20.0 * (linear as f64).log10()
    }
}

/// Compute static ReplayGain-style normalization gain in dB.
///
/// - `is_complete`: `true` when full-track loudness & true peak are known (from
///   cache or completed analysis).
/// - For incomplete/unknown tracks (`!is_complete`):
///   - Never amplify when peak headroom is unknown or active audio < 3.0 s.
///   - Allow conservative attenuation once >= 2.0 s of active audio is measured.
///   - Always cap by `safe_gain_db = ceiling_dbtp - max_true_peak_dbtp` when
///     `prevent_clipping` is enabled.
pub fn compute_normalization_gain_db(
    integrated_lufs: f64,
    max_true_peak_dbtp: f64,
    active_secs: f64,
    is_complete: bool,
    settings: AudioSettings,
) -> f32 {
    if !settings.normalization_enabled || settings.normalization_strength <= 0.0 {
        return 0.0;
    }
    let s = settings.sanitized();

    if !integrated_lufs.is_finite() || integrated_lufs <= -55.0 {
        // Silence or near-silent intro: do not boost.
        return 0.0;
    }

    let requested_db = ((s.target_lufs - integrated_lufs as f32) * s.normalization_strength)
        .clamp(-36.0, s.max_gain_db);

    let mut applied_db = if is_complete {
        requested_db
    } else if active_secs >= 2.0 && requested_db < 0.0 {
        // Conservative attenuation when sufficient evidence exists on an unknown track.
        requested_db
    } else {
        // Unknown / partial track: avoid amplification until full-track peak headroom is known.
        0.0
    };

    if s.prevent_clipping && max_true_peak_dbtp.is_finite() && max_true_peak_dbtp > -90.0 {
        let safe_gain_db = s.ceiling_dbtp - max_true_peak_dbtp as f32;
        applied_db = applied_db.min(safe_gain_db);
    }

    applied_db
}

#[derive(Debug, Clone, Copy)]
pub struct LoudnessSnapshot {
    pub integrated_lufs: f64,
    pub max_true_peak_dbtp: f64,
    pub analyzed_duration_ms: u64,
    pub active_secs: f64,
    pub is_complete: bool,
}

/** Streaming ITU-R BS.1770 / EBU R128 analyzer (decoder/prefetch thread only). */
pub struct LoudnessAnalyzer {
    ebur: EbuR128,
    sample_rate: u32,
    channels: u16,
    total_frames: u64,
    active_frames: u64,
    max_true_peak_linear: f64,
    committed_initial_gain: bool,
    last_committed_gain_db: f32,
    had_seek: bool,
    is_complete: bool,
}

impl LoudnessAnalyzer {
    pub fn new(sample_rate: u32, channels: u16) -> Option<Self> {
        let ch = channels.max(1) as u32;
        let sr = sample_rate.max(8000);
        let ebur = EbuR128::new(ch, sr, Mode::I | Mode::TRUE_PEAK).ok()?;
        Some(Self {
            ebur,
            sample_rate: sr,
            channels: channels.max(1),
            total_frames: 0,
            active_frames: 0,
            max_true_peak_linear: 0.0,
            committed_initial_gain: false,
            last_committed_gain_db: 0.0,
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

    /** Feed interleaved `f32` PCM samples. */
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

        // Track active (non-silent) frames (> -50 dBFS RMS) so silent intros
        // are not treated as active program material.
        let mut sum_sq = 0.0f64;
        for &s in slice {
            let v = s as f64;
            sum_sq += v * v;
        }
        let rms = (sum_sq / slice.len() as f64).sqrt();
        if rms > 0.00316 {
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
        let max_true_peak_dbtp = if self.max_true_peak_linear > 1e-12 {
            20.0 * self.max_true_peak_linear.log10()
        } else {
            -120.0
        };
        LoudnessSnapshot {
            integrated_lufs,
            max_true_peak_dbtp,
            analyzed_duration_ms: self.analyzed_duration_ms(),
            active_secs: self.active_secs(),
            is_complete: self.is_complete,
        }
    }

    /// Streaming gain policy for uncached tracks:
    /// - Wait for >= 3.0s of active audio before committing an initial estimate.
    /// - Never chase short-term loudness; only update after the initial commit if
    ///   a new true peak or louder section requires additional downward attenuation
    ///   (>= 1.0 dB lower) to prevent clipping.
    pub fn should_publish_estimate(&mut self, settings: AudioSettings) -> bool {
        let active = self.active_secs();
        if active < 3.0 {
            return false;
        }
        let snap = self.snapshot();
        if !snap.integrated_lufs.is_finite() || snap.integrated_lufs <= -55.0 {
            return false;
        }
        let next_db = compute_normalization_gain_db(
            snap.integrated_lufs,
            snap.max_true_peak_dbtp,
            active,
            self.is_complete,
            settings,
        );
        if !self.committed_initial_gain {
            self.committed_initial_gain = true;
            self.last_committed_gain_db = next_db;
            return true;
        }
        // Only pull down if a louder section or peak requires >= 1.0 dB more attenuation.
        if next_db <= self.last_committed_gain_db - 1.0 {
            self.last_committed_gain_db = next_db;
            return true;
        }
        false
    }
}

/// Transparent static scalar gain processor.
///
/// Applies the exact same `gain_linear` to every channel of every frame.
/// When `current_gain == target_gain`, performs pure `sample * gain_linear`
/// with zero dynamic processing, zero latency, and zero heap allocations.
pub struct StaticGainProcessor {
    channels: usize,
    current_gain: f32,
    slew_coeff: f32,
}

impl StaticGainProcessor {
    pub fn new(sample_rate: u32, channels: u16, initial_gain_db: f32) -> Self {
        let sr = sample_rate.max(8000) as f32;
        // Fast ~45 ms exponential ramp only when settings/gain actually change.
        let slew_coeff = (-1.0 / (sr * 0.045)).exp();
        Self {
            channels: (channels as usize).max(1),
            current_gain: db_to_linear(initial_gain_db),
            slew_coeff,
        }
    }

    pub fn reset(&mut self, initial_gain_db: f32) {
        self.current_gain = db_to_linear(initial_gain_db);
    }

    /** Process interleaved PCM samples in-place. Zero heap allocations, zero latency. */
    pub fn process_interleaved(&mut self, samples: &mut [f32], target_gain_db: f32) {
        let ch = self.channels;
        if ch == 0 {
            return;
        }
        let target_gain = db_to_linear(target_gain_db);
        let usable = samples.len() - (samples.len() % ch);

        if (self.current_gain - target_gain).abs() < 1e-7 {
            self.current_gain = target_gain;
            if (target_gain - 1.0).abs() < 1e-7 {
                return;
            }
            for s in &mut samples[..usable] {
                *s *= target_gain;
            }
            return;
        }

        for chunk in samples[..usable].chunks_exact_mut(ch) {
            self.current_gain = target_gain + self.slew_coeff * (self.current_gain - target_gain);
            if (self.current_gain - target_gain).abs() < 1e-7 {
                self.current_gain = target_gain;
            }
            let g = self.current_gain;
            for s in chunk.iter_mut() {
                *s *= g;
            }
        }
    }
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
    fn static_gain_caps_by_true_peak_headroom_without_compression() {
        /* Full-strength normalization so the assertions below describe the raw
        gain policy rather than the default 0.25 strength. */
        let settings = AudioSettings {
            normalization_strength: 1.0,
            ..AudioSettings::default()
        }; // -14 LUFS, -1 dBTP, +12 dB max

        // Quiet dynamic track: -24 LUFS integrated, -3.0 dBTP peak.
        // Requested = +10 dB, but safe headroom = -1.0 - (-3.0) = +2.0 dB.
        // Must accept +2.0 dB (quieter result) instead of compressing!
        let gain_quiet_dynamic = compute_normalization_gain_db(-24.0, -3.0, 60.0, true, settings);
        assert!(
            (gain_quiet_dynamic - 2.0).abs() < 1e-5,
            "expected +2.0 dB safe gain, got {gain_quiet_dynamic}"
        );

        // Quiet track with ample headroom: -22 LUFS, -14 dBTP peak -> +8.0 dB
        let gain_quiet_headroom = compute_normalization_gain_db(-22.0, -14.0, 60.0, true, settings);
        assert!(
            (gain_quiet_headroom - 8.0).abs() < 1e-5,
            "expected +8.0 dB, got {gain_quiet_headroom}"
        );

        // Loud mastered track: -6 LUFS, -0.2 dBTP -> -8.0 dB
        let gain_loud = compute_normalization_gain_db(-6.0, -0.2, 60.0, true, settings);
        assert!(
            (gain_loud - (-8.0)).abs() < 1e-5,
            "expected -8.0 dB, got {gain_loud}"
        );
    }

    #[test]
    fn unknown_track_does_not_amplify_before_sufficient_evidence() {
        let sr = 48_000;
        let settings = AudioSettings::default();
        let mut analyzer = LoudnessAnalyzer::new(sr, 2).unwrap();

        // 1.5s silent intro: must not amplify or publish
        let silence = gen_sine(sr, 2, 1.5, 100.0, 0.0005);
        analyzer.push_interleaved(&silence);
        assert!(!analyzer.should_publish_estimate(settings));

        // 4.0s loud drop: publishes conservative attenuation
        let drop = gen_sine(sr, 2, 4.0, 440.0, 0.85);
        analyzer.push_interleaved(&drop);
        assert!(analyzer.should_publish_estimate(settings));
        let snap = analyzer.snapshot();
        let g = compute_normalization_gain_db(
            snap.integrated_lufs,
            snap.max_true_peak_dbtp,
            snap.active_secs,
            false,
            settings,
        );
        assert!(g < 0.0, "expected attenuation after loud drop, got {g}");
    }
}
