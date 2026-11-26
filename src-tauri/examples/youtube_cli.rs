//! CLI helper for manual verification of the YouTube source.
//!
//! Usage:
//!   cargo run --example youtube_cli -- search "<query>" [limit]
//!   cargo run --example youtube_cli -- resolve yt:<videoId>

use music_streamer_lib::config::Config;
use music_streamer_lib::sources::pot::PotProvider;
use music_streamer_lib::sources::youtube::YoutubeSource;
use music_streamer_lib::sources::MusicSource;

#[tokio::main]
async fn main() {
    let _logging = music_streamer_lib::logging::LoggingGuard::init();
    let args: Vec<String> = std::env::args().collect();
    let config = Config::load();
    let pot = PotProvider::new(config.pot_server_dir(), config.sources.pot.port);
    if let Err(err) = pot.ensure_ready().await {
        eprintln!("po token provider unavailable: {err}");
    }
    let source = YoutubeSource::new(
        config.yt_dlp_path(),
        config.proxy(),
        config.sources.cookies_from_browser.clone(),
        config.sources.cookies_file.clone(),
        Some(pot),
    );

    match args.get(1).map(String::as_str) {
        Some("search") => {
            let query = args.get(2).map(String::as_str).unwrap_or("");
            let limit = args
                .get(3)
                .and_then(|value| value.parse().ok())
                .unwrap_or(10);
            match source.search(query, limit).await {
                Ok(tracks) => {
                    for track in tracks {
                        println!(
                            "{} | {} - {} | {}ms",
                            track.id, track.artist, track.title, track.duration_ms
                        );
                    }
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    std::process::exit(1);
                }
            }
        }
        Some("resolve") => {
            let id = args.get(2).map(String::as_str).unwrap_or("");
            match source.resolve(id).await {
                Ok(info) => {
                    println!("url: {}", info.url);
                    println!("expires_at: {}", info.expires_at);
                    println!("mime: {}", info.mime);
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    std::process::exit(1);
                }
            }
        }
        _ => {
            eprintln!("usage: youtube_cli <search <query> [limit] | resolve <yt:id>>");
            std::process::exit(2);
        }
    }
}
