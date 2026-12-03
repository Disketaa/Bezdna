use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use serde::Serialize;

use crate::config::{Config, RadioConfig};
use crate::db::{now_epoch, Database};
use crate::error::AppError;
use crate::http_pool::HttpPool;
use crate::queue::RadioQueue;
use crate::recommendations::cache::ResponseCache;
use crate::recommendations::candidates::{candidate_context, CandidateGenerator};
use crate::recommendations::catalog::{self, CatalogSeed};
use crate::recommendations::diversity::DiversityReranker;
use crate::recommendations::enrich::{GenreEnricher, ResolvedGenre};
use crate::recommendations::exploration::ExplorationEngine;
use crate::recommendations::feedback::{FeedbackProcessor, FeedbackRequest};
use crate::recommendations::history::HistoryStore;
use crate::recommendations::listenbrainz::ListenBrainzClient;
use crate::recommendations::matching::TrackMatcher;
use crate::recommendations::profile::{ExplicitTrackState, TasteProfileStore};
use crate::recommendations::ranking::Ranker;
use crate::recommendations::types::{
    canonical_track_key, normalize_artist, FeedbackType, PopularityTier, RadioMode,
    RadioQueueSnapshot, RadioTrackItem, RecommendationProvider,
};
use crate::sources::MusicSource;

const INITIAL_QUEUE_TARGET: usize = 6;
const REPLENISH_BATCH_TARGET: usize = 5;
const REPLENISH_THRESHOLD: usize = 2;

#[derive(Debug, Clone, Serialize)]
pub struct RecommendationSettingsSnapshot {
    pub has_optional_token: bool,
    pub token_hint: Option<String>,
    pub discovery_depth: u8,
    pub cooldown_days: u32,
    pub liked_tracks: usize,
    pub disliked_tracks: usize,
    pub known_artists: usize,
    pub listening_events: usize,
}

#[derive(Clone)]
pub struct RecommendationEngine {
    db: Database,
    pool: HttpPool,
    config: Arc<RwLock<Config>>,
    cache: ResponseCache,
    provider: Arc<RwLock<Arc<dyn RecommendationProvider>>>,
    profile: TasteProfileStore,
    history: HistoryStore,
    feedback: FeedbackProcessor,
    matcher: TrackMatcher,
    source: Arc<dyn MusicSource>,
    queue: RadioQueue,
    enricher: GenreEnricher,
    intelligence:
        Arc<std::sync::Mutex<crate::recommendations::intelligence::ListeningIntelligenceEngine>>,
    playback_seq: Arc<std::sync::atomic::AtomicU64>,
    dive: crate::recommendations::dive::DiveController,
}

impl RecommendationEngine {
    pub fn new(db: Database, pool: HttpPool, config: Config, source: Arc<dyn MusicSource>) -> Self {
        let saved_depth = db
            .get_setting("discovery_depth")
            .ok()
            .flatten()
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(config.radio.default_discovery_depth)
            .min(100);

        let token = config.listenbrainz_token();
        let cache = ResponseCache::new(db.clone(), config.listenbrainz.cache_ttl_secs);
        let _ = cache.prune_expired();
        let lb: Arc<dyn RecommendationProvider> = Arc::new(ListenBrainzClient::new(
            &pool,
            config.listenbrainz.clone(),
            token,
            cache.clone(),
        ));

        let profile = TasteProfileStore::new(db.clone(), config.radio.clone());
        let history = HistoryStore::new(db.clone());
        let feedback = FeedbackProcessor::new(profile.clone(), config.radio.feedback.clone());
        let matcher = TrackMatcher::new(db.clone(), config.radio.min_match_confidence);
        let queue = RadioQueue::new(saved_depth);
        let enricher = GenreEnricher::new(db.clone());
        let intel_cfg = crate::recommendations::config::RecommendationEngineConfig::from(&config);
        let intelligence = Arc::new(std::sync::Mutex::new(
            crate::recommendations::intelligence::ListeningIntelligenceEngine::load_or_rebuild(
                &db,
                intel_cfg.clone(),
                now_epoch(),
            )
            .unwrap_or_else(|err| {
                tracing::error!(%err, "listening intelligence load failed; snapshot will be preserved");
                crate::recommendations::intelligence::ListeningIntelligenceEngine::new_without_persistence(intel_cfg)
            }),
        ));

        let dive = crate::recommendations::dive::DiveController::new(
            db.clone(),
            Arc::clone(&intelligence),
            None,
        );
        dive.set_genre_provider(Arc::clone(&lb));
        dive.set_genre_enricher(enricher.clone());
        dive.attach_radio_queue(queue.clone());
        Self {
            db,
            pool,
            config: Arc::new(RwLock::new(config)),
            cache,
            provider: Arc::new(RwLock::new(lb)),
            profile,
            history,
            feedback,
            matcher,
            source,
            queue,
            enricher,
            intelligence,
            playback_seq: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            dive,
        }
    }

    pub fn with_provider(
        db: Database,
        pool: HttpPool,
        config: Config,
        source: Arc<dyn MusicSource>,
        provider: Arc<dyn RecommendationProvider>,
    ) -> Self {
        let cache = ResponseCache::new(db.clone(), config.listenbrainz.cache_ttl_secs);
        let profile = TasteProfileStore::new(db.clone(), config.radio.clone());
        let history = HistoryStore::new(db.clone());
        let feedback = FeedbackProcessor::new(profile.clone(), config.radio.feedback.clone());
        let matcher = TrackMatcher::new(db.clone(), config.radio.min_match_confidence);
        let queue = RadioQueue::new(config.radio.default_discovery_depth);
        let enricher = GenreEnricher::new(db.clone());
        let intel_cfg = crate::recommendations::config::RecommendationEngineConfig::from(&config);
        let intelligence = Arc::new(std::sync::Mutex::new(
            crate::recommendations::intelligence::ListeningIntelligenceEngine::load_or_rebuild(
                &db,
                intel_cfg.clone(),
                now_epoch(),
            )
            .unwrap_or_else(|err| {
                tracing::error!(%err, "listening intelligence load failed; snapshot will be preserved");
                crate::recommendations::intelligence::ListeningIntelligenceEngine::new_without_persistence(intel_cfg)
            }),
        ));
        let dive = crate::recommendations::dive::DiveController::new(
            db.clone(),
            Arc::clone(&intelligence),
            None,
        );
        dive.set_genre_provider(Arc::clone(&provider));
        dive.set_genre_enricher(enricher.clone());
        dive.attach_radio_queue(queue.clone());
        Self {
            db,
            pool,
            config: Arc::new(RwLock::new(config)),
            cache,
            provider: Arc::new(RwLock::new(provider)),
            profile,
            history,
            feedback,
            matcher,
            source,
            queue,
            enricher,
            intelligence,
            playback_seq: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            dive,
        }
    }

