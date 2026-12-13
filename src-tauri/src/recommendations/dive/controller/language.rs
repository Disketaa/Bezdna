use super::*;

/** Small amount of genre affinity granted when metadata enrichment discovers
genres for the current anchor. Deliberately weaker than a real listen so a
lookup cannot outweigh playback behaviour. */
pub(super) const ENRICHMENT_GENRE_WEIGHT: f64 = 0.25;
pub(super) const MAX_CANDIDATE_GENRE_LOOKUPS: usize = 5;
pub(super) const CANDIDATE_GENRE_LOOKUP_CONCURRENCY: usize = 2;
/** Upper bound for language lookups kept in memory. Candidate enrichment is
scheduled in bounded waves and never retries the same key in a wave. */
pub(super) const MAX_LANGUAGE_CACHE_ENTRIES: usize = 512;
/** Maximum candidate lookups considered in one scheduling pass. The effective
budget is reduced by the number of already-outstanding keys. */
pub(super) const MAX_LANGUAGE_OUTSTANDING: usize = 512;

pub(super) const MAX_LANGUAGE_CONCURRENT_REQUESTS: usize = 1;
pub(super) const LANGUAGE_NEGATIVE_TTL_SECS: i64 = 6 * 60 * 60;
pub(super) const LANGUAGE_LOOKUP_VERSION: u32 = 2;
pub(super) const LANGUAGE_MAX_RETRIES: u32 = 3;

pub(super) fn language_lookup_key(request: &LanguageRequest) -> String {
    serde_json::json!([
        LANGUAGE_LOOKUP_VERSION,
        request.artist,
        request.title,
        request.duration_ms,
        format!("{:?}", request.version_kind)
    ])
    .to_string()
}

pub(super) fn language_hint_ttl(hint: &LanguageHint) -> i64 {
    match hint.status {
        LanguageStatus::Unknown => LANGUAGE_NEGATIVE_TTL_SECS,
        _ => LANGUAGE_CACHE_TTL_SECS,
    }
}

#[derive(Clone)]
pub(crate) struct LanguageRetry {
    pub(super) lookup_key: String,
    pub(super) failures: u32,
    pub(super) not_before: tokio::time::Instant,
}

impl LanguageRetry {
    pub(super) fn blocks(&self, lookup_key: &str) -> bool {
        self.lookup_key == lookup_key
            && (self.failures > LANGUAGE_MAX_RETRIES
                || self.not_before > tokio::time::Instant::now())
    }
}

pub(super) fn language_retry_delay(failure: &LookupFailure, failures: u32) -> std::time::Duration {
    let backoff = 1u64 << failures.saturating_sub(1).min(LANGUAGE_MAX_RETRIES);
    let seconds = match failure {
        LookupFailure::RateLimited { retry_after_secs } => retry_after_secs
            .unwrap_or(30)
            .max(backoff)
            .min(u64::from(u32::MAX)),
        _ => backoff,
    };
    std::time::Duration::from_secs(seconds)
}

pub(super) fn language_negative_reason(reason: UnresolvedReason) -> &'static str {
    match reason {
        UnresolvedReason::NoMatch => "no_match",
        UnresolvedReason::AmbiguousMatch => "ambiguous_match",
        UnresolvedReason::NoLyrics => "no_lyrics",
        UnresolvedReason::LowConfidence => "low_confidence",
    }
}

pub(super) fn retrieval_budget(total: usize, enrichment_available: bool) -> usize {
    let reserved = if enrichment_available {
        MAX_CANDIDATE_GENRE_LOOKUPS.min(total / 2)
    } else {
        0
    };
    total - reserved
}

pub(super) fn needs_pool_refill(state: &DiveState, pool_size: usize, threshold: usize) -> bool {
    matches!(state, DiveState::Degraded | DiveState::Exhausted) || pool_size < threshold
}

pub(super) fn remaining_eligible_count(g: &DiveInner) -> usize {
    if g.pool.items.is_empty() {
        return 0;
    }
    if g.eligibility.raw > 0 {
        g.eligibility.remaining_eligible
    } else {
        g.pool.items.len()
    }
}

pub(super) fn effective_refill_threshold(g: &DiveInner) -> usize {
    g.config
        .refill_threshold
        .max(g.config.buffer_size.clamp(3, 5) * 2)
}

pub(super) const MAX_CONSECUTIVE_TRANSIENT_FAILURES: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]

