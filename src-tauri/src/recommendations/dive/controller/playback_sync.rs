use super::*;

#[derive(Clone)]
pub(crate) struct PlaybackOccurrence {
    pub(super) playback_id: String,
    pub(super) entry_id: Option<String>,
    pub(super) track: crate::recommendations::models::TrackIdentity,
}

#[derive(Clone)]
pub(crate) struct PlaybackSync {
    pub(super) queue: crate::queue::PlaybackQueue,
    pub(super) prefetch: Arc<crate::audio::PrefetchSlot>,
    pub(super) notify: Arc<dyn Fn(crate::queue::PlaybackState) + Send + Sync>,
}

pub(super) fn language_track_key(track_id: &str) -> Option<String> {
    let raw = track_id.strip_prefix("ym:").unwrap_or(track_id);
    let mut parts = raw.split(':');
    let id = parts.next()?;
    if id.is_empty()
        || !id.bytes().all(|c| c.is_ascii_digit())
        || parts.any(|part| part.is_empty() || !part.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    Some(format!("ym:{id}"))
}

pub(super) fn language_request_from_track(
    track: &crate::recommendations::models::TrackIdentity,
) -> Option<LanguageRequest> {
    let artist = track.primary_artist_name().trim();
    let title = track.title.trim();
    if artist.is_empty() || title.is_empty() {
        return None;
    }
    Some(LanguageRequest::new(
        artist.to_string(),
        title.to_string(),
        track.duration_ms,
    ))
}

pub(super) fn track_matches_exclusions(
    track: &crate::recommendations::models::TrackIdentity,
    keys: &HashSet<String>,
) -> bool {
    keys.contains(&track.canonical_key)
        || track.external_refs.iter().any(|reference| {
            let id = crate::recommendations::models::external_track_id(&reference.external_id);
            keys.contains(&format!("provider:{}:{id}", reference.provider))
        })
}

/** Builds the same exclusion keys the production append path derives from the
authoritative playback queue: canonical identity plus provider identity. */
pub(super) fn playback_entry_exclusions(
    entries: &[crate::queue::PlaybackEntry],
) -> HashSet<String> {
    entries
        .iter()
        .flat_map(|entry| {
            let provider = crate::recommendations::models::provider_for_track_id(&entry.track.id);
            let id = crate::recommendations::models::external_track_id(&entry.track.id);
            [
                crate::recommendations::models::TrackIdentity::from_source_track(
                    &entry.track,
                    provider,
                )
                .canonical_key,
                format!("provider:{provider}:{id}"),
            ]
        })
        .collect()
}

/** Excludes only the current and upcoming authoritative queue entries so
earlier history remains governed by timestamped cooldown and manual replays. */
pub(super) fn playback_scheduled_exclusions(
    playback: &crate::queue::PlaybackState,
) -> HashSet<String> {
    let start = playback.current_index.unwrap_or(0);
    if start >= playback.entries.len() {
        return HashSet::new();
    }
    playback_entry_exclusions(&playback.entries[start..])
}

/** Only current and future entries are scheduled; earlier projected occurrences
are governed by the timestamped fatigue store, not an indefinite queue ban. */
pub(super) fn composition_scheduled(
    track: &crate::recommendations::models::TrackIdentity,
    playback: &crate::queue::PlaybackState,
) -> bool {
    playback
        .entries
        .iter()
        .skip(playback.current_index.unwrap_or(0))
        .any(|entry| {
            let provider = crate::recommendations::models::provider_for_track_id(&entry.track.id);
            let scheduled = crate::recommendations::models::TrackIdentity::from_source_track(
                &entry.track,
                provider,
            );
            crate::recommendations::fatigue::track::TrackFatigueStore::same_recording(
                track, &scheduled,
            )
        })
}

pub(super) fn composition_rejection(
    g: &DiveInner,
    track: &crate::recommendations::models::TrackIdentity,
    playback: &crate::queue::PlaybackState,
    now: i64,
) -> Option<&'static str> {
    if composition_scheduled(track, playback) {
        return Some("composition_already_scheduled");
    }
    if matches!(g.fatigue.cooldown_status(track, g.favorites.contains(&track.canonical_key), now),
        crate::recommendations::fatigue::CooldownStatus::Active { ref reason, .. } if reason == "recording_cooldown")
    {
        return Some("composition_cooldown");
    }
    None
}

