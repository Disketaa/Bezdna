use super::*;

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct DiveReservation {
    pub(crate) reservation_id: u64,
    pub(super) buffer_entry_id: String,
    pub(crate) playback_entry_id: String,
    pub(crate) track: crate::recommendations::models::TrackIdentity,
    pub(super) canonical_key: String,
    pub(super) anchor_revision: u64,
    pub(super) generation: u64,
    pub(super) queue_revision: u64,
    pub(super) expected_current_id: Option<String>,
    pub(super) phase: ReservationPhase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReservationPhase {
    Reserved,
    Persisted,
    Finalized,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReservationError {
    Disabled,
    AlreadyReserved,
    NotFound,
    StaleReservation,
    StaleAnchor,
    StaleGeneration,
    CandidateMissing,
    CandidateIneligible,
    IdExhausted,
    /** Mutex lock was poisoned by a panic in a previous holder. This is an
    internal system failure, not a normal "Dive is disabled" state. */
    LockPoisoned,
}

/** Reason a reservation could not be committed. `AlreadyCommitted` carries the
durable queue state so callers stop retrying instead of re-appending. */
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) enum DiveCommitError {
    Reservation(ReservationError),
    Queue(crate::queue::PlaybackQueueError),
    /** A durable queue write succeeded but its occurrence is no longer present.
    This must be reconciled, never retried or re-appended. */
    DurableEntryMissing {
        reservation_id: u64,
        playback_entry_id: String,
    },
    AlreadyCommitted {
        state: Box<crate::queue::PlaybackState>,
        playback_entry_id: String,
    },
}

impl From<ReservationError> for DiveCommitError {
    fn from(error: ReservationError) -> Self {
        DiveCommitError::Reservation(error)
    }
}

impl From<crate::queue::PlaybackQueueError> for DiveCommitError {
    fn from(error: crate::queue::PlaybackQueueError) -> Self {
        DiveCommitError::Queue(error)
    }
}

impl std::fmt::Display for DiveCommitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DiveCommitError::Reservation(error) => write!(f, "dive reservation rejected: {error:?}"),
            DiveCommitError::Queue(error) => write!(f, "dive reservation queue commit failed: {error:?}"),
            DiveCommitError::DurableEntryMissing { reservation_id, playback_entry_id } => write!(
                f,
                "dive reservation {reservation_id} playback {playback_entry_id} missing from durable queue; reconcile"
            ),
            DiveCommitError::AlreadyCommitted { .. } => {
                write!(f, "dive reservation already committed; reconcile instead of re-appending")
            }
        }
    }
}

impl DiveController {
    pub(super) fn reservation_candidate_locked(
        inner: &DiveInner,
        excluded_keys: &HashSet<String>,
        snapshot: &crate::queue::PlaybackState,
    ) -> Option<QueueEntry> {
        let previous = projected_playback(inner, Some(snapshot), false);
        let policy =
            crate::recommendations::dive::artist_diversity::ArtistDiversityPolicy::default();
        let after_current = inner
            .queue
            .current_index
            .map(|index| index + 1)
            .unwrap_or(0);
        inner
            .queue
            .items
            .iter()
            .skip(after_current)
            .find(|entry| {
                entry.origin == QueueItemOrigin::Dive
                    && !entry.pinned
                    && entry.stage == TrackLifecycleStage::Buffered
                    && !track_matches_exclusions(&entry.track, excluded_keys)
                    && composition_rejection(inner, &entry.track, snapshot, crate::db::now_epoch()).map_or(true, |reason| {
                        tracing::info!(target: "dive", reason, "composition reservation rejected");
                        false
                    })
                    && policy.check(&previous, &entry.track).is_ok()
            })
            .cloned()
    }

