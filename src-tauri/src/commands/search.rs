use serde::Serialize;
use tauri::{Emitter, State};

use crate::error::AppError;
use crate::sources::{SearchAlbum, SearchArtist, SearchItem, Track};
use crate::AppState;

#[tauri::command]
pub async fn search(
    state: State<'_, AppState>,
    query: String,
    limit: usize,
) -> Result<Vec<Track>, AppError> {
    state.core_async().await?.source.search(&query, limit).await
}

#[tauri::command]
pub async fn search_artist_popular(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<Track>, AppError> {
    state.core_async().await?.search_sources[0]
        .artist_popular_tracks(&id)
        .await
}

#[tauri::command]
pub async fn search_artist_recent(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<Track>, AppError> {
    state.core_async().await?.search_sources[0]
        .artist_recent_tracks(&id)
        .await
}

#[tauri::command]
pub async fn search_artist_avatar(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<String>, AppError> {
    state.core_async().await?.search_sources[0]
        .artist_avatar(&id)
        .await
}

#[derive(Clone, Serialize)]
struct SearchUpdate {
    search_id: String,
    source: &'static str,
    items: Vec<Track>,
    best: Option<SearchItem>,
    intent: String,
    artists: Vec<SearchArtist>,
    albums: Vec<SearchAlbum>,
    done: bool,
    error: Option<String>,
}

#[tauri::command]
pub fn search_stream(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    query: String,
    search_id: String,
) -> Result<(), AppError> {
    let core = state.core()?;
    let mut tasks = core
        .search_tasks
        .lock()
        .map_err(|_| AppError::Source("search lock unavailable".into()))?;
    for task in tasks.drain(..) {
        task.abort();
    }
    if query.trim().is_empty() {
        return Ok(());
    }
    for (index, name) in ["yandex", "soundcloud"].into_iter().enumerate() {
        if !core.sources_config.is_provider_enabled(name) {
            continue;
        }
        let source = core.search_sources[index].clone();
        let timeout = if index == 0 {
            core.search_config.yandex_timeout_ms
        } else {
            core.search_config.soundcloud_timeout_ms
        };
        let show_previews = core.search_config.show_previews;
        let query = query.clone();
        let search_id = search_id.clone();
        let app = app.clone();
        tasks.push(tauri::async_runtime::spawn(async move {
            let result = tokio::time::timeout(
                std::time::Duration::from_millis(timeout),
                source.search_catalog(&query, 20),
            )
            .await;
            let (catalog, error) = match result {
                Ok(Ok(catalog)) => (Some(catalog), None),
                Ok(Err(_)) => (None, Some("source unavailable".to_string())),
                Err(_) => (None, Some("timeout".to_string())),
            };
            let (mut items, best, intent, artists, albums) = match catalog {
                Some(catalog) => (
                    catalog.tracks,
                    catalog.best,
                    catalog.intent,
                    catalog.artists,
                    catalog.albums,
                ),
                None => (vec![], None, "mixed".to_string(), vec![], vec![]),
            };
            if index == 1 && !show_previews {
                items.retain(|track| !is_hidden_soundcloud_track(track));
            }
            let _ = app.emit(
                "search:results",
                SearchUpdate {
                    search_id,
                    source: name,
                    items,
                    best,
                    intent,
                    artists,
                    albums,
                    done: true,
                    error,
                },
            );
        }));
    }
    Ok(())
}

fn is_hidden_soundcloud_track(track: &Track) -> bool {
    !track.playable || (29_000..=31_000).contains(&track.duration_ms)
}

#[tauri::command]
pub async fn fetch_image(
    state: State<'_, AppState>,
    url: String,
) -> Result<tauri::ipc::Response, AppError> {
    let parsed =
        url::Url::parse(&url).map_err(|_| AppError::Source("invalid image url".to_string()))?;
    let host = parsed.host_str().unwrap_or("");
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
        || !is_allowed_image_host(host)
    {
        return Err(AppError::Source("unsupported image host".to_string()));
    }

    let core = state.core_async().await?;
    let response = core
        .pool
        .image_client_for_url(&url)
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

pub(crate) fn is_allowed_image_host(host: &str) -> bool {
    host.ends_with(".sndcdn.com")
        || matches!(
            host,
            "avatars.yandex.net" | "music-avatars.music.yandex.net"
        )
}