pub(super) fn projected_playback(
    g: &DiveInner,
    playback: Option<&crate::queue::PlaybackState>,
    include_buffer: bool,
) -> Vec<crate::recommendations::models::TrackIdentity> {
    use crate::recommendations::models::{provider_for_track_id, TrackIdentity};
    let mut ids = HashSet::new();
    let mut tracks = Vec::new();
    if !g.playback_occurrences.is_empty() {
        let observed: HashSet<&str> = g
            .playback_occurrences
            .iter()
            .filter_map(|occurrence| occurrence.entry_id.as_deref())
            .collect();
        /* Preserve the pre-existing queue prefix only when no observed
        occurrence has superseded that queue item. */
        if let Some(state) = playback {
            let current = state.current_index.unwrap_or(0);
            for entry in state.entries.iter().take(current) {
                if !observed.contains(entry.id.as_str()) && ids.insert(entry.id.clone()) {
                    tracks.push(TrackIdentity::from_source_track(
                        &entry.track,
                        provider_for_track_id(&entry.track.id),
                    ));
                }
            }
        }
        tracks.extend(
            g.playback_occurrences
                .iter()
                .map(|occurrence| occurrence.track.clone()),
        );
        if let Some(state) = playback {
            if let Some(index) = state.current_index {
                if let Some(current) = state.entries.get(index) {
                    let last = g.playback_occurrences.back().expect("nonempty occurrences");
                    if last.entry_id.as_deref().is_some_and(|id| id != current.id) {
                        tracks.push(TrackIdentity::from_source_track(
                            &current.track,
                            provider_for_track_id(&current.track.id),
                        ));
                    }
                }
                for entry in state.entries.iter().skip(index + 1) {
                    if ids.insert(entry.id.clone()) {
                        tracks.push(TrackIdentity::from_source_track(
                            &entry.track,
                            provider_for_track_id(&entry.track.id),
                        ));
                    }
                }
            } else {
                for entry in &state.entries {
                    if ids.insert(entry.id.clone()) {
                        tracks.push(TrackIdentity::from_source_track(
                            &entry.track,
                            provider_for_track_id(&entry.track.id),
                        ));
                    }
                }
            }
        }
        if include_buffer {
            let authoritative: HashSet<&str> = playback
                .into_iter()
                .flat_map(|state| state.entries.iter())
                .map(|e| e.id.as_str())
                .collect();
            for entry in g.queue.items.iter().filter(|e| {
                e.origin == QueueItemOrigin::Dive
                    && !e.pinned
                    && e.stage == TrackLifecycleStage::Buffered
            }) {
                let committed = g.reservation.as_ref().is_some_and(|r| {
                    r.buffer_entry_id == entry.entry_id
                        && authoritative.contains(r.playback_entry_id.as_str())
                });
                let current_occurrence = g
                    .playback_occurrences
                    .back()
                    .and_then(|o| o.entry_id.as_deref())
                    == Some(entry.entry_id.as_str());
                if !current_occurrence
                    && !committed
                    && !authoritative.contains(entry.entry_id.as_str())
                    && ids.insert(entry.entry_id.clone())
                {
                    tracks.push(entry.track.clone());
                }
            }
        }
        return tracks;
    }
    let authoritative: HashSet<&str> = playback
        .into_iter()
        .flat_map(|p| p.entries.iter())
        .map(|entry| entry.id.as_str())
        .collect();
    let mut recorded_entries = HashSet::new();
    for (index, entry) in g.queue.played_history.iter().enumerate() {
        if g.queue
            .played_occurrence_ids
            .get(index)
            .is_some_and(Option::is_some)
        {
            recorded_entries.insert(entry.entry_id.clone());
            tracks.push(entry.track.clone());
        } else if !authoritative.contains(entry.entry_id.as_str())
            && ids.insert(entry.entry_id.clone())
        {
            tracks.push(entry.track.clone());
        }
    }
    if let Some(playback) = playback {
        for (index, entry) in playback.entries.iter().enumerate() {
            let already_played = playback
                .current_index
                .is_some_and(|current| index < current)
                && recorded_entries.contains(&entry.id);
            if !already_played && ids.insert(entry.id.clone()) {
                tracks.push(TrackIdentity::from_source_track(
                    &entry.track,
                    provider_for_track_id(&entry.track.id),
                ));
            }
        }
    } else {
        let end = if include_buffer {
            g.queue.items.len()
        } else {
            g.queue.current_index.map_or(0, |i| i + 1)
        };
        for (index, entry) in g.queue.items.iter().take(end).enumerate() {
            let already_played = g.queue.current_index.is_some_and(|current| index < current)
                && recorded_entries.contains(&entry.entry_id);
            if !already_played && ids.insert(entry.entry_id.clone()) {
                tracks.push(entry.track.clone());
            }
        }
        return tracks;
    }
    if include_buffer {
        for entry in g.queue.items.iter().filter(|e| {
            e.origin == QueueItemOrigin::Dive
                && !e.pinned
                && e.stage == TrackLifecycleStage::Buffered
        }) {
            let committed = g.reservation.as_ref().is_some_and(|r| {
                r.buffer_entry_id == entry.entry_id
                    && authoritative.contains(r.playback_entry_id.as_str())
            });
            if !committed && ids.insert(entry.entry_id.clone()) {
                tracks.push(entry.track.clone());
            }
        }
    }
    tracks
}