pub(crate) enum AnchorLanguageState {
    /** Lookup has not started or is in flight. */
    Pending,
    /** Anchor resolved to a confirmed language. */
    Known,
    /** Anchor resolved as instrumental — no language restriction. */
    Instrumental,
    /** Anchor resolved as unknown (no reliable lyrics). */
    Unknown,
    /** Lookup failed with a network error; bounded retries may apply. */
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CandidateLanguageState {
    Eligible,
    PendingEnrichment,
    ConfirmedIncompatible,
    InconclusiveOrUnresolvable,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct LanguagePartition {
    pub(super) pending: usize,
    pub(super) confirmed_mismatch: usize,
    pub(super) inconclusive: usize,
}

pub(super) fn russian_retrieval_enabled(
    enabled: bool,
    state: AnchorLanguageState,
    hint: Option<&LanguageHint>,
) -> bool {
    enabled
        && state == AnchorLanguageState::Known
        && hint.and_then(LanguageHint::known_language) == Some("rus")
}

pub(super) fn fresh_retrieval_hint(hint: &LanguageHint, observed_at: i64, now: i64) -> bool {
    now.checked_sub(observed_at)
        .is_some_and(|age| age >= 0 && age < language_hint_ttl(hint))
}

#[test]
pub(super) fn russian_retrieval_requires_enabled_confirmed_anchor() {
    let rus = LanguageHint::known("rus", 0.9);
    assert!(russian_retrieval_enabled(
        true,
        AnchorLanguageState::Known,
        Some(&rus)
    ));
    assert!(!russian_retrieval_enabled(
        false,
        AnchorLanguageState::Known,
        Some(&rus)
    ));
    for state in [
        AnchorLanguageState::Pending,
        AnchorLanguageState::Error,
        AnchorLanguageState::Unknown,
        AnchorLanguageState::Instrumental,
    ] {
        assert!(!russian_retrieval_enabled(true, state, Some(&rus)));
    }
    assert!(!russian_retrieval_enabled(
        true,
        AnchorLanguageState::Known,
        None
    ));
    assert!(!russian_retrieval_enabled(
        true,
        AnchorLanguageState::Known,
        Some(&LanguageHint::known("eng", 0.9))
    ));
    assert!(!russian_retrieval_enabled(
        true,
        AnchorLanguageState::Known,
        Some(&LanguageHint::instrumental())
    ));
    let ttl = language_hint_ttl(&rus);
    assert!(fresh_retrieval_hint(&rus, 100, 100 + ttl - 1));
    assert!(!fresh_retrieval_hint(&rus, 100, 100 + ttl));
    assert!(!fresh_retrieval_hint(&rus, 101, 100));
}

/// Centralized language compatibility predicate for SourceLanguage mode.
///
/// Used at ranking, buffer insertion, and revalidation so all three paths
/// apply identical eligibility rules.
///
/// - Known anchor: only matching-language or instrumental candidates.
/// - Instrumental anchor: neutral — all candidates eligible.
/// - Unknown / Pending / Error / no anchor: no candidates eligible.
pub(super) fn language_eligible(
    anchor: Option<&LanguageHint>,
    candidate: Option<&LanguageHint>,
) -> bool {
    match (anchor, candidate) {
        (Some(a), Some(c)) if a.status == LanguageStatus::Known => {
            c.status == LanguageStatus::Instrumental
                || (c.status == LanguageStatus::Known
                    && a.language.is_some()
                    && a.language == c.language)
        }
        (Some(a), _) if a.status == LanguageStatus::Instrumental => true,
        _ => false,
    }
}

pub(super) fn classify_source_error(error: &str) -> &'static str {
    let error = error.to_ascii_lowercase();
    if error.contains("401") || error.contains("unauthorized") || error.contains("auth") {
        "authentication"
    } else if error.contains("429") || error.contains("rate limit") {
        "rate_limited"
    } else if error.contains("timeout") || error.contains("timed out") {
        "timeout"
    } else {
        "provider_error"
    }
}

pub(super) fn log_candidate_accept(
    decision: &crate::recommendations::discovery::diagnostics::DiscoveryDecision,
) {
    let ranked = &decision.item.item;
    let candidate = &ranked.candidate;
    tracing::info!(
        target: "dive",
        "[CANDIDATE_ACCEPTED] {} — {} | Context: {:.2} | Genres: {} | Genre match: {} | Fatigue: {:.2} | Origin: {:?}",
        safe_log_text(candidate.track.primary_artist_name()),
        safe_log_text(&candidate.track.title),
        ranked.breakdown.context_compatibility.score,
        track_genres_label(&candidate.track.genres),
        genre_match_label(ranked.breakdown.context_compatibility.genre_match),
        decision.item.fatigue.total_fatigue_penalty,
        candidate.primary_origin.source_kind
    );
}

pub(super) fn log_candidate_rejection(
    item: &crate::recommendations::ranking::RankedPoolItem,
    reason: CandidateDecisionReason,
    fatigue_penalty: Option<f64>,
) {
    let candidate = &item.candidate;
    let fatigue = fatigue_penalty
        .map(|penalty| format!("{penalty:.2}"))
        .unwrap_or_else(|| "-".to_string());
    tracing::info!(
        target: "dive",
        "[REJECT] {} — {} | Context: {:.2} | Genres: {} | Genre match: {} | Fatigue: {} | Reason: {}",
        safe_log_text(candidate.track.primary_artist_name()),
        safe_log_text(&candidate.track.title),
        item.breakdown.context_compatibility.score,
        track_genres_label(&candidate.track.genres),
        genre_match_label(item.breakdown.context_compatibility.genre_match),
        fatigue,
        decision_reason_label(reason)
    );
}

pub(super) fn anchor_label(seed: &DiveSeedContext) -> String {
    seed.track
        .as_ref()
        .map(|track| safe_log_text(&track.label))
        .or_else(|| seed.artist_name.as_deref().map(safe_log_text))
        .or_else(|| seed.genres.first().map(|genre| safe_log_text(genre)))
        .or_else(|| seed.genre.as_deref().map(safe_log_text))
        .unwrap_or_else(|| "none".to_string())
}

pub(super) fn log_anchor(seed: &DiveSeedContext, revision: u64) {
    let anchor = anchor_label(seed);
    tracing::info!(target: "dive", "[DIVE] Anchor: {anchor} | Revision: {revision}");
}

pub(super) fn log_anchor_changed(
    old: &DiveSeedContext,
    new: &DiveSeedContext,
    reason: &str,
    revision: u64,
) {
    tracing::info!(target: "dive", "[ANCHOR_CHANGED] old={} | new={} | old_genres={} | new_genres={} | reason={} | revision={}",
        anchor_label(old), anchor_label(new), track_genres_label(&old.genres), track_genres_label(&new.genres), reason, revision);
}

/// Freshness token carried through an asynchronous genre lookup.
///
/// `revision` is the anchor revision captured before the lookup started and
/// `playback_id` identifies the playback that requested it. Both are checked
/// when the result comes back so a late lookup cannot rewrite a newer context.
#[derive(Debug, Clone, Default)]
pub struct EnrichmentContext {
    pub track_id: Option<String>,
    pub playback_id: Option<String>,
    pub revision: Option<u64>,
}

/** What an enrichment result was allowed to change. */
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct EnrichmentApplyResult {
    pub stale: bool,
    pub seed_updated: bool,
    pub pool_updated: usize,
    pub queue_updated: usize,
    pub buffer_replaced: bool,
}

/** Writes resolved metadata onto a track, preserving existing tags. */
pub(super) fn apply_resolved_metadata(
    track: &mut crate::recommendations::models::TrackIdentity,
    resolved: &ResolvedGenre,
) {
    crate::genre::merge_raw_tags(&mut track.tags, &resolved.tags);
    if resolved.genres.is_empty() {
        return;
    }
    // A broad provider label must not erase a more precise existing genre.
    let would_downgrade = has_microgenre(&track.genres) && !has_microgenre(&resolved.genres);
    if !would_downgrade {
        crate::genre::merge_raw_tags(&mut track.tags, &track.genres);
        track.genres = resolved.genres.clone();
        track.genre_source = Some(resolved.source.clone());
        track.genre_source_level = None;
        track.genre_confidence = resolved.confidence;
    }
}

pub(super) fn ranking_context_for_seed(seed: &DiveSeedContext) -> RankingContext {
    let seed_genres = if seed.genres.is_empty() {
        seed.genre.iter().cloned().collect::<Vec<_>>()
    } else {
        seed.genres.clone()
    };
    let genre_confidence = if seed.track.is_none()
        && seed.genre_source_level.is_none()
        && seed.genre_source.is_none()
        && seed.genre_confidence.is_none()
        && !seed_genres.is_empty()
    {
        1.0
    } else {
        genre_source_confidence(
            seed.genre_source_level,
            seed.genre_source.as_deref(),
            seed.genre_confidence,
        )
    };
    let precomputed_target_genres = seed_genres
        .iter()
        .filter_map(|genre| {
            classify_genre(genre).map(|classified| (classified.name, genre_confidence))
        })
        .collect();
    let anchor_track_id = seed
        .track
        .as_ref()
        .map(|track| track.provider_track_id.clone());
    let anchor_provider = seed.artist_provider();
    let anchor_artist_refs = seed
        .artist_ids
        .iter()
        .filter_map(|artist_id| {
            anchor_provider.map(|provider| {
                crate::recommendations::models::ExternalRef::new(provider, artist_id)
            })
        })
        .collect();
    let anchor_artist_ids = seed
        .artist_ids
        .iter()
        .filter_map(|artist_id| {
            anchor_provider.map(|provider| format!("bzd:artist:{provider}:{artist_id}"))
        })
        .collect();
    RankingContext {
        seed_genres,
        anchor_track_id,
        anchor_artist_ids,
        anchor_artist_refs,
        precomputed_target_genres,
        ..RankingContext::default()
    }
}

impl DiveController {
    pub(crate) fn revalidate_playback_language(&self, revision: u64) {
        self.revalidate_playback_language_with(revision, || {});
    }

