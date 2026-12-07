/*! Infinite Dive Controller: coordinates Listening Intelligence, Candidate Engine,
Ranking Engine, Fatigue Engine, Discovery Engine, and UnifiedQueue. */

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::db::Database;
use crate::recommendations::candidates::expansion::ArtistExpansionConfig;
use crate::recommendations::candidates::pool::CandidatePool;
use crate::recommendations::candidates::strategies::RetrievalAdaptation;
use crate::recommendations::candidates::{CandidateEngine, PooledCandidate, SchedulerConfig};
use crate::recommendations::discovery::diagnostics::DiscoveryRejectionReason;
use crate::recommendations::discovery::{DiscoveryConfig, DiscoveryEngine, FamiliarityCategory};
use crate::recommendations::dive::buffer::{QueueEntry, QueueItemOrigin, UnifiedQueue};
use crate::recommendations::dive::config::{DiveConfig, PopularityPreset};
use crate::recommendations::dive::diagnostics::{DiveDiagnostics, EligibilityDiagnostics};
use crate::recommendations::dive::feedback::process_dive_feedback;
use crate::recommendations::dive::lifecycle::DiveLifecycle;
use crate::recommendations::dive::persistence::{DivePersistedState, DivePersistence};
use crate::recommendations::dive::refill::execute_pool_refill_adaptive;
use crate::recommendations::dive::state::{
    DiveSeedContext, DiveState, RepeatMode, SessionAnchor, TrackLifecycleStage,
};
use crate::recommendations::enrich::{
    has_microgenre, needs_enrichment, GenreEnricher, ResolvedGenre,
};
use crate::recommendations::fatigue::config::FatigueConfig;
use crate::recommendations::fatigue::{ExposureKind, FatigueEngine};
use crate::recommendations::intelligence::genre::classify_genre;
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::language::{
    LanguageHint, LanguageLookup, LanguageRequest, LanguageStatus, LookupFailure, LookupOutcome,
    LrclibClient, UnresolvedReason, LANGUAGE_CACHE_TTL_SECS,
};
use crate::recommendations::listening::{EventAcceptResult, RichListeningEvent};
use crate::recommendations::providers::RegisteredProvider;
use crate::recommendations::ranking::features::genre_source_confidence;
use crate::recommendations::ranking::{BezdnaRankingEngine, RankingContext, RankingV2Config};
use crate::recommendations::trace::{
    self, CandidateDecisionReason, CandidateTraceDecision, GenerationId, SessionId, TraceDetail,
    TraceEvent, TraceOutcome, TraceStage,
};
use crate::recommendations::types::{canonical_track_key, RecommendationProvider};

mod diagnostics;
mod language;
mod playback_sync;
mod popularity;
mod refill;
mod reservation;
mod selection;

use language::*;
pub use language::{EnrichmentApplyResult, EnrichmentContext};
use playback_sync::*;
use refill::*;
use reservation::ReservationPhase;
pub(crate) use reservation::{DiveCommitError, DiveReservation, ReservationError};