/** Shared queue/cooldown exclusion predicate used by the buffer builder and
the language scheduler. Returns whether the candidate is excluded by queue
membership or cooldown, and an optional trace reason. Queue exclusions do
not participate in cooldown accounting. */
pub(super) fn candidate_queue_or_cooldown_exclusion(
    candidate: &crate::recommendations::candidates::pool::PooledCandidate,
    g: &DiveInner,
    disliked: bool,
    now: i64,
    excluded_keys: Option<&HashSet<String>>,
) -> (bool, Option<trace::ExclusionReason>) {
    let key = &candidate.track.canonical_key;
    if g.seed.track.as_ref().is_some_and(|anchor| {
        let provider =
            crate::recommendations::models::provider_for_track_id(&anchor.provider_track_id);
        let id = crate::recommendations::models::external_track_id(&anchor.provider_track_id);
        let provider_match =
            candidate
                .track
                .provider_track_id(provider)
                .is_some_and(|candidate_id| {
                    crate::recommendations::models::external_track_id(candidate_id) == id
                });
        let title_artist_match = !anchor.artist.trim().is_empty()
            && !anchor.title.trim().is_empty()
            && crate::recommendations::types::normalize_text(candidate.track.primary_artist_name())
                == crate::recommendations::types::normalize_text(&anchor.artist)
            && crate::recommendations::types::normalize_text(&candidate.track.title)
                == crate::recommendations::types::normalize_text(&anchor.title);
        provider_match || title_artist_match
    }) {
        return (true, Some(trace::ExclusionReason::Other));
    }
    if excluded_keys.is_some_and(|keys| track_matches_exclusions(&candidate.track, keys))
        || g.queue.contains_track(&candidate.track)
    {
        return (true, None);
    }
    if g.queue.contains_scheduled_recording(&candidate.track) {
        tracing::info!(target: "dive", reason = "composition_already_scheduled", "composition candidate rejected");
        return (true, Some(trace::ExclusionReason::Other));
    }
    let status = g
        .fatigue
        .cooldown_status(&candidate.track, g.favorites.contains(key), now);
    if matches!(&status, crate::recommendations::fatigue::CooldownStatus::Active { reason, .. } if reason == "recording_cooldown")
    {
        tracing::info!(target: "dive", reason = "composition_cooldown", "composition candidate rejected");
    }
    let cooling = candidate.playable
        && !disliked
        && !matches!(
            status,
            crate::recommendations::fatigue::CooldownStatus::Clear
        );
    if cooling {
        return (true, Some(trace::ExclusionReason::Cooldown));
    }
    (false, None)
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct PopularityStageDiagnostic {
    pub stage: String,
    pub total: usize,
    pub unknown: usize,
    // Fewer than 50k monthly listeners.
    pub niche: usize,
    // 50k to 500k monthly listeners.
    pub mid: usize,
    // More than 500k monthly listeners.
    pub popular: usize,
}

pub(super) fn candidate_source_names(candidate: &PooledCandidate) -> HashSet<&'static str> {
    std::iter::once(&candidate.primary_origin)
        .chain(candidate.all_origins.iter())
        .map(|origin| {
            use crate::recommendations::models::CandidateSourceKind;
            match origin.source_kind {
                CandidateSourceKind::PersonalWave => "personal_wave",
                CandidateSourceKind::TrackRadio => "track_radio",
                CandidateSourceKind::ArtistRadio => "artist_radio",
                CandidateSourceKind::GenreRadio => "genre_radio",
                CandidateSourceKind::SimilarArtists => "similar_artists",
                CandidateSourceKind::ArtistPopular | CandidateSourceKind::ArtistDiscography => {
                    "artist_catalog"
                }
                CandidateSourceKind::NewReleases => "new_releases",
                CandidateSourceKind::CatalogSearch => "catalog_search",
                CandidateSourceKind::ExternalRecommendation => "external_recommendation",
                CandidateSourceKind::Mock => "mock",
            }
        })
        .collect()
}

impl DiveController {
    pub fn set_playback_sync(
        &self,
        queue: crate::queue::PlaybackQueue,
        prefetch: Arc<crate::audio::PrefetchSlot>,
        notify: Arc<dyn Fn(crate::queue::PlaybackState) + Send + Sync>,
    ) {
        if let Ok(mut sync) = self.playback_sync.write() {
            *sync = Some(PlaybackSync {
                queue,
                prefetch,
                notify,
            });
        }
    }

