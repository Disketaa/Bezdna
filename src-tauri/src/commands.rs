use tauri::State;

use crate::audio::EngineCommand;
use crate::error::AppError;
use crate::AppState;

#[tauri::command]
pub fn ping() -> Result<String, AppError> {
    Ok("pong".to_string())
}

#[tauri::command]
pub fn player_play(state: State<AppState>, url: String, duration_ms: u64) {
    state.engine.send(EngineCommand::Play { url, duration_ms });
}

#[tauri::command]
pub fn player_pause(state: State<AppState>) {
    state.engine.send(EngineCommand::Pause);
}

#[tauri::command]
pub fn player_resume(state: State<AppState>) {
    state.engine.send(EngineCommand::Resume);
}

#[tauri::command]
pub fn player_seek(state: State<AppState>, position_ms: u64) {
    state.engine.send(EngineCommand::Seek { position_ms });
}

#[tauri::command]
pub fn player_set_volume(state: State<AppState>, volume: f32) {
    state.engine.send(EngineCommand::SetVolume { volume });
}

#[tauri::command]
pub fn player_stop(state: State<AppState>) {
    state.engine.send(EngineCommand::Stop);
}
