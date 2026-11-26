//! Manual verification of the audio engine on a real resolved URL.
//!
//! Usage:
//!   cargo run --example play_cli -- yt:<videoId> [durationSec]
//!   cargo run --example play_cli -- <direct-url> [durationSec]
//!
//! Set YTDLP_PROXY (or sources.proxy in config) where YouTube is blocked.

use std::sync::Arc;
use std::time::Duration;

use music_streamer_lib::audio::{AudioEngine, EngineCommand, PlayerState};
use music_streamer_lib::config::Config;
use music_streamer_lib::sources::pot::PotProvider;
use music_streamer_lib::sources::youtube::YoutubeSource;
use music_streamer_lib::sources::MusicSource;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let input = args.get(1).cloned().unwrap_or_default();
    if input.is_empty() {
        eprintln!("usage: play_cli <yt:id | url> [durationSec]");
        std::process::exit(2);
    }
    let duration_ms = args
        .get(2)
        .and_then(|value| value.parse::<u64>().ok())
        .map(|secs| secs * 1000)
        .unwrap_or(0);

    let config = Config::load();
    let proxy = config.proxy();

    let url = if let Some(id) = input.strip_prefix("yt:") {
        let pot = PotProvider::new(config.pot_server_dir(), config.sources.pot.port);
        if let Err(err) = pot.ensure_ready().await {
            eprintln!("po token provider unavailable: {err}");
        }
        let source = YoutubeSource::new(
            config.yt_dlp_path(),
            proxy.clone(),
            config.sources.cookies_from_browser.clone(),
            config.sources.cookies_file.clone(),
            Some(pot),
        );
        match source.resolve(&format!("yt:{id}")).await {
            Ok(info) => info.url,
            Err(err) => {
                eprintln!("resolve error: {err}");
                std::process::exit(1);
            }
        }
    } else {
        input
    };

    let engine = AudioEngine::new(
        Arc::new(|state: PlayerState| {
            println!(
                "[state] {:?} pos={}ms dur={}ms vol={}",
                state.status, state.position_ms, state.duration_ms, state.volume
            );
        }),
        proxy,
    );

    engine.send(EngineCommand::Play {
        url,
        duration_ms,
        is_hls: false,
    });
    std::thread::sleep(Duration::from_secs(8));
    engine.send(EngineCommand::SetVolume { volume: 0.5 });
    std::thread::sleep(Duration::from_secs(2));
    engine.send(EngineCommand::Seek {
        position_ms: 30_000,
    });
    std::thread::sleep(Duration::from_secs(3));
    engine.send(EngineCommand::Pause);
    std::thread::sleep(Duration::from_secs(1));
    engine.send(EngineCommand::Resume);
    std::thread::sleep(Duration::from_secs(2));
    engine.send(EngineCommand::Stop);
    std::thread::sleep(Duration::from_millis(300));
}
