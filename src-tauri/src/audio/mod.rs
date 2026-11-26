//! Audio engine: a dedicated thread driven by a command channel.
//!
//! Playback reads the resolved URL over HTTP Range requests (see
//! [`http_reader`]) and decodes with rodio's Symphonia-based `Decoder`.
//! State is pushed to the UI through a callback at up to 4 Hz.

pub mod http_reader;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rodio::stream::{DeviceSinkBuilder, MixerDeviceSink};
use rodio::{Decoder, Player};
use serde::Serialize;

use crate::error::AppError;
use http_reader::HttpRangeReader;

const TICK: Duration = Duration::from_millis(250);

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
}

pub type StateFn = Arc<dyn Fn(PlayerState) + Send + Sync>;

#[derive(Debug)]
pub enum EngineCommand {
    Play { url: String, duration_ms: u64 },
    Pause,
    Resume,
    Seek { position_ms: u64 },
    SetVolume { volume: f32 },
    Stop,
}

pub struct AudioEngine {
    tx: Sender<EngineCommand>,
}

impl AudioEngine {
    pub fn new(state_fn: StateFn, proxy: Option<String>) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        if let Err(err) = thread::Builder::new()
            .name("audio-engine".to_string())
            .spawn(move || run_engine(rx, state_fn, proxy))
        {
            tracing::error!(error = %err, "failed to spawn audio engine thread");
        }
        Self { tx }
    }

    pub fn send(&self, command: EngineCommand) {
        let _ = self.tx.send(command);
    }
}

fn run_engine(rx: Receiver<EngineCommand>, state_fn: StateFn, proxy: Option<String>) {
    let mut engine = EngineState::new(proxy);
    loop {
        match rx.recv_timeout(TICK) {
            Ok(command) => engine.handle(command, &state_fn),
            Err(RecvTimeoutError::Timeout) => engine.tick(&state_fn),
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

struct EngineState {
    stream: Option<MixerDeviceSink>,
    player: Option<Player>,
    url: String,
    duration_ms: u64,
    total: u64,
    volume: f32,
    bytes_read: Arc<AtomicU64>,
    status: PlaybackStatus,
    last_emit: Instant,
    proxy: Option<String>,
}

impl EngineState {
    fn new(proxy: Option<String>) -> Self {
        Self {
            stream: None,
            player: None,
            url: String::new(),
            duration_ms: 0,
            total: 0,
            volume: 1.0,
            bytes_read: Arc::new(AtomicU64::new(0)),
            status: PlaybackStatus::Idle,
            last_emit: Instant::now(),
            proxy,
        }
    }

    fn emit(&mut self, state_fn: &StateFn) {
        let state = PlayerState {
            status: self.status.clone(),
            position_ms: self.position_ms(),
            duration_ms: self.duration_ms,
            volume: self.volume,
        };
        self.last_emit = Instant::now();
        state_fn(state);
    }

    fn position_ms(&self) -> u64 {
        if self.total == 0 || self.duration_ms == 0 {
            return 0;
        }
        let read = self.bytes_read.load(Ordering::Relaxed).min(self.total);
        (read as u128 * self.duration_ms as u128 / self.total as u128) as u64
    }

    fn byte_offset(&self, position_ms: u64) -> u64 {
        if self.total == 0 || self.duration_ms == 0 {
            return 0;
        }
        (position_ms as u128 * self.total as u128 / self.duration_ms as u128) as u64
    }

    fn ensure_stream(&mut self) -> Result<(), AppError> {
        if self.stream.is_none() {
            let sink = DeviceSinkBuilder::open_default_sink()
                .map_err(|err| AppError::Audio(format!("no audio device: {err}")))?;
            self.stream = Some(sink);
        }
        Ok(())
    }

    fn build_decoder(&self, start: u64) -> Result<Decoder<HttpRangeReader>, AppError> {
        let reader = HttpRangeReader::new_at(
            self.url.clone(),
            start,
            self.bytes_read.clone(),
            self.proxy.clone(),
        )?;
        Decoder::new(reader).map_err(|err| AppError::Audio(format!("decode: {err}")))
    }

    fn start_playback(&mut self, state_fn: &StateFn) {
        self.status = PlaybackStatus::Loading;
        self.emit(state_fn);

        if let Err(err) = self.ensure_stream() {
            self.status = PlaybackStatus::Error(err.to_string());
            self.emit(state_fn);
            return;
        }

        self.total = HttpRangeReader::new(
            self.url.clone(),
            self.bytes_read.clone(),
            self.proxy.clone(),
        )
        .map(|reader| reader.total())
        .unwrap_or(0);
        self.bytes_read.store(0, Ordering::Relaxed);

        let player = match self.stream.as_ref() {
            Some(stream) => Player::connect_new(stream.mixer()),
            None => {
                self.status = PlaybackStatus::Error("audio stream unavailable".to_string());
                self.emit(state_fn);
                return;
            }
        };

        match self.build_decoder(0) {
            Ok(decoder) => {
                player.set_volume(self.volume);
                player.append(decoder);
                self.player = Some(player);
                self.status = PlaybackStatus::Playing;
            }
            Err(err) => self.status = PlaybackStatus::Error(err.to_string()),
        }
        self.emit(state_fn);
    }

    fn handle(&mut self, command: EngineCommand, state_fn: &StateFn) {
        match command {
            EngineCommand::Play { url, duration_ms } => {
                self.stop_internal();
                self.url = url;
                self.duration_ms = duration_ms;
                self.start_playback(state_fn);
            }
            EngineCommand::Pause => {
                if let Some(player) = &self.player {
                    player.pause();
                    if self.status == PlaybackStatus::Playing {
                        self.status = PlaybackStatus::Paused;
                        self.emit(state_fn);
                    }
                }
            }
            EngineCommand::Resume => {
                if let Some(player) = &self.player {
                    player.play();
                    if self.status == PlaybackStatus::Paused {
                        self.status = PlaybackStatus::Playing;
                        self.emit(state_fn);
                    }
                }
            }
            EngineCommand::Seek { position_ms } => {
                self.seek(position_ms, state_fn);
            }
            EngineCommand::SetVolume { volume } => {
                self.volume = volume.clamp(0.0, 1.0);
                if let Some(player) = &self.player {
                    player.set_volume(self.volume);
                }
                self.emit(state_fn);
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
        let start = self.byte_offset(position_ms);
        self.bytes_read.store(start, Ordering::Relaxed);
        player.clear();
        match self.build_decoder(start) {
            Ok(decoder) => {
                player.append(decoder);
                if self.status == PlaybackStatus::Ended {
                    self.status = PlaybackStatus::Playing;
                }
            }
            Err(err) => self.status = PlaybackStatus::Error(err.to_string()),
        }
        self.emit(state_fn);
    }

    fn tick(&mut self, state_fn: &StateFn) {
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

    fn stop_internal(&mut self) {
        if let Some(player) = &self.player {
            player.clear();
        }
        self.player = None;
        self.bytes_read.store(0, Ordering::Relaxed);
    }
}
