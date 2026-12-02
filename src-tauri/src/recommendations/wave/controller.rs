//! Infinite Wave Controller: coordinates Listening Intelligence, Candidate Engine,
//! Ranking Engine, Fatigue Engine, Discovery Engine, and UnifiedQueue.

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::db::Database;
use crate::recommendations::candidates::expansion::ArtistExpansionConfig;
use crate::recommendations::candidates::pool::CandidatePool;
use crate::recommendations::candidates::{CandidateEngine, SchedulerConfig};
use crate::recommendations::discovery::{DiscoveryConfig, DiscoveryEngine, FamiliarityCategory};
use crate::recommendations::fatigue::config::FatigueConfig;
use crate::recommendations::fatigue::diagnostics::PoolReplenishStatus;
use crate::recommendations::fatigue::{ExposureKind, FatigueEngine};
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::listening::{EventAcceptResult, RichListeningEvent};
use crate::recommendations::providers::RegisteredProvider;
use crate::recommendations::ranking::{BezdnaRankingEngine, RankingContext, RankingV2Config};
use crate::recommendations::wave::buffer::{QueueEntry, QueueItemOrigin, UnifiedQueue};
use crate::recommendations::wave::config::WaveConfig;
use crate::recommendations::wave::diagnostics::WaveDiagnostics;
use crate::recommendations::wave::feedback::process_wave_feedback;
use crate::recommendations::wave::lifecycle::WaveLifecycle;
use crate::recommendations::wave::persistence::{WavePersistedState, WavePersistence};
use crate::recommendations::wave::refill::execute_pool_refill;
use crate::recommendations::wave::state::{RepeatMode, WaveState};

struct WaveInner {
    config: WaveConfig,
    state: WaveState,
    lifecycle: WaveLifecycle,
    queue: UnifiedQueue,
    pool: CandidatePool,
    fatigue: FatigueEngine,
    discovery: DiscoveryEngine,
    favorites: HashSet<String>,
    refill_count: usize,
    duplicate_count: usize,
    manual_queue_mutations: usize,
    buffer_starvation_count: usize,
    total_api_requests: usize,
    cache_hit_rate: Option<f64>,
    last_refill_latency_ms: Option<u64>,
    last_refill_at: Option<i64>,
    last_refill_yield: usize,
    shown_keys: HashSet<String>,
}

#[derive(Clone)]
pub struct WaveController {
    inner: Arc<Mutex<WaveInner>>,
    db: Database,
    intelligence: Arc<Mutex<ListeningIntelligenceEngine>>,
    candidate_engine: Arc<CandidateEngine>,
    ranking_engine: Arc<BezdnaRankingEngine>,
    provider: Arc<std::sync::RwLock<Option<Arc<RegisteredProvider>>>>,
    radio_queue: Arc<std::sync::RwLock<Option<crate::queue::RadioQueue>>>,
}

impl WaveController {
    pub fn new(
        db: Database,
        intelligence: Arc<Mutex<ListeningIntelligenceEngine>>,
        provider: Option<Arc<RegisteredProvider>>,
    ) -> Self {
        let persisted = WavePersistence::load(&db).ok().flatten();
        let (config, initial_state) = match persisted {
            Some(p) => {
                let state = if p.config.use_infinite_wave && !matches!(p.state, WaveState::Disabled)
                {
                    WaveState::Initializing
                } else {
                    WaveState::Disabled
                };
                (p.config, state)
            }
            None => (WaveConfig::default(), WaveState::Disabled),
        };

        let fatigue = FatigueEngine::load_or_rebuild(&db, FatigueConfig::default())
            .unwrap_or_else(|_| FatigueEngine::default());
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

        Self {
            inner: Arc::new(Mutex::new(WaveInner {
                config,
                state: initial_state,
                lifecycle: WaveLifecycle::new(),
                queue: UnifiedQueue::default(),
                pool: CandidatePool::default(),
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
                last_refill_yield: 0,
                shown_keys: HashSet::new(),
            })),
            db,
            intelligence,
            candidate_engine,
            ranking_engine,
            provider: Arc::new(std::sync::RwLock::new(provider)),
            radio_queue: Arc::new(std::sync::RwLock::new(None)),
        }
    }

    pub fn set_provider(&self, provider: Option<Arc<RegisteredProvider>>) {
        if let Ok(mut g) = self.provider.write() {
            *g = provider;
        }
    }

    pub fn attach_radio_queue(&self, queue: crate::queue::RadioQueue) {
        if let Ok(mut g) = self.radio_queue.write() {
            *g = Some(queue);
        }
    }

