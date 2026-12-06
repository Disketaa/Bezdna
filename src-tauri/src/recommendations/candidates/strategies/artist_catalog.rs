use async_trait::async_trait;

use crate::recommendations::candidates::expansion::ArtistNodeRole;
use crate::recommendations::candidates::pool::ProfileAffinityLink;
use crate::recommendations::candidates::strategies::{
    artist_seed_cache_key, wrap_tracks, CandidateStrategy, StrategyContext, StrategyOutput,
};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::models::{ArtistIdentity, CandidateSourceKind};
use crate::recommendations::providers::{CatalogPage, ProviderCapabilities, RegisteredProvider};

pub struct ArtistCatalogStrategy;

impl ArtistCatalogStrategy {
    fn selected_artist(
        ctx: &StrategyContext,
        provider_id: Option<&str>,
    ) -> Option<(ArtistIdentity, ProfileAffinityLink)> {
        let mut candidates: Vec<(ArtistIdentity, ProfileAffinityLink)> = Vec::new();
        if ctx.adaptation.prefer_diverse_artists {
            for node in ctx
                .expanded_artists
                .iter()
                .filter(|n| !matches!(n.role, ArtistNodeRole::SeedArtist))
            {
                candidates.push((
                    node.identity.clone(),
                    ProfileAffinityLink {
                        long_term_affinity: node.artist_affinity,
                        short_term_affinity: 0.0,
                        session_affinity: 0.0,
                        matched_via: "similar_artists".into(),
                        additional_similar_artist_ids: Vec::new(),
                    },
                ));
            }
        }
        candidates.extend(ctx.seed_artists.iter().cloned());
        if !ctx.adaptation.prefer_diverse_artists && ctx.adaptation.depth_level >= 1 {
            for node in ctx
                .expanded_artists
                .iter()
                .filter(|n| !matches!(n.role, ArtistNodeRole::SeedArtist))
            {
                candidates.push((
                    node.identity.clone(),
                    ProfileAffinityLink {
                        long_term_affinity: node.artist_affinity,
                        short_term_affinity: 0.0,
                        session_affinity: 0.0,
                        matched_via: "similar_artists".into(),
                        additional_similar_artist_ids: Vec::new(),
                    },
                ));
            }
        }
        if ctx.adaptation.depth_level == 0 && !ctx.adaptation.prefer_diverse_artists {
            let first = candidates.into_iter().next()?;
            if let Some(pid) = provider_id {
                let ext = first.0.external_refs.iter().find(|r| r.provider == pid)?;
                if ctx
                    .adaptation
                    .exhausted_scopes
                    .contains(&format!("artist_catalog:{}", ext.external_id))
                {
                    return None;
                }
            }
            return Some(first);
        }
        for (artist, link) in candidates {
            if let Some(pid) = provider_id {
                let Some(ext) = artist.external_refs.iter().find(|r| r.provider == pid) else {
                    continue;
                };
                if ctx
                    .adaptation
                    .exhausted_scopes
                    .contains(&format!("artist_catalog:{}", ext.external_id))
                {
                    continue;
                }
            }
            return Some((artist, link));
        }
        None
    }

