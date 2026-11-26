//! Audio engine: a dedicated thread driven by a command channel.
//!
//! Playback reads the resolved URL over HTTP Range requests (see
//! [`http_reader`]) and decodes with rodio's Symphonia-based `Decoder`.
//! State is pushed to the UI through a callback at up to 4 Hz.

pub mod hls_reader;
pub mod http_reader;
pub mod symphonia_source;

use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rodio::stream::{DeviceSinkBuilder, MixerDeviceSink};
use rodio::{Player, Source};
use serde::Serialize;

use crate::error::AppError;
use hls_reader::HlsReader;
use http_reader::HttpRangeReader;
use symphonia_source::SymphoniaSource;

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
    Play {
        url: String,
        duration_ms: u64,
        is_hls: bool,
    },
    Pause,
    Resume,
    Seek {
        position_ms: u64,
    },
    SetVolume {
        volume: f32,
    },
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
    is_hls: bool,
    duration_ms: u64,
    volume: f32,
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
            is_hls: false,
            duration_ms: 0,
            volume: 1.0,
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
        match self.status {
            PlaybackStatus::Idle | PlaybackStatus::Loading => 0,
            PlaybackStatus::Ended => self.duration_ms,
            PlaybackStatus::Playing | PlaybackStatus::Paused | PlaybackStatus::Error(_) => {
                let pos = self
                    .player
                    .as_ref()
                    .map(|p| p.get_pos().as_millis() as u64)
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

    fn build_decoder(&self) -> Result<SymphoniaSource, AppError> {
        let reader = open_reader(&self.url, self.is_hls, self.proxy.clone())?;
        SymphoniaSource::try_new(reader)
    }

    fn start_playback(&mut self, state_fn: &StateFn) {
        self.status = PlaybackStatus::Loading;
        self.emit(state_fn);

        if let Err(err) = self.ensure_stream() {
            self.status = PlaybackStatus::Error(err.to_string());
            self.emit(state_fn);
            return;
        }

        let player = match self.stream.as_ref() {
            Some(stream) => Player::connect_new(stream.mixer()),
            None => {
                self.status = PlaybackStatus::Error("audio stream unavailable".to_string());
                self.emit(state_fn);
                return;
            }
        };

        match self.build_decoder() {
            Ok(decoder) => {
                if self.duration_ms == 0 {
                    if let Some(dur) = decoder.total_duration() {
                        self.duration_ms = dur.as_millis() as u64;
                    }
                }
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
            EngineCommand::Play {
                url,
                duration_ms,
                is_hls,
            } => {
                self.stop_internal();
                self.url = url;
                self.duration_ms = duration_ms;
                self.is_hls = is_hls;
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
        let target_ms = if self.duration_ms > 0 {
            position_ms.min(self.duration_ms)
        } else {
            position_ms
        };
        let target = Duration::from_millis(target_ms);

        if self.status == PlaybackStatus::Ended || player.empty() {
            match self.build_decoder() {
                Ok(mut decoder) => {
                    if let Err(err) = decoder.try_seek(target) {
                        tracing::warn!(error = %err, position_ms = target_ms, "seek failed");
                    }
                    player.set_volume(self.volume);
                    player.append(decoder);
                    player.play();
                    self.status = PlaybackStatus::Playing;
                }
                Err(err) => self.status = PlaybackStatus::Error(err.to_string()),
            }
        } else if let Err(err) = player.try_seek(target) {
            tracing::warn!(error = %err, position_ms = target_ms, "seek failed");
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
    }
}

/// An HLS manifest is served as a playlist (`.m3u8`, `/playlist/`, or an
/// `-hls-` CDN host). Everything else is treated as a plain range-readable file.
pub(crate) fn is_hls_url(url: &str) -> bool {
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

/// Open a reader from the start of the stream, choosing HLS or plain HTTP.
fn open_reader(
    url: &str,
    is_hls: bool,
    proxy: Option<String>,
) -> Result<Box<dyn symphonia::core::io::MediaSource>, AppError> {
    let bytes_read = Arc::new(AtomicU64::new(0));
    if is_hls || is_hls_url(url) {
        Ok(Box::new(HlsReader::new(
            url.to_string(),
            bytes_read,
            proxy,
        )?))
    } else {
        Ok(Box::new(HttpRangeReader::new(
            url.to_string(),
            bytes_read,
            proxy,
        )?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hls_url_detection_handles_query_strings_and_hosts() {
        assert!(is_hls_url(
            "https://playback.media-streaming.soundcloud.cloud/aac_96k/x.m3u8?Policy=abc&Signature=xyz"
        ));
        assert!(is_hls_url("https://cf-hls-media.sndcdn.com/media/0/10/seg"));
        assert!(is_hls_url("https://example.com/playlist/track.json?x=1"));
        assert!(!is_hls_url("https://cf-media.sndcdn.com/track.mp3?Policy=abc"));
    }
}