    pub fn begin_playback(&self, track_id: &str) -> String {
        let seq = self.playback_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        format!("pb-{track_id}-{nonce}-{seq}")
    }

    pub fn intelligence(
        &self,
    ) -> &Arc<std::sync::Mutex<crate::recommendations::intelligence::ListeningIntelligenceEngine>>
    {
        &self.intelligence
    }

    pub fn dive(&self) -> &crate::recommendations::dive::DiveController {
        &self.dive
    }

    pub fn queue(&self) -> &RadioQueue {
        &self.queue
    }

    pub fn profile(&self) -> &TasteProfileStore {
        &self.profile
    }

    pub fn history(&self) -> &HistoryStore {
        &self.history
    }

    pub fn has_optional_token(&self) -> bool {
        self.provider
            .read()
            .map(|p| p.has_optional_auth())
            .unwrap_or(false)
    }

    pub fn settings_snapshot(&self) -> RecommendationSettingsSnapshot {
        let cfg = self.config.read().expect("config lock");
        let token = cfg.listenbrainz_token();
        let hint = token.as_ref().map(|k| {
            let chars: Vec<char> = k.chars().collect();
            if chars.len() <= 8 {
                "****".to_string()
            } else {
                let p: String = chars[..4].iter().collect();
                let s: String = chars[chars.len() - 4..].iter().collect();
                format!("{p}••••{s}")
            }
        });
        let depth = self
            .db
            .get_setting("discovery_depth")
            .ok()
            .flatten()
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(cfg.radio.default_discovery_depth);
        let (liked, disliked, artists, history) =
            self.profile.profile_stats_summary().unwrap_or((0, 0, 0, 0));

        RecommendationSettingsSnapshot {
            has_optional_token: self.has_optional_token(),
            token_hint: hint,
            discovery_depth: depth,
            cooldown_days: cfg.radio.cooldown_days,
            liked_tracks: liked,
            disliked_tracks: disliked,
            known_artists: artists,
            listening_events: history,
        }
    }

    pub fn clear_collected_data(&self) -> Result<RecommendationSettingsSnapshot, AppError> {
        self.db.with_conn(|conn| {
            let tx = conn.unchecked_transaction()?;
            for table in [
                "track_preferences",
                "artist_affinities",
                "tag_affinities",
                "listening_history",
                "exposure_history",
                "feedback_events",
                "exploration_stats",
                "session_contexts",
                "recommendation_sources",
                "artist_stats",
            ] {
                tx.execute(&format!("DELETE FROM {table}"), [])?;
            }
            tx.execute(
                "DELETE FROM app_settings WHERE key IN ('dive_controller_state_v1', 'wave_controller_state_v1')",
                [],
            )?;
            tx.execute(
                "DELETE FROM app_settings WHERE key = 'listening_intelligence_snapshot_v1'",
                [],
            )?;
            tx.commit()?;
            Ok(())
        })?;
        self.profile.reset_session(None);
        if let Ok(mut guard) = self.intelligence.lock() {
            *guard = crate::recommendations::intelligence::ListeningIntelligenceEngine::new(
                crate::recommendations::config::RecommendationEngineConfig::default(),
            );
        }
        self.queue.clear_future_dive_items();
        Ok(self.settings_snapshot())
    }

    pub fn set_listenbrainz_token(
        &self,
        token: Option<String>,
    ) -> Result<RecommendationSettingsSnapshot, AppError> {
        let cleaned = token
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let lb_cfg = {
            let mut cfg = self.config.write().expect("config lock");
            cfg.listenbrainz.user_token = cleaned;
            cfg.save()?;
            cfg.listenbrainz.clone()
        };

        let effective = self
            .config
            .read()
            .expect("config lock")
            .listenbrainz_token();
        let new_client: Arc<dyn RecommendationProvider> = Arc::new(ListenBrainzClient::new(
            &self.pool,
            lb_cfg,
            effective,
            self.cache.clone(),
        ));
        self.dive.set_genre_provider(Arc::clone(&new_client));
        if let Ok(mut guard) = self.provider.write() {
            *guard = new_client;
        }
        Ok(self.settings_snapshot())
    }

    pub fn set_discovery_depth(&self, depth: u8) -> Result<u8, AppError> {
        let clamped = depth.min(100);
        self.db
            .set_setting("discovery_depth", &clamped.to_string())?;
        self.queue.set_discovery_depth(clamped);
        Ok(clamped)
    }

    pub fn snapshot(&self) -> RadioQueueSnapshot {
        self.queue.snapshot(self.has_optional_token())
    }

