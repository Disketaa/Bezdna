//! Audio engine: network-decoupled streaming, decoding, and output pipeline.
//!
//! Architecture:
//! 1. Network: [`HlsSession`] / [`HttpRangeReader`] over shared [`HttpPool`].
//! 2. Demux + Decode: dedicated `audio-decoder` thread running [`SymphoniaSource`]
//!    and pushing interleaved `f32` PCM into a bounded [`PcmRing`].
//! 3. Audio Output: [`RingOutputSource`] feeding Rodio's mixer without ever
//!    performing blocking network I/O on the audio callback thread.

pub(crate) mod diagnostics;
pub mod hls_reader;
pub mod http_reader;
pub mod loudness;
pub mod peaks;
pub mod ring_buffer;
pub mod symphonia_source;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rodio::stream::{DeviceSinkBuilder, MixerDeviceSink};
use rodio::{Player, Source};
use serde::Serialize;

use crate::config::AudioConfig;
use crate::db::{Database, LoudnessCacheEntry};
use crate::error::AppError;
use crate::http_pool::HttpPool;
use hls_reader::HlsSession;
use http_reader::HttpRangeReader;
pub use http_reader::UrlRefresher;
use loudness::{
    compute_normalization_gain_db, AtomicLoudnessSettings, AudioSettings, LoudnessAnalyzer,
    LOUDNESS_ALGORITHM_VERSION,
};
use ring_buffer::{PcmRing, RingOutputSource, TAPE_PAUSED, TAPE_STOPPING};
use symphonia_source::SymphoniaSource;

const TICK: Duration = Duration::from_millis(250);
const PEAK_TICK: Duration = Duration::from_millis(22);

