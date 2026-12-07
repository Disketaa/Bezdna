use super::*;

impl DiveController {
    pub(super) fn refresh_buffer_locked(
        &self,
        g: &mut DiveInner,
        snap: &crate::recommendations::intelligence::persistence::UserTasteSnapshot,
        now: i64,
    ) {
        self.refresh_buffer_for_exclusions_locked(g, snap, now, None, None);
    }

    pub(super) fn evaluate_remaining_eligibility_locked(
        &self,
        g: &mut DiveInner,
        snap: &crate::recommendations::intelligence::persistence::UserTasteSnapshot,
        now: i64,
        playback: Option<&crate::queue::PlaybackState>,
    ) {
        let mut ranking_ctx = ranking_context_for_seed(&g.seed);
        let mut rankable_pool = g.pool.clone();
        let mut cooldown_count = 0;
        let mut queue_excluded = 0;
        rankable_pool.items.retain(|candidate| {
            *ranking_ctx
                .source_list_sizes
                .entry(format!("{:?}", candidate.primary_origin.source_kind))
                .or_insert(0) += 1;
            let key = &candidate.track.canonical_key;
            if playback
                .and_then(|state| composition_rejection(g, &candidate.track, state, now))
                .is_some()
            {
                queue_excluded += 1;
                return false;
            }
            let (excluded, trace_reason) = candidate_queue_or_cooldown_exclusion(
                candidate,
                g,
                snap.explicit_dislikes.contains(key),
                now,
                None,
            );
            if excluded {
                if matches!(trace_reason, Some(trace::ExclusionReason::Cooldown)) {
                    cooldown_count += 1;
                } else {
                    queue_excluded += 1;
                }
                return false;
            }
            true
        });
        let mut ranked = if rankable_pool.items.is_empty() {
            Vec::new()
        } else {
            self.ranking_engine.rank(&rankable_pool, snap, &ranking_ctx)
        };
        let after_ranking = ranked.len();
        Self::apply_popularity_adjustment(&mut ranked, g, now);
        let lang_partition = self.partition_candidate_languages(g, &ranked, now);
        Self::apply_language_adjustment(&mut ranked, g, now);
        let after_language = ranked.len();
        let mut fat_res = g.fatigue.apply_strict(
            ranked,
            &g.favorites,
            &snap.explicit_dislikes,
            after_language,
            now,
        );
        cooldown_count += fat_res
            .items
            .iter()
            .filter(|item| {
                !matches!(
                    item.fatigue.cooldown_status,
                    crate::recommendations::fatigue::CooldownStatus::Clear
                )
            })
            .count();
        fat_res.items.retain(|item| {
            !matches!(
                item.fatigue.cooldown_status,
                crate::recommendations::fatigue::CooldownStatus::Relaxed { .. }
                    | crate::recommendations::fatigue::CooldownStatus::Active { .. }
            )
        });
        let after_fatigue = fat_res.items.len();
        let mut scratch_discovery = g.discovery.clone();
        let projected = projected_playback(g, playback, true);
        let dres = scratch_discovery.select_with_projected_artists(
            fat_res,
            snap,
            g.config.buffer_size.clamp(3, 5),
            g.config.genre_affinity_preset,
            g.config.discovery_preset,
            Some(projected),
        );
        let context_or_relevance_rejected = dres
            .rejections
            .iter()
            .filter(|r| {
                matches!(
                    r.reason,
                    DiscoveryRejectionReason::ContextGate
                        | DiscoveryRejectionReason::RelevanceFloor
                )
            })
            .count();
        let artist_diversity_rejected = dres
            .rejections
            .iter()
            .filter(|r| {
                matches!(
                    r.reason,
                    DiscoveryRejectionReason::ArtistDiversityConsecutive
                        | DiscoveryRejectionReason::ArtistDiversityShortWindow
                        | DiscoveryRejectionReason::ArtistDiversityLongWindow
                )
            })
            .count();
        g.eligibility = EligibilityDiagnostics {
            raw: g.pool.items.len(),
            requested: 0,
            queue_excluded,
            cooldown_excluded: cooldown_count,
            after_queue_and_cooldown: rankable_pool.items.len(),
            after_ranking,
            after_language,
            after_fatigue,
            discovery_eligible: dres.diagnostics.eligible_count,
            remaining_eligible: dres.diagnostics.eligible_count,
            language_excluded: after_ranking.saturating_sub(after_language),
            language_pending: lang_partition.pending,
            language_confirmed_mismatch: lang_partition.confirmed_mismatch,
            language_inconclusive: lang_partition.inconclusive,
            context_or_relevance_rejected,
            inserted: 0,
            anchor_language_blocked: false,
            artist_diversity_rejected,
            starvation_reason: None,
            sources: g.eligibility.sources.clone(),
        };
    }