    pub async fn start_radio(
        &self,
        mode: RadioMode,
        discovery_depth: Option<u8>,
    ) -> Result<RadioQueueSnapshot, AppError> {
        let depth = match discovery_depth {
            Some(d) => self.set_discovery_depth(d)?,
            None => {
                self.queue
                    .snapshot(self.has_optional_token())
                    .discovery_depth
            }
        };

        let (session_id, cancel) = self.queue.begin_session(mode.clone(), depth);
        let seed_genre = match &mode {
            RadioMode::GenreRadio { genre } => Some(genre.clone()),
            RadioMode::DeepDiscovery { seed_genre } => seed_genre.clone(),
            _ => None,
        };
        self.profile.reset_session(seed_genre);

        let provider = Arc::clone(&self.provider.read().expect("provider lock"));
        let radio_cfg = self.config.read().expect("config lock").radio.clone();
        let seed_rng =
            radio_cfg.seed ^ (now_epoch() as u64) ^ (session_id.wrapping_mul(0x9E37_79B9));

        let (candidates, _stats) = match CandidateGenerator::generate(
            provider.as_ref(),
            &self.profile,
            &self.cache,
            &mode,
            depth,
            radio_cfg.api_budget_per_generation,
            seed_rng,
            session_id,
            Arc::clone(&cancel),
        )
        .await
        {
            Ok(res) => res,
            Err(err) => {
                let msg = Some(format!("Discovery temporarily unavailable: {err}"));
                self.queue
                    .finish_initial_load(session_id, Vec::new(), Vec::new(), msg);
                return Ok(self.snapshot());
            }
        };

        if cancel.load(Ordering::Acquire) {
            return Ok(self.snapshot());
        }

        let context = candidate_context(&mode);
        let exclude_keys: HashSet<String> = self
            .history
            .previous_generation_keys(&context)
            .unwrap_or_default()
            .into_iter()
            .collect();
        let ranked = Ranker::rank_candidates(
            candidates,
            &self.profile,
            &self.history,
            &mode,
            &radio_cfg,
            24,
            &exclude_keys,
        );
        let tier_dist = ExplorationEngine::tier_distribution(depth, &self.profile);
        let mmr_lambda = ExplorationEngine::effective_mmr_lambda(radio_cfg.mmr_lambda, depth);
        let reranked = DiversityReranker::rerank(
            ranked,
            36,
            mmr_lambda,
            tier_dist,
            &radio_cfg,
            radio_cfg.ranking_temperature,
            seed_rng,
        );

        let split_at = reranked.len().min(INITIAL_QUEUE_TARGET * 3);
        let (head, tail) = reranked.split_at(split_at);
        let mut resolved = self
            .matcher
            .resolve_batch_bounded(
                Arc::clone(&self.source),
                head.to_vec(),
                INITIAL_QUEUE_TARGET,
                radio_cfg.match_concurrency,
                Arc::clone(&cancel),
            )
            .await;

        if cancel.load(Ordering::Acquire) {
            return Ok(self.snapshot());
        }

        // Progressive catalog-aware fallback: if external recording candidates
        // could not be matched to the playback catalog, expand the pool via
        // artist/related/genre discovery instead of terminating.
        let mut pending = tail.to_vec();
        if resolved.len() < INITIAL_QUEUE_TARGET {
            let need = INITIAL_QUEUE_TARGET - resolved.len();
            let (extra, extra_pending) = self
                .catalog_fallback_resolve(&mode, depth, &radio_cfg, &cancel, pending, need)
                .await;
            resolved.extend(extra);
            pending = extra_pending;
        }

        if cancel.load(Ordering::Acquire) {
            return Ok(self.snapshot());
        }

        let now = now_epoch();
        let exposure_items: Vec<(String, String)> = resolved
            .iter()
            .map(|r| {
                self.profile
                    .mark_session_recommended(&r.canonical_key, r.recording_mbid.as_deref());
                (r.canonical_key.clone(), normalize_artist(&r.track.artist))
            })
            .collect();
        if !exposure_items.is_empty() {
            let _ = self.history.record_exposure_batch_ctx(
                &exposure_items,
                false,
                now,
                &context,
                session_id,
            );
        }

        let status_msg = if resolved.is_empty() {
            Some("No playable SoundCloud matches found for these ListenBrainz candidates. Try increasing Discovery Depth or switching seed.".to_string())
        } else {
            None
        };
        tracing::info!(
            resolved = resolved.len(),
            target = INITIAL_QUEUE_TARGET,
            pending = pending.len(),
            mode = mode.mode_key(),
            "radio initial load resolved"
        );
        self.queue
            .finish_initial_load(session_id, resolved, pending, status_msg);

        Ok(self.snapshot())
    }

    pub async fn replenish_if_needed(&self) -> Result<Option<RadioQueueSnapshot>, AppError> {
        let Some((session_id, mode, depth, cancel, pending_len, gen_counter)) =
            self.queue.needs_replenishment(REPLENISH_THRESHOLD)
        else {
            return Ok(None);
        };

        let radio_cfg = self.config.read().expect("config lock").radio.clone();
        let context = candidate_context(&mode);
        let mut new_pending: Option<Vec<crate::recommendations::ranking::RankedCandidate>> = None;

        let to_resolve = if pending_len >= REPLENISH_BATCH_TARGET {
            self.queue
                .pop_pending_candidates(session_id, REPLENISH_BATCH_TARGET * 3)
                .unwrap_or_default()
        } else {
            let provider = Arc::clone(&self.provider.read().expect("provider lock"));
            let seed_rng = radio_cfg.seed
                ^ (now_epoch() as u64)
                ^ gen_counter.wrapping_mul(0xBF58_476D_1CE4_E5B9);
            let candidates = CandidateGenerator::generate(
                provider.as_ref(),
                &self.profile,
                &self.cache,
                &mode,
                depth,
                radio_cfg.api_budget_per_generation,
                seed_rng,
                gen_counter,
                Arc::clone(&cancel),
            )
            .await
            .map(|(c, _)| c)
            .unwrap_or_default();

            if cancel.load(Ordering::Acquire) {
                self.queue.set_regenerating(session_id, false, None);
                return Ok(None);
            }

            let exclude_keys: HashSet<String> = self
                .history
                .previous_generation_keys(&context)
                .unwrap_or_default()
                .into_iter()
                .collect();
            let ranked = Ranker::rank_candidates(
                candidates,
                &self.profile,
                &self.history,
                &mode,
                &radio_cfg,
                18,
                &exclude_keys,
            );
            let tier_dist = ExplorationEngine::tier_distribution(depth, &self.profile);
            let mmr_lambda = ExplorationEngine::effective_mmr_lambda(radio_cfg.mmr_lambda, depth);
            let reranked = DiversityReranker::rerank(
                ranked,
                30,
                mmr_lambda,
                tier_dist,
                &radio_cfg,
                radio_cfg.ranking_temperature,
                seed_rng,
            );
            let split_at = reranked.len().min(REPLENISH_BATCH_TARGET * 3);
            let (head, tail) = reranked.split_at(split_at);
            new_pending = Some(tail.to_vec());
            head.to_vec()
        };

        let mut resolved = self
            .matcher
            .resolve_batch_bounded(
                Arc::clone(&self.source),
                to_resolve,
                REPLENISH_BATCH_TARGET,
                radio_cfg.match_concurrency,
                Arc::clone(&cancel),
            )
            .await;

        if cancel.load(Ordering::Acquire) {
            self.queue.set_regenerating(session_id, false, None);
            return Ok(None);
        }

        // Keep the queue populated: if matching exhausted the external pool,
        // escalate to catalog-aware fallback rather than stalling.
        if resolved.len() < REPLENISH_BATCH_TARGET {
            let need = REPLENISH_BATCH_TARGET - resolved.len();
            let tail = new_pending.take().unwrap_or_default();
            let (extra, extra_pending) = self
                .catalog_fallback_resolve(&mode, depth, &radio_cfg, &cancel, tail, need)
                .await;
            resolved.extend(extra);
            new_pending = if extra_pending.is_empty() {
                None
            } else {
                Some(extra_pending)
            };
        }

        if cancel.load(Ordering::Acquire) {
            self.queue.set_regenerating(session_id, false, None);
            return Ok(None);
        }

        let now = now_epoch();
        let exposure_items: Vec<(String, String)> = resolved
            .iter()
            .map(|r| {
                self.profile
                    .mark_session_recommended(&r.canonical_key, r.recording_mbid.as_deref());
                (r.canonical_key.clone(), normalize_artist(&r.track.artist))
            })
            .collect();
        if !exposure_items.is_empty() {
            let _ = self.history.record_exposure_batch_ctx(
                &exposure_items,
                false,
                now,
                &context,
                gen_counter,
            );
        }

        self.queue
            .append_replenished(session_id, resolved, new_pending, None);
        Ok(Some(self.snapshot()))
    }

