/*! Symphonia-based decoder source implementing rodio's `Source` and `try_seek`. */

use std::num::{NonZeroU16, NonZeroU32};
use std::sync::Arc;
use std::time::Duration;

use rodio::source::SeekError;
use rodio::Source;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::Decoder;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::{Error as SymphoniaError, SeekErrorKind};
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::TimeBase;
use symphonia::default::{get_codecs, get_probe};

use crate::error::AppError;

/** Default pre-roll used when no explicit configuration is supplied. */
pub const DEFAULT_SEEK_PREROLL_FRAMES: u32 = 2;
/** Nominal MP3 frame size in samples (MPEG-1 Layer III granule pair). */
const MP3_FRAME_SAMPLES: u64 = 1152;
/** Bounded retries for a recoverable read/network error before giving up. */
const MAX_READ_RETRIES: u32 = 3;
const READ_RETRY_SLEEP: Duration = Duration::from_millis(100);

pub struct SymphoniaSource {
    format: Box<dyn symphonia::core::formats::FormatReader>,
    decoder: Box<dyn Decoder>,
    current: Vec<f32>,
    cursor: usize,
    channels: NonZeroU16,
    sample_rate: NonZeroU32,
    total: Option<Duration>,
    track_id: u32,
    seek_preroll_frames: u32,
    time_base: Option<TimeBase>,
    position: Duration,
    read_errors: u64,
    decode_errors: u64,
    recoveries: u64,
}

impl SymphoniaSource {
    pub fn try_new(reader: Box<dyn symphonia::core::io::MediaSource>) -> Result<Self, AppError> {
        Self::try_new_with_hint(reader, None)
    }

    pub fn try_new_with_hint(
        reader: Box<dyn symphonia::core::io::MediaSource>,
        mime_hint: Option<&str>,
    ) -> Result<Self, AppError> {
        Self::try_new_with_options(reader, mime_hint, DEFAULT_SEEK_PREROLL_FRAMES)
    }

    /** `seek_preroll_frames` extra MP3 frames are decoded before the seek target
    and discarded, so the first emitted sample is a clean frame boundary. */
    pub fn try_new_with_options(
        reader: Box<dyn symphonia::core::io::MediaSource>,
        mime_hint: Option<&str>,
        seek_preroll_frames: u32,
    ) -> Result<Self, AppError> {
        let mss = MediaSourceStream::new(reader, Default::default());
        let mut hint = Hint::new();
        if let Some(mime) = mime_hint.and_then(|m| m.split(';').next()).map(str::trim) {
            if !mime.is_empty() {
                hint.mime_type(mime);
            }
        }
        let probe = get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .map_err(|err| AppError::Audio(format!("probe: {err}")))?;
        let format = probe.format;

        let track = format
            .default_track()
            .ok_or_else(|| AppError::Audio("no default track".to_string()))?;
        let track_id = track.id;
        let total = track
            .codec_params
            .time_base
            .zip(track.codec_params.n_frames)
            .map(|(tb, frames)| Duration::from(tb.calc_time(frames)))
            .filter(|d| !d.is_zero());
        let decoder = get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .map_err(|err| AppError::Audio(format!("decoder: {err}")))?;
        let time_base = track.codec_params.time_base;

        let mut source = Self {
            format,
            decoder,
            current: Vec::new(),
            cursor: 0,
            channels: NonZeroU16::MIN,
            sample_rate: NonZeroU32::MIN,
            total,
            track_id,
            seek_preroll_frames,
            time_base,
            position: Duration::ZERO,
            read_errors: 0,
            decode_errors: 0,
            recoveries: 0,
        };

        if !source.fill() {
            return Err(AppError::Audio(
                "failed to decode first audio packet".to_string(),
            ));
        }

        Ok(source)
    }

    /** Decode the next audio packet into `self.current` and return a slice of interleaved samples. */
    pub fn next_packet_samples(&mut self) -> Option<&[f32]> {
        if self.cursor < self.current.len() {
            let start = self.cursor;
            self.cursor = self.current.len();
            return Some(&self.current[start..]);
        }
        if self.fill() {
            self.cursor = self.current.len();
            return Some(&self.current);
        }
        None
    }

    pub fn read_errors(&self) -> u64 {
        self.read_errors
    }