    /** Reserves one buffered candidate against an immutable authoritative queue
    snapshot. The candidate stays in the buffer; only the reservation slot is
    populated. At most one reservation may be active. When no eligible
    candidate is already buffered, the pool is synchronously refreshed into
    the buffer (no network, no await) so a pooled candidate can be reserved
    without triggering the asynchronous refill path. */
    #[allow(dead_code)]
    pub(crate) fn prepare_reservation(
        &self,
        snapshot: &crate::queue::PlaybackState,
    ) -> Result<Option<DiveReservation>, ReservationError> {
        let _transaction = self
            .transaction_guard
            .lock()
            .map_err(|_| ReservationError::LockPoisoned)?;

        /* Lock order: transaction_guard, then Intelligence, then DiveInner.
        Take the Intelligence snapshot before locking DiveInner. */
        let intelligence_snapshot = {
            let intelligence = self
                .intelligence
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            intelligence.snapshot()
        };

        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ReservationError::LockPoisoned)?;

        if !inner.config.use_infinite_dive || matches!(inner.state, DiveState::Disabled) {
            return Err(ReservationError::Disabled);
        }
        if inner.reservation.is_some() {
            return Err(ReservationError::AlreadyReserved);
        }
        let excluded_keys = playback_entry_exclusions(&snapshot.entries);
        let mut entry = Self::reservation_candidate_locked(&inner, &excluded_keys, snapshot);
        if entry.is_none() {
            let now = crate::db::now_epoch();
            self.refresh_buffer_for_exclusions_locked(
                &mut inner,
                &intelligence_snapshot,
                now,
                Some(&excluded_keys),
                Some(snapshot),
            );
            entry = Self::reservation_candidate_locked(&inner, &excluded_keys, snapshot);
        }
        let Some(entry) = entry else {
            let previous = projected_playback(&inner, Some(snapshot), false);
            let policy =
                crate::recommendations::dive::artist_diversity::ArtistDiversityPolicy::default();
            let rejected: Vec<_> = inner
                .queue
                .items
                .iter()
                .skip(inner.queue.current_index.map_or(0, |index| index + 1))
                .filter(|entry| {
                    entry.origin == QueueItemOrigin::Dive
                        && !entry.pinned
                        && entry.stage == TrackLifecycleStage::Buffered
                        && !track_matches_exclusions(&entry.track, &excluded_keys)
                })
                .filter_map(|entry| policy.check(&previous, &entry.track).err())
                .collect();
            if !rejected.is_empty() {
                inner.eligibility.artist_diversity_rejected += rejected.len();
                inner.eligibility.starvation_reason = Some("artist_diversity".into());
                inner.state = DiveState::Degraded;
                for reason in rejected {
                    let label = match reason {
                        crate::recommendations::dive::artist_diversity::ArtistDiversityRejection::Consecutive => "artist_diversity:consecutive",
                        crate::recommendations::dive::artist_diversity::ArtistDiversityRejection::ShortWindow => "artist_diversity:short_window",
                        crate::recommendations::dive::artist_diversity::ArtistDiversityRejection::LongWindow => "artist_diversity:long_window",
                    };
                    tracing::info!(target: "dive", reason = label, "[DIVERSITY_REJECTED]");
                }
            }
            return Ok(None);
        };

        let reservation_id = inner
            .next_reservation_id
            .checked_add(1)
            .ok_or(ReservationError::IdExhausted)?;
        inner.next_reservation_id = reservation_id;

