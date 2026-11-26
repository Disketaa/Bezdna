use tauri::State;

use crate::audio::EngineCommand;
use crate::error::AppError;
use crate::sources::Track;
use crate::AppState;

#[tauri::command]
pub fn ping() -> Result<String, AppError> {
    Ok("pong".to_string())
}

#[tauri::command]
pub async fn search(
    state: State<'_, AppState>,
    query: String,
    limit: usize,
) -> Result<Vec<Track>, AppError> {
    state.source.search(&query, limit).await
}

#[tauri::command]
pub async fn play_track(
    state: State<'_, AppState>,
    track_id: String,
    duration_ms: u64,
) -> Result<(), AppError> {
    let info = state.source.resolve(&track_id).await?;
    let is_hls = info.mime == "audio/mpegurl" || crate::audio::is_hls_url(&info.url);
    state.engine.send(EngineCommand::Play {
        url: info.url,
        duration_ms,
        is_hls,
    });
    Ok(())
}

#[tauri::command]
pub async fn fetch_image(
    state: State<'_, AppState>,
    url: String,
) -> Result<tauri::ipc::Response, AppError> {
    let parsed = url::Url::parse(&url)
        .map_err(|_| AppError::Source("invalid image url".to_string()))?;
    let host = parsed.host_str().unwrap_or("");
    if parsed.scheme() != "https" || !is_allowed_image_host(host) {
        return Err(AppError::Source("unsupported image host".to_string()));
    }

    let response = state
        .http
        .get(parsed)
        .send()
        .await
        .map_err(|err| AppError::Source(format!("image fetch: {err}")))?;
    if !response.status().is_success() {
        return Err(AppError::Source(format!(
            "image fetch: HTTP {}",
            response.status()
        )));
    }
    if let Some(content_type) = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        if !content_type.starts_with("image/") {
            return Err(AppError::Source("non-image response".to_string()));
        }
    }

    let bytes = response
        .bytes()
        .await
        .map_err(|err| AppError::Source(format!("image body: {err}")))?;
    if bytes.len() > 5 * 1024 * 1024 {
        return Err(AppError::Source("image exceeds 5 MiB limit".to_string()));
    }
    Ok(tauri::ipc::Response::new(bytes.to_vec()))
}

fn is_allowed_image_host(host: &str) -> bool {
    host == "i.ytimg.com"
        || host.ends_with(".ytimg.com")
        || host.ends_with(".sndcdn.com")
        || host.ends_with(".ggpht.com")
        || host.ends_with(".googleusercontent.com")
}

#[tauri::command]
pub fn player_play(state: State<AppState>, url: String, duration_ms: u64) {
    let is_hls = crate::audio::is_hls_url(&url);
    state.engine.send(EngineCommand::Play {
        url,
        duration_ms,
        is_hls,
    });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_image_hosts_match_cdn_domains() {
        assert!(is_allowed_image_host("i1.sndcdn.com"));
        assert!(is_allowed_image_host("i.ytimg.com"));
        assert!(is_allowed_image_host("yt3.ggpht.com"));
        assert!(!is_allowed_image_host("localhost"));
        assert!(!is_allowed_image_host("evil-sndcdn.com"));
    }
}
