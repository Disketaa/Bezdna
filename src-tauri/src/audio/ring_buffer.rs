//! Bounded PCM ring buffer decoupling decoding from Rodio's audio output callback.
//!
//! The decoder thread pushes decoded interleaved `f32` samples (blocking on a
//! condvar only when full). The Rodio output `Source` pops samples in batches
//! without ever performing network I/O or waiting on slow locks: if the ring
//! runs dry before EOF, it yields silence and increments an underrun counter.

use std::collections::VecDeque;
use std::num::{NonZeroU16, NonZeroU32};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

use rodio::source::SeekError;
use rodio::Source;

use super::loudness::{
    compute_normalization_gain_db, AtomicLoudnessSettings, AudioSettings, StaticGainProcessor,
};
use super::peaks::PeakAnalyzer;

/// Batch size popped from the ring under one mutex lock (~5.8 ms at 44.1 kHz stereo).
const OUTPUT_BATCH: usize = 512;
const MAX_TAPE_CHANNELS: usize = 8;
const TAPE_STOP_SECS: f32 = 0.21;
const TAPE_START_SECS: f32 = 0.09;

pub const TAPE_NORMAL: u8 = 0;
pub const TAPE_STOPPING: u8 = 1;
pub const TAPE_PAUSED: u8 = 2;
pub const TAPE_STARTING: u8 = 3;

struct RingState {
    buf: VecDeque<f32>,
    capacity: usize,
    eof: bool,
    closed: bool,
}

struct CaptureState {
    rolling: Vec<f32>,
    active: bool,
    recorded: Vec<f32>,
    requested: bool,
}

pub struct PcmRing {
    state: Mutex<RingState>,
    space_cv: Condvar,
    data_cv: Condvar,
    channels: NonZeroU16,
    sample_rate: NonZeroU32,
    total_duration: Option<Duration>,
    played_samples: AtomicU64,
    underruns: AtomicU64,
    buffering: AtomicBool,
    generation: AtomicU64,
    peaks: AtomicU32,
    tape_mode: AtomicU8,
    fade_out_ms: AtomicU32,
    seek_fade_in_ms: AtomicU32,
    underrun_started_ms: AtomicU64,
    prebuffer_ms: AtomicU32,
    prebuffer_since_ms: AtomicU64,
    seek_fill_ms: AtomicU32,
    capture: Mutex<CaptureState>,
    loudness_settings: Arc<AtomicLoudnessSettings>,
    measured_lufs_bits: AtomicU32,
    max_true_peak_dbtp_bits: AtomicU32,
    active_secs_bits: AtomicU32,
    is_complete: AtomicBool,
}

impl PcmRing {
    pub fn new(
        capacity_samples: usize,
        channels: NonZeroU16,
        sample_rate: NonZeroU32,
        total_duration: Option<Duration>,
    ) -> Arc<Self> {
        Self::new_with_loudness(
            capacity_samples,
            channels,
            sample_rate,
            total_duration,
            AtomicLoudnessSettings::new(AudioSettings::default()),
        )
    }

    pub fn new_with_loudness(
        capacity_samples: usize,
        channels: NonZeroU16,
        sample_rate: NonZeroU32,
        total_duration: Option<Duration>,
        loudness_settings: Arc<AtomicLoudnessSettings>,
    ) -> Arc<Self> {
        let cap = capacity_samples.max(OUTPUT_BATCH * 4);
        Arc::new(Self {
            state: Mutex::new(RingState {
                buf: VecDeque::with_capacity(cap),
                capacity: cap,
                eof: false,
                closed: false,
            }),
            space_cv: Condvar::new(),
            data_cv: Condvar::new(),
            channels,
            sample_rate,
            total_duration,
            played_samples: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            buffering: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            peaks: AtomicU32::new(0),
            tape_mode: AtomicU8::new(TAPE_NORMAL),
            fade_out_ms: AtomicU32::new(0),
            seek_fade_in_ms: AtomicU32::new(0),
            underrun_started_ms: AtomicU64::new(0),
            prebuffer_ms: AtomicU32::new(0),
            prebuffer_since_ms: AtomicU64::new(0),
            seek_fill_ms: AtomicU32::new(0),
            capture: Mutex::new(CaptureState {
                rolling: Vec::new(),
                active: false,
                recorded: Vec::new(),
                requested: false,
            }),
            loudness_settings,
            measured_lufs_bits: AtomicU32::new(f32::NAN.to_bits()),
            max_true_peak_dbtp_bits: AtomicU32::new(f32::NAN.to_bits()),
            active_secs_bits: AtomicU32::new(0.0f32.to_bits()),
            is_complete: AtomicBool::new(false),
        })
    }