    pub(crate) fn next_authorized_playback(
        &self,
        queue: &crate::queue::PlaybackQueue,
        from: Option<&str>,
    ) -> Result<(u64, Option<String>), crate::queue::PlaybackQueueError> {
        use crate::queue::PlaybackQueueError as Q;
        let _transaction = self.transaction_guard.lock().map_err(|_| Q::LockPoisoned)?;
        let g = self.inner.lock().map_err(|_| Q::LockPoisoned)?;
        let now = crate::db::now_epoch();
        queue.next_authorized_entry(from, |entry| {
            Self::dive_playback_allowed(&g, &entry.id, &entry.track.id, true, now)
        })
    }

    fn dive_playback_allowed(
        g: &DiveInner,
        entry_id: &str,
        track_id: &str,
        automatic: bool,
        now: i64,
    ) -> bool {
        !g.reservation.as_ref().is_some_and(|r| {
            r.playback_entry_id == entry_id && r.phase == ReservationPhase::Persisted
        }) && (!automatic || Self::playback_language_eligible(g, track_id, now))
    }

    pub(crate) fn with_authorized_playback<T>(
        &self,
        queue: &crate::queue::PlaybackQueue,
        target: crate::queue::PlaybackTarget<'_>,
        entry_id: &str,
        track_id: &str,
        automatic: bool,
        publish: impl FnOnce() -> T,
    ) -> Result<Option<T>, crate::queue::PlaybackQueueError> {
        use crate::queue::PlaybackQueueError as Q;
        /* Manual and pinned entries have no Dive policy. Check and publish under
        the authoritative queue lock without acquiring recommendation locks. */
        let mut publish = Some(publish);
        if let Some(result) =
            queue.with_playback_target(target, entry_id, track_id, false, || {
                publish.take().expect("unpublished playback")()
            })?
        {
            return Ok(Some(result));
        }
        let auth_started = std::time::Instant::now();
        let tx_wait_started = std::time::Instant::now();
        let _transaction = self.transaction_guard.lock().map_err(|_| Q::LockPoisoned)?;
        let tx_lock_wait_ms = tx_wait_started.elapsed().as_secs_f64() * 1000.0;
        let inner_wait_started = std::time::Instant::now();
        let (dive_allowed, inner_lock_wait_ms) = {
            let g = self.inner.lock().map_err(|_| Q::LockPoisoned)?;
            let inner_lock_wait_ms = inner_wait_started.elapsed().as_secs_f64() * 1000.0;
            let allowed = Self::dive_playback_allowed(
                &g,
                entry_id,
                track_id,
                automatic,
                crate::db::now_epoch(),
            );
            (allowed, inner_lock_wait_ms)
        };
        let result = queue.with_playback_target(
            target,
            entry_id,
            track_id,
            dive_allowed,
            publish.expect("unpublished playback"),
        );
        if matches!(&result, Ok(None)) {
            let snapshot = queue.try_state().ok();
            let current = snapshot.as_ref().and_then(|state| {
                state
                    .current_index
                    .and_then(|index| state.entries.get(index))
            });
            tracing::warn!(
                requested_entry_id = entry_id,
                requested_track_id = track_id,
                current_entry_id = current.map(|entry| entry.id.as_str()),
                current_track_id = current.map(|entry| entry.track.id.as_str()),
                current_origin = ?current.map(|entry| entry.origin),
                current_playable = current.map(|entry| entry.track.playable),
                queue_revision = snapshot.as_ref().map(|state| state.revision),
                automatic,
                dive_allowed,
                "playback authorization rejected"
            );
        }
        let auth_hold_ms = auth_started.elapsed().as_secs_f64() * 1000.0;
        crate::audio::diagnostics::diagnostic!({
            "event": "playback_lock",
            "op": "with_authorized_playback",
            "tx_lock_wait_ms": tx_lock_wait_ms,
            "inner_lock_wait_ms": inner_lock_wait_ms,
            "auth_hold_ms": auth_hold_ms,
        });
        tracing::debug!(
            target: "dive",
            op = "with_authorized_playback",
            tx_lock_wait_ms,
            inner_lock_wait_ms,
            auth_hold_ms,
            "[PLAYBACK_LOCK]"
        );
        result
    }

    pub fn on_playback_event(
        &self,
        event: RichListeningEvent,
        familiarity_hint: Option<FamiliarityCategory>,
        now: i64,
    ) -> EventAcceptResult {
        let (res, persist_res) = self.on_playback_event_inner(event, familiarity_hint, now, None);
        if let Err(error) = persist_res {
            tracing::error!("failed to persist playback state: {error}");
        }
        res
    }

