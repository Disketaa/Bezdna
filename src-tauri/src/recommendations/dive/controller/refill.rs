use super::*;

pub(super) enum RecoveryOutcome {
    EligibleYield,
    PendingLanguage,
    TerminalInconclusiveLanguage,
    TransientFailure,
    CandidateExhaustion,
}

pub(super) fn recovery_retry_exhausted(g: &DiveInner) -> bool {
    g.consecutive_transient_failures >= MAX_CONSECUTIVE_TRANSIENT_FAILURES
        || (g.consecutive_low_yield_refills >= 3 && g.eligibility.cooldown_excluded == 0)
}

pub(super) fn classify_recovery_outcome(
    g: &DiveInner,
    novel_eligible_count: usize,
    diagnostics: &crate::recommendations::candidates::diagnostics::CandidateEngineDiagnostics,
) -> RecoveryOutcome {
    let buffer_target = g.config.buffer_size.clamp(3, 5);
    let eligible_yield = novel_eligible_count > 0
        && (g.config.language_affinity_preset
            != crate::recommendations::dive::LanguageAffinityPreset::SourceLanguage
            || g.eligibility.inserted > 0
            || g.eligibility.remaining_eligible > 0
            || g.queue.future_dive_count() >= buffer_target);
    if g.eligibility.anchor_language_blocked || g.eligibility.language_pending > 0 {
        return if novel_eligible_count > 0 {
            RecoveryOutcome::EligibleYield
        } else {
            RecoveryOutcome::PendingLanguage
        };
    }
    if eligible_yield {
        return RecoveryOutcome::EligibleYield;
    }
    let has_transient_error = diagnostics
        .contributions
        .iter()
        .filter_map(|c| c.error.as_deref())
        .any(crate::recommendations::dive::refill::is_transient_error);
    if has_transient_error {
        return RecoveryOutcome::TransientFailure;
    }
    if g.eligibility.language_inconclusive > 0 {
        return RecoveryOutcome::TerminalInconclusiveLanguage;
    }
    RecoveryOutcome::CandidateExhaustion
}

pub(super) fn effective_refill_cooldown_secs(g: &DiveInner) -> i64 {
    let base = g.config.min_refill_cooldown_secs.max(0);
    if g.consecutive_low_yield_refills == 0 {
        return base;
    }
    let shift = g.consecutive_low_yield_refills.min(3);
    base.saturating_mul(1_i64 << shift).min(300)
}

pub(super) fn has_strict_yandex_anchor(g: &DiveInner) -> bool {
    g.config.language_affinity_preset
        == crate::recommendations::dive::LanguageAffinityPreset::SourceLanguage
        && g.seed
            .track
            .as_ref()
            .and_then(|track| language_track_key(&track.provider_track_id))
            .is_some()
}

pub(super) fn needs_eligible_refill(g: &DiveInner) -> bool {
    let threshold = effective_refill_threshold(g);
    let buffer_target = g.config.buffer_size.clamp(3, 5);
    let buffer_len = g.queue.future_dive_count();
    let remaining_eligible = remaining_eligible_count(g);
    let pending_language = g.eligibility.language_pending;
    let potential_remaining = remaining_eligible.saturating_add(pending_language);
    if pending_language > 0 {
        let missing_for_buffer = buffer_target.saturating_sub(buffer_len);
        // Pending lookups that still cover the deficit must resolve before expanding retrieval.
        if potential_remaining >= missing_for_buffer
            && (potential_remaining >= threshold || buffer_len < buffer_target)
        {
            return false;
        }
    }
    let buffer_short = g.eligibility.raw > 0 && buffer_len < buffer_target;
    let eligibility_deficit = g.eligibility.raw > 0
        && g.eligibility.requested
            > g.eligibility
                .discovery_eligible
                .saturating_add(pending_language);
    eligibility_deficit
        || buffer_short
        || needs_pool_refill(&g.state, potential_remaining, threshold)
}

