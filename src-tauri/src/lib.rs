pub mod audio;
mod commands;
pub mod config;
mod db;
mod discovery;
pub mod error;
mod logging;
mod queue;
mod radio;
pub mod sources;

use std::sync::Arc;

use logging::LoggingGuard;
use tauri::{Emitter, Manager};

pub struct AppState {
    pub engine: audio::AudioEngine,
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
            app.manage(AppState {
                engine: audio::AudioEngine::new(state_fn, config.proxy()),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::ping,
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
