pub mod audio;
pub mod auth;
mod commands;
pub mod config;
pub mod db;
pub mod error;
pub mod genre;
pub mod http_pool;
pub mod logging;
pub mod queue;
pub mod recommendations;
pub mod sources;
pub mod startup;
pub mod updater;
pub mod window_occlusion;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use audio::loudness::AudioSettings;
use audio::PrefetchSlot;
use db::Database;
use http_pool::HttpPool;
use logging::LoggingGuard;
use recommendations::RecommendationEngine;
use sources::router::SourceRouter;
use sources::soundcloud::SoundCloudSource;
use sources::yandex::YandexSource;
use sources::MusicSource;
use tauri::{Emitter, Manager};

static WINDOW_MINIMIZED: AtomicBool = AtomicBool::new(false);

pub struct AppState {
    pub engine: audio::AudioEngine,
    pub source: Arc<dyn MusicSource>,
    pub pool: HttpPool,
    pub db: Database,
    pub prefetch: Arc<PrefetchSlot>,
    pub recommendations: RecommendationEngine,
    pub playback_queue: queue::PlaybackQueue,
    pub search_sources: [Arc<dyn MusicSource>; 2],
    pub search_tasks: std::sync::Mutex<Vec<tauri::async_runtime::JoinHandle<()>>>,
    pub search_config: config::SearchConfig,
    pub sources_config: config::SourcesConfig,
}

