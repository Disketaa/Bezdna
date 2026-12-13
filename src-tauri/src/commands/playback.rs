use std::sync::atomic::Ordering;
use std::time::Instant;

use tauri::State;

use crate::audio::hls_reader::HlsSession;
use crate::audio::loudness::AudioSettings;
use crate::audio::{analyze_prefetched_hls, is_hls_url, EngineCommand, PrefetchEntry};
use crate::error::AppError;
use crate::AppState;

#[tauri::command]
pub async fn next_authorized_playback(
    state: State<'_, AppState>,
    current_entry_id: Option<String>,
) -> Result<(u64, Option<String>), crate::queue::PlaybackQueueError> {
    let core = state
        .core_async()
        .await
        .map_err(|_| crate::queue::PlaybackQueueError::LockPoisoned)?;
    if let Some(recs) = state.try_recommendations() {
        return recs
            .dive()
            .next_authorized_playback(&core.playback_queue, current_entry_id.as_deref());
    }
    state
        .recommendations_async()
        .await
        .map_err(|_| crate::queue::PlaybackQueueError::LockPoisoned)?
        .dive()
        .next_authorized_playback(&core.playback_queue, current_entry_id.as_deref())
}

#[tauri::command]
pub async fn play_track(
    state: State<'_, AppState>,
    track_id: String,
    duration_ms: u64,
    crossfade_ms: Option<u64>,
    play_seq: Option<u64>,
    playback_entry_id: Option<String>,
    automatic: Option<bool>,
) -> Result<(), AppError> {
    use crate::queue::PlaybackTarget;
    let core = state.core_async().await?;
    let crossfade_ms = crossfade_ms.unwrap_or(0);
    let play_seq = play_seq.unwrap_or(0);
    let automatic = automatic.unwrap_or(false);
    let request_started = Instant::now();
    let trace_stage = |stage: &str, started: Instant| {
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        crate::audio::diagnostics::diagnostic!({"event": "playback_transition", "play_seq": play_seq,
            "playback_entry_id": playback_entry_id, "stage": stage,
            "elapsed_ms": elapsed_ms});
        tracing::debug!(target: "dive", play_seq, stage, elapsed_ms, "[PLAYBACK_TRANSITION]");
    };
    let rejected = || AppError::Audio("queue playback target no longer authorized".into());
    let authorize = |entry_id: &str, publish: &mut dyn FnMut()| -> Result<(), AppError> {
        if let Some(recs) = state.try_recommendations() {
            return recs
                .dive()
                .with_authorized_playback(
                    &core.playback_queue,
                    PlaybackTarget::Current,
                    entry_id,
                    &track_id,
                    automatic,
                    publish,
                )
                .map_err(|error| {
                    AppError::Audio(format!("queue playback authorization failed: {error:?}"))
                })?
                .ok_or_else(rejected);
        }
        // Manual/pinned playback proceeds without waiting for RecommendationEngine readiness.
        core.playback_queue
            .with_playback_target(PlaybackTarget::Current, entry_id, &track_id, false, || {
                publish()
            })
            .map_err(|error| {
                AppError::Audio(format!("queue playback authorization failed: {error:?}"))
            })?
            .ok_or_else(rejected)
    };
    let generation = if let Some(entry_id) = playback_entry_id.as_deref() {
        let mut generation = None;
        authorize(entry_id, &mut || {
            generation = Some(core.engine.begin_play())
        })?;
        generation.expect("authorized playback generation")
    } else if automatic {
        return Err(rejected());
    } else {
        core.engine.begin_play()
    };
    trace_stage("authorize_entry", request_started);
    if let Some(recs) = state.try_recommendations() {
        recs.begin_playback(&track_id);
    }
    let is_superseded = || !core.engine.is_current_play(generation);
    let dispatch = |command| {
        if is_superseded() {
            return Ok(());
        }
        let started = Instant::now();
        let result = if let Some(entry_id) = playback_entry_id.as_deref() {
            let mut command = Some(command);
            authorize(entry_id, &mut || {
                if let Some(command) = command.take() {
                    core.engine.send_play(command, generation);
                }
            })
        } else {
            core.engine.send_play(command, generation);
            Ok(())
        };
        trace_stage("authorize_and_dispatch_audio", started);
        result
    };

    let started = Instant::now();
    let prefetched = core
        .prefetch
        .take_if_matches(&track_id, playback_entry_id.as_deref());
    trace_stage(
        if prefetched.is_some() {
            "prefetch_hit"
        } else {
            "prefetch_miss"
        },
        started,
    );
    if let Some(hit) = prefetched {
        if is_superseded() {
            return Ok(());
        }
        tracing::info!(track_id = %track_id, is_hls = hit.is_hls, "prefetch hit on play_track");
        return dispatch(EngineCommand::Play {
            track_id: track_id.clone(),
            url: hit.url,
            duration_ms,
            is_hls: hit.is_hls,
            prefetched: hit.hls,
            prefetched_bytes: hit.progressive,
            prefetched_total: hit.progressive_total,
            crossfade_ms,
            play_seq,
        });
    }

    let started = Instant::now();
    let info = core.source.resolve(&track_id).await;
    trace_stage("resolve_stream", started);
    if is_superseded() {
        return Ok(());
    }
    let info = info?;
    let is_hls = info.mime == "audio/mpegurl" || is_hls_url(&info.url);

    if is_hls {
        let pool = core.pool.clone();
        let url = info.url.clone();
        let started = Instant::now();
        let opened =
            tauri::async_runtime::spawn_blocking(move || HlsSession::open(pool, url, false)).await;
        trace_stage("open_hls", started);
        if is_superseded() {
            return Ok(());
        }
        let opened = opened.map_err(|err| AppError::Audio(format!("hls task: {err}")))?;
        match opened {
            Ok(session) => {
                return dispatch(EngineCommand::Play {
                    track_id: track_id.clone(),
                    url: info.url,
                    duration_ms,
                    is_hls: true,
                    prefetched: Some(session),
                    prefetched_bytes: None,
                    prefetched_total: None,
                    crossfade_ms,
                    play_seq,
                });
            }
            Err(err) => {
                tracing::warn!(track_id = %track_id, error = %err, "hls open failed; refreshing stream url");
                core.source.invalidate_stream(&track_id);
                let started = Instant::now();
                let fresh = core.source.resolve(&track_id).await;
                trace_stage("resolve_stream_retry", started);
                if is_superseded() {
                    return Ok(());
                }
                let fresh = fresh?;
                let fresh_hls = fresh.mime == "audio/mpegurl" || is_hls_url(&fresh.url);
                return dispatch(EngineCommand::Play {
                    track_id: track_id.clone(),
                    url: fresh.url,
                    duration_ms,
                    is_hls: fresh_hls,
                    prefetched: None,
                    prefetched_bytes: None,
                    prefetched_total: None,
                    crossfade_ms,
                    play_seq,
                });
            }
        }
    }

    dispatch(EngineCommand::Play {
        track_id: track_id.clone(),
        url: info.url,
        duration_ms,
        is_hls: false,
        prefetched: None,
        prefetched_bytes: None,
        prefetched_total: None,
        crossfade_ms,
        play_seq,
    })
}

