//! Ultra-lightweight 4-band audio peak & transient detector.
//!
//! Uses a cascaded 1st-order tree crossover (`180 Hz`, `750 Hz`, `3200 Hz`) with
//! a 2-pole low-band polish filter: ~10 float ops per audio frame, zero heap
//! allocations, and >60 dB isolation between bass and highs.

use std::f32::consts::TAU;

const LOW_CUTOFF_HZ: f32 = 180.0;
const MID_CUTOFF_HZ: f32 = 750.0;
const HIGH_MID_CUTOFF_HZ: f32 = 3200.0;

const NOISE_GATE: f32 = 0.006;
const MIN_REF_PEAK: f32 = 0.04;
const FULL_SCALE_RMS: f32 = 0.24;
const TRANSIENT_RATIOS: [f32; 4] = [1.26, 1.24, 1.22, 1.20];
const BAND_GAIN: [f32; 4] = [1.0, 1.15, 1.35, 1.6];
const PEAK_DEBOUNCE_SECS: f32 = 0.045;
const MIN_IOI_SECS: f32 = 0.09;
const MAX_IOI_SECS: f32 = 0.55;
const FAST_DECAY_TAU: f32 = 0.065;
const SLOW_DECAY_TAU: f32 = 0.36;

#[inline]
pub fn pack_peaks(bands: [u8; 4]) -> u32 {
    (bands[0] as u32)
        | ((bands[1] as u32) << 8)
        | ((bands[2] as u32) << 16)
        | ((bands[3] as u32) << 24)
}

#[inline]
pub fn unpack_peaks(packed: u32) -> [u8; 4] {
    [
        (packed & 0xff) as u8,
        ((packed >> 8) & 0xff) as u8,
        ((packed >> 16) & 0xff) as u8,
        ((packed >> 24) & 0xff) as u8,
    ]
}

#[inline]
fn lpf_alpha(cutoff_hz: f32, sample_rate: f32) -> f32 {
    if sample_rate <= 0.0 {
        return 0.5;
    }
    (1.0 - (-TAU * cutoff_hz / sample_rate).exp()).clamp(0.0001, 0.99)
}

pub struct PeakAnalyzer {
    sample_rate: u32,
    a1: f32,
    a2: f32,
    a3: f32,
    lp1: f32,
    lp1_b: f32,
    lp2: f32,
    lp3: f32,
    avg: [f32; 4],
    ref_peak: [f32; 4],
    prev_rms: [f32; 4],
    peak_env: [f32; 4],
    since_peak: [f32; 4],
    ioi: [f32; 4],
    packed: u32,
}

impl PeakAnalyzer {
    pub fn new(sample_rate: u32) -> Self {
        let mut analyzer = Self {
            sample_rate: 0,
            a1: 0.0,
            a2: 0.0,
            a3: 0.0,
            lp1: 0.0,
            lp1_b: 0.0,
            lp2: 0.0,
            lp3: 0.0,
            avg: [0.0; 4],
            ref_peak: [MIN_REF_PEAK; 4],
            prev_rms: [0.0; 4],
            peak_env: [0.0; 4],
            since_peak: [1.0; 4],
            ioi: [0.35; 4],
            packed: 0,
        };
        analyzer.configure(sample_rate);
        analyzer
    }

