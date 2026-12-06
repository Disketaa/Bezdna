/*! Modular Candidate Strategies for Candidate Engine. */

pub mod artist_catalog;
pub mod artist_radio;
pub mod genre_radio;
pub mod new_releases;
pub mod personal_wave;
pub mod similar_artists;
pub mod track_radio;

use async_trait::async_trait;

use crate::recommendations::candidates::expansion::ExpandedArtist;
use crate::recommendations::candidates::pool::{PooledCandidate, ProfileAffinityLink};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::models::{
    ArtistIdentity, CandidateOrigin, CandidateSourceKind, RecommendationCandidate, TrackIdentity,
};
use crate::recommendations::providers::{
    ProviderCapabilities, RecommendationCandidateProvider, RegisteredProvider,
};

#[derive(Debug, Clone)]
pub struct RetrievalAdaptation {
    pub depth_level: u8,
    pub track_radio_max_seeds: usize,
    pub artist_radio_max_seeds: usize,
    pub similar_artists_max_requests: usize,
    pub catalog_max_pages: usize,
    pub prefer_diverse_artists: bool,
    pub exhausted_scopes: std::collections::HashSet<String>,
}

impl Default for RetrievalAdaptation {
    fn default() -> Self {
        Self {
            depth_level: 0,
            track_radio_max_seeds: 1,
            artist_radio_max_seeds: 2,
            similar_artists_max_requests: 4,
            catalog_max_pages: 3,
            prefer_diverse_artists: false,
            exhausted_scopes: std::collections::HashSet::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct StrategyContext {
    pub session_id: String,
    // Pairs of provider track ID and display label.
    pub seed_tracks: Vec<(String, String)>,
    pub seed_artists: Vec<(ArtistIdentity, ProfileAffinityLink)>,
    // Pairs of genre and match provenance.
    pub seed_genres: Vec<(String, String)>,
    pub expanded_artists: Vec<ExpandedArtist>,
    pub russian_radio: bool,
    pub now: i64,
    pub adaptation: RetrievalAdaptation,
}

fn artist_seed_cache_key(seeds: &[(ArtistIdentity, ProfileAffinityLink)]) -> Option<String> {
    if seeds.is_empty() {
        return None;
    }
    let inputs: Vec<_> = seeds
        .iter()
        .map(|(artist, link)| {
            (
                artist,
                link.long_term_affinity.to_bits(),
                link.short_term_affinity.to_bits(),
                link.session_affinity.to_bits(),
                &link.matched_via,
            )
        })
        .collect();
    serde_json::to_string(&inputs).ok()
}

pub struct StrategyOutput {
    pub candidates: Vec<PooledCandidate>,
    pub api_requests: usize,
    pub error: Option<String>,
}

#[derive(Clone, Copy)]
enum RadioSeed<'a> {
    Track(&'a str),
    Artist(&'a str),
}

/** Each attempt is a separate trait call so the recovery budget admits it independently. */
async fn constrained_radio_with_fallback(
    provider: &dyn RecommendationCandidateProvider,
    seed: RadioSeed<'_>,
    limit: usize,
) -> (Vec<RecommendationCandidate>, usize, Option<String>, bool) {
    let mut requests = 0;
    let reason = if provider.supports_russian_radio() {
        let result = match seed {
            RadioSeed::Track(id) => provider.russian_track_radio(id, limit).await,
            RadioSeed::Artist(id) => provider.russian_artist_radio(id, limit).await,
        };
        if !matches!(
            result,
            Err(RecommendationError::CallBudgetExhausted | RecommendationError::CallCancelled)
        ) {
            requests += 1;
        }
        match result {
            Ok(items) if !items.is_empty() => return (items, requests, None, false),
            Ok(_) => "constrained radio returned no candidates".to_string(),
            Err(
                error @ (RecommendationError::Cancelled
                | RecommendationError::CallCancelled
                | RecommendationError::CallBudgetExhausted
                | RecommendationError::RateLimited { .. }
                | RecommendationError::AuthRequired { .. }),
            ) => {
                return (Vec::new(), requests, Some(error.to_string()), true);
            }
            Err(error) => format!("constrained radio failed: {error}"),
        }
    } else {
        "constrained radio unsupported".to_string()
    };
    let result = match seed {
        RadioSeed::Track(id) => provider.track_radio(id, limit).await,
        RadioSeed::Artist(id) => provider.artist_radio(id, limit).await,
    };
    if !matches!(
        result,
        Err(RecommendationError::CallBudgetExhausted | RecommendationError::CallCancelled)
    ) {
        requests += 1;
    }
    match result {
        Ok(items) => (
            items,
            requests,
            Some(format!("{reason}; used unconstrained fallback")),
            false,
        ),
        Err(error) => {
            let stop = matches!(
                error,
                RecommendationError::Cancelled
                    | RecommendationError::CallCancelled
                    | RecommendationError::CallBudgetExhausted
            );
            (
                Vec::new(),
                requests,
                Some(format!("{reason}; fallback failed: {error}")),
                stop,
            )
        }
    }
}

#[async_trait]
pub trait CandidateStrategy: Send + Sync {
    fn name(&self) -> &'static str;
    fn default_share(&self) -> f64;
    fn is_supported(&self, caps: &ProviderCapabilities) -> bool;
    fn cache_key(&self, ctx: &StrategyContext) -> Option<String>;
    fn cacheable(&self, _ctx: &StrategyContext, output: &StrategyOutput) -> bool {
        output.error.is_none()
    }

    /** Scopes targeted by this strategy call (used to detect and skip exhausted sets). */
    fn target_scopes(&self, _ctx: &StrategyContext, _provider_id: &str) -> Vec<String> {
        Vec::new()
    }

    /** True when all available scopes for this strategy are already marked exhausted. */
    fn all_scopes_exhausted(&self, _ctx: &StrategyContext, _provider_id: &str) -> bool {
        false
    }

    async fn execute(
        &self,
        provider: &RegisteredProvider,
        ctx: &StrategyContext,
        limit: usize,
    ) -> Result<StrategyOutput, RecommendationError>;
}

pub async fn join_up_to_4<F, T>(futs: Vec<F>) -> Vec<T>
where
    F: std::future::Future<Output = T>,
{
    let mut out = Vec::with_capacity(futs.len());
    let mut iter = futs.into_iter();
    loop {
        match (iter.next(), iter.next(), iter.next(), iter.next()) {
            (Some(a), Some(b), Some(c), Some(d)) => {
                let (ra, rb, rc, rd) = tokio::join!(a, b, c, d);
                out.extend([ra, rb, rc, rd]);
            }
            (Some(a), Some(b), Some(c), None) => {
                let (ra, rb, rc) = tokio::join!(a, b, c);
                out.extend([ra, rb, rc]);
                break;
            }
            (Some(a), Some(b), None, None) => {
                let (ra, rb) = tokio::join!(a, b);
                out.extend([ra, rb]);
                break;
            }
            (Some(a), None, None, None) => {
                out.push(a.await);
                break;
            }
            _ => break,
        }
    }
    out
}

pub fn wrap_candidates(
    raw: Vec<RecommendationCandidate>,
    seed_label: Option<String>,
    profile_link: Option<ProfileAffinityLink>,
    now: i64,
) -> Vec<PooledCandidate> {
    raw.into_iter()
        .enumerate()
        .map(|(rank, c)| PooledCandidate {
            track: c.track,
            primary_origin: c.origin.clone(),
            all_origins: std::iter::once(c.origin).chain(c.extra_origins).collect(),
            seed_label: seed_label.clone(),
            fetched_at: now,
            source_rank: rank,
            profile_link: profile_link.clone(),
            playable: c.playable,
            cache_hit: false,
        })
        .collect()
}

pub fn wrap_tracks(
    tracks: Vec<TrackIdentity>,
    provider_id: &str,
    source_kind: CandidateSourceKind,
    seed_ref: Option<String>,
    seed_label: Option<String>,
    profile_link: Option<ProfileAffinityLink>,
    now: i64,
) -> Vec<PooledCandidate> {
    tracks
        .into_iter()
        .enumerate()
        .map(|(rank, track)| {
            let origin = CandidateOrigin {
                provider: provider_id.to_string(),
                source_kind,
                station_id: None,
                seed_ref: seed_ref.clone(),
                raw_score: None,
                requested_language_constraint: None,
            };
            PooledCandidate {
                track,
                primary_origin: origin.clone(),
                all_origins: vec![origin],
                seed_label: seed_label.clone(),
                fetched_at: now,
                source_rank: rank,
                profile_link: profile_link.clone(),
                playable: true,
                cache_hit: false,
            }
        })
        .collect()
}

#[cfg(test)]
mod radio_fallback_tests {
    use super::*;
    use crate::recommendations::candidates::budget::with_provider_call_budget;
    use crate::recommendations::candidates::cache::CandidatePoolCache;
    use crate::recommendations::candidates::scheduler::{
        run_strategies_scheduled, SchedulerConfig, SingleFlight,
    };
    use crate::recommendations::candidates::strategies::artist_radio::ArtistRadioStrategy;
    use crate::recommendations::candidates::strategies::track_radio::TrackRadioStrategy;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
    use crate::recommendations::providers::{make_candidate, mock::MockMusicProvider};
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    #[derive(Clone, Copy)]
    enum Mode {
        Unsupported,
        Empty,
        Error,
        Success,
        Cancel,
        FallbackError,
        SlowFallback,
    }
    struct Radio {
        mode: Mode,
        constrained: AtomicUsize,
        fallback: AtomicUsize,
        cancel: Arc<AtomicBool>,
    }
    impl Radio {
        fn item(&self) -> Vec<RecommendationCandidate> {
            vec![make_candidate(
                offline_catalog_tracks().remove(0),
                "mock",
                CandidateSourceKind::TrackRadio,
                None,
                None,
                true,
            )]
        }
        fn constrained(&self) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.constrained.fetch_add(1, Ordering::SeqCst);
            match self.mode {
                Mode::Success => {
                    let mut items = self.item();
                    items[0].origin.requested_language_constraint =
                        Some(crate::recommendations::models::RetrievalLanguageConstraint::Russian);
                    Ok(items)
                }
                Mode::Empty | Mode::SlowFallback => Ok(vec![]),
                Mode::Cancel => {
                    self.cancel.store(true, Ordering::Release);
                    Ok(vec![])
                }
                _ => Err(RecommendationError::ProviderUnavailable {
                    provider: "mock".into(),
                    message: "failure".into(),
                }),
            }
        }
        fn fallback(&self) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.fallback.fetch_add(1, Ordering::SeqCst);
            if matches!(self.mode, Mode::FallbackError) {
                Err(RecommendationError::ProviderUnavailable {
                    provider: "mock".into(),
                    message: "fallback failure".into(),
                })
            } else {
                Ok(self.item())
            }
        }
    }
    #[async_trait]
    impl RecommendationCandidateProvider for Radio {
        fn provider_id(&self) -> &'static str {
            "mock"
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                track_radio: true,
                artist_radio: true,
                ..Default::default()
            }
        }
        fn supports_russian_radio(&self) -> bool {
            !matches!(self.mode, Mode::Unsupported)
        }
        async fn russian_track_radio(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.constrained()
        }
        async fn russian_artist_radio(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            self.constrained()
        }
        async fn track_radio(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            if matches!(self.mode, Mode::SlowFallback) {
                std::future::pending::<()>().await;
            }
            self.fallback()
        }
        async fn artist_radio(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            if matches!(self.mode, Mode::SlowFallback) {
                std::future::pending::<()>().await;
            }
            self.fallback()
        }
        async fn personal_wave(
            &self,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            unreachable!()
        }
        async fn genre_radio(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            unreachable!()
        }
    }
    fn setup(
        mode: Mode,
        limit: usize,
    ) -> (
        Arc<RegisteredProvider>,
        Arc<Radio>,
        Arc<crate::recommendations::candidates::budget::ProviderCallBudget>,
        Arc<AtomicBool>,
        StrategyContext,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        let radio = Arc::new(Radio {
            mode,
            constrained: AtomicUsize::new(0),
            fallback: AtomicUsize::new(0),
            cancel: cancel.clone(),
        });
        let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
        let provider = RegisteredProvider {
            id: "mock",
            enabled: true,
            catalog: mock.clone(),
            recommendations: radio.clone(),
            resolver: mock,
        };
        let (provider, budget) = with_provider_call_budget(provider, limit, cancel.clone());
        let ctx = StrategyContext {
            session_id: "test".into(),
            seed_tracks: vec![("mock:1".into(), "track".into())],
            seed_artists: vec![(
                ArtistIdentity::from_provider("mock", Some("a1"), "artist"),
                ProfileAffinityLink {
                    long_term_affinity: 0.0,
                    short_term_affinity: 0.0,
                    session_affinity: 0.0,
                    matched_via: "explicit_seed".into(),
                    additional_similar_artist_ids: vec![],
                },
            )],
            seed_genres: vec![],
            expanded_artists: vec![],
            russian_radio: true,
            now: 1,
            adaptation: RetrievalAdaptation::default(),
        };
        (Arc::new(provider), radio, budget, cancel, ctx)
    }

