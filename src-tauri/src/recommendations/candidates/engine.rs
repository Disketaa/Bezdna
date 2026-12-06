//! Candidate Engine: context-aware multi-strategy pool builder.
//!
//! Uses the three independent profiles (Long-term, Short-term, Session)
//! and provider-agnostic `RegisteredProvider` traits without calling Yandex API
//! directly and without implementing /5 ranking or fatigue algorithms.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::recommendations::candidates::cache::CandidatePoolCache;
use crate::recommendations::candidates::deduplication::{filter_and_deduplicate, FilterConfig};
use crate::recommendations::candidates::diagnostics::{
    CandidateEngineDiagnostics, SourceContribution,
};
use crate::recommendations::candidates::expansion::{
    ArtistExpander, ArtistExpansionConfig, ArtistNodeRole,
};
use crate::recommendations::candidates::pool::{CandidatePool, ProfileAffinityLink};
use crate::recommendations::candidates::scheduler::{
    run_strategies_scheduled, SchedulerConfig, SingleFlight,
};
use crate::recommendations::candidates::strategies::artist_catalog::ArtistCatalogStrategy;
use crate::recommendations::candidates::strategies::artist_radio::ArtistRadioStrategy;
use crate::recommendations::candidates::strategies::genre_radio::GenreRadioStrategy;
use crate::recommendations::candidates::strategies::new_releases::NewReleasesStrategy;
use crate::recommendations::candidates::strategies::personal_wave::PersonalWaveStrategy;
use crate::recommendations::candidates::strategies::similar_artists::SimilarArtistsStrategy;
use crate::recommendations::candidates::strategies::track_radio::TrackRadioStrategy;
use crate::recommendations::candidates::strategies::{
    CandidateStrategy, RetrievalAdaptation, StrategyContext,
};
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::listening::ListeningEventKind;
use crate::recommendations::models::{provider_for_track_id, ArtistIdentity};
use crate::recommendations::providers::RegisteredProvider;

type SimilarArtistsCache = Mutex<HashMap<(String, String), (Instant, Vec<ArtistIdentity>)>>;

struct CachedSimilarCatalog<'a> {
    inner: &'a dyn crate::recommendations::providers::CatalogProvider,
    cache: &'a SimilarArtistsCache,
    live_requests: AtomicUsize,
}