    pub fn configure(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8000);
        if self.sample_rate == sr {
            return;
        }
        self.sample_rate = sr;
        let sr_f = sr as f32;
        self.a1 = lpf_alpha(LOW_CUTOFF_HZ, sr_f);
        self.a2 = lpf_alpha(MID_CUTOFF_HZ, sr_f);
        self.a3 = lpf_alpha(HIGH_MID_CUTOFF_HZ, sr_f);
    }

    pub fn reset(&mut self) {
        self.lp1 = 0.0;
        self.lp1_b = 0.0;
        self.lp2 = 0.0;
        self.lp3 = 0.0;
        self.avg = [0.0; 4];
        self.ref_peak = [MIN_REF_PEAK; 4];
        self.prev_rms = [0.0; 4];
        self.peak_env = [0.0; 4];
        self.since_peak = [1.0; 4];
        self.ioi = [0.35; 4];
        self.packed = 0;
    }

    #[inline]
    pub fn packed(&self) -> u32 {
        self.packed
    }

    /** Process a batch of interleaved `f32` PCM samples in-place with zero allocations. */
    pub fn process_interleaved(&mut self, samples: &[f32], channels: usize, sample_rate: u32) {
        let ch = channels.max(1);
        let frames = samples.len() / ch;
        if frames == 0 {
            return;
        }
        self.configure(sample_rate);

        let a1 = self.a1;
        let a2 = self.a2;
        let a3 = self.a3;

        let mut lp1 = self.lp1;
        let mut lp1_b = self.lp1_b;
        let mut lp2 = self.lp2;
        let mut lp3 = self.lp3;

        let mut sq = [0.0f32; 4];

        match ch {
            2 => {
                for pair in samples.chunks_exact(2) {
                    let x = (pair[0] + pair[1]) * 0.5;
                    lp1 += a1 * (x - lp1);
                    lp1_b += a1 * (lp1 - lp1_b);
                    let hp1 = x - lp1;
                    lp2 += a2 * (hp1 - lp2);
                    let hp2 = hp1 - lp2;
                    lp3 += a3 * (hp2 - lp3);
                    let hp3 = hp2 - lp3;

                    sq[0] += lp1_b * lp1_b;
                    sq[1] += lp2 * lp2;
                    sq[2] += lp3 * lp3;
                    sq[3] += hp3 * hp3;
                }
            }
            1 => {
                for &x in samples {
                    lp1 += a1 * (x - lp1);
                    lp1_b += a1 * (lp1 - lp1_b);
                    let hp1 = x - lp1;
                    lp2 += a2 * (hp1 - lp2);
                    let hp2 = hp1 - lp2;
                    lp3 += a3 * (hp2 - lp3);
                    let hp3 = hp2 - lp3;

                    sq[0] += lp1_b * lp1_b;
                    sq[1] += lp2 * lp2;
                    sq[2] += lp3 * lp3;
                    sq[3] += hp3 * hp3;
                }
            }
            _ => {
                let inv_ch = 1.0 / ch as f32;
                for frame in samples.chunks_exact(ch) {
                    let mut sum = 0.0f32;
                    for &s in frame {
                        sum += s;
                    }
                    let x = sum * inv_ch;
                    lp1 += a1 * (x - lp1);
                    lp1_b += a1 * (lp1 - lp1_b);
                    let hp1 = x - lp1;
                    lp2 += a2 * (hp1 - lp2);
                    let hp2 = hp1 - lp2;
                    lp3 += a3 * (hp2 - lp3);
                    let hp3 = hp2 - lp3;

                    sq[0] += lp1_b * lp1_b;
                    sq[1] += lp2 * lp2;
                    sq[2] += lp3 * lp3;
                    sq[3] += hp3 * hp3;
                }
            }
        }

        self.lp1 = lp1;
        self.lp1_b = lp1_b;
        self.lp2 = lp2;
        self.lp3 = lp3;

        let inv_frames = 1.0 / frames as f32;
        let dt = frames as f32 / self.sample_rate as f32;
        let avg_alpha = 1.0 - (-dt / 0.9).exp();
        let ref_attack = 1.0 - (-dt / 0.05).exp();
        let ref_decay = 1.0 - (-dt / 2.4).exp();

        let mut rms_bands = [0.0f32; 4];
        let mut global_ref = MIN_REF_PEAK;

        for i in 0..4 {
            let rms = (sq[i] * inv_frames).sqrt() * BAND_GAIN[i];
            rms_bands[i] = rms;
            self.since_peak[i] = (self.since_peak[i] + dt).min(2.0);

            // Fast decay when peaks arrive close together; slow decay when separated
            let eff_ioi = self.ioi[i].max((self.since_peak[i] * 0.85).min(MAX_IOI_SECS));
            let density_t =
                ((eff_ioi - MIN_IOI_SECS) / (MAX_IOI_SECS - MIN_IOI_SECS)).clamp(0.0, 1.0);
            let decay_tau = FAST_DECAY_TAU + density_t * (SLOW_DECAY_TAU - FAST_DECAY_TAU);
            self.peak_env[i] *= (-dt / decay_tau).exp();

            if rms <= NOISE_GATE {
                self.avg[i] *= 1.0 - avg_alpha;
                self.ref_peak[i] = (self.ref_peak[i]
                    + (MIN_REF_PEAK - self.ref_peak[i]) * ref_decay)
                    .max(MIN_REF_PEAK);
            } else {
                if self.avg[i] == 0.0 {
                    self.avg[i] = rms;
                } else {
                    self.avg[i] += (rms - self.avg[i]) * avg_alpha;
                }

                if rms > self.ref_peak[i] {
                    self.ref_peak[i] += (rms - self.ref_peak[i]) * ref_attack;
                } else {
                    self.ref_peak[i] = (self.ref_peak[i]
                        + (rms.max(MIN_REF_PEAK) - self.ref_peak[i]) * ref_decay)
                        .max(MIN_REF_PEAK);
                }

                let gate = self.avg[i] * TRANSIENT_RATIOS[i];
                if rms > gate && rms > self.prev_rms[i] * 1.03 {
                    if self.since_peak[i] >= PEAK_DEBOUNCE_SECS {
                        let interval = self.since_peak[i].clamp(MIN_IOI_SECS, MAX_IOI_SECS);
                        let blend = if interval < self.ioi[i] { 0.55 } else { 0.35 };
                        self.ioi[i] += (interval - self.ioi[i]) * blend;
                        self.since_peak[i] = 0.0;
                    }
                    let overshoot = ((rms / gate.max(1e-5)) - 1.0).clamp(0.0, 1.4);
                    let impulse = (0.52 + overshoot * 0.65).clamp(0.0, 1.0);
                    if impulse > self.peak_env[i] {
                        self.peak_env[i] = impulse;
                    }
                }
            }

            self.prev_rms[i] = rms;
            if self.ref_peak[i] > global_ref {
                global_ref = self.ref_peak[i];
            }
        }

        let mut bands = [0u8; 4];
        for i in 0..4 {
            let rms = rms_bands[i];
            let eff_ref = (self.ref_peak[i] * 0.65 + global_ref * 0.35).max(MIN_REF_PEAK);
            let norm = if rms > NOISE_GATE {
                ((rms - NOISE_GATE) / eff_ref).clamp(0.0, 1.0)
            } else {
                0.0
            };
            // Scale flash strength by actual track RMS loudness so quiet parts stay subtle and drops hit hard
            let loudness_ref = self.ref_peak[i].max(rms);
            let abs_loudness = ((loudness_ref - NOISE_GATE) / FULL_SCALE_RMS)
                .clamp(0.0, 1.0)
                .powf(0.75);
            let loudness_scale = 0.25 + 0.75 * abs_loudness;
            let level = ((self.peak_env[i] * 0.82 + norm * 0.28) * loudness_scale).clamp(0.0, 1.0);
            bands[i] = (level * 255.0).round() as u8;
        }

        self.packed = pack_peaks(bands);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_wave(freq_hz: f32, sample_rate: u32, frames: usize, amp: f32) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = ((TAU * freq_hz * i as f32) / sample_rate as f32).sin() * amp;
            out.push(s);
            out.push(s);
        }
        out
    }

    #[test]
    fn separates_bass_and_highs() {
        let sr = 44_100;
        let mut bass_analyzer = PeakAnalyzer::new(sr);
        let bass = sine_wave(70.0, sr, 4096, 0.7);
        for chunk in bass.chunks(512) {
            bass_analyzer.process_interleaved(chunk, 2, sr);
        }
        let bass_bands = unpack_peaks(bass_analyzer.packed());
        assert!(
            bass_bands[0] > bass_bands[3].saturating_mul(2),
            "expected bass > highs for 70 Hz tone, got {:?}",
            bass_bands
        );

        let mut high_analyzer = PeakAnalyzer::new(sr);
        let highs = sine_wave(6000.0, sr, 4096, 0.7);
        for chunk in highs.chunks(512) {
            high_analyzer.process_interleaved(chunk, 2, sr);
        }
        let high_bands = unpack_peaks(high_analyzer.packed());
        assert!(
            high_bands[3] > high_bands[0].saturating_mul(2),
            "expected highs > bass for 6000 Hz tone, got {:?}",
            high_bands
        );
    }

    #[test]
    fn silence_decays_to_zero() {
        let sr = 44_100;
        let mut analyzer = PeakAnalyzer::new(sr);
        let tone = sine_wave(120.0, sr, 2048, 0.8);
        for chunk in tone.chunks(512) {
            analyzer.process_interleaved(chunk, 2, sr);
        }
        assert!(unpack_peaks(analyzer.packed())[0] > 0);

        let silence = vec![0.0f32; 512];
        for _ in 0..200 {
            analyzer.process_interleaved(&silence, 2, sr);
        }
        assert_eq!(unpack_peaks(analyzer.packed()), [0, 0, 0, 0]);
    }

    #[test]
    fn rapid_peaks_decay_faster_than_separated_peaks() {
        let sr = 44_100;
        let pulse = sine_wave(90.0, sr, 512, 0.85);
        let gap_silence = vec![0.0f32; 512];

        // Separated hits (~600ms apart)
        let mut sparse = PeakAnalyzer::new(sr);
        for _ in 0..3 {
            sparse.process_interleaved(&pulse, 2, sr);
            for _ in 0..100 {
                sparse.process_interleaved(&gap_silence, 2, sr);
            }
        }
        sparse.process_interleaved(&pulse, 2, sr);
        for _ in 0..18 {
            sparse.process_interleaved(&gap_silence, 2, sr);
        }
        let sparse_after = unpack_peaks(sparse.packed())[0];

        // Rapid hits (~80ms apart)
        let mut dense = PeakAnalyzer::new(sr);
        for _ in 0..8 {
            dense.process_interleaved(&pulse, 2, sr);
            for _ in 0..12 {
                dense.process_interleaved(&gap_silence, 2, sr);
            }
        }
        dense.process_interleaved(&pulse, 2, sr);
        for _ in 0..18 {
            dense.process_interleaved(&gap_silence, 2, sr);
        }
        let dense_after = unpack_peaks(dense.packed())[0];

        assert!(
            sparse_after > dense_after,
            "expected separated peaks to decay slower ({}) than rapid close peaks ({})",
            sparse_after,
            dense_after
        );
    }

    #[test]
    fn loud_drops_produce_stronger_flashes_than_quiet_passages() {
        let sr = 44_100;
        let mut quiet = PeakAnalyzer::new(sr);
        let quiet_wave = sine_wave(85.0, sr, 4096, 0.05);
        for chunk in quiet_wave.chunks(512) {
            quiet.process_interleaved(chunk, 2, sr);
        }
        let quiet_level = unpack_peaks(quiet.packed())[0];

        let mut loud = PeakAnalyzer::new(sr);
        let loud_wave = sine_wave(85.0, sr, 4096, 0.65);
        for chunk in loud_wave.chunks(512) {
            loud.process_interleaved(chunk, 2, sr);
        }
        let loud_level = unpack_peaks(loud.packed())[0];

        assert!(
            loud_level > quiet_level.saturating_add(40),
            "expected loud drop ({}) to exceed quiet passage ({})",
            loud_level,
            quiet_level
        );
    }
}
