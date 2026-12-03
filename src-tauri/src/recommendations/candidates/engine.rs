//! Candidate Engine: context-aware multi-strategy pool builder.
//!
//! Uses the three independent profiles (Long-term, Short-term, Session)
//! and provider-agnostic `RegisteredProvider` traits without calling Yandex API
//! directly and without implementing /5 ranking or fatigue algorithms.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::recommendations::candidates::cache::CandidatePoolCache;
use crate::recommendations::candidates::deduplication::{filter_and_deduplicate, FilterConfig};
use crate::recommendations::candidates::diagnostics::CandidateEngineDiagnostics;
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
use crate::recommendations::candidates::strategies::{CandidateStrategy, StrategyContext};
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::models::ArtistIdentity;
use crate::recommendations::providers::RegisteredProvider;

pub struct CandidateEngine {
    strategies: Vec<Arc<dyn CandidateStrategy>>,
    cache: Arc<CandidatePoolCache>,
    single_flight: Arc<SingleFlight>,
    scheduler: SchedulerConfig,
    expansion: ArtistExpansionConfig,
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
            scheduler,
            expansion,
        }
    }

    pub fn remaining_request_budget(&self, requests_used: usize) -> usize {
        self.scheduler.request_budget.saturating_sub(requests_used)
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
            now,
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
        let (mut ctx, mut expansion_seeds, known_listened_ids) = self.build_context(
            snapshot,
            explicit_seed_track,
            explicit_seed_genre,
            session_id,
            now,
        );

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

        let expansion_reqs =
            if provider.catalog.capabilities().similar_artists && !expansion_seeds.is_empty() {
                let (expanded, reqs) = ArtistExpander::expand(
                    provider.catalog.as_ref(),
                    expansion_seeds,
                    &known_listened_ids,
                    &self.expansion,
                )
                .await;
                ctx.expanded_artists = expanded;
                reqs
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

        let (raw, contributions, degraded) = run_strategies_scheduled(
            &self.strategies,
            provider,
            Arc::new(ctx),
            Arc::clone(&self.cache),
            Arc::clone(&self.single_flight),
            &self.scheduler,
            cancel,
        )
        .await;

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

    /// Incrementally merges newly fetched candidates into an existing pool
    /// without full regeneration.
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