const STARTUP_PCM_MS: usize = 400;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackStatus {
    Idle,
    Loading,
    Playing,
    Paused,
    Ended,
    Error(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct PlayerState {
    pub status: PlaybackStatus,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub volume: f32,
    pub play_seq: u64,
}

pub type StateFn = Arc<dyn Fn(PlayerState) + Send + Sync>;
pub type PeaksFn = Arc<dyn Fn([u8; 4]) + Send + Sync>;

pub enum EngineCommand {
    Play {
        track_id: String,
        url: String,
        duration_ms: u64,
        is_hls: bool,
        prefetched: Option<Arc<HlsSession>>,
        prefetched_bytes: Option<Vec<u8>>,
        crossfade_ms: u64,
        play_seq: u64,
    },
    Pause,
    Resume,
    Seek {
        position_ms: u64,
    },
    SetVolume {
        volume: f32,
    },
    UpdateLoudnessSettings(AudioSettings),
    Stop,
}

#[derive(Clone)]
pub struct PrefetchEntry {
    pub track_id: String,
    pub playback_entry_id: String,
    pub url: String,
    pub is_hls: bool,
    pub hls: Option<Arc<HlsSession>>,
    pub progressive: Option<Vec<u8>>,
    pub valid_until: Option<Instant>,
}

#[derive(Default)]
pub struct PrefetchSlot {
    inner: Mutex<PrefetchState>,
}

#[derive(Default)]
struct PrefetchState {
    generation: u64,
    entry: Option<PrefetchEntry>,
}

impl PrefetchSlot {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn current_track_id(&self) -> Option<String> {
        let guard = self.inner.lock().expect("prefetch slot");
        guard
            .entry
            .as_ref()
            .filter(|entry| {
                entry
                    .valid_until
                    .map_or(true, |deadline| Instant::now() < deadline)
            })
            .map(|entry| entry.track_id.clone())
    }

    pub fn begin(&self) -> u64 {
        let mut guard = self.inner.lock().expect("prefetch slot");
        guard.generation = guard.generation.wrapping_add(1);
        if let Some(old) = guard.entry.take() {
            if let Some(hls) = old.hls {
                hls.cancel();
            }
        }
        guard.generation
    }

    pub fn set_if_current(&self, generation: u64, entry: PrefetchEntry) -> bool {
        let mut guard = self.inner.lock().expect("prefetch slot");
        if guard.generation != generation {
            if let Some(hls) = entry.hls {
                hls.cancel();
            }
            return false;
        }
        guard.entry = Some(entry);
        true
    }

    pub fn take_if_matches(
        &self,
        track_id: &str,
        playback_entry_id: Option<&str>,
    ) -> Option<PrefetchEntry> {
        let mut guard = self.inner.lock().expect("prefetch slot");
        guard.generation = guard.generation.wrapping_add(1);
        if guard.entry.as_ref().is_some_and(|e| {
            e.track_id == track_id
                && Some(e.playback_entry_id.as_str()) == playback_entry_id
                && e.valid_until
                    .map_or(true, |deadline| Instant::now() < deadline)
        }) {
            return guard.entry.take();
        }
        if let Some(old) = guard.entry.take() {
            if let Some(hls) = old.hls {
                hls.cancel();
            }
        }
        None
    }

    pub fn clear(&self) {
        self.begin();
    }
}

pub struct AudioEngine {
    tx: Sender<(EngineCommand, Option<u64>)>,
    play_generation: Arc<Mutex<u64>>,
    pub startup_active: Arc<AtomicBool>,
    pub loudness_settings: Arc<AtomicLoudnessSettings>,
}

impl AudioEngine {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        state_fn: StateFn,
        peaks_fn: PeaksFn,
        pool: HttpPool,
        db: Option<Database>,
        initial_settings: AudioSettings,
        audio_config: AudioConfig,
        refresher: Option<http_reader::UrlRefresher>,
        current_track_id: Arc<std::sync::Mutex<String>>,
    ) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let play_generation = Arc::new(Mutex::new(0));
        let engine_generation = play_generation.clone();
        let startup_active = Arc::new(AtomicBool::new(false));
        let startup_flag = startup_active.clone();
        let loudness_settings = AtomicLoudnessSettings::new(initial_settings);
        let engine_settings = loudness_settings.clone();
        if let Err(err) = thread::Builder::new()
            .name("audio-engine".to_string())
            .spawn(move || {
                run_engine(
                    rx,
                    state_fn,
                    peaks_fn,
                    pool,
                    db,
                    engine_settings,
                    startup_flag,
                    audio_config,
                    refresher,
                    current_track_id,
                    engine_generation,
                )
            })
        {
            tracing::error!(error = %err, "failed to spawn audio engine thread");
        }
        Self {
            tx,
            play_generation,
            startup_active,
            loudness_settings,
        }
    }

    pub fn send(&self, command: EngineCommand) {
        if let EngineCommand::UpdateLoudnessSettings(settings) = command {
            self.loudness_settings.update(settings);
            return;
        }
        let mut generation = self.play_generation.lock().expect("play generation");
        if matches!(command, EngineCommand::Stop) {
            *generation = generation.wrapping_add(1);
        }
        let _ = self.tx.send((command, None));
    }

    pub fn begin_play(&self) -> u64 {
        let mut generation = self.play_generation.lock().expect("play generation");
        *generation = generation.wrapping_add(1);
        *generation
    }

    pub fn is_current_play(&self, generation: u64) -> bool {
        *self.play_generation.lock().expect("play generation") == generation
    }

    pub fn send_play(&self, command: EngineCommand, generation: u64) {
        let current = self.play_generation.lock().expect("play generation");
        if *current == generation {
            let _ = self.tx.send((command, Some(generation)));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_engine(
    rx: Receiver<(EngineCommand, Option<u64>)>,
    state_fn: StateFn,
    peaks_fn: PeaksFn,
    pool: HttpPool,
    db: Option<Database>,
    loudness_settings: Arc<AtomicLoudnessSettings>,
    startup_active: Arc<AtomicBool>,
    audio_config: AudioConfig,
    refresher: Option<http_reader::UrlRefresher>,
    current_track_id: Arc<std::sync::Mutex<String>>,
    play_generation: Arc<Mutex<u64>>,
) {
    let mut engine = EngineState::new(
        pool,
        db,
        loudness_settings,
        startup_active,
        audio_config,
        refresher,
        current_track_id,
    );
    loop {
        let wait = if engine.is_active_loop() {
            PEAK_TICK
        } else {
            TICK
        };
        match rx.recv_timeout(wait) {
            Ok((command, generation)) => {
                if generation
                    .is_some_and(|g| *play_generation.lock().expect("play generation") != g)
                {
                    continue;
                }
                engine.handle(command, generation, &play_generation, &state_fn);
                engine.emit_peaks(&peaks_fn);
            }
            Err(RecvTimeoutError::Timeout) => {
                engine.tick(&state_fn);
                engine.emit_peaks(&peaks_fn);
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

enum DecoderCmd {
    Seek(u64),
    Stop,
}

pub struct DecoderSession {
    pub ring: Arc<PcmRing>,
    cmd_tx: Sender<DecoderCmd>,
    cancel: Arc<AtomicBool>,
    hls: Option<Arc<HlsSession>>,
    join: Option<JoinHandle<()>>,
}

impl DecoderSession {
    /** Request a seek; the decoder thread performs it asynchronously. */
    pub fn seek(&self, position_ms: u64) {
        let _ = self.cmd_tx.send(DecoderCmd::Seek(position_ms));
    }

    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        let _ = self.cmd_tx.send(DecoderCmd::Stop);
        self.ring.close();
        if let Some(hls) = &self.hls {
            hls.cancel();
        }
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for DecoderSession {
    fn drop(&mut self) {
        self.stop();
    }
}

struct FadingOutTrack {
    player: Player,
    session: DecoderSession,
}

struct EngineState {
    stream: Option<MixerDeviceSink>,
    player: Option<Player>,
    session: Option<DecoderSession>,
    fading_out: Option<FadingOutTrack>,
    track_id: String,
    url: String,
    is_hls: bool,
    duration_ms: u64,
    volume: f32,
    play_seq: u64,
    status: PlaybackStatus,
    last_emit: Instant,
    last_peaks_packed: u32,
    pool: HttpPool,
    db: Option<Database>,
    loudness_settings: Arc<AtomicLoudnessSettings>,
    startup_active: Arc<AtomicBool>,
    audio_config: AudioConfig,
    refresher: Option<http_reader::UrlRefresher>,
    current_track_id: Arc<std::sync::Mutex<String>>,
}

impl EngineState {
    fn new(
        pool: HttpPool,
        db: Option<Database>,
        loudness_settings: Arc<AtomicLoudnessSettings>,
        startup_active: Arc<AtomicBool>,
        audio_config: AudioConfig,
        refresher: Option<http_reader::UrlRefresher>,
        current_track_id: Arc<std::sync::Mutex<String>>,
    ) -> Self {
        Self {
            stream: None,
            player: None,
            session: None,
            fading_out: None,
            track_id: String::new(),
            url: String::new(),
            is_hls: false,
            duration_ms: 0,
            volume: 1.0,
            play_seq: 0,
            status: PlaybackStatus::Idle,
            last_emit: Instant::now(),
            last_peaks_packed: 0,
            pool,
            db,
            loudness_settings,
            startup_active,
            audio_config,
            refresher,
            current_track_id,
        }
    }

    fn is_active_loop(&self) -> bool {
        self.status == PlaybackStatus::Playing
            || (self.status == PlaybackStatus::Paused
                && self
                    .session
                    .as_ref()
                    .is_some_and(|s| s.ring.tape_mode() == TAPE_STOPPING))
    }

    fn emit_peaks(&mut self, peaks_fn: &PeaksFn) {
        let active = (self.status == PlaybackStatus::Playing
            || (self.status == PlaybackStatus::Paused
                && self
                    .session
                    .as_ref()
                    .is_some_and(|s| s.ring.tape_mode() == TAPE_STOPPING)))
            && self.volume > 0.001;
        let raw_packed = if active {
            self.session.as_ref().map(|s| s.ring.peaks()).unwrap_or(0)
        } else {
            0
        };
        let packed = if raw_packed == 0 {
            0
        } else if self.volume >= 0.999 {
            raw_packed
        } else {
            let scale = self.volume.clamp(0.0, 1.0).powf(0.75);
            let bands = peaks::unpack_peaks(raw_packed);
            peaks::pack_peaks([
                ((bands[0] as f32) * scale).round() as u8,
                ((bands[1] as f32) * scale).round() as u8,
                ((bands[2] as f32) * scale).round() as u8,
                ((bands[3] as f32) * scale).round() as u8,
            ])
        };
        if packed != self.last_peaks_packed {
            self.last_peaks_packed = packed;
            peaks_fn(peaks::unpack_peaks(packed));
        }
    }

    fn emit(&mut self, state_fn: &StateFn) {
        let state = PlayerState {
            status: self.status.clone(),
            position_ms: self.position_ms(),
            duration_ms: self.duration_ms,
            volume: self.volume,
            play_seq: self.play_seq,
        };
        self.last_emit = Instant::now();
        state_fn(state);
    }

    fn position_ms(&self) -> u64 {
        match self.status {
            PlaybackStatus::Idle | PlaybackStatus::Loading => 0,
            PlaybackStatus::Ended => self.duration_ms,
            PlaybackStatus::Playing | PlaybackStatus::Paused | PlaybackStatus::Error(_) => {
                let pos = self
                    .session
                    .as_ref()
                    .map(|s| s.ring.played_ms())
                    .unwrap_or(0);
                if self.duration_ms > 0 {
                    pos.min(self.duration_ms)
                } else {
                    pos
                }
            }
        }
    }

    fn ensure_stream(&mut self) -> Result<(), AppError> {
        if self.stream.is_none() {
            let sink = DeviceSinkBuilder::open_default_sink()
                .map_err(|err| AppError::Audio(format!("no audio device: {err}")))?;
            self.stream = Some(sink);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn start_playback(
        &mut self,
        command_started: Instant,
        prefetched: Option<Arc<HlsSession>>,
        prefetched_bytes: Option<Vec<u8>>,
        crossfade_ms: u64,
        generation: u64,
        play_generation: &Mutex<u64>,
        state_fn: &StateFn,
    ) {
        let should_crossfade = crossfade_ms > 0
            && self.status == PlaybackStatus::Playing
            && self.player.is_some()
            && self.session.is_some();

        self.startup_active.store(true, Ordering::Release);
        if !should_crossfade {
            self.status = PlaybackStatus::Loading;
            self.emit(state_fn);
        }

        if let Err(err) = self.ensure_stream() {
            let current = play_generation.lock().expect("play generation");
            if *current != generation {
                self.startup_active.store(false, Ordering::Release);
                return;
            }
            if should_crossfade {
                self.stop_internal();
            }
            self.startup_active.store(false, Ordering::Release);
            self.status = PlaybackStatus::Error(err.to_string());
            self.emit(state_fn);
            return;
        }

        let player = match self.stream.as_ref() {
            Some(stream) => Player::connect_new(stream.mixer()),
            None => {
                let current = play_generation.lock().expect("play generation");
                if *current != generation {
                    self.startup_active.store(false, Ordering::Release);
                    return;
                }
                if should_crossfade {
                    self.stop_internal();
                }
                self.startup_active.store(false, Ordering::Release);
                self.status = PlaybackStatus::Error("audio stream unavailable".to_string());
                self.emit(state_fn);
                return;
            }
        };

        let t_total = Instant::now();
        let use_hls = self.is_hls || is_hls_url(&self.url);

        let setup_res = start_decoder_session_with_loudness(
            self.pool.clone(),
            self.url.clone(),
            use_hls,
            prefetched,
            prefetched_bytes,
            self.duration_ms,
            if self.track_id.is_empty() {
                None
            } else {
                Some(self.track_id.clone())
            },
            self.db.clone(),
            self.loudness_settings.clone(),
            self.audio_config.clone(),
            self.refresher.clone(),
        );

        let current = play_generation.lock().expect("play generation");
        if *current != generation {
            drop(current);
            drop(setup_res);
            self.startup_active.store(false, Ordering::Release);
            return;
        }
        match setup_res {
            Ok((session, resolved_dur_ms)) => {
                diagnostics::diagnostic!({"event": "playback_ready", "play_seq": self.play_seq,
                    "track_id": diagnostics::safe_track_id(&self.track_id),
                    "transport": if use_hls { "hls" } else { "http" },
                    "setup_ms": t_total.elapsed().as_millis() as u64});
                if self.duration_ms == 0 && resolved_dur_ms > 0 {
                    self.duration_ms = resolved_dur_ms;
                }
                let fade_ms = if should_crossfade {
                    self.stop_fading_out();
                    if let (Some(old_player), Some(old_session)) =
                        (self.player.take(), self.session.take())
                    {
                        let clamped = crossfade_ms.min(u32::MAX as u64) as u32;
                        old_session.ring.request_fade_out(clamped);
                        self.fading_out = Some(FadingOutTrack {
                            player: old_player,
                            session: old_session,
                        });
                        clamped
                    } else {
                        0
                    }
                } else {
                    0
                };
                player.set_volume(self.volume);
                player.append(RingOutputSource::new_with_fade(
                    session.ring.clone(),
                    fade_ms,
                ));
                self.player = Some(player);
                self.session = Some(session);
                self.status = PlaybackStatus::Playing;
                let elapsed_ms = command_started.elapsed().as_secs_f64() * 1000.0;
                diagnostics::diagnostic!({"event": "playback_audio_initialized",
                    "play_seq": self.play_seq,
                    "elapsed_ms": elapsed_ms});
                tracing::debug!(target: "dive", play_seq = self.play_seq,
                    stage = "audio_initialized", elapsed_ms, "[PLAYBACK_TRANSITION]");
                tracing::info!(
                    startup_ms = t_total.elapsed().as_millis(),
                    is_hls = use_hls,
                    crossfade_ms = fade_ms,
                    "audible playback started"
                );
            }
            Err(err) => {
                diagnostics::diagnostic!({"event": "playback_setup_failed", "play_seq": self.play_seq,
                    "transport": if use_hls { "hls" } else { "http" }});
                if should_crossfade {
                    self.stop_internal();
                }
                self.status = PlaybackStatus::Error(err.to_string());
            }
        }
        self.startup_active.store(false, Ordering::Release);
        self.emit(state_fn);
    }

    fn handle(
        &mut self,
        command: EngineCommand,
        generation: Option<u64>,
        play_generation: &Mutex<u64>,
        state_fn: &StateFn,
    ) {
        match command {
            EngineCommand::Play {
                track_id,
                url,
                duration_ms,
                is_hls,
                prefetched,
                prefetched_bytes,
                crossfade_ms,
                play_seq,
            } => {
                let command_started = Instant::now();
                let will_crossfade = crossfade_ms > 0
                    && self.status == PlaybackStatus::Playing
                    && self.player.is_some()
                    && self.session.is_some();
                if !will_crossfade {
                    self.stop_internal();
                }
                self.track_id = track_id;
                if let Ok(mut guard) = self.current_track_id.lock() {
                    *guard = self.track_id.clone();
                }
                self.url = url;
                self.duration_ms = duration_ms;
                self.is_hls = is_hls;
                self.play_seq = play_seq;
                self.start_playback(
                    command_started,
                    prefetched,
                    prefetched_bytes,
                    crossfade_ms,
                    generation.expect("play generation"),
                    play_generation,
                    state_fn,
                );
            }
            EngineCommand::Pause => {
                if self.player.is_some() && self.status == PlaybackStatus::Playing {
                    self.stop_fading_out();
                    if let Some(session) = &self.session {
                        session.ring.request_tape_stop();
                    } else if let Some(player) = &self.player {
                        player.pause();
                    }
                    self.status = PlaybackStatus::Paused;
                    diagnostics::diagnostic!({"event": "pause", "play_seq": self.play_seq,
                        "position_ms": self.position_ms()});
                    self.emit(state_fn);
                }
            }
            EngineCommand::Resume => {
                if let Some(player) = &self.player {
                    if let Some(session) = &self.session {
                        session.ring.request_tape_start();
                    }
                    player.play();
                    if self.status == PlaybackStatus::Paused {
                        self.status = PlaybackStatus::Playing;
                        diagnostics::diagnostic!({"event": "resume", "play_seq": self.play_seq,
                            "position_ms": self.position_ms()});
                        self.emit(state_fn);
                    }
                }
            }
            EngineCommand::Seek { position_ms } => {
                self.stop_fading_out();
                self.seek(position_ms, state_fn);
            }
            EngineCommand::SetVolume { volume } => {
                self.volume = volume.clamp(0.0, 1.0);
                if let Some(player) = &self.player {
                    player.set_volume(self.volume);
                }
                if let Some(fading) = &self.fading_out {
                    fading.player.set_volume(self.volume);
                }
                self.emit(state_fn);
            }
            EngineCommand::UpdateLoudnessSettings(settings) => {
                self.loudness_settings.update(settings);
            }
            EngineCommand::Stop => {
                self.stop_internal();
                self.status = PlaybackStatus::Idle;
                self.emit(state_fn);
            }
        }
    }

    fn seek(&mut self, position_ms: u64, state_fn: &StateFn) {
        let Some(player) = &self.player else {
            return;
        };
        let Some(session) = &self.session else {
            return;
        };
        let target_ms = if self.duration_ms > 0 {
            position_ms.min(self.duration_ms)
        } else {
            position_ms
        };
        diagnostics::diagnostic!({"event": "seek_requested", "play_seq": self.play_seq,
            "from_ms": self.position_ms(), "target_ms": target_ms});
        session.ring.set_played_ms(target_ms);
        let _ = session.cmd_tx.send(DecoderCmd::Seek(target_ms));

        if self.status == PlaybackStatus::Ended || player.empty() {
            player.set_volume(self.volume);
            player.append(RingOutputSource::new(session.ring.clone()));
            player.play();
            self.status = PlaybackStatus::Playing;
        } else if self.status == PlaybackStatus::Paused {
            player.pause();
        }
        self.emit(state_fn);
    }

    fn tick(&mut self, state_fn: &StateFn) {
        if self.fading_out.as_ref().is_some_and(|f| f.player.empty()) {
            self.stop_fading_out();
        }

        if self.status == PlaybackStatus::Paused
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.ring.tape_mode() == TAPE_PAUSED)
        {
            if let Some(player) = &self.player {
                if !player.is_paused() {
                    player.pause();
                }
            }
        }

        if self.status == PlaybackStatus::Playing && self.player.as_ref().is_some_and(Player::empty)
        {
            self.status = PlaybackStatus::Ended;
            self.emit(state_fn);
            return;
        }

        if matches!(
            self.status,
            PlaybackStatus::Playing | PlaybackStatus::Paused
        ) && self.last_emit.elapsed() >= TICK
        {
            self.emit(state_fn);
        }
    }

    fn stop_fading_out(&mut self) {
        if let Some(mut fading) = self.fading_out.take() {
            fading.session.stop();
            fading.player.clear();
        }
    }

    fn stop_internal(&mut self) {
        self.stop_fading_out();
        if let Some(mut session) = self.session.take() {
            let underruns = session.ring.underruns();
            if underruns > 0 {
                tracing::info!(underruns, "track session ended with underruns");
            }
            session.stop();
        }
        if let Some(player) = &self.player {
            player.clear();
        }
        self.player = None;
    }
}

pub fn parse_track_identity(track_id: &str, url: &str, is_hls: bool) -> (String, String, String) {
    let provider = track_id
        .split_once(':')
        .map(|(p, _)| p)
        .filter(|p| !p.is_empty())
        .unwrap_or("soundcloud")
        .to_string();

    let stream_version = extract_stream_version(url, is_hls);
    (provider, track_id.to_string(), stream_version)
}

fn extract_stream_version(url: &str, is_hls: bool) -> String {
    let kind = if is_hls { "hls" } else { "http" };
    if let Ok(parsed) = url::Url::parse(url) {
        for seg in parsed.path().split('/') {
            let lower = seg.to_ascii_lowercase();
            if lower.contains("aac_")
                || lower.contains("opus_")
                || lower.contains("mp3_")
                || lower.ends_with(".mp3")
                || lower.ends_with(".m4a")
                || lower.ends_with(".opus")
            {
                return format!("{kind}:{lower}");
            }
        }
    }
    kind.to_string()
}

/** Analyze already-buffered startup HLS segments during prefetch (non-blocking for playback)
and store a preliminary loudness estimate in SQLite if no complete entry exists. */
pub fn analyze_prefetched_hls(db: &Database, track_id: &str, url: &str, hls: &Arc<HlsSession>) {
    let (provider, tid, stream_version) = parse_track_identity(track_id, url, true);
    if let Ok(Some(existing)) =
        db.get_loudness_cache(&provider, &tid, &stream_version, LOUDNESS_ALGORITHM_VERSION)
    {
        if existing.is_complete || existing.analyzed_duration_ms >= 2_000 {
            return;
        }
    }

    let reader = Box::new(hls.reader_from_segment(0));
    let Ok(mut decoder) = SymphoniaSource::try_new(reader) else {
        return;
    };
    let sr = decoder.sample_rate().get();
    let ch = decoder.channels().get();
    let Some(mut analyzer) = LoudnessAnalyzer::new(sr, ch) else {
        return;
    };

    // Analyze up to ~2.5 seconds of prefetched audio (already in memory from wait_for_startup).
    let max_ms = 2_500u64;
    while analyzer.analyzed_duration_ms() < max_ms {
        let Some(pkt) = decoder.next_packet_samples() else {
            if analyzer.can_mark_complete() {
                analyzer.mark_complete();
            }
            break;
        };
        analyzer.push_interleaved(pkt);
    }

    if analyzer.analyzed_duration_ms() >= 400 {
        let snap = analyzer.snapshot();
        if snap.integrated_lufs.is_finite() {
            let rec_gain = compute_normalization_gain_db(
                snap.integrated_lufs,
                snap.max_true_peak_dbtp,
                snap.active_secs,
                snap.is_complete,
                AudioSettings::default(),
            );
            let _ = db.upsert_loudness_cache(&LoudnessCacheEntry {
                provider,
                track_id: tid,
                stream_version,
                algorithm_version: LOUDNESS_ALGORITHM_VERSION,
                integrated_lufs: snap.integrated_lufs,
                max_true_peak_dbtp: snap.max_true_peak_dbtp,
                is_complete: snap.is_complete,
                recommended_gain_db: rec_gain as f64,
                analyzed_duration_ms: snap.analyzed_duration_ms,
            });
        }
    }
}

pub fn start_decoder_session(
    pool: HttpPool,
    url: String,
    use_hls: bool,
    prefetched: Option<Arc<HlsSession>>,
    hint_duration_ms: u64,
) -> Result<(DecoderSession, u64), AppError> {
    start_decoder_session_with_loudness(
        pool,
        url,
        use_hls,
        prefetched,
        None,
        hint_duration_ms,
        None,
        None,
        AtomicLoudnessSettings::new(AudioSettings::default()),
        AudioConfig::default(),
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn start_decoder_session_with_loudness(
    pool: HttpPool,
    url: String,
    use_hls: bool,
    prefetched: Option<Arc<HlsSession>>,
    prefetched_bytes: Option<Vec<u8>>,
    hint_duration_ms: u64,
    track_id: Option<String>,
    db: Option<Database>,
    loudness_settings: Arc<AtomicLoudnessSettings>,
    audio_config: AudioConfig,
    refresher: Option<http_reader::UrlRefresher>,
) -> Result<(DecoderSession, u64), AppError> {
    let t_reader = Instant::now();
    let (hls_opt, initial_reader): (
        Option<Arc<HlsSession>>,
        Box<dyn symphonia::core::io::MediaSource>,
    ) = if use_hls {
        let hls = match prefetched {
            Some(existing) => {
                existing.promote_to_active();
                existing
            }
            None => HlsSession::open(pool.clone(), url.clone(), false)?,
        };
        hls.wait_for_startup()?;
        let reader = Box::new(hls.reader_from_segment(0));
        (Some(hls), reader)
    } else {
        let mut reader = HttpRangeReader::new_with_options(
            url.clone(),
            pool.clone(),
            audio_config.seek_range_margin_bytes,
            refresher,
            audio_config.prefetch_blocks,
        )?;
        if let Some(bytes) = prefetched_bytes {
            reader.set_initial_chunk(bytes);
        }
        (None, Box::new(reader))
    };
    let reader_ms = t_reader.elapsed().as_millis();

    let t_dec = Instant::now();
    let mut decoder = SymphoniaSource::try_new_with_options(
        initial_reader,
        None,
        audio_config.seek_preroll_frames as u32,
    )?;
    let decoder_ms = t_dec.elapsed().as_millis();

    let sr = decoder.sample_rate();
    let ch = decoder.channels();
    let total_dur = decoder.total_duration().or_else(|| {
        hls_opt
            .as_ref()
            .map(|h| Duration::from_millis(h.playlist().total_duration_ms))
            .filter(|d| !d.is_zero())
    });
    let resolved_dur_ms = total_dur
        .map(|d| d.as_millis() as u64)
        .unwrap_or(hint_duration_ms);
    let ring_capacity =
        sr.get() as usize * ch.get() as usize * audio_config.ring_seconds.max(1) as usize;
    let ring =
        PcmRing::new_with_loudness(ring_capacity, ch, sr, total_dur, loudness_settings.clone());
    ring.set_seek_fill_ms(audio_config.seek_fill_ms);

    let track_identity = track_id
        .as_deref()
        .map(|tid| parse_track_identity(tid, &url, use_hls));

    let mut cached_complete = false;
    if let (Some(db_ref), Some((provider, tid, stream_ver))) = (&db, &track_identity) {
        if let Ok(Some(entry)) =
            db_ref.get_loudness_cache(provider, tid, stream_ver, LOUDNESS_ALGORITHM_VERSION)
        {
            cached_complete = entry.is_complete;
            let active_secs = if entry.is_complete {
                999.0f32
            } else {
                (entry.analyzed_duration_ms as f32 / 1000.0).min(10.0)
            };
            ring.set_loudness_estimate(
                entry.integrated_lufs as f32,
                entry.max_true_peak_dbtp as f32,
                active_secs,
                entry.is_complete,
            );
            tracing::debug!(
                track_id = %tid,
                lufs = entry.integrated_lufs,
                complete = entry.is_complete,
                "loaded cached loudness estimate"
            );
        }
    }

    let mut analyzer = if cached_complete {
        None
    } else {
        LoudnessAnalyzer::new(sr.get(), ch.get())
    };

    // Push the first already-decoded packet immediately into the ring.
    if let Some(first_pkt) = decoder.next_packet_samples() {
        if let Some(a) = analyzer.as_mut() {
            a.push_interleaved(first_pkt);
        }
        ring.push(first_pkt);
    }

    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let startup_samples = (sr.get() as usize * ch.get() as usize * STARTUP_PCM_MS) / 1000;

    let dec_ring = ring.clone();
    let dec_cancel = cancel.clone();
    let dec_hls = hls_opt.clone();
    let join = thread::Builder::new()
        .name("audio-decoder".to_string())
        .spawn(move || {
            run_decoder_loop(
                decoder,
                dec_ring,
                cmd_rx,
                dec_cancel,
                dec_hls,
                sr.get(),
                ch.get(),
                analyzer,
                loudness_settings,
                db,
                track_identity,
                audio_config.seek_preroll_frames as u32,
                audio_config.seek_fade_in_ms,
            );
        })
        .map_err(|err| AppError::Audio(format!("spawn decoder thread: {err}")))?;

    ring.wait_for_startup(startup_samples);
    diagnostics::diagnostic!({"event": "decoder_ready", "transport": if use_hls { "hls" } else { "http" },
        "reader_ms": reader_ms as u64, "decoder_init_ms": decoder_ms as u64,
        "sample_rate_hz": sr.get(), "channels": ch.get(), "buffered_samples": ring.buffered_samples()});
    tracing::info!(
        reader_ms,
        decoder_ms,
        buffered_samples = ring.buffered_samples(),
        cached_complete,
        "decoder + ring startup ready"
    );

    Ok((
        DecoderSession {
            ring,
            cmd_tx,
            cancel,
            hls: hls_opt,
            join: Some(join),
        },
        resolved_dur_ms,
    ))
}

#[allow(clippy::too_many_arguments)]
fn run_decoder_loop(
    mut decoder: SymphoniaSource,
    ring: Arc<PcmRing>,
    cmd_rx: Receiver<DecoderCmd>,
    cancel: Arc<AtomicBool>,
    hls: Option<Arc<HlsSession>>,
    sample_rate: u32,
    channels: u16,
    mut analyzer: Option<LoudnessAnalyzer>,
    loudness_settings: Arc<AtomicLoudnessSettings>,
    db: Option<Database>,
    track_identity: Option<(String, String, String)>,
    seek_preroll_frames: u32,
    seek_fade_in_ms: u32,
) {
    let mut eof = false;
    let mut persisted_complete = false;
    while !cancel.load(Ordering::Acquire) {
        let cmd = if eof {
            match cmd_rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => break,
            }
        } else {
            cmd_rx.try_recv().ok()
        };

        if let Some(cmd) = cmd {
            match cmd {
                DecoderCmd::Stop => break,
                DecoderCmd::Seek(mut target_ms) => {
                    // Drain queued rapid seeks, keeping only the latest target.
                    while let Ok(next) = cmd_rx.try_recv() {
                        match next {
                            DecoderCmd::Stop => return,
                            DecoderCmd::Seek(ms) => target_ms = ms,
                        }
                    }

                    if let Some(a) = analyzer.as_mut() {
                        a.mark_seek();
                    }

                    let sample_pos =
                        (target_ms as u128 * sample_rate as u128 * channels as u128 / 1000) as u64;
                    ring.flush_with_fade(sample_pos, seek_fade_in_ms);
                    tracing::info!(
                        target_ms,
                        sample_pos,
                        buffered = ring.buffered_samples(),
                        "seek flushed"
                    );
                    eof = false;

                    if let Some(hls_session) = &hls {
                        let (seg_idx, intra_ms) = hls_session.seek_to_ms(target_ms);
                        let reader = Box::new(hls_session.reader_from_segment(seg_idx));
                        match SymphoniaSource::try_new_with_options(
                            reader,
                            None,
                            seek_preroll_frames,
                        ) {
                            Ok(mut new_dec) => {
                                let mut to_skip =
                                    (intra_ms as u128 * sample_rate as u128 * channels as u128
                                        / 1000) as usize;
                                to_skip -= to_skip % (channels as usize).max(1);
                                while to_skip > 0 && !cancel.load(Ordering::Acquire) {
                                    let Some(pkt) = new_dec.next_packet_samples() else {
                                        break;
                                    };
                                    if pkt.len() > to_skip {
                                        if !ring.push(&pkt[to_skip..]) {
                                            return;
                                        }
                                        to_skip = 0;
                                    } else {
                                        to_skip -= pkt.len();
                                    }
                                }
                                decoder = new_dec;
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, target_ms, "hls seek failed");
                                ring.set_eof();
                                eof = true;
                            }
                        }
                    } else if let Err(err) = decoder.try_seek(Duration::from_millis(target_ms)) {
                        tracing::warn!(error = %err, target_ms, "progressive seek failed");
                    }
                    continue;
                }
            }
        }

        if let Some(samples) = decoder.next_packet_samples() {
            if let Some(a) = analyzer.as_mut() {
                a.push_interleaved(samples);
                let settings = loudness_settings.load();
                if a.should_publish_estimate(settings) {
                    let snap = a.snapshot();
                    ring.set_loudness_estimate(
                        snap.integrated_lufs as f32,
                        snap.max_true_peak_dbtp as f32,
                        snap.active_secs as f32,
                        snap.is_complete,
                    );
                }
            }
            if !ring.push(samples) {
                break;
            }
        } else {
            tracing::info!(
                position_ms = decoder.position().as_millis() as u64,
                buffered = ring.buffered_samples(),
                "decoder input ended"
            );
            diagnostics::diagnostic!({"event": "decoder_input_ended",
                "read_errors": decoder.read_errors(), "decode_errors": decoder.decode_errors(),
                "recoveries": decoder.recoveries(),
                "position_ms": decoder.position().as_millis() as u64});
            if let Some(a) = analyzer.as_mut() {
                if !persisted_complete {
                    a.mark_complete();
                    let snap = a.snapshot();
                    if snap.integrated_lufs.is_finite() {
                        ring.set_loudness_estimate(
                            snap.integrated_lufs as f32,
                            snap.max_true_peak_dbtp as f32,
                            if snap.is_complete {
                                999.0
                            } else {
                                snap.active_secs as f32
                            },
                            snap.is_complete,
                        );
                        if let (Some(db_ref), Some((provider, tid, stream_ver))) =
                            (&db, &track_identity)
                        {
                            let rec_gain = compute_normalization_gain_db(
                                snap.integrated_lufs,
                                snap.max_true_peak_dbtp,
                                if snap.is_complete {
                                    999.0
                                } else {
                                    snap.active_secs
                                },
                                snap.is_complete,
                                AudioSettings::default(),
                            );
                            let _ = db_ref.upsert_loudness_cache(&LoudnessCacheEntry {
                                provider: provider.clone(),
                                track_id: tid.clone(),
                                stream_version: stream_ver.clone(),
                                algorithm_version: LOUDNESS_ALGORITHM_VERSION,
                                integrated_lufs: snap.integrated_lufs,
                                max_true_peak_dbtp: snap.max_true_peak_dbtp,
                                is_complete: snap.is_complete,
                                recommended_gain_db: rec_gain as f64,
                                analyzed_duration_ms: snap.analyzed_duration_ms,
                            });
                        }
                    }
                    persisted_complete = true;
                }
            }
            ring.set_eof();
            eof = true;
        }
    }

    // On early stop, persist partial estimate if we analyzed >= 5s sequentially.
    if !persisted_complete {
        if let Some(a) = analyzer.as_ref() {
            if a.analyzed_duration_ms() >= 5_000 {
                let snap = a.snapshot();
                if snap.integrated_lufs.is_finite() {
                    if let (Some(db_ref), Some((provider, tid, stream_ver))) =
                        (&db, &track_identity)
                    {
                        let rec_gain = compute_normalization_gain_db(
                            snap.integrated_lufs,
                            snap.max_true_peak_dbtp,
                            snap.active_secs,
                            false,
                            AudioSettings::default(),
                        );
                        let _ = db_ref.upsert_loudness_cache(&LoudnessCacheEntry {
                            provider: provider.clone(),
                            track_id: tid.clone(),
                            stream_version: stream_ver.clone(),
                            algorithm_version: LOUDNESS_ALGORITHM_VERSION,
                            integrated_lufs: snap.integrated_lufs,
                            max_true_peak_dbtp: snap.max_true_peak_dbtp,
                            is_complete: false,
                            recommended_gain_db: rec_gain as f64,
                            analyzed_duration_ms: snap.analyzed_duration_ms,
                        });
                    }
                }
            }
        }
    }
}

/** An HLS manifest is served as a playlist (`.m3u8`, `/playlist/`, or an
`-hls-` CDN host). Everything else is treated as a plain range-readable file. */
pub fn is_hls_url(url: &str) -> bool {
    if let Ok(parsed) = url::Url::parse(url) {
        let path = parsed.path();
        if path.ends_with(".m3u8") || path.contains("/playlist/") {
            return true;
        }
        if parsed.host_str().is_some_and(|host| host.contains("-hls-")) {
            return true;
        }
        return false;
    }
    url.ends_with(".m3u8") || url.contains("/playlist/")
}

#[cfg(test)]
mod tests {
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
}