    #[tokio::test]
    async fn both_radios_fallback_once_and_account_for_admitted_calls() {
        for strategy in [
            &TrackRadioStrategy as &dyn CandidateStrategy,
            &ArtistRadioStrategy,
        ] {
            for (mode, expected_constrained, expected_fallback) in [
                (Mode::Unsupported, 0, 1),
                (Mode::Empty, 1, 1),
                (Mode::Error, 1, 1),
                (Mode::Success, 1, 0),
            ] {
                let (provider, radio, budget, _, ctx) = setup(mode, 2);
                let output = strategy.execute(&provider, &ctx, 10).await.unwrap();
                assert_eq!(output.candidates.len(), 1);
                let expected = if expected_fallback == 0 {
                    Some(crate::recommendations::models::RetrievalLanguageConstraint::Russian)
                } else {
                    None
                };
                assert_eq!(
                    output.candidates[0]
                        .primary_origin
                        .requested_language_constraint,
                    expected
                );
                let cache = CandidatePoolCache::default();
                cache.put("provenance".into(), output.candidates.clone());
                assert_eq!(
                    cache.get("provenance").unwrap()[0]
                        .primary_origin
                        .requested_language_constraint,
                    expected
                );
                assert_eq!(
                    radio.constrained.load(Ordering::SeqCst),
                    expected_constrained
                );
                assert_eq!(radio.fallback.load(Ordering::SeqCst), expected_fallback);
                assert_eq!(output.api_requests, budget.count());
                assert_eq!(output.error.is_some(), expected_fallback == 1);
                assert_eq!(strategy.cacheable(&ctx, &output), expected_fallback == 0);
            }
        }
    }