    pub(super) fn playback_language_eligible(g: &DiveInner, track_id: &str, now: i64) -> bool {
        use crate::recommendations::dive::LanguageAffinityPreset;
        if g.config.language_affinity_preset != LanguageAffinityPreset::SourceLanguage {
            return true;
        }
        let hint = |key: &str| {
            g.language_cache
                .get(key)
                .filter(|(hint, at)| now.saturating_sub(*at) < language_hint_ttl(hint))
                .map(|(hint, _)| hint)
        };
        let anchor = g
            .seed
            .track
            .as_ref()
            .and_then(|track| language_track_key(&track.provider_track_id))
            .and_then(|key| hint(&key));
        let candidate = language_track_key(track_id).and_then(|key| hint(&key));
        /* Only reject already-queued entries on a confirmed language mismatch;
        missing or expired cache hints must not skip existing queue items. */
        match (anchor, candidate) {
            (Some(a), Some(c)) if a.status == LanguageStatus::Known => {
                c.status != LanguageStatus::Known
                    || (a.language.is_some() && a.language == c.language)
            }
            _ => true,
        }
    }

    pub(super) fn revalidate_playback_language_with(
        &self,
        revision: u64,
        before_cas: impl FnMut(),
    ) {
        self.revalidate_playback_language_in_context(revision, None, before_cas);
    }

    pub(super) fn revalidate_playback_language_in_context(
        &self,
        revision: u64,
        epoch: Option<u64>,
        mut before_cas: impl FnMut(),
    ) {
        use crate::queue::{PlaybackQueueError, QueueOrigin};
        use crate::recommendations::dive::LanguageAffinityPreset;
        let Some(sync) = self.playback_sync.read().ok().and_then(|sync| sync.clone()) else {
            return;
        };
        let Ok(transaction) = self.transaction_guard.lock() else {
            tracing::error!("Dive language revalidation: poisoned transaction lock");
            return;
        };
        const MAX_ATTEMPTS: usize = 3;
        for attempt in 1..=MAX_ATTEMPTS {
            let snapshot = match sync.queue.try_state() {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    tracing::error!(?error, "Dive language revalidation snapshot failed");
                    return;
                }
            };
            let stale = {
                let Ok(g) = self.inner.lock() else {
                    tracing::error!("Dive language revalidation: poisoned state lock");
                    return;
                };
                if g.anchor_revision != revision
                    || epoch.is_some_and(|epoch| *g.language_epoch.borrow() != epoch)
                {
                    return;
                }
                if g.config.language_affinity_preset != LanguageAffinityPreset::SourceLanguage
                    || matches!(g.state, DiveState::Disabled)
                {
                    Vec::new()
                } else {
                    let now = crate::db::now_epoch();
                    let start = snapshot.current_index.map_or(0, |index| index + 1);
                    snapshot
                        .entries
                        .iter()
                        .skip(start)
                        .filter(|entry| entry.origin == QueueOrigin::Dive)
                        .filter(|entry| !Self::playback_language_eligible(&g, &entry.track.id, now))
                        .map(|entry| entry.id.clone())
                        .collect::<Vec<_>>()
                }
            };
            let queue_revision_before = snapshot.revision;
            let reason = "source_language_incompatible";
            tracing::debug!(anchor_revision = revision, queue_revision_before, attempt, entry_ids = ?stale, reason, "LANGUAGE_REVALIDATION_STARTED");
            before_cas();
            match sync.queue.remove_future_dive_if_revision(&snapshot, &stale) {
                Ok(Some(state)) => {
                    sync.prefetch.clear();
                    tracing::info!(anchor_revision = revision, queue_revision_before, queue_revision_after = state.revision, entry_ids = ?stale, reason, "LANGUAGE_REVALIDATION_COMMITTED");
                    drop(transaction);
                    (sync.notify)(state);
                    return;
                }
                Ok(None) => return,
                Err(
                    error @ (PlaybackQueueError::RevisionConflict { .. }
                    | PlaybackQueueError::StaleCurrent),
                ) => {
                    let queue_revision_after = match error {
                        PlaybackQueueError::RevisionConflict { actual, .. } => actual,
                        _ => queue_revision_before,
                    };
                    tracing::debug!(anchor_revision = revision, queue_revision_before, queue_revision_after, attempt, entry_ids = ?stale, reason, ?error, "LANGUAGE_REVALIDATION_CONFLICT");
                    if attempt < MAX_ATTEMPTS {
                        continue;
                    }
                    tracing::warn!(anchor_revision = revision, queue_revision_before, queue_revision_after, attempt, entry_ids = ?stale, reason, ?error, "LANGUAGE_REVALIDATION_FAILED");
                }
                Err(error) => {
                    sync.prefetch.clear();
                    tracing::error!(anchor_revision = revision, queue_revision_before, queue_revision_after = queue_revision_before, entry_ids = ?stale, reason, ?error, "LANGUAGE_REVALIDATION_FAILED");
                }
            }
            return;
        }
    }