pub fn run() {
    startup::init_clock();
    let _logging = LoggingGuard::init();
    startup::mark("logging_ready");

    // Overlap config, SQLite, HTTP pool, queue and recommendation hydration with WebView2 creation.
    let bootstrap_handle = std::thread::Builder::new()
        .name("backend-bootstrap".to_string())
        .spawn(|| -> Result<_, String> {
            updater::cleanup_old_executable();

            let config = config::Config::load();
            if let Err(err) = config.validate() {
                tracing::warn!(error = %err, "invalid configuration");
            }
            tracing::info!(path = ?config::Config::config_path(), "configuration loaded");
            startup::mark("config_loaded");

            let db = config::Config::db_path()
                .and_then(|path| match Database::open(&path) {
                    Ok(db) => {
                        tracing::info!(path = ?path, "sqlite database initialized");
                        Some(db)
                    }
                    Err(err) => {
                        tracing::error!(error = %err, "failed to open sqlite db; falling back to in-memory");
                        None
                    }
                })
                .unwrap_or_else(|| Database::open_in_memory().expect("in-memory sqlite"));
            startup::mark("db_opened");

            let pool = HttpPool::new().expect("http pool");
            startup::mark("http_pool_ready");

            let initial_audio_settings = db
                .get_setting("audio_loudness_settings")
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<AudioSettings>(&raw).ok())
                .map(AudioSettings::sanitized)
                .unwrap_or_default();
            tracing::info!(
                yandex_enabled = config.sources.yandex_enabled,
                soundcloud_enabled = config.sources.soundcloud_enabled,
                "configured music sources"
            );
            let yandex_concrete = Arc::new(
                YandexSource::new().map_err(|_| "failed to initialize Yandex Music".to_string())?,
            );
            let yandex: Arc<dyn MusicSource> = yandex_concrete.clone();
            let soundcloud: Arc<dyn MusicSource> = Arc::new(SoundCloudSource::from_pool(&pool));
            let source: Arc<dyn MusicSource> = Arc::new(SourceRouter::with_secondary_enabled(
                Arc::clone(&yandex),
                Arc::clone(&soundcloud),
                config.sources.soundcloud_enabled,
            ));
            startup::mark("sources_ready");

            let playback_queue = queue::PlaybackQueue::with_db(db.clone());
            startup::mark("queue_ready");

            let recommendations = RecommendationEngine::new(
                db.clone(),
                pool.clone(),
                config.clone(),
                Arc::clone(&source),
            );
            startup::mark("recommendations_ready");

            Ok((
                config,
                db,
                pool,
                initial_audio_settings,
                yandex_concrete,
                yandex,
                soundcloud,
                source,
                playback_queue,
                recommendations,
            ))
        })
        .expect("spawn backend bootstrap thread");
    let mut bootstrap_handle = Some(bootstrap_handle);

    tauri::Builder::default()
        .on_page_load(|_window, payload| {
            let stage = match payload.event() {
                tauri::webview::PageLoadEvent::Started => "page_load_started",
                tauri::webview::PageLoadEvent::Finished => "page_load_finished",
            };
            startup::mark(stage);
        })
        .setup(move |app| {
            startup::mark("setup_start");
            let (
                config,
                db,
                pool,
                initial_audio_settings,
                yandex_concrete,
                yandex,
                soundcloud,
                source,
                playback_queue,
                recommendations,
            ) = bootstrap_handle
                .take()
                .expect("bootstrap handle")
                .join()
                .map_err(|_| std::io::Error::other("backend bootstrap thread panicked"))?
                .map_err(std::io::Error::other)?;

            let handle = app.handle().clone();
            let peaks_handle = app.handle().clone();
            let state_fn: audio::StateFn = Arc::new(move |state| {
                let _ = handle.emit("player:state", state);
            });
            let peaks_fn: audio::PeaksFn = Arc::new(move |peaks| {
                if !WINDOW_MINIMIZED.load(Ordering::Relaxed) && !window_occlusion::is_occluded() {
                    let _ = peaks_handle.emit("player:peaks", peaks);
                }
            });
            // Resolver used when a stream link expires (401/403) mid-track.
            let current_track_id = Arc::new(std::sync::Mutex::new(String::new()));
            let refresher_track = current_track_id.clone();
            let refresher_source = Arc::clone(&source);
            let refresher_pool = pool.clone();
            let last_refresh_ms = Arc::new(std::sync::atomic::AtomicU64::new(0));
            let refresher: audio::UrlRefresher = Arc::new(move || {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                // Guard against a refresh storm: at most one refresh per 5 s.
                if now.saturating_sub(last_refresh_ms.load(std::sync::atomic::Ordering::Relaxed))
                    < 5_000
                {
                    return None;
                }
                let track_id = refresher_track.lock().ok()?.clone();
                if track_id.is_empty() {
                    return None;
                }
                last_refresh_ms.store(now, std::sync::atomic::Ordering::Relaxed);
                let info = refresher_pool
                    .runtime()
                    .block_on(refresher_source.resolve(&track_id))
                    .ok()?;
                tracing::warn!(
                    event = "stream_link_refresh",
                    "refreshing expired stream link"
                );
                Some(info.url)
            });
            let engine = audio::AudioEngine::new(
                state_fn,
                peaks_fn,
                pool.clone(),
                Some(db.clone()),
                initial_audio_settings,
                config.audio.clone(),
                Some(refresher),
                current_track_id,
            );
            let prefetch = PrefetchSlot::new();
            startup::mark("audio_ready");
            let queue_handle = app.handle().clone();
            recommendations.dive().set_playback_sync(
                playback_queue.clone(),
                prefetch.clone(),
                Arc::new(move |state| { let _ = queue_handle.emit("playback:queue", state); }),
            );
            let dive = recommendations.dive();
            dive.revalidate_playback_language(dive.anchor_revision());
            let recovery_handle = app.handle().clone();
            recommendations.dive().set_recovery_notify(Arc::new(move || {
                let _ = recovery_handle.emit("dive:recovered", ());
            }));
            let detailed_trace_enabled = matches!(
                config
                    .general
                    .log_level
                    .trim()
                    .to_ascii_lowercase()
                    .as_str(),
                "debug" | "trace"
            ) || tracing::enabled!(
                target: "recommendations::trace",
                tracing::Level::DEBUG
            );
            if detailed_trace_enabled {
                match config::Config::dive_trace_path() {
                    Some(path) => {
                        if let Err(error) = recommendations.dive().enable_detailed_trace(path) {
                            tracing::warn!(%error, "failed to enable detailed Dive trace");
                        } else {
                            tracing::info!(
                                path = ?config::Config::dive_trace_path(),
                                "detailed Dive trace enabled"
                            );
                        }
                    }
                    None => tracing::warn!("could not resolve detailed Dive trace directory"),
                }
            }
            if config.sources.yandex_enabled {
                let ym_prov = Arc::new(
                    recommendations::providers::yandex::YandexRecommendationProvider::new(
                        yandex_concrete,
                    ),
                );
                recommendations.dive().set_provider(Some(Arc::new(
                    recommendations::providers::RegisteredProvider {
                        id: recommendations::providers::yandex::YANDEX_PROVIDER_ID,
                        enabled: true,
                        catalog: ym_prov.clone(),
                        recommendations: ym_prov.clone(),
                        resolver: ym_prov,
                    },
                )));
            }
            app.manage(AppState {
                engine,
                source,
                pool,
                db: db.clone(),
                prefetch,
                recommendations,
                playback_queue,
                search_sources: [yandex, soundcloud],
                search_tasks: std::sync::Mutex::new(Vec::new()),
                search_config: config.search.clone(),
                sources_config: config.sources.clone(),
            });
            #[cfg(windows)]
            {
                let occlusion_app = app.handle().clone();
                match app.get_webview_window("main") {
                    Some(window) => match window.hwnd() {
                        Ok(hwnd) => window_occlusion::start_monitor(occlusion_app, hwnd.0 as isize),
                        Err(error) => {
                            tracing::warn!(%error, "failed to resolve main window handle for occlusion detection")
                        }
                    },
                    None => tracing::warn!("main window unavailable for occlusion detection"),
                }
            }
            startup::mark("setup_end");
            Ok(())
        })
        .on_window_event(|window, event| {
            if matches!(
                event,
                tauri::WindowEvent::Resized(_)
                    | tauri::WindowEvent::Moved(_)
                    | tauri::WindowEvent::Focused(_)
            ) {
                if let Ok(minimized) = window.is_minimized() {
                    let prev = WINDOW_MINIMIZED.swap(minimized, Ordering::Relaxed);
                    if prev != minimized {
                        let _ = window.emit("window:minimized", minimized);
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            auth::yandex_auth_start,
            auth::yandex_auth_status,
            auth::yandex_auth_open_browser,
            auth::yandex_auth_disconnect,
            commands::listenbrainz_open_page,
            commands::listenbrainz_validate_token,
            commands::search,
            commands::search_stream,
            commands::search_artist_popular,
            commands::search_artist_recent,
            commands::search_artist_avatar,
            commands::fetch_image,
            commands::play_track,
            commands::prefetch_track,
            commands::player_pause,
            commands::player_resume,
            commands::player_seek,
            commands::player_set_volume,
            commands::player_stop,
            commands::toggle_fullscreen,
            commands::window_minimize,
            commands::window_toggle_maximize,
            commands::window_close,
            commands::window_is_maximized,
            commands::window_is_minimized,
            commands::window_is_occluded,
            commands::window_set_title,
            commands::feedback_submit,
            commands::feedback_record_listen,
            commands::track_explicit_state,
            commands::enrich_track_genre,
            commands::dive_anchor_revision,
            commands::dive_session_anchor_exists,
            commands::recommendation_settings_get,
            commands::recommendation_data_clear,
            commands::recommendation_set_token,
            commands::dive_enable,
            commands::dive_set_seed,
            commands::dive_restore_anchor,
            commands::dive_playback_start,
            commands::dive_disable,
            commands::dive_get_state,
            commands::dive_append_to_playback_queue,
            commands::playback_queue_get,
            commands::next_authorized_playback,
            commands::playback_queue_replace,
            commands::dive_get_diagnostics,
            #[cfg(debug_assertions)]
            logging::dive_log_snapshot,
            commands::dive_export_trace,
            commands::dive_get_config,
            commands::dive_set_popularity_preset,
            commands::dive_set_genre_affinity_preset,
            commands::dive_set_discovery_preset,
            commands::dive_set_language_affinity_preset,
            commands::dive_set_experimental_russian_rotor,
            commands::dive_update_config,
            commands::audio_settings_get,
            commands::audio_settings_set,
            startup::startup_mark,
            updater::updater_check,
            updater::updater_install,
            updater::updater_cancel
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