    pub fn decode_errors(&self) -> u64 {
        self.decode_errors
    }

    pub fn recoveries(&self) -> u64 {
        self.recoveries
    }

    pub fn position(&self) -> Duration {
        self.position
    }

    /** Re-open the stream at the current position after a transport error. Returns
    `false` when the position is unknown or the demuxer refuses to seek. */
    fn reconnect(&mut self) -> bool {
        if self.time_base.is_none() {
            return false;
        }
        let pos: symphonia::core::units::Time = self.position.into();
        match self.format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time: pos,
                track_id: Some(self.track_id),
            },
        ) {
            Ok(_) => {
                self.decoder.reset();
                self.current.clear();
                self.cursor = 0;
                self.recoveries += 1;
                true
            }
            Err(_) => false,
        }
    }

    fn fill(&mut self) -> bool {
        let mut attempts = 0u32;
        loop {
            let packet = match self.format.next_packet() {
                Ok(packet) => packet,
                Err(SymphoniaError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    // Clean end of stream.
                    return false;
                }
                Err(err) => {
                    /* Network/read failure or demux error: retry with a bounded
                    reconnect instead of silently ending the track. */
                    self.read_errors += 1;
                    let kind = match &err {
                        SymphoniaError::IoError(io) => format!("io:{:?}", io.kind()),
                        other => format!("{other:?}").chars().take(48).collect::<String>(),
                    };
                    super::diagnostics::diagnostic!({"event": "input_error",
                        "kind": kind, "position_ms": self.position.as_millis() as u64,
                        "attempt": attempts, "recoveries": self.recoveries});
                    if attempts < MAX_READ_RETRIES {
                        attempts += 1;
                        std::thread::sleep(READ_RETRY_SLEEP);
                        if self.reconnect() {
                            continue;
                        }
                    }
                    return false;
                }
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            let audio = match self.decoder.decode(&packet) {
                Ok(audio) => audio,
                Err(err) => {
                    self.decode_errors += 1;
                    super::diagnostics::diagnostic!({"event": "decode_error",
                        "kind": format!("{err:?}").chars().take(48).collect::<String>(),
                        "position_ms": self.position.as_millis() as u64});
                    continue;
                }
            };
            let spec = *audio.spec();
            let frames = audio.capacity() as u64;
            self.channels =
                NonZeroU16::new(spec.channels.count() as u16).unwrap_or(NonZeroU16::MIN);
            self.sample_rate = NonZeroU32::new(spec.rate).unwrap_or(NonZeroU32::MIN);
            if let Some(tb) = self.time_base {
                self.position += Duration::from(tb.calc_time(frames));
            }
            let mut buffer = SampleBuffer::<f32>::new(frames, spec);
            buffer.copy_interleaved_ref(audio);
            self.current = buffer.samples().to_vec();
            self.cursor = 0;
            return true;
        }
    }
}

impl Iterator for SymphoniaSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        loop {
            if self.cursor < self.current.len() {
                let sample = self.current[self.cursor];
                self.cursor += 1;
                return Some(sample);
            }
            if !self.fill() {
                return None;
            }
        }
    }
}

impl Source for SymphoniaSource {
    fn current_span_len(&self) -> Option<usize> {
        Some(self.current.len() - self.cursor)
    }

    fn channels(&self) -> NonZeroU16 {
        self.channels
    }

    fn sample_rate(&self) -> NonZeroU32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.total
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        let target = match self.total {
            Some(total) if pos > total => total,
            _ => pos,
        };
        let active_channel = self.cursor % self.channels.get() as usize;
        self.position = target;
        tracing::info!(
            target_ms = target.as_millis() as u64,
            preroll_frames = self.seek_preroll_frames,
            "symphonia seek"
        );

        /* Start decoding a little before the target so the first emitted sample is
        a clean frame boundary rather than a mid-frame fragment. */
        let sample_rate = self.sample_rate.get().max(1) as u64;
        let preroll = Duration::from_secs_f64(
            (self.seek_preroll_frames as u64 * MP3_FRAME_SAMPLES) as f64 / sample_rate as f64,
        );
        let seek_target = target.saturating_sub(preroll);