    pub(super) fn collect_candidate_language_requests(
        &self,
        g: &DiveInner,
        anchor_key: &str,
        now: i64,
        dislikes: Option<&HashSet<String>>,
        playback: Option<&crate::queue::PlaybackState>,
    ) -> Vec<(String, LanguageRequest)> {
        let mut pending = Vec::new();
        let mut seen = HashSet::new();
        let mut cached = 0;
        let mut deferred_budget = 0;
        let budget = MAX_LANGUAGE_OUTSTANDING.saturating_sub(g.language_inflight.len());
        let mut consider = |track: &crate::recommendations::models::TrackIdentity| {
            let Some(key) = track
                .provider_track_id("yandex")
                .and_then(language_track_key)
            else {
                return;
            };
            if key == anchor_key || !seen.insert(key.clone()) || g.language_inflight.contains(&key)
            {
                return;
            }
            if g.language_cache.get(&key).is_some_and(|(hint, ts)| {
                hint.status != LanguageStatus::Unknown
                    && now.saturating_sub(*ts) < language_hint_ttl(hint)
            }) {
                cached += 1;
                return;
            }
            let Some(request) = language_request_from_track(track) else {
                return;
            };
            let lookup_key = language_lookup_key(&request);
            if g.language_failures
                .get(&key)
                .is_some_and(|retry| retry.blocks(&lookup_key))
            {
                return;
            }
            if self.language_negative_suppresses(g, &key, &lookup_key, now) {
                cached += 1;
                return;
            }
            if pending.len() < budget {
                pending.push((key, request));
            } else {
                deferred_budget += 1;
            }
        };

        if let Some(state) = playback {
            for entry in state
                .entries
                .iter()
                .skip(state.current_index.map_or(0, |i| i + 1))
            {
                if entry.origin == crate::queue::QueueOrigin::Dive && entry.track.playable {
                    consider(
                        &crate::recommendations::models::TrackIdentity::from_source_track(
                            &entry.track,
                            crate::recommendations::models::provider_for_track_id(&entry.track.id),
                        ),
                    );
                }
            }
        }
        let after_current = g.queue.current_index.map(|index| index + 1).unwrap_or(0);
        /* Keep already-buffered future Dive occurrences ahead of pool entries;
        their occurrence identity is authoritative even when pool metadata
        would otherwise fail eligibility checks. */
        for entry in g.queue.items.iter().skip(after_current) {
            if entry.origin == QueueItemOrigin::Dive && !entry.pinned {
                consider(&entry.track);
            }
        }
        let excluded = playback.map(|state| playback_entry_exclusions(&state.entries));
        let (mut base_eligible, mut excluded_queue, mut excluded_cooldown) = (0, 0, 0);
        for item in &g.pool.items {
            let disliked = dislikes.is_some_and(|keys| keys.contains(&item.track.canonical_key));
            if !item.playable || disliked {
                continue;
            }
            match candidate_queue_or_cooldown_exclusion(item, g, disliked, now, excluded.as_ref()) {
                (true, Some(trace::ExclusionReason::Cooldown)) => excluded_cooldown += 1,
                (true, _) => excluded_queue += 1,
                (false, _) => {
                    base_eligible += 1;
                    consider(&item.track);
                }
            }
        }
        let inflight = usize::from(g.language_running.is_some());
        tracing::debug!(target: "dive", anchor_revision = g.anchor_revision,
            generation = g.lifecycle.current_generation(), cache_size = g.language_cache.len(),
            base_eligible, cached, queued = g.language_inflight.len().saturating_sub(inflight),
            inflight, scheduled = pending.len(), excluded_queue, excluded_cooldown,
            deferred_budget, "LANGUAGE_SCHEDULER");
        pending
    }

    pub(super) fn schedule_candidate_language_requests_locked(
        &self,
        g: &mut DiveInner,
        provider: &Arc<RegisteredProvider>,
        anchor_key: &str,
        now: i64,
        dislikes: Option<&HashSet<String>>,
        playback: Option<&crate::queue::PlaybackState>,
    ) {
        let pending =
            self.collect_candidate_language_requests(g, anchor_key, now, dislikes, playback);
        if pending.is_empty() {
            return;
        }
        for (key, _) in &pending {
            g.language_inflight.insert(key.clone());
        }
        self.spawn_language_lookups_locked(
            pending,
            Some(anchor_key.to_string()),
            g.anchor_revision,
            &g.language_epoch,
            Some(Arc::clone(provider)),
        );
    }

    #[cfg(test)]
    pub(super) fn schedule_language_enrichment_locked(
        &self,
        g: &mut DiveInner,
        provider: &Arc<RegisteredProvider>,
        now: i64,
    ) {
        self.schedule_language_enrichment(g, provider, now, None, None);
    }

    pub(super) fn schedule_language_enrichment(
        &self,
        g: &mut DiveInner,
        provider: &Arc<RegisteredProvider>,
        now: i64,
        dislikes: Option<&HashSet<String>>,
        playback: Option<&crate::queue::PlaybackState>,
    ) {
        use crate::recommendations::dive::LanguageAffinityPreset;
        if provider.id != "yandex"
            || matches!(g.state, DiveState::Disabled)
            || g.config.language_affinity_preset == LanguageAffinityPreset::Flexible
        {
            return;
        }
        let cache_len_before = g.language_cache.len();
        g.language_cache
            .retain(|_, (hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint));
        if g.language_cache.len() != cache_len_before {
            g.language_negative_keys
                .retain(|key, _| g.language_cache.contains_key(key));
            Self::invalidate_reservation_locked(g, "language_changed");
        }

        let Some(anchor_key) = g
            .seed
            .track
            .as_ref()
            .and_then(|track| language_track_key(&track.provider_track_id))
        else {
            return;
        };
        let anchor_state_before = g.anchor_language_state;
        Self::sync_anchor_language_from_cache(g, now);
        if g.anchor_language_state != anchor_state_before {
            Self::invalidate_reservation_locked(g, "language_changed");
        }
        let anchor_request = g
            .seed
            .track
            .as_ref()
            .filter(|track| !track.artist.trim().is_empty() && !track.title.trim().is_empty())
            .map(|track| {
                LanguageRequest::new(track.artist.clone(), track.title.clone(), track.duration_ms)
            });

        /* The Session Anchor is resolved first. Candidates are only scheduled
        once the anchor has a definitive cached outcome (known or
        instrumental). Unknown and error states block publication. */
        if let Some(request) = anchor_request {
            let anchor_resolved = matches!(
                g.anchor_language_state,
                AnchorLanguageState::Known | AnchorLanguageState::Instrumental
            );
            if !anchor_resolved {
                let lookup_key = language_lookup_key(&request);
                if self.language_negative_suppresses(g, &anchor_key, &lookup_key, now) {
                    if g.anchor_language_state != AnchorLanguageState::Unknown {
                        g.anchor_language_state = AnchorLanguageState::Unknown;
                        Self::invalidate_reservation_locked(g, "language_changed");
                    }
                    return;
                }
                if g.language_cache
                    .get(&anchor_key)
                    .is_some_and(|(hint, _)| hint.status == LanguageStatus::Unknown)
                {
                    g.language_cache.remove(&anchor_key);
                    g.language_negative_keys.remove(&anchor_key);
                }
                if g.language_failures
                    .get(&anchor_key)
                    .is_some_and(|retry| retry.blocks(&lookup_key))
                {
                    if g.anchor_language_state != AnchorLanguageState::Error {
                        g.anchor_language_state = AnchorLanguageState::Error;
                        Self::invalidate_reservation_locked(g, "language_changed");
                    }
                    return;
                }
                if g.language_inflight.len() < MAX_LANGUAGE_OUTSTANDING
                    && g.language_inflight.insert(anchor_key.clone())
                {
                    if g.anchor_language_state != AnchorLanguageState::Error {
                        g.anchor_language_state = AnchorLanguageState::Pending;
                        tracing::info!(target: "dive", revision = g.anchor_revision,
                            "[LANGUAGE_GATE] state=pending revision={}", g.anchor_revision);
                    }
                    Self::invalidate_reservation_locked(g, "language_changed");
                    self.spawn_language_lookups_locked(
                        vec![(anchor_key.clone(), request)],
                        Some(anchor_key),
                        g.anchor_revision,
                        &g.language_epoch,
                        Some(Arc::clone(provider)),
                    );
                }
                return;
            }
        }

        /* Strict instrumental anchor is neutral: every candidate is eligible,
        so candidate lookups are unnecessary and are skipped. Non-strict
        presets (Flexible/Balanced) are handled by `apply_language_adjustment`
        and still enrich candidates for scoring. */
        if g.anchor_language_state == AnchorLanguageState::Instrumental
            && g.config.language_affinity_preset == LanguageAffinityPreset::SourceLanguage
        {
            return;
        }
        self.schedule_candidate_language_requests_locked(
            g,
            provider,
            &anchor_key,
            now,
            dislikes,
            playback,
        );
    }