    pub(super) fn refresh_buffer_for_exclusions_locked(
        &self,
        g: &mut DiveInner,
        snap: &crate::recommendations::intelligence::persistence::UserTasteSnapshot,
        now: i64,
        excluded_keys: Option<&HashSet<String>>,
        playback: Option<&crate::queue::PlaybackState>,
    ) {
        use crate::recommendations::dive::LanguageAffinityPreset;
        if matches!(g.state, DiveState::Disabled) {
            g.eligibility = EligibilityDiagnostics::default();
            return;
        }
        /* In SourceLanguage mode, do not publish unverified automatic
        recommendations while the anchor language is not definitively
        resolved (Pending, Unknown, or Error). The buffer is populated
        once the anchor resolves to Known or Instrumental
        (rebuild_future_after_anchor_language / revalidate_future_after_candidate_language).
        Current playback and manual queue are never touched. */
        if g.config.language_affinity_preset == LanguageAffinityPreset::SourceLanguage
            && (!g.pool.items.is_empty() || has_strict_yandex_anchor(g))
        {
            Self::sync_anchor_language_from_cache(g, now);
            let anchor_blocked = matches!(
                g.anchor_language_state,
                AnchorLanguageState::Pending
                    | AnchorLanguageState::Unknown
                    | AnchorLanguageState::Error
            );
            if anchor_blocked {
                g.eligibility = EligibilityDiagnostics {
                    raw: g.pool.items.len(),
                    anchor_language_blocked: true,
                    starvation_reason: Some("anchor_language".into()),
                    ..Default::default()
                };
                tracing::info!(
                    target: "dive",
                    state = ?g.anchor_language_state,
                    revision = g.anchor_revision,
                    "[LANGUAGE_GATE] state={:?} revision={} — buffer publication blocked",
                    g.anchor_language_state,
                    g.anchor_revision
                );
                return;
            }
        }
        if g.pool.items.is_empty() {
            g.eligibility = EligibilityDiagnostics::default();
            return;
        }
        if g.queue.current_index.is_none() && !g.queue.items.is_empty() {
            g.queue.current_index = Some(0);
        }
        let scheduled_keys = playback.map(playback_scheduled_exclusions);
        if let Some(ref keys) = scheduled_keys {
            if !keys.is_empty() {
                let after_current = g.queue.current_index.map(|i| i + 1).unwrap_or(0);
                let mut idx = 0usize;
                g.queue.items.retain(|entry| {
                    let keep = idx < after_current
                        || entry.pinned
                        || entry.origin != QueueItemOrigin::Dive
                        || entry.stage != TrackLifecycleStage::Buffered
                        || !track_matches_exclusions(&entry.track, keys);
                    idx += 1;
                    keep
                });
            }
        }
        let needed = if excluded_keys.is_some() {
            1
        } else {
            g.config
                .buffer_size
                .clamp(3, 5)
                .saturating_sub(g.queue.future_dive_count())
                + usize::from(g.queue.items.is_empty())
        };
        if needed == 0 {
            if !g.pool.items.is_empty() && g.eligibility.raw != g.pool.items.len() {
                self.evaluate_remaining_eligibility_locked(g, snap, now, playback);
            }
            return;
        }
        g.eligibility = EligibilityDiagnostics {
            raw: g.pool.items.len(),
            requested: needed,
            ..Default::default()
        };
        for candidate in &g.pool.items {
            for source in candidate_source_names(candidate) {
                g.eligibility.sources.entry(source.into()).or_default().pool += 1;
            }
        }

        /* Rank against the current anchor genres. This is the existing
        `GenreScorer`, fed with the freshly enriched seed context; no second
        genre ranker is introduced here. */
        let mut ranking_ctx = ranking_context_for_seed(&g.seed);
        let pool_size = g.pool.items.len();
        let mut rankable_pool = g.pool.clone();
        let mut cooldown_count = 0;
        let mut queue_excluded = 0;
        rankable_pool.items.retain(|candidate| {
            *ranking_ctx
                .source_list_sizes
                .entry(format!("{:?}", candidate.primary_origin.source_kind))
                .or_insert(0) += 1;
            let key = &candidate.track.canonical_key;
            if scheduled_keys
                .as_ref()
                .is_some_and(|keys| track_matches_exclusions(&candidate.track, keys))
            {
                self.trace_exclusion(g, key, trace::ExclusionReason::Other);
                queue_excluded += 1;
                return false;
            }
            if let Some(reason) =
                playback.and_then(|state| composition_rejection(g, &candidate.track, state, now))
            {
                tracing::info!(target: "dive", reason, "composition candidate rejected");
                queue_excluded += 1;
                return false;
            }
            let (excluded, trace_reason) = candidate_queue_or_cooldown_exclusion(
                candidate,
                g,
                snap.explicit_dislikes.contains(key),
                now,
                excluded_keys,
            );
            if excluded {
                if let Some(reason) = trace_reason {
                    self.trace_exclusion(g, key, reason);
                }
                if matches!(trace_reason, Some(trace::ExclusionReason::Cooldown)) {
                    cooldown_count += 1;
                } else {
                    queue_excluded += 1;
                }
                return false;
            }
            true
        });
        g.eligibility.queue_excluded = queue_excluded;
        g.eligibility.cooldown_excluded = cooldown_count;
        g.eligibility.after_queue_and_cooldown = rankable_pool.items.len();
        for candidate in &rankable_pool.items {
            for source in candidate_source_names(candidate) {
                g.eligibility
                    .sources
                    .entry(source.into())
                    .or_default()
                    .after_queue_and_cooldown += 1;
            }
        }
        let mut ranked = if rankable_pool.items.is_empty() {
            Vec::new()
        } else {
            self.ranking_engine.rank(&rankable_pool, snap, &ranking_ctx)
        };
        g.eligibility.after_ranking = ranked.len();

        // Apply soft ranking factors before fatigue and the discovery context gate.
        Self::apply_popularity_adjustment(&mut ranked, g, now);
        let lang_partition = self.partition_candidate_languages(g, &ranked, now);
        Self::apply_language_adjustment(&mut ranked, g, now);
        g.eligibility.after_language = ranked.len();
        g.eligibility.language_excluded = g
            .eligibility
            .after_ranking
            .saturating_sub(g.eligibility.after_language);
        g.eligibility.language_pending = lang_partition.pending;
        g.eligibility.language_confirmed_mismatch = lang_partition.confirmed_mismatch;
        g.eligibility.language_inconclusive = lang_partition.inconclusive;
        for item in &ranked {
            for source in candidate_source_names(&item.candidate) {
                g.eligibility
                    .sources
                    .entry(source.into())
                    .or_default()
                    .after_language += 1;
            }
        }
        let strict_language =
            g.config.language_affinity_preset == LanguageAffinityPreset::SourceLanguage;
        let anchor_language = if strict_language {
            g.session_anchor
                .as_ref()
                .and_then(|anchor| anchor.track_id.as_deref())
                .filter(|id| id.starts_with("ym:"))
                .and_then(language_track_key)
                .and_then(|key| g.language_cache.get(&key))
                .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
                .and_then(|(hint, _)| hint.known_language().map(str::to_string))
        } else {
            None
        };
        /* Under strict affinity, confirmed same-language candidates are placed
        ahead of unknown/instrumental ones; scores order candidates within a
        tier. Weights themselves are unchanged. */
        ranked.sort_by(|a, b| {
            let language_order = if strict_language {
                Self::strict_language_tier(a, g, now, anchor_language.as_deref()).cmp(
                    &Self::strict_language_tier(b, g, now, anchor_language.as_deref()),
                )
            } else {
                std::cmp::Ordering::Equal
            };
            language_order
                .then_with(|| b.breakdown.final_score.total_cmp(&a.breakdown.final_score))
                .then_with(|| a.candidate.source_rank.cmp(&b.candidate.source_rank))
                .then_with(|| {
                    a.candidate
                        .track
                        .canonical_key
                        .cmp(&b.candidate.track.canonical_key)
                })
        });
        let ranked_keys: Vec<String> = ranked
            .iter()
            .map(|item| item.candidate.track.canonical_key.clone())
            .collect();
        let ranks: HashMap<_, _> = ranked
            .iter()
            .enumerate()
            .map(|(i, item)| {
                (
                    item.candidate.track.canonical_key.clone(),
                    i.min(u32::MAX as usize) as u32,
                )
            })
            .collect();
        let mut logged_rejections = 0usize;
        for item in &ranked {
            let reason = if !item.candidate.playable {
                Some((
                    trace::ExclusionReason::Unavailable,
                    CandidateDecisionReason::Unavailable,
                ))
            } else if snap
                .explicit_dislikes
                .contains(&item.candidate.track.canonical_key)
            {
                Some((
                    trace::ExclusionReason::Filtered,
                    CandidateDecisionReason::UserDislike,
                ))
            } else {
                None
            };
            let decision = reason.map(|(_, reason)| CandidateTraceDecision {
                accepted: false,
                reason,
                fallback_state: None,
            });
            self.trace_candidate(
                g,
                item,
                ranks[&item.candidate.track.canonical_key],
                None,
                None,
                None,
                decision.clone(),
            );
            if let Some((exclusion, reason)) = reason {
                self.trace_exclusion(g, &item.candidate.track.canonical_key, exclusion);
                if logged_rejections < 3 {
                    log_candidate_rejection(item, reason, None);
                    logged_rejections += 1;
                }
            }
        }
        /* Discovery may reject candidates by context, so fatigue must not truncate
        the pool before those alternatives reach the gate. */
        let fatigue_candidate_limit = ranked.len();
        let mut fat_res = g.fatigue.apply_strict(
            ranked,
            &g.favorites,
            &snap.explicit_dislikes,
            fatigue_candidate_limit,
            now,
        );
        let fatigue_keys: HashSet<String> = fat_res
            .items
            .iter()
            .map(|item| item.item.candidate.track.canonical_key.clone())
            .collect();
        for key in ranked_keys
            .iter()
            .filter(|key| !fatigue_keys.contains(*key))
        {
            if !snap.explicit_dislikes.contains(key)
                && g.pool
                    .items
                    .iter()
                    .any(|candidate| candidate.track.canonical_key == *key && candidate.playable)
            {
                self.trace_exclusion(g, key, trace::ExclusionReason::BelowThreshold);
            }
        }
        for item in &fat_res.items {
            let key = &item.item.candidate.track.canonical_key;
            let cooldown = matches!(
                item.fatigue.cooldown_status,
                crate::recommendations::fatigue::CooldownStatus::Relaxed { .. }
                    | crate::recommendations::fatigue::CooldownStatus::Active { .. }
            );
            self.trace_candidate(
                g,
                &item.item,
                ranks[key],
                Some(&item.fatigue),
                None,
                None,
                cooldown.then_some(CandidateTraceDecision {
                    accepted: false,
                    reason: CandidateDecisionReason::Cooldown,
                    fallback_state: Some("cooldown".into()),
                }),
            );
            if cooldown {
                self.trace_exclusion(g, key, trace::ExclusionReason::Cooldown);
            }
        }
        cooldown_count += fat_res
            .items
            .iter()
            .filter(|item| {
                !matches!(
                    item.fatigue.cooldown_status,
                    crate::recommendations::fatigue::CooldownStatus::Clear
                )
            })
            .count();
        g.eligibility.cooldown_excluded = cooldown_count;
        fat_res.items.retain(|item| {
            !matches!(
                item.fatigue.cooldown_status,
                crate::recommendations::fatigue::CooldownStatus::Relaxed { .. }
                    | crate::recommendations::fatigue::CooldownStatus::Active { .. }
            )
        });
        g.eligibility.after_fatigue = fat_res.items.len();
        for item in &fat_res.items {
            for source in candidate_source_names(&item.item.candidate) {
                g.eligibility
                    .sources
                    .entry(source.into())
                    .or_default()
                    .after_fatigue += 1;
            }
        }
        if fat_res.items.is_empty() {
            if g.eligibility.language_pending > 0 {
                g.eligibility.starvation_reason = Some("language_pending".into());
                if matches!(g.state, DiveState::Degraded | DiveState::Exhausted) {
                    g.state = DiveState::Active;
                }
                return;
            }
            if g.eligibility.language_confirmed_mismatch > 0
                || g.eligibility.language_inconclusive > 0
                || g.eligibility.language_excluded > 0
            {
                g.eligibility.starvation_reason = Some("language".into());
            }
            tracing::warn!(
                target: "dive",
                eligibility = ?g.eligibility,
                cooldown_count,
                "[REFILL] No candidates remain after eligibility filters"
            );
            if !matches!(g.state, DiveState::Degraded) {
                g.buffer_starvation_count += 1;
            }
            g.state = DiveState::Degraded;
            return;
        }
        let genre_preset = g.config.genre_affinity_preset;
        let discovery_preset = g.config.discovery_preset;
        /* A reservation refill chooses an item to append to the authoritative
        queue *before* all still-uncommitted buffer entries. Those alternatives
        must not be treated as predecessors of the candidate being reserved. */
        let projected = projected_playback(g, playback, excluded_keys.is_none());
        let dres = g.discovery.select_with_projected_artists(
            fat_res,
            snap,
            needed,
            genre_preset,
            discovery_preset,
            Some(projected),
        );
        for decision in &dres.decisions {
            for source in candidate_source_names(&decision.item.item.candidate) {
                g.eligibility
                    .sources
                    .entry(source.into())
                    .or_default()
                    .discovery_selected += 1;
            }
        }
        for rejection in &dres.rejections {
            for source in candidate_source_names(&rejection.item.item.candidate) {
                g.eligibility
                    .sources
                    .entry(source.into())
                    .or_default()
                    .discovery_rejected += 1;
            }
        }
        for decision in &dres.decisions {
            let key = &decision.item.item.candidate.track.canonical_key;
            self.trace_candidate(
                g,
                &decision.item.item,
                ranks[key],
                Some(&decision.item.fatigue),
                Some(decision),
                Some(decision.category),
                Some(CandidateTraceDecision {
                    accepted: true,
                    reason: CandidateDecisionReason::DiscoverySelected,
                    fallback_state: Some(decision.fallback_state.clone()),
                }),
            );
            log_candidate_accept(decision);
            let track = &decision.item.item.candidate.track;
            let lookup = |id: &str| {
                language_track_key(id)
                    .and_then(|key| g.language_cache.get(&key))
                    .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
                    .and_then(|(hint, _)| hint.known_language())
            };
            let anchor_language = g
                .session_anchor
                .as_ref()
                .and_then(|anchor| anchor.track_id.as_deref())
                .filter(|id| id.starts_with("ym:"))
                .and_then(lookup);
            let candidate_language = track.provider_track_id("yandex").and_then(lookup);
            let comparison = match (anchor_language, candidate_language) {
                (Some(anchor), Some(candidate)) if anchor == candidate => "same",
                (Some(_), Some(_)) => "different",
                _ => "unknown",
            };
            tracing::info!(target: "dive", "[LANGUAGE_SELECTED] {} — {} | anchor: {} | candidate: {} | comparison: {}",
                safe_log_text(track.primary_artist_name()), safe_log_text(&track.title),
                anchor_language.unwrap_or("unknown"), candidate_language.unwrap_or("unknown"), comparison);
        }
        for rejection in &dres.rejections {
            let key = &rejection.item.item.candidate.track.canonical_key;
            let reason = match rejection.reason {
                DiscoveryRejectionReason::ContextGate => CandidateDecisionReason::ContextGate,
                DiscoveryRejectionReason::RelevanceFloor => CandidateDecisionReason::RelevanceFloor,
                DiscoveryRejectionReason::BufferLimit => CandidateDecisionReason::BufferLimit,
                DiscoveryRejectionReason::ArtistDiversityConsecutive => {
                    CandidateDecisionReason::ArtistDiversityConsecutive
                }
                DiscoveryRejectionReason::ArtistDiversityShortWindow => {
                    CandidateDecisionReason::ArtistDiversityShortWindow
                }
                DiscoveryRejectionReason::ArtistDiversityLongWindow => {
                    CandidateDecisionReason::ArtistDiversityLongWindow
                }
            };
            if matches!(
                reason,
                CandidateDecisionReason::ArtistDiversityConsecutive
                    | CandidateDecisionReason::ArtistDiversityShortWindow
                    | CandidateDecisionReason::ArtistDiversityLongWindow
            ) {
                g.eligibility.artist_diversity_rejected += 1;
                tracing::info!(target: "dive", reason = decision_reason_label(reason), "[DIVERSITY_REJECTED]");
            }
            self.trace_candidate(
                g,
                &rejection.item.item,
                ranks[key],
                Some(&rejection.item.fatigue),
                None,
                Some(rejection.category),
                Some(CandidateTraceDecision {
                    accepted: false,
                    reason,
                    fallback_state: rejection.fallback_state.clone(),
                }),
            );
            let exclusion = match rejection.reason {
                DiscoveryRejectionReason::ContextGate
                | DiscoveryRejectionReason::RelevanceFloor => {
                    trace::ExclusionReason::BelowThreshold
                }
                DiscoveryRejectionReason::BufferLimit => trace::ExclusionReason::Other,
                DiscoveryRejectionReason::ArtistDiversityConsecutive
                | DiscoveryRejectionReason::ArtistDiversityShortWindow
                | DiscoveryRejectionReason::ArtistDiversityLongWindow => {
                    trace::ExclusionReason::Other
                }
            };
            self.trace_exclusion(g, key, exclusion);
            if logged_rejections < 3 {
                log_candidate_rejection(
                    &rejection.item.item,
                    reason,
                    Some(rejection.item.fatigue.total_fatigue_penalty),
                );
                logged_rejections += 1;
            }
        }
        if logged_rejections == 3 && !dres.rejections.is_empty() {
            tracing::info!(
                target: "dive",
                "[DIVE] Additional rejected candidates omitted from terminal summary"
            );
        }
        let context_or_relevance_rejected = dres
            .rejections
            .iter()
            .filter(|r| {
                matches!(
                    r.reason,
                    DiscoveryRejectionReason::ContextGate
                        | DiscoveryRejectionReason::RelevanceFloor
                )
            })
            .count();
        let recording_dups = dres
            .rejections
            .iter()
            .filter(|r| {
                matches!(r.reason, DiscoveryRejectionReason::BufferLimit)
                    && r.fallback_state.as_deref() == Some("recording_already_scheduled")
            })
            .count();
        g.eligibility.context_or_relevance_rejected = context_or_relevance_rejected;
        let eligible_count = dres.diagnostics.eligible_count;
        g.eligibility.discovery_eligible = if dres.diagnostics.needs_candidate_replenishment
            && g.eligibility.artist_diversity_rejected > 0
        {
            dres.decisions.len()
        } else {
            eligible_count
        };
        if dres.diagnostics.needs_candidate_replenishment
            && g.eligibility.artist_diversity_rejected > 0
        {
            g.eligibility.starvation_reason = Some("artist_diversity".into());
        } else if dres.diagnostics.needs_candidate_replenishment {
            if g.eligibility.language_excluded > 0 && g.eligibility.after_language == 0 {
                g.eligibility.starvation_reason = Some("language".into());
            } else if g.eligibility.cooldown_excluded > g.eligibility.after_fatigue {
                g.eligibility.starvation_reason = Some("cooldown".into());
            } else if context_or_relevance_rejected > 0 {
                g.eligibility.starvation_reason = Some("context_gate".into());
            }
        }
        let needs_replenishment = dres.diagnostics.needs_candidate_replenishment;
        if !dres.decisions.is_empty() {
            /* The legacy production append callback also reaches this path.
            It must not acquire the transaction guard while holding the authoritative queue lock. */
            Self::invalidate_reservation_locked(g, "buffer_replaced");
        }
        let before_len = g.queue.items.len();
        if excluded_keys.is_some() {
            let cap = g.queue.future_dive_count().saturating_add(1);
            g.queue.fill_dive_buffer_with_limit(dres.decisions, cap);
        } else {
            g.queue
                .fill_dive_buffer(dres.decisions, g.config.buffer_size);
        }
        let chosen_keys: HashSet<String> = g
            .queue
            .items
            .iter()
            .skip(before_len)
            .map(|entry| entry.track.canonical_key.clone())
            .collect();
        g.eligibility.inserted = chosen_keys.len();
        g.eligibility.remaining_eligible = if dres.diagnostics.needs_candidate_replenishment
            && g.eligibility.artist_diversity_rejected > 0
        {
            0
        } else {
            eligible_count
                .saturating_sub(chosen_keys.len())
                .saturating_sub(recording_dups)
        };
        for candidate in &g.pool.items {
            if chosen_keys.contains(&candidate.track.canonical_key) {
                for source in candidate_source_names(candidate) {
                    g.eligibility
                        .sources
                        .entry(source.into())
                        .or_default()
                        .inserted += 1;
                }
            }
        }
        tracing::info!(target: "dive", eligibility = ?g.eligibility, "[ELIGIBILITY]");
        for (index, entry) in g.queue.items.iter().enumerate().skip(before_len) {
            tracing::info!(target: "dive", "[BUFFER_INSERTED] {} — {} | index: {} | anchor_revision: {}",
                safe_log_text(entry.track.primary_artist_name()), safe_log_text(&entry.track.title), index, g.anchor_revision);
            self.trace_queue(
                g,
                trace::QueueOperation::Insert,
                g.trace_ordinals.get(&entry.track.canonical_key).copied(),
                None,
                Some(index),
                index,
                index + 1,
            );
        }
        tracing::info!(
            target: "dive",
            "[DIVE] Pool: {} | Cooldown: {} | Discovery eligible: {} | Buffer: {}/{}",
            pool_size,
            cooldown_count,
            eligible_count,
            g.queue.future_dive_count(),
            g.config.buffer_size
        );
        g.pool
            .items
            .retain(|c| !chosen_keys.contains(&c.track.canonical_key));
        if needs_replenishment || g.queue.future_dive_count() < g.config.buffer_size.clamp(3, 5) {
            tracing::warn!(
                target: "dive",
                "[REFILL] Eligible candidates exhausted"
            );
            if !matches!(g.state, DiveState::Degraded) {
                g.buffer_starvation_count += 1;
            }
            g.state = DiveState::Degraded;
        }
    }

    /// Applies an asynchronous genre lookup to the current Dive context.
    ///
    /// The SQLite cache is already written by [`GenreEnricher`]; this method
    /// only decides whether the result is still relevant. A stale result
    /// (different anchor revision or playback) changes nothing. A fresh result
    /// may update the seed context, pool/queue metadata, and the genre part of
    /// the profile, then re-rank and replace only unpinned future Dive items.
    pub fn apply_enrichment(
        &self,
        ctx: &EnrichmentContext,
        artist: &str,
        title: &str,
        resolved: &ResolvedGenre,
        now: i64,
    ) -> EnrichmentApplyResult {
        let mut result = EnrichmentApplyResult::default();
        let canonical_key = canonical_track_key(artist, title);
        let requested_track_id = ctx.track_id.as_deref();
        /* Prefer the provider id so remixes/versions (whose canonical key has a
        `::version` suffix) are still matched. Fall back to the canonical key
        when the caller did not supply an id. */
        let matches_requested_track =
            |track: &crate::recommendations::models::TrackIdentity| match requested_track_id {
                Some(id) => track
                    .external_refs
                    .iter()
                    .any(|reference| reference.external_id == id),
                None => track.canonical_key == canonical_key,
            };

        /* Match playback's lock order: Intelligence before DiveInner.
        The outer transaction guard prevents context changes from racing a reservation. */
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut intel = self.intelligence.lock().expect("intel lock");
        let playback = self.language_playback_snapshot();
        let mut g = self.inner.lock().expect("wave lock");

        let revision_fresh = ctx
            .revision
            .is_some_and(|revision| revision == g.anchor_revision);
        let playback_fresh = match (&ctx.playback_id, &g.last_playback_id) {
            (Some(requested), Some(current)) => requested == current,
            /* If playback start was never recorded we fall back to the anchor
            revision check rather than rejecting a legitimate result. */
            _ => true,
        };
        if !revision_fresh || !playback_fresh {
            result.stale = true;
            return result;
        }
        if resolved.genres.is_empty() {
            return result;
        }

        let is_seed = ctx.track_id.as_deref().is_some_and(|track_id| {
            g.seed
                .track
                .as_ref()
                .is_some_and(|seed| seed.provider_track_id == track_id)
        });

        if is_seed {
            let old_seed = g.seed.clone();
            let previous = g.seed.genres.clone();
            let newly_discovered: Vec<String> = resolved
                .genres
                .iter()
                .filter(|genre| !previous.contains(genre))
                .cloned()
                .collect();
            let mut changed = false;
            if g.seed.genres != resolved.genres {
                g.seed.genres = resolved.genres.clone();
                changed = true;
            }
            let first_genre = resolved.genres.first().cloned();
            if g.seed.genre != first_genre {
                g.seed.genre = first_genre;
                changed = true;
            }
            if g.seed.genre_source.as_deref() != Some(resolved.source.as_str()) {
                g.seed.genre_source = Some(resolved.source.clone());
                changed = true;
            }
            if g.seed.genre_confidence != resolved.confidence {
                g.seed.genre_confidence = resolved.confidence;
                changed = true;
            }
            if g.seed.genre_source_level.is_some() {
                g.seed.genre_source_level = None;
                changed = true;
            }
            if !newly_discovered.is_empty() {
                // Metadata is evidence, not a listen: only genre timescales move.
                intel.apply_genre_evidence(&newly_discovered, ENRICHMENT_GENRE_WEIGHT, now);
                if let Err(error) = intel.save_to_db(&self.db) {
                    tracing::debug!(%error, "failed to persist enriched genre evidence");
                }
            }
            if changed {
                // A refill captured the old seed; it must not publish after this update.
                Self::invalidate_reservation_locked(&mut g, "generation_cancelled");
                if matches!(g.state, DiveState::Initializing | DiveState::Refilling) {
                    g.lifecycle.cancel_active();
                    g.state = DiveState::Active;
                }
                g.session_anchor = SessionAnchor::from_seed(&g.seed, now, g.anchor_revision);
                log_anchor_changed(&old_seed, &g.seed, "metadata_enrichment", g.anchor_revision);
                log_anchor(&g.seed, g.anchor_revision);
                let _ = DivePersistence::save(
                    &self.db,
                    &DivePersistedState {
                        config: g.config.clone(),
                        state: g.state.clone(),
                        seed: g.seed.clone(),
                    },
                );
            }
            result.seed_updated = changed;
        }

        let mut metadata_changed = false;
        for item in g
            .pool
            .items
            .iter_mut()
            .filter(|item| matches_requested_track(&item.track))
        {
            let before = item.track.clone();
            apply_resolved_metadata(&mut item.track, resolved);
            if item.track != before {
                metadata_changed = true;
            }
            result.pool_updated += 1;
        }
        for entry in g
            .queue
            .items
            .iter_mut()
            .filter(|entry| matches_requested_track(&entry.track))
        {
            let before = entry.track.clone();
            apply_resolved_metadata(&mut entry.track, resolved);
            if entry.track != before {
                metadata_changed = true;
            }
            result.queue_updated += 1;
        }

        /* Language/genre metadata of a reserved candidate may have changed even
        when the anchor seed itself is untouched. */
        if !result.seed_updated && metadata_changed {
            Self::invalidate_reservation_locked(&mut g, "metadata_changed");
        }

        let mut should_notify = false;
        let before_ready = Self::has_ready_dive_buffer(&g);
        if !matches!(g.state, DiveState::Disabled) {
            if result.seed_updated {
                let snap = intel.snapshot();
                /* Replace only unpinned future Dive items. Keep the current track, manual entries,
                and pinned Dive items. */
                let old_ids: HashSet<_> = g
                    .queue
                    .items
                    .iter()
                    .map(|entry| entry.entry_id.clone())
                    .collect();
                g.queue.remove_future_dive_items();
                self.refresh_buffer_for_exclusions_locked(
                    &mut g,
                    &snap,
                    now,
                    None,
                    playback.as_ref(),
                );
                if g.queue.future_dive_count() < g.config.buffer_size.clamp(3, 5) {
                    g.state = DiveState::Degraded;
                }
                result.buffer_replaced = g.queue.items.iter().any(|entry| {
                    entry.origin == QueueItemOrigin::Dive
                        && !entry.pinned
                        && !old_ids.contains(&entry.entry_id)
                });
                should_notify = Self::has_ready_dive_buffer(&g)
                    && (!before_ready || result.buffer_replaced || g.eligibility.inserted > 0);
            } else if result.pool_updated > 0 {
                let snap = intel.snapshot();
                self.refresh_buffer_for_exclusions_locked(
                    &mut g,
                    &snap,
                    now,
                    None,
                    playback.as_ref(),
                );
                should_notify = Self::has_ready_dive_buffer(&g)
                    && (!before_ready || g.eligibility.inserted > 0);
            }
        }
        drop(g);
        drop(intel);
        drop(_transaction);
        if should_notify {
            self.notify_recovered();
        }

        result
    }
}