    fn sync_to_radio_queue(&self, queue_ref: &UnifiedQueue) {
        let Ok(guard) = self.radio_queue.read() else {
            return;
        };
        let Some(ref rq) = *guard else {
            return;
        };
        let after_current = queue_ref.current_index.map(|i| i + 1).unwrap_or(0);
        let mapped: Vec<crate::recommendations::types::RadioTrackItem> = queue_ref
            .items
            .iter()
            .skip(after_current)
            .filter(|e| e.origin == QueueItemOrigin::Wave)
            .map(|e| {
                let ext = e
                    .track
                    .external_refs
                    .first()
                    .map(|r| (r.external_id.clone(), r.url.clone()))
                    .unwrap_or_else(|| (e.track.id.0.clone(), None));
                let track = crate::sources::Track {
                    id: ext.0,
                    title: e.track.title.clone(),
                    artist: e.track.primary_artist_name().to_string(),
                    duration_ms: e.track.duration_ms.unwrap_or(0),
                    release_year: e.track.release_year,
                    thumbnail_url: e.track.thumbnail_url.clone(),
                    avatar_url: e.track.avatar_url.clone(),
                    artist_id: e
                        .track
                        .artists
                        .first()
                        .and_then(|a| a.external_refs.first())
                        .map(|r| r.external_id.clone()),
                    permalink_url: ext.1,
                    playable: true,
                    unavailable_kind: None,
                    unavailable_reason: None,
                    genres: e.track.genres.clone(),
                    tags: e.track.tags.clone(),
                    genre_source: None,
                    genre_confidence: None,
                    recording_mbid: None,
                };
                crate::recommendations::types::RadioTrackItem {
                    track,
                    canonical_key: e.track.canonical_key.clone(),
                    recording_mbid: None,
                    artist_mbid: None,
                    tags: e.track.genres.clone(),
                    discovery_tier: crate::recommendations::types::DiscoveryTier::Adjacent,
                    popularity_tier: None,
                    explanation: crate::recommendations::types::RecommendationExplanation {
                        kind: crate::recommendations::types::RecommendationReasonKind::SimilarToLikedTrack,
                        summary: e
                            .discovery
                            .as_ref()
                            .map(|d| d.explanation.clone())
                            .unwrap_or_else(|| "Infinite Wave".to_string()),
                        evidence: vec![],
                        channel: crate::recommendations::types::CandidateChannel::GenreDiscovery,
                        tier: crate::recommendations::types::DiscoveryTier::Adjacent,
                        scores: crate::recommendations::types::ScoreBreakdown {
                            seed_similarity: None,
                            long_term_affinity: None,
                            session_affinity: None,
                            novelty: None,
                            genre_relevance: None,
                            popularity_alignment: None,
                            repetition_penalty: 0.0,
                            negative_feedback_penalty: 0.0,
                            overexposure_penalty: 0.0,
                            final_score: e
                                .discovery
                                .as_ref()
                                .map(|d| d.item.fatigue.adjusted_score)
                                .unwrap_or(0.5),
                        },
                    },
                    was_unheard: true,
                    debug: None,
                }
            })
            .collect();
        rq.sync_wave_items(mapped);
    }

    pub fn get_state(&self) -> WaveState {
        self.inner
            .lock()
            .map(|g| g.state.clone())
            .unwrap_or_else(|_| WaveState::Error("lock poisoned".into()))
    }

    pub fn is_enabled(&self) -> bool {
        self.inner
            .lock()
            .map(|g| g.config.use_infinite_wave && !matches!(g.state, WaveState::Disabled))
            .unwrap_or(false)
    }

    pub fn get_config(&self) -> WaveConfig {
        self.inner
            .lock()
            .map(|g| g.config.clone())
            .unwrap_or_default()
    }

    pub fn update_config(&self, next: WaveConfig) -> WaveConfig {
        let mut g = self.inner.lock().expect("wave lock");
        g.config = next.clone();
        let _ = WavePersistence::save(
            &self.db,
            &WavePersistedState {
                config: g.config.clone(),
                state: g.state.clone(),
            },
        );
        next
    }