    pub(super) fn language_negative_suppresses(
        &self,
        g: &DiveInner,
        key: &str,
        lookup_key: &str,
        now: i64,
    ) -> bool {
        (g.language_negative_keys
            .get(key)
            .is_some_and(|seen| seen == lookup_key)
            && g.language_cache
                .get(key)
                .is_some_and(|(hint, at)| now.saturating_sub(*at) < language_hint_ttl(hint)))
            || self
                .db
                .track_language_retry_suppressed("yandex", key, lookup_key, now)
                .unwrap_or_else(|error| {
                    tracing::debug!(%error, "Failed to read language retry marker");
                    false
                })
    }

    pub(super) fn language_playback_snapshot(&self) -> Option<crate::queue::PlaybackState> {
        let sync = self.playback_sync.read().ok()?.clone()?;
        sync.queue.try_state().ok()
    }

    pub(super) fn schedule_current_language(
        &self,
        provider: &Arc<RegisteredProvider>,
        context: Option<(u64, u64)>,
    ) {
        let Ok(_transaction) = self.transaction_guard.lock() else {
            return;
        };
        let Ok(intelligence) = self.intelligence.lock() else {
            return;
        };
        let snapshot = intelligence.snapshot();
        drop(intelligence);
        let playback = self.language_playback_snapshot();
        let Ok(mut g) = self.inner.lock() else { return };
        if context.is_some_and(|(revision, epoch)| {
            g.anchor_revision != revision || *g.language_epoch.borrow() != epoch
        }) {
            return;
        }
        self.schedule_language_enrichment(
            &mut g,
            provider,
            crate::db::now_epoch(),
            Some(&snapshot.explicit_dislikes),
            playback.as_ref(),
        );
    }

