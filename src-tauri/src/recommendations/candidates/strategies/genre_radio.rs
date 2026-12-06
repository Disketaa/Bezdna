use async_trait::async_trait;

use crate::genre::normalize_genre;
use crate::recommendations::candidates::strategies::{
    wrap_candidates, CandidateStrategy, StrategyContext, StrategyOutput,
};
use crate::recommendations::error::RecommendationError;
use crate::recommendations::providers::{ProviderCapabilities, RegisteredProvider};

pub struct GenreRadioStrategy;

#[async_trait]
impl CandidateStrategy for GenreRadioStrategy {
    fn name(&self) -> &'static str {
        "genre_radio"
    }

    fn default_share(&self) -> f64 {
        0.10
    }

    fn is_supported(&self, caps: &ProviderCapabilities) -> bool {
        caps.genre_radio
    }

    fn cache_key(&self, ctx: &StrategyContext) -> Option<String> {
        ctx.seed_genres
            .first()
            .and_then(|(genre, _)| normalize_genre(genre))
            .map(|genre| format!("strat:genre_radio:{}", genre.to_lowercase()))
    }

    async fn execute(
        &self,
        provider: &RegisteredProvider,
        ctx: &StrategyContext,
        limit: usize,
    ) -> Result<StrategyOutput, RecommendationError> {
        let Some((genre, _)) = ctx.seed_genres.first() else {
            return Ok(StrategyOutput {
                candidates: Vec::new(),
                api_requests: 0,
                error: None,
            });
        };
        let Some(normalized_genre) = normalize_genre(genre) else {
            return Ok(StrategyOutput {
                candidates: Vec::new(),
                api_requests: 0,
                error: None,
            });
        };
        if provider
            .recommendations
            .genre_radio_station_id(&normalized_genre)
            .is_none()
        {
            return Ok(StrategyOutput {
                candidates: Vec::new(),
                api_requests: 0,
                error: None,
            });
        }
        let cands = provider
            .recommendations
            .genre_radio(&normalized_genre, limit)
            .await?;
        Ok(StrategyOutput {
            candidates: wrap_candidates(cands, Some(normalized_genre), None, ctx.now),
            api_requests: 1,
            error: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::recommendations::candidates::pool::ProfileAffinityLink;
    use crate::recommendations::candidates::strategies::artist_radio::ArtistRadioStrategy;
    use crate::recommendations::candidates::strategies::track_radio::TrackRadioStrategy;
    use crate::recommendations::candidates::strategies::CandidateStrategy;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
    use crate::recommendations::models::ArtistIdentity;
    use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
    use crate::recommendations::providers::RegisteredProvider;

    use super::*;

    #[test]
    fn test_j_unsupported_video_game_skips_genre_radio_but_keeps_anchor_radios() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let mock = Arc::new(MockMusicProvider::new(offline_catalog_tracks(), vec![]));
            let provider = RegisteredProvider {
                id: MOCK_PROVIDER_ID,
                enabled: true,
                catalog: mock.clone(),
                recommendations: mock.clone(),
                resolver: mock.clone(),
            };
            let context = StrategyContext {
                session_id: "test-j".into(),
                seed_tracks: vec![("mock:1".into(), "Anchor track".into())],
                seed_artists: vec![(
                    ArtistIdentity::from_provider(MOCK_PROVIDER_ID, Some("a1"), "Boards of Canada"),
                    ProfileAffinityLink {
                        long_term_affinity: 0.0,
                        short_term_affinity: 0.0,
                        session_affinity: 1.0,
                        matched_via: "session_anchor".into(),
                        additional_similar_artist_ids: Vec::new(),
                    },
                )],
                seed_genres: vec![("video game".into(), "session_anchor".into())],
                expanded_artists: Vec::new(),
                russian_radio: false,
                now: 0,
                adaptation: Default::default(),
            };

            assert_eq!(
                crate::genre::normalize_genre("video game").as_deref(),
                Some("Video Game")
            );
            let genre = GenreRadioStrategy
                .execute(&provider, &context, 10)
                .await
                .unwrap();
            assert!(genre.candidates.is_empty());
            assert_eq!(genre.api_requests, 0);

            let track = TrackRadioStrategy
                .execute(&provider, &context, 10)
                .await
                .unwrap();
            let artist = ArtistRadioStrategy
                .execute(&provider, &context, 10)
                .await
                .unwrap();
            assert!(!track.candidates.is_empty());
            assert!(!artist.candidates.is_empty());
            assert_eq!(mock.request_count(), 2);
        });
    }
}