    #[inline]
    pub fn set_loudness_estimate(
        &self,
        integrated_lufs: f32,
        max_true_peak_dbtp: f32,
        active_secs: f32,
        is_complete: bool,
    ) {
        self.measured_lufs_bits
            .store(integrated_lufs.to_bits(), Ordering::Release);
        self.max_true_peak_dbtp_bits
            .store(max_true_peak_dbtp.to_bits(), Ordering::Release);
        self.active_secs_bits
            .store(active_secs.to_bits(), Ordering::Release);
        self.is_complete.store(is_complete, Ordering::Release);
    }

    #[inline]
    pub fn current_target_gain_and_settings(&self) -> (f32, AudioSettings) {
        let settings = self.loudness_settings.load();
        let integrated = f32::from_bits(self.measured_lufs_bits.load(Ordering::Acquire)) as f64;
        let max_tp = f32::from_bits(self.max_true_peak_dbtp_bits.load(Ordering::Acquire)) as f64;
        let active_secs = f32::from_bits(self.active_secs_bits.load(Ordering::Acquire)) as f64;
        let complete = self.is_complete.load(Ordering::Acquire);
        let gain_db =
            compute_normalization_gain_db(integrated, max_tp, active_secs, complete, settings);
        (gain_db, settings)
    }

    /// Push interleaved samples from the decoder thread, blocking while full unless closed.
    /// Returns `false` when the ring has been closed/cancelled.
    pub fn push(&self, samples: &[f32]) -> bool {
        let mut offset = 0;
        let mut guard = self.state.lock().expect("pcm ring lock");
        while offset < samples.len() {
            if guard.closed {
                return false;
            }
            let avail = guard.capacity.saturating_sub(guard.buf.len());
            if avail == 0 {
                guard = self.space_cv.wait(guard).expect("pcm ring lock");
                continue;
            }
            let take = avail.min(samples.len() - offset);
            guard.buf.extend(&samples[offset..offset + take]);
            offset += take;
            self.data_cv.notify_all();
        }
        true
    }

    /// Wait until at least `target_samples` are buffered, EOF is reached, or closed.
    pub fn wait_for_startup(&self, target_samples: usize) {
        let mut guard = self.state.lock().expect("pcm ring lock");
        while !guard.closed && !guard.eof && guard.buf.len() < target_samples {
            guard = self.data_cv.wait(guard).expect("pcm ring lock");
        }
    }

    /// Request a snapshot: the next 5 s of output plus the previous 5 s are
    /// written to a WAV file in `bench/results` (or `MUSICSTREAMER_DIAG_SNAPSHOT_DIR`).
    pub fn request_snapshot(&self) {
        if let Ok(mut capture) = self.capture.lock() {
            capture.requested = true;
        }
    }

