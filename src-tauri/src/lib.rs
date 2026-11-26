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
use sources::soundcloud::SoundCloudSource;
use sources::MusicSource;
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
            tracing::info!("primary source: soundcloud");
            let source: Box<dyn MusicSource> =
                Box::new(SoundCloudSource::new(config.proxy()).unwrap_or_else(|err| {
                    tracing::error!(error = %err, "failed to init soundcloud source");
                    SoundCloudSource::new(None).expect("soundcloud source without proxy")
                }));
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
            commands::search,
            commands::fetch_image,
            commands::play_track,
            commands::player_pause,
            commands::player_resume,
            commands::player_seek,
            commands::player_set_volume,
            commands::player_stop
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
