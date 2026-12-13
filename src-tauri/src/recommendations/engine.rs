use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};

use serde::Serialize;

use crate::config::Config;
use crate::db::{now_epoch, Database};
use crate::error::AppError;
use crate::http_pool::HttpPool;
use crate::recommendations::cache::ResponseCache;
use crate::recommendations::enrich::{GenreEnricher, ResolvedGenre};
use crate::recommendations::feedback::{FeedbackProcessor, FeedbackRequest};
use crate::recommendations::history::HistoryStore;
use crate::recommendations::listenbrainz::ListenBrainzClient;
use crate::recommendations::profile::{ExplicitTrackState, TasteProfileStore};
use crate::recommendations::types::{
    canonical_track_key, FeedbackType, PopularityTier, RecommendationProvider,
};
use crate::sources::MusicSource;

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
    enricher: GenreEnricher,
    intelligence:
        Arc<std::sync::Mutex<crate::recommendations::intelligence::ListeningIntelligenceEngine>>,
    playback_seq: Arc<std::sync::atomic::AtomicU64>,
    dive: crate::recommendations::dive::DiveController,
}

impl RecommendationEngine {
    pub fn new(
        db: Database,
        pool: HttpPool,
        config: Config,
        _source: Arc<dyn MusicSource>,
    ) -> Self {
        let _saved_depth = db
            .get_setting("discovery_depth")
            .ok()
            .flatten()
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(config.radio.default_discovery_depth)
            .min(100);

        let token = config.listenbrainz_token();
        let cache = ResponseCache::new(db.clone(), config.listenbrainz.cache_ttl_secs);
        let prune_cache = cache.clone();
        pool.runtime().spawn_blocking(move || {
            let _ = prune_cache.prune_expired();
        });
        let lb: Arc<dyn RecommendationProvider> = Arc::new(ListenBrainzClient::new(
            &pool,
            config.listenbrainz.clone(),
            token,
            cache.clone(),
        ));

        let profile = TasteProfileStore::new(db.clone(), config.radio.clone());
        let history = HistoryStore::new(db.clone());
        let feedback = FeedbackProcessor::new(profile.clone(), config.radio.feedback.clone());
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
        Self {
            db,
            pool,
            config: Arc::new(RwLock::new(config)),
            cache,
            provider: Arc::new(RwLock::new(lb)),
            profile,
            history,
            feedback,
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
        provider: Arc<dyn RecommendationProvider>,
    ) -> Self {
        let cache = ResponseCache::new(db.clone(), config.listenbrainz.cache_ttl_secs);
        let profile = TasteProfileStore::new(db.clone(), config.radio.clone());
        let history = HistoryStore::new(db.clone());
        let feedback = FeedbackProcessor::new(profile.clone(), config.radio.feedback.clone());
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
        Self {
            db,
            pool,
            config: Arc::new(RwLock::new(config)),
            cache,
            provider: Arc::new(RwLock::new(provider)),
            profile,
            history,
            feedback,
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
        Ok(clamped)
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
            if let Some(_id) = track_id {}
            if event_type == FeedbackType::LessLikeThis {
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

#[cfg(test)]
mod tests {
    use super::*;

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