    pub fn try_on_playback_event(
        &self,
        event: RichListeningEvent,
        familiarity_hint: Option<FamiliarityCategory>,
        now: i64,
    ) -> Result<EventAcceptResult, crate::error::AppError> {
        let (res, persist_res) = self.on_playback_event_inner(event, familiarity_hint, now, None);
        persist_res?;
        Ok(res)
    }

    pub(crate) fn try_on_playback_event_with_entry(
        &self,
        event: RichListeningEvent,
        familiarity_hint: Option<FamiliarityCategory>,
        now: i64,
        entry_id: Option<&str>,
    ) -> Result<EventAcceptResult, crate::error::AppError> {
        let (res, persist_res) =
            self.on_playback_event_inner(event, familiarity_hint, now, entry_id);
        persist_res?;
        Ok(res)
    }

    pub(super) fn on_playback_event_inner(
        &self,
        event: RichListeningEvent,
        familiarity_hint: Option<FamiliarityCategory>,
        now: i64,
        entry_id: Option<&str>,
    ) -> (EventAcceptResult, Result<(), crate::error::AppError>) {
        let tx_wait_started = std::time::Instant::now();
        let transaction = self.transaction_guard.lock().expect("transaction guard");
        let tx_lock_wait_ms = tx_wait_started.elapsed().as_secs_f64() * 1000.0;
        let tx_hold_started = std::time::Instant::now();
        let mut intel_guard = self.intelligence.lock().expect("intel lock");
        let playback = self.language_playback_snapshot();
        let inner_wait_started = std::time::Instant::now();
        let mut g = self.inner.lock().expect("wave lock");
        let inner_lock_wait_ms = inner_wait_started.elapsed().as_secs_f64() * 1000.0;
        let inner_hold_started = std::time::Instant::now();
        let manual_selection = matches!(
            event.kind,
            crate::recommendations::listening::ListeningEventKind::ManualSelect
        );
        let trace_playback = event
            .playback_id
            .as_deref()
            .and_then(trace::PlaybackId::from_uuid);
        let trace_detail = TraceDetail::Playback {
            event: event.kind,
            track_id: trace::safe_text(&event.track.id.0),
            actual_listened_ms: event.actual_listened_ms,
            duration_ms: event.duration_ms,
            interruption: event.interruption,
        };
        if matches!(
            event.kind,
            crate::recommendations::listening::ListeningEventKind::PlaybackStart
        ) {
            if let Some(playback_id) = event.playback_id.clone() {
                g.last_playback_id = Some(playback_id);
            }
        }
        let started = if matches!(
            event.kind,
            crate::recommendations::listening::ListeningEventKind::PlaybackStart
        ) {
            event.playback_id.as_ref().map(|id| PlaybackOccurrence {
                playback_id: id.clone(),
                entry_id: entry_id.map(str::to_string),
                track: event.track.clone(),
            })
        } else {
            None
        };
        let inner = &mut *g;
        let res = process_dive_feedback(
            &mut intel_guard,
            &mut inner.fatigue,
            event,
            familiarity_hint,
            now,
        );
        if let (Some(generation_id), Ok(mut trace)) = (g.trace_generation, self.trace.lock()) {
            trace.record(TraceEvent {
                session_id: g.trace_session_id,
                generation_id,
                anchor_revision: g.anchor_revision,
                playback_id: trace_playback,
                stage: TraceStage::Playback,
                outcome: if matches!(res, EventAcceptResult::Accepted { .. }) {
                    TraceOutcome::Completed
                } else {
                    TraceOutcome::Failed
                },
                input_count: None,
                output_count: None,
                duration_ms: None,
                detail: Some(trace_detail),
            });
        }
        if matches!(res, EventAcceptResult::DuplicateIgnored) {
            g.duplicate_count += 1;
            let prepared = self.prepare_persist_snapshots(&intel_guard, &g.fatigue);
            let inner_hold_ms = inner_hold_started.elapsed().as_secs_f64() * 1000.0;
            drop(g);
            drop(intel_guard);
            let tx_hold_ms = tx_hold_started.elapsed().as_secs_f64() * 1000.0;
            drop(transaction);
            let persist_started = std::time::Instant::now();
            let persist = prepared.and_then(|(seq, profile, fatigue)| {
                self.persist_playback_state_snapshots(seq, &profile, &fatigue)
            });
            let persist_ms = persist_started.elapsed().as_secs_f64() * 1000.0;
            Self::emit_playback_lock_metrics(
                "on_playback_event",
                tx_lock_wait_ms,
                tx_hold_ms,
                inner_lock_wait_ms,
                inner_hold_ms,
                0.0,
                persist_ms,
            );
            return (res, persist);
        }
        if matches!(res, EventAcceptResult::Accepted { .. }) {
            if let Some(occurrence) = started {
                if !g
                    .playback_occurrences
                    .iter()
                    .any(|item| item.playback_id == occurrence.playback_id)
                {
                    if g.playback_occurrences.len() >= 128 {
                        g.playback_occurrences.pop_front();
                    }
                    g.playback_occurrences.push_back(occurrence);
                }
            }
            /* Fatigue, profile and dislike inputs changed; a reservation created
            before this event can no longer be trusted. */
            Self::invalidate_reservation_locked(&mut g, "playback_feedback_changed");
            let mut scratch = (!manual_selection && !matches!(g.state, DiveState::Disabled))
                .then(|| g.clone_for_refresh());
            let prepared = self.prepare_persist_snapshots(&intel_guard, &g.fatigue);
            let snap_for_refresh = scratch.is_some().then(|| {
                prepared
                    .as_ref()
                    .map(|(_, profile, _)| profile.clone())
                    .unwrap_or_else(|_| intel_guard.snapshot())
            });
            let inner_hold_ms = inner_hold_started.elapsed().as_secs_f64() * 1000.0;
            drop(g);
            drop(intel_guard);
            let tx_hold_ms = tx_hold_started.elapsed().as_secs_f64() * 1000.0;
            drop(transaction);

            let refresh_started = std::time::Instant::now();
            if let (Some(ref mut scratch_inner), Some(ref snap)) = (&mut scratch, &snap_for_refresh)
            {
                #[cfg(test)]
                {
                    let delay_ms = self
                        .test_refresh_delay_ms
                        .load(std::sync::atomic::Ordering::Relaxed);
                    if delay_ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                    }
                }
                self.refresh_buffer_for_exclusions_locked(
                    scratch_inner,
                    snap,
                    now,
                    None,
                    playback.as_ref(),
                );
                let should_notify = if let Ok(mut g) = self.inner.lock() {
                    let before_ready = Self::has_ready_dive_buffer(&g);
                    g.apply_refresh_result(scratch.take().expect("scratch inner"));
                    self.schedule_proactive_refill_locked(&mut g, now);
                    let after_ready = Self::has_ready_dive_buffer(&g);
                    !manual_selection
                        && after_ready
                        && (!before_ready || g.eligibility.inserted > 0)
                } else {
                    false
                };
                if should_notify {
                    self.notify_recovered();
                }
            }
            let refresh_ms = refresh_started.elapsed().as_secs_f64() * 1000.0;

            let persist_started = std::time::Instant::now();
            let persist = prepared.and_then(|(seq, profile, fatigue)| {
                self.persist_playback_state_snapshots(seq, &profile, &fatigue)
            });
            let persist_ms = persist_started.elapsed().as_secs_f64() * 1000.0;
            Self::emit_playback_lock_metrics(
                "on_playback_event",
                tx_lock_wait_ms,
                tx_hold_ms,
                inner_lock_wait_ms,
                inner_hold_ms,
                refresh_ms,
                persist_ms,
            );
            return (res, persist);
        }
        (res, Ok(()))
    }

    pub(super) fn emit_playback_lock_metrics(
        op: &str,
        tx_lock_wait_ms: f64,
        tx_hold_ms: f64,
        inner_lock_wait_ms: f64,
        inner_hold_ms: f64,
        refresh_ms: f64,
        persist_ms: f64,
    ) {
        crate::audio::diagnostics::diagnostic!({
            "event": "playback_lock",
            "op": op,
            "tx_lock_wait_ms": tx_lock_wait_ms,
            "tx_hold_ms": tx_hold_ms,
            "inner_lock_wait_ms": inner_lock_wait_ms,
            "inner_hold_ms": inner_hold_ms,
            "refresh_ms": refresh_ms,
            "persist_ms": persist_ms,
        });
        tracing::debug!(
            target: "dive",
            op,
            tx_lock_wait_ms,
            tx_hold_ms,
            inner_lock_wait_ms,
            inner_hold_ms,
            refresh_ms,
            persist_ms,
            "[PLAYBACK_LOCK]"
        );
    }

    pub(super) fn prepare_persist_snapshots(
        &self,
        intelligence: &ListeningIntelligenceEngine,
        fatigue: &FatigueEngine,
    ) -> Result<
        (
            u64,
            crate::recommendations::intelligence::persistence::UserTasteSnapshot,
            crate::recommendations::fatigue::persistence::FatigueSnapshot,
        ),
        crate::error::AppError,
    > {
        if !intelligence.persistence_enabled() {
            return Err(crate::error::AppError::Db(
                "listening snapshot persistence disabled".into(),
            ));
        }
        fatigue.ensure_persistence_enabled()?;
        let seq = self
            .persist_seq
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        Ok((seq, intelligence.snapshot(), fatigue.snapshot()))
    }

    pub(super) fn persist_playback_state_snapshots(
        &self,
        seq: u64,
        profile: &crate::recommendations::intelligence::persistence::UserTasteSnapshot,
        fatigue: &crate::recommendations::fatigue::persistence::FatigueSnapshot,
    ) -> Result<(), crate::error::AppError> {
        let mut latest = self.persist_guard.lock().expect("persist guard");
        if seq <= *latest {
            return Ok(());
        }
        let profile_json = serde_json::to_string(profile)?;
        let fatigue_json = serde_json::to_string(fatigue)?;
        self.db.with_conn(|conn| {
            let tx = conn.unchecked_transaction()?;
            for (key, value) in [
                (crate::recommendations::intelligence::persistence::SNAPSHOT_SETTING_KEY, &profile_json),
                (crate::recommendations::fatigue::persistence::FATIGUE_SETTING_KEY, &fatigue_json),
            ] {
                tx.execute(
                    "INSERT INTO app_settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    rusqlite::params![key, value],
                )?;
            }
            tx.commit()?;
            Ok(())
        })?;
        *latest = seq;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn persist_playback_state(
        &self,
        intelligence: &ListeningIntelligenceEngine,
        fatigue: &FatigueEngine,
    ) -> Result<(), crate::error::AppError> {
        let (seq, profile, fatigue) = self.prepare_persist_snapshots(intelligence, fatigue)?;
        self.persist_playback_state_snapshots(seq, &profile, &fatigue)
    }

    pub fn record_buffered_track(
        &self,
        track: &crate::sources::Track,
        entry_id: &str,
        now: i64,
    ) -> Result<(), crate::recommendations::error::RecommendationError> {
        if entry_id.is_empty() || entry_id.len() > 128 {
            return Err(
                crate::recommendations::error::RecommendationError::InvalidSeed(
                    "invalid queue entry id".into(),
                ),
            );
        }
        let provider = crate::recommendations::models::provider_for_track_id(&track.id);
        let identity =
            crate::recommendations::models::TrackIdentity::from_source_track(track, provider);
        let _transaction = self
            .transaction_guard
            .lock()
            .map_err(|_| crate::error::AppError::Db("Dive transaction lock poisoned".into()))?;
        let mut g = self
            .inner
            .lock()
            .map_err(|_| crate::error::AppError::Db("Dive state lock poisoned".into()))?;
        if g.shown_keys.insert(entry_id.to_string()) {
            Self::invalidate_reservation_locked(&mut g, "playback_feedback_changed");
            g.fatigue
                .record_exposure(&identity.canonical_key, ExposureKind::Buffered, now);
            g.buffered_exposure_dirty = true;
        }
        Ok(self.flush_buffered_exposure_locked(&mut g)?)
    }

    pub(crate) fn retry_buffered_exposure(&self) -> Result<(), crate::error::AppError> {
        let _transaction = self
            .transaction_guard
            .lock()
            .map_err(|_| crate::error::AppError::Db("Dive transaction lock poisoned".into()))?;
        let mut g = self
            .inner
            .lock()
            .map_err(|_| crate::error::AppError::Db("Dive state lock poisoned".into()))?;
        self.flush_buffered_exposure_locked(&mut g)
    }

    pub(super) fn flush_buffered_exposure_locked(
        &self,
        g: &mut DiveInner,
    ) -> Result<(), crate::error::AppError> {
        if g.buffered_exposure_dirty {
            g.fatigue.save_to_db(&self.db)?;
            g.buffered_exposure_dirty = false;
        }
        Ok(())
    }

    pub fn next_track(&self, now: i64) -> Option<QueueEntry> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let snap = self.intelligence.lock().expect("intel lock").snapshot();
        let playback = self.language_playback_snapshot();
        let mut g = self.inner.lock().expect("wave lock");
        g.last_event_now = Some(now);
        let before_current = g.queue.current_index;
        let before_history = g.queue.played_history.len();
        let next = g.queue.advance_next().cloned();
        if g.queue.current_index != before_current || g.queue.played_history.len() != before_history
        {
            Self::invalidate_reservation_locked(&mut g, "queue_advanced");
        }
        if !matches!(g.state, DiveState::Disabled) {
            self.refresh_buffer_for_exclusions_locked(&mut g, &snap, now, None, playback.as_ref());
            self.schedule_proactive_refill_locked(&mut g, now);
        }
        next
    }

    pub fn take_buffered_track(&self, now: i64) -> Option<crate::sources::Track> {
        self.take_buffered_track_excluding(now, &std::collections::HashSet::new())
    }

    pub fn take_buffered_track_excluding(
        &self,
        now: i64,
        excluded_keys: &std::collections::HashSet<String>,
    ) -> Option<crate::sources::Track> {
        self.commit_buffered_track_excluding(now, excluded_keys, &mut |_| Ok::<_, ()>(()))
            .ok()
            .flatten()
    }

    pub fn commit_buffered_track_excluding<E>(
        &self,
        now: i64,
        excluded_keys: &std::collections::HashSet<String>,
        commit: &mut dyn FnMut(crate::sources::Track) -> Result<(), E>,
    ) -> Result<Option<crate::sources::Track>, E> {
        let snap = self.intelligence.lock().expect("intel lock").snapshot();
        let mut g = self.inner.lock().expect("wave lock");
        if matches!(g.state, DiveState::Disabled) {
            return Ok(None);
        }
        let is_excluded = |track: &crate::recommendations::models::TrackIdentity| {
            track_matches_exclusions(track, excluded_keys)
        };
        let find_candidate = |g: &DiveInner| {
            g.queue
                .items
                .iter()
                .position(|item| item.origin == QueueItemOrigin::Dive && !is_excluded(&item.track))
        };
        // A temporary overflow slot preserves excluded entries and is rolled back on failure.
        let backup = if find_candidate(&g).is_none() {
            let backup = (
                g.queue.clone(),
                g.pool.clone(),
                g.discovery.clone(),
                g.state.clone(),
                g.buffer_starvation_count,
            );
            self.refresh_buffer_for_exclusions_locked(
                &mut g,
                &snap,
                now,
                Some(excluded_keys),
                None,
            );
            Some(backup)
        } else {
            None
        };
        let current_entry = g.queue.current_track().map(|entry| entry.entry_id.clone());
        let Some(index) = find_candidate(&g) else {
            if let Some((queue, pool, _, _, _)) = backup {
                g.queue = queue;
                g.pool = pool;
            }
            return Ok(None);
        };
        let identity = &g.queue.items[index].track;
        let external = identity.external_refs.first();
        let track = crate::sources::Track {
            id: external
                .map(|r| r.external_id.clone())
                .unwrap_or_else(|| identity.id.0.clone()),
            title: identity.title.clone(),
            artist: identity.primary_artist_name().to_string(),
            duration_ms: identity.duration_ms.unwrap_or(0),
            release_year: identity.release_year,
            thumbnail_url: identity.thumbnail_url.clone(),
            avatar_url: identity.avatar_url.clone(),
            artist_credits: identity
                .artists
                .iter()
                .map(|artist| crate::sources::ArtistCredit {
                    name: artist.name.clone(),
                    id: artist
                        .external_refs
                        .iter()
                        .find(|r| {
                            external.is_some_and(|track_ref| r.provider == track_ref.provider)
                        })
                        .map(|r| r.external_id.clone()),
                })
                .collect(),
            artist_id: identity
                .artists
                .first()
                .and_then(|a| a.external_refs.first())
                .map(|r| r.external_id.clone()),
            permalink_url: external.and_then(|r| r.url.clone()),
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: identity.genres.clone(),
            tags: identity.tags.clone(),
            genre_source: identity.genre_source.clone(),
            genre_source_level: identity.genre_source_level,
            genre_confidence: identity.genre_confidence,
            recording_mbid: None,
        };
        if let Err(err) = commit(track.clone()) {
            if let Some((queue, pool, discovery, state, starvation_count)) = backup {
                g.queue = queue;
                g.pool = pool;
                g.discovery = discovery;
                g.state = state;
                g.buffer_starvation_count = starvation_count;
            }
            return Err(err);
        }
        let entry = g.queue.items.remove(index);
        self.trace_queue(
            &g,
            trace::QueueOperation::Remove,
            g.trace_ordinals.get(&entry.track.canonical_key).copied(),
            Some(index),
            None,
            g.queue.items.len() + 1,
            g.queue.items.len(),
        );
        if let Some((queue, _, _, _, _)) = backup {
            g.queue = queue;
        } else {
            g.queue.current_index = current_entry
                .as_ref()
                .and_then(|id| g.queue.items.iter().position(|entry| &entry.entry_id == id));
        }
        self.refresh_buffer_locked(&mut g, &snap, now);
        Ok(Some(track))
    }

    pub fn previous_track(&self) -> Option<QueueEntry> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        let before = g.queue.current_index;
        let previous = g.queue.go_previous().cloned();
        if g.queue.current_index != before {
            Self::invalidate_reservation_locked(&mut g, "queue_advanced");
        }
        previous
    }
}