    fn capture_push(&self, samples: &[f32]) {
        let mut capture = match self.capture.lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };
        if capture.requested {
            capture.requested = false;
            // Write the previous ~5 s immediately so a snapshot is produced even
            // if playback stops right after the button press.
            let data = std::mem::take(&mut capture.rolling);
            capture.active = false;
            let rate = self.sample_rate.get();
            let channels = self.channels.get();
            drop(capture);
            if !data.is_empty() {
                std::thread::spawn(move || write_snapshot(&data, rate, channels));
            }
            return;
        }
        if capture.active {
            capture.recorded.extend_from_slice(samples);
            let need = self.sample_rate.get() as usize * self.channels.get() as usize * 5;
            if capture.recorded.len() >= need {
                let data = std::mem::take(&mut capture.recorded);
                capture.active = false;
                let rate = self.sample_rate.get();
                let channels = self.channels.get();
                drop(capture);
                std::thread::spawn(move || write_snapshot(&data, rate, channels));
            }
        } else {
            capture.rolling.extend_from_slice(samples);
            let cap = self.sample_rate.get() as usize * self.channels.get() as usize * 5;
            if capture.rolling.len() > cap {
                let excess = capture.rolling.len() - cap;
                capture.rolling.drain(0..excess);
            }
        }
    }

    /// Flush buffered samples (used on seek) and set the new playback sample cursor.
    pub fn flush(&self, new_sample_pos: u64) {
        self.flush_with_fade(new_sample_pos, 0);
        // A plain flush is a track start, not a seek: do not gate output.
        self.prebuffer_ms.store(0, Ordering::Release);
    }

    /// Flush buffered samples and request a short fade-in on the output source so a
    /// seek does not start with a hard step.
    pub fn flush_with_fade(&self, new_sample_pos: u64, fade_in_ms: u32) {
        let mut guard = self.state.lock().expect("pcm ring lock");
        guard.buf.clear();
        guard.eof = false;
        self.generation.fetch_add(1, Ordering::Release);
        self.played_samples.store(new_sample_pos, Ordering::Release);
        self.buffering.store(false, Ordering::Release);
        self.peaks.store(0, Ordering::Release);
        self.tape_mode.store(TAPE_NORMAL, Ordering::Release);
        self.fade_out_ms.store(0, Ordering::Release);
        self.seek_fade_in_ms.store(fade_in_ms, Ordering::Release);
        self.prebuffer_ms
            .store(self.seek_fill_ms.load(Ordering::Acquire), Ordering::Release);
        self.prebuffer_since_ms.store(now_ms(), Ordering::Release);
        self.space_cv.notify_all();
    }

    /// Configure how much audio the output waits for after a seek.
    pub fn set_seek_fill_ms(&self, ms: u32) {
        self.seek_fill_ms.store(ms, Ordering::Release);
    }

    pub fn set_eof(&self) {
        let mut guard = self.state.lock().expect("pcm ring lock");
        guard.eof = true;
        self.data_cv.notify_all();
    }

    pub fn close(&self) {
        let mut guard = self.state.lock().expect("pcm ring lock");
        guard.closed = true;
        guard.eof = true;
        self.space_cv.notify_all();
        self.data_cv.notify_all();
    }

    pub fn played_ms(&self) -> u64 {
        let samples = self.played_samples.load(Ordering::Acquire) as u128;
        let denom = self.sample_rate.get() as u128 * self.channels.get() as u128;
        if denom == 0 {
            return 0;
        }
        (samples * 1000 / denom) as u64
    }

    pub fn set_played_ms(&self, ms: u64) {
        let samples = (ms as u128 * self.sample_rate.get() as u128 * self.channels.get() as u128
            / 1000) as u64;
        self.played_samples.store(samples, Ordering::Release);
    }

    pub fn underruns(&self) -> u64 {
        self.underruns.load(Ordering::Relaxed)
    }

    pub fn buffered_samples(&self) -> usize {
        self.state.lock().expect("pcm ring lock").buf.len()
    }

    pub(super) fn diagnostic_buffer(&self) -> Option<(usize, usize)> {
        self.state
            .try_lock()
            .ok()
            .map(|state| (state.buf.len(), state.capacity))
    }

    #[inline]
    pub fn peaks(&self) -> u32 {
        self.peaks.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn set_peaks(&self, packed: u32) {
        self.peaks.store(packed, Ordering::Relaxed);
    }

    #[inline]
    pub fn tape_mode(&self) -> u8 {
        self.tape_mode.load(Ordering::Acquire)
    }

    #[inline]
    pub fn request_tape_stop(&self) {
        self.tape_mode.store(TAPE_STOPPING, Ordering::Release);
    }

    #[inline]
    pub fn request_tape_start(&self) {
        self.tape_mode.store(TAPE_STARTING, Ordering::Release);
    }

    #[inline]
    pub fn request_fade_out(&self, duration_ms: u32) {
        self.fade_out_ms
            .store(duration_ms.max(1), Ordering::Release);
    }

    fn pop_batch(&self, out: &mut Vec<f32>, max: usize) -> (usize, bool) {
        let mut guard = self.state.lock().expect("pcm ring lock");
        let ch = (self.channels.get() as usize).max(1);
        let aligned_max = max.saturating_sub(max % ch).max(ch);
        let raw_n = guard.buf.len().min(aligned_max);
        let n = if guard.eof && guard.buf.len() < ch {
            raw_n
        } else {
            raw_n - (raw_n % ch)
        };
        out.clear();
        if n > 0 {
            for _ in 0..n {
                if let Some(s) = guard.buf.pop_front() {
                    out.push(s);
                }
            }
            self.space_cv.notify_one();
        }
        if n > 0 {
            self.capture_push(&out[..n]);
        }
        (n, guard.eof && guard.buf.is_empty())
    }
}