    /// Build catalog-discovery seed material from the radio mode and taste
    /// profile. The selected genre is always preserved; artist hints enable
    /// artist-level discovery when exact recording matching fails.
    fn build_catalog_seed(&self, mode: &RadioMode) -> CatalogSeed {
        let now = now_epoch();
        let mut artists: Vec<String> = self
            .profile
            .top_seed_artists(3)
            .unwrap_or_default()
            .into_iter()
            .map(|a| a.name)
            .collect();
        let mut genres: Vec<String> = self
            .profile
            .top_seed_tags(3)
            .unwrap_or_default()
            .into_iter()
            .map(|t| t.name)
            .collect();
        for t in self.profile.session_top_tags(2, now) {
            if !genres.iter().any(|g| g.eq_ignore_ascii_case(&t.name)) {
                genres.push(t.name);
            }
        }

        match mode {
            RadioMode::GenreRadio { genre } => {
                genres = vec![genre.clone()];
            }
            RadioMode::DeepDiscovery { seed_genre } => {
                let g = seed_genre.clone().or_else(|| genres.first().cloned());
                genres = g.into_iter().collect();
            }
            RadioMode::TrackRadio { artist, .. } => {
                artists = vec![artist.clone()];
            }
            RadioMode::ArtistRadio { artist } => {
                artists = vec![artist.clone()];
            }
            RadioMode::ForYou => {}
        }

        artists.retain(|a| !a.trim().is_empty());
        artists.dedup();
        genres.retain(|g| !g.trim().is_empty());
        genres.dedup();

        CatalogSeed { genres, artists }
    }

    /// Resolve additional queue items from catalog-aware fallback candidates
    /// (native playback-catalog tracks) when external matching under-fills the
    /// queue. Existing ranked `tail` candidates are preserved and re-ranked
    /// together with native candidates using the same personalization, novelty,
    /// MMR and anti-repetition pipeline.
    async fn catalog_fallback_resolve(
        &self,
        mode: &RadioMode,
        depth: u8,
        radio_cfg: &RadioConfig,
        cancel: &Arc<AtomicBool>,
        tail: Vec<crate::recommendations::ranking::RankedCandidate>,
        need: usize,
    ) -> (
        Vec<RadioTrackItem>,
        Vec<crate::recommendations::ranking::RankedCandidate>,
    ) {
        if need == 0 {
            return (Vec::new(), tail);
        }
        let seed = self.build_catalog_seed(mode);
        if seed.is_empty() {
            return (Vec::new(), tail);
        }

        let (native, stats) = catalog::discover_native_candidates(
            self.source.as_ref(),
            &seed,
            depth,
            radio_cfg.api_budget_per_generation,
            Arc::clone(cancel),
        )
        .await;

        tracing::info!(
            stages = ?stats.stages_attempted,
            native_candidates = stats.native_candidates,
            rejected = stats.rejected,
            requests = stats.requests,
            mode = mode.mode_key(),
            "catalog fallback discovery"
        );

        if cancel.load(Ordering::Acquire) || native.is_empty() {
            return (Vec::new(), tail);
        }

        let context = candidate_context(mode);
        let exclude_keys: HashSet<String> = self
            .history
            .previous_generation_keys(&context)
            .unwrap_or_default()
            .into_iter()
            .collect();
        let ranked_native = Ranker::rank_candidates(
            native,
            &self.profile,
            &self.history,
            mode,
            radio_cfg,
            24,
            &exclude_keys,
        );
        let tier_dist = ExplorationEngine::tier_distribution(depth, &self.profile);
        let mmr_lambda = ExplorationEngine::effective_mmr_lambda(radio_cfg.mmr_lambda, depth);
        let combined: Vec<crate::recommendations::ranking::RankedCandidate> =
            tail.into_iter().chain(ranked_native).collect();
        let reranked = DiversityReranker::rerank(
            combined,
            (need * 3).max(12),
            mmr_lambda,
            tier_dist,
            radio_cfg,
            radio_cfg.ranking_temperature,
            crate::db::now_epoch() as u64,
        );

        let resolved = self
            .matcher
            .resolve_batch_bounded(
                Arc::clone(&self.source),
                reranked.clone(),
                need,
                radio_cfg.match_concurrency,
                Arc::clone(cancel),
            )
            .await;

        let resolved_keys: HashSet<String> =
            resolved.iter().map(|r| r.canonical_key.clone()).collect();
        let pending: Vec<crate::recommendations::ranking::RankedCandidate> = reranked
            .into_iter()
            .filter(|r| !resolved_keys.contains(&r.candidate.canonical_key))
            .collect();

        (resolved, pending)
    }

    pub fn select_queue_index(&self, index: usize) -> Option<RadioTrackItem> {
        let item = self.queue.set_current_index(index)?;
        self.on_track_started(
            &item.track.artist,
            &item.track.title,
            Some(&item.track.id),
            item.was_unheard,
        );
        Some(item)
    }