        let seeked = match self.format.seek(
            SeekMode::Coarse,
            SeekTo::Time {
                time: seek_target.into(),
                track_id: Some(self.track_id),
            },
        ) {
            Ok(seeked) => seeked,
            Err(SymphoniaError::SeekError(SeekErrorKind::Unseekable)) => {
                // MP3 without Xing/VBRI frame count cannot coarse-seek; fall back to accurate.
                self.format
                    .seek(
                        SeekMode::Accurate,
                        SeekTo::Time {
                            time: seek_target.into(),
                            track_id: Some(self.track_id),
                        },
                    )
                    .map_err(map_seek_error)?
            }
            Err(err) => return Err(map_seek_error(err)),
        };

        self.decoder.reset();
        self.current.clear();
        self.cursor = 0;

        /* Discard everything decoded before the requested target, regardless of
        whether the seek was coarse or accurate. */
        if let Some(tb) = self.decoder.codec_params().time_base {
            let target_ts = tb.calc_timestamp(target.into());
            let delta = Duration::from(tb.calc_time(target_ts.saturating_sub(seeked.actual_ts)));
            let channels = self.channels.get() as usize;
            let mut samples_to_skip =
                (delta.as_secs_f64() * self.sample_rate.get() as f64 * channels as f64).ceil()
                    as usize;
            samples_to_skip -= samples_to_skip % channels;
            for _ in 0..samples_to_skip {
                if self.next().is_none() {
                    break;
                }
            }
        }

        if self.cursor >= self.current.len() {
            let _ = self.fill();
        }
        for _ in 0..active_channel {
            if self.next().is_none() {
                break;
            }
        }

        Ok(())
    }
}

fn map_seek_error(err: SymphoniaError) -> SeekError {
    match err {
        SymphoniaError::SeekError(SeekErrorKind::ForwardOnly) => SeekError::NotSupported {
            underlying_source: "SymphoniaSource",
        },
        other => SeekError::Other(Arc::new(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn make_wav(sample_rate: u32, num_samples: usize) -> Vec<u8> {
        let data_len = (num_samples * 2) as u32;
        let mut out = Vec::with_capacity(44 + data_len as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        // WAV format identifier and channel count for mono PCM.
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..num_samples {
            let sample = (i % i16::MAX as usize) as i16;
            out.extend_from_slice(&sample.to_le_bytes());
        }
        out
    }

    #[test]
    fn try_seek_moves_position_and_keeps_samples() {
        // Two seconds at 8 kHz.
        let wav = make_wav(8000, 16000);
        let mut src = SymphoniaSource::try_new(Box::new(Cursor::new(wav))).unwrap();
        assert_eq!(src.sample_rate().get(), 8000);
        assert_eq!(src.channels().get(), 1);
        src.try_seek(Duration::from_secs(1)).unwrap();
        let s1 = src.next().expect("sample after 1s seek");
        assert!(s1 > 0.20, "expected sample near 1s (~0.244), got {s1}");
        src.try_seek(Duration::from_millis(250)).unwrap();
        let s2 = src.next().expect("sample after 250ms seek");
        assert!(
            s2 < 0.10 && s2 < s1,
            "expected sample near 250ms (~0.061) < {s1}, got {s2}"
        );
    }

    #[test]
    fn truncated_stream_is_clean_eof_not_read_error() {
        let wav = make_wav(8000, 16000);
        let truncated = &wav[..wav.len() - 100];
        let mut src = SymphoniaSource::try_new(Box::new(Cursor::new(truncated.to_vec()))).unwrap();
        let mut emitted = 0;
        while src.next().is_some() {
            emitted += 1;
            if emitted > 200_000 {
                break;
            }
        }
        assert_eq!(
            src.read_errors(),
            0,
            "clean EOF must not count as read error"
        );
        assert_eq!(src.decode_errors(), 0);
    }

    #[test]
    fn seek_with_preroll_emits_samples_after_target() {
        let wav = make_wav(8000, 16000);
        let mut src =
            SymphoniaSource::try_new_with_options(Box::new(Cursor::new(wav)), None, 2).unwrap();
        src.try_seek(Duration::from_secs(1)).unwrap();
        // Pre-roll must not swallow the whole stream: samples keep flowing.
        let mut emitted = 0;
        for _ in 0..800 {
            if src.next().is_some() {
                emitted += 1;
            }
        }
        assert!(emitted > 0, "seek with pre-roll produced no samples");
    }
}
