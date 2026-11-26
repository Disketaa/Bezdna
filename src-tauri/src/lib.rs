mod audio;
mod commands;
pub mod config;
mod db;
mod discovery;
pub mod error;
mod logging;
mod queue;
mod radio;
pub mod sources;

use logging::LoggingGuard;

pub fn run() {
    let _logging = LoggingGuard::init();

    let config = config::Config::load();
    if let Err(err) = config.validate() {
        tracing::warn!(error = %err, "invalid configuration");
    }
    tracing::info!(path = ?config::Config::config_path(), "configuration loaded");

    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![commands::ping])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