/// Non-blocking Rodio `Source` backed by a [`PcmRing`].
pub struct RingOutputSource {
    ring: Arc<PcmRing>,
    local: Vec<f32>,
    cursor: usize,
    local_gen: u64,
    in_underrun: bool,
    analyzer: PeakAnalyzer,
    dsp: StaticGainProcessor,
    tape_active: bool,
    tape_rate: f32,
    tape_progress: f32,
    frac_pos: f32,
    out_ch: usize,
    prev_frame: [f32; MAX_TAPE_CHANNELS],
    cur_frame: [f32; MAX_TAPE_CHANNELS],
    out_frame: [f32; MAX_TAPE_CHANNELS],
    tape_primed: bool,
    fade_in_total: u64,
    fade_in_pos: u64,
    fade_out_total: u64,
    fade_out_pos: u64,
}

impl RingOutputSource {
    pub fn new(ring: Arc<PcmRing>) -> Self {
        Self::new_with_fade(ring, 0)
    }

    pub fn new_with_fade(ring: Arc<PcmRing>, fade_in_ms: u32) -> Self {
        let local_gen = ring.generation.load(Ordering::Acquire);
        let sample_rate = ring.sample_rate.get();
        let ch = ring.channels.get() as u64;
        let fade_in_total = if fade_in_ms > 0 {
            ((fade_in_ms as u64 * sample_rate as u64 * ch) / 1000).max(ch)
        } else {
            0
        };
        let (initial_gain_db, _) = ring.current_target_gain_and_settings();
        Self {
            dsp: StaticGainProcessor::new(sample_rate, ring.channels.get(), initial_gain_db),
            ring,
            local: Vec::with_capacity(OUTPUT_BATCH),
            cursor: 0,
            local_gen,
            in_underrun: false,
            analyzer: PeakAnalyzer::new(sample_rate),
            tape_active: false,
            tape_rate: 1.0,
            tape_progress: 0.0,
            frac_pos: 0.0,
            out_ch: 0,
            prev_frame: [0.0; MAX_TAPE_CHANNELS],
            cur_frame: [0.0; MAX_TAPE_CHANNELS],
            out_frame: [0.0; MAX_TAPE_CHANNELS],
            tape_primed: false,
            fade_in_total,
            fade_in_pos: 0,
            fade_out_total: 0,
            fade_out_pos: 0,
        }
    }

    #[inline]
    fn apply_crossfade_gain(&mut self, sample: f32) -> Option<f32> {
        let ch = (self.ring.channels.get() as u64).max(1);
        let mut gain = 1.0f32;

        if self.fade_in_pos < self.fade_in_total {
            let frame_idx = self.fade_in_pos / ch;
            let total_frames = (self.fade_in_total / ch).max(1);
            let t = (frame_idx as f32 / total_frames as f32).min(1.0);
            gain *= (t * std::f32::consts::FRAC_PI_2).sin();
            self.fade_in_pos += 1;
        }

        if self.fade_out_total == 0 {
            let fade_out_ms = self.ring.fade_out_ms.load(Ordering::Relaxed);
            if fade_out_ms > 0 {
                let sr = self.ring.sample_rate.get() as u64;
                self.fade_out_total = ((fade_out_ms as u64 * sr * ch) / 1000).max(ch);
                self.fade_out_pos = 0;
            }
        }

        if self.fade_out_total > 0 {
            if self.fade_out_pos >= self.fade_out_total {
                self.ring.set_peaks(0);
                return None;
            }
            let frame_idx = self.fade_out_pos / ch;
            let total_frames = (self.fade_out_total / ch).max(1);
            let t = (frame_idx as f32 / total_frames as f32).min(1.0);
            gain *= (t * std::f32::consts::FRAC_PI_2).cos();
            self.fade_out_pos += 1;
        }

        Some(sample * gain)
    }