pub(super) fn adaptive_retrieval_plan(g: &DiveInner, is_recovery: bool) -> RetrievalAdaptation {
    let artist_diversity_constrained = g.eligibility.artist_diversity_rejected > 0
        || g.eligibility.starvation_reason.as_deref() == Some("artist_diversity");
    // Only resolved language outcomes count as genuine language pressure.
    let resolved_language_excluded = g
        .eligibility
        .language_confirmed_mismatch
        .saturating_add(g.eligibility.language_inconclusive);
    let language_constrained = g.config.language_affinity_preset
        == crate::recommendations::dive::LanguageAffinityPreset::SourceLanguage
        && resolved_language_excluded > 0;
    let cooldown_or_queue_constrained = g.eligibility.cooldown_excluded
        + g.eligibility.queue_excluded
        > g.eligibility.after_queue_and_cooldown;
    let context_constrained =
        g.eligibility.context_or_relevance_rejected > g.eligibility.discovery_eligible;
    let pending_covers_buffer = g.eligibility.language_pending > 0
        && remaining_eligible_count(g).saturating_add(g.eligibility.language_pending)
            >= g.config.buffer_size.clamp(3, 5);
    let low_yield = g.consecutive_low_yield_refills > 0
        || (g.refill_count > 0
            && g.last_refill_yield < g.config.buffer_size
            && !pending_covers_buffer);
    let sparse_large_pool = g.eligibility.raw >= 30
        && remaining_eligible_count(g).saturating_add(g.eligibility.language_pending)
            < g.config.buffer_size.clamp(3, 5);

    let depth_level = if artist_diversity_constrained
        || g.consecutive_low_yield_refills >= 1
        || sparse_large_pool
    {
        2
    } else if is_recovery
        || low_yield
        || language_constrained
        || cooldown_or_queue_constrained
        || context_constrained
    {
        1
    } else {
        0
    };

    RetrievalAdaptation {
        depth_level,
        track_radio_max_seeds: if depth_level >= 1 { 2 } else { 1 },
        artist_radio_max_seeds: if depth_level >= 1 { 3 } else { 2 },
        similar_artists_max_requests: if depth_level >= 2 {
            7
        } else if depth_level == 1 {
            5
        } else {
            4
        },
        catalog_max_pages: 3,
        prefer_diverse_artists: artist_diversity_constrained,
        exhausted_scopes: g.exhausted_scopes.clone(),
    }
}
/** Settings that change which candidates are eligible or how they are ordered.
Refill timing, pool sizing and other operational knobs are deliberately not
part of this comparison. */
pub(super) fn selection_policy_changed(previous: &DiveConfig, next: &DiveConfig) -> bool {
    previous.popularity_preset != next.popularity_preset
        || previous.genre_affinity_preset != next.genre_affinity_preset
        || previous.discovery_preset != next.discovery_preset
        || previous.language_affinity_preset != next.language_affinity_preset
}
pub(super) fn safe_log_text(value: &str) -> String {
    trace::safe_text(value).unwrap_or_else(|| "[redacted]".to_string())
}

pub(super) fn genre_match_label(
    value: Option<crate::recommendations::ranking::GenreMatch>,
) -> String {
    value
        .map(|genre_match| format!("{genre_match:?}"))
        .unwrap_or_else(|| "Unknown".to_string())
}

pub(super) fn track_genres_label(genres: &[String]) -> String {
    if genres.is_empty() {
        "Unknown".to_string()
    } else {
        genres
            .iter()
            .take(3)
            .map(|genre| safe_log_text(genre))
            .collect::<Vec<_>>()
            .join(", ")
    }
}
pub(super) fn decision_reason_label(reason: CandidateDecisionReason) -> &'static str {
    match reason {
        CandidateDecisionReason::DiscoverySelected => "discovery_selected",
        CandidateDecisionReason::Unavailable => "unavailable",
        CandidateDecisionReason::UserDislike => "user_dislike",
        CandidateDecisionReason::Cooldown => "cooldown",
        CandidateDecisionReason::ContextGate => "context_gate",
        CandidateDecisionReason::RelevanceFloor => "relevance_floor",
        CandidateDecisionReason::BufferLimit => "buffer_limit",
        CandidateDecisionReason::ArtistDiversityConsecutive => "artist_diversity:consecutive",
        CandidateDecisionReason::ArtistDiversityShortWindow => "artist_diversity:short_window",
        CandidateDecisionReason::ArtistDiversityLongWindow => "artist_diversity:long_window",
    }
}