    pub fn get_diagnostics(&self) -> WaveDiagnostics {
        let g = self.inner.lock().expect("wave lock");
        WaveDiagnostics {
            state: Some(g.state.clone()),
            generation_id: g.lifecycle.current_generation(),
            pool_remaining: g.pool.items.len(),
            buffer_len: g.queue.future_wave_count(),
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
        let mut g = self.inner.lock().expect("wave lock");
        g.queue.push_user_batch(tracks, origin);
    }

    pub fn set_repeat_mode(&self, mode: RepeatMode) {
        let mut g = self.inner.lock().expect("wave lock");
        g.queue.repeat_mode = mode;
    }

    pub fn set_paused(&self, paused: bool) {
        let mut g = self.inner.lock().expect("wave lock");
        g.queue.paused = paused;
        // Pause must never disable Wave
    }

    pub fn disable(&self) -> WaveState {
        let mut g = self.inner.lock().expect("wave lock");
        g.lifecycle.cancel_active();
        g.config.use_infinite_wave = false;
        g.state = WaveState::Disabled;
        g.queue.remove_future_wave_items();
        if let Ok(rq_guard) = self.radio_queue.read() {
            if let Some(ref rq) = *rq_guard {
                rq.clear_future_wave_items();
            }
        }
        let _ = WavePersistence::save(
            &self.db,
            &WavePersistedState {
                config: g.config.clone(),
                state: g.state.clone(),
            },
        );
        g.state.clone()
    }

    pub async fn enable(
        &self,
        seed_track: Option<(String, String)>,
        seed_genre: Option<String>,
        now: i64,
    ) -> WaveState {
        let (gen_id, cancel, cfg) = {
            let mut g = self.inner.lock().expect("wave lock");
            let (gen_id, cancel) = g.lifecycle.begin_generation();
            g.config.use_infinite_wave = true;
            g.state = WaveState::Initializing;
            (gen_id, cancel, g.config.clone())
        };

        self.refill_pool_internal(seed_track, seed_genre, gen_id, cancel, cfg, now)
            .await;
        self.get_state()
    }

    pub async fn refill_if_needed(
        &self,
        seed_track: Option<(String, String)>,
        seed_genre: Option<String>,
        now: i64,
    ) {
        let should_refill = {
            let mut g = self.inner.lock().expect("wave lock");
            if matches!(g.state, WaveState::Disabled) {
                return;
            }
            let effective_threshold = if g.last_refill_yield > 0 {
                g.config
                    .refill_threshold
                    .min((g.last_refill_yield / 3).max(4))
            } else {
                g.config.refill_threshold
            };
            if g.pool.items.len() >= effective_threshold {
                return;
            }
            if let Some(last_ts) = g.last_refill_at {
                if now.saturating_sub(last_ts) < g.config.min_refill_cooldown_secs {
                    return;
                }
            }
            let (gen_id, cancel) = g.lifecycle.begin_generation();
            g.state = WaveState::Refilling;
            (gen_id, cancel, g.config.clone())
        };
        self.refill_pool_internal(
            seed_track,
            seed_genre,
            should_refill.0,
            should_refill.1,
            should_refill.2,
            now,
        )
        .await;
    }

    async fn refill_pool_internal(
        &self,
        seed_track: Option<(String, String)>,
        seed_genre: Option<String>,
        gen_id: u64,
        cancel: Arc<AtomicBool>,
        cfg: WaveConfig,
        now: i64,
    ) {
        let provider_opt = self.provider.read().ok().and_then(|g| g.clone());
        let Some(provider) = provider_opt else {
            let mut g = self.inner.lock().expect("wave lock");
            if g.lifecycle.is_current(gen_id) {
                g.state = WaveState::Error("no active music provider".into());
            }
            return;
        };

        let snap = self.intelligence.lock().expect("intel lock").snapshot();

        let outcome = execute_pool_refill(
            &self.candidate_engine,
            provider,
            &snap,
            seed_track,
            seed_genre,
            format!("wave-gen-{gen_id}"),
            gen_id,
            &cfg,
            now,
            &cancel,
        )
        .await;

        let Some(out) = outcome else {
            let mut g = self.inner.lock().expect("wave lock");
            g.lifecycle.record_stale_discarded();
            return;
        };

        let mut g = self.inner.lock().expect("wave lock");
        if !g.lifecycle.is_current(out.generation_id) || matches!(g.state, WaveState::Disabled) {
            g.lifecycle.record_stale_discarded();
            return;
        }

        let before_len = g.pool.items.len();
        let blocked = snap.explicit_dislikes.clone();
        g.pool = CandidateEngine::refresh_pool_incremental(g.pool.clone(), out.pool, &blocked);
        g.last_refill_at = Some(now);
        g.last_refill_yield = g.pool.items.len().saturating_sub(before_len);
        g.refill_count += 1;
        g.total_api_requests += out.diagnostics.total_api_requests;
        g.last_refill_latency_ms = Some(out.latency_ms);
        let total_cache = out.diagnostics.cache_hits + out.diagnostics.cache_misses;
        if total_cache > 0 {
            g.cache_hit_rate = Some(out.diagnostics.cache_hits as f64 / total_cache as f64);
        }

        if g.pool.items.is_empty() {
            g.state = WaveState::Exhausted;
        } else if out.diagnostics.degraded {
            g.state = WaveState::Degraded;
        } else {
            g.state = WaveState::Active;
        }

        self.refresh_buffer_locked(&mut g, &snap, now);
        let _ = WavePersistence::save(
            &self.db,
            &WavePersistedState {
                config: g.config.clone(),
                state: g.state.clone(),
            },
        );
    }

    fn refresh_buffer_locked(
        &self,
        g: &mut WaveInner,
        snap: &crate::recommendations::intelligence::persistence::UserTasteSnapshot,
        now: i64,
    ) {
        if matches!(g.state, WaveState::Disabled) || g.pool.items.is_empty() {
            return;
        }
        let needed = g
            .config
            .buffer_size
            .clamp(3, 5)
            .saturating_sub(g.queue.future_wave_count());
        if needed == 0 {
            return;
        }

        let ranked = self
            .ranking_engine
            .rank(&g.pool, snap, &RankingContext::default());
        let fat_res = g.fatigue.apply(
            ranked,
            &g.favorites,
            &snap.explicit_dislikes,
            needed + 4,
            now,
        );
        if matches!(
            fat_res.diagnostics.replenish_status,
            Some(PoolReplenishStatus::NeedsReplenishment { .. })
        ) && fat_res.items.is_empty()
        {
            g.state = WaveState::Exhausted;
            g.buffer_starvation_count += 1;
            return;
        }

        let dres = g.discovery.select(fat_res, snap, needed);
        let chosen_keys: HashSet<String> = dres
            .decisions
            .iter()
            .map(|d| d.item.item.candidate.track.canonical_key.clone())
            .collect();
        for key in &chosen_keys {
            if g.shown_keys.insert(key.clone()) {
                g.fatigue.record_exposure(key, ExposureKind::Buffered, now);
            }
        }
        g.queue
            .fill_wave_buffer(dres.decisions, g.config.buffer_size);
        self.sync_to_radio_queue(&g.queue);
        g.pool
            .items
            .retain(|c| !chosen_keys.contains(&c.track.canonical_key));
    }

    pub fn on_playback_event(
        &self,
        event: RichListeningEvent,
        familiarity_hint: Option<FamiliarityCategory>,
        now: i64,
    ) -> EventAcceptResult {
        let mut intel_guard = self.intelligence.lock().expect("intel lock");
        let mut g = self.inner.lock().expect("wave lock");
        let inner = &mut *g;
        let res = process_wave_feedback(
            &mut intel_guard,
            &mut inner.fatigue,
            &mut inner.discovery,
            event,
            familiarity_hint,
            now,
        );
        if matches!(res, EventAcceptResult::DuplicateIgnored) {
            g.duplicate_count += 1;
            return res;
        }
        if matches!(res, EventAcceptResult::Accepted { .. })
            && !matches!(g.state, WaveState::Disabled)
        {
            let snap = intel_guard.snapshot();
            self.refresh_buffer_locked(&mut g, &snap, now);
            let _ = g.fatigue.save_to_db(&self.db);
            let _ = intel_guard.save_to_db(&self.db);
        }
        res
    }

    pub fn next_track(&self, now: i64) -> Option<QueueEntry> {
        let snap = self.intelligence.lock().expect("intel lock").snapshot();
        let mut g = self.inner.lock().expect("wave lock");
        let next = g.queue.advance_next().cloned();
        if !matches!(g.state, WaveState::Disabled) {
            self.refresh_buffer_locked(&mut g, &snap, now);
        }
        next
    }

    pub fn take_buffered_track(&self, now: i64) -> Option<crate::sources::Track> {
        let snap = self.intelligence.lock().expect("intel lock").snapshot();
        let mut g = self.inner.lock().expect("wave lock");
        if matches!(g.state, WaveState::Disabled) {
            return None;
        }
        let index = g
            .queue
            .items
            .iter()
            .position(|item| item.origin == QueueItemOrigin::Wave)?;
        let entry = g.queue.items.remove(index);
        g.queue.current_index = None;
        self.refresh_buffer_locked(&mut g, &snap, now);
        let identity = entry.track;
        let external = identity.external_refs.first();
        Some(crate::sources::Track {
            id: external
                .map(|r| r.external_id.clone())
                .unwrap_or_else(|| identity.id.0.clone()),
            title: identity.title.clone(),
            artist: identity.primary_artist_name().to_string(),
            duration_ms: identity.duration_ms.unwrap_or(0),
            release_year: identity.release_year,
            thumbnail_url: identity.thumbnail_url.clone(),
            avatar_url: identity.avatar_url.clone(),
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
            genre_source: None,
            genre_confidence: None,
            recording_mbid: None,
        })
    }

    pub fn previous_track(&self) -> Option<QueueEntry> {
        let mut g = self.inner.lock().expect("wave lock");
        g.queue.go_previous().cloned()
    }
}