    #[inline]
    fn pop_raw_sample(&mut self) -> Option<f32> {
        if self.cursor < self.local.len() {
            let sample = self.local[self.cursor];
            self.cursor += 1;
            self.ring.played_samples.fetch_add(1, Ordering::Relaxed);
            return Some(sample);
        }

        let prebuffer = self.ring.prebuffer_ms.load(Ordering::Acquire);
        if prebuffer > 0 {
            let need = prebuffer as usize
                * self.ring.sample_rate.get() as usize
                * self.ring.channels.get() as usize;
            if self.ring.buffered_samples() < need {
                // Give up waiting after 2 s so a stalled decoder cannot mute forever.
                if now_ms().saturating_sub(self.ring.prebuffer_since_ms.load(Ordering::Acquire))
                    > 2000
                {
                    self.ring.prebuffer_ms.store(0, Ordering::Release);
                } else {
                    return Some(0.0);
                }
            } else {
                self.ring.prebuffer_ms.store(0, Ordering::Release);
            }
        }

        let (popped, ended) = self.ring.pop_batch(&mut self.local, OUTPUT_BATCH);
        if popped > 0 {
            let (target_gain_db, _settings) = self.ring.current_target_gain_and_settings();
            self.dsp
                .process_interleaved(&mut self.local[..popped], target_gain_db);
            self.analyzer.process_interleaved(
                &self.local[..popped],
                self.ring.channels.get() as usize,
                self.ring.sample_rate.get(),
            );
            self.ring.set_peaks(self.analyzer.packed());
            self.cursor = 1;
            if self.in_underrun {
                let start = self.ring.underrun_started_ms.swap(0, Ordering::AcqRel);
                self.in_underrun = false;
                if start > 0 {
                    super::diagnostics::diagnostic!({"event": "underrun_end",
                        "duration_ms": now_ms().saturating_sub(start)});
                }
            }
            self.ring.buffering.store(false, Ordering::Relaxed);
            self.ring.played_samples.fetch_add(1, Ordering::Relaxed);
            return Some(self.local[0]);
        }

        if ended {
            self.ring.set_peaks(0);
            return None;
        }

        if !self.in_underrun {
            self.in_underrun = true;
            self.ring
                .underrun_started_ms
                .store(now_ms(), Ordering::Release);
            self.ring.set_peaks(0);
            self.ring.underruns.fetch_add(1, Ordering::Relaxed);
            self.ring.buffering.store(true, Ordering::Relaxed);
            tracing::warn!(
                underruns = self.ring.underruns(),
                "pcm ring underrun — yielding silence"
            );
        }
        Some(0.0)
    }

    fn pull_input_frame(&mut self, ch: usize) -> bool {
        let count = ch.min(MAX_TAPE_CHANNELS);
        for c in 0..ch {
            let Some(sample) = self.pop_raw_sample() else {
                return false;
            };
            if c < count {
                self.cur_frame[c] = sample;
            }
        }
        true
    }

