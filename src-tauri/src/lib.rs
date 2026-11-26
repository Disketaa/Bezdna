pub mod audio;
mod commands;
pub mod config;
mod db;
mod discovery;
pub mod error;
pub mod logging;
mod queue;
mod radio;
pub mod sources;

use std::sync::Arc;

use logging::LoggingGuard;
use sources::pot::PotProvider;
use sources::soundcloud::SoundCloudSource;
use sources::youtube::YoutubeSource;
use sources::{MusicSource, SourceKind};
use tauri::{Emitter, Manager};

pub struct AppState {
    pub engine: audio::AudioEngine,
    pub source: Box<dyn MusicSource>,
    pub http: reqwest::Client,
}

pub fn run() {
    let _logging = LoggingGuard::init();

    let config = config::Config::load();
    if let Err(err) = config.validate() {
        tracing::warn!(error = %err, "invalid configuration");
    }
    tracing::info!(path = ?config::Config::config_path(), "configuration loaded");

    tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            let state_fn: audio::StateFn = Arc::new(move |state| {
                let _ = handle.emit("player:state", state);
            });
            let engine = audio::AudioEngine::new(state_fn, config.proxy());
            let source: Box<dyn MusicSource> = match config.sources.primary {
                SourceKind::Youtube => {
                    let pot = if config.sources.pot.enabled {
                        let provider =
                            PotProvider::new(config.pot_server_dir(), config.sources.pot.port);
                        let task = provider.clone();
                        tauri::async_runtime::spawn(async move {
                            match task.ensure_ready().await {
                                Ok(()) => tracing::info!(port = task.port(), "po token provider ready"),
                                Err(err) => {
                                    tracing::warn!(error = %err, "po token provider unavailable")
                                }
                            }
                        });
                        Some(provider)
                    } else {
                        tracing::info!("po token provider disabled");
                        None
                    };
                    tracing::info!("primary source: youtube");
                    Box::new(YoutubeSource::new(
                        config.yt_dlp_path(),
                        config.proxy(),
                        config.sources.cookies_from_browser.clone(),
                        config.sources.cookies_file.clone(),
                        pot.clone(),
                    ))
                }
                SourceKind::SoundCloud => {
                    tracing::info!("primary source: soundcloud");
                    Box::new(SoundCloudSource::new(config.proxy()).unwrap_or_else(|err| {
                        tracing::error!(error = %err, "failed to init soundcloud source");
                        SoundCloudSource::new(None).expect("soundcloud source without proxy")
                    }))
                }
            };
            let mut http_builder = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15));
            if let Some(proxy_url) = config.proxy() {
                if let Ok(proxy) = reqwest::Proxy::all(&proxy_url) {
                    http_builder = http_builder.proxy(proxy);
                }
            }
            let http = http_builder.build().unwrap_or_else(|_| reqwest::Client::new());
            app.manage(AppState { engine, source, http });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::ping,
            commands::search,
            commands::fetch_image,
            commands::play_track,
            commands::player_play,
            commands::player_pause,
            commands::player_resume,
            commands::player_seek,
            commands::player_set_volume,
            commands::player_stop
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
