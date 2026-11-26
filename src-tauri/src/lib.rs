pub mod audio;
mod commands;
pub mod config;
mod db;
mod discovery;
pub mod error;
pub mod http_pool;
pub mod logging;
mod queue;
mod radio;
pub mod sources;

use std::sync::Arc;

use audio::PrefetchSlot;
use http_pool::HttpPool;
use logging::LoggingGuard;
use sources::soundcloud::SoundCloudSource;
use sources::MusicSource;
use tauri::{Emitter, Manager};

pub struct AppState {
    pub engine: audio::AudioEngine,
    pub source: Box<dyn MusicSource>,
    pub pool: HttpPool,
    pub prefetch: Arc<PrefetchSlot>,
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
            let peaks_handle = app.handle().clone();
            let state_fn: audio::StateFn = Arc::new(move |state| {
                let _ = handle.emit("player:state", state);
            });
            let peaks_fn: audio::PeaksFn = Arc::new(move |peaks| {
                let _ = peaks_handle.emit("player:peaks", peaks);
            });
            let proxy = config.proxy();
            let pool = HttpPool::new(proxy.as_deref()).unwrap_or_else(|err| {
                tracing::error!(error = %err, "failed to init pooled http client with proxy");
                HttpPool::new(None).expect("http pool without proxy")
            });
            let engine = audio::AudioEngine::new(state_fn, peaks_fn, pool.clone());
            tracing::info!("primary source: soundcloud");
            let source: Box<dyn MusicSource> = Box::new(SoundCloudSource::from_pool(&pool));
            let prefetch = PrefetchSlot::new();
            app.manage(AppState {
                engine,
                source,
                pool,
                prefetch,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::search,
            commands::fetch_image,
            commands::play_track,
            commands::prefetch_track,
            commands::player_pause,
            commands::player_resume,
            commands::player_seek,
            commands::player_set_volume,
            commands::player_stop,
            commands::toggle_fullscreen
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
