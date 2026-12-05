/*! Route persistent source-prefixed IDs and prefer Yandex Music for searches. */

use std::sync::Arc;

use super::{MusicSource, StreamFailureKind, StreamInfo, Track};
use crate::error::AppError;

pub struct SourceRouter {
    primary: Arc<dyn MusicSource>,
    secondary: Arc<dyn MusicSource>,
    secondary_enabled: bool,
}

impl SourceRouter {
    pub fn new(primary: Arc<dyn MusicSource>, secondary: Arc<dyn MusicSource>) -> Self {
        Self {
            primary,
            secondary,
            secondary_enabled: true,
        }
    }

    pub fn with_secondary_enabled(
        primary: Arc<dyn MusicSource>,
        secondary: Arc<dyn MusicSource>,
        secondary_enabled: bool,
    ) -> Self {
        Self {
            primary,
            secondary,
            secondary_enabled,
        }
    }

    fn for_track(&self, track_id: &str) -> Result<&Arc<dyn MusicSource>, AppError> {
        if track_id.starts_with("ym:") {
            Ok(&self.primary)
        } else if track_id.starts_with("sc:") {
            if !self.secondary_enabled {
                return Err(AppError::SourceUnavailable {
                    kind: StreamFailureKind::ThirdPartyPlaybackDisabled,
                    message: "SoundCloud is temporarily disabled".into(),
                });
            }
            Ok(&self.secondary)
        } else {
            Err(AppError::Source("unknown track source".into()))
        }
    }
}

#[async_trait::async_trait]
impl MusicSource for SourceRouter {
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<Track>, AppError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        match self.primary.search(query, limit).await {
            Ok(mut primary) => {
                primary.truncate(limit);
                if self.secondary_enabled && primary.len() < limit {
                    let remaining = limit - primary.len();
                    if let Ok(secondary) = self.secondary.search(query, remaining).await {
                        primary.extend(secondary.into_iter().take(remaining));
                    }
                }
                Ok(primary)
            }
            Err(primary_error) => {
                if !self.secondary_enabled {
                    return Err(primary_error);
                }
                match self.secondary.search(query, limit).await {
                    Ok(secondary) => Ok(secondary),
                    Err(_) => Err(primary_error),
                }
            }
        }
    }

    async fn resolve(&self, track_id: &str) -> Result<StreamInfo, AppError> {
        self.for_track(track_id)?.resolve(track_id).await
    }

    fn invalidate_stream(&self, track_id: &str) {
        if let Ok(source) = self.for_track(track_id) {
            source.invalidate_stream(track_id);
        }
    }

    async fn related_tracks(&self, track_id: &str, limit: usize) -> Result<Vec<Track>, AppError> {
        self.for_track(track_id)?
            .related_tracks(track_id, limit)
            .await
    }

    async fn artist_catalog(
        &self,
        artist_query: &str,
        limit: usize,
    ) -> Result<Vec<Track>, AppError> {
        let tracks = self
            .primary
            .artist_catalog(artist_query, limit)
            .await
            .unwrap_or_default();
        if tracks.is_empty() && self.secondary_enabled {
            self.secondary.artist_catalog(artist_query, limit).await
        } else {
            Ok(tracks)
        }
    }

    async fn tag_catalog(&self, tag: &str, limit: usize) -> Result<Vec<Track>, AppError> {
        let tracks = self
            .primary
            .tag_catalog(tag, limit)
            .await
            .unwrap_or_default();
        if tracks.is_empty() && self.secondary_enabled {
            self.secondary.tag_catalog(tag, limit).await
        } else {
            Ok(tracks)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeSource {
        id: &'static str,
        fail: bool,
    }

    #[async_trait::async_trait]
    impl MusicSource for FakeSource {
        async fn search(&self, _: &str, _: usize) -> Result<Vec<Track>, AppError> {
            if self.fail {
                return Err(AppError::Source("unavailable".into()));
            }
            Ok(vec![Track {
                id: self.id.into(),
                title: "title".into(),
                artist: "artist".into(),
                duration_ms: 1000,
                release_year: None,
                thumbnail_url: None,
                avatar_url: None,
                artist_id: None,
                artist_credits: vec![],
                permalink_url: None,
                playable: true,
                unavailable_kind: None,
                unavailable_reason: None,
                genres: vec![],
                tags: vec![],
                genre_source: None,
                genre_source_level: None,
                genre_confidence: None,
                recording_mbid: None,
            }])
        }

        async fn resolve(&self, id: &str) -> Result<StreamInfo, AppError> {
            if id != self.id {
                return Err(AppError::Source("wrong source".into()));
            }
            Ok(StreamInfo {
                url: self.id.into(),
                mime: "audio/mpeg".into(),
            })
        }
    }

    fn router(primary_fails: bool) -> SourceRouter {
        SourceRouter::new(
            Arc::new(FakeSource {
                id: "ym:1",
                fail: primary_fails,
            }),
            Arc::new(FakeSource {
                id: "sc:2",
                fail: false,
            }),
        )
    }

    #[test]
    fn primary_first_and_id_routing() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let router = router(false);
            let tracks = router.search("test", 2).await.unwrap();
            assert_eq!(
                tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
                ["ym:1", "sc:2"]
            );
            assert_eq!(router.resolve("sc:2").await.unwrap().url, "sc:2");
            assert!(router.resolve("invalid").await.is_err());
        });
    }

    #[test]
    fn secondary_search_works_when_primary_unavailable() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let tracks = router(true).search("test", 1).await.unwrap();
            assert_eq!(tracks[0].id, "sc:2");
        });
    }

    #[test]
    fn disabled_secondary_blocks_search_fallback_and_resolve() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let r = SourceRouter::with_secondary_enabled(
                Arc::new(FakeSource {
                    id: "ym:1",
                    fail: false,
                }),
                Arc::new(FakeSource {
                    id: "sc:2",
                    fail: false,
                }),
                false,
            );
            let tracks = r.search("test", 5).await.unwrap();
            assert_eq!(tracks.len(), 1);
            assert_eq!(tracks[0].id, "ym:1");
            assert!(r.resolve("sc:2").await.is_err());

            let r_fail = SourceRouter::with_secondary_enabled(
                Arc::new(FakeSource {
                    id: "ym:1",
                    fail: true,
                }),
                Arc::new(FakeSource {
                    id: "sc:2",
                    fail: false,
                }),
                false,
            );
            assert!(r_fail.search("test", 5).await.is_err());
        });
    }
}