    #[tokio::test]
    async fn both_radios_stop_fallback_on_budget_and_cancellation() {
        for strategy in [
            &TrackRadioStrategy as &dyn CandidateStrategy,
            &ArtistRadioStrategy,
        ] {
            for (mode, limit) in [(Mode::Empty, 1), (Mode::Cancel, 2), (Mode::Unsupported, 0)] {
                let (provider, radio, budget, _, ctx) = setup(mode, limit);
                let output = strategy.execute(&provider, &ctx, 10).await.unwrap();
                assert!(output.candidates.is_empty());
                assert!(output.error.is_some());
                assert_eq!(output.api_requests, budget.count());
                assert_eq!(radio.fallback.load(Ordering::SeqCst), 0);
                assert!(!strategy.cacheable(&ctx, &output));
            }
        }
    }

    #[tokio::test]
    async fn both_radios_stop_after_one_failed_fallback() {
        for strategy in [
            &TrackRadioStrategy as &dyn CandidateStrategy,
            &ArtistRadioStrategy,
        ] {
            let (provider, radio, budget, _, ctx) = setup(Mode::FallbackError, 10);
            let output = strategy.execute(&provider, &ctx, 10).await.unwrap();
            assert!(output.candidates.is_empty());
            assert!(output.error.unwrap().contains("fallback failed"));
            assert_eq!(output.api_requests, 2);
            assert_eq!(budget.count(), 2);
            assert_eq!(radio.constrained.load(Ordering::SeqCst), 1);
            assert_eq!(radio.fallback.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn artist_fallbacks_share_budget_across_seeds() {
        let (provider, radio, budget, _, mut ctx) = setup(Mode::Empty, 3);
        let mut second = ctx.seed_artists[0].clone();
        second.0 = ArtistIdentity::from_provider("mock", Some("a2"), "second");
        ctx.seed_artists.push(second);
        let output = ArtistRadioStrategy
            .execute(&provider, &ctx, 10)
            .await
            .unwrap();
        assert_eq!(output.candidates.len(), 1);
        assert_eq!(output.api_requests, 3);
        assert_eq!(budget.count(), 3);
        assert_eq!(radio.constrained.load(Ordering::SeqCst), 2);
        assert_eq!(radio.fallback.load(Ordering::SeqCst), 1);
        assert!(output.error.unwrap().contains("budget exhausted"));
    }

    #[tokio::test]
    async fn scheduler_cached_constrained_origin_retains_evidence() {
        let strategy = Arc::new(TrackRadioStrategy) as Arc<dyn CandidateStrategy>;
        let (provider, radio, budget, cancel, ctx) = setup(Mode::Success, 4);
        let cache = Arc::new(CandidatePoolCache::default());
        let flight = Arc::new(SingleFlight::default());
        for _ in 0..2 {
            let (items, _, _) = run_strategies_scheduled(
                std::slice::from_ref(&strategy),
                provider.clone(),
                Arc::new(ctx.clone()),
                cache.clone(),
                flight.clone(),
                &SchedulerConfig {
                    request_budget: 4,
                    ..Default::default()
                },
                &cancel,
                Arc::new(HashSet::new()),
                Arc::new(HashSet::new()),
                false,
            )
            .await;
            assert_eq!(
                items[0].primary_origin.requested_language_constraint,
                Some(crate::recommendations::models::RetrievalLanguageConstraint::Russian)
            );
        }
        assert_eq!(radio.constrained.load(Ordering::SeqCst), 1);
        assert_eq!(budget.count(), 1);
    }

    #[tokio::test]
    async fn scheduler_never_caches_fallback_under_constrained_keys() {
        for strategy in [
            Arc::new(TrackRadioStrategy) as Arc<dyn CandidateStrategy>,
            Arc::new(ArtistRadioStrategy),
        ] {
            let (provider, radio, budget, cancel, ctx) = setup(Mode::Empty, 4);
            let cache = Arc::new(CandidatePoolCache::default());
            let flight = Arc::new(SingleFlight::default());
            for _ in 0..2 {
                let (items, contributions, degraded) = run_strategies_scheduled(
                    std::slice::from_ref(&strategy),
                    provider.clone(),
                    Arc::new(ctx.clone()),
                    cache.clone(),
                    flight.clone(),
                    &SchedulerConfig {
                        request_budget: 4,
                        ..Default::default()
                    },
                    &cancel,
                    Arc::new(HashSet::new()),
                    Arc::new(HashSet::new()),
                    false,
                )
                .await;
                assert_eq!(items.len(), 1);
                assert!(degraded && contributions[0].error.is_some());
                assert_eq!(contributions[0].api_requests, 2);
                assert!(!contributions[0].cache_hit);
            }
            assert_eq!(budget.count(), 4);
            assert_eq!(radio.fallback.load(Ordering::SeqCst), 2);
        }
    }

    #[tokio::test]
    async fn scheduler_reports_admitted_fallback_on_timeout() {
        for strategy in [
            Arc::new(TrackRadioStrategy) as Arc<dyn CandidateStrategy>,
            Arc::new(ArtistRadioStrategy),
        ] {
            let (provider, _, budget, cancel, ctx) = setup(Mode::SlowFallback, 2);
            let (items, contributions, degraded) = run_strategies_scheduled(
                &[strategy],
                provider,
                Arc::new(ctx),
                Arc::new(CandidatePoolCache::default()),
                Arc::new(SingleFlight::default()),
                &SchedulerConfig {
                    request_budget: 2,
                    per_request_timeout_ms: 100,
                    ..Default::default()
                },
                &cancel,
                Arc::new(HashSet::new()),
                Arc::new(HashSet::new()),
                false,
            )
            .await;
            assert!(items.is_empty() && degraded);
            assert_eq!(contributions[0].error.as_deref(), Some("timeout"));
            assert_eq!(contributions[0].api_requests, 2);
            assert_eq!(budget.count(), 2);
        }
    }
}

#[cfg(test)]
mod cache_key_tests {
    use super::*;
    use crate::recommendations::candidates::expansion::{
        ArtistEdgeProof, ArtistNodeRole, ExpandedArtist,
    };
    use crate::recommendations::candidates::strategies::artist_catalog::ArtistCatalogStrategy;
    use crate::recommendations::candidates::strategies::artist_radio::ArtistRadioStrategy;
    use crate::recommendations::candidates::strategies::similar_artists::SimilarArtistsStrategy;

    fn context() -> StrategyContext {
        let artist = ArtistIdentity::from_provider("mock", Some("a1"), "Artist");
        StrategyContext {
            session_id: "session".into(),
            seed_tracks: vec![],
            seed_artists: vec![(
                artist.clone(),
                ProfileAffinityLink {
                    long_term_affinity: 0.5,
                    short_term_affinity: 0.0,
                    session_affinity: 0.0,
                    matched_via: "profile".into(),
                    additional_similar_artist_ids: Vec::new(),
                },
            )],
            seed_genres: vec![],
            russian_radio: false,
            expanded_artists: vec![ExpandedArtist {
                identity: artist,
                role: ArtistNodeRole::NewArtist,
                artist_affinity: 0.5,
                depth: 1,
                proof: Some(ArtistEdgeProof {
                    from_artist_id: "anchor".into(),
                    relation: "similar_artists".into(),
                    provider: "mock".into(),
                    depth: 1,
                }),
            }],
            now: 1,
            adaptation: RetrievalAdaptation::default(),
        }
    }

    #[test]
    fn artist_keys_include_all_consumed_seeds_and_affinities() {
        let original = context();
        for strategy in [
            &ArtistCatalogStrategy as &dyn CandidateStrategy,
            &ArtistRadioStrategy,
        ] {
            let key = strategy.cache_key(&original).unwrap();
            assert_eq!(Some(key.clone()), strategy.cache_key(&original));
            let mut changed = original.clone();
            changed.seed_artists[0].1.long_term_affinity = 0.75;
            assert_ne!(Some(key.clone()), strategy.cache_key(&changed));
            changed = original.clone();
            changed.seed_artists[0].0.external_refs[0].provider = "other".into();
            assert_ne!(Some(key), strategy.cache_key(&changed));
        }
        let mut changed = original.clone();
        changed.seed_artists.push(changed.seed_artists[0].clone());
        assert_ne!(
            ArtistRadioStrategy.cache_key(&original),
            ArtistRadioStrategy.cache_key(&changed)
        );
        assert_eq!(
            ArtistCatalogStrategy.cache_key(&original),
            ArtistCatalogStrategy.cache_key(&changed)
        );
    }

    #[test]
    fn radio_keys_isolate_language_constraint() {
        use crate::recommendations::candidates::strategies::track_radio::TrackRadioStrategy;
        let mut ctx = context();
        ctx.seed_tracks.push(("mock:1".into(), "track".into()));
        let track = TrackRadioStrategy.cache_key(&ctx);
        let artist = ArtistRadioStrategy.cache_key(&ctx);
        ctx.russian_radio = true;
        assert_ne!(track, TrackRadioStrategy.cache_key(&ctx));
        assert_ne!(artist, ArtistRadioStrategy.cache_key(&ctx));
        assert_eq!(
            ArtistCatalogStrategy.cache_key(&context()),
            ArtistCatalogStrategy.cache_key(&ctx)
        );
    }

    #[test]
    fn similar_artist_key_includes_proof_affinity_and_order() {
        let original = context();
        let key = SimilarArtistsStrategy.cache_key(&original).unwrap();
        let mut changed = original.clone();
        changed.expanded_artists[0]
            .proof
            .as_mut()
            .unwrap()
            .from_artist_id = "other".into();
        assert_ne!(
            Some(key.clone()),
            SimilarArtistsStrategy.cache_key(&changed)
        );
        changed = original.clone();
        changed.expanded_artists[0].artist_affinity = 0.25;
        assert_ne!(
            Some(key.clone()),
            SimilarArtistsStrategy.cache_key(&changed)
        );
        changed = original.clone();
        let mut second = changed.expanded_artists[0].clone();
        second.identity = ArtistIdentity::from_provider("mock", Some("a2"), "Other");
        changed.expanded_artists.push(second);
        let forward = SimilarArtistsStrategy.cache_key(&changed);
        changed.expanded_artists.reverse();
        assert_ne!(forward, SimilarArtistsStrategy.cache_key(&changed));
        assert_eq!(Some(key), SimilarArtistsStrategy.cache_key(&original));
    }
}