    pub fn on_track_started(
        &self,
        artist: &str,
        title: &str,
        _provider_track_id: Option<&str>,
        was_discovery: bool,
    ) {
        let key = canonical_track_key(artist, title);
        self.profile.set_current_playing(artist, title);
        self.profile.mark_session_played(&key);
        let _ = self
            .history
            .mark_exposure_played(&key, was_discovery, now_epoch());
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_listening_session(
        &self,
        artist: &str,
        title: &str,
        provider_track_id: Option<&str>,
        recording_mbid: Option<String>,
        artist_mbid: Option<String>,
        tags: Vec<String>,
        actual_listened_ms: u64,
        duration_ms: u64,
        was_intentional_skip: bool,
        is_technical_failure: bool,
        radio_mode: Option<String>,
        discovery_tier: Option<String>,
        popularity_tier: Option<PopularityTier>,
        was_discovery: bool,
    ) -> Result<(), AppError> {
        self.record_listening_session_with_context(
            artist,
            title,
            provider_track_id,
            recording_mbid,
            artist_mbid,
            tags,
            actual_listened_ms,
            duration_ms,
            was_intentional_skip,
            is_technical_failure,
            radio_mode,
            discovery_tier,
            popularity_tier,
            was_discovery,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_listening_session_with_context(
        &self,
        artist: &str,
        title: &str,
        provider_track_id: Option<&str>,
        recording_mbid: Option<String>,
        artist_mbid: Option<String>,
        tags: Vec<String>,
        actual_listened_ms: u64,
        duration_ms: u64,
        was_intentional_skip: bool,
        is_technical_failure: bool,
        radio_mode: Option<String>,
        discovery_tier: Option<String>,
        popularity_tier: Option<PopularityTier>,
        was_discovery: bool,
        source_track: Option<&crate::sources::Track>,
        playback_id: Option<&str>,
    ) -> Result<(), AppError> {
        let accepted = self.record_intelligence_listen(
            artist,
            title,
            provider_track_id,
            &tags,
            actual_listened_ms,
            duration_ms,
            was_intentional_skip,
            is_technical_failure,
            radio_mode.as_deref(),
            source_track,
            playback_id,
        )?;

        if matches!(
            accepted,
            crate::recommendations::listening::EventAcceptResult::DuplicateIgnored
        ) {
            return Ok(());
        }

        if is_technical_failure {
            return Ok(());
        }
        let key = canonical_track_key(artist, title);
        let now = now_epoch();

        if actual_listened_ms >= 5_000 {
            self.history.record_listening_history(
                &key,
                provider_track_id,
                artist,
                title,
                actual_listened_ms,
                duration_ms,
                radio_mode.as_deref(),
                was_discovery,
                now,
            )?;
        }

        if let Some(event_type) = FeedbackProcessor::classify_listen(
            actual_listened_ms,
            duration_ms,
            was_intentional_skip,
            is_technical_failure,
        ) {
            self.feedback.process(FeedbackRequest {
                artist: artist.to_string(),
                title: title.to_string(),
                recording_mbid,
                artist_mbid,
                tags,
                event_type,
                actual_listened_ms: Some(actual_listened_ms),
                duration_ms: Some(duration_ms),
                discovery_tier,
                popularity_tier,
                is_technical_failure,
            })?;
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn submit_feedback(
        &self,
        track_id: Option<&str>,
        artist: &str,
        title: &str,
        recording_mbid: Option<String>,
        artist_mbid: Option<String>,
        tags: Vec<String>,
        event_type: FeedbackType,
        discovery_tier: Option<String>,
        popularity_tier: Option<PopularityTier>,
    ) -> Result<(ExplicitTrackState, bool), AppError> {
        self.submit_feedback_with_context(
            track_id,
            artist,
            title,
            recording_mbid,
            artist_mbid,
            tags,
            event_type,
            discovery_tier,
            popularity_tier,
            None,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn submit_feedback_with_context(
        &self,
        track_id: Option<&str>,
        artist: &str,
        title: &str,
        mut recording_mbid: Option<String>,
        mut artist_mbid: Option<String>,
        mut tags: Vec<String>,
        event_type: FeedbackType,
        discovery_tier: Option<String>,
        popularity_tier: Option<PopularityTier>,
        source_track: Option<&crate::sources::Track>,
        playback_id: Option<&str>,
    ) -> Result<(ExplicitTrackState, bool), AppError> {
        if self.has_optional_token()
            && !matches!(
                event_type,
                FeedbackType::Like
                    | FeedbackType::Unlike
                    | FeedbackType::Dislike
                    | FeedbackType::Undislike
            )
            && (tags.is_empty() || recording_mbid.is_none())
        {
            let provider = Arc::clone(&self.provider.read().expect("provider lock"));
            let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            if recording_mbid.is_none() {
                if let Ok(Some(meta)) = provider
                    .resolve_recording_mbid(artist, title, &cancel)
                    .await
                {
                    recording_mbid = meta.recording_mbid;
                    if artist_mbid.is_none() {
                        artist_mbid = meta.artist_mbid;
                    }
                    if tags.is_empty() {
                        tags = meta.tags;
                    }
                }
            }
            if tags.is_empty() {
                if let Some(ref rmbid) = recording_mbid {
                    if let Ok(metas) = provider
                        .recording_metadata_batch(std::slice::from_ref(rmbid), &cancel)
                        .await
                    {
                        if let Some(m) = metas.into_iter().next() {
                            tags = m.tags;
                            if artist_mbid.is_none() {
                                artist_mbid = m.artist_mbid;
                            }
                        }
                    }
                }
            }
        }

        self.record_intelligence_feedback(
            track_id,
            artist,
            title,
            &tags,
            event_type,
            source_track,
            playback_id,
        )?;

        let outcome = self.feedback.process(FeedbackRequest {
            artist: artist.to_string(),
            title: title.to_string(),
            recording_mbid,
            artist_mbid,
            tags,
            event_type,
            actual_listened_ms: None,
            duration_ms: None,
            discovery_tier,
            popularity_tier,
            is_technical_failure: false,
        })?;

        let mut queue_changed = false;
        if matches!(
            event_type,
            FeedbackType::Dislike | FeedbackType::LessLikeThis
        ) {
            if let Some(id) = track_id {
                queue_changed = self.queue.remove_by_track_id(id);
            }
            if event_type == FeedbackType::LessLikeThis {
                let sid = self.queue.snapshot(self.has_optional_token()).session_id;
                self.queue.drop_unplayed_tail(sid);
                queue_changed = true;
            }
        }

        Ok((outcome.explicit_state, queue_changed))
    }

    #[allow(clippy::too_many_arguments)]
    fn record_intelligence_listen(
        &self,
        artist: &str,
        title: &str,
        provider_track_id: Option<&str>,
        tags: &[String],
        actual_listened_ms: u64,
        duration_ms: u64,
        was_intentional_skip: bool,
        is_technical_failure: bool,
        radio_mode: Option<&str>,
        source_track: Option<&crate::sources::Track>,
        playback_id: Option<&str>,
    ) -> Result<crate::recommendations::listening::EventAcceptResult, AppError> {
        use crate::recommendations::listening::{
            InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
        };
        use crate::recommendations::models::TrackIdentity;
        use crate::sources::Track;

        let now = now_epoch();
        let ext_id = source_track
            .map(|t| t.id.as_str())
            .or(provider_track_id)
            .unwrap_or("unknown");
        let provider = Self::intelligence_provider(ext_id);
        let raw = Track {
            id: ext_id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            duration_ms,
            release_year: None,
            thumbnail_url: None,
            avatar_url: None,
            artist_id: None,
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: tags.to_vec(),
            tags: tags.to_vec(),
            genre_source: None,
            genre_source_level: None,
            genre_confidence: None,
            recording_mbid: None,
        };
        let mut raw = source_track.cloned().unwrap_or(raw);
        if raw.tags.is_empty() {
            raw.tags = tags.to_vec();
        }
        let track = TrackIdentity::from_source_track(&raw, provider);
        let ratio = if duration_ms > 0 {
            (actual_listened_ms as f64 / duration_ms as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let kind = if is_technical_failure
            || (was_intentional_skip && (actual_listened_ms < 5_000 || ratio < 0.15))
        {
            ListeningEventKind::Skip
        } else {
            ListeningEventKind::PlaybackEnd
        };
        let interruption = if is_technical_failure {
            InterruptionReason::NetworkError
        } else {
            InterruptionReason::None
        };
        let origin = if radio_mode.is_some() {
            PlaybackOrigin::Recommendation
        } else {
            PlaybackOrigin::ManualSearch
        };
        let event_nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let ev = RichListeningEvent {
            playback_id: playback_id.map(str::to_string),
            event_id: format!(
                "live-listen-{}-{}-{}",
                track.id.0,
                event_nonce,
                self.playback_seq.fetch_add(1, Ordering::Relaxed)
            ),
            kind,
            artists: track.artists.clone(),
            track,
            origin,
            session_id: None,
            started_at: now - (actual_listened_ms / 1000) as i64,
            ended_at: now,
            actual_listened_ms,
            duration_ms,
            completion_ratio: ratio,
            interruption,
        };
        self.dive.try_on_playback_event(ev, None, now)
    }

    fn intelligence_provider(track_id: &str) -> &str {
        crate::recommendations::models::provider_for_track_id(track_id)
    }

    #[allow(clippy::too_many_arguments)]
    fn record_intelligence_feedback(
        &self,
        track_id: Option<&str>,
        artist: &str,
        title: &str,
        tags: &[String],
        event_type: FeedbackType,
        source_track: Option<&crate::sources::Track>,
        playback_id: Option<&str>,
    ) -> Result<(), AppError> {
        use crate::recommendations::listening::{
            InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
        };
        use crate::recommendations::models::TrackIdentity;
        use crate::sources::Track;

        let kind = match event_type {
            FeedbackType::Like => ListeningEventKind::Like,
            FeedbackType::Unlike => ListeningEventKind::Unlike,
            FeedbackType::Dislike => ListeningEventKind::Dislike,
            FeedbackType::ManualReplay => ListeningEventKind::Replay,
            FeedbackType::AddToPlaylist => ListeningEventKind::AddToPlaylist,
            FeedbackType::EarlySkip => ListeningEventKind::Skip,
            FeedbackType::Listen90 | FeedbackType::Listen50 => ListeningEventKind::PlaybackEnd,
            FeedbackType::Undislike | FeedbackType::MoreLikeThis | FeedbackType::LessLikeThis => {
                return Ok(())
            }
        };
        let now = now_epoch();
        let ext_id = source_track
            .map(|t| t.id.as_str())
            .or(track_id)
            .unwrap_or("unknown");
        let provider = Self::intelligence_provider(ext_id);
        let raw = Track {
            id: ext_id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            duration_ms: 0,
            release_year: None,
            thumbnail_url: None,
            avatar_url: None,
            artist_id: None,
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: tags.to_vec(),
            tags: tags.to_vec(),
            genre_source: None,
            genre_source_level: None,
            genre_confidence: None,
            recording_mbid: None,
        };
        let mut raw = source_track.cloned().unwrap_or(raw);
        if raw.tags.is_empty() {
            raw.tags = tags.to_vec();
        }
        let track = TrackIdentity::from_source_track(&raw, provider);
        let event_nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let ev = RichListeningEvent {
            playback_id: playback_id.map(str::to_string),
            event_id: format!(
                "live-fb-{}-{:?}-{}-{}",
                track.id.0,
                kind,
                event_nonce,
                self.playback_seq.fetch_add(1, Ordering::Relaxed)
            ),
            kind,
            artists: track.artists.clone(),
            track,
            origin: PlaybackOrigin::ManualSearch,
            session_id: None,
            started_at: now,
            ended_at: now,
            actual_listened_ms: 0,
            duration_ms: 0,
            completion_ratio: 0.0,
            interruption: InterruptionReason::None,
        };
        self.dive.try_on_playback_event(ev, None, now)?;
        Ok(())
    }

    pub fn get_track_explicit_state(&self, artist: &str, title: &str) -> ExplicitTrackState {
        let key = canonical_track_key(artist, title);
        self.profile
            .get_track_pref(&key)
            .ok()
            .flatten()
            .map(|p| p.explicit_state)
            .unwrap_or(ExplicitTrackState::None)
    }

    /// Asynchronously resolve genre metadata for a single track. Never blocks
    /// playback; the frontend calls this for the current and upcoming tracks and
    /// applies the result when it arrives. Results are cached in SQLite.
    ///
    /// `track_id`, `playback_id` and `revision` identify the context that
    /// requested the lookup. They are forwarded to the Dive controller so a
    /// late result is applied only to the context it actually belongs to.
    #[allow(clippy::too_many_arguments)]
    pub async fn enrich_track(
        &self,
        artist: &str,
        title: &str,
        duration_ms: Option<u64>,
        genre_source: Option<String>,
        existing_genres: Vec<String>,
        existing_tags: Vec<String>,
        recording_mbid: Option<String>,
        track_id: Option<String>,
        playback_id: Option<String>,
        revision: Option<u64>,
    ) -> (
        ResolvedGenre,
        Option<crate::recommendations::dive::EnrichmentApplyResult>,
    ) {
        let provider = Arc::clone(&self.provider.read().expect("provider lock"));
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let resolved = self
            .enricher
            .resolve(
                provider.as_ref(),
                artist,
                title,
                duration_ms,
                genre_source.as_deref(),
                &existing_genres,
                &existing_tags,
                recording_mbid.as_deref(),
                &cancel,
            )
            .await;
        let dive_apply = if !resolved.genres.is_empty()
            && genre_source.as_deref() != Some(resolved.source.as_str())
        {
            Some(self.dive.apply_enrichment(
                &crate::recommendations::dive::EnrichmentContext {
                    track_id,
                    playback_id,
                    revision,
                },
                artist,
                title,
                &resolved,
                now_epoch(),
            ))
        } else {
            None
        };
        (resolved, dive_apply)
    }
}

/// Provider-agnostic Foundation Engine.
///
/// Orchestrates `RegisteredProvider` instances using capability flags without
/// ever calling any specific music provider's HTTP API directly.
pub struct FoundationEngine {
    providers: Vec<crate::recommendations::providers::RegisteredProvider>,
    fatigue: Box<dyn crate::recommendations::fatigue::FatiguePolicy>,
    discovery: Box<dyn crate::recommendations::discovery::DiscoveryPolicy>,
    storage: Option<crate::recommendations::storage::RecommendationStorage>,
}

impl FoundationEngine {
    pub fn new(
        providers: Vec<crate::recommendations::providers::RegisteredProvider>,
        storage: Option<crate::recommendations::storage::RecommendationStorage>,
    ) -> Self {
        Self {
            providers,
            fatigue: Box::new(crate::recommendations::fatigue::PassthroughFatiguePolicy),
            discovery: Box::new(crate::recommendations::discovery::BaselineDiscoveryPolicy),
            storage,
        }
    }

    pub async fn recommend(
        &self,
        req: &crate::recommendations::models::RecommendationRequest,
    ) -> crate::recommendations::models::RecommendationResult {
        use crate::recommendations::models::{
            CandidateSourceKind, ProviderCallDiagnostic, RecommendationCandidate,
            RecommendationResult, ScoreBreakdown, ScoredCandidate,
        };

        let _novelty_target = self.discovery.target_novelty_ratio(&req.context);
        if let Some(ref store) = self.storage {
            let _ = store.save_session_context(&req.context);
        }

        let mut all_candidates: Vec<RecommendationCandidate> = Vec::new();
        let mut diagnostics: Vec<ProviderCallDiagnostic> = Vec::new();
        let mut degraded = false;

        for provider in self.providers.iter().filter(|p| p.enabled) {
            let caps = provider.recommendations.capabilities();
            let started = std::time::Instant::now();

            let (source_kind, res) = match &req.context.mode {
                RadioMode::ForYou | RadioMode::DeepDiscovery { .. } => {
                    if !caps.personal_wave {
                        continue;
                    }
                    (
                        CandidateSourceKind::PersonalWave,
                        provider.recommendations.personal_wave(req.limit).await,
                    )
                }
                RadioMode::GenreRadio { genre } => {
                    if !caps.genre_radio {
                        continue;
                    }
                    (
                        CandidateSourceKind::GenreRadio,
                        provider.recommendations.genre_radio(genre, req.limit).await,
                    )
                }
                RadioMode::TrackRadio { track_id, .. } => {
                    if !caps.track_radio {
                        continue;
                    }
                    let seed = track_id
                        .as_deref()
                        .or_else(|| {
                            req.context
                                .seed_tracks
                                .first()
                                .and_then(|t| t.provider_track_id(provider.id))
                        })
                        .unwrap_or("");
                    (
                        CandidateSourceKind::TrackRadio,
                        provider.recommendations.track_radio(seed, req.limit).await,
                    )
                }
                RadioMode::ArtistRadio { artist } => {
                    if !caps.artist_radio {
                        continue;
                    }
                    let seed = req
                        .context
                        .seed_artists
                        .first()
                        .and_then(|a| {
                            a.external_refs
                                .iter()
                                .find(|r| r.provider == provider.id)
                                .map(|r| r.external_id.as_str())
                        })
                        .unwrap_or(artist.as_str());
                    (
                        CandidateSourceKind::ArtistRadio,
                        provider.recommendations.artist_radio(seed, req.limit).await,
                    )
                }
            };

            let latency_ms = started.elapsed().as_millis() as u64;
            match res {
                Ok(cands) => {
                    diagnostics.push(ProviderCallDiagnostic {
                        provider: provider.id.to_string(),
                        source_kind,
                        latency_ms,
                        candidate_count: cands.len(),
                        error: None,
                    });
                    all_candidates.extend(cands);
                }
                Err(err) => {
                    degraded = true;
                    diagnostics.push(ProviderCallDiagnostic {
                        provider: provider.id.to_string(),
                        source_kind,
                        latency_ms,
                        candidate_count: 0,
                        error: Some(err.to_string()),
                    });
                }
            }
        }

        let deduped = RecommendationCandidate::deduplicate(all_candidates);
        let filtered: Vec<_> = deduped
            .into_iter()
            .filter(|c| !req.exclude_track_ids.contains(&c.track.id))
            .filter(|c| !self.fatigue.is_track_fatigued(&c.track.id))
            .collect();
        let filtered = self.fatigue.filter_or_penalize(filtered);
        let filtered = self.discovery.tag_novelty(filtered);

        let scored: Vec<ScoredCandidate> = filtered
            .into_iter()
            .take(req.limit)
            .map(|candidate| ScoredCandidate {
                candidate,
                scores: ScoreBreakdown {
                    seed_similarity: None,
                    long_term_affinity: None,
                    session_affinity: None,
                    novelty: None,
                    genre_relevance: None,
                    popularity_alignment: None,
                    repetition_penalty: 0.0,
                    negative_feedback_penalty: 0.0,
                    overexposure_penalty: 0.0,
                    final_score: 0.0,
                },
            })
            .collect();

        RecommendationResult {
            request_id: req.context.session_id.clone(),
            candidates: scored,
            provider_diagnostics: diagnostics,
            degraded,
        }
    }
}

#[cfg(test)]
mod foundation_tests {
    use super::*;
    use crate::recommendations::evaluation::fixtures::{
        offline_catalog_artists, offline_catalog_tracks,
    };
    use crate::recommendations::models::{RecommendationContext, RecommendationRequest};
    use crate::recommendations::providers::mock::MockMusicProvider;
    use crate::recommendations::providers::RegisteredProvider;
    use crate::recommendations::storage::RecommendationStorage;

    #[test]
    fn mock_provider_plugs_into_foundation_engine_and_isolates_failures() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let db = Database::open_in_memory().unwrap();
        let storage = RecommendationStorage::new(db);

        let failing = Arc::new(MockMusicProvider::new(
            offline_catalog_tracks(),
            offline_catalog_artists(),
        ));
        failing.set_fail_next(true);

        let healthy = Arc::new(MockMusicProvider::new(
            offline_catalog_tracks(),
            offline_catalog_artists(),
        ));

        let engine = FoundationEngine::new(
            vec![
                RegisteredProvider {
                    id: "mock-failing",
                    enabled: true,
                    catalog: failing.clone(),
                    recommendations: failing,
                    resolver: healthy.clone(),
                },
                RegisteredProvider {
                    id: "mock",
                    enabled: true,
                    catalog: healthy.clone(),
                    recommendations: healthy.clone(),
                    resolver: healthy,
                },
            ],
            Some(storage),
        );

        let req = RecommendationRequest {
            context: RecommendationContext {
                session_id: "test-session-1".into(),
                mode: RadioMode::ForYou,
                seed_tracks: vec![],
                seed_artists: vec![],
                seed_genres: vec![],
                discovery_depth: 50,
                recent_track_ids: vec![],
                recent_artist_ids: vec![],
            },
            limit: 5,
            exclude_track_ids: Default::default(),
            allow_explicit: true,
        };

        let res = rt.block_on(engine.recommend(&req));
        assert!(res.degraded);
        assert_eq!(res.provider_diagnostics.len(), 2);
        assert_eq!(res.candidates.len(), 5);
    }

    #[test]
    fn live_record_listening_session_feeds_listening_intelligence() {
        struct NoopSource;
        #[async_trait::async_trait]
        impl MusicSource for NoopSource {
            async fn search(
                &self,
                _: &str,
                _: usize,
            ) -> Result<Vec<crate::sources::Track>, AppError> {
                Ok(vec![])
            }
            async fn resolve(&self, _: &str) -> Result<crate::sources::StreamInfo, AppError> {
                Err(AppError::Source("noop".into()))
            }
        }

        let db = Database::open_in_memory().unwrap();
        let pool = HttpPool::new().unwrap();
        let engine = RecommendationEngine::new(db, pool, Config::default(), Arc::new(NoopSource));
        engine
            .record_listening_session(
                "Cynthoni",
                "Test Track",
                Some("ym:12345"),
                None,
                None,
                vec!["breakcore".into()],
                180_000,
                190_000,
                false,
                false,
                None,
                None,
                None,
                false,
            )
            .unwrap();

        let guard = engine.intelligence().lock().unwrap();
        assert_eq!(guard.artists().artists.len(), 1);
        let artist = guard.artists().artists.values().next().unwrap();
        assert_eq!(artist.play_count, 1);
        assert!(artist.long_term_affinity > 0.0);
    }

    #[test]
    fn pipeline_unique_playback_id_dedup_and_restart_recovery_no_double_count() {
        struct NoopSource;
        #[async_trait::async_trait]
        impl MusicSource for NoopSource {
            async fn search(
                &self,
                _: &str,
                _: usize,
            ) -> Result<Vec<crate::sources::Track>, AppError> {
                Ok(vec![])
            }
            async fn resolve(&self, _: &str) -> Result<crate::sources::StreamInfo, AppError> {
                Err(AppError::Source("noop".into()))
            }
        }

        let db = Database::open_in_memory().unwrap();
        let pool = HttpPool::new().unwrap();
        let engine = RecommendationEngine::new(
            db.clone(),
            pool.clone(),
            Config::default(),
            Arc::new(NoopSource),
        );

        let pb1 = engine.begin_playback("ym:101");
        let pb2 = engine.begin_playback("ym:101");
        assert_ne!(pb1, pb2);
        assert!(!engine.dive().is_enabled());
        let track = crate::sources::Track {
            id: "ym:101".into(),
            title: "Song Y".into(),
            artist: "Artist X, Artist Z".into(),
            duration_ms: 190_000,
            release_year: Some(2024),
            thumbnail_url: None,
            avatar_url: None,
            artist_id: Some("artist-101".into()),
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: vec!["ambient".into()],
            tags: vec!["electronic".into()],
            genre_source: Some("yandex".into()),
            genre_source_level: None,
            genre_confidence: None,
            recording_mbid: None,
        };

        for _ in 0..2 {
            engine
                .record_listening_session_with_context(
                    "Artist X",
                    "Song Y",
                    Some("ym:101"),
                    None,
                    None,
                    vec!["electronic".into()],
                    180_000,
                    190_000,
                    false,
                    false,
                    None,
                    None,
                    None,
                    false,
                    Some(&track),
                    Some(&pb2),
                )
                .unwrap();
        }

        let plays_before_restart = {
            let g = engine.intelligence().lock().unwrap();
            g.artists().artists.values().next().unwrap().play_count
        };
        assert_eq!(plays_before_restart, 1);
        assert!(db.get_setting("fatigue_state_v1").unwrap().is_some());
        {
            let g = engine.intelligence().lock().unwrap();
            let snap = g.snapshot();
            let saved = &snap.events.as_ref().unwrap()[0].track;
            assert_eq!(saved.genres, vec!["ambient"]);
            assert_eq!(saved.artists.len(), 2);
            assert_eq!(saved.artists[0].id.0, "bzd:artist:yandex:artist-101");
        }

        engine
            .record_listening_session_with_context(
                "Artist X",
                "Song Y",
                Some("ym:101"),
                None,
                None,
                vec!["electronic".into()],
                180_000,
                190_000,
                false,
                false,
                None,
                None,
                None,
                false,
                Some(&track),
                Some(&pb1),
            )
            .unwrap();

        let restarted =
            RecommendationEngine::new(db, pool, Config::default(), Arc::new(NoopSource));
        let plays_after_restart = {
            let g = restarted.intelligence().lock().unwrap();
            g.artists().artists.values().next().unwrap().play_count
        };
        assert_eq!(plays_after_restart, 2);
    }
}