pub(crate) struct DiveInner {
    pub(crate) config: DiveConfig,
    pub(crate) state: DiveState,
    pub(crate) lifecycle: DiveLifecycle,
    pub(crate) queue: UnifiedQueue,
    pub(crate) pool: CandidatePool,
    pub(crate) seed: DiveSeedContext,
    pub(crate) fatigue: FatigueEngine,
    pub(crate) discovery: DiscoveryEngine,
    pub(crate) favorites: HashSet<String>,
    pub(crate) refill_count: usize,
    pub(crate) duplicate_count: usize,
    pub(crate) manual_queue_mutations: usize,
    pub(crate) buffer_starvation_count: usize,
    pub(crate) total_api_requests: usize,
    pub(crate) cache_hit_rate: Option<f64>,
    pub(crate) last_refill_latency_ms: Option<u64>,
    pub(crate) last_refill_at: Option<i64>,
    pub(crate) last_refill_attempt_at: Option<i64>,
    pub(crate) last_event_now: Option<i64>,
    pub(crate) last_refill_yield: usize,
    pub(crate) consecutive_low_yield_refills: u32,
    pub(crate) consecutive_transient_failures: u32,
    pub(super) seen_candidates: HashSet<String>,
    pub(super) exhausted_scopes: HashSet<String>,
    pub(super) recovery_cursor: crate::recommendations::candidates::engine::CatalogRecoveryCursor,
    pub(super) eligibility: EligibilityDiagnostics,
    pub(super) recovery_task: Option<tokio::task::AbortHandle>,
    pub(super) recovery_task_delayed: bool,
    pub(crate) shown_keys: HashSet<String>,
    pub(super) buffered_exposure_dirty: bool,
    pub(crate) trace_session_id: SessionId,
    pub(crate) trace_generation: Option<GenerationId>,
    pub(crate) trace_ordinals: HashMap<String, u32>,
    /** Incremented only when the explicit anchor changes. Used to discard
    asynchronous results that belong to an older context. */
    pub(crate) anchor_revision: u64,
    pub(crate) session_anchor: Option<SessionAnchor>,
    pub(crate) last_playback_id: Option<String>,
    /** TODO: persist or reconstruct accepted playback occurrences across restart.
    The bounded in-memory log cannot recover repeated plays after restart;
    authoritative queue entry IDs alone do not identify playback occurrences. */
    pub(super) playback_occurrences: std::collections::VecDeque<PlaybackOccurrence>,
    /** Artist monthly listeners cache (24h TTL). Populated during async refill,
    consumed synchronously during ranking. Unknown popularity is neutral. */
    pub(crate) popularity_cache: HashMap<String, (u64, i64)>,
    pub(crate) language_cache: HashMap<String, (LanguageHint, i64)>,
    pub(super) language_negative_keys: HashMap<String, String>,
    pub(super) language_inflight: HashSet<String>,
    /* The set counts queued and running keys once. Context changes cancel
    waiters, but retain the running key until its recording result arrives. */
    pub(super) language_running: Option<String>,
    pub(super) language_epoch: tokio::sync::watch::Sender<u64>,
    pub(super) language_failures: HashMap<String, LanguageRetry>,
    pub(super) language_rate_limited_until: Option<tokio::time::Instant>,
    /** Definitive language outcome of the Session Anchor lookup. */
    pub(super) anchor_language_state: AnchorLanguageState,
    /** At most one candidate may be reserved for a transactional append. */
    pub(super) reservation: Option<DiveReservation>,
    pub(super) last_finalized_reservation: Option<DiveReservation>,
    pub(super) next_reservation_id: u64,
}

impl DiveInner {
    pub(super) fn clone_for_refresh(&self) -> Self {
        Self {
            config: self.config.clone(),
            state: self.state.clone(),
            lifecycle: DiveLifecycle::new(),
            queue: self.queue.clone(),
            pool: self.pool.clone(),
            seed: self.seed.clone(),
            fatigue: self.fatigue.clone(),
            discovery: self.discovery.clone(),
            favorites: self.favorites.clone(),
            refill_count: self.refill_count,
            duplicate_count: self.duplicate_count,
            manual_queue_mutations: self.manual_queue_mutations,
            buffer_starvation_count: self.buffer_starvation_count,
            total_api_requests: self.total_api_requests,
            cache_hit_rate: self.cache_hit_rate,
            last_refill_latency_ms: self.last_refill_latency_ms,
            last_refill_at: self.last_refill_at,
            last_refill_attempt_at: self.last_refill_attempt_at,
            last_event_now: self.last_event_now,
            last_refill_yield: self.last_refill_yield,
            consecutive_low_yield_refills: self.consecutive_low_yield_refills,
            consecutive_transient_failures: self.consecutive_transient_failures,
            seen_candidates: self.seen_candidates.clone(),
            exhausted_scopes: self.exhausted_scopes.clone(),
            recovery_cursor: self.recovery_cursor.clone(),
            eligibility: self.eligibility.clone(),
            recovery_task: None,
            recovery_task_delayed: false,
            shown_keys: self.shown_keys.clone(),
            buffered_exposure_dirty: self.buffered_exposure_dirty,
            trace_session_id: self.trace_session_id,
            trace_generation: self.trace_generation,
            trace_ordinals: self.trace_ordinals.clone(),
            anchor_revision: self.anchor_revision,
            session_anchor: self.session_anchor.clone(),
            last_playback_id: self.last_playback_id.clone(),
            playback_occurrences: self.playback_occurrences.clone(),
            popularity_cache: self.popularity_cache.clone(),
            language_cache: self.language_cache.clone(),
            language_negative_keys: self.language_negative_keys.clone(),
            language_inflight: self.language_inflight.clone(),
            language_running: self.language_running.clone(),
            language_epoch: self.language_epoch.clone(),
            language_failures: self.language_failures.clone(),
            language_rate_limited_until: self.language_rate_limited_until,
            anchor_language_state: self.anchor_language_state,
            reservation: None,
            last_finalized_reservation: None,
            next_reservation_id: self.next_reservation_id,
        }
    }

    pub(super) fn apply_refresh_result(&mut self, scratch: Self) {
        if self.anchor_revision != scratch.anchor_revision
            || self.trace_generation != scratch.trace_generation
            || matches!(self.state, DiveState::Disabled)
            || self.reservation.is_some()
        {
            return;
        }
        self.eligibility = scratch.eligibility;
        self.queue = scratch.queue;
        self.state = scratch.state;
        self.buffer_starvation_count = scratch.buffer_starvation_count;
        self.anchor_language_state = scratch.anchor_language_state;
        self.trace_ordinals = scratch.trace_ordinals;
    }
}