    fn step_tape_frame(&mut self, mode: u8) -> Option<f32> {
        let ch = (self.ring.channels.get() as usize).max(1);
        let count = ch.min(MAX_TAPE_CHANNELS);

        if self.out_ch > 0 {
            let sample = self.out_frame[self.out_ch.min(MAX_TAPE_CHANNELS - 1)];
            self.out_ch += 1;
            if self.out_ch >= ch {
                self.out_ch = 0;
                if mode == TAPE_NORMAL {
                    self.tape_active = false;
                    self.tape_primed = false;
                }
            }
            return Some(sample);
        }

        if mode == TAPE_PAUSED {
            self.ring.set_peaks(0);
            return Some(0.0);
        }

        let sr = self.ring.sample_rate.get().max(8000) as f32;

        if !self.tape_primed {
            if !self.pull_input_frame(ch) {
                return None;
            }
            self.prev_frame[..count].copy_from_slice(&self.cur_frame[..count]);
            if !self.pull_input_frame(ch) {
                self.cur_frame[..count].copy_from_slice(&self.prev_frame[..count]);
            }
            self.frac_pos = 0.0;
            self.tape_primed = true;
            if mode == TAPE_STARTING {
                self.tape_rate = self.tape_rate.clamp(0.25, 0.99);
            } else {
                self.tape_rate = 1.0;
                self.tape_progress = 0.0;
            }
        }

        let mut gain = 1.0f32;
        if mode == TAPE_STOPPING {
            let step = 1.0 / (sr * TAPE_STOP_SECS);
            self.tape_progress = (self.tape_progress + step).min(1.0);
            let rem = 1.0 - self.tape_progress;
            self.tape_rate = rem * rem;
            if self.tape_progress > 0.72 {
                let fade_t = (self.tape_progress - 0.72) / 0.28;
                gain = (1.0 - fade_t * fade_t).max(0.0);
            }
            if self.tape_progress >= 1.0 {
                let _ = self.ring.tape_mode.compare_exchange(
                    TAPE_STOPPING,
                    TAPE_PAUSED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                self.tape_rate = 0.0;
                self.ring.set_peaks(0);
                return Some(0.0);
            }
        } else if mode == TAPE_STARTING {
            if self.tape_rate < 0.2 {
                self.tape_rate = 0.2;
            }
            let step = 1.0 / (sr * TAPE_START_SECS);
            self.tape_rate = (self.tape_rate + step * 0.8).min(1.0);
            self.tape_progress = (1.0 - self.tape_rate.sqrt()).clamp(0.0, 1.0);
            if self.tape_rate >= 1.0 {
                let _ = self.ring.tape_mode.compare_exchange(
                    TAPE_STARTING,
                    TAPE_NORMAL,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                self.tape_progress = 0.0;
                if ch <= 1 {
                    self.tape_active = false;
                    self.tape_primed = false;
                }
            }
        }

        self.frac_pos += self.tape_rate;
        while self.frac_pos >= 1.0 {
            self.frac_pos -= 1.0;
            self.prev_frame[..count].copy_from_slice(&self.cur_frame[..count]);
            if !self.pull_input_frame(ch) {
                return None;
            }
        }

        let frac = self.frac_pos;
        for c in 0..count {
            let a = self.prev_frame[c];
            let b = self.cur_frame[c];
            self.out_frame[c] = (a + (b - a) * frac) * gain;
        }

        if ch > 1 {
            self.out_ch = 1;
        }
        Some(self.out_frame[0])
    }
}

impl Iterator for RingOutputSource {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        let cur_gen = self.ring.generation.load(Ordering::Acquire);
        if cur_gen != self.local_gen {
            self.local.clear();
            self.cursor = 0;
            self.local_gen = cur_gen;
            self.analyzer.reset();
            let (gain_db, _) = self.ring.current_target_gain_and_settings();
            self.dsp.reset(gain_db);
            self.tape_active = false;
            self.tape_primed = false;
            self.tape_rate = 1.0;
            self.tape_progress = 0.0;
            self.frac_pos = 0.0;
            self.out_ch = 0;
            let seek_fade_ms = self.ring.seek_fade_in_ms.load(Ordering::Acquire);
            let ch = self.ring.channels.get() as u64;
            self.fade_in_total = if seek_fade_ms > 0 {
                ((seek_fade_ms as u64 * self.ring.sample_rate.get() as u64 * ch) / 1000).max(ch)
            } else {
                0
            };
            self.fade_in_pos = 0;
            self.fade_out_total = 0;
            self.fade_out_pos = 0;
        }

        let mode = self.ring.tape_mode.load(Ordering::Relaxed);
        let sample = if mode != TAPE_NORMAL || self.tape_active {
            if mode != TAPE_NORMAL && !self.tape_active {
                self.tape_active = true;
                self.tape_primed = false;
                self.out_ch = 0;
                if mode == TAPE_STARTING {
                    self.tape_rate = 0.25;
                }
            }
            self.step_tape_frame(mode)?
        } else {
            self.pop_raw_sample()?
        };

        self.apply_crossfade_gain(sample)
    }
}

impl Source for RingOutputSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> NonZeroU16 {
        self.ring.channels
    }

    fn sample_rate(&self) -> NonZeroU32 {
        self.ring.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.ring.total_duration
    }

    fn try_seek(&mut self, _pos: Duration) -> Result<(), SeekError> {
        Err(SeekError::NotSupported {
            underlying_source: "RingOutputSource",
        })
    }
}

#[cfg(test)]
mod tests {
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
}

fn write_snapshot(samples: &[f32], rate: u32, channels: u16) {
    use std::io::Write;
    let dir = std::env::var_os("MUSICSTREAMER_DIAG_SNAPSHOT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("bench/results"));
    let _ = std::fs::create_dir_all(&dir);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = dir.join(format!("snapshot-{ts}.wav"));
    let mut file = match std::fs::File::create(&path) {
        Ok(file) => file,
        Err(_) => return,
    };
    let data_len = (samples.len() * 2) as u32;
    let mut header = Vec::with_capacity(44);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&(36 + data_len).to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&channels.to_le_bytes());
    header.extend_from_slice(&rate.to_le_bytes());
    header.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
    header.extend_from_slice(&(channels * 2).to_le_bytes());
    header.extend_from_slice(&16u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data_len.to_le_bytes());
    if file.write_all(&header).is_err() {
        return;
    }
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        if file.write_all(&value.to_le_bytes()).is_err() {
            return;
        }
    }
    // Spectrogram next to the WAV, same as slice-markers.ps1.
    let png = path.with_extension("png");
    let _ = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-y", "-i"])
        .arg(&path)
        .arg("-lavfi")
        .arg("showspectrumpic=s=1024x512:legend=1")
        .arg(&png)
        .status();
}
