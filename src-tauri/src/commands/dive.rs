use std::time::Instant;

use tauri::State;

use crate::error::AppError;
use crate::AppState;

#[tauri::command]
pub fn dive_anchor_revision(state: State<'_, AppState>) -> u64 {
    state
        .recommendations()
        .map(|recs| recs.dive().anchor_revision())
        .unwrap_or(0)
}

/** Whether a Session Anchor currently exists. The frontend uses this to decide
whether clearing the queue must preserve the musical context or fall back
to the current track / personal profile. */
#[tauri::command]
pub fn dive_session_anchor_exists(state: State<'_, AppState>) -> bool {
    state
        .recommendations()
        .map(|recs| recs.dive().session_anchor().is_some())
        .unwrap_or(false)
}

#[tauri::command]
pub async fn dive_enable(
    state: State<'_, AppState>,
    track: Option<crate::sources::Track>,
) -> Result<crate::recommendations::dive::DiveState, AppError> {
    Ok(state
        .recommendations_async()
        .await?
        .dive()
        .enable_with_seed(
            crate::recommendations::dive::DiveSeedContext::from_track(track.as_ref()),
            crate::db::now_epoch(),
        )
        .await)
}

#[tauri::command]
pub fn dive_restore_anchor(state: State<'_, AppState>, track: crate::sources::Track) {
    if let Ok(recs) = state.recommendations() {
        recs.dive().restore_missing_anchor(
            crate::recommendations::dive::DiveSeedContext::from_track(Some(&track)),
        );
    }
}

#[derive(serde::Deserialize)]
pub struct DiveArtistSeed {
    ids: Vec<String>,
    provider: String,
}