#[async_trait::async_trait]
impl crate::recommendations::providers::CatalogProvider for CachedSimilarCatalog<'_> {
    fn provider_id(&self) -> &'static str {
        self.inner.provider_id()
    }
    fn capabilities(&self) -> crate::recommendations::providers::ProviderCapabilities {
        self.inner.capabilities()
    }
    async fn search_tracks(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<
        Vec<crate::recommendations::models::TrackIdentity>,
        crate::recommendations::error::RecommendationError,
    > {
        self.inner.search_tracks(query, limit).await
    }
    async fn get_track(
        &self,
        external_track_id: &str,
    ) -> Result<
        Option<crate::recommendations::models::TrackIdentity>,
        crate::recommendations::error::RecommendationError,
    > {
        self.inner.get_track(external_track_id).await
    }
    async fn get_artist_popular(
        &self,
        external_artist_id: &str,
    ) -> Result<
        Vec<crate::recommendations::models::TrackIdentity>,
        crate::recommendations::error::RecommendationError,
    > {
        self.inner.get_artist_popular(external_artist_id).await
    }
    async fn get_artist_discography(
        &self,
        external_artist_id: &str,
    ) -> Result<
        Vec<crate::recommendations::models::TrackIdentity>,
        crate::recommendations::error::RecommendationError,
    > {
        self.inner.get_artist_discography(external_artist_id).await
    }
    async fn get_artist_discography_page(
        &self,
        external_artist_id: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<
        crate::recommendations::providers::CatalogPage<
            Vec<crate::recommendations::models::TrackIdentity>,
        >,
        crate::recommendations::error::RecommendationError,
    > {
        self.inner
            .get_artist_discography_page(external_artist_id, cursor, limit)
            .await
    }
    async fn get_similar_artists(
        &self,
        external_artist_id: &str,
    ) -> Result<Vec<ArtistIdentity>, crate::recommendations::error::RecommendationError> {
        let key = (
            self.inner.provider_id().to_string(),
            external_artist_id.to_string(),
        );
        if let Ok(mut guard) = self.cache.lock() {
            if let Some((expires_at, artists)) = guard.get(&key) {
                if *expires_at > Instant::now() {
                    return Ok(artists.clone());
                }
            }
            guard.remove(&key);
        }
        self.live_requests.fetch_add(1, Ordering::Relaxed);
        let artists = self.inner.get_similar_artists(external_artist_id).await?;
        if let Ok(mut guard) = self.cache.lock() {
            guard.insert(
                key,
                (Instant::now() + Duration::from_secs(300), artists.clone()),
            );
        }
        Ok(artists)
    }
    async fn get_new_releases(
        &self,
        limit: usize,
    ) -> Result<
        Vec<crate::recommendations::models::TrackIdentity>,
        crate::recommendations::error::RecommendationError,
    > {
        self.inner.get_new_releases(limit).await
    }
    async fn artist_monthly_listeners(
        &self,
        external_artist_id: &str,
    ) -> Result<Option<u64>, crate::recommendations::error::RecommendationError> {
        self.inner
            .artist_monthly_listeners(external_artist_id)
            .await
    }
}

pub struct CandidateEngine {
    strategies: Vec<Arc<dyn CandidateStrategy>>,
    cache: Arc<CandidatePoolCache>,
    single_flight: Arc<SingleFlight>,
    similar_artists_cache: SimilarArtistsCache,
    scheduler: SchedulerConfig,
    expansion: ArtistExpansionConfig,
}

#[derive(Debug, Clone, Default)]
pub struct CatalogRecoveryCursor {
    scope: Option<(String, String)>,
    cursor: Option<String>,
    exhausted: bool,
    cursors_by_scope: HashMap<(String, String), (Option<String>, bool)>,
}

impl CatalogRecoveryCursor {
    fn is_scope_exhausted(&self, scope: &(String, String)) -> bool {
        if self.scope.as_ref() == Some(scope) && self.exhausted {
            return true;
        }
        self.cursors_by_scope
            .get(scope)
            .is_some_and(|(_, exhausted)| *exhausted)
    }

    fn activate_scope(&mut self, scope: (String, String)) {
        if self.scope.as_ref() == Some(&scope) {
            return;
        }
        if let Some(prev) = self.scope.take() {
            self.cursors_by_scope
                .insert(prev, (self.cursor.take(), self.exhausted));
        }
        if let Some((cursor, exhausted)) = self.cursors_by_scope.get(&scope).cloned() {
            self.cursor = cursor;
            self.exhausted = exhausted;
        } else {
            self.cursor = None;
            self.exhausted = false;
        }
        self.scope = Some(scope);
    }

    fn save_current(&mut self) {
        if let Some(ref scope) = self.scope {
            self.cursors_by_scope
                .insert(scope.clone(), (self.cursor.clone(), self.exhausted));
        }
    }
}

impl CandidateEngine {
    pub fn new(scheduler: SchedulerConfig, expansion: ArtistExpansionConfig) -> Self {
        let strategies: Vec<Arc<dyn CandidateStrategy>> = vec![
            Arc::new(PersonalWaveStrategy),
            Arc::new(TrackRadioStrategy),
            Arc::new(ArtistRadioStrategy),
            Arc::new(SimilarArtistsStrategy),
            Arc::new(ArtistCatalogStrategy),
            Arc::new(GenreRadioStrategy),
            Arc::new(NewReleasesStrategy),
        ];
        Self {
            strategies,
            cache: Arc::new(CandidatePoolCache::default()),
            single_flight: Arc::new(SingleFlight::default()),
            similar_artists_cache: Mutex::new(HashMap::new()),
            scheduler,
            expansion,
        }
    }

    pub fn remaining_request_budget(&self, requests_used: usize) -> usize {
        self.scheduler.request_budget.saturating_sub(requests_used)
    }

    pub fn retrieval_request_budget(&self) -> usize {
        self.scheduler.request_budget
    }

    pub fn build_context(
        &self,
        snapshot: &UserTasteSnapshot,
        explicit_seed_track: Option<(String, String)>,
        explicit_seed_genre: Option<String>,
        session_id: String,
        now: i64,
    ) -> (
        StrategyContext,
        Vec<(ArtistIdentity, ArtistNodeRole, f64)>,
        HashSet<String>,
    ) {
        let mut seed_artists: Vec<(ArtistIdentity, ProfileAffinityLink)> = Vec::new();
        let mut expansion_seeds: Vec<(ArtistIdentity, ArtistNodeRole, f64)> = Vec::new();
        let mut known_listened_ids: HashSet<String> = HashSet::new();

        let mut ranked_artists: Vec<_> = snapshot.artists.artists.values().collect();
        // Prioritize Session -> Short-term -> Long-term signals when picking seeds
        ranked_artists.sort_by(|a, b| {
            let sa = a.session_affinity * 2.0 + a.short_term_affinity * 1.5 + a.long_term_affinity;
            let sb = b.session_affinity * 2.0 + b.short_term_affinity * 1.5 + b.long_term_affinity;
            sb.total_cmp(&sa)
        });

        for a in ranked_artists {
            known_listened_ids.insert(a.artist_id.0.clone());
            if seed_artists.len() < 4
                && (a.session_affinity > 0.0
                    || a.short_term_affinity > 0.0
                    || a.long_term_affinity > 0.0)
            {
                let via = if a.session_affinity >= a.short_term_affinity && a.session_affinity > 0.0
                {
                    "session_profile"
                } else if a.short_term_affinity >= a.long_term_affinity
                    && a.short_term_affinity > 0.0
                {
                    "short_term_profile"
                } else {
                    "long_term_profile"
                };
                let identity = ArtistIdentity {
                    id: a.artist_id.clone(),
                    name: a.display_name.clone(),
                    normalized_name: a.display_name.to_lowercase(),
                    external_refs: a.external_refs.clone(),
                };
                let link = ProfileAffinityLink {
                    long_term_affinity: a.long_term_affinity,
                    short_term_affinity: a.short_term_affinity,
                    session_affinity: a.session_affinity,
                    matched_via: via.to_string(),
                    additional_similar_artist_ids: Vec::new(),
                };
                expansion_seeds.push((
                    identity.clone(),
                    ArtistNodeRole::SeedArtist,
                    a.long_term_affinity
                        .max(a.short_term_affinity)
                        .max(a.session_affinity),
                ));
                seed_artists.push((identity, link));
            }
        }

        let mut seed_genres: Vec<(String, String)> = Vec::new();
        if let Some(g) = explicit_seed_genre {
            seed_genres.push((g, "explicit_seed".into()));
        } else {
            let mut session_genres: Vec<_> = snapshot.timescales.session.genres.iter().collect();
            session_genres.sort_by(|a, b| b.1.total_cmp(a.1));
            for (g, v) in session_genres.into_iter().take(2) {
                if *v > 0.0 {
                    seed_genres.push((g.clone(), "session_profile".into()));
                }
            }
            if seed_genres.is_empty() {
                let mut lt_genres: Vec<_> = snapshot.timescales.long_term.genres.iter().collect();
                lt_genres.sort_by(|a, b| b.1.value.total_cmp(&a.1.value));
                for (g, v) in lt_genres.into_iter().take(2) {
                    if v.value > 0.0 {
                        seed_genres.push((g.clone(), "long_term_profile".into()));
                    }
                }
            }
        }

        let seed_tracks: Vec<(String, String)> = explicit_seed_track.into_iter().collect();

        let ctx = StrategyContext {
            session_id,
            seed_tracks,
            seed_artists,
            seed_genres,
            expanded_artists: Vec::new(),
            russian_radio: false,
            now,
            adaptation: RetrievalAdaptation::default(),
        };
        (ctx, expansion_seeds, known_listened_ids)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn generate_pool(
        &self,
        provider: Arc<RegisteredProvider>,
        snapshot: &UserTasteSnapshot,
        explicit_seed_track: Option<(String, String)>,
        explicit_seed_genre: Option<String>,
        session_id: String,
        now: i64,
        cancel: &Arc<AtomicBool>,
    ) -> (CandidatePool, CandidateEngineDiagnostics) {
        self.generate_pool_with_artists(
            provider,
            snapshot,
            explicit_seed_track,
            explicit_seed_genre,
            &[],
            None,
            session_id,
            now,
            cancel,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn generate_pool_with_artists(
        &self,
        provider: Arc<RegisteredProvider>,
        snapshot: &UserTasteSnapshot,
        explicit_seed_track: Option<(String, String)>,
        explicit_seed_genre: Option<String>,
        artist_ids: &[String],
        artist_name: Option<&str>,
        session_id: String,
        now: i64,
        cancel: &Arc<AtomicBool>,
    ) -> (CandidatePool, CandidateEngineDiagnostics) {
        self.generate_pool_for_recovery(
            provider,
            snapshot,
            explicit_seed_track,
            explicit_seed_genre,
            artist_ids,
            artist_name,
            session_id,
            now,
            cancel,
            &HashSet::new(),
            false,
            &mut CatalogRecoveryCursor::default(),
            false,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn generate_pool_for_recovery(
        &self,
        provider: Arc<RegisteredProvider>,
        snapshot: &UserTasteSnapshot,
        explicit_seed_track: Option<(String, String)>,
        explicit_seed_genre: Option<String>,
        artist_ids: &[String],
        artist_name: Option<&str>,
        session_id: String,
        now: i64,
        cancel: &Arc<AtomicBool>,
        known_keys: &HashSet<String>,
        recovery: bool,
        paging: &mut CatalogRecoveryCursor,
        russian_radio: bool,
    ) -> (CandidatePool, CandidateEngineDiagnostics) {
        let adaptation = if recovery {
            RetrievalAdaptation {
                depth_level: 1,
                ..RetrievalAdaptation::default()
            }
        } else {
            RetrievalAdaptation::default()
        };
        self.generate_pool_adaptive(
            provider,
            snapshot,
            explicit_seed_track,
            explicit_seed_genre,
            artist_ids,
            artist_name,
            session_id,
            now,
            cancel,
            known_keys,
            recovery,
            paging,
            russian_radio,
            adaptation,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn generate_pool_adaptive(
        &self,
        provider: Arc<RegisteredProvider>,
        snapshot: &UserTasteSnapshot,
        explicit_seed_track: Option<(String, String)>,
        explicit_seed_genre: Option<String>,
        artist_ids: &[String],
        artist_name: Option<&str>,
        session_id: String,
        now: i64,
        cancel: &Arc<AtomicBool>,
        known_keys: &HashSet<String>,
        recovery: bool,
        paging: &mut CatalogRecoveryCursor,
        russian_radio: bool,
        adaptation: RetrievalAdaptation,
    ) -> (CandidatePool, CandidateEngineDiagnostics) {
        let (mut ctx, mut expansion_seeds, known_listened_ids) = self.build_context(
            snapshot,
            explicit_seed_track,
            explicit_seed_genre,
            session_id,
            now,
        );
        ctx.russian_radio = russian_radio;
        ctx.adaptation = adaptation;

        if ctx.adaptation.track_radio_max_seeds > 1 {
            let max_seeds = ctx.adaptation.track_radio_max_seeds;
            let mut seen_track_ids: HashSet<String> =
                ctx.seed_tracks.iter().map(|(id, _)| id.clone()).collect();
            let mut extra_tracks = Vec::new();
            let mut append_track = |track: &crate::recommendations::models::TrackIdentity| {
                if ctx.seed_tracks.len() + extra_tracks.len() >= max_seeds {
                    return;
                }
                if snapshot.explicit_dislikes.contains(&track.canonical_key) {
                    return;
                }
                let Some(ext_id) = track.provider_track_id(provider.id) else {
                    return;
                };
                let prefixed = if provider.id == "yandex" && !ext_id.starts_with("ym:") {
                    format!("ym:{ext_id}")
                } else if provider.id == "mock" && !ext_id.starts_with("mock:") {
                    format!("mock:{ext_id}")
                } else {
                    ext_id.to_string()
                };
                if provider_for_track_id(&prefixed) != provider.id && provider.id != "mock" {
                    return;
                }
                let scope_key = format!("track_radio:{prefixed}");
                if ctx.adaptation.exhausted_scopes.contains(&scope_key)
                    || !seen_track_ids.insert(prefixed.clone())
                {
                    return;
                }
                extra_tracks.push((prefixed, track.title.clone()));
            };
            if let Some(events) = &snapshot.events {
                for event in events.iter().rev() {
                    let positive = matches!(
                        event.kind,
                        ListeningEventKind::Like
                            | ListeningEventKind::Replay
                            | ListeningEventKind::ManualSelect
                    ) || (matches!(event.kind, ListeningEventKind::PlaybackEnd)
                        && event.completion_ratio >= 0.6);
                    if positive {
                        append_track(&event.track);
                    }
                }
            }
            if let Some(fav) = &snapshot.favorites_seed {
                for track in &fav.favorite_tracks {
                    append_track(track);
                }
            }
            ctx.seed_tracks.extend(extra_tracks);
        }

        let mut anchors = Vec::new();
        for id in artist_ids.iter().filter(|id| !id.trim().is_empty()) {
            let identity =
                ArtistIdentity::from_provider(provider.id, Some(id), artist_name.unwrap_or(""));
            if anchors
                .iter()
                .any(|(artist, _): &(ArtistIdentity, ProfileAffinityLink)| artist.id == identity.id)
            {
                continue;
            }
            let link = ctx
                .seed_artists
                .iter()
                .find(|(artist, _)| artist.id == identity.id)
                .map(|(_, link)| link.clone())
                .unwrap_or(ProfileAffinityLink {
                    long_term_affinity: 0.0,
                    short_term_affinity: 0.0,
                    session_affinity: 0.0,
                    matched_via: "explicit_seed".into(),
                    additional_similar_artist_ids: Vec::new(),
                });
            anchors.push((identity, link));
            if anchors.len() == 4 {
                break;
            }
        }
        if !anchors.is_empty() {
            for (identity, link) in ctx.seed_artists.drain(..) {
                if anchors.len() >= 4 {
                    break;
                }
                if !anchors.iter().any(|(artist, _)| artist.id == identity.id) {
                    anchors.push((identity, link));
                }
            }
            expansion_seeds = anchors
                .iter()
                .map(|(artist, link)| {
                    (
                        artist.clone(),
                        ArtistNodeRole::SeedArtist,
                        link.long_term_affinity
                            .max(link.short_term_affinity)
                            .max(link.session_affinity),
                    )
                })
                .collect();
            ctx.seed_artists = anchors;
        }

        let expansion_cfg = match ctx.adaptation.depth_level {
            0 => ArtistExpansionConfig {
                max_depth: self.expansion.max_depth,
                max_requests: self.expansion.max_requests,
                max_artists_total: self.expansion.max_artists_total,
            },
            1 => ArtistExpansionConfig {
                max_depth: self.expansion.max_depth,
                max_requests: self.expansion.max_requests.min(6),
                max_artists_total: self.expansion.max_artists_total.max(32),
            },
            _ => ArtistExpansionConfig {
                max_depth: 2,
                max_requests: self.expansion.max_requests.min(4),
                max_artists_total: self.expansion.max_artists_total.max(36),
            },
        };

        let expansion_reqs =
            if provider.catalog.capabilities().similar_artists && !expansion_seeds.is_empty() {
                let cached_catalog = CachedSimilarCatalog {
                    inner: provider.catalog.as_ref(),
                    cache: &self.similar_artists_cache,
                    live_requests: AtomicUsize::new(0),
                };
                let (expanded, _) = ArtistExpander::expand(
                    &cached_catalog,
                    expansion_seeds,
                    &known_listened_ids,
                    &expansion_cfg,
                )
                .await;
                ctx.expanded_artists = expanded;
                cached_catalog.live_requests.load(Ordering::Relaxed)
            } else {
                0
            };

        if cancel.load(Ordering::Acquire) {
            return (
                CandidatePool {
                    items: Vec::new(),
                    target_size: self.scheduler.target_pool_size,
                    created_at: now,
                },
                CandidateEngineDiagnostics::default(),
            );
        }

        /* A wider retrieval window can expose the tail of a provider response
        before known candidates are removed. It does not alter ranking weights. */
        let mut scheduler = self.scheduler.clone();
        if ctx.adaptation.depth_level >= 2 {
            scheduler.target_pool_size = scheduler.target_pool_size.saturating_mul(5);
        } else if recovery || ctx.adaptation.depth_level >= 1 {
            scheduler.target_pool_size = scheduler.target_pool_size.saturating_mul(2);
        }
        let ctx = Arc::new(ctx);
        let (mut raw, mut contributions, degraded) = run_strategies_scheduled(
            &self.strategies,
            Arc::clone(&provider),
            Arc::clone(&ctx),
            Arc::clone(&self.cache),
            Arc::clone(&self.single_flight),
            &scheduler,
            cancel,
            Arc::new(known_keys.clone()),
            Arc::new(snapshot.explicit_dislikes.clone()),
            recovery,
        )
        .await;

        /* Providers may opt into opaque artist-catalog cursors. When the primary
        artist is exhausted or diversity-constrained, rotate through unexhausted
        seed and expanded artists while preserving per-artist cursors. */
        if recovery && provider.catalog.capabilities().artist_discography {
            let mut paging_artists: Vec<(ArtistIdentity, ProfileAffinityLink)> = Vec::new();
            let mut seen_scopes = HashSet::new();
            let mut push_paging_artist = |artist: &ArtistIdentity, link: ProfileAffinityLink| {
                let Some(reference) = artist
                    .external_refs
                    .iter()
                    .find(|reference| reference.provider == provider.id)
                else {
                    return;
                };
                let scope = (provider.id.to_string(), reference.external_id.clone());
                if ctx
                    .adaptation
                    .exhausted_scopes
                    .contains(&format!("artist_catalog_page:{}", reference.external_id))
                    || paging.is_scope_exhausted(&scope)
                    || !seen_scopes.insert(scope)
                {
                    return;
                }
                paging_artists.push((artist.clone(), link));
            };
            if ctx.adaptation.prefer_diverse_artists {
                for node in ctx
                    .expanded_artists
                    .iter()
                    .filter(|n| !matches!(n.role, ArtistNodeRole::SeedArtist))
                {
                    push_paging_artist(
                        &node.identity,
                        ProfileAffinityLink {
                            long_term_affinity: node.artist_affinity,
                            short_term_affinity: 0.0,
                            session_affinity: 0.0,
                            matched_via: "similar_artists".into(),
                            additional_similar_artist_ids: Vec::new(),
                        },
                    );
                }
            }
            for (artist, link) in &ctx.seed_artists {
                push_paging_artist(artist, link.clone());
            }
            if !ctx.adaptation.prefer_diverse_artists && ctx.adaptation.depth_level >= 1 {
                for node in ctx
                    .expanded_artists
                    .iter()
                    .filter(|n| !matches!(n.role, ArtistNodeRole::SeedArtist))
                {
                    push_paging_artist(
                        &node.identity,
                        ProfileAffinityLink {
                            long_term_affinity: node.artist_affinity,
                            short_term_affinity: 0.0,
                            session_affinity: 0.0,
                            matched_via: "similar_artists".into(),
                            additional_similar_artist_ids: Vec::new(),
                        },
                    );
                }
            }

            let strategy = ArtistCatalogStrategy;
            let page_size = (scheduler.target_pool_size / 10).clamp(1, 50);
            let max_pages = ctx.adaptation.catalog_max_pages.max(1);
            let mut pages_fetched = 0usize;

            let mut stop_paging = false;
            for (artist, link) in paging_artists {
                if pages_fetched >= max_pages || stop_paging || cancel.load(Ordering::Acquire) {
                    break;
                }
                let ext_id = artist
                    .external_refs
                    .iter()
                    .find(|reference| reference.provider == provider.id)
                    .map(|r| r.external_id.clone())
                    .unwrap_or_default();
                let scope = (provider.id.to_string(), ext_id.clone());
                paging.activate_scope(scope);
                let mut cursors = HashSet::new();
                if let Some(cursor) = &paging.cursor {
                    cursors.insert(cursor.clone());
                }
                while pages_fetched < max_pages && !paging.exhausted {
                    if cancel.load(Ordering::Acquire) {
                        break;
                    }
                    pages_fetched += 1;
                    let started = std::time::Instant::now();
                    match strategy
                        .execute_recovery_page_for_artist(
                            &provider,
                            &artist,
                            &link,
                            ctx.now,
                            paging.cursor.as_deref(),
                            page_size,
                        )
                        .await
                    {
                        Ok(crate::recommendations::providers::CatalogPage::Unsupported) => {
                            paging.exhausted = true;
                            paging.save_current();
                            break;
                        }
                        Ok(crate::recommendations::providers::CatalogPage::Page {
                            items,
                            next_cursor,
                        }) => {
                            let mut seen = HashSet::new();
                            let mut novel = HashSet::new();
                            let mut eligible = HashSet::new();
                            let mut novel_eligible = HashSet::new();
                            for item in &items.candidates {
                                let key = &item.track.canonical_key;
                                if key.trim().is_empty() {
                                    continue;
                                }
                                if known_keys.contains(key) {
                                    seen.insert(key.clone());
                                } else {
                                    novel.insert(key.clone());
                                }
                                if item.playable
                                    && !item.track.id.0.trim().is_empty()
                                    && !item.track.external_refs.is_empty()
                                    && !snapshot.explicit_dislikes.contains(key)
                                {
                                    eligible.insert(key.clone());
                                    if !known_keys.contains(key) {
                                        novel_eligible.insert(key.clone());
                                    }
                                }
                            }
                            let mut exhausted_scopes = Vec::new();
                            let exhausted_now = match next_cursor {
                                Some(ref next) if cursors.insert(next.clone()) => {
                                    paging.cursor = Some(next.clone());
                                    false
                                }
                                _ => {
                                    paging.exhausted = true;
                                    if novel_eligible.is_empty() {
                                        exhausted_scopes
                                            .push(format!("artist_catalog_page:{ext_id}"));
                                    }
                                    true
                                }
                            };
                            paging.save_current();
                            contributions.push(SourceContribution {
                                strategy: "artist_catalog_page".into(),
                                quota_share: 0.10,
                                target_count: page_size,
                                raw_count: items.candidates.len(),
                                seen_count: seen.len(),
                                novel_count: novel.len(),
                                eligible_count: eligible.len(),
                                novel_eligible_count: novel_eligible.len(),
                                latency_ms: started.elapsed().as_millis() as u64,
                                api_requests: items.api_requests,
                                cache_hit: false,
                                cache_refresh: false,
                                exhausted_scopes,
                                error: None,
                            });
                            raw.extend(
                                items
                                    .candidates
                                    .into_iter()
                                    .filter(|item| !known_keys.contains(&item.track.canonical_key)),
                            );
                            if exhausted_now {
                                break;
                            }
                        }
                        Err(error) => {
                            let fatal = matches!(
                                error,
                                crate::recommendations::error::RecommendationError::Cancelled
                                    | crate::recommendations::error::RecommendationError::CallCancelled
                                    | crate::recommendations::error::RecommendationError::CallBudgetExhausted
                                    | crate::recommendations::error::RecommendationError::RateLimited { .. }
                                    | crate::recommendations::error::RecommendationError::AuthRequired { .. }
                            );
                            contributions.push(SourceContribution {
                                strategy: "artist_catalog_page".into(),
                                quota_share: 0.10,
                                target_count: page_size,
                                raw_count: 0,
                                seen_count: 0,
                                novel_count: 0,
                                eligible_count: 0,
                                novel_eligible_count: 0,
                                latency_ms: started.elapsed().as_millis() as u64,
                                api_requests: 1,
                                cache_hit: false,
                                cache_refresh: false,
                                exhausted_scopes: Vec::new(),
                                error: Some(error.to_string()),
                            });
                            if fatal {
                                stop_paging = true;
                            }
                            break;
                        }
                    }
                }
            }
        }

        let filter_cfg = FilterConfig {
            blocked_track_keys: snapshot.explicit_dislikes.clone(),
        };
        let (items, filter_stats) = filter_and_deduplicate(raw, &filter_cfg);

        let unique_artists: HashSet<String> = items
            .iter()
            .filter_map(|c| c.track.primary_artist_id().map(|id| id.0.clone()))
            .collect();
        let (cache_hits, cache_misses) = self.cache.counts();
        let strat_reqs: usize = contributions.iter().map(|c| c.api_requests).sum();

        let dup_before = if filter_stats.raw_count > 0 {
            filter_stats.removed_duplicates as f64 / filter_stats.raw_count as f64
        } else {
            0.0
        };

        let diag = CandidateEngineDiagnostics {
            pool_size: items.len(),
            raw_count: filter_stats.raw_count,
            unique_track_count: items.len(),
            unique_artist_count: unique_artists.len(),
            duplicate_rate_before: dup_before,
            duplicate_rate_after: 0.0,
            source_overlap_count: filter_stats.overlap_count,
            total_api_requests: expansion_reqs + strat_reqs,
            cache_hits,
            cache_misses,
            degraded,
            contributions,
        };

        let pool = CandidatePool {
            items,
            target_size: self.scheduler.target_pool_size,
            created_at: now,
        };
        (pool, diag)
    }

    /** Incrementally merges newly fetched candidates into an existing pool
    without full regeneration. */
    pub fn refresh_pool_incremental(
        existing: CandidatePool,
        incoming: CandidatePool,
        blocked_keys: &HashSet<String>,
    ) -> CandidatePool {
        let mut combined = existing.items;
        combined.extend(incoming.items);
        let (deduped, _) = filter_and_deduplicate(
            combined,
            &FilterConfig {
                blocked_track_keys: blocked_keys.clone(),
            },
        );
        CandidatePool {
            items: deduped,
            target_size: existing.target_size,
            created_at: incoming.created_at,
        }
    }
}

impl Default for CandidateEngine {
    fn default() -> Self {
        Self::new(SchedulerConfig::default(), ArtistExpansionConfig::default())
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
    use crate::recommendations::intelligence::ListeningIntelligenceEngine;
    use crate::recommendations::models::{BezdnaTrackId, ExternalRef};
    use crate::recommendations::providers::mock::MockMusicProvider;

    #[tokio::test]
    async fn recovery_advances_opaque_cursor_across_generations() {
        let template = offline_catalog_tracks().into_iter().next().unwrap();
        let tracks: Vec<_> = (0..10)
            .map(|i| {
                let mut track = template.clone();
                track.id = BezdnaTrackId(format!("mock:page-{i}"));
                track.canonical_key = format!("page-{i}");
                track.external_refs = vec![ExternalRef::new("mock", format!("page-{i}"))];
                track
            })
            .collect();
        let mut mock = MockMusicProvider::new(tracks, vec![]);
        mock.capabilities = crate::recommendations::providers::ProviderCapabilities {
            artist_discography: true,
            ..Default::default()
        };
        let mock = Arc::new(mock);
        let provider = Arc::new(RegisteredProvider {
            id: "mock",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        });
        let snapshot = ListeningIntelligenceEngine::new(Default::default()).snapshot();
        let engine = CandidateEngine::new(
            SchedulerConfig {
                target_pool_size: 5,
                ..Default::default()
            },
            Default::default(),
        );
        let known: HashSet<_> = (0..6).map(|i| format!("page-{i}")).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut cursor = CatalogRecoveryCursor::default();
        for expected in ["3", "6"] {
            let (_, _) = engine
                .generate_pool_for_recovery(
                    provider.clone(),
                    &snapshot,
                    None,
                    None,
                    &["a1".into()],
                    None,
                    "session".into(),
                    1,
                    &cancel,
                    &known,
                    true,
                    &mut cursor,
                    false,
                )
                .await;
            assert_eq!(cursor.cursor.as_deref(), Some(expected));
        }
        let (pool, diagnostics) = engine
            .generate_pool_for_recovery(
                provider,
                &snapshot,
                None,
                None,
                &["a1".into()],
                None,
                "session".into(),
                1,
                &cancel,
                &known,
                true,
                &mut cursor,
                false,
            )
            .await;
        assert!(pool
            .items
            .iter()
            .any(|item| item.track.canonical_key == "page-6"));
        assert!(diagnostics
            .contributions
            .iter()
            .any(|item| item.strategy == "artist_catalog_page" && item.novel_eligible_count > 0));
    }
}