    pub(super) fn spawn_language_lookups_locked(
        &self,
        pending: Vec<(String, LanguageRequest)>,
        anchor_key: Option<String>,
        revision: u64,
        epoch: &tokio::sync::watch::Sender<u64>,
        provider: Option<Arc<RegisteredProvider>>,
    ) {
        use crate::recommendations::dive::LanguageAffinityPreset;
        let scheduled = pending.len();
        for (key, request) in pending {
            let inner = Arc::clone(&self.inner);
            let lookup = Arc::clone(&self.language_lookup);
            let gate = Arc::clone(&self.language_gate);
            let controller = self.clone();
            let anchor_key = anchor_key.clone();
            let provider = provider.clone();
            let task_key = key.clone();
            let mut cancellation = epoch.subscribe();
            let request_epoch = *cancellation.borrow_and_update();
            tokio::spawn(async move {
                let _permit = tokio::select! {
                    biased;
                    _ = cancellation.changed() => {
                        tracing::debug!(target: "dive", revision, "LANGUAGE_STALE_REQUEST_DISCARDED");
                        return;
                    }
                    permit = gate.acquire() => match permit {
                        Ok(permit) => permit,
                        Err(_) => {
                            if let Ok(mut g) = inner.lock() {
                                if *g.language_epoch.borrow() == request_epoch {
                                    g.language_inflight.remove(&task_key);
                                }
                            }
                            return;
                        }
                    },
                };
                let cooldown = inner
                    .lock()
                    .ok()
                    .and_then(|g| g.language_rate_limited_until);
                if let Some(until) = cooldown {
                    tokio::select! {
                        biased;
                        _ = cancellation.changed() => return,
                        _ = tokio::time::sleep_until(until) => {},
                    }
                }
                {
                    let Ok(mut g) = inner.lock() else { return };
                    if *g.language_epoch.borrow() != request_epoch {
                        tracing::debug!(target: "dive", revision, "LANGUAGE_STALE_REQUEST_DISCARDED");
                        return;
                    }
                    if g.anchor_revision != revision
                        || g.config.language_affinity_preset == LanguageAffinityPreset::Flexible
                        || matches!(g.state, DiveState::Disabled)
                    {
                        g.language_inflight.remove(&task_key);
                        return;
                    }
                    g.language_running = Some(task_key.clone());
                }
                tracing::debug!(target: "dive", revision, "LANGUAGE_REQUEST_STARTED");
                let lookup_key = language_lookup_key(&request);
                let result = lookup.lookup(&request).await;
                let outcome = match &result {
                    Ok(LookupOutcome::Resolved(hint)) => hint.status.as_str(),
                    Ok(LookupOutcome::Unresolved(reason)) => language_negative_reason(*reason),
                    Err(_) => "error",
                };
                tracing::debug!(target: "dive", revision, outcome, "LANGUAGE_REQUEST_COMPLETED");
                let is_anchor = anchor_key.as_deref() == Some(task_key.as_str());
                let mut anchor_updated = false;
                let mut anchor_instrumental = false;
                let mut anchor_resolved = false;
                let mut candidate_resolved = false;
                let mut candidate_terminal_failure = false;
                let mut retry_at = None;
                let _transaction = controller
                    .transaction_guard
                    .lock()
                    .expect("transaction guard");
                let playback = controller.language_playback_snapshot();
                if let Ok(mut g) = inner.lock() {
                    g.language_running = None;
                    let current = g.anchor_revision == revision
                        && *g.language_epoch.borrow() == request_epoch
                        && !matches!(g.state, DiveState::Disabled)
                        && g.config.language_affinity_preset != LanguageAffinityPreset::Flexible;
                    let previous_anchor_state = g.anchor_language_state;
                    let mut reservation_inputs_changed = false;
                    g.language_inflight.remove(&task_key);
                    if let Ok(outcome) = &result {
                        g.language_failures.remove(&task_key);
                        let (hint, negative) = match outcome {
                            LookupOutcome::Resolved(hint) => (hint.clone(), None),
                            LookupOutcome::Unresolved(reason) => (
                                LanguageHint::unknown(),
                                Some((language_negative_reason(*reason), lookup_key.as_str())),
                            ),
                        };
                        let cached_at = crate::db::now_epoch();
                        let previous_hint = g
                            .language_cache
                            .get(&task_key)
                            .map(|(hint, _)| hint.clone());
                        g.language_cache
                            .insert(task_key.clone(), (hint.clone(), cached_at));
                        if negative.is_some() {
                            g.language_negative_keys
                                .insert(task_key.clone(), lookup_key.clone());
                        } else {
                            g.language_negative_keys.remove(&task_key);
                        }
                        Self::bound_language_cache(&mut g, playback.as_ref(), &task_key);
                        if previous_hint.as_ref() != Some(&hint) {
                            reservation_inputs_changed = true;
                        }
                        let entry = crate::db::TrackLanguageEntry {
                            provider: "yandex".to_string(),
                            track_id: task_key.clone(),
                            status: hint.status.as_str().to_string(),
                            language: hint.language.clone(),
                            confidence: hint.confidence,
                            updated_at: cached_at,
                            expires_at: cached_at + language_hint_ttl(&hint),
                        };
                        if let Err(error) = controller.db.store_track_language(&entry, negative) {
                            tracing::debug!(%error, "[LANGUAGE] Failed to persist lookup");
                        }
                        tracing::debug!(target: "dive", revision, current, "LANGUAGE_CACHE_PUBLISHED");
                        if !current {
                            if reservation_inputs_changed {
                                Self::invalidate_reservation_locked(&mut g, "language_changed");
                            }
                            return;
                        }
                        if is_anchor {
                            anchor_resolved = true;
                            match hint.status {
                                LanguageStatus::Known => {
                                    g.anchor_language_state = AnchorLanguageState::Known;
                                    anchor_updated = true;
                                    if g.config.experimental_russian_rotor
                                        && hint.known_language() == Some("rus")
                                        && !matches!(g.state, DiveState::Disabled)
                                    {
                                        controller.schedule_recovery_locked(&mut g, 0);
                                    }
                                    tracing::info!(
                                        target: "dive",
                                        language = hint.language.as_deref().unwrap_or("?"),
                                        revision = g.anchor_revision,
                                        "[LANGUAGE_GATE] state=known language={} revision={}",
                                        hint.language.as_deref().unwrap_or("?"),
                                        g.anchor_revision
                                    );
                                }
                                LanguageStatus::Instrumental => {
                                    g.anchor_language_state = AnchorLanguageState::Instrumental;
                                    anchor_instrumental = true;
                                    tracing::info!(
                                        target: "dive",
                                        revision = g.anchor_revision,
                                        "[LANGUAGE_GATE] state=instrumental revision={}",
                                        g.anchor_revision
                                    );
                                }
                                LanguageStatus::Unknown => {
                                    g.anchor_language_state = AnchorLanguageState::Unknown;
                                    g.eligibility.anchor_language_blocked = true;
                                    tracing::info!(
                                        target: "dive",
                                        revision = g.anchor_revision,
                                        "[LANGUAGE_GATE] state=unknown revision={}",
                                        g.anchor_revision
                                    );
                                }
                            }
                        } else {
                            candidate_resolved = true;
                        }
                    } else if let Err(failure) = result {
                        // Lookup error — never cache as Unknown.
                        let failures = g
                            .language_failures
                            .get(&task_key)
                            .filter(|retry| retry.lookup_key == lookup_key)
                            .map_or(1, |retry| retry.failures.saturating_add(1));
                        let not_before =
                            tokio::time::Instant::now() + language_retry_delay(&failure, failures);
                        if matches!(failure, LookupFailure::RateLimited { .. }) {
                            g.language_rate_limited_until = Some(not_before);
                        }
                        g.language_failures.insert(
                            task_key.clone(),
                            LanguageRetry {
                                lookup_key,
                                failures: if matches!(failure, LookupFailure::Malformed) {
                                    LANGUAGE_MAX_RETRIES + 1
                                } else {
                                    failures
                                },
                                not_before,
                            },
                        );
                        if !current {
                            return;
                        }
                        if failures <= LANGUAGE_MAX_RETRIES
                            && !matches!(failure, LookupFailure::Malformed)
                        {
                            retry_at = Some(not_before);
                        } else if !is_anchor {
                            candidate_terminal_failure = true;
                        }
                        tracing::debug!(target: "dive", revision, ?failure, failures, "LANGUAGE_REQUEST_FAILED");
                        if is_anchor {
                            g.anchor_language_state = AnchorLanguageState::Error;
                            g.eligibility.anchor_language_blocked = true;
                            tracing::warn!(
                                target: "dive",
                                revision = g.anchor_revision,
                                "[LANGUAGE_GATE] state=error revision={}",
                                g.anchor_revision
                            );
                        }
                    }
                    if g.anchor_language_state != previous_anchor_state {
                        reservation_inputs_changed = true;
                    }
                    if reservation_inputs_changed {
                        Self::invalidate_reservation_locked(&mut g, "language_changed");
                    }
                }
                drop(_transaction);
                drop(_permit);
                if let Some(provider) = provider.as_ref() {
                    controller.schedule_current_language(provider, Some((revision, request_epoch)));
                    if let Some(until) = retry_at {
                        tokio::select! {
                            biased;
                            _ = cancellation.changed() => return,
                            _ = tokio::time::sleep_until(until) => {},
                        }
                        controller
                            .schedule_current_language(provider, Some((revision, request_epoch)));
                    }
                }
                if anchor_resolved {
                    controller.rebuild_future_after_anchor_language(revision, Some(request_epoch));
                } else if candidate_resolved || candidate_terminal_failure {
                    controller
                        .revalidate_future_after_candidate_language(revision, Some(request_epoch));
                }
                if anchor_resolved || candidate_resolved || candidate_terminal_failure {
                    if anchor_resolved || candidate_resolved {
                        controller.revalidate_playback_language_in_context(
                            revision,
                            Some(request_epoch),
                            || {},
                        );
                    }
                    if let Ok(_transaction) = controller.transaction_guard.lock() {
                        let ready = inner
                            .lock()
                            .map(|g| {
                                g.anchor_revision == revision
                                    && *g.language_epoch.borrow() == request_epoch
                                    && Self::has_ready_dive_buffer(&g)
                            })
                            .unwrap_or(false);
                        if ready {
                            controller.notify_recovered();
                        }
                    }
                }
                if (anchor_updated
                    || anchor_instrumental
                    || candidate_resolved
                    || candidate_terminal_failure)
                    && controller.get_config().language_affinity_preset
                        == LanguageAffinityPreset::SourceLanguage
                {
                    /* This runs in the background lookup task, never on
                    the playback path. Reevaluate whether a genuine deficit
                    remains after language enrichment updates. */
                    controller
                        .refill_if_needed(None, None, crate::db::now_epoch())
                        .await;
                }
            });
        }
        if scheduled > 0 {
            tracing::info!(target: "dive", scheduled, "[LANGUAGE] Background lookups scheduled");
        }
    }

    /** Replaces only unpinned future Dive entries after the Session Anchor
    language becomes known. The current track and manual queue are untouched. */
    pub(super) fn rebuild_future_after_anchor_language(&self, revision: u64, epoch: Option<u64>) {
        use crate::recommendations::dive::LanguageAffinityPreset;
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let snapshot = match self.intelligence.lock() {
            Ok(intel) => intel.snapshot(),
            Err(_) => return,
        };
        let playback = self.language_playback_snapshot();
        let Ok(mut g) = self.inner.lock() else { return };
        if g.anchor_revision != revision
            || epoch.is_some_and(|epoch| *g.language_epoch.borrow() != epoch)
            || g.config.language_affinity_preset == LanguageAffinityPreset::Flexible
            || matches!(g.state, DiveState::Disabled)
        {
            return;
        }
        Self::invalidate_reservation_locked(&mut g, "language_changed");
        let before = g.queue.future_dive_count();
        g.queue.remove_future_dive_items();
        self.refresh_buffer_for_exclusions_locked(
            &mut g,
            &snapshot,
            crate::db::now_epoch(),
            None,
            playback.as_ref(),
        );
        tracing::info!(
            target: "dive",
            before,
            after = g.queue.future_dive_count(),
            "[LANGUAGE] Future buffer rebuilt after anchor enrichment"
        );
    }

