use std::sync::atomic::Ordering;

use tauri::State;

use crate::audio::hls_reader::HlsSession;
use crate::audio::{is_hls_url, EngineCommand, PrefetchEntry};
use crate::error::AppError;
use crate::sources::Track;
use crate::AppState;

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
    if let Some(hit) = state.prefetch.take_if_matches(&track_id) {
        tracing::info!(track_id = %track_id, is_hls = hit.is_hls, "prefetch hit on play_track");
        state.engine.send(EngineCommand::Play {
            url: hit.url,
            duration_ms,
            is_hls: hit.is_hls,
            prefetched: hit.hls,
        });
        return Ok(());
    }

    let info = state.source.resolve(&track_id).await?;
    let is_hls = info.mime == "audio/mpegurl" || is_hls_url(&info.url);

    // If HLS opening fails due to an expired cached CDN URL, invalidate and re-resolve once.
    if is_hls {
        let pool = state.pool.clone();
        let url = info.url.clone();
        let opened = tauri::async_runtime::spawn_blocking(move || HlsSession::open(pool, url, false))
            .await
            .map_err(|err| AppError::Audio(format!("hls task: {err}")))?;
        match opened {
            Ok(session) => {
                state.engine.send(EngineCommand::Play {
                    url: info.url,
                    duration_ms,
                    is_hls: true,
                    prefetched: Some(session),
                });
                return Ok(());
            }
            Err(err) => {
                tracing::warn!(track_id = %track_id, error = %err, "hls open failed; refreshing stream url");
                state.source.invalidate_stream(&track_id);
                let fresh = state.source.resolve(&track_id).await?;
                let fresh_hls = fresh.mime == "audio/mpegurl" || is_hls_url(&fresh.url);
                state.engine.send(EngineCommand::Play {
                    url: fresh.url,
                    duration_ms,
                    is_hls: fresh_hls,
                    prefetched: None,
                });
                return Ok(());
            }
        }
    }

    state.engine.send(EngineCommand::Play {
        url: info.url,
        duration_ms,
        is_hls: false,
        prefetched: None,
    });
    Ok(())
}

#[tauri::command]
pub async fn prefetch_track(state: State<'_, AppState>, track_id: String) -> Result<(), AppError> {
    if state.engine.startup_active.load(Ordering::Acquire) {
        return Ok(());
    }
    if state.prefetch.current_track_id().as_deref() == Some(track_id.as_str()) {
        return Ok(());
    }
    // Cancel obsolete prefetch immediately before starting new one.
    state.prefetch.clear();

    let info = state.source.resolve(&track_id).await?;
    if state.engine.startup_active.load(Ordering::Acquire) {
        return Ok(());
    }
    let is_hls = info.mime == "audio/mpegurl" || is_hls_url(&info.url);
    let hls = if is_hls {
        let pool = state.pool.clone();
        let url = info.url.clone();
        let session = tauri::async_runtime::spawn_blocking(move || {
            let session = HlsSession::open(pool, url, true)?;
            session.wait_for_startup()?;
            Ok::<_, AppError>(session)
        })
        .await
        .map_err(|err| AppError::Audio(format!("prefetch task: {err}")))??;
        Some(session)
    } else {
        None
    };

    if !state.engine.startup_active.load(Ordering::Acquire) {
        state.prefetch.set(PrefetchEntry {
            track_id,
            url: info.url,
            is_hls,
            hls,
        });
    }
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
        .pool
        .client()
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
    host.ends_with(".sndcdn.com")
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
    state.prefetch.clear();
    state.engine.send(EngineCommand::Stop);
}

#[tauri::command]
pub fn toggle_fullscreen(window: tauri::WebviewWindow) -> Result<bool, AppError> {
    let next = !window
        .is_fullscreen()
        .map_err(|err| AppError::Audio(format!("fullscreen state: {err}")))?;
    window
        .set_fullscreen(next)
        .map_err(|err| AppError::Audio(format!("set fullscreen: {err}")))?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_image_hosts_match_cdn_domains() {
        assert!(is_allowed_image_host("i1.sndcdn.com"));
        assert!(!is_allowed_image_host("localhost"));
        assert!(!is_allowed_image_host("evil-sndcdn.com"));
    }
}
