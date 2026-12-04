use std::sync::atomic::Ordering;

use serde::Serialize;
use tauri::{Emitter, State};

use crate::audio::hls_reader::HlsSession;
use crate::audio::loudness::AudioSettings;
use crate::audio::{analyze_prefetched_hls, is_hls_url, EngineCommand, PrefetchEntry};
use crate::error::AppError;
use crate::recommendations::{
    FeedbackType, PopularityTier, RadioMode, RadioQueueSnapshot, RadioTrackItem,
    RecommendationSettingsSnapshot, ResolvedGenre,
};
use crate::sources::{SearchAlbum, SearchArtist, SearchItem, Track};
use crate::AppState;

#[derive(Debug, Clone, Serialize)]
pub struct FeedbackResponse {
    pub explicit_state: String,
    pub queue_changed: bool,
    pub snapshot: RadioQueueSnapshot,
}

#[derive(Debug, Clone, Serialize)]
pub struct GenreEnrichmentResponse {
    #[serde(flatten)]
    pub resolved: ResolvedGenre,
    pub dive_apply: Option<crate::recommendations::dive::EnrichmentApplyResult>,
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
pub async fn search_artist_popular(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<Track>, AppError> {
    state.search_sources[0].artist_popular_tracks(&id).await
}

#[tauri::command]
pub async fn search_artist_recent(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<Track>, AppError> {
    state.search_sources[0].artist_recent_tracks(&id).await
}

#[tauri::command]
pub async fn search_artist_avatar(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<String>, AppError> {
    state.search_sources[0].artist_avatar(&id).await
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
    let mut tasks = state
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
        if !state.sources_config.is_provider_enabled(name) {
            continue;
        }
        let source = state.search_sources[index].clone();
        let timeout = if index == 0 {
            state.search_config.yandex_timeout_ms
        } else {
            state.search_config.soundcloud_timeout_ms
        };
        let show_previews = state.search_config.show_previews;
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
pub async fn play_track(
    state: State<'_, AppState>,
    track_id: String,
    duration_ms: u64,
    crossfade_ms: Option<u64>,
    play_seq: Option<u64>,
) -> Result<(), AppError> {
    let crossfade_ms = crossfade_ms.unwrap_or(0);
    let play_seq = play_seq.unwrap_or(0);
    let generation = state.engine.begin_play();
    state.recommendations.begin_playback(&track_id);
    let is_superseded = || !state.engine.is_current_play(generation);

    if let Some(hit) = state.prefetch.take_if_matches(&track_id) {
        if is_superseded() {
            return Ok(());
        }
        tracing::info!(track_id = %track_id, is_hls = hit.is_hls, "prefetch hit on play_track");
        state.engine.send_play(
            EngineCommand::Play {
                track_id,
                url: hit.url,
                duration_ms,
                is_hls: hit.is_hls,
                prefetched: hit.hls,
                prefetched_bytes: hit.progressive,
                crossfade_ms,
                play_seq,
            },
            generation,
        );
        return Ok(());
    }

    let info = state.source.resolve(&track_id).await;
    if is_superseded() {
        return Ok(());
    }
    let info = info?;
    let is_hls = info.mime == "audio/mpegurl" || is_hls_url(&info.url);

    if is_hls {
        let pool = state.pool.clone();
        let url = info.url.clone();
        let opened =
            tauri::async_runtime::spawn_blocking(move || HlsSession::open(pool, url, false)).await;
        if is_superseded() {
            return Ok(());
        }
        let opened = opened.map_err(|err| AppError::Audio(format!("hls task: {err}")))?;
        match opened {
            Ok(session) => {
                state.engine.send_play(
                    EngineCommand::Play {
                        track_id,
                        url: info.url,
                        duration_ms,
                        is_hls: true,
                        prefetched: Some(session),
                        prefetched_bytes: None,
                        crossfade_ms,
                        play_seq,
                    },
                    generation,
                );
                return Ok(());
            }
            Err(err) => {
                tracing::warn!(track_id = %track_id, error = %err, "hls open failed; refreshing stream url");
                state.source.invalidate_stream(&track_id);
                let fresh = state.source.resolve(&track_id).await;
                if is_superseded() {
                    return Ok(());
                }
                let fresh = fresh?;
                let fresh_hls = fresh.mime == "audio/mpegurl" || is_hls_url(&fresh.url);
                state.engine.send_play(
                    EngineCommand::Play {
                        track_id,
                        url: fresh.url,
                        duration_ms,
                        is_hls: fresh_hls,
                        prefetched: None,
                        prefetched_bytes: None,
                        crossfade_ms,
                        play_seq,
                    },
                    generation,
                );
                return Ok(());
            }
        }
    }

    state.engine.send_play(
        EngineCommand::Play {
            track_id,
            url: info.url,
            duration_ms,
            is_hls: false,
            prefetched: None,
            prefetched_bytes: None,
            crossfade_ms,
            play_seq,
        },
        generation,
    );
    Ok(())
}

#[tauri::command]
pub async fn prefetch_track(
    state: State<'_, AppState>,
    track_id: String,
    entry_id: String,
) -> Result<&'static str, AppError> {
    let valid_until = track_id
        .starts_with("ym:")
        .then(|| std::time::Instant::now() + std::time::Duration::from_secs(60));
    if state.engine.startup_active.load(Ordering::Acquire) {
        return Ok("deferred");
    }
    let valid_entry = |queue: &crate::queue::PlaybackState| {
        queue.entries.iter().enumerate().any(|(index, entry)| {
            index >= queue.current_index.unwrap_or(0) && entry.id == entry_id && entry.track.id == track_id
        })
    };
    let generation = state.playback_queue.with_state(|queue| {
        if !valid_entry(queue) { return None; }
        Some(state.prefetch.begin())
    });
    let Some(generation) = generation else { return Ok("superseded") };

    let info = state.source.resolve(&track_id).await?;
    if state.engine.startup_active.load(Ordering::Acquire) {
        return Ok("deferred");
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
    let progressive = if is_hls {
        None
    } else {
        const PREFETCH_BYTES: usize = 512 * 1024;
        let mut response = state
            .pool
            .client_for_url(&info.url)
            .get(&info.url)
            .header(
                reqwest::header::RANGE,
                format!("bytes=0-{}", PREFETCH_BYTES - 1),
            )
            .send()
            .await
            .map_err(|err| {
                AppError::Source(format!("prefetch request failed: {}", err.without_url()))
            })?
            .error_for_status()
            .map_err(|err| {
                AppError::Source(format!("prefetch response failed: {}", err.without_url()))
            })?;
        let mut bytes = Vec::with_capacity(PREFETCH_BYTES);
        while bytes.len() < PREFETCH_BYTES {
            let Some(chunk) = response.chunk().await.map_err(|err| {
                AppError::Source(format!("prefetch read failed: {}", err.without_url()))
            })?
            else {
                break;
            };
            let remaining = PREFETCH_BYTES - bytes.len();
            bytes.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
        }
        if bytes.is_empty() {
            return Err(AppError::Source("prefetch returned no audio data".into()));
        }
        Some(bytes)
    };

    if !state.engine.startup_active.load(Ordering::Acquire) {
        if let Some(ref session) = hls {
            let db = state.db.clone();
            let tid = track_id.clone();
            let url = info.url.clone();
            let hls_ref = session.clone();
            tauri::async_runtime::spawn_blocking(move || {
                analyze_prefetched_hls(&db, &tid, &url, &hls_ref);
            });
        }
        let stored = state.playback_queue.with_state(|queue| {
            if !valid_entry(queue) {
                if let Some(session) = hls.as_ref() { session.cancel(); }
                return false;
            }
            state.prefetch.set_if_current(generation, PrefetchEntry {
                track_id: track_id.clone(),
                url: info.url,
                is_hls,
                hls,
                progressive,
                valid_until,
            })
        });
        return Ok(if stored { "ready" } else { "superseded" });
    }
    if let Some(session) = hls {
        session.cancel();
    }
    Ok("deferred")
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

    let response = state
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

#[tauri::command]
pub fn window_minimize(window: tauri::WebviewWindow) -> Result<(), AppError> {
    window
        .minimize()
        .map_err(|err| AppError::Audio(format!("minimize: {err}")))
}

#[tauri::command]
pub fn window_toggle_maximize(window: tauri::WebviewWindow) -> Result<bool, AppError> {
    if window
        .is_fullscreen()
        .map_err(|err| AppError::Audio(format!("fullscreen state: {err}")))?
    {
        window
            .set_fullscreen(false)
            .map_err(|err| AppError::Audio(format!("set fullscreen: {err}")))?;
        return window
            .is_maximized()
            .map_err(|err| AppError::Audio(format!("maximize state: {err}")));
    }
    let maximized = window
        .is_maximized()
        .map_err(|err| AppError::Audio(format!("maximize state: {err}")))?;
    if maximized {
        window
            .unmaximize()
            .map_err(|err| AppError::Audio(format!("unmaximize: {err}")))?;
    } else {
        window
            .maximize()
            .map_err(|err| AppError::Audio(format!("maximize: {err}")))?;
    }
    Ok(!maximized)
}

#[tauri::command]
pub fn window_close(window: tauri::WebviewWindow) -> Result<(), AppError> {
    window
        .close()
        .map_err(|err| AppError::Audio(format!("close: {err}")))
}

#[tauri::command]
pub fn window_is_maximized(window: tauri::WebviewWindow) -> Result<bool, AppError> {
    let maximized = window
        .is_maximized()
        .map_err(|err| AppError::Audio(format!("maximize state: {err}")))?;
    let fullscreen = window
        .is_fullscreen()
        .map_err(|err| AppError::Audio(format!("fullscreen state: {err}")))?;
    Ok(maximized || fullscreen)
}

#[tauri::command]
pub fn window_is_minimized(window: tauri::WebviewWindow) -> Result<bool, AppError> {
    window
        .is_minimized()
        .map_err(|err| AppError::Audio(format!("minimize state: {err}")))
}

#[tauri::command]
pub fn window_is_occluded() -> bool {
    crate::window_occlusion::is_occluded()
}

#[tauri::command]
pub fn window_set_title(window: tauri::WebviewWindow, title: String) -> Result<(), AppError> {
    window
        .set_title(&title)
        .map_err(|err| AppError::Audio(format!("set title: {err}")))
}

#[tauri::command]
pub async fn radio_start(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    mode: RadioMode,
    discovery_depth: Option<u8>,
) -> Result<RadioQueueSnapshot, AppError> {
    let snapshot = state
        .recommendations
        .start_radio(mode, discovery_depth)
        .await?;
    let _ = app.emit("radio:updated", &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub fn radio_snapshot(state: State<'_, AppState>) -> RadioQueueSnapshot {
    state.recommendations.snapshot()
}

#[tauri::command]
pub fn radio_set_depth(state: State<'_, AppState>, depth: u8) -> Result<u8, AppError> {
    state.recommendations.set_discovery_depth(depth)
}

#[tauri::command]
pub async fn radio_play_index(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    index: usize,
) -> Result<Option<RadioTrackItem>, AppError> {
    let item = state.recommendations.select_queue_index(index);
    let recs = state.recommendations.clone();
    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Ok(Some(updated)) = recs.replenish_if_needed().await {
            let _ = app_handle.emit("radio:updated", &updated);
        }
    });
    Ok(item)
}

#[tauri::command]
pub async fn radio_replenish(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<RadioQueueSnapshot, AppError> {
    if let Some(updated) = state.recommendations.replenish_if_needed().await? {
        let _ = app.emit("radio:updated", &updated);
        return Ok(updated);
    }
    Ok(state.recommendations.snapshot())
}

#[tauri::command]
pub async fn radio_skip_unavailable(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    track_id: String,
) -> Result<RadioQueueSnapshot, AppError> {
    state.recommendations.queue().remove_by_track_id(&track_id);
    if let Some(updated) = state.recommendations.replenish_if_needed().await? {
        let _ = app.emit("radio:updated", &updated);
        return Ok(updated);
    }
    let snap = state.recommendations.snapshot();
    let _ = app.emit("radio:updated", &snap);
    Ok(snap)
}

#[tauri::command]
pub fn radio_cancel(state: State<'_, AppState>) {
    state.recommendations.queue().cancel_current();
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn feedback_submit(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    track_id: Option<String>,
    artist: String,
    title: String,
    recording_mbid: Option<String>,
    artist_mbid: Option<String>,
    tags: Option<Vec<String>>,
    event_type: FeedbackType,
    discovery_tier: Option<String>,
    popularity_tier: Option<PopularityTier>,
    track: Option<crate::sources::Track>,
    playback_id: Option<String>,
) -> Result<FeedbackResponse, AppError> {
    let (explicit_state, queue_changed) = state
        .recommendations
        .submit_feedback_with_context(
            track_id.as_deref(),
            &artist,
            &title,
            recording_mbid,
            artist_mbid,
            tags.unwrap_or_default(),
            event_type,
            discovery_tier,
            popularity_tier,
            track.as_ref(),
            playback_id.as_deref(),
        )
        .await?;

    if queue_changed {
        let recs = state.recommendations.clone();
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Ok(Some(updated)) = recs.replenish_if_needed().await {
                let _ = app_handle.emit("radio:updated", &updated);
            }
        });
    }

    let snapshot = state.recommendations.snapshot();
    if queue_changed {
        let _ = app.emit("radio:updated", &snapshot);
    }
    Ok(FeedbackResponse {
        explicit_state: explicit_state.as_str().to_string(),
        queue_changed,
        snapshot,
    })
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn feedback_record_listen(
    state: State<'_, AppState>,
    track_id: Option<String>,
    artist: String,
    title: String,
    recording_mbid: Option<String>,
    artist_mbid: Option<String>,
    tags: Option<Vec<String>>,
    actual_listened_ms: u64,
    duration_ms: u64,
    was_intentional_skip: bool,
    is_technical_failure: bool,
    radio_mode: Option<String>,
    discovery_tier: Option<String>,
    popularity_tier: Option<PopularityTier>,
    was_discovery: bool,
    track: Option<crate::sources::Track>,
    playback_id: Option<String>,
) -> Result<(), AppError> {
    state.recommendations.record_listening_session_with_context(
        &artist,
        &title,
        track_id.as_deref(),
        recording_mbid,
        artist_mbid,
        tags.unwrap_or_default(),
        actual_listened_ms,
        duration_ms,
        was_intentional_skip,
        is_technical_failure,
        radio_mode,
        discovery_tier,
        popularity_tier,
        was_discovery,
        track.as_ref(),
        playback_id.as_deref(),
    )
}

#[tauri::command]
pub fn track_explicit_state(state: State<'_, AppState>, artist: String, title: String) -> String {
    state
        .recommendations
        .get_track_explicit_state(&artist, &title)
        .as_str()
        .to_string()
}

/// Asynchronously resolve genre metadata for a single track (current or
/// upcoming). Playback never waits on this; the frontend applies the returned
/// genres when they arrive. Results are cached in SQLite.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn enrich_track_genre(
    state: State<'_, AppState>,
    artist: String,
    title: String,
    duration_ms: Option<u64>,
    genre_source: Option<String>,
    genres: Option<Vec<String>>,
    tags: Option<Vec<String>>,
    recording_mbid: Option<String>,
    track_id: Option<String>,
    playback_id: Option<String>,
    revision: Option<u64>,
) -> Result<GenreEnrichmentResponse, AppError> {
    let (resolved, dive_apply) = state
        .recommendations
        .enrich_track(
            &artist,
            &title,
            duration_ms,
            genre_source,
            genres.unwrap_or_default(),
            tags.unwrap_or_default(),
            recording_mbid,
            track_id,
            playback_id,
            revision,
        )
        .await;
    Ok(GenreEnrichmentResponse {
        resolved,
        dive_apply,
    })
}

/// Anchor revision captured by the frontend before an asynchronous genre
/// lookup. Passing it back lets the backend reject results for an old context.
#[tauri::command]
pub fn dive_anchor_revision(state: State<'_, AppState>) -> u64 {
    state.recommendations.dive().anchor_revision()
}

/// Whether a Session Anchor currently exists. The frontend uses this to decide
/// whether clearing the queue must preserve the musical context or fall back
/// to the current track / personal profile.
#[tauri::command]
pub fn dive_session_anchor_exists(state: State<'_, AppState>) -> bool {
    state.recommendations.dive().session_anchor().is_some()
}

#[tauri::command]
pub fn recommendation_settings_get(state: State<'_, AppState>) -> RecommendationSettingsSnapshot {
    state.recommendations.settings_snapshot()
}

#[tauri::command]
pub fn recommendation_data_clear(
    state: State<'_, AppState>,
) -> Result<RecommendationSettingsSnapshot, AppError> {
    state.recommendations.clear_collected_data()
}

#[tauri::command]
pub fn recommendation_set_token(
    state: State<'_, AppState>,
    token: Option<String>,
) -> Result<RecommendationSettingsSnapshot, AppError> {
    state.recommendations.set_listenbrainz_token(token)
}

#[tauri::command]
pub fn listenbrainz_open_page(page: String) -> Result<(), String> {
    let url = match page.as_str() {
        "register" => "https://musicbrainz.org/register",
        "settings" => "https://listenbrainz.org/settings/",
        _ => return Err("Unknown ListenBrainz page".into()),
    };
    open::that(url).map_err(|_| "Could not open the default browser".into())
}

#[tauri::command]
pub async fn listenbrainz_validate_token(
    state: State<'_, AppState>,
    token: String,
) -> Result<bool, String> {
    let token = token.trim();
    if token.is_empty() || token.len() > 256 || token.chars().any(char::is_control) {
        return Ok(false);
    }
    let response = state
        .pool
        .client()
        .get("https://api.listenbrainz.org/1/validate-token")
        .header(reqwest::header::AUTHORIZATION, format!("Token {token}"))
        .send()
        .await
        .map_err(|_| "Could not validate the token")?
        .error_for_status()
        .map_err(|_| "Could not validate the token")?;
    let result: serde_json::Value = response
        .json()
        .await
        .map_err(|_| "Could not validate the token")?;
    result["valid"]
        .as_bool()
        .ok_or_else(|| "Could not validate the token".into())
}

#[tauri::command]
pub fn audio_settings_get(state: State<'_, AppState>) -> AudioSettings {
    state.engine.loudness_settings.load()
}

#[tauri::command]
pub fn audio_settings_set(
    state: State<'_, AppState>,
    settings: AudioSettings,
) -> Result<AudioSettings, AppError> {
    let clean = settings.sanitized();
    let json = serde_json::to_string(&clean)
        .map_err(|err| AppError::Config(format!("serialize audio settings: {err}")))?;
    state.db.set_setting("audio_loudness_settings", &json)?;
    state
        .engine
        .send(EngineCommand::UpdateLoudnessSettings(clean));
    Ok(clean)
}

#[tauri::command]
pub async fn dive_enable(
    state: State<'_, AppState>,
    track: Option<crate::sources::Track>,
) -> Result<crate::recommendations::dive::DiveState, AppError> {
    state.recommendations.queue().cancel_current();
    Ok(state
        .recommendations
        .dive()
        .enable_with_seed(
            crate::recommendations::dive::DiveSeedContext::from_track(track.as_ref()),
            crate::db::now_epoch(),
        )
        .await)
}

#[tauri::command]
pub fn dive_restore_anchor(state: State<'_, AppState>, track: crate::sources::Track) {
    state.recommendations.dive().restore_missing_anchor(
        crate::recommendations::dive::DiveSeedContext::from_track(Some(&track)),
    );
}

#[derive(serde::Deserialize)]
pub struct DiveArtistSeed {
    ids: Vec<String>,
    provider: String,
}

#[tauri::command]
pub fn dive_set_seed(
    state: State<'_, AppState>,
    track: Option<crate::sources::Track>,
    manual: bool,
    genre: Option<String>,
    artist: Option<String>,
    artist_seed: Option<DiveArtistSeed>,
    reason: Option<String>,
) {
    if manual {
        if let Some(track) = track.as_ref() {
            use crate::recommendations::listening::{
                InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
            };
            let now = crate::db::now_epoch();
            let provider = crate::recommendations::models::provider_for_track_id(&track.id);
            let identity =
                crate::recommendations::models::TrackIdentity::from_source_track(track, provider);
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            state.recommendations.dive().on_playback_event(
                RichListeningEvent {
                    playback_id: None,
                    event_id: format!("manual-{nonce}"),
                    kind: ListeningEventKind::ManualSelect,
                    artists: identity.artists.clone(),
                    track: identity,
                    origin: PlaybackOrigin::ManualSearch,
                    session_id: None,
                    started_at: now,
                    ended_at: now,
                    actual_listened_ms: 0,
                    duration_ms: track.duration_ms,
                    completion_ratio: 0.0,
                    interruption: InterruptionReason::None,
                },
                None,
                now,
            );
        }
    }
    let mut seed = crate::recommendations::dive::DiveSeedContext::from_track(track.as_ref());
    if let Some(genre) = genre.filter(|genre| !genre.trim().is_empty()) {
        seed.genre = Some(genre.clone());
        seed.genres = vec![genre];
    }
    if let Some(artist) = artist.filter(|artist| !artist.trim().is_empty()) {
        seed.artist_name = Some(artist);
    }
    if let Some(artist_seed) = artist_seed.filter(|seed| !seed.provider.trim().is_empty()) {
        seed.artist_ids = artist_seed
            .ids
            .into_iter()
            .filter(|id| !id.trim().is_empty())
            .collect();
        seed.artist_provider = Some(artist_seed.provider);
    }
    let reason = match reason.as_deref() {
        Some("manual_search") => "manual_search",
        Some("manual_queue_select") => "manual_queue_select",
        _ => "other",
    };
    let dive = state.recommendations.dive();
    let repeat = dive.set_seed_context_explicit(seed, reason, manual);

    if repeat {
        dive.rebuild_after_manual_reselection(crate::db::now_epoch());
    }
}

#[tauri::command]
pub fn dive_playback_start(
    state: State<'_, AppState>,
    track: crate::sources::Track,
    playback_id: String,
    recommended: bool,
) -> Result<(), AppError> {
    use crate::recommendations::listening::{
        InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
    };
    let now = crate::db::now_epoch();
    let provider = crate::recommendations::models::provider_for_track_id(&track.id);
    let identity =
        crate::recommendations::models::TrackIdentity::from_source_track(&track, provider);
    state.recommendations.dive().try_on_playback_event(
        RichListeningEvent {
            event_id: format!("start-{playback_id}"),
            playback_id: Some(playback_id),
            kind: ListeningEventKind::PlaybackStart,
            artists: identity.artists.clone(),
            track: identity,
            origin: if recommended {
                PlaybackOrigin::Recommendation
            } else {
                PlaybackOrigin::ManualSearch
            },
            session_id: None,
            started_at: now,
            ended_at: now,
            actual_listened_ms: 0,
            duration_ms: track.duration_ms,
            completion_ratio: 0.0,
            interruption: InterruptionReason::None,
        },
        None,
        now,
    )?;
    Ok(())
}

#[tauri::command]
pub fn dive_disable(state: State<'_, AppState>) -> crate::recommendations::dive::DiveState {
    state.recommendations.dive().disable()
}

#[tauri::command]
pub fn dive_get_state(state: State<'_, AppState>) -> crate::recommendations::dive::DiveState {
    state.recommendations.dive().get_state()
}

#[tauri::command]
pub async fn dive_take_track(
    state: State<'_, AppState>,
    queued_tracks: Vec<crate::sources::Track>,
) -> Result<Option<crate::sources::Track>, AppError> {
    let dive = state.recommendations.dive();
    let excluded: std::collections::HashSet<String> = queued_tracks
        .iter()
        .flat_map(|track| {
            let provider = crate::recommendations::models::provider_for_track_id(&track.id);
            let id = crate::recommendations::models::external_track_id(&track.id);
            [
                crate::recommendations::models::TrackIdentity::from_source_track(track, provider)
                    .canonical_key,
                format!("provider:{provider}:{id}"),
            ]
        })
        .collect();
    let now = crate::db::now_epoch();
    if let Some(track) = dive.take_buffered_track_excluding(now, &excluded) {
        return Ok(Some(track));
    }
    dive.refill_if_needed(None, None, now).await;
    Ok(dive.take_buffered_track_excluding(crate::db::now_epoch(), &excluded))
}

#[tauri::command]
pub async fn dive_append_to_playback_queue(
    state: State<'_, AppState>,
    current_entry_id: Option<String>,
    select_new: bool,
) -> Result<Option<crate::queue::PlaybackState>, crate::queue::PlaybackQueueError> {
    let dive = state.recommendations.dive();
    append_dive_with_refill(
        &state.playback_queue,
        dive,
        current_entry_id.as_deref(),
        select_new,
        || dive.refill_after_unsuccessful_append(crate::db::now_epoch()),
    )
    .await
}

/// Not wired into a production command or the handler list yet. Kept isolated so
/// the reservation commit can be validated without switching production append.
#[allow(dead_code)]
#[tauri::command]
pub fn dive_commit_reservation(
    state: State<'_, AppState>,
    reservation_id: u64,
    select_new: bool,
) -> Result<crate::queue::PlaybackState, String> {
    state
        .recommendations
        .dive()
        .commit_reservation(&state.playback_queue, reservation_id, select_new)
        .map_err(|error| error.to_string())
}

/// Records the buffered-track exposure for a committed reservation and returns
/// the committed snapshot. The exposure is keyed by the exact committed
/// occurrence id, not by the queue tail, so replay (AlreadyCommitted /
/// reconciliation) does not double-count. Kept separate so the transaction
/// guard is never held across the exposure DB write.
fn record_commit_exposure(
    dive: &crate::recommendations::dive::DiveController,
    state: crate::queue::PlaybackState,
    playback_entry_id: &str,
) -> Result<Option<crate::queue::PlaybackState>, crate::queue::PlaybackQueueError> {
    let now = crate::db::now_epoch();
    if let Some(entry) = state.entries.iter().find(|entry| entry.id == playback_entry_id) {
        if let Err(err) = dive.record_buffered_track(&entry.track, &entry.id, now) {
            tracing::warn!(%err, "failed to record Dive queue exposure");
        }
    } else {
        tracing::warn!(
            playback_entry_id,
            queue_revision = state.revision,
            "Dive queue exposure entry not found in committed state"
        );
    }
    Ok(Some(state))
}

pub(crate) async fn append_dive_with_refill<F, Fut>(
    queue: &crate::queue::PlaybackQueue,
    dive: &crate::recommendations::dive::DiveController,
    current_entry_id: Option<&str>,
    select_new: bool,
    refill: F,
) -> Result<Option<crate::queue::PlaybackState>, crate::queue::PlaybackQueueError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let _append = dive.append_gate().lock().await;
    const MAX_ATTEMPTS: usize = 3;
    let mut last_conflict: Option<crate::queue::PlaybackQueueError> = None;
    let mut had_no_candidate = false;
    let mut had_stale_exhausted = false;

    // Phase 1: bounded reservation + CAS attempts. The queue lock is never held
    // while DiveInner is locked, and no await runs inside the transaction. Each
    // attempt re-reads a fresh snapshot so a concurrent queue mutation surfaces
    // as RevisionConflict and is retried with a recomputed exclusion set.
    for attempt in 0..MAX_ATTEMPTS {
        let snapshot = queue.state();
        if let Err(error) = snapshot.validate_dive_current(current_entry_id) {
            return Err(error);
        }
        match dive.prepare_reservation(&snapshot) {
            Ok(Some(reservation)) => {
                let playback_entry_id = reservation.playback_entry_id.clone();
                match dive.commit_reservation(queue, reservation.reservation_id, select_new) {
                    Ok(state) => return record_commit_exposure(dive, state, &playback_entry_id),
                    Err(crate::recommendations::dive::controller::DiveCommitError::Queue(error)) => match error {
                        crate::queue::PlaybackQueueError::RevisionConflict { .. }
                        | crate::queue::PlaybackQueueError::DuplicateEntryId { .. } => {
                            last_conflict = Some(error);
                            continue;
                        }
                        crate::queue::PlaybackQueueError::StaleCurrent => return Err(error),
                        _ => return Err(error), // PersistenceFailed etc: terminal, candidate preserved
                    },
                    Err(crate::recommendations::dive::controller::DiveCommitError::Reservation(
                        crate::recommendations::dive::controller::ReservationError::StaleReservation
                        | crate::recommendations::dive::controller::ReservationError::StaleAnchor
                        | crate::recommendations::dive::controller::ReservationError::StaleGeneration,
                    )) => {
                        // Precommit stale: retry with fresh snapshot.
                        if attempt + 1 >= MAX_ATTEMPTS {
                            had_stale_exhausted = true;
                        }
                        continue;
                    }
                    Err(crate::recommendations::dive::controller::DiveCommitError::Reservation(
                        crate::recommendations::dive::controller::ReservationError::AlreadyReserved,
                    )) => {
                        // Another reservation is active (should not happen inside
                        // append_gate, but recover by committing the existing one).
                        let Some(existing_id) = dive.active_reservation_id() else {
                            return Err(crate::queue::PlaybackQueueError::PersistenceFailed);
                        };
                        match dive.commit_reservation(queue, existing_id, select_new) {
                            Ok(state) => {
                                // Need the playback_entry_id for exposure; read from state.
                                let entry_id = state
                                    .entries
                                    .iter()
                                    .find(|e| e.origin == crate::queue::QueueOrigin::Dive)
                                    .map(|e| e.id.clone())
                                    .unwrap_or_default();
                                return record_commit_exposure(dive, state, &entry_id);
                            }
                            Err(crate::recommendations::dive::controller::DiveCommitError::Queue(error)) => {
                                return Err(error);
                            }
                            Err(crate::recommendations::dive::controller::DiveCommitError::Reservation(
                                crate::recommendations::dive::controller::ReservationError::StaleReservation
                                | crate::recommendations::dive::controller::ReservationError::StaleAnchor
                                | crate::recommendations::dive::controller::ReservationError::StaleGeneration,
                            )) => {
                                had_stale_exhausted = true;
                                continue;
                            }
                            Err(crate::recommendations::dive::controller::DiveCommitError::Reservation(error)) => {
                                return map_reservation_error(error);
                            }
                            Err(crate::recommendations::dive::controller::DiveCommitError::DurableEntryMissing {
                                reservation_id,
                                ..
                            }) => {
                                match dive.finalize_reservation_id(queue, reservation_id) {
                                    Ok(crate::recommendations::dive::controller::DiveFinalizeOutcome::Finalized(state)) => {
                                        let entry_id = state
                                            .entries
                                            .iter()
                                            .find(|e| e.id == reservation_id.to_string())
                                            .map(|e| e.id.clone())
                                            .unwrap_or_default();
                                        return record_commit_exposure(dive, *state, &entry_id);
                                    }
                                    Ok(crate::recommendations::dive::controller::DiveFinalizeOutcome::AlreadyFinalized {
                                        playback_entry_id,
                                        ..
                                    }) => {
                                        let state = queue.state();
                                        let entry_exists = state
                                            .entries
                                            .iter()
                                            .any(|e| e.id == playback_entry_id);
                                        if entry_exists {
                                            return Ok(Some(state));
                                        }
                                        // Entry was legally removed after commit; do not restore.
                                        return Err(crate::queue::PlaybackQueueError::DurableEntryNeedsReconciliation {
                                            reservation_id,
                                            playback_entry_id,
                                        });
                                    }
                                    Err(_) => {
                                        return Err(crate::queue::PlaybackQueueError::DurableEntryNeedsReconciliation {
                                            reservation_id,
                                            playback_entry_id: String::new(),
                                        });
                                    }
                                }
                            }
                            Err(crate::recommendations::dive::controller::DiveCommitError::AlreadyCommitted(state)) => {
                                return record_commit_exposure(dive, *state, &String::new());
                            }
                        }
                    }
                    Err(crate::recommendations::dive::controller::DiveCommitError::Reservation(error)) => {
                        return map_reservation_error(error);
                    }
                    Err(crate::recommendations::dive::controller::DiveCommitError::DurableEntryMissing {
                        reservation_id,
                        ..
                    }) => {
                        // Durable write already happened; reconcile without re-appending.
                        match dive.finalize_reservation_id(queue, reservation_id) {
                            Ok(crate::recommendations::dive::controller::DiveFinalizeOutcome::Finalized(state)) => {
                                return record_commit_exposure(dive, *state, &playback_entry_id);
                            }
                            Ok(crate::recommendations::dive::controller::DiveFinalizeOutcome::AlreadyFinalized {
                                playback_entry_id,
                                ..
                            }) => {
                                let state = queue.state();
                                let entry_exists = state
                                    .entries
                                    .iter()
                                    .any(|e| e.id == playback_entry_id);
                                if entry_exists {
                                    return Ok(Some(state));
                                }
                                // Entry was legally removed after commit; do not restore.
                                return Err(crate::queue::PlaybackQueueError::DurableEntryNeedsReconciliation {
                                    reservation_id,
                                    playback_entry_id,
                                });
                            }
                            Err(_) => {
                                // CAS succeeded (entry is durable), but finalization failed.
                                // Do not report PersistenceFailed (that signals retry).
                                // Signal that reconciliation is needed instead.
                                return Err(crate::queue::PlaybackQueueError::DurableEntryNeedsReconciliation {
                                    reservation_id,
                                    playback_entry_id,
                                });
                            }
                        }
                    }
                    Err(crate::recommendations::dive::controller::DiveCommitError::AlreadyCommitted(state)) => {
                        return record_commit_exposure(dive, *state, &playback_entry_id);
                    }
                }
            }
            Ok(None) => {
                had_no_candidate = true;
                break; // no eligible buffered candidate -> refill path
            }
            Err(error) => return map_reservation_error(error),
        }
    }

    // Phase 2: no eligible buffered candidate triggers refill independently of
    // any previous conflict. But if all attempts were stale retries (no candidate
    // ever seen, no conflict ever recorded), do not refill — return the terminal
    // state instead. If only conflicts occurred, return the last conflict error.
    if had_stale_exhausted && !had_no_candidate && last_conflict.is_none() {
        // All attempts were stale retries; no candidate was ever available.
        return Ok(None);
    }
    if had_no_candidate || last_conflict.is_none() {
        queue.validate_dive_current(current_entry_id)?;
        refill().await;
        let snapshot = queue.state();
        if let Err(error) = snapshot.validate_dive_current(current_entry_id) {
            return Err(error);
        }
        match dive.prepare_reservation(&snapshot) {
            Ok(Some(reservation)) => {
                let playback_entry_id = reservation.playback_entry_id.clone();
                match dive.commit_reservation(queue, reservation.reservation_id, select_new) {
                    Ok(state) => return record_commit_exposure(dive, state, &playback_entry_id),
                    Err(crate::recommendations::dive::controller::DiveCommitError::Queue(error)) => return Err(error),
                    Err(crate::recommendations::dive::controller::DiveCommitError::Reservation(
                        crate::recommendations::dive::controller::ReservationError::StaleReservation
                        | crate::recommendations::dive::controller::ReservationError::StaleAnchor
                        | crate::recommendations::dive::controller::ReservationError::StaleGeneration,
                    )) => return Ok(None),
                    Err(crate::recommendations::dive::controller::DiveCommitError::Reservation(error)) => {
                        return map_reservation_error(error);
                    }
                    Err(crate::recommendations::dive::controller::DiveCommitError::DurableEntryMissing {
                        reservation_id,
                        ..
                    }) => {
                        match dive.finalize_reservation_id(queue, reservation_id) {
                            Ok(crate::recommendations::dive::controller::DiveFinalizeOutcome::Finalized(state)) => {
                                return record_commit_exposure(dive, *state, &playback_entry_id);
                            }
                            Ok(crate::recommendations::dive::controller::DiveFinalizeOutcome::AlreadyFinalized {
                                playback_entry_id,
                                ..
                            }) => {
                                let state = queue.state();
                                let entry_exists = state
                                    .entries
                                    .iter()
                                    .any(|e| e.id == playback_entry_id);
                                if entry_exists {
                                    return Ok(Some(state));
                                }
                                return Err(crate::queue::PlaybackQueueError::DurableEntryNeedsReconciliation {
                                    reservation_id,
                                    playback_entry_id,
                                });
                            }
                            Err(_) => {
                                return Err(crate::queue::PlaybackQueueError::DurableEntryNeedsReconciliation {
                                    reservation_id,
                                    playback_entry_id,
                                });
                            }
                        }
                    }
                    Err(crate::recommendations::dive::controller::DiveCommitError::AlreadyCommitted(state)) => {
                        return record_commit_exposure(dive, *state, &playback_entry_id);
                    }
                }
            }
            Ok(None) => return Ok(None),
            Err(error) => return map_reservation_error(error),
        }
    }

    Err(last_conflict.expect("conflict expected when the attempt loop is exhausted"))
}

/// Maps a `ReservationError` to the command return type without hiding the
/// reason. `Disabled`, `NotFound`, `CandidateMissing`, `CandidateIneligible`,
/// and `IdExhausted` all mean no candidate is available right now (`Ok(None)`).
/// `LockPoisoned` is an internal system failure and must not be masked as `Ok(None)`.
/// `AlreadyReserved` is handled inline by the caller (commit existing reservation).
/// `Stale*` variants are handled inline by the caller (retry with fresh snapshot).
fn map_reservation_error(
    error: crate::recommendations::dive::controller::ReservationError,
) -> Result<Option<crate::queue::PlaybackState>, crate::queue::PlaybackQueueError> {
    match error {
        crate::recommendations::dive::controller::ReservationError::Disabled => Ok(None),
        crate::recommendations::dive::controller::ReservationError::NotFound => Ok(None),
        crate::recommendations::dive::controller::ReservationError::CandidateMissing => Ok(None),
        crate::recommendations::dive::controller::ReservationError::CandidateIneligible => Ok(None),
        crate::recommendations::dive::controller::ReservationError::IdExhausted => Ok(None),
        crate::recommendations::dive::controller::ReservationError::LockPoisoned => {
            Err(crate::queue::PlaybackQueueError::PersistenceFailed)
        }
        crate::recommendations::dive::controller::ReservationError::AlreadyReserved => {
            // Handled inline by the caller; should not reach here.
            Err(crate::queue::PlaybackQueueError::PersistenceFailed)
        }
        crate::recommendations::dive::controller::ReservationError::StaleReservation => Ok(None),
        crate::recommendations::dive::controller::ReservationError::StaleAnchor => Ok(None),
        crate::recommendations::dive::controller::ReservationError::StaleGeneration => Ok(None),
    }
}

async fn refill_for_current<F, Fut>(
    queue: &crate::queue::PlaybackQueue,
    current_entry_id: Option<&str>,
    refill: F,
) -> Result<(), crate::queue::PlaybackQueueError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    queue.validate_dive_current(current_entry_id)?;
    refill().await;
    Ok(())
}

#[tauri::command]
pub fn dive_record_buffered(
    state: State<'_, AppState>,
    track: crate::sources::Track,
    entry_id: String,
) -> Result<(), AppError> {
    state
        .recommendations
        .dive()
        .record_buffered_track(&track, &entry_id, crate::db::now_epoch())
        .map_err(AppError::from)
}

#[tauri::command]
pub fn playback_queue_get(state: State<'_, AppState>) -> crate::queue::PlaybackState {
    state.playback_queue.state()
}

#[tauri::command]
pub fn playback_queue_replace(
    state: State<'_, AppState>,
    expected: u64,
    replacement: crate::queue::PlaybackReplacement,
) -> Result<crate::queue::PlaybackState, crate::queue::PlaybackQueueError> {
    let before = state.playback_queue.state();
    let after = state.playback_queue.replace(expected, replacement)?;
    state
        .recommendations
        .dive()
        .trace_playback_queue_change(&before, &after);
    Ok(after)
}

#[tauri::command]
pub fn dive_get_diagnostics(
    state: State<'_, AppState>,
) -> crate::recommendations::dive::DiveDiagnostics {
    state.recommendations.dive().get_diagnostics()
}

#[tauri::command]
pub fn dive_export_trace(state: State<'_, AppState>) -> Result<String, AppError> {
    state
        .recommendations
        .dive()
        .export_trace_json()
        .map_err(AppError::from)
}

#[tauri::command]
pub fn dive_export_dive_trace(state: State<'_, AppState>) -> Result<String, AppError> {
    state
        .recommendations
        .dive()
        .export_detailed_trace_jsonl()
        .map_err(AppError::from)
}

#[tauri::command]
pub fn dive_get_config(state: State<'_, AppState>) -> crate::recommendations::dive::DiveConfig {
    state.recommendations.dive().get_config()
}

#[tauri::command]
pub fn dive_set_popularity_preset(
    state: State<'_, AppState>,
    preset: crate::recommendations::dive::PopularityPreset,
) -> Result<crate::recommendations::dive::DiveConfig, AppError> {
    state
        .recommendations
        .dive()
        .set_popularity_preset(preset)
        .map_err(AppError::from)
}

#[tauri::command]
pub fn dive_set_genre_affinity_preset(
    state: State<'_, AppState>,
    preset: crate::recommendations::dive::GenreAffinityPreset,
) -> Result<crate::recommendations::dive::DiveConfig, AppError> {
    state.recommendations.dive().set_genre_affinity_preset(preset).map_err(AppError::from)
}

#[tauri::command]
pub fn dive_set_discovery_preset(
    state: State<'_, AppState>,
    preset: crate::recommendations::dive::DiscoveryPreset,
) -> Result<crate::recommendations::dive::DiveConfig, AppError> {
    state.recommendations.dive().set_discovery_preset(preset).map_err(AppError::from)
}

#[tauri::command]
pub fn dive_set_language_affinity_preset(
    state: State<'_, AppState>,
    preset: crate::recommendations::dive::LanguageAffinityPreset,
) -> Result<crate::recommendations::dive::DiveConfig, AppError> {
    state.recommendations.dive().set_language_affinity_preset(preset).map_err(AppError::from)
}

#[tauri::command]
pub fn dive_update_config(
    state: State<'_, AppState>,
    config: crate::recommendations::dive::DiveConfig,
) -> crate::recommendations::dive::DiveConfig {
    state.recommendations.dive().update_config(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dive_append_preflight_rejects_stale_before_refill_and_rechecks_afterwards() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            use crate::queue::{
                PlaybackEntry, PlaybackQueue, PlaybackQueueError, PlaybackReplacement, QueueOrigin,
            };
            let queue = PlaybackQueue::new();
            let track = serde_json::from_value(
                serde_json::json!({"id":"a", "title":"A", "artist":"A", "duration_ms":1000}),
            )
            .unwrap();
            let entry = PlaybackEntry {
                id: "current".into(),
                origin: QueueOrigin::Manual,
                track,
            };
            queue
                .replace(
                    0,
                    PlaybackReplacement {
                        entries: vec![entry.clone()],
                        current_index: Some(0),
                        exclusions: vec![],
                    },
                )
                .unwrap();
            let called = std::cell::Cell::new(false);
            let result =
                refill_for_current(&queue, Some("stale"), || async { called.set(true) }).await;
            assert_eq!(result, Err(PlaybackQueueError::StaleCurrent));
            assert!(!called.get());
            refill_for_current(&queue, Some("current"), || async {
                called.set(true);
                let mut next = entry.clone();
                next.id = "new".into();
                queue
                    .replace(
                        1,
                        PlaybackReplacement {
                            entries: vec![entry, next],
                            current_index: Some(1),
                            exclusions: vec![],
                        },
                    )
                    .unwrap();
            })
            .await
            .unwrap();
            assert!(called.get());
            assert_eq!(
                queue.append_dive_with(Some("current"), false, |_, _| panic!("stale commit")),
                Err(PlaybackQueueError::StaleCurrent)
            );
            assert_eq!(queue.state().entries.len(), 2);
        });
    }

    #[test]
    fn genre_enrichment_response_includes_dive_apply_status() {
        let response = GenreEnrichmentResponse {
            resolved: ResolvedGenre {
                genres: vec!["Rock".into()],
                tags: Vec::new(),
                source: "test".into(),
                confidence: None,
                recording_mbid: None,
            },
            dive_apply: Some(crate::recommendations::dive::EnrichmentApplyResult {
                stale: true,
                ..Default::default()
            }),
        };
        let value = serde_json::to_value(&response).unwrap();
        assert_eq!(value["genres"][0], "Rock");
        assert_eq!(value["dive_apply"]["stale"], true);
        let skipped = GenreEnrichmentResponse {
            dive_apply: None,
            ..response
        };
        assert!(serde_json::to_value(skipped).unwrap()["dive_apply"].is_null());
    }

    #[test]
    fn allowed_image_hosts_match_cdn_domains() {
        assert!(is_allowed_image_host("i1.sndcdn.com"));
        assert!(is_allowed_image_host("music-avatars.music.yandex.net"));
        assert!(is_allowed_image_host("avatars.yandex.net"));
        assert!(!is_allowed_image_host(
            "music-avatars.music.yandex.net.example.org"
        ));
        assert!(!is_allowed_image_host("attacker.music.yandex.net"));
        assert!(!is_allowed_image_host("localhost"));
        assert!(!is_allowed_image_host("evil-sndcdn.com"));
    }

    // --- C2.1 regression: map_reservation_error ---

    #[test]
    fn map_reservation_error_disabled_returns_none() {
        let error = crate::recommendations::dive::controller::ReservationError::Disabled;
        assert_eq!(super::map_reservation_error(error), Ok(None));
    }

    #[test]
    fn map_reservation_error_id_exhausted_returns_terminal_error() {
        let error = crate::recommendations::dive::controller::ReservationError::IdExhausted;
        assert_eq!(super::map_reservation_error(error), Ok(None));
    }

    #[test]
    fn map_reservation_error_candidate_missing_returns_none() {
        let error = crate::recommendations::dive::controller::ReservationError::CandidateMissing;
        assert_eq!(super::map_reservation_error(error), Ok(None));
    }

    #[test]
    fn map_reservation_error_candidate_ineligible_returns_none() {
        let error = crate::recommendations::dive::controller::ReservationError::CandidateIneligible;
        assert_eq!(super::map_reservation_error(error), Ok(None));
    }

    // --- C2.1 regression: record_commit_exposure keys on playback_entry_id ---

    fn test_dive_controller() -> crate::recommendations::dive::DiveController {
        use crate::recommendations::dive::LanguageAffinityPreset;
        let db = crate::db::Database::open_in_memory().unwrap();
        let intelligence = std::sync::Arc::new(std::sync::Mutex::new(
            crate::recommendations::intelligence::ListeningIntelligenceEngine::new(
                crate::recommendations::config::RecommendationEngineConfig::default(),
            ),
        ));
        let dive = crate::recommendations::dive::DiveController::new(db, intelligence, None);
        dive.inner.lock().unwrap().config.language_affinity_preset = LanguageAffinityPreset::Flexible;
        dive
    }

    #[test]
    fn record_commit_exposure_finds_exact_entry_not_tail() {
        use crate::queue::{PlaybackEntry, QueueOrigin};
        let dive = test_dive_controller();
        let track_a: crate::sources::Track = serde_json::from_value(
            serde_json::json!({"id":"track-a", "title":"A", "artist":"A", "duration_ms":1000}),
        )
        .unwrap();
        let track_b: crate::sources::Track = serde_json::from_value(
            serde_json::json!({"id":"track-b", "title":"B", "artist":"B", "duration_ms":1000}),
        )
        .unwrap();
        let state = crate::queue::PlaybackState {
            revision: 1,
            entries: vec![
                PlaybackEntry { id: "entry-a".into(), origin: QueueOrigin::Manual, track: track_a.clone() },
                PlaybackEntry { id: "target-id".into(), origin: QueueOrigin::Dive, track: track_b.clone() },
                PlaybackEntry { id: "entry-c".into(), origin: QueueOrigin::Manual, track: track_a },
            ],
            current_index: Some(0),
            exclusions: vec![],
        };
        let result = super::record_commit_exposure(&dive, state, "target-id");
        assert!(result.is_ok());
        let state = result.unwrap().unwrap();
        assert_eq!(state.entries.len(), 3);
        // shown_keys should contain target-id (exposure recorded for the exact entry)
        let g = dive.inner.lock().unwrap();
        assert!(g.shown_keys.contains("target-id"));
        assert!(!g.shown_keys.contains("entry-a"));
        assert!(!g.shown_keys.contains("entry-c"));
    }

    #[test]
    fn record_commit_exposure_missing_entry_no_panic() {
        use crate::queue::{PlaybackEntry, QueueOrigin};
        let dive = test_dive_controller();
        let track: crate::sources::Track = serde_json::from_value(
            serde_json::json!({"id":"track-x", "title":"X", "artist":"X", "duration_ms":1000}),
        )
        .unwrap();
        let state = crate::queue::PlaybackState {
            revision: 1,
            entries: vec![PlaybackEntry {
                id: "entry-x".into(),
                origin: QueueOrigin::Manual,
                track,
            }],
            current_index: Some(0),
            exclusions: vec![],
        };
        // Requesting an id that does not exist must not panic and must not record exposure.
        let result = super::record_commit_exposure(&dive, state, "nonexistent-id");
        assert!(result.is_ok());
        let g = dive.inner.lock().unwrap();
        assert!(!g.shown_keys.contains("nonexistent-id"));
    }

    // --- C2.1 regression: append_dive_with_refill happy path ---

    fn push_buffered_candidate(dive: &crate::recommendations::dive::DiveController) {
        use crate::queue::{PlaybackEntry, QueueOrigin};
        use crate::recommendations::dive::buffer::QueueEntry;
        use crate::recommendations::dive::QueueItemOrigin;
        use crate::recommendations::dive::state::TrackLifecycleStage;
        let track = crate::sources::Track {
            id: "test:track-1".into(),
            title: "Track One".into(),
            artist: "Artist".into(),
            duration_ms: 1000,
            release_year: None,
            thumbnail_url: None,
            avatar_url: None,
            artist_id: None,
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: vec![],
            tags: vec![],
            genre_source: None,
            genre_source_level: None,
            genre_confidence: None,
            recording_mbid: None,
        };
        let identity = crate::recommendations::models::TrackIdentity::from_source_track(&track, "test");
        let mut g = dive.inner.lock().unwrap();
        g.queue.items.push(QueueEntry {
            entry_id: "buffer-entry-1".into(),
            track: identity,
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
    }

    #[test]
    fn append_dive_with_refill_happy_path_commits_reservation() {
        use crate::queue::{PlaybackEntry, PlaybackQueue, PlaybackReplacement, QueueOrigin};
        use crate::recommendations::dive::DiveState;

        let dive = test_dive_controller();
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.config.use_infinite_dive = true;
            g.anchor_revision = 5;
        }
        push_buffered_candidate(&dive);

        let track: crate::sources::Track = serde_json::from_value(
            serde_json::json!({"id":"current-track", "title":"Current", "artist":"Cur", "duration_ms":1000}),
        )
        .unwrap();
        let queue = PlaybackQueue::new();
        queue
            .replace(
                0,
                PlaybackReplacement {
                    entries: vec![PlaybackEntry {
                        id: "current-id".into(),
                        origin: QueueOrigin::Manual,
                        track,
                    }],
                    current_index: Some(0),
                    exclusions: vec![],
                },
            )
            .unwrap();

        let result = tokio::runtime::Runtime::new().unwrap().block_on(async {
            super::append_dive_with_refill(
                &queue,
                &dive,
                Some("current-id"),
                false,
                || async { panic!("refill must not be called when a candidate exists"); },
            )
            .await
        });

        assert!(result.is_ok(), "expected Ok, got {:?}", result);
        let state = result.unwrap().unwrap();
        assert_eq!(state.revision, 2);
        assert_eq!(state.entries.len(), 2);
        assert_eq!(state.entries[1].origin, QueueOrigin::Dive);
        assert_eq!(state.entries[1].track.id, "test:track-1");
        // Buffer entry was consumed by finalization (removed from inner queue items)
        let g = dive.inner.lock().unwrap();
        assert!(!g.queue.items.iter().any(|e| e.entry_id == "buffer-entry-1"));
    }

    // --- C2.1 regression: map_reservation_error explicit classification ---

    #[test]
    fn map_reservation_error_lock_poisoned_returns_error() {
        let error = crate::recommendations::dive::controller::ReservationError::LockPoisoned;
        assert_eq!(
            super::map_reservation_error(error),
            Err(crate::queue::PlaybackQueueError::PersistenceFailed)
        );
    }

    #[test]
    fn map_reservation_error_already_reserved_returns_error() {
        let error = crate::recommendations::dive::controller::ReservationError::AlreadyReserved;
        assert_eq!(
            super::map_reservation_error(error),
            Err(crate::queue::PlaybackQueueError::PersistenceFailed)
        );
    }

    #[test]
    fn map_reservation_error_stale_variants_return_none() {
        for error in [
            crate::recommendations::dive::controller::ReservationError::StaleReservation,
            crate::recommendations::dive::controller::ReservationError::StaleAnchor,
            crate::recommendations::dive::controller::ReservationError::StaleGeneration,
        ] {
            assert_eq!(super::map_reservation_error(error), Ok(None));
        }
    }

    #[test]
    fn map_reservation_error_no_candidate_variants_return_none() {
        for error in [
            crate::recommendations::dive::controller::ReservationError::Disabled,
            crate::recommendations::dive::controller::ReservationError::NotFound,
            crate::recommendations::dive::controller::ReservationError::CandidateMissing,
            crate::recommendations::dive::controller::ReservationError::CandidateIneligible,
            crate::recommendations::dive::controller::ReservationError::IdExhausted,
        ] {
            assert_eq!(super::map_reservation_error(error), Ok(None));
        }
    }
}
