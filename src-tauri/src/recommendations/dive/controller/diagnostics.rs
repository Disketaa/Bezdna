use super::*;

impl DiveController {
    pub fn export_trace_json(&self) -> Result<String, serde_json::Error> {
        self.trace.lock().expect("wave trace lock").export_json()
    }

    pub fn enable_detailed_trace(&self, path: std::path::PathBuf) -> std::io::Result<()> {
        self.trace
            .lock()
            .map_err(|_| std::io::Error::other("wave trace lock poisoned"))?
            .enable_jsonl(path)
    }

    pub fn export_detailed_trace_jsonl(&self) -> std::io::Result<String> {
        let exporter = self
            .trace
            .lock()
            .map_err(|_| std::io::Error::other("wave trace lock poisoned"))?
            .jsonl_exporter()?;
        exporter.export()
    }

    pub(super) fn trace_event(&self, g: &DiveInner, stage: TraceStage, detail: TraceDetail) {
        if let (Some(generation_id), Ok(mut trace)) = (g.trace_generation, self.trace.lock()) {
            let outcome = if matches!(
                &detail,
                TraceDetail::Refill {
                    state: trace::RefillState::Failed,
                    ..
                }
            ) {
                TraceOutcome::Failed
            } else {
                TraceOutcome::Completed
            };
            trace.record(TraceEvent {
                session_id: g.trace_session_id,
                generation_id,
                anchor_revision: g.anchor_revision,
                playback_id: None,
                stage,
                outcome,
                input_count: None,
                output_count: None,
                duration_ms: None,
                detail: Some(detail),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn trace_candidate(
        &self,
        g: &DiveInner,
        item: &crate::recommendations::ranking::RankedPoolItem,
        rank: u32,
        fatigue: Option<&crate::recommendations::fatigue::FatigueBreakdown>,
        discovery: Option<&crate::recommendations::discovery::DiscoveryDecision>,
        discovery_category: Option<FamiliarityCategory>,
        decision: Option<CandidateTraceDecision>,
    ) {
        let c = &item.candidate;
        let Some(&candidate_ordinal) = g.trace_ordinals.get(&c.track.canonical_key) else {
            return;
        };
        let b = &item.breakdown;
        let stage = if discovery.is_some() {
            TraceStage::Discovery
        } else if fatigue.is_some() {
            TraceStage::Fatigue
        } else {
            TraceStage::Ranking
        };
        self.trace_event(
            g,
            stage,
            TraceDetail::CandidateData(Box::new(trace::CandidateTraceData {
                candidate_ordinal,
                anchor_track: g
                    .seed
                    .track
                    .as_ref()
                    .and_then(|track| trace::safe_text(&track.label)),
                anchor_artists: g
                    .seed
                    .artist_name
                    .iter()
                    .chain(g.seed.artist_ids.iter())
                    .filter_map(|artist| trace::safe_text(artist))
                    .take(32)
                    .collect(),
                anchor_genres: if g.seed.genres.is_empty() {
                    g.seed
                        .genre
                        .iter()
                        .filter_map(|genre| trace::safe_text(genre))
                        .collect()
                } else {
                    g.seed
                        .genres
                        .iter()
                        .filter_map(|genre| trace::safe_text(genre))
                        .take(32)
                        .collect()
                },
                track_id: trace::safe_text(&c.track.id.0),
                title: trace::safe_text(&c.track.title),
                artists: c
                    .track
                    .artists
                    .iter()
                    .filter_map(|a| trace::safe_text(&a.name))
                    .take(32)
                    .collect(),
                artist_ids: c
                    .track
                    .artists
                    .iter()
                    .flat_map(|artist| artist.external_refs.iter())
                    .filter_map(|reference| trace::safe_text(&reference.external_id))
                    .take(32)
                    .collect(),
                genres: c
                    .track
                    .genres
                    .iter()
                    .filter_map(|s| trace::safe_text(s))
                    .take(32)
                    .collect(),
                tags: c
                    .track
                    .tags
                    .iter()
                    .filter_map(|s| trace::safe_text(s))
                    .take(32)
                    .collect(),
                genre_source: c.track.genre_source.as_deref().and_then(trace::safe_text),
                genre_source_level: c.track.genre_source_level,
                genre_confidence: c.track.genre_confidence,
                duration_ms: c.track.duration_ms,
                release_year: c.track.release_year,
                version: c.track.version_kind,
                provider: trace::safe_text(&c.primary_origin.provider),
                raw_score: c.primary_origin.raw_score,
                additional_sources: c
                    .all_origins
                    .iter()
                    .map(|origin| origin.source_kind)
                    .take(32)
                    .collect(),
                origins: c
                    .all_origins
                    .iter()
                    .take(32)
                    .map(|origin| trace::CandidateOriginData {
                        provider: trace::safe_text(&origin.provider),
                        source: origin.source_kind,
                        station_id: origin.station_id.as_deref().and_then(trace::safe_text),
                        seed_ref: origin.seed_ref.as_deref().and_then(trace::safe_text),
                        raw_score: origin.raw_score,
                        requested_language_constraint: origin.requested_language_constraint.clone(),
                    })
                    .collect(),
                seed_label: c.seed_label.as_deref().and_then(trace::safe_text),
                fetched_at: c.fetched_at,
                cache_hit: c.cache_hit,
                source: c.primary_origin.source_kind,
                source_rank: c.source_rank.min(u32::MAX as usize) as u32,
                playable: c.playable,
                context_compatibility: b.context_compatibility.score,
                genre_match: b.context_compatibility.genre_match,
                original_relevance: Some(
                    fatigue
                        .map(|f| f.original_relevance_score)
                        .unwrap_or(b.final_score),
                ),
                discovery_category: discovery.map(|item| item.category).or(discovery_category),
                decision,
                ranking: Some(trace::RankingData {
                    rank,
                    final_score: b.final_score,
                    session: b.session_score,
                    short_term: b.short_term_score,
                    long_term: b.long_term_score,
                    genre: b.genre_score,
                    provider: b.provider_score,
                    confidence: b.confidence,
                    weights: b.effective_weights.clone(),
                }),
                fatigue: fatigue.map(|f| trace::FatigueData {
                    adjusted_score: f.adjusted_score,
                    track: f.track_fatigue,
                    artist: f.artist_fatigue,
                    recording: f.recording_fatigue,
                    exposure: f.recent_exposure_fatigue,
                    penalty: f.total_fatigue_penalty,
                    cooldown: match &f.cooldown_status {
                        crate::recommendations::fatigue::CooldownStatus::Clear => {
                            trace::CooldownData::Clear
                        }
                        crate::recommendations::fatigue::CooldownStatus::Active { .. } => {
                            trace::CooldownData::Active
                        }
                        crate::recommendations::fatigue::CooldownStatus::Relaxed { .. } => {
                            trace::CooldownData::Relaxed
                        }
                    },
                    recovery_secs: f.recovery_secs,
                    track_exposures: None,
                    artist_exposures: None,
                }),
                discovery: discovery.map(|d| trace::DiscoveryData {
                    category: d.category,
                    reason: d.reason,
                    confidence: d.confidence,
                    novelty: d.novelty,
                    exploration_mode: d.exploration_mode,
                }),
            })),
        );
    }

    pub(super) fn trace_exclusion(&self, g: &DiveInner, key: &str, reason: trace::ExclusionReason) {
        if let Some(&candidate_ordinal) = g.trace_ordinals.get(key) {
            self.trace_event(
                g,
                TraceStage::Selection,
                TraceDetail::Exclusion {
                    candidate_ordinal,
                    reason,
                },
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn trace_queue(
        &self,
        g: &DiveInner,
        operation: trace::QueueOperation,
        candidate_ordinal: Option<u32>,
        from: Option<usize>,
        to: Option<usize>,
        before: usize,
        after: usize,
    ) {
        let count = |n: usize| n.min(u32::MAX as usize) as u32;
        self.trace_event(
            g,
            TraceStage::Selection,
            TraceDetail::QueueMutation {
                operation,
                candidate_ordinal,
                from_position: from.map(count),
                to_position: to.map(count),
                queue_len_before: count(before),
                queue_len_after: count(after),
            },
        );
    }

    pub fn trace_playback_queue_change(
        &self,
        before: &crate::queue::PlaybackState,
        after: &crate::queue::PlaybackState,
    ) {
        // Queue RPCs must return the durable revision even while Dive is publishing.
        let Ok(g) = self.inner.try_lock() else { return };
        let (Some(generation_id), Ok(mut trace)) = (g.trace_generation, self.trace.try_lock())
        else {
            return;
        };
        let ordinal = |entry: &crate::queue::PlaybackEntry| {
            let provider = crate::recommendations::models::provider_for_track_id(&entry.track.id);
            let identity = crate::recommendations::models::TrackIdentity::from_source_track(
                &entry.track,
                provider,
            );
            g.trace_ordinals.get(&identity.canonical_key).copied()
        };
        let mut record = |operation, candidate_ordinal, from_position, to_position| {
            trace.record(TraceEvent {
                session_id: g.trace_session_id,
                generation_id,
                anchor_revision: g.anchor_revision,
                playback_id: None,
                stage: TraceStage::Selection,
                outcome: TraceOutcome::Completed,
                input_count: None,
                output_count: None,
                duration_ms: None,
                detail: Some(TraceDetail::QueueMutation {
                    operation,
                    candidate_ordinal,
                    from_position,
                    to_position,
                    queue_len_before: before.entries.len().min(u32::MAX as usize) as u32,
                    queue_len_after: after.entries.len().min(u32::MAX as usize) as u32,
                }),
            });
        };
        for (index, entry) in before.entries.iter().enumerate().take(128) {
            if !after.entries.iter().any(|next| next.id == entry.id) {
                record(
                    trace::QueueOperation::Remove,
                    ordinal(entry),
                    Some(index as u32),
                    None,
                );
            }
        }
        for (index, entry) in after.entries.iter().enumerate().take(128) {
            match before.entries.iter().position(|old| old.id == entry.id) {
                None => record(
                    trace::QueueOperation::Insert,
                    ordinal(entry),
                    None,
                    Some(index as u32),
                ),
                Some(old) if old != index => record(
                    trace::QueueOperation::Move,
                    ordinal(entry),
                    Some(old.min(u32::MAX as usize) as u32),
                    Some(index as u32),
                ),
                _ => {}
            }
        }
    }
}