    /** Fetch one recovery page without changing the normal strategy execution.
    The caller owns traversal, stopping, deduplication, and cursor persistence.
    Candidate source ranks are relative to each page; `api_requests` counts
    provider method calls, not the provider's internal network requests. */
    pub async fn execute_recovery_page(
        &self,
        provider: &RegisteredProvider,
        ctx: &StrategyContext,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<CatalogPage<StrategyOutput>, RecommendationError> {
        let Some((artist, link)) = ctx.seed_artists.first() else {
            return Ok(CatalogPage::Page {
                items: StrategyOutput {
                    candidates: vec![],
                    api_requests: 0,
                    error: None,
                },
                next_cursor: None,
            });
        };
        self.execute_recovery_page_for_artist(provider, artist, link, ctx.now, cursor, limit)
            .await
    }

    pub async fn execute_recovery_page_for_artist(
        &self,
        provider: &RegisteredProvider,
        artist: &ArtistIdentity,
        link: &ProfileAffinityLink,
        now: i64,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<CatalogPage<StrategyOutput>, RecommendationError> {
        if limit == 0 {
            return Err(RecommendationError::InvalidSeed(
                "page limit must be positive".into(),
            ));
        }
        let Some(ext) = artist
            .external_refs
            .iter()
            .find(|r| r.provider == provider.id)
        else {
            return Ok(CatalogPage::Page {
                items: StrategyOutput {
                    candidates: vec![],
                    api_requests: 0,
                    error: None,
                },
                next_cursor: None,
            });
        };
        match provider
            .catalog
            .get_artist_discography_page(&ext.external_id, cursor, limit)
            .await?
        {
            CatalogPage::Unsupported => Ok(CatalogPage::Unsupported),
            CatalogPage::Page { items, next_cursor } => {
                let candidates = wrap_tracks(
                    items,
                    provider.id,
                    CandidateSourceKind::ArtistDiscography,
                    Some(ext.external_id.clone()),
                    Some(artist.name.clone()),
                    Some(link.clone()),
                    now,
                );
                Ok(CatalogPage::Page {
                    items: StrategyOutput {
                        candidates,
                        api_requests: 1,
                        error: None,
                    },
                    next_cursor,
                })
            }
        }
    }
}

#[async_trait]
impl CandidateStrategy for ArtistCatalogStrategy {
    fn name(&self) -> &'static str {
        "artist_catalog"
    }

    fn default_share(&self) -> f64 {
        0.10
    }

    fn is_supported(&self, caps: &ProviderCapabilities) -> bool {
        caps.artist_popular_tracks || caps.artist_discography
    }

    fn cache_key(&self, ctx: &StrategyContext) -> Option<String> {
        let selected = Self::selected_artist(ctx, None)?;
        artist_seed_cache_key(&[selected]).map(|key| format!("strat:artist_catalog:{key}"))
    }

    fn target_scopes(&self, ctx: &StrategyContext, provider_id: &str) -> Vec<String> {
        Self::selected_artist(ctx, Some(provider_id))
            .and_then(|(artist, _)| {
                artist
                    .external_refs
                    .iter()
                    .find(|r| r.provider == provider_id)
                    .map(|r| format!("artist_catalog:{}", r.external_id))
            })
            .into_iter()
            .collect()
    }

    fn all_scopes_exhausted(&self, ctx: &StrategyContext, provider_id: &str) -> bool {
        let has_any = ctx
            .seed_artists
            .iter()
            .map(|(a, _)| a)
            .chain(ctx.expanded_artists.iter().map(|n| &n.identity))
            .any(|a| a.external_refs.iter().any(|r| r.provider == provider_id));
        has_any && Self::selected_artist(ctx, Some(provider_id)).is_none()
    }

    async fn execute(
        &self,
        provider: &RegisteredProvider,
        ctx: &StrategyContext,
        limit: usize,
    ) -> Result<StrategyOutput, RecommendationError> {
        let Some((artist, link)) = Self::selected_artist(ctx, Some(provider.id)) else {
            return Ok(StrategyOutput {
                candidates: Vec::new(),
                api_requests: 0,
                error: None,
            });
        };
        let Some(ext) = artist
            .external_refs
            .iter()
            .find(|r| r.provider == provider.id)
        else {
            return Ok(StrategyOutput {
                candidates: Vec::new(),
                api_requests: 0,
                error: None,
            });
        };

        let tracks = if provider.catalog.capabilities().artist_popular_tracks {
            provider
                .catalog
                .get_artist_popular(&ext.external_id)
                .await?
        } else {
            provider
                .catalog
                .get_artist_discography(&ext.external_id)
                .await?
        };
        let mut wrapped = wrap_tracks(
            tracks,
            provider.id,
            CandidateSourceKind::ArtistPopular,
            Some(ext.external_id.clone()),
            Some(artist.name.clone()),
            Some(link.clone()),
            ctx.now,
        );
        wrapped.truncate(limit);
        Ok(StrategyOutput {
            candidates: wrapped,
            api_requests: 1,
            error: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::candidates::pool::ProfileAffinityLink;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
    use crate::recommendations::models::ArtistIdentity;
    use crate::recommendations::providers::mock::MockMusicProvider;
    use crate::recommendations::providers::yandex::YandexRecommendationProvider;
    use crate::sources::yandex::YandexSource;
    use std::sync::Arc;

    fn setup() -> (Arc<MockMusicProvider>, RegisteredProvider, StrategyContext) {
        let mock = Arc::new(MockMusicProvider::new(offline_catalog_tracks(), vec![]));
        let provider = RegisteredProvider {
            id: "mock",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock.clone(),
        };
        let ctx = StrategyContext {
            session_id: "test".into(),
            seed_tracks: vec![],
            seed_artists: vec![(
                ArtistIdentity::from_provider("mock", Some("a1"), "Boards of Canada"),
                ProfileAffinityLink {
                    long_term_affinity: 0.5,
                    short_term_affinity: 0.0,
                    session_affinity: 0.0,
                    matched_via: "profile".into(),
                    additional_similar_artist_ids: vec![],
                },
            )],
            seed_genres: vec![],
            expanded_artists: vec![],
            russian_radio: false,
            now: 42,
            adaptation: Default::default(),
        };
        (mock, provider, ctx)
    }

    #[tokio::test]
    async fn recovery_pages_preserve_order_and_candidate_metadata() {
        let (mock, provider, ctx) = setup();
        let CatalogPage::Page {
            items: first,
            next_cursor: Some(cursor),
        } = ArtistCatalogStrategy
            .execute_recovery_page(&provider, &ctx, None, 1)
            .await
            .unwrap()
        else {
            panic!("expected first page")
        };
        let CatalogPage::Page {
            items: second,
            next_cursor: None,
        } = ArtistCatalogStrategy
            .execute_recovery_page(&provider, &ctx, Some(&cursor), 1)
            .await
            .unwrap()
        else {
            panic!("expected last page")
        };
        assert_eq!(first.api_requests, 1);
        assert_eq!(second.api_requests, 1);
        assert_eq!(first.candidates[0].track.title, "Roygbiv");
        assert_eq!(second.candidates[0].track.title, "Dayvan Cowboy");
        let candidate = &first.candidates[0];
        assert_eq!(
            candidate.primary_origin.source_kind,
            CandidateSourceKind::ArtistDiscography
        );
        assert_eq!(candidate.primary_origin.seed_ref.as_deref(), Some("a1"));
        assert_eq!(candidate.seed_label.as_deref(), Some("Boards of Canada"));
        assert_eq!(candidate.fetched_at, 42);
        assert_eq!(
            candidate.profile_link.as_ref().unwrap().matched_via,
            "profile"
        );
        assert_eq!(mock.request_count(), 2);
        let legacy = ArtistCatalogStrategy
            .execute(&provider, &ctx, 1)
            .await
            .unwrap();
        assert_eq!(
            legacy.candidates[0].primary_origin.source_kind,
            CandidateSourceKind::ArtistPopular
        );
        assert_eq!(legacy.candidates[0].track.title, "Roygbiv");
        assert_eq!(mock.request_count(), 3);
    }

    #[tokio::test]
    async fn recovery_handles_empty_invalid_and_provider_failure() {
        let (mock, provider, mut ctx) = setup();
        assert!(ArtistCatalogStrategy
            .execute_recovery_page(&provider, &ctx, None, 0)
            .await
            .is_err());
        assert!(ArtistCatalogStrategy
            .execute_recovery_page(&provider, &ctx, Some("invalid"), 1)
            .await
            .is_err());
        assert_eq!(mock.request_count(), 0);
        mock.set_fail_next(true);
        assert!(matches!(
            ArtistCatalogStrategy
                .execute_recovery_page(&provider, &ctx, None, 1)
                .await,
            Err(RecommendationError::ProviderUnavailable { .. })
        ));
        let CatalogPage::Page {
            items,
            next_cursor: None,
        } = ArtistCatalogStrategy
            .execute_recovery_page(&provider, &ctx, Some("999"), 1)
            .await
            .unwrap()
        else {
            panic!("expected empty page")
        };
        assert!(items.candidates.is_empty());
        assert_eq!(items.api_requests, 1);
        ctx.seed_artists.clear();
        let CatalogPage::Page {
            items,
            next_cursor: None,
        } = ArtistCatalogStrategy
            .execute_recovery_page(&provider, &ctx, None, 1)
            .await
            .unwrap()
        else {
            panic!("expected empty page")
        };
        assert_eq!(items.api_requests, 0);
        assert_eq!(mock.request_count(), 2);
    }

    #[tokio::test]
    async fn yandex_default_is_unsupported_without_catalog_request() {
        let (_, mut provider, mut ctx) = setup();
        provider.id = "yandex";
        provider.catalog = Arc::new(YandexRecommendationProvider::new(Arc::new(
            YandexSource::new().unwrap(),
        )));
        ctx.seed_artists[0].0 = ArtistIdentity::from_provider("yandex", Some("a1"), "Artist");
        assert!(matches!(
            ArtistCatalogStrategy
                .execute_recovery_page(&provider, &ctx, None, 1)
                .await
                .unwrap(),
            CatalogPage::Unsupported
        ));
    }
}
