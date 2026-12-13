use serde::Serialize;
use tauri::State;

use crate::error::AppError;
use crate::recommendations::{
    FeedbackType, PopularityTier, RecommendationSettingsSnapshot, ResolvedGenre,
};
use crate::AppState;

#[derive(Debug, Clone, Serialize)]
pub struct FeedbackResponse {
    pub explicit_state: String,
    pub queue_changed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct GenreEnrichmentResponse {
    #[serde(flatten)]
    pub resolved: ResolvedGenre,
    pub dive_apply: Option<crate::recommendations::dive::EnrichmentApplyResult>,
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn feedback_submit(
    _app: tauri::AppHandle,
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
        .recommendations()?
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

    Ok(FeedbackResponse {
        explicit_state: explicit_state.as_str().to_string(),
        queue_changed,
    })
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn feedback_record_listen(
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
    let recommendations = state.recommendations_async().await?.clone();
    tauri::async_runtime::spawn_blocking(move || {
        recommendations.record_listening_session_with_context(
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
    })
    .await
    .map_err(|error| AppError::Recommendation(format!("listening feedback task: {error}")))?
}

#[tauri::command]
pub fn track_explicit_state(state: State<'_, AppState>, artist: String, title: String) -> String {
    let Some(recommendations) = state.try_recommendations() else {
        return "none".to_string();
    };
    recommendations
        .get_track_explicit_state(&artist, &title)
        .as_str()
        .to_string()
}

/** Asynchronously resolve genre metadata for a single track (current or
upcoming). Playback never waits on this; the frontend applies the returned
genres when they arrive. Results are cached in SQLite. */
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
        .recommendations()?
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

/** Anchor revision captured by the frontend before an asynchronous genre
lookup. Passing it back lets the backend reject results for an old context. */

#[tauri::command]
pub async fn recommendation_settings_get(
    state: State<'_, AppState>,
) -> Result<RecommendationSettingsSnapshot, AppError> {
    let recommendations = state.recommendations_async().await?.clone();
    tauri::async_runtime::spawn_blocking(move || recommendations.settings_snapshot())
        .await
        .map_err(|error| AppError::Recommendation(format!("recommendation settings task: {error}")))
}

#[tauri::command]
pub fn recommendation_data_clear(
    state: State<'_, AppState>,
) -> Result<RecommendationSettingsSnapshot, AppError> {
    state.recommendations()?.clear_collected_data()
}

#[tauri::command]
pub fn recommendation_set_token(
    state: State<'_, AppState>,
    token: Option<String>,
) -> Result<RecommendationSettingsSnapshot, AppError> {
    state.recommendations()?.set_listenbrainz_token(token)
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
    let core = state.core_async().await.map_err(|err| err.to_string())?;
    let response = core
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