#[derive(Clone)]
pub struct DiveController {
    pub(crate) inner: Arc<Mutex<DiveInner>>,
    pub(super) db: Database,
    pub(crate) intelligence: Arc<Mutex<ListeningIntelligenceEngine>>,
    pub(super) candidate_engine: Arc<CandidateEngine>,
    pub(super) ranking_engine: Arc<BezdnaRankingEngine>,
    pub(super) provider: Arc<std::sync::RwLock<Option<Arc<RegisteredProvider>>>>,
    pub(super) genre_provider: Arc<std::sync::RwLock<Option<Arc<dyn RecommendationProvider>>>>,
    pub(super) genre_enricher: Arc<std::sync::RwLock<GenreEnricher>>,
    pub(super) trace: Arc<Mutex<crate::recommendations::trace::RecommendationTrace>>,
    pub(super) refill_gate: Arc<tokio::sync::Mutex<()>>,
    pub(super) append_gate: Arc<tokio::sync::Mutex<()>>,
    /** Serializes reservation creation/cancellation with future transactional
    pub(super) commits. Lock order: async gate -> transaction_guard -> intelligence ->
    DiveInner (or -> PlaybackQueue). Never acquired under DiveInner. */
    pub(super) transaction_guard: Arc<Mutex<()>>,
    pub(super) persist_seq: Arc<std::sync::atomic::AtomicU64>,
    pub(super) persist_guard: Arc<Mutex<u64>>,
    #[cfg(test)]
    pub(crate) test_refresh_delay_ms: Arc<std::sync::atomic::AtomicU64>,
    pub(super) language_gate: Arc<tokio::sync::Semaphore>,
    pub(super) language_lookup: Arc<dyn LanguageLookup>,
    pub(super) playback_sync: Arc<std::sync::RwLock<Option<PlaybackSync>>>,
    #[allow(clippy::type_complexity)]
    pub(super) recovery_notify: Arc<std::sync::RwLock<Option<Arc<dyn Fn() + Send + Sync>>>>,
}

impl DiveController {
    pub fn new(
        db: Database,
        intelligence: Arc<Mutex<ListeningIntelligenceEngine>>,
        provider: Option<Arc<RegisteredProvider>>,
    ) -> Self {
        let genre_enricher = GenreEnricher::new(db.clone());
        let persisted = DivePersistence::load(&db).ok().flatten();
        let (config, initial_state, seed) = match persisted {
            Some(p) => {
                let state = if p.config.use_infinite_dive && !matches!(p.state, DiveState::Disabled)
                {
                    DiveState::Initializing
                } else {
                    DiveState::Disabled
                };
                (p.config, state, p.seed)
            }
            None => (
                DiveConfig {
                    use_infinite_dive: false,
                    ..DiveConfig::default()
                },
                DiveState::Disabled,
                DiveSeedContext::default(),
            ),
        };
        let session_anchor = SessionAnchor::from_seed(&seed, crate::db::now_epoch(), 1);
        let anchor_revision = u64::from(session_anchor.is_some());
        if session_anchor.is_some() {
            log_anchor_changed(
                &DiveSeedContext::default(),
                &seed,
                "restore",
                anchor_revision,
            );
        }

        let fatigue = match FatigueEngine::load_or_rebuild(&db, FatigueConfig::default()) {
            Ok(fatigue) => fatigue,
            Err(error) => {
                tracing::warn!(%error, "Failed to load or migrate Fatigue state; original state preserved and Fatigue persistence disabled. Resolve the cause and restart to retry; interim Fatigue changes will not be saved");
                FatigueEngine::without_persistence(FatigueConfig::default())
            }
        };
        let discovery = DiscoveryEngine::new(DiscoveryConfig::default());
        let candidate_engine = Arc::new(CandidateEngine::new(
            SchedulerConfig {
                target_pool_size: config.target_pool_size,
                max_concurrency: 4,
                request_budget: 20,
                per_request_timeout_ms: config.request_timeout_ms,
            },
            ArtistExpansionConfig::default(),
        ));
        let ranking_engine = Arc::new(BezdnaRankingEngine::new(RankingV2Config::default()));
        let now = crate::db::now_epoch();
        let language_cache: HashMap<String, (LanguageHint, i64)> = db
            .load_track_languages(now, 512)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|entry| {
                let status = LanguageStatus::parse(&entry.status)?;
                Some((
                    entry.track_id,
                    (
                        LanguageHint::from_parts(status, entry.language, entry.confidence),
                        entry.updated_at,
                    ),
                ))
            })
            .collect();

