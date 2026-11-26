//! End-to-end verification: resolve a SoundCloud track and decode it through
//! the real HlsReader + SymphoniaSource path (the same code the app uses).
//!
//! Usage: cargo run --example sc_verify -- <proxy|"none"> <track_id>
//!
//! The blocking reader is created on a separate thread (like the audio engine),
//! so reqwest::blocking never runs inside the async runtime.

use music_streamer_lib::audio::hls_reader::HlsReader;
use music_streamer_lib::audio::http_reader::HttpRangeReader;
use music_streamer_lib::audio::symphonia_source::SymphoniaSource;
use music_streamer_lib::sources::soundcloud::SoundCloudSource;
use music_streamer_lib::sources::MusicSource;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let proxy = args.get(1).cloned().filter(|s| s != "none" && !s.is_empty());
    let track_id = args
        .get(2)
        .cloned()
        .unwrap_or_else(|| "sc:2420834343".to_string());

    // Resolve inside a tokio runtime, then drop it before blocking decode.
    let info = {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            let source = SoundCloudSource::new(proxy.clone()).expect("source");
            println!("resolving {track_id} ...");
            source.resolve(&track_id).await
        })
    };

    let info = match info {
        Ok(info) => info,
        Err(e) => {
            println!("RESOLVE_ERROR: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "mime={} url_len={} expires={}",
        info.mime,
        info.url.len(),
        info.expires_at
    );
    let is_hls =
        info.url.ends_with(".m3u8") || info.url.contains("/playlist/") || info.mime == "audio/mpegurl";
    println!("is_hls={is_hls}");

    // Decode on a dedicated thread (mirrors the audio engine).
    let handle = std::thread::spawn(move || {
        let bytes_read = Arc::new(AtomicU64::new(0));
        let reader: Box<dyn symphonia::core::io::MediaSource> = if is_hls {
            let r = HlsReader::new(info.url.clone(), bytes_read.clone(), proxy.clone())
                .expect("hls reader");
            println!("hls total_bytes={}", r.total());
            Box::new(r)
        } else {
            Box::new(
                HttpRangeReader::new(info.url.clone(), bytes_read.clone(), proxy.clone())
                    .expect("http reader"),
            )
        };
        match SymphoniaSource::try_new(reader) {
            Ok(decoded) => {
                let samples = decoded.take(200_000).count();
                println!("DECODE_OK samples={samples}");
            }
            Err(e) => {
                println!("DECODE_ERROR: {e}");
                std::process::exit(2);
            }
        }
    });
    let _ = handle.join();
}