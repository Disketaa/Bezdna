use super::*;

impl DiveController {
    pub(super) async fn fetch_popularity_for_pool(
        &self,
        pool: &mut CandidatePool,
        provider: &Arc<RegisteredProvider>,
        cancel: &Arc<AtomicBool>,
        now: i64,
    ) {
        let ttl_secs = 24 * 60 * 60;
        let cutoff = now - ttl_secs;

        // Collect unique artist IDs that need popularity lookup.
        let mut artist_ids: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for item in &pool.items {
            for artist in &item.track.artists {
                let aid = &artist.id.0;
                if seen.insert(aid.clone()) {
                    // Skip if already cached and fresh.
                    if let Some((_, cached_at)) = self
                        .inner
                        .lock()
                        .expect("wave lock")
                        .popularity_cache
                        .get(aid)
                    {
                        if *cached_at >= cutoff {
                            continue;
                        }
                    }
                    artist_ids.push(aid.clone());
                }
            }
        }

        if artist_ids.is_empty() {
            return;
        }

        // Fetch popularity concurrently, respecting cancellation.
        let provider_catalog = provider.catalog.clone();
        let cancel = Arc::clone(cancel);
        let mut tasks = tokio::task::JoinSet::new();
        for aid in artist_ids {
            let catalog = provider_catalog.clone();
            let cancel = cancel.clone();
            tasks.spawn(async move {
                if cancel.load(std::sync::atomic::Ordering::Acquire) {
                    return (aid, None);
                }
                let result = catalog.artist_monthly_listeners(&aid).await;
                match result {
                    Ok(listeners) => (aid, listeners),
                    Err(_) => (aid, None),
                }
            });
        }

        let mut results: HashMap<String, Option<u64>> = HashMap::new();
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((aid, listeners)) => {
                    results.insert(aid, listeners);
                }
                Err(error) if error.is_cancelled() => {}
                Err(error) => {
                    tracing::warn!(%error, "popularity lookup task failed");
                }
            }
        }

        let mut g = self.inner.lock().expect("wave lock");
        for (aid, listeners) in results {
            g.popularity_cache
                .insert(aid, (listeners.unwrap_or(0), now));
        }
    }

    /// Applies popularity as a soft ranking factor to already-ranked items.
    /// Unknown popularity is neutral. Balanced preset makes no adjustment.
    ///
    /// Uses a stable logarithmic scale with fixed boundaries (not dynamic
    /// min-max from the current pool) so the adjustment is deterministic
    /// regardless of which candidates happen to be in the pool.
    pub(super) fn apply_popularity_adjustment(
        ranked: &mut [crate::recommendations::ranking::RankedPoolItem],
        g: &DiveInner,
        now: i64,
    ) {
        let preset = g.config.popularity_preset;
        if preset == PopularityPreset::Balanced {
            return;
        }

        // Stable logarithmic boundaries: 1k to 10M monthly listeners.
        const MIN_LOG: f64 = 3.0;
        const MAX_LOG: f64 = 7.0;
        const LOG_RANGE: f64 = MAX_LOG - MIN_LOG;

        // Soft symmetric shift: strength 0.05 on a 0-1 score scale.
        const STRENGTH: f64 = 0.05;

        let ttl_secs = 24 * 60 * 60;
        let cutoff = now - ttl_secs;

        for item in ranked.iter_mut() {
            let mut popularity_score: Option<f64> = None;
            if let Some(artist) = item.candidate.track.artists.first() {
                let aid = &artist.id.0;
                if let Some((listeners, cached_at)) = g.popularity_cache.get(aid) {
                    if *cached_at >= cutoff && *listeners > 0 {
                        let log_val = (*listeners as f64).log10();
                        let normalized = ((log_val - MIN_LOG) / LOG_RANGE).clamp(0.0, 1.0);
                        // -1.0 is niche, 0.0 is mid, and 1.0 is popular.
                        let signal = normalized * 2.0 - 1.0;
                        popularity_score = Some(signal);
                    }
                }
            }

            let Some(signal) = popularity_score else {
                // Unknown popularity is neutral.
                continue;
            };

            let adjustment = match preset {
                PopularityPreset::Popular => signal * STRENGTH,
                PopularityPreset::Niche => -signal * STRENGTH,
                PopularityPreset::Balanced => 0.0,
            };

            item.breakdown.final_score += adjustment;
        }
    }

    pub(super) fn popularity_distribution_of_items(
        items: &[crate::recommendations::candidates::pool::PooledCandidate],
        g: &DiveInner,
        now: i64,
    ) -> (usize, usize, usize, usize) {
        let ttl_secs = 24 * 60 * 60;
        let cutoff = now - ttl_secs;
        let mut unknown = 0usize;
        let mut niche = 0usize;
        let mut mid = 0usize;
        let mut popular = 0usize;
        for item in items {
            let mut found = false;
            if let Some(artist) = item.track.artists.first() {
                let aid = &artist.id.0;
                if let Some((listeners, cached_at)) = g.popularity_cache.get(aid) {
                    if *cached_at >= cutoff && *listeners > 0 {
                        found = true;
                        if *listeners < 50_000 {
                            niche += 1;
                        } else if *listeners <= 500_000 {
                            mid += 1;
                        } else {
                            popular += 1;
                        }
                    }
                }
            }
            if !found {
                unknown += 1;
            }
        }
        (unknown, niche, mid, popular)
    }

    pub(super) fn popularity_distribution_of_ranked(
        ranked: &[crate::recommendations::ranking::RankedPoolItem],
        g: &DiveInner,
        now: i64,
    ) -> (usize, usize, usize, usize) {
        let ttl_secs = 24 * 60 * 60;
        let cutoff = now - ttl_secs;
        let mut unknown = 0usize;
        let mut niche = 0usize;
        let mut mid = 0usize;
        let mut popular = 0usize;
        for item in ranked {
            let mut found = false;
            if let Some(artist) = item.candidate.track.artists.first() {
                let aid = &artist.id.0;
                if let Some((listeners, cached_at)) = g.popularity_cache.get(aid) {
                    if *cached_at >= cutoff && *listeners > 0 {
                        found = true;
                        if *listeners < 50_000 {
                            niche += 1;
                        } else if *listeners <= 500_000 {
                            mid += 1;
                        } else {
                            popular += 1;
                        }
                    }
                }
            }
            if !found {
                unknown += 1;
            }
        }
        (unknown, niche, mid, popular)
    }

    #[allow(dead_code)]
    pub(crate) fn diagnose_popularity_pipeline(
        &self,
        g: &mut DiveInner,
        snap: &crate::recommendations::intelligence::persistence::UserTasteSnapshot,
        now: i64,
    ) -> Vec<PopularityStageDiagnostic> {
        let mut stages = Vec::new();

        let (u, n, m, p) = Self::popularity_distribution_of_items(&g.pool.items, g, now);
        stages.push(PopularityStageDiagnostic {
            stage: "Candidate Pool".to_string(),
            total: g.pool.items.len(),
            unknown: u,
            niche: n,
            mid: m,
            popular: p,
        });

        // Stage 2: After filtering (Context Gate pre-filter)
        let mut rankable_pool = g.pool.clone();
        rankable_pool.items.retain(|candidate| {
            let key = &candidate.track.canonical_key;
            !track_matches_exclusions(&candidate.track, &HashSet::new())
                && !g.queue.contains_track(&candidate.track)
                && !g.queue.contains_scheduled_recording(&candidate.track)
                && matches!(
                    g.fatigue
                        .cooldown_status(&candidate.track, g.favorites.contains(key), now),
                    crate::recommendations::fatigue::CooldownStatus::Clear
                )
        });
        let (u, n, m, p) = Self::popularity_distribution_of_items(&rankable_pool.items, g, now);
        stages.push(PopularityStageDiagnostic {
            stage: "After Filtering".to_string(),
            total: rankable_pool.items.len(),
            unknown: u,
            niche: n,
            mid: m,
            popular: p,
        });

        let ranking_ctx = ranking_context_for_seed(&g.seed);
        let mut ranked = if rankable_pool.items.is_empty() {
            Vec::new()
        } else {
            self.ranking_engine.rank(&rankable_pool, snap, &ranking_ctx)
        };
        let (u, n, m, p) = Self::popularity_distribution_of_ranked(&ranked, g, now);
        stages.push(PopularityStageDiagnostic {
            stage: "After Ranking".to_string(),
            total: ranked.len(),
            unknown: u,
            niche: n,
            mid: m,
            popular: p,
        });

        Self::apply_popularity_adjustment(&mut ranked, g, now);
        Self::apply_language_adjustment(&mut ranked, g, now);
        ranked.sort_by(|a, b| {
            b.breakdown
                .final_score
                .total_cmp(&a.breakdown.final_score)
                .then_with(|| a.candidate.source_rank.cmp(&b.candidate.source_rank))
                .then_with(|| {
                    a.candidate
                        .track
                        .canonical_key
                        .cmp(&b.candidate.track.canonical_key)
                })
        });
        let (u, n, m, p) = Self::popularity_distribution_of_ranked(&ranked, g, now);
        stages.push(PopularityStageDiagnostic {
            stage: "After Popularity".to_string(),
            total: ranked.len(),
            unknown: u,
            niche: n,
            mid: m,
            popular: p,
        });

        // Stage 5: After Fatigue
        let fatigue_candidate_limit = ranked.len();
        let mut fat_res = g.fatigue.apply_strict(
            ranked,
            &g.favorites,
            &snap.explicit_dislikes,
            fatigue_candidate_limit,
            now,
        );
        fat_res.items.retain(|item| {
            !matches!(
                item.fatigue.cooldown_status,
                crate::recommendations::fatigue::CooldownStatus::Relaxed { .. }
                    | crate::recommendations::fatigue::CooldownStatus::Active { .. }
            )
        });
        let ranked_from_fatigue: Vec<crate::recommendations::ranking::RankedPoolItem> =
            fat_res.items.iter().map(|item| item.item.clone()).collect();
        let (u, n, m, p) = Self::popularity_distribution_of_ranked(&ranked_from_fatigue, g, now);
        stages.push(PopularityStageDiagnostic {
            stage: "After Fatigue".to_string(),
            total: ranked_from_fatigue.len(),
            unknown: u,
            niche: n,
            mid: m,
            popular: p,
        });

        // Stage 6: After Discovery
        let needed = g
            .config
            .buffer_size
            .clamp(3, 5)
            .saturating_sub(g.queue.future_dive_count())
            + usize::from(g.queue.items.is_empty());
        let fat_res_for_discovery = crate::recommendations::fatigue::FatigueResult {
            items: ranked_from_fatigue
                .into_iter()
                .map(|item| {
                    let score = item.breakdown.final_score;
                    crate::recommendations::fatigue::FatigueAdjustedItem {
                        item,
                        fatigue: crate::recommendations::fatigue::FatigueBreakdown {
                            original_relevance_score: score,
                            adjusted_score: score,
                            track_fatigue: 0.0,
                            artist_fatigue: 0.0,
                            recording_fatigue: 0.0,
                            recent_exposure_fatigue: 0.0,
                            total_fatigue_penalty: 0.0,
                            cooldown_status: crate::recommendations::fatigue::CooldownStatus::Clear,
                            recovery_secs: 0,
                            penalty_reasons: Vec::new(),
                        },
                    }
                })
                .collect(),
            diagnostics: Default::default(),
        };
        let dres = g.discovery.select(fat_res_for_discovery, snap, needed);
        let decision_items: Vec<crate::recommendations::ranking::RankedPoolItem> =
            dres.decisions.iter().map(|d| d.item.item.clone()).collect();
        let (u, n, m, p) = Self::popularity_distribution_of_ranked(&decision_items, g, now);
        stages.push(PopularityStageDiagnostic {
            stage: "After Discovery".to_string(),
            total: decision_items.len(),
            unknown: u,
            niche: n,
            mid: m,
            popular: p,
        });

        stages
    }
}