    /** Re-checks already buffered future Dive entries after a candidate
    language becomes known. Under strict affinity, confirmed mismatches are
    removed and the buffer is refilled. The current track, played history
    and manual queue are never touched. */
    pub(super) fn revalidate_future_after_candidate_language(
        &self,
        revision: u64,
        epoch: Option<u64>,
    ) {
        use crate::recommendations::dive::LanguageAffinityPreset;
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let snapshot = match self.intelligence.lock() {
            Ok(intel) => intel.snapshot(),
            Err(_) => return,
        };
        let playback = self.language_playback_snapshot();
        let Ok(mut g) = self.inner.lock() else { return };
        if g.anchor_revision != revision
            || epoch.is_some_and(|epoch| *g.language_epoch.borrow() != epoch)
            || g.config.language_affinity_preset != LanguageAffinityPreset::SourceLanguage
            || matches!(g.state, DiveState::Disabled)
        {
            return;
        }
        let now = crate::db::now_epoch();
        // Snapshot hints before any mutable borrow of g.
        let anchor = g
            .session_anchor
            .as_ref()
            .and_then(|anchor| anchor.track_id.as_deref())
            .filter(|id| id.starts_with("ym:"))
            .and_then(language_track_key);
        let anchor_hint = anchor.as_deref().and_then(|key| {
            g.language_cache
                .get(key)
                .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
                .map(|(hint, _)| hint.clone())
        });
        let Some(anchor_hint) = anchor_hint else {
            return;
        };
        let anchor_lang = anchor_hint
            .known_language()
            .unwrap_or("unknown")
            .to_string();
        /* Collect candidate hints into a local map to avoid borrowing g during
        the mutable queue operations below. */
        let candidate_hints: HashMap<String, Option<LanguageHint>> = g
            .queue
            .items
            .iter()
            .filter_map(|entry| {
                if entry.origin != QueueItemOrigin::Dive || entry.pinned {
                    return None;
                }
                let hint = entry
                    .track
                    .provider_track_id("yandex")
                    .and_then(language_track_key)
                    .and_then(|key| g.language_cache.get(&key))
                    .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
                    .map(|(hint, _)| hint.clone());
                Some((entry.entry_id.clone(), hint))
            })
            .collect();
        let mut removed = 0usize;
        let stale: Vec<String> = candidate_hints
            .iter()
            .filter_map(|(entry_id, hint)| {
                if !language_eligible(Some(&anchor_hint), hint.as_ref()) {
                    Some(entry_id.clone())
                } else {
                    None
                }
            })
            .collect();
        if !stale.is_empty() {
            Self::invalidate_reservation_locked(&mut g, "language_changed");
            removed = stale.len();
            g.queue
                .remove_future_dive_items_where(|entry| stale.contains(&entry.entry_id));
        }
        self.refresh_buffer_for_exclusions_locked(&mut g, &snapshot, now, None, playback.as_ref());
        if !matches!(g.state, DiveState::Disabled)
            && g.reservation.is_none()
            && needs_eligible_refill(&g)
            && !recovery_retry_exhausted(&g)
        {
            let delay = effective_refill_cooldown_secs(&g).max(0) as u64;
            self.schedule_recovery_locked(&mut g, delay);
        }
        tracing::info!(
            target: "dive",
            anchor_language = anchor_lang,
            before = g.queue.future_dive_count() + removed,
            removed,
            after = g.queue.future_dive_count(),
            "[LANGUAGE_QUEUE] removed={}",
            removed
        );
    }

    /** Strict-affinity ordering tier: confirmed same-language candidates come
    before unknown/instrumental ones. Confirmed mismatches are already
    filtered out by `apply_language_adjustment`. */
    pub(super) fn strict_language_tier(
        item: &crate::recommendations::ranking::RankedPoolItem,
        g: &DiveInner,
        now: i64,
        anchor_language: Option<&str>,
    ) -> u8 {
        let language = item
            .candidate
            .track
            .provider_track_id("yandex")
            .and_then(language_track_key)
            .and_then(|key| g.language_cache.get(&key))
            .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
            .and_then(|(hint, _)| hint.known_language());
        match (anchor_language, language) {
            (Some(anchor), Some(candidate)) if anchor == candidate => 0,
            (Some(_), Some(_)) => 2,
            _ => 1,
        }
    }

    pub(super) fn apply_language_adjustment(
        ranked: &mut Vec<crate::recommendations::ranking::RankedPoolItem>,
        g: &DiveInner,
        now: i64,
    ) {
        use crate::recommendations::dive::LanguageAffinityPreset;
        let strength = match g.config.language_affinity_preset {
            LanguageAffinityPreset::Flexible => 0.0,
            LanguageAffinityPreset::Balanced => 0.06,
            LanguageAffinityPreset::SourceLanguage => 0.12,
        };
        if strength == 0.0 {
            return;
        }
        let get_hint = |key: &str| {
            g.language_cache
                .get(key)
                .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
                .map(|(hint, _)| hint)
        };
        let get_language = |key: &str| get_hint(key).and_then(|hint| hint.known_language());
        let anchor = g
            .session_anchor
            .as_ref()
            .and_then(|a| a.track_id.as_deref())
            .filter(|id| id.starts_with("ym:"))
            .and_then(language_track_key);
        let anchor_hint = anchor.as_deref().and_then(get_hint);
        let anchor_language = anchor_hint.and_then(|h| h.known_language());

        /* SourceLanguage: apply the centralized eligibility predicate.
        Unknown / Pending / Error anchor blocks all candidates.
        Instrumental anchor is neutral (all eligible).
        Known anchor admits only matching-language or instrumental candidates. */
        let mut rejected_unknown = 0usize;
        let mut rejected_mismatch = 0usize;
        if g.config.language_affinity_preset == LanguageAffinityPreset::SourceLanguage {
            ranked.retain(|item| {
                let hint = item
                    .candidate
                    .track
                    .provider_track_id("yandex")
                    .and_then(language_track_key)
                    .and_then(|key| get_hint(&key));
                let eligible = language_eligible(anchor_hint, hint);
                #[cfg(debug_assertions)]
                tracing::debug!(
                    target: "dive",
                    revision = g.anchor_revision,
                    candidate_ordinal = ?g.trace_ordinals.get(&item.candidate.track.canonical_key),
                    canonical_key = %safe_log_text(&item.candidate.track.canonical_key),
                    anchor_status = ?anchor_hint.map(|h| h.status),
                    anchor_language = ?anchor_hint.and_then(|h| h.language.as_deref()).map(safe_log_text),
                    anchor_confidence = ?anchor_hint.and_then(|h| h.confidence),
                    candidate_status = ?hint.map(|h| h.status),
                    candidate_language = ?hint.and_then(|h| h.language.as_deref()).map(safe_log_text),
                    candidate_confidence = ?hint.and_then(|h| h.confidence),
                    eligible,
                    "[LANGUAGE_GATE] candidate decision"
                );
                if !eligible {
                    match hint {
                        Some(h) if h.status == LanguageStatus::Unknown => rejected_unknown += 1,
                        Some(_) => rejected_mismatch += 1,
                        None => rejected_unknown += 1,
                    }
                }
                eligible
            });
        }

        let (mut same, mut different, mut unknown) = (0, 0, 0);
        for item in ranked {
            let language = item
                .candidate
                .track
                .provider_track_id("yandex")
                .and_then(language_track_key)
                .and_then(|key| get_language(&key));
            match (anchor_language, language) {
                (Some(anchor_language), Some(language)) if language == anchor_language => {
                    same += 1;
                    item.breakdown.final_score += strength;
                }
                (Some(_), Some(_)) => {
                    different += 1;
                    item.breakdown.final_score += -strength;
                }
                _ => unknown += 1,
            }
        }
        tracing::info!(target: "dive", preset = ?g.config.language_affinity_preset,
            anchor_known = anchor_language.is_some(), anchor_language = anchor_language.unwrap_or("unknown"),
            same, different, unknown, rejected_unknown, rejected_mismatch,
            "[LANGUAGE_GATE] rejected_unknown={} rejected_mismatch={}",
            rejected_unknown, rejected_mismatch);
    }