#[tauri::command]
pub async fn prefetch_track(
    state: State<'_, AppState>,
    track_id: String,
    entry_id: String,
    current_entry_id: String,
) -> Result<&'static str, AppError> {
    let core = state.core_async().await?;
    let target = crate::queue::PlaybackTarget::PrefetchFrom(&current_entry_id);
    let automatic = entry_id != current_entry_id;
    let valid_until = track_id
        .starts_with("ym:")
        .then(|| std::time::Instant::now() + std::time::Duration::from_secs(60));
    if core.engine.startup_active.load(Ordering::Acquire) {
        return Ok("deferred");
    }
    let generation = if let Some(recs) = state.try_recommendations() {
        recs.dive().with_authorized_playback(
            &core.playback_queue,
            target,
            &entry_id,
            &track_id,
            automatic,
            || core.prefetch.begin(),
        )
    } else {
        core.playback_queue
            .with_playback_target(target, &entry_id, &track_id, false, || {
                core.prefetch.begin()
            })
    }
    .map_err(|error| AppError::Audio(format!("queue prefetch authorization failed: {error:?}")))?;
    let Some(generation) = generation else {
        return Ok("superseded");
    };

    let info = core.source.resolve(&track_id).await?;
    if core.engine.startup_active.load(Ordering::Acquire) {
        return Ok("deferred");
    }
    let is_hls = info.mime == "audio/mpegurl" || is_hls_url(&info.url);
    let hls = if is_hls {
        let pool = core.pool.clone();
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
    let (progressive, progressive_total) = if is_hls {
        (None, None)
    } else {
        const PREFETCH_BYTES: usize = 512 * 1024;
        let mut response = core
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
        let total = if response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
            response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(crate::audio::http_reader::parse_content_range_total)
        } else {
            response.content_length().filter(|&n| n > 0)
        };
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
        (Some(bytes), total)
    };

    if !core.engine.startup_active.load(Ordering::Acquire) {
        if let Some(ref session) = hls {
            let db = core.db.clone();
            let tid = track_id.clone();
            let url = info.url.clone();
            let hls_ref = session.clone();
            tauri::async_runtime::spawn_blocking(move || {
                analyze_prefetched_hls(&db, &tid, &url, &hls_ref);
            });
        }
        let publish = || {
            core.prefetch.set_if_current(
                generation,
                PrefetchEntry {
                    track_id: track_id.clone(),
                    playback_entry_id: entry_id.clone(),
                    url: info.url.clone(),
                    is_hls,
                    hls: hls.clone(),
                    progressive,
                    progressive_total,
                    valid_until,
                },
            )
        };
        let stored = if let Some(recs) = state.try_recommendations() {
            recs.dive().with_authorized_playback(
                &core.playback_queue,
                target,
                &entry_id,
                &track_id,
                automatic,
                publish,
            )
        } else {
            core.playback_queue
                .with_playback_target(target, &entry_id, &track_id, false, publish)
        };
        if !matches!(stored, Ok(Some(true))) {
            if let Some(session) = hls {
                session.cancel();
            }
        }
        return stored
            .map(|stored| {
                if stored == Some(true) {
                    "ready"
                } else {
                    "superseded"
                }
            })
            .map_err(|error| {
                AppError::Audio(format!("queue prefetch authorization failed: {error:?}"))
            });
    }
    if let Some(session) = hls {
        session.cancel();
    }
    Ok("deferred")
}