        let reservation = DiveReservation {
            reservation_id,
            buffer_entry_id: entry.entry_id.clone(),
            playback_entry_id: crate::queue::PlaybackEntry::new_entry_id(),
            track: entry.track.clone(),
            canonical_key: entry.track.canonical_key.clone(),
            anchor_revision: inner.anchor_revision,
            generation: inner.lifecycle.current_generation(),
            queue_revision: snapshot.revision,
            expected_current_id: snapshot
                .current_index
                .and_then(|index| snapshot.entries.get(index))
                .map(|entry| entry.id.clone()),
            phase: ReservationPhase::Reserved,
        };
        inner.reservation = Some(reservation.clone());
        Ok(Some(reservation))
    }

    /** Validates structural reservation freshness while the caller already holds
    the Dive lock. Ranking, Fatigue, Language and Discovery eligibility are
    deliberately not duplicated here. The authoritative playback queue is not
    locked here either; its revision is checked by the conditional commit. */
    #[allow(dead_code)]
    pub(super) fn validate_reservation_locked(
        inner: &DiveInner,
        reservation_id: u64,
    ) -> Result<(), ReservationError> {
        let reservation = inner
            .reservation
            .as_ref()
            .ok_or(ReservationError::NotFound)?;

        if reservation.reservation_id != reservation_id {
            return Err(ReservationError::StaleReservation);
        }
        if !inner.config.use_infinite_dive || matches!(inner.state, DiveState::Disabled) {
            return Err(ReservationError::Disabled);
        }
        if reservation.anchor_revision != inner.anchor_revision {
            return Err(ReservationError::StaleAnchor);
        }
        if reservation.generation != inner.lifecycle.current_generation() {
            return Err(ReservationError::StaleGeneration);
        }

        let position = inner
            .queue
            .items
            .iter()
            .position(|entry| entry.entry_id == reservation.buffer_entry_id)
            .ok_or(ReservationError::CandidateMissing)?;
        let entry = &inner.queue.items[position];
        let after_current = inner
            .queue
            .current_index
            .map(|index| index + 1)
            .unwrap_or(0);
        if entry.origin != QueueItemOrigin::Dive
            || entry.pinned
            || entry.stage != TrackLifecycleStage::Buffered
            || position < after_current
            || entry.track.canonical_key != reservation.canonical_key
        {
            return Err(ReservationError::CandidateIneligible);
        }
        Ok(())
    }

    /** Cancels the active reservation if it matches. Idempotent and safe to call
    for a different/older id; the buffered candidate is never removed. A
    finalized reservation is never cancelled so a durable commit cannot be
    dropped and re-appended; finalization owns its release instead. */
    pub(super) fn cancel_reservation_locked(inner: &mut DiveInner, reservation_id: u64) -> bool {
        let Some(reservation) = inner.reservation.as_ref() else {
            return false;
        };
        if reservation.reservation_id != reservation_id
            || reservation.phase != ReservationPhase::Reserved
        {
            return false;
        }

        inner.reservation = None;
        true
    }

    pub(super) fn reservation_diag(
        reservation: &DiveReservation,
        inner_generation: u64,
        queue_revision: u64,
    ) -> (u64, String, u64, u64, u64, u64) {
        (
            reservation.reservation_id,
            reservation.playback_entry_id.clone(),
            reservation.anchor_revision,
            inner_generation,
            reservation.queue_revision,
            queue_revision,
        )
    }

    pub(super) fn trace_reservation_cancelled(
        reservation: &DiveReservation,
        inner_generation: u64,
        queue_revision: u64,
        reason: &'static str,
    ) {
        let (
            reservation_id,
            playback_entry_id,
            anchor_revision,
            generation,
            reserved_rev,
            queue_rev,
        ) = Self::reservation_diag(reservation, inner_generation, queue_revision);
        tracing::debug!(
            target: "dive",
            event = "RESERVATION_CANCELLED",
            reservation_id,
            playback_entry_id,
            anchor_revision,
            generation,
            reserved_queue_revision = reserved_rev,
            queue_revision = queue_rev,
            reason,
            "Dive reservation cancelled"
        );
    }

    /** Records an ordinary precommit failure. The reservation slot is already
    cleared and the buffer candidate is untouched, so no pool or queue
    rollback is needed. `candidate_preserved` reports buffer retention. */
    pub(super) fn trace_reservation_failed(
        reservation: &DiveReservation,
        inner_generation: u64,
        queue_revision: u64,
        reason: &'static str,
        candidate_preserved: bool,
    ) {
        let (
            reservation_id,
            playback_entry_id,
            anchor_revision,
            generation,
            reserved_rev,
            queue_rev,
        ) = Self::reservation_diag(reservation, inner_generation, queue_revision);
        tracing::debug!(
            target: "dive",
            event = "RESERVATION_PERSISTENCE_FAILED",
            reservation_id,
            playback_entry_id,
            anchor_revision,
            generation,
            reserved_queue_revision = reserved_rev,
            queue_revision = queue_rev,
            phase = "precommit",
            durable = false,
            reason,
            candidate_preserved,
            "Dive reservation precommit failure; candidate preserved"
        );
    }

    /** Converts the reserved identity to a playback `Track` with the same
    conversion the buffer consumption path uses, then verifies it maps back to
    the reserved canonical identity. Returns `None` on an identity mismatch. */
    pub(super) fn reservation_track(
        reservation: &DiveReservation,
    ) -> Option<crate::sources::Track> {
        let identity = &reservation.track;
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
        let provider = crate::recommendations::models::provider_for_track_id(&track.id);
        let round_trip =
            crate::recommendations::models::TrackIdentity::from_source_track(&track, provider);
        (round_trip.canonical_key == reservation.canonical_key).then_some(track)
    }

    /// Commits a prepared reservation to the authoritative playback queue.
    ///
    /// Holds the transaction guard for the entire operation. The queue CAS runs
    /// outside `DiveInner`, then finalizes the buffer entry from its committed
    /// snapshot after the queue lock is released. The exact reserved buffer
    /// entry is consumed and its playback occurrence id is reused; the buffer is
    /// never refilled and no callback or await runs here.
    #[allow(dead_code)]
    pub(crate) fn commit_reservation(
        &self,
        queue: &crate::queue::PlaybackQueue,
        reservation_id: u64,
        select_new: bool,
    ) -> Result<crate::queue::PlaybackState, DiveCommitError> {
        self.commit_reservation_core(
            queue,
            reservation_id,
            select_new,
            |queue, revision, current_id, entry_id, track, select_new| {
                queue.append_dive_if_revision(revision, current_id, entry_id, track, select_new)
            },
        )
    }

    #[cfg(test)]
    pub(super) fn commit_reservation_with_cas<F>(
        &self,
        queue: &crate::queue::PlaybackQueue,
        reservation_id: u64,
        select_new: bool,
        cas: F,
    ) -> Result<crate::queue::PlaybackState, DiveCommitError>
    where
        F: FnOnce(
            &crate::queue::PlaybackQueue,
            u64,
            Option<&str>,
            String,
            crate::sources::Track,
            bool,
        ) -> Result<crate::queue::PlaybackState, crate::queue::PlaybackQueueError>,
    {
        self.commit_reservation_core(queue, reservation_id, select_new, cas)
    }

    pub(super) fn commit_reservation_core<F>(
        &self,
        queue: &crate::queue::PlaybackQueue,
        reservation_id: u64,
        select_new: bool,
        cas: F,
    ) -> Result<crate::queue::PlaybackState, DiveCommitError>
    where
        F: FnOnce(
            &crate::queue::PlaybackQueue,
            u64,
            Option<&str>,
            String,
            crate::sources::Track,
            bool,
        ) -> Result<crate::queue::PlaybackState, crate::queue::PlaybackQueueError>,
    {
        let _transaction = self
            .transaction_guard
            .lock()
            .map_err(|_| ReservationError::LockPoisoned)?;

        let replay = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            inner
                .last_finalized_reservation
                .as_ref()
                .filter(|r| r.reservation_id == reservation_id)
                .or_else(|| {
                    inner.reservation.as_ref().filter(|r| {
                        r.reservation_id == reservation_id && r.phase == ReservationPhase::Persisted
                    })
                })
                .cloned()
        };
        if let Some(reservation) = replay {
            let state = queue
                .try_state()
                .map_err(|_| Self::reconciliation_error(&reservation))?;
            if reservation.phase == ReservationPhase::Persisted {
                let mut inner = self
                    .inner
                    .lock()
                    .map_err(|_| Self::reconciliation_error(&reservation))?;
                self.apply_finalize_locked(&mut inner, &reservation, &state);
            }
            return Err(DiveCommitError::AlreadyCommitted {
                state: Box::new(state),
                playback_entry_id: reservation.playback_entry_id,
            });
        }

        // 1. Validate and retain the reservation; never hold the queue lock here.
        let reservation = {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            if let Err(error) = Self::validate_reservation_locked(&inner, reservation_id) {
                let _ = Self::cancel_reservation_locked(&mut inner, reservation_id);
                return Err(DiveCommitError::Reservation(error));
            }
            inner
                .reservation
                .as_ref()
                .cloned()
                .ok_or(DiveCommitError::Reservation(ReservationError::NotFound))?
        };

        let generation = reservation.generation;
        let current = match queue.try_state() {
            Ok(current) => current,
            Err(error) => {
                let mut inner = self
                    .inner
                    .lock()
                    .map_err(|_| ReservationError::LockPoisoned)?;
                Self::cancel_reservation_locked(&mut inner, reservation_id);
                return Err(DiveCommitError::Queue(error));
            }
        };
        if current.revision != reservation.queue_revision {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            Self::cancel_reservation_locked(&mut inner, reservation_id);
            return Err(DiveCommitError::Queue(
                crate::queue::PlaybackQueueError::RevisionConflict {
                    expected: reservation.queue_revision,
                    actual: current.revision,
                },
            ));
        }
        {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            let previous = projected_playback(&inner, Some(&current), false);
            if let Some(reason) =
                composition_rejection(&inner, &reservation.track, &current, crate::db::now_epoch())
            {
                tracing::info!(target: "dive", reason, "composition reservation rejected");
                Self::cancel_reservation_locked(&mut inner, reservation_id);
                return Err(DiveCommitError::Reservation(
                    ReservationError::CandidateIneligible,
                ));
            }
            if let Err(reason) =
                crate::recommendations::dive::artist_diversity::ArtistDiversityPolicy::default()
                    .check(&previous, &reservation.track)
            {
                tracing::info!(target: "dive", ?reason, "artist_diversity reservation rejected");
                Self::cancel_reservation_locked(&mut inner, reservation_id);
                return Err(DiveCommitError::Reservation(
                    ReservationError::CandidateIneligible,
                ));
            }
        }
        let (rid, pid, anchor_revision, gen_id, _reserved_rev, snapshot_rev) =
            Self::reservation_diag(&reservation, generation, reservation.queue_revision);
        tracing::debug!(
            target: "dive",
            event = "RESERVATION_VALIDATED",
            reservation_id = rid,
            playback_entry_id = %pid,
            anchor_revision,
            generation = gen_id,
            queue_revision = snapshot_rev,
            "Dive reservation validated"
        );

        let Some(track) = Self::reservation_track(&reservation) else {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            Self::trace_reservation_cancelled(
                &reservation,
                inner.lifecycle.current_generation(),
                reservation.queue_revision,
                "conversion_mismatch",
            );
            let _ = Self::cancel_reservation_locked(&mut inner, reservation_id);
            return Err(DiveCommitError::Reservation(
                ReservationError::CandidateIneligible,
            ));
        };

        let append = cas(
            queue,
            reservation.queue_revision,
            reservation.expected_current_id.as_deref(),
            reservation.playback_entry_id.clone(),
            track,
            select_new,
        );
        if let Err(error) = &append {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            let candidate_preserved = inner
                .queue
                .items
                .iter()
                .any(|entry| entry.entry_id == reservation.buffer_entry_id);
            match error {
                crate::queue::PlaybackQueueError::RevisionConflict { .. }
                | crate::queue::PlaybackQueueError::StaleCurrent
                | crate::queue::PlaybackQueueError::DuplicateEntryId { .. } => {
                    Self::trace_reservation_cancelled(
                        &reservation,
                        inner.lifecycle.current_generation(),
                        reservation.queue_revision,
                        "commit_conflict",
                    );
                    let _ = Self::cancel_reservation_locked(&mut inner, reservation_id);
                    return Err(DiveCommitError::Queue(error.clone()));
                }
                _ => {
                    Self::trace_reservation_failed(
                        &reservation,
                        inner.lifecycle.current_generation(),
                        reservation.queue_revision,
                        "queue_write_failed",
                        candidate_preserved,
                    );
                    let _ = Self::cancel_reservation_locked(&mut inner, reservation_id);
                    return Err(DiveCommitError::Queue(error.clone()));
                }
            }
        }

        // 4. Finalize under `DiveInner` using the exact durable CAS result.
        let committed = append.expect("successful append result");
        let mut reservation = reservation;
        reservation.phase = ReservationPhase::Persisted;
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(poisoned) => {
                // Preserve the receipt, but do not continue on a poisoned state.
                poisoned.into_inner().reservation = Some(reservation.clone());
                return Err(Self::reconciliation_error(&reservation));
            }
        };
        inner.reservation = Some(reservation.clone());
        if !committed.entries.iter().any(|entry| {
            entry.id == reservation.playback_entry_id
                && entry.origin == crate::queue::QueueOrigin::Dive
        }) {
            return Err(Self::reconciliation_error(&reservation));
        }
        self.apply_finalize_locked(&mut inner, &reservation, &committed);
        Ok(committed)
    }

    pub(super) fn reconciliation_error(reservation: &DiveReservation) -> DiveCommitError {
        DiveCommitError::DurableEntryMissing {
            reservation_id: reservation.reservation_id,
            playback_entry_id: reservation.playback_entry_id.clone(),
        }
    }

    pub(super) fn apply_finalize_locked(
        &self,
        inner: &mut DiveInner,
        reservation: &DiveReservation,
        state: &crate::queue::PlaybackState,
    ) {
        debug_assert_eq!(reservation.phase, ReservationPhase::Persisted);
        let generation = inner.lifecycle.current_generation();

        let mut removed = false;
        if let Some(position) = inner
            .queue
            .items
            .iter()
            .enumerate()
            .position(|(index, entry)| {
                inner
                    .queue
                    .current_index
                    .map_or(true, |current| index > current)
                    && entry.entry_id == reservation.buffer_entry_id
                    && entry.track.canonical_key == reservation.canonical_key
                    && entry.origin == QueueItemOrigin::Dive
                    && entry.stage == TrackLifecycleStage::Buffered
                    && !entry.pinned
            })
        {
            let current_id = inner
                .queue
                .current_index
                .and_then(|index| inner.queue.items.get(index))
                .map(|entry| entry.entry_id.clone());
            let len = inner.queue.items.len();
            let entry = inner.queue.items.remove(position);
            self.trace_queue(
                inner,
                trace::QueueOperation::Remove,
                inner
                    .trace_ordinals
                    .get(&entry.track.canonical_key)
                    .copied(),
                Some(position),
                None,
                len,
                inner.queue.items.len(),
            );
            inner.queue.current_index = current_id.and_then(|id| {
                inner
                    .queue
                    .items
                    .iter()
                    .position(|entry| entry.entry_id == id)
            });
            removed = true;
        }

        if inner
            .reservation
            .as_ref()
            .is_some_and(|active| active.reservation_id == reservation.reservation_id)
        {
            inner.reservation = None;
        }
        inner.last_finalized_reservation = Some(DiveReservation {
            phase: ReservationPhase::Finalized,
            ..reservation.clone()
        });
        tracing::debug!(
            target: "dive",
            event = "RESERVATION_FINALIZED",
            reservation_id = reservation.reservation_id,
            playback_entry_id = %reservation.playback_entry_id,
            anchor_revision = reservation.anchor_revision,
            generation,
            queue_revision = state.revision,
            consumed_buffer_entry = removed,
            "Dive reservation finalized"
        );
    }

    /** Resolve outstanding work before validating the cursor of a new append.
    A leftover precommit reservation belongs to an older request; cancel it
    rather than using its cursor or select intent for the new request. */
    pub(crate) fn outstanding_append(&self) -> Result<Option<DiveReservation>, ReservationError> {
        let _transaction = self
            .transaction_guard
            .lock()
            .map_err(|_| ReservationError::LockPoisoned)?;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ReservationError::LockPoisoned)?;
        match inner.reservation.clone() {
            Some(r) if r.phase == ReservationPhase::Reserved => {
                Self::cancel_reservation_locked(&mut inner, r.reservation_id);
                Ok(None)
            }
            reservation => Ok(reservation),
        }
    }
}