    pub(super) fn bound_language_cache(
        g: &mut DiveInner,
        playback: Option<&crate::queue::PlaybackState>,
        published: &str,
    ) {
        if g.language_cache.len() <= MAX_LANGUAGE_CACHE_ENTRIES {
            return;
        }
        let mut protected = HashSet::from([published.to_string()]);
        if let Some(key) = g
            .seed
            .track
            .as_ref()
            .and_then(|t| language_track_key(&t.provider_track_id))
        {
            protected.insert(key);
        }
        for entry in g
            .queue
            .items
            .iter()
            .skip(g.queue.current_index.map_or(0, |i| i + 1))
        {
            if entry.origin == QueueItemOrigin::Dive {
                protected.extend(
                    entry
                        .track
                        .provider_track_id("yandex")
                        .and_then(language_track_key),
                );
            }
        }
        if let Some(state) = playback {
            for entry in state
                .entries
                .iter()
                .skip(state.current_index.map_or(0, |i| i + 1))
                .filter(|entry| entry.origin == crate::queue::QueueOrigin::Dive)
                .take(5)
            {
                protected.extend(language_track_key(&entry.track.id));
            }
        }
        let mut ordered: Vec<(String, i64)> = g
            .language_cache
            .iter()
            .filter(|(key, _)| !protected.contains(*key))
            .map(|(key, (_, ts))| (key.clone(), *ts))
            .collect();
        ordered.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let to_remove = g.language_cache.len() - MAX_LANGUAGE_CACHE_ENTRIES;
        for (key, _) in ordered.iter().take(to_remove) {
            g.language_cache.remove(key);
            g.language_negative_keys.remove(key);
        }
    }

    pub(super) fn sync_anchor_language_from_cache(g: &mut DiveInner, now: i64) {
        let cached = g
            .seed
            .track
            .as_ref()
            .and_then(|track| language_track_key(&track.provider_track_id))
            .and_then(|key| g.language_cache.get(&key))
            .filter(|(hint, at)| now.saturating_sub(*at) < language_hint_ttl(hint))
            .map(|(hint, _)| match hint.status {
                LanguageStatus::Known => AnchorLanguageState::Known,
                LanguageStatus::Instrumental => AnchorLanguageState::Instrumental,
                LanguageStatus::Unknown => AnchorLanguageState::Unknown,
            });
        if let Some(state) = cached {
            g.anchor_language_state = state;
        } else if matches!(
            g.anchor_language_state,
            AnchorLanguageState::Known | AnchorLanguageState::Instrumental
        ) {
            g.anchor_language_state = AnchorLanguageState::Pending;
        }
    }

    pub(super) fn classify_candidate_language_state(
        &self,
        g: &DiveInner,
        candidate: &crate::recommendations::candidates::PooledCandidate,
        anchor_hint: Option<&LanguageHint>,
        can_enrich: bool,
        now: i64,
    ) -> CandidateLanguageState {
        let Some(anchor) = anchor_hint else {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        };
        if anchor.status == LanguageStatus::Instrumental {
            return CandidateLanguageState::Eligible;
        }
        if anchor.status != LanguageStatus::Known {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        }
        let Some(key) = candidate
            .track
            .provider_track_id("yandex")
            .and_then(language_track_key)
        else {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        };
        let fresh_hint = g
            .language_cache
            .get(&key)
            .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
            .map(|(hint, _)| hint);
        if language_eligible(Some(anchor), fresh_hint) {
            return CandidateLanguageState::Eligible;
        }
        if fresh_hint.is_some_and(|hint| hint.status == LanguageStatus::Known) {
            return CandidateLanguageState::ConfirmedIncompatible;
        }
        if !candidate.playable {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        }
        if g.language_inflight.contains(&key) {
            return CandidateLanguageState::PendingEnrichment;
        }
        if !can_enrich {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        }
        let Some(request) = language_request_from_track(&candidate.track) else {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        };
        let lookup_key = language_lookup_key(&request);
        if self.language_negative_suppresses(g, &key, &lookup_key, now) {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        }
        if g.language_failures.get(&key).is_some_and(|retry| {
            retry.lookup_key == lookup_key && retry.failures > LANGUAGE_MAX_RETRIES
        }) {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        }
        CandidateLanguageState::PendingEnrichment
    }

    pub(super) fn partition_candidate_languages(
        &self,
        g: &DiveInner,
        ranked: &[crate::recommendations::ranking::RankedPoolItem],
        now: i64,
    ) -> LanguagePartition {
        use crate::recommendations::dive::LanguageAffinityPreset;
        if g.config.language_affinity_preset != LanguageAffinityPreset::SourceLanguage {
            return LanguagePartition::default();
        }
        let can_enrich = self
            .provider
            .read()
            .ok()
            .and_then(|p| p.as_ref().map(|p| p.id == "yandex"))
            .unwrap_or(false);
        let anchor_hint = g
            .session_anchor
            .as_ref()
            .and_then(|a| a.track_id.as_deref())
            .filter(|id| id.starts_with("ym:"))
            .and_then(language_track_key)
            .and_then(|key| g.language_cache.get(&key))
            .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
            .map(|(hint, _)| hint);
        let mut partition = LanguagePartition::default();
        for item in ranked {
            match self.classify_candidate_language_state(
                g,
                &item.candidate,
                anchor_hint,
                can_enrich,
                now,
            ) {
                CandidateLanguageState::Eligible => {}
                CandidateLanguageState::PendingEnrichment => partition.pending += 1,
                CandidateLanguageState::ConfirmedIncompatible => partition.confirmed_mismatch += 1,
                CandidateLanguageState::InconclusiveOrUnresolvable => partition.inconclusive += 1,
            }
        }
        partition
    }
}