#[tauri::command]
pub fn player_pause(state: State<AppState>) {
    if let Some(core) = state.try_core() {
        core.engine.send(EngineCommand::Pause);
    }
}

#[tauri::command]
pub fn player_resume(state: State<AppState>) {
    if let Some(core) = state.try_core() {
        core.engine.send(EngineCommand::Resume);
    }
}

#[tauri::command]
pub fn player_seek(state: State<AppState>, position_ms: u64) {
    if let Some(core) = state.try_core() {
        core.engine.send(EngineCommand::Seek { position_ms });
    }
}

#[tauri::command]
pub fn player_set_volume(state: State<AppState>, volume: f32) {
    if let Some(core) = state.try_core() {
        core.engine.send(EngineCommand::SetVolume { volume });
    }
}

#[tauri::command]
pub fn player_stop(state: State<AppState>) {
    if let Some(core) = state.try_core() {
        core.prefetch.clear();
        core.engine.send(EngineCommand::Stop);
    }
}

#[tauri::command]
pub fn audio_settings_get(state: State<'_, AppState>) -> AudioSettings {
    state
        .core()
        .map(|core| core.engine.loudness_settings.load())
        .unwrap_or_default()
}

#[tauri::command]
pub fn audio_settings_set(
    state: State<'_, AppState>,
    settings: AudioSettings,
) -> Result<AudioSettings, AppError> {
    let core = state.core()?;
    let clean = settings.sanitized();
    let json = serde_json::to_string(&clean)
        .map_err(|err| AppError::Config(format!("serialize audio settings: {err}")))?;
    core.db.set_setting("audio_loudness_settings", &json)?;
    core.engine
        .send(EngineCommand::UpdateLoudnessSettings(clean));
    Ok(clean)
}