/// Definitive language outcome of the Session Anchor lookup.
///
/// Used to decide whether automatic SourceLanguage recommendations may be
/// published. Absence of `language_inflight` is *not* treated as success: a
impl DiveController {
    pub async fn refill_if_needed(
        &self,
        _seed_track: Option<(String, String)>,
        _seed_genre: Option<String>,
        now: i64,
    ) {
        self.refill_with_policy(now, false).await;
    }

    pub(crate) fn append_gate(&self) -> &tokio::sync::Mutex<()> {
        &self.append_gate
    }

    pub(crate) fn maybe_schedule_proactive_refill(&self, now: i64) {
        let Ok(_transaction) = self.transaction_guard.try_lock() else {
            return;
        };
        let Ok(mut g) = self.inner.try_lock() else {
            return;
        };
        self.schedule_proactive_refill_locked(&mut g, now);
    }

    pub(super) fn schedule_proactive_refill_locked(&self, g: &mut DiveInner, now: i64) {
        g.last_event_now = Some(now);
        if matches!(
            g.state,
            DiveState::Disabled | DiveState::Refilling | DiveState::Initializing
        ) {
            return;
        }
        if g.reservation.is_some() {
            return;
        }
        if !needs_eligible_refill(g) {
            return;
        }
        if recovery_retry_exhausted(g) {
            return;
        }
        let cooldown = effective_refill_cooldown_secs(g);
        let delay = if let Some(last) = g.last_refill_attempt_at.max(g.last_refill_at) {
            let elapsed = now.saturating_sub(last);
            if elapsed < cooldown {
                cooldown.saturating_sub(elapsed) as u64
            } else {
                0
            }
        } else {
            0
        };
        self.schedule_recovery_locked(g, delay);
    }

    pub(crate) async fn refill_after_unsuccessful_append(&self, now: i64) {
        self.refill_with_policy(now, true).await;
    }