        Self {
            inner: Arc::new(Mutex::new(DiveInner {
                config,
                state: initial_state,
                lifecycle: DiveLifecycle::new(),
                queue: UnifiedQueue::default(),
                pool: CandidatePool::default(),
                seed,
                fatigue,
                discovery,
                favorites: HashSet::new(),
                refill_count: 0,
                duplicate_count: 0,
                manual_queue_mutations: 0,
                buffer_starvation_count: 0,
                total_api_requests: 0,
                cache_hit_rate: None,
                last_refill_latency_ms: None,
                last_refill_at: None,
                last_refill_attempt_at: None,
                last_event_now: None,
                last_refill_yield: 0,
                consecutive_low_yield_refills: 0,
                consecutive_transient_failures: 0,
                seen_candidates: HashSet::new(),
                exhausted_scopes: HashSet::new(),
                recovery_cursor: Default::default(),
                eligibility: EligibilityDiagnostics::default(),
                recovery_task: None,
                recovery_task_delayed: false,
                shown_keys: HashSet::new(),
                buffered_exposure_dirty: false,
                trace_session_id: SessionId::new(),
                trace_generation: None,
                trace_ordinals: HashMap::new(),
                anchor_revision,
                session_anchor,
                last_playback_id: None,
                playback_occurrences: std::collections::VecDeque::new(),
                popularity_cache: HashMap::new(),
                language_cache,
                language_negative_keys: HashMap::new(),
                language_inflight: HashSet::new(),
                language_running: None,
                language_epoch: tokio::sync::watch::channel(0).0,
                language_failures: HashMap::new(),
                language_rate_limited_until: None,
                anchor_language_state: AnchorLanguageState::Pending,
                reservation: None,
                last_finalized_reservation: None,
                next_reservation_id: 0,
            })),
            db,
            intelligence,
            candidate_engine,
            ranking_engine,
            provider: Arc::new(std::sync::RwLock::new(provider)),
            genre_provider: Arc::new(std::sync::RwLock::new(None)),
            genre_enricher: Arc::new(std::sync::RwLock::new(genre_enricher)),
            trace: Arc::new(Mutex::new(
                crate::recommendations::trace::RecommendationTrace::default(),
            )),
            refill_gate: Arc::new(tokio::sync::Mutex::new(())),
            append_gate: Arc::new(tokio::sync::Mutex::new(())),
            transaction_guard: Arc::new(Mutex::new(())),
            persist_seq: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            persist_guard: Arc::new(Mutex::new(0)),
            #[cfg(test)]
            test_refresh_delay_ms: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            language_gate: Arc::new(tokio::sync::Semaphore::new(
                MAX_LANGUAGE_CONCURRENT_REQUESTS,
            )),
            language_lookup: Arc::new(LrclibClient::new()),
            playback_sync: Arc::new(std::sync::RwLock::new(None)),
            recovery_notify: Arc::new(std::sync::RwLock::new(None)),
        }
    }

    pub fn set_recovery_notify(&self, notify: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.recovery_notify.write() {
            *slot = Some(notify);
        }
    }

    /** Returns true when at least one unpinned buffered Dive entry is ready. */
    pub(super) fn has_ready_dive_buffer(g: &DiveInner) -> bool {
        if matches!(g.state, DiveState::Disabled) || g.eligibility.anchor_language_blocked {
            return false;
        }
        let after_current = g.queue.current_index.map(|index| index + 1).unwrap_or(0);
        g.queue.items.iter().skip(after_current).any(|entry| {
            entry.origin == QueueItemOrigin::Dive
                && !entry.pinned
                && entry.stage == TrackLifecycleStage::Buffered
        })
    }

    pub(super) fn notify_recovered(&self) {
        let notify = self
            .recovery_notify
            .read()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(notify) = notify {
            notify();
        }
    }

    #[cfg(test)]
    pub(crate) fn new_with_language_lookup(
        db: Database,
        intelligence: Arc<Mutex<ListeningIntelligenceEngine>>,
        provider: Option<Arc<RegisteredProvider>>,
        language_lookup: Arc<dyn LanguageLookup>,
    ) -> Self {
        let mut controller = Self::new(db, intelligence, provider);
        controller.language_lookup = language_lookup;
        controller
    }

    pub fn set_provider(&self, provider: Option<Arc<RegisteredProvider>>) {
        if let Ok(mut g) = self.provider.write() {
            *g = provider;
        }
    }

    pub fn set_genre_provider(&self, provider: Arc<dyn RecommendationProvider>) {
        if let Ok(mut guard) = self.genre_provider.write() {
            *guard = Some(provider);
        }
    }

    pub fn set_genre_enricher(&self, enricher: GenreEnricher) {
        if let Ok(mut guard) = self.genre_enricher.write() {
            *guard = enricher;
        }
    }

    pub(super) fn genre_services(
        &self,
    ) -> Option<(GenreEnricher, Arc<dyn RecommendationProvider>)> {
        let enricher = self.genre_enricher.read().ok()?.clone();
        let provider = self.genre_provider.read().ok()?.clone()?;
        Some((enricher, provider))
    }

    pub(super) fn apply_cached_seed_genres(&self, seed: &mut DiveSeedContext) {
        let Some(track) = seed.track.as_ref() else {
            return;
        };
        if track.artist.trim().is_empty() || track.title.trim().is_empty() {
            return;
        }
        let Some((enricher, provider)) = self.genre_services() else {
            return;
        };
        if !provider.has_optional_auth() {
            return;
        }
        let Some(resolved) = enricher.cached(
            provider.name(),
            &track.artist,
            &track.title,
            track.duration_ms,
            track.recording_mbid.as_deref(),
        ) else {
            return;
        };
        if resolved.genres.is_empty() {
            return;
        }
        seed.genres = resolved.genres.clone();
        seed.genre = resolved.genres.first().cloned();
        seed.genre_source = Some(resolved.source.clone());
        seed.genre_confidence = resolved.confidence;
        seed.genre_source_level = None;
    }

    pub fn get_state(&self) -> DiveState {
        self.inner
            .lock()
            .map(|g| g.state.clone())
            .unwrap_or_else(|_| DiveState::Error("lock poisoned".into()))
    }

    pub fn is_enabled(&self) -> bool {
        self.inner
            .lock()
            .map(|g| g.config.use_infinite_dive && !matches!(g.state, DiveState::Disabled))
            .unwrap_or(false)
    }

    pub fn get_config(&self) -> DiveConfig {
        self.inner
            .lock()
            .map(|g| g.config.clone())
            .unwrap_or_default()
    }

    pub fn set_experimental_russian_rotor(
        &self,
        enabled: bool,
    ) -> Result<DiveConfig, crate::recommendations::error::RecommendationError> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        let mut config = g.config.clone();
        let changed = config.experimental_russian_rotor != enabled;
        config.experimental_russian_rotor = enabled;
        DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        )?;
        if changed {
            Self::invalidate_reservation_locked(&mut g, "retrieval_policy_changed");
            g.lifecycle.cancel_active();
            if let Some(task) = g.recovery_task.take() {
                task.abort();
            }
            if !matches!(g.state, DiveState::Disabled) {
                g.state = DiveState::Active;
                self.schedule_recovery_locked(&mut g, 0);
            }
        }
        g.config = config.clone();
        Ok(config)
    }

    pub fn set_popularity_preset(
        &self,
        preset: PopularityPreset,
    ) -> Result<DiveConfig, crate::recommendations::error::RecommendationError> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        if g.config.popularity_preset != preset {
            Self::invalidate_reservation_locked(&mut g, "selection_policy_changed");
        }
        let mut config = g.config.clone();
        config.popularity_preset = preset;
        DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        )?;
        g.config = config.clone();
        Ok(config)
    }

    pub fn set_genre_affinity_preset(
        &self,
        preset: crate::recommendations::dive::GenreAffinityPreset,
    ) -> Result<DiveConfig, crate::recommendations::error::RecommendationError> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        if g.config.genre_affinity_preset != preset {
            Self::invalidate_reservation_locked(&mut g, "selection_policy_changed");
        }
        let mut config = g.config.clone();
        config.genre_affinity_preset = preset;
        DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        )?;
        g.config = config.clone();
        Ok(config)
    }

    pub fn set_discovery_preset(
        &self,
        preset: crate::recommendations::dive::DiscoveryPreset,
    ) -> Result<DiveConfig, crate::recommendations::error::RecommendationError> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        if g.config.discovery_preset != preset {
            Self::invalidate_reservation_locked(&mut g, "selection_policy_changed");
        }
        let mut config = g.config.clone();
        config.discovery_preset = preset;
        DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        )?;
        g.config = config.clone();
        Ok(config)
    }

    pub fn set_language_affinity_preset(
        &self,
        preset: crate::recommendations::dive::LanguageAffinityPreset,
    ) -> Result<DiveConfig, crate::recommendations::error::RecommendationError> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        let changed = g.config.language_affinity_preset != preset;
        if changed {
            Self::invalidate_reservation_locked(&mut g, "selection_policy_changed");
        }
        let mut config = g.config.clone();
        config.language_affinity_preset = preset;
        DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        )?;
        g.config = config.clone();
        if changed {
            Self::cancel_queued_language(&mut g);
        }
        drop(g);
        if changed {
            let controller = self.clone();
            tauri::async_runtime::spawn(async move {
                let provider = controller.provider.read().ok().and_then(|p| p.clone());
                if let Some(provider) = provider {
                    controller.schedule_current_language(&provider, None);
                }
            });
        }
        Ok(config)
    }

    pub fn update_config(&self, mut next: DiveConfig) -> DiveConfig {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        // Changes to this setting must use the dedicated fallible setter.
        next.experimental_russian_rotor = g.config.experimental_russian_rotor;
        if g.config.use_infinite_dive && !next.use_infinite_dive {
            Self::invalidate_reservation_locked(&mut g, "dive_disabled");
        } else if selection_policy_changed(&g.config, &next) {
            Self::invalidate_reservation_locked(&mut g, "selection_policy_changed");
        }
        g.config = next.clone();
        let _ = DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: g.config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        );
        next
    }

    pub fn get_diagnostics(&self) -> DiveDiagnostics {
        let g = self.inner.lock().expect("wave lock");
        DiveDiagnostics {
            state: Some(g.state.clone()),
            generation_id: g.lifecycle.current_generation(),
            pool_remaining: g.pool.items.len(),
            buffer_len: g.queue.future_dive_count(),
            manual_queue_len: g.queue.manual_count(),
            played_history_len: g.queue.played_history.len(),
            refill_count: g.refill_count,
            stale_tasks_cancelled: g.lifecycle.stale_tasks_cancelled,
            duplicate_count: g.duplicate_count,
            manual_queue_mutations: g.manual_queue_mutations,
            buffer_starvation_count: g.buffer_starvation_count,
            total_api_requests: g.total_api_requests,
            cache_hit_rate: g.cache_hit_rate,
            last_refill_latency_ms: g.last_refill_latency_ms,
            eligibility: g.eligibility.clone(),
        }
    }

    pub fn queue_snapshot(&self) -> UnifiedQueue {
        self.inner.lock().expect("wave lock").queue.clone()
    }

    pub fn push_user_tracks(
        &self,
        tracks: Vec<crate::recommendations::models::TrackIdentity>,
        origin: QueueItemOrigin,
    ) {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        if !tracks.is_empty() {
            Self::invalidate_reservation_locked(&mut g, "buffer_replaced");
        }
        let before: HashSet<_> = g.queue.items.iter().map(|e| e.entry_id.clone()).collect();
        let mut len = g.queue.items.len();
        g.queue.push_user_batch(tracks, origin);
        for (index, entry) in g.queue.items.iter().enumerate() {
            if !before.contains(&entry.entry_id) {
                self.trace_queue(
                    &g,
                    trace::QueueOperation::Insert,
                    None,
                    None,
                    Some(index),
                    len,
                    len + 1,
                );
                len += 1;
            }
        }
    }

    pub fn set_repeat_mode(&self, mode: RepeatMode) {
        let mut g = self.inner.lock().expect("wave lock");
        g.queue.repeat_mode = mode;
    }

    pub fn set_paused(&self, paused: bool) {
        let mut g = self.inner.lock().expect("wave lock");
        g.queue.paused = paused;
        // Pause must never disable Dive
    }

    pub fn seed_context(&self) -> DiveSeedContext {
        self.inner.lock().expect("wave lock").seed.clone()
    }

    /** Current anchor revision. Callers capture this before an asynchronous
    lookup and pass it back so stale results can be ignored. */
    pub fn anchor_revision(&self) -> u64 {
        self.inner
            .lock()
            .map(|g| g.anchor_revision)
            .unwrap_or_default()
    }

    pub(crate) fn append_anchor_revision(&self) -> Result<u64, ReservationError> {
        Ok(self
            .inner
            .lock()
            .map_err(|_| ReservationError::LockPoisoned)?
            .anchor_revision)
    }

    pub fn session_anchor(&self) -> Option<SessionAnchor> {
        self.inner
            .lock()
            .map(|g| g.session_anchor.clone())
            .unwrap_or_default()
    }

    pub(super) fn invalidate_reservation_locked(inner: &mut DiveInner, reason: &'static str) {
        if inner
            .reservation
            .as_ref()
            .is_some_and(|r| r.phase != ReservationPhase::Reserved)
        {
            return;
        }
        if let Some(reservation) = inner.reservation.take() {
            tracing::debug!(
                target: "dive",
                reservation_id = reservation.reservation_id,
                anchor_revision = reservation.anchor_revision,
                generation = reservation.generation,
                reason,
                "Dive reservation invalidated"
            );
        }
    }

    pub(super) fn invalidate_locked(&self, g: &mut DiveInner) {
        Self::cancel_queued_language(g);
        Self::invalidate_reservation_locked(g, "context_invalidated");
        g.lifecycle.cancel_active();
        if let Some(task) = g.recovery_task.take() {
            task.abort();
        }
        g.seen_candidates.clear();
        g.exhausted_scopes.clear();
        g.recovery_cursor = Default::default();
        g.eligibility = EligibilityDiagnostics::default();
        g.pool.items.clear();
        g.last_refill_at = None;
        g.last_refill_attempt_at = None;
        g.last_refill_yield = 0;
        g.consecutive_low_yield_refills = 0;
        g.consecutive_transient_failures = 0;
        let before = g.queue.items.clone();
        /* Drop every Dive-sourced entry so candidates from a previous anchor
        revision cannot leak into the new context. Manual/Playlist/Album entries
        and the played history are preserved. The current track is dropped too
        when it is a Dive item from the old context; otherwise a subsequent
        `next`/`take_buffered_track` would resurrect a stale candidate. */
        g.queue
            .items
            .retain(|item| item.origin != QueueItemOrigin::Dive);
        if let Some(idx) = g.queue.current_index {
            if idx >= g.queue.items.len() {
                g.queue.current_index = None;
            }
        }
        let mut len = before.len();
        for (index, entry) in before.iter().enumerate().rev() {
            if !g.queue.items.iter().any(|e| e.entry_id == entry.entry_id) {
                self.trace_queue(
                    g,
                    trace::QueueOperation::Remove,
                    g.trace_ordinals.get(&entry.track.canonical_key).copied(),
                    Some(index),
                    None,
                    len,
                    len - 1,
                );
                len -= 1;
            }
        }
        g.trace_generation = None;
        g.trace_ordinals.clear();
        if !matches!(g.state, DiveState::Disabled) {
            g.state = DiveState::Initializing;
        }
    }

    pub(super) fn update_anchor_locked(g: &mut DiveInner, now: i64) {
        g.anchor_revision = g.anchor_revision.wrapping_add(1);
        g.session_anchor = SessionAnchor::from_seed(&g.seed, now, g.anchor_revision);
        g.anchor_language_state = g
            .seed
            .track
            .as_ref()
            .and_then(|track| language_track_key(&track.provider_track_id))
            .and_then(|key| g.language_cache.get(&key))
            .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
            .map(|(hint, _)| match hint.status {
                LanguageStatus::Known => AnchorLanguageState::Known,
                LanguageStatus::Instrumental => AnchorLanguageState::Instrumental,
                LanguageStatus::Unknown => AnchorLanguageState::Unknown,
            })
            .unwrap_or(AnchorLanguageState::Pending);
        Self::cancel_queued_language(g);
    }

    pub(super) fn cancel_queued_language(g: &mut DiveInner) {
        g.language_inflight
            .retain(|key| Some(key) == g.language_running.as_ref());
        g.language_epoch
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
    }

    /** Cancel pending work and remove only unpinned future Dive items. */
    pub fn invalidate(&self) {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        self.invalidate_locked(&mut g);
    }

    /// Replace the current context. A changed context invalidates old recommendations.
    ///
    /// Re-selecting the same track keeps genres discovered by asynchronous
    /// enrichment: the frontend often sends a seed built from a track object
    /// that predates the lookup, and that must not erase richer metadata.
    pub fn set_seed_context(&self, seed: DiveSeedContext) {
        self.set_seed_context_with_reason(seed, "other");
    }

    pub fn set_seed_context_with_reason(&self, seed: DiveSeedContext, reason: &str) {
        self.set_seed_context_explicit(seed, reason, false);
    }

    pub fn set_seed_context_explicit(
        &self,
        seed: DiveSeedContext,
        reason: &str,
        manual: bool,
    ) -> bool {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut seed = seed;
        self.apply_cached_seed_genres(&mut seed);
        let mut g = self.inner.lock().expect("wave lock");
        let mut next = seed;
        if let (Some(previous), Some(incoming)) = (g.seed.track.clone(), next.track.as_mut()) {
            if previous.provider_track_id == incoming.provider_track_id {
                if incoming.artist.is_empty() {
                    incoming.artist = previous.artist.clone();
                }
                if incoming.title.is_empty() {
                    incoming.title = previous.title.clone();
                }
                if incoming.duration_ms.is_none() {
                    incoming.duration_ms = previous.duration_ms;
                }
                if incoming.recording_mbid.is_none() {
                    incoming.recording_mbid = previous.recording_mbid.clone();
                }
                if incoming.tags.is_empty() {
                    incoming.tags = previous.tags.clone();
                }
                if next.genres.is_empty() {
                    next.genres = g.seed.genres.clone();
                }
                if next.genre.is_none() {
                    next.genre = g.seed.genre.clone();
                }
                if next.genre_source.is_none() {
                    next.genre_source = g.seed.genre_source.clone();
                }
                if next.genre_source_level.is_none() {
                    next.genre_source_level = g.seed.genre_source_level;
                }
                if next.genre_confidence.is_none() {
                    next.genre_confidence = g.seed.genre_confidence;
                }
            }
        }
        let changed = g.seed != next;
        let repeat = !changed && manual && next.track.is_some() && g.session_anchor.is_some();
        if !changed && !repeat {
            return false;
        }
        Self::invalidate_reservation_locked(&mut g, "anchor_changed");
        let old = g.seed.clone();
        if repeat {
            g.lifecycle.cancel_active();
            if let Some(task) = g.recovery_task.take() {
                task.abort();
            }
            g.seen_candidates.clear();
            g.exhausted_scopes.clear();
            g.recovery_cursor = Default::default();
            g.eligibility = EligibilityDiagnostics::default();
            g.last_refill_at = None;
            g.last_refill_attempt_at = None;
            g.last_refill_yield = 0;
            g.consecutive_low_yield_refills = 0;
            g.consecutive_transient_failures = 0;
            g.queue.remove_future_dive_items();
            g.trace_generation = None;
            g.trace_ordinals.clear();
            if g.pool.items.is_empty() && !matches!(g.state, DiveState::Disabled) {
                g.state = DiveState::Initializing;
            }
        } else {
            self.invalidate_locked(&mut g);
        }
        g.seed = next;
        Self::update_anchor_locked(&mut g, crate::db::now_epoch());
        log_anchor_changed(&old, &g.seed, reason, g.anchor_revision);
        log_anchor(&g.seed, g.anchor_revision);
        let _ = DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: g.config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        );
        repeat
    }

    pub fn rebuild_after_manual_reselection(&self, now: i64) {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let snap = self.intelligence.lock().expect("intel lock").snapshot();
        let playback = self.language_playback_snapshot();
        let mut g = self.inner.lock().expect("wave lock");
        Self::invalidate_reservation_locked(&mut g, "buffer_replaced");
        self.refresh_buffer_for_exclusions_locked(&mut g, &snap, now, None, playback.as_ref());
    }

    pub fn restore_missing_anchor(&self, mut seed: DiveSeedContext) {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        self.apply_cached_seed_genres(&mut seed);
        let mut g = self.inner.lock().expect("wave lock");
        if g.session_anchor.is_some() || SessionAnchor::from_seed(&seed, 0, 0).is_none() {
            return;
        }
        Self::invalidate_reservation_locked(&mut g, "anchor_changed");
        self.invalidate_locked(&mut g);
        let old = g.seed.clone();
        g.seed = seed;
        Self::update_anchor_locked(&mut g, crate::db::now_epoch());
        log_anchor_changed(&old, &g.seed, "restore", g.anchor_revision);
        let _ = DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: g.config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        );
    }

    pub fn disable(&self) -> DiveState {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        Self::invalidate_reservation_locked(&mut g, "dive_disabled");
        self.invalidate_locked(&mut g);
        g.config.use_infinite_dive = false;
        g.state = DiveState::Disabled;
        let _ = DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: g.config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        );
        g.state.clone()
    }

    pub async fn enable(
        &self,
        seed_track: Option<(String, String)>,
        seed_genre: Option<String>,
        now: i64,
    ) -> DiveState {
        self.enable_with_seed(DiveSeedContext::from_legacy(seed_track, seed_genre), now)
            .await
    }

    /** Select a context and start a fresh Dive generation, even if it is unchanged. */
    pub async fn enable_with_seed(&self, mut seed: DiveSeedContext, now: i64) -> DiveState {
        self.apply_cached_seed_genres(&mut seed);
        let (gen_id, cancel, cfg, seed) = {
            let _transaction = self.transaction_guard.lock().expect("transaction guard");
            let mut g = self.inner.lock().expect("wave lock");
            Self::invalidate_reservation_locked(&mut g, "generation_changed");
            self.invalidate_locked(&mut g);
            if g.seed != seed {
                let old = g.seed.clone();
                g.seed = seed;
                Self::update_anchor_locked(&mut g, now);
                log_anchor_changed(&old, &g.seed, "dive_enable", g.anchor_revision);
            }
            let (gen_id, cancel) = g.lifecycle.begin_generation();
            g.trace_session_id = SessionId::new();
            g.trace_generation = Some(GenerationId::new());
            g.trace_ordinals.clear();
            g.config.use_infinite_dive = true;
            g.state = DiveState::Initializing;
            g.last_event_now = Some(now);
            let _ = DivePersistence::save(
                &self.db,
                &DivePersistedState {
                    config: g.config.clone(),
                    state: g.state.clone(),
                    seed: g.seed.clone(),
                },
            );
            (gen_id, cancel, g.config.clone(), g.seed.clone())
        };

        log_anchor(&seed, self.anchor_revision());
        let _refill = self.refill_gate.lock().await;
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return self.get_state();
        }
        self.refill_pool_internal(seed, gen_id, cancel, cfg, now, true)
            .await;
        self.get_state()
    }
}

#[cfg(test)]
#[path = "../tests/mod.rs"]
mod tests;
