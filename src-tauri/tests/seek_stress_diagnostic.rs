//! Ignored live diagnostic: 20 seeks per track on three Yandex tracks, counting
//! Symphonia warnings emitted in the first two seconds after each seek.
//!
//! Run with:
//! `cargo test --manifest-path src-tauri/Cargo.toml --test seek_stress_diagnostic -- --ignored --nocapture`
//!
//! Requires Yandex credentials and network access. Prints a per-track table of
//! warning counts; it never prints URLs or tokens.

use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use music_streamer_lib::audio::ring_buffer::RingOutputSource;
use music_streamer_lib::audio::start_decoder_session;
use music_streamer_lib::config::Config;
use music_streamer_lib::http_pool::HttpPool;
use music_streamer_lib::sources::yandex::YandexSource;
use music_streamer_lib::sources::MusicSource;
use rodio::Source;

#[derive(Clone)]
struct CountingWriter(Arc<AtomicUsize>);

impl Write for CountingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Ok(text) = std::str::from_utf8(buf) {
            if text.contains("underflow") || text.contains("invalid main_data_begin") {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl tracing_subscriber::fmt::MakeWriter<'_> for CountingWriter {
    type Writer = CountingWriter;

    fn make_writer(&self) -> Self::Writer {
        self.clone()
    }
}

#[test]
#[ignore = "requires Yandex Music credentials and network access"]
fn seek_stress_counts_symphonia_warnings() {
    let warnings = Arc::new(AtomicUsize::new(0));
    let writer = CountingWriter(warnings.clone());
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_writer(writer)
        .with_ansi(false)
        .try_init();

    let config = Config::load();
    let pool = HttpPool::new(config.proxy().as_deref()).expect("http pool");
    let source = YandexSource::new().expect("yandex source");

    println!("track | seeks | warnings_first_2s");
    for title in ["Lose Yourself", "Rap God", "Not Afraid"] {
        let tracks = pool
            .runtime()
            .block_on(source.search(&format!("Eminem {title}"), 1))
            .expect("search");
        let Some(track) = tracks.into_iter().find(|t| {
            t.title.eq_ignore_ascii_case(title)
                && t.artist
                    .split(',')
                    .any(|a| a.trim().eq_ignore_ascii_case("Eminem"))
        }) else {
            println!("{title} | no exact match");
            continue;
        };
        let info = pool
            .runtime()
            .block_on(source.resolve(&track.id))
            .expect("resolve");
        let hls = info.mime == "audio/mpegurl" || music_streamer_lib::audio::is_hls_url(&info.url);
        let (mut session, duration_ms) =
            start_decoder_session(pool.clone(), info.url, hls, None, track.duration_ms)
                .expect("decoder session");

        let mut output = RingOutputSource::new(session.ring.clone());
        let rate = output.sample_rate().get() as usize * output.channels().get() as usize;
        let mut track_warnings = 0usize;
        for i in 0..20 {
            let target = (duration_ms / 21) * (i + 1);
            let before = warnings.load(Ordering::Relaxed);
            session.seek(target);
            // Consume roughly two seconds of audio in real time.
            let start = std::time::Instant::now();
            let max_samples = rate * 2;
            let mut consumed = 0usize;
            while consumed < max_samples {
                let target_samples =
                    ((start.elapsed().as_secs_f64() * rate as f64) as usize).min(max_samples);
                while consumed < target_samples {
                    if output.next().is_none() {
                        break;
                    }
                    consumed += 1;
                }
                if consumed < target_samples {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            track_warnings += warnings.load(Ordering::Relaxed) - before;
        }
        println!("{title} | 20 | {track_warnings}");
        session.stop();
    }
}