    pub(super) fn schedule_recovery_locked(&self, g: &mut DiveInner, delay_secs: u64) {
        if g.recovery_task
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        {
            if delay_secs == 0 && g.recovery_task_delayed {
                if let Some(task) = g.recovery_task.take() {
                    task.abort();
                }
                g.recovery_task_delayed = false;
            } else {
                return;
            }
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let controller = self.clone();
        let revision = g.anchor_revision;
        let scheduled_now = g.last_event_now.map(|event_now| {
            let wall = crate::db::now_epoch();
            if wall.abs_diff(event_now) > 60 {
                event_now.saturating_add(delay_secs as i64)
            } else {
                wall
            }
        });
        g.recovery_task_delayed = delay_secs > 0;
        let task = runtime.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(delay_secs)).await;
            let _gate = controller.refill_gate.lock().await;
            let wall_now = crate::db::now_epoch();
            let generation = {
                let _transaction = controller
                    .transaction_guard
                    .lock()
                    .expect("transaction guard");
                let mut g = controller.inner.lock().expect("wave lock");
                g.recovery_task = None;
                g.recovery_task_delayed = false;
                let anchor_still_blocked = has_strict_yandex_anchor(&g)
                    && matches!(g.anchor_language_state, AnchorLanguageState::Pending);
                if g.anchor_revision != revision
                    || matches!(g.state, DiveState::Disabled)
                    || g.reservation.is_some()
                    || anchor_still_blocked
                    || (g.eligibility.language_pending > 0 && !needs_eligible_refill(&g))
                {
                    return;
                }
                let now = match (scheduled_now, g.last_event_now) {
                    (Some(sched), Some(latest)) if wall_now.abs_diff(latest) > 60 => {
                        sched.max(latest)
                    }
                    _ => wall_now,
                };
                if let Some(last) = g.last_refill_attempt_at.max(g.last_refill_at) {
                    let remaining =
                        effective_refill_cooldown_secs(&g).saturating_sub(now.saturating_sub(last));
                    if remaining > 0 {
                        controller.schedule_recovery_locked(&mut g, remaining as u64);
                        return;
                    }
                }
                g.last_refill_attempt_at = Some(now);
                Self::invalidate_reservation_locked(&mut g, "generation_changed");
                let (id, cancel) = g.lifecycle.begin_generation();
                g.trace_generation = Some(GenerationId::new());
                g.trace_ordinals.clear();
                g.state = DiveState::Refilling;
                let before_ready = Self::has_ready_dive_buffer(&g);
                let schedule_on_deficit = !recovery_retry_exhausted(&g);
                (
                    id,
                    cancel,
                    g.config.clone(),
                    g.seed.clone(),
                    now,
                    schedule_on_deficit,
                    before_ready,
                )
            };
            controller
                .refill_pool_internal(
                    generation.3,
                    generation.0,
                    generation.1,
                    generation.2,
                    generation.4,
                    generation.5,
                )
                .await;
            let ready = {
                let g = controller.inner.lock().expect("wave lock");
                g.anchor_revision == revision
                    && Self::has_ready_dive_buffer(&g)
                    && (!generation.6 || g.eligibility.inserted > 0 || g.last_refill_yield > 0)
            };
            if ready {
                controller.notify_recovered();
            }
        });
        g.recovery_task = Some(task.abort_handle());
    }

    pub(super) async fn refill_with_policy(&self, now: i64, force: bool) {
        let before_wait = {
            let g = self.inner.lock().expect("wave lock");
            (
                g.anchor_revision,
                g.lifecycle.current_generation(),
                g.refill_count,
            )
        };
        let _refill = if force {
            match self.refill_gate.try_lock() {
                Ok(guard) => guard,
                Err(_) => {
                    let guard = self.refill_gate.lock().await;
                    let g = self.inner.lock().expect("wave lock");
                    /* Only join an ongoing refill when it completed for the same
                    anchor without being reset by an invalidation. */
                    let same_anchor_completed = g.anchor_revision == before_wait.0
                        && !matches!(g.state, DiveState::Initializing)
                        && (g.refill_count > before_wait.2
                            || (g.anchor_revision == 0
                                && g.lifecycle.current_generation() == before_wait.1));
                    if same_anchor_completed {
                        return;
                    }
                    guard
                }
            }
        } else {
            self.refill_gate.lock().await
        };
        let should_refill = {
            let _transaction = self.transaction_guard.lock().expect("transaction guard");
            let mut g = self.inner.lock().expect("wave lock");
            g.last_event_now = Some(now);
            if matches!(g.state, DiveState::Disabled) {
                return;
            }
            if g.eligibility.language_pending > 0 && !needs_eligible_refill(&g) {
                return;
            }
            if !force && !needs_eligible_refill(&g) {
                return;
            }
            if !force && recovery_retry_exhausted(&g) {
                return;
            }
            let cooldown = if force {
                g.config.min_refill_cooldown_secs.max(0)
            } else {
                effective_refill_cooldown_secs(&g)
            };
            if let Some(last_ts) = g.last_refill_attempt_at.max(g.last_refill_at) {
                if now.saturating_sub(last_ts) < cooldown {
                    let remaining = cooldown.saturating_sub(now.saturating_sub(last_ts));
                    self.schedule_recovery_locked(&mut g, remaining as u64);
                    return;
                }
            }
            let before_ready = Self::has_ready_dive_buffer(&g);
            g.last_refill_attempt_at = Some(now);
            Self::invalidate_reservation_locked(&mut g, "generation_changed");
            let (gen_id, cancel) = g.lifecycle.begin_generation();
            g.trace_generation = Some(GenerationId::new());
            g.trace_ordinals.clear();
            g.state = DiveState::Refilling;
            (
                gen_id,
                cancel,
                g.config.clone(),
                g.seed.clone(),
                g.anchor_revision,
                before_ready,
            )
        };
        self.refill_pool_internal(
            should_refill.3,
            should_refill.0,
            should_refill.1,
            should_refill.2,
            now,
            true,
        )
        .await;
        let ready = {
            let g = self.inner.lock().expect("wave lock");
            g.anchor_revision == should_refill.4
                && Self::has_ready_dive_buffer(&g)
                && (!should_refill.5 || g.eligibility.inserted > 0 || g.last_refill_yield > 0)
        };
        if ready {
            self.notify_recovered();
        }
    }

    pub(super) async fn refill_pool_internal(
        &self,
        seed: DiveSeedContext,
        gen_id: u64,
        cancel: Arc<AtomicBool>,
        cfg: DiveConfig,
        now: i64,
        schedule_on_deficit: bool,
    ) {
        tracing::info!(
            target: "dive",
            "[REFILL] Generation {gen_id} started"
        );
        {
            let g = self.inner.lock().expect("wave lock");
            self.trace_event(
                &g,
                TraceStage::Candidates,
                TraceDetail::Refill {
                    state: trace::RefillState::Started,
                    pool_size: g.pool.items.len().min(u32::MAX as usize) as u32,
                    buffer_size: g.queue.future_dive_count().min(u32::MAX as usize) as u32,
                    candidate_count: 0,
                    failed_sources: Vec::new(),
                    source_contributions: Vec::new(),
                },
            );
        }
        let provider_opt = self.provider.read().ok().and_then(|g| g.clone());
        let Some(provider) = provider_opt else {
            tracing::error!(target: "dive", "[DIVE] No active recommendation provider");
            let mut g = self.inner.lock().expect("wave lock");
            if g.lifecycle.is_current(gen_id) {
                g.state = DiveState::Error("no active music provider".into());
            }
            self.trace_event(
                &g,
                TraceStage::Candidates,
                TraceDetail::Refill {
                    state: trace::RefillState::Failed,
                    pool_size: g.pool.items.len().min(u32::MAX as usize) as u32,
                    buffer_size: g.queue.future_dive_count().min(u32::MAX as usize) as u32,
                    candidate_count: 0,
                    failed_sources: vec!["provider_unavailable".into()],
                    source_contributions: Vec::new(),
                },
            );
            return;
        };

        let snap = self.intelligence.lock().expect("intel lock").snapshot();

        let trace_seed = crate::recommendations::trace::SeedContext {
            kind: if seed.track.is_some() {
                crate::recommendations::trace::SeedKind::Track
            } else if !seed.artist_ids.is_empty() {
                crate::recommendations::trace::SeedKind::Artist
            } else if seed.genre.is_some() {
                crate::recommendations::trace::SeedKind::Genre
            } else {
                crate::recommendations::trace::SeedKind::None
            },
            seed_count: (usize::from(seed.track.is_some())
                + seed.artist_ids.len()
                + usize::from(seed.genre.is_some())
                + seed.genres.len())
            .min(u32::MAX as usize) as u32,
        };
        let seed_detail = TraceDetail::SeedData {
            track_id: seed
                .track
                .as_ref()
                .and_then(|t| trace::safe_text(&t.provider_track_id)),
            track_label: seed.track.as_ref().and_then(|t| trace::safe_text(&t.label)),
            artist_ids: seed
                .artist_ids
                .iter()
                .filter_map(|s| trace::safe_text(s))
                .take(32)
                .collect(),
            genre: seed.genre.as_deref().and_then(trace::safe_text),
            genres: seed
                .genres
                .iter()
                .filter_map(|s| trace::safe_text(s))
                .take(32)
                .collect(),
        };
        let initial_playback = self.language_playback_snapshot();
        let (known_keys, recovery_cursor, russian_radio, adaptation) = {
            let _transaction = self.transaction_guard.lock().expect("transaction guard");
            let mut g = self.inner.lock().expect("wave lock");
            if !g.lifecycle.is_current(gen_id) || matches!(g.state, DiveState::Disabled) {
                return;
            }
            // Start anchor lookup concurrently and skip fetch for confirmed Unknown anchors.
            self.schedule_language_enrichment(
                &mut g,
                &provider,
                now,
                Some(&snap.explicit_dislikes),
                initial_playback.as_ref(),
            );
            let mut keys = g.seen_candidates.clone();
            keys.extend(
                g.pool
                    .items
                    .iter()
                    .map(|item| item.track.canonical_key.clone()),
            );
            keys.extend(
                g.queue
                    .items
                    .iter()
                    .map(|item| item.track.canonical_key.clone()),
            );
            let hint = seed
                .track
                .as_ref()
                .and_then(|track| language_track_key(&track.provider_track_id))
                .and_then(|key| g.language_cache.get(&key))
                .filter(|(hint, ts)| fresh_retrieval_hint(hint, *ts, crate::db::now_epoch()))
                .map(|(hint, _)| hint);
            let russian_radio = g.seed == seed
                && russian_retrieval_enabled(
                    cfg.experimental_russian_rotor,
                    g.anchor_language_state,
                    hint,
                );
            let adaptation = adaptive_retrieval_plan(&g, !keys.is_empty());
            (keys, g.recovery_cursor.clone(), russian_radio, adaptation)
        };
        let enrichment_available = self
            .genre_services()
            .is_some_and(|(_, provider)| provider.has_optional_auth());
        let retrieval_budget = retrieval_budget(
            self.candidate_engine.retrieval_request_budget(),
            enrichment_available,
        );
        let outcome = execute_pool_refill_adaptive(
            &self.candidate_engine,
            provider.clone(),
            &snap,
            seed.clone(),
            format!("wave-gen-{gen_id}"),
            gen_id,
            &cfg,
            now,
            &cancel,
            &known_keys,
            recovery_cursor,
            russian_radio,
            retrieval_budget,
            adaptation,
        )
        .await;

        let Some(mut out) = outcome else {
            let mut g = self.inner.lock().expect("wave lock");
            g.lifecycle.record_stale_discarded();
            return;
        };
        let enrichment_started = std::time::Instant::now();
        let metadata_requests = self
            .enrich_pool_before_selection(
                &mut out.pool,
                &snap,
                &seed,
                &cancel,
                cfg.request_timeout_ms,
                out.diagnostics.total_api_requests,
            )
            .await;
        out.diagnostics.total_api_requests += metadata_requests;
        out.latency_ms = out
            .latency_ms
            .saturating_add(enrichment_started.elapsed().as_millis() as u64);

        /* Fetch artist popularity asynchronously (non-blocking, cached 24h).
        Skip when Balanced — popularity adjustment is a no-op, so no need to load stats. */
        if cfg.popularity_preset != PopularityPreset::Balanced {
            self.fetch_popularity_for_pool(&mut out.pool, &provider, &cancel, now)
                .await;
        }

        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            let mut g = self.inner.lock().expect("wave lock");
            g.lifecycle.record_stale_discarded();
            return;
        }
        let failed_sources: Vec<String> = out
            .diagnostics
            .contributions
            .iter()
            .filter(|contribution| contribution.error.is_some())
            .filter_map(|contribution| {
                let source = trace::safe_text(&contribution.strategy)?;
                let kind = classify_source_error(contribution.error.as_deref()?);
                Some(format!("{source}:{kind}"))
            })
            .take(32)
            .collect();
        let source_contributions: Vec<trace::SourceContributionData> = out
            .diagnostics
            .contributions
            .iter()
            .take(32)
            .filter_map(|contribution| {
                Some(trace::SourceContributionData {
                    strategy: trace::safe_text(&contribution.strategy)?,
                    raw_count: contribution.raw_count.min(u32::MAX as usize) as u32,
                    cache_hit: contribution.cache_hit,
                    api_requests: contribution.api_requests.min(u32::MAX as usize) as u32,
                    latency_ms: contribution.latency_ms.min(u32::MAX as u64) as u32,
                })
            })
            .collect();
        for contribution in &out.diagnostics.contributions {
            tracing::info!(target: "dive", strategy = %safe_log_text(&contribution.strategy),
                raw = contribution.raw_count, seen = contribution.seen_count,
                novel = contribution.novel_count, eligible = contribution.eligible_count,
                novel_eligible = contribution.novel_eligible_count,
                cache_hit = contribution.cache_hit, cache_refresh = contribution.cache_refresh,
                "[RETRIEVAL_SOURCE]");
            if let Some(error) = &contribution.error {
                tracing::warn!(
                    target: "dive",
                    "[DIVE] Candidate source failed: {} ({})",
                    safe_log_text(&contribution.strategy),
                    classify_source_error(error)
                );
            }
        }
        let candidate_count = out.pool.items.len().min(u32::MAX as usize) as u32;

        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let playback = self.language_playback_snapshot();
        let mut g = self.inner.lock().expect("wave lock");
        if !g.lifecycle.is_current(out.generation_id) || matches!(g.state, DiveState::Disabled) {
            g.lifecycle.record_stale_discarded();
            return;
        }
        /* Pool and buffer publication replaces the inputs a reservation was made
        against, including reservations created while this refill was running. */
        Self::invalidate_reservation_locked(&mut g, "generation_changed");

        if let Ok(mut trace) = self.trace.lock() {
            use crate::recommendations::trace::{
                ProfileSummary, TraceDetail, TraceEvent, TraceOutcome, TraceStage,
            };
            trace.record(TraceEvent {
                session_id: g.trace_session_id,
                generation_id: g.trace_generation.expect("active trace generation"),
                anchor_revision: g.anchor_revision,
                playback_id: None,
                stage: TraceStage::Candidates,
                outcome: if out.pool.items.is_empty() {
                    TraceOutcome::Empty
                } else {
                    TraceOutcome::Completed
                },
                input_count: Some(trace_seed.seed_count),
                output_count: Some(out.pool.items.len().min(u32::MAX as usize) as u32),
                duration_ms: Some(out.latency_ms.min(u32::MAX as u64) as u32),
                detail: Some(TraceDetail::Generation {
                    seed: trace_seed,
                    profile: ProfileSummary {
                        track_count: snap.timescales.session.tracks.len().min(u32::MAX as usize)
                            as u32,
                        artist_count: snap.artists.artists.len().min(u32::MAX as usize) as u32,
                        genre_count: snap.timescales.session.genres.len().min(u32::MAX as usize)
                            as u32,
                        listening_events: snap.total_meaningful_events.min(u32::MAX as u64) as u32,
                    },
                }),
            });
            trace.record(TraceEvent {
                session_id: g.trace_session_id,
                generation_id: g.trace_generation.expect("active trace generation"),
                anchor_revision: g.anchor_revision,
                playback_id: None,
                stage: TraceStage::Candidates,
                outcome: TraceOutcome::Completed,
                input_count: Some(trace_seed.seed_count),
                output_count: None,
                duration_ms: None,
                detail: Some(seed_detail),
            });
        }

        g.seen_candidates.extend(known_keys);
        g.recovery_cursor = out.paging.clone();
        g.seen_candidates.extend(
            out.pool
                .items
                .iter()
                .map(|item| item.track.canonical_key.clone()),
        );
        tracing::info!(
            target: "dive",
            novel_count = out.novel_count,
            novel_eligible_count = out.novel_eligible_count,
            returned = out.pool.items.len(),
            "[REFILL] candidate novelty"
        );
        let blocked = snap.explicit_dislikes.clone();
        g.pool = CandidateEngine::refresh_pool_incremental(g.pool.clone(), out.pool, &blocked);
        let keys: Vec<_> = g
            .pool
            .items
            .iter()
            .map(|item| item.track.canonical_key.clone())
            .collect();
        for key in keys {
            if g.trace_ordinals.len() < 10_000 && !g.trace_ordinals.contains_key(&key) {
                let ordinal = g.trace_ordinals.len().min(u32::MAX as usize) as u32;
                g.trace_ordinals.insert(key, ordinal);
            }
        }
        g.last_refill_at = Some(now);
        g.last_refill_yield = out.novel_eligible_count;
        g.refill_count += 1;
        g.total_api_requests += out.diagnostics.total_api_requests;
        g.last_refill_latency_ms = Some(out.latency_ms);
        let total_cache = out.diagnostics.cache_hits + out.diagnostics.cache_misses;
        if total_cache > 0 {
            g.cache_hit_rate = Some(out.diagnostics.cache_hits as f64 / total_cache as f64);
        }

        if g.pool.items.is_empty() {
            g.state = DiveState::Exhausted;
        } else if out.diagnostics.degraded {
            g.state = DiveState::Degraded;
        } else {
            g.state = DiveState::Active;
        }

        self.schedule_language_enrichment(
            &mut g,
            &provider,
            now,
            Some(&snap.explicit_dislikes),
            playback.as_ref(),
        );
        self.refresh_buffer_for_exclusions_locked(&mut g, &snap, now, None, playback.as_ref());
        let recovery_outcome =
            classify_recovery_outcome(&g, out.novel_eligible_count, &out.diagnostics);
        if !g.eligibility.anchor_language_blocked {
            g.exhausted_scopes.extend(out.newly_exhausted_scopes);
        }
        match recovery_outcome {
            RecoveryOutcome::EligibleYield => {
                g.consecutive_low_yield_refills = 0;
                g.consecutive_transient_failures = 0;
            }
            RecoveryOutcome::PendingLanguage => {}
            RecoveryOutcome::TransientFailure => {
                g.consecutive_transient_failures =
                    g.consecutive_transient_failures.saturating_add(1);
            }
            RecoveryOutcome::TerminalInconclusiveLanguage
            | RecoveryOutcome::CandidateExhaustion => {
                g.consecutive_low_yield_refills = g.consecutive_low_yield_refills.saturating_add(1);
                g.consecutive_transient_failures = 0;
            }
        }
        if schedule_on_deficit && needs_eligible_refill(&g) && !recovery_retry_exhausted(&g) {
            let delay = effective_refill_cooldown_secs(&g).max(0) as u64;
            self.schedule_recovery_locked(&mut g, delay);
        }
        self.trace_event(
            &g,
            TraceStage::Candidates,
            TraceDetail::Refill {
                state: trace::RefillState::Completed,
                pool_size: g.pool.items.len().min(u32::MAX as usize) as u32,
                buffer_size: g.queue.future_dive_count().min(u32::MAX as usize) as u32,
                candidate_count,
                failed_sources,
                source_contributions,
            },
        );
        let _ = DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: g.config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        );
    }

    pub(super) async fn enrich_pool_before_selection(
        &self,
        pool: &mut CandidatePool,
        snap: &crate::recommendations::intelligence::persistence::UserTasteSnapshot,
        seed: &DiveSeedContext,
        cancel: &Arc<AtomicBool>,
        timeout_ms: u64,
        requests_used: usize,
    ) -> usize {
        let Some((enricher, provider)) = self.genre_services() else {
            return 0;
        };
        if !provider.has_optional_auth() {
            return 0;
        }
        let mut cached_keys = HashSet::new();
        for item in &mut pool.items {
            let key = item.track.canonical_key.clone();
            if let Some(resolved) = enricher.cached(
                provider.name(),
                item.track.primary_artist_name(),
                &item.track.title,
                item.track.duration_ms,
                None,
            ) {
                apply_resolved_metadata(&mut item.track, &resolved);
                /* Only a cached result that is already specific enough should
                suppress the network lookup. A cached broad/weak result still
                leaves the candidate eligible for refinement. */
                if !needs_enrichment(&item.track) {
                    cached_keys.insert(key);
                }
            }
        }

        let budget = self
            .candidate_engine
            .remaining_request_budget(requests_used)
            .min(MAX_CANDIDATE_GENRE_LOOKUPS);
        if budget == 0 || cancel.load(std::sync::atomic::Ordering::Acquire) {
            return 0;
        }
        let ranked = self
            .ranking_engine
            .rank(pool, snap, &ranking_context_for_seed(seed));
        let candidates: Vec<_> = ranked
            .into_iter()
            .filter(|item| needs_enrichment(&item.candidate.track))
            .filter(|item| {
                !cached_keys.contains(&item.candidate.track.canonical_key)
                    && item.candidate.playable
            })
            .take(budget)
            .map(|item| item.candidate)
            .collect();
        let request_count = candidates.len();
        let timeout = std::time::Duration::from_millis(timeout_ms.max(100));

        for batch in candidates.chunks(CANDIDATE_GENRE_LOOKUP_CONCURRENCY) {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            let mut tasks = tokio::task::JoinSet::new();
            for candidate in batch {
                let enricher = enricher.clone();
                let provider = Arc::clone(&provider);
                let cancel = Arc::clone(cancel);
                let track = candidate.track.clone();
                let key = track.canonical_key.clone();
                tasks.spawn(async move {
                    let result = tokio::time::timeout(
                        timeout,
                        enricher.resolve(
                            provider.as_ref(),
                            track.primary_artist_name(),
                            &track.title,
                            track.duration_ms,
                            track.genre_source.as_deref(),
                            &track.genres,
                            &track.tags,
                            None,
                            &cancel,
                        ),
                    )
                    .await;
                    (key, result)
                });
            }
            while let Some(joined) = tasks.join_next().await {
                match joined {
                    Ok((key, Ok(resolved))) if !resolved.genres.is_empty() => {
                        if let Some(candidate) = pool
                            .items
                            .iter_mut()
                            .find(|candidate| candidate.track.canonical_key == key)
                        {
                            apply_resolved_metadata(&mut candidate.track, &resolved);
                        }
                    }
                    Ok((_, Err(error))) => {
                        tracing::debug!(%error, "candidate genre enrichment timed out");
                    }
                    Ok(_) => {}
                    Err(error) if error.is_cancelled() => {}
                    Err(error) => {
                        tracing::warn!(%error, "candidate genre enrichment task failed");
                    }
                }
            }
        }
        request_count
    }
}