#[tauri::command]
pub async fn dive_set_seed(
    state: State<'_, AppState>,
    track: Option<crate::sources::Track>,
    manual: bool,
    genre: Option<String>,
    artist: Option<String>,
    artist_seed: Option<DiveArtistSeed>,
    reason: Option<String>,
) -> Result<(), AppError> {
    let dive = state.recommendations_async().await?.dive().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if manual {
            if let Some(track) = track.as_ref() {
                use crate::recommendations::listening::{
                    InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
                };
                let now = crate::db::now_epoch();
                let provider = crate::recommendations::models::provider_for_track_id(&track.id);
                let identity = crate::recommendations::models::TrackIdentity::from_source_track(
                    track, provider,
                );
                let nonce = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                dive.on_playback_event(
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
        let repeat = dive.set_seed_context_explicit(seed, reason, manual);

        if repeat {
            dive.rebuild_after_manual_reselection(crate::db::now_epoch());
        }
    })
    .await
    .map_err(|error| AppError::Recommendation(format!("Dive seed task: {error}")))
}

#[tauri::command]
pub async fn dive_playback_start(
    state: State<'_, AppState>,
    track: crate::sources::Track,
    playback_id: String,
    playback_entry_id: Option<String>,
    recommended: bool,
) -> Result<(), AppError> {
    use crate::recommendations::listening::{
        InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
    };
    let now = crate::db::now_epoch();
    let provider = crate::recommendations::models::provider_for_track_id(&track.id);
    let identity =
        crate::recommendations::models::TrackIdentity::from_source_track(&track, provider);
    let dive = state.recommendations_async().await?.dive().clone();
    tauri::async_runtime::spawn_blocking(move || {
        dive.try_on_playback_event_with_entry(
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
            playback_entry_id.as_deref(),
        )
    })
    .await
    .map_err(|error| AppError::Recommendation(format!("playback feedback task: {error}")))??;
    Ok(())
}

#[tauri::command]
pub fn dive_disable(state: State<'_, AppState>) -> crate::recommendations::dive::DiveState {
    state
        .recommendations()
        .map(|recs| recs.dive().disable())
        .unwrap_or(crate::recommendations::dive::DiveState::Disabled)
}

#[tauri::command]
pub async fn dive_get_state(
    state: State<'_, AppState>,
) -> Result<crate::recommendations::dive::DiveState, AppError> {
    Ok(state
        .recommendations_async()
        .await
        .map(|recs| recs.dive().get_state())
        .unwrap_or(crate::recommendations::dive::DiveState::Disabled))
}

#[tauri::command]
pub async fn dive_append_to_playback_queue(
    state: State<'_, AppState>,
    current_entry_id: Option<String>,
    select_new: bool,
) -> Result<Option<DiveAppendReceipt>, crate::queue::PlaybackQueueError> {
    let core = state
        .core_async()
        .await
        .map_err(|_| crate::queue::PlaybackQueueError::LockPoisoned)?;
    let dive = state
        .recommendations_async()
        .await
        .map_err(|_| crate::queue::PlaybackQueueError::LockPoisoned)?
        .dive();
    append_dive_with_refill(
        &core.playback_queue,
        dive,
        current_entry_id.as_deref(),
        select_new,
        || dive.refill_after_unsuccessful_append(crate::db::now_epoch()),
    )
    .await
}

#[derive(Debug, PartialEq, serde::Serialize)]
pub struct DiveAppendReceipt {
    pub state: crate::queue::PlaybackState,
    pub playback_entry_id: String,
}

/** Records the buffered-track exposure for a committed reservation and returns
the committed snapshot. The exposure is keyed by the exact committed
occurrence id, not by the queue tail, so replay (AlreadyCommitted /
reconciliation) does not double-count. The exposure write takes a separate
transaction guard after the append has finalized. */
pub(super) fn record_commit_exposure(
    dive: &crate::recommendations::dive::DiveController,
    state: crate::queue::PlaybackState,
    playback_entry_id: &str,
) -> Result<Option<DiveAppendReceipt>, crate::queue::PlaybackQueueError> {
    let now = crate::db::now_epoch();
    if let Some(entry) = state.entries.iter().find(|entry| {
        entry.id == playback_entry_id && entry.origin == crate::queue::QueueOrigin::Dive
    }) {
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
    Ok(Some(DiveAppendReceipt {
        state,
        playback_entry_id: playback_entry_id.into(),
    }))
}

pub(crate) async fn append_dive_with_refill<F, Fut>(
    queue: &crate::queue::PlaybackQueue,
    dive: &crate::recommendations::dive::DiveController,
    current_entry_id: Option<&str>,
    select_new: bool,
    refill: F,
) -> Result<Option<DiveAppendReceipt>, crate::queue::PlaybackQueueError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let _append = dive.append_gate().lock().await;
    use crate::queue::PlaybackQueueError as Q;
    use crate::recommendations::dive::controller::{DiveCommitError as C, ReservationError as R};

    if let Err(error) = dive.retry_buffered_exposure() {
        tracing::warn!(%error, "failed to retry pending Dive queue exposure");
    }

    const MAX_ATTEMPTS: usize = 3;
    let mut refill = Some(refill);
    let mut last_retry = Q::DiveContextChanged;
    for _ in 0..MAX_ATTEMPTS {
        // Reconcile before cursor validation: the original commit may have advanced it.
        let reservation = match dive.outstanding_append().map_err(|_| Q::LockPoisoned)? {
            Some(persisted) => persisted,
            None => {
                let anchor_revision = dive.append_anchor_revision().map_err(|_| Q::LockPoisoned)?;
                let snapshot = queue.try_state()?;
                snapshot.validate_dive_current(current_entry_id)?;
                let mut prepared = dive.prepare_reservation(&snapshot);
                if matches!(prepared, Ok(None)) {
                    let Some(refill) = refill.take() else {
                        return Ok(None);
                    };
                    if dive.append_anchor_revision().map_err(|_| Q::LockPoisoned)?
                        != anchor_revision
                    {
                        last_retry = Q::DiveContextChanged;
                        continue;
                    }
                    queue.try_state()?.validate_dive_current(current_entry_id)?;
                    let refill_started = Instant::now();
                    refill().await;
                    let elapsed_ms = refill_started.elapsed().as_secs_f64() * 1000.0;
                    crate::audio::diagnostics::diagnostic!({
                        "event": "playback_transition",
                        "stage": "recommendation_wait",
                        "elapsed_ms": elapsed_ms,
                    });
                    tracing::debug!(
                        target: "dive",
                        stage = "recommendation_wait",
                        elapsed_ms,
                        "[PLAYBACK_TRANSITION]"
                    );
                    let snapshot = queue.try_state()?;
                    snapshot.validate_dive_current(current_entry_id)?;
                    // Refill can start a generation. Reserve against the one it publishes.
                    if dive.append_anchor_revision().map_err(|_| Q::LockPoisoned)?
                        != anchor_revision
                    {
                        return Err(Q::DiveContextChanged);
                    }
                    prepared = dive.prepare_reservation(&snapshot);
                }
                match prepared {
                    Ok(Some(reservation)) => reservation,
                    Ok(None) => return Ok(None),
                    Err(R::AlreadyReserved) => {
                        last_retry = Q::ReservationBusy;
                        // Inspect the actual slot again rather than guessing its identity.
                        continue;
                    }
                    Err(error) => return map_reservation_error(error),
                }
            }
        };
        match dive.commit_reservation(queue, reservation.reservation_id, select_new) {
            Ok(state) => {
                let receipt = record_commit_exposure(dive, state, &reservation.playback_entry_id);
                dive.maybe_schedule_proactive_refill(crate::db::now_epoch());
                return receipt;
            }
            Err(C::AlreadyCommitted {
                state,
                playback_entry_id,
            }) => {
                let receipt = record_commit_exposure(dive, *state, &playback_entry_id);
                dive.maybe_schedule_proactive_refill(crate::db::now_epoch());
                return receipt;
            }
            Err(C::DurableEntryMissing {
                reservation_id,
                playback_entry_id,
            }) => {
                // A second call for this ID follows only the Persisted branch, not CAS.
                if let Err(C::AlreadyCommitted {
                    state,
                    playback_entry_id,
                }) = dive.commit_reservation(queue, reservation_id, select_new)
                {
                    return record_commit_exposure(dive, *state, &playback_entry_id);
                }
                return Err(Q::DurableEntryNeedsReconciliation {
                    reservation_id,
                    playback_entry_id,
                });
            }
            Err(C::Queue(error @ (Q::RevisionConflict { .. } | Q::DuplicateEntryId { .. }))) => {
                last_retry = error;
            }
            Err(C::Queue(error)) => return Err(error),
            Err(C::Reservation(R::AlreadyReserved)) => last_retry = Q::ReservationBusy,
            Err(C::Reservation(
                R::NotFound
                | R::StaleReservation
                | R::StaleAnchor
                | R::StaleGeneration
                | R::CandidateMissing
                | R::CandidateIneligible,
            )) => last_retry = Q::DiveContextChanged,
            Err(C::Reservation(error)) => return map_reservation_error(error),
        }
    }
    Err(last_retry)
}

pub(super) fn map_reservation_error(
    error: crate::recommendations::dive::controller::ReservationError,
) -> Result<Option<DiveAppendReceipt>, crate::queue::PlaybackQueueError> {
    use crate::queue::PlaybackQueueError as Q;
    use crate::recommendations::dive::controller::ReservationError as R;
    match error {
        R::Disabled => Ok(None),
        R::AlreadyReserved => Err(Q::ReservationBusy),
        R::LockPoisoned => Err(Q::LockPoisoned),
        R::IdExhausted => Err(Q::ReservationIdExhausted),
        R::NotFound
        | R::StaleReservation
        | R::StaleAnchor
        | R::StaleGeneration
        | R::CandidateMissing
        | R::CandidateIneligible => Err(Q::DiveContextChanged),
    }
}

#[cfg(test)]
pub(super) async fn refill_for_current<F, Fut>(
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
pub async fn playback_queue_get(
    state: State<'_, AppState>,
) -> Result<crate::queue::PlaybackState, crate::queue::PlaybackQueueError> {
    let core = state
        .core_async()
        .await
        .map_err(|_| crate::queue::PlaybackQueueError::LockPoisoned)?;
    core.playback_queue.try_state()
}

#[tauri::command]
pub async fn playback_queue_replace(
    state: State<'_, AppState>,
    expected: u64,
    replacement: crate::queue::PlaybackReplacement,
) -> Result<crate::queue::PlaybackState, crate::queue::PlaybackQueueError> {
    let core = state
        .core_async()
        .await
        .map_err(|_| crate::queue::PlaybackQueueError::LockPoisoned)?;
    let before = core.playback_queue.try_state()?;
    let after = core.playback_queue.replace(expected, replacement)?;
    if let Some(recs) = state.try_recommendations() {
        recs.dive().trace_playback_queue_change(&before, &after);
    }
    Ok(after)
}

#[tauri::command]
pub fn dive_get_diagnostics(
    state: State<'_, AppState>,
) -> Result<crate::recommendations::dive::DiveDiagnostics, AppError> {
    Ok(state.recommendations()?.dive().get_diagnostics())
}

#[tauri::command]
pub fn dive_export_trace(state: State<'_, AppState>) -> Result<String, AppError> {
    state
        .recommendations()?
        .dive()
        .export_trace_json()
        .map_err(AppError::from)
}

#[tauri::command]
pub fn dive_get_config(
    state: State<'_, AppState>,
) -> Result<crate::recommendations::dive::DiveConfig, AppError> {
    Ok(state.recommendations()?.dive().get_config())
}

#[tauri::command]
pub fn dive_set_popularity_preset(
    state: State<'_, AppState>,
    preset: crate::recommendations::dive::PopularityPreset,
) -> Result<crate::recommendations::dive::DiveConfig, AppError> {
    state
        .recommendations()?
        .dive()
        .set_popularity_preset(preset)
        .map_err(AppError::from)
}

#[tauri::command]
pub fn dive_set_genre_affinity_preset(
    state: State<'_, AppState>,
    preset: crate::recommendations::dive::GenreAffinityPreset,
) -> Result<crate::recommendations::dive::DiveConfig, AppError> {
    state
        .recommendations()?
        .dive()
        .set_genre_affinity_preset(preset)
        .map_err(AppError::from)
}

#[tauri::command]
pub fn dive_set_discovery_preset(
    state: State<'_, AppState>,
    preset: crate::recommendations::dive::DiscoveryPreset,
) -> Result<crate::recommendations::dive::DiveConfig, AppError> {
    state
        .recommendations()?
        .dive()
        .set_discovery_preset(preset)
        .map_err(AppError::from)
}

#[tauri::command]
pub fn dive_set_language_affinity_preset(
    state: State<'_, AppState>,
    preset: crate::recommendations::dive::LanguageAffinityPreset,
) -> Result<crate::recommendations::dive::DiveConfig, AppError> {
    state
        .recommendations()?
        .dive()
        .set_language_affinity_preset(preset)
        .map_err(AppError::from)
}

#[tauri::command]
pub fn dive_set_experimental_russian_rotor(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<crate::recommendations::dive::DiveConfig, AppError> {
    state
        .recommendations()?
        .dive()
        .set_experimental_russian_rotor(enabled)
        .map_err(AppError::from)
}

#[tauri::command]
pub fn dive_update_config(
    state: State<'_, AppState>,
    config: crate::recommendations::dive::DiveConfig,
) -> Result<crate::recommendations::dive::DiveConfig, AppError> {
    Ok(state.recommendations()?.dive().update_config(config))
}
