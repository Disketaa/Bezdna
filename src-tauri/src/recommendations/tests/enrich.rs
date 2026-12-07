use super::*;
use crate::config::ListenBrainzConfig;
use crate::http_pool::HttpPool;
use crate::recommendations::cache::ResponseCache;
use crate::recommendations::listenbrainz::ListenBrainzClient;
use crate::recommendations::types::{ProviderGenreMeta, ProviderRecordingMeta};
use async_trait::async_trait;
use std::sync::atomic::AtomicBool;

struct StubProvider {
    meta: Option<ProviderGenreMeta>,
    fail: bool,
}

#[async_trait]
impl RecommendationProvider for StubProvider {
    fn name(&self) -> &'static str {
        "stub"
    }
    fn has_optional_auth(&self) -> bool {
        true
    }
    async fn tag_radio_recordings(
        &self,
        _t: &[String],
        _pb: u8,
        _pe: u8,
        _c: usize,
        _x: &Arc<AtomicBool>,
    ) -> Result<Vec<crate::recommendations::types::ProviderTagRecording>, crate::error::AppError>
    {
        Ok(Vec::new())
    }
    async fn artist_radio_recordings(
        &self,
        _a: &str,
        _m: crate::recommendations::types::LbRadioMode,
        _msa: usize,
        _mrpa: usize,
        _pb: u8,
        _pe: u8,
        _x: &Arc<AtomicBool>,
    ) -> Result<Vec<crate::recommendations::types::ProviderArtistRadioItem>, crate::error::AppError>
    {
        Ok(Vec::new())
    }
    async fn similar_artists(
        &self,
        _a: &str,
        _l: usize,
        _x: &Arc<AtomicBool>,
    ) -> Result<Vec<crate::recommendations::types::ProviderArtistSim>, crate::error::AppError> {
        Ok(Vec::new())
    }
    async fn similar_recordings(
        &self,
        _r: &str,
        _l: usize,
        _x: &Arc<AtomicBool>,
    ) -> Result<Vec<crate::recommendations::types::ProviderRecordingSim>, crate::error::AppError>
    {
        Ok(Vec::new())
    }
    async fn similar_tags(
        &self,
        _t: &str,
        _l: usize,
        _x: &Arc<AtomicBool>,
    ) -> Result<Vec<crate::recommendations::types::ProviderTagSim>, crate::error::AppError> {
        Ok(Vec::new())
    }
    async fn recording_metadata_batch(
        &self,
        _r: &[String],
        _x: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingMeta>, crate::error::AppError> {
        if self.fail {
            return Err(crate::error::AppError::Other("unavailable".into()));
        }
        Ok(self
            .meta
            .iter()
            .map(|m| ProviderRecordingMeta {
                recording_mbid: m.recording_mbid.clone(),
                artist_mbid: None,
                artist: "C418".into(),
                title: "Sweden".into(),
                duration_ms: Some(192_000),
                release_year: None,
                tags: m.tags.clone(),
                total_listen_count: None,
                total_user_count: None,
                catalog_rank: None,
            })
            .collect())
    }
    async fn recording_popularity_batch(
        &self,
        _r: &[String],
        _x: &Arc<AtomicBool>,
    ) -> Result<Vec<crate::recommendations::types::ProviderPopularity>, crate::error::AppError>
    {
        Ok(Vec::new())
    }
    async fn resolve_artist_mbid(
        &self,
        _a: &str,
        _x: &Arc<AtomicBool>,
    ) -> Result<Option<(String, String)>, crate::error::AppError> {
        Ok(None)
    }
    async fn resolve_recording_mbid(
        &self,
        _a: &str,
        _t: &str,
        _x: &Arc<AtomicBool>,
    ) -> Result<Option<ProviderRecordingMeta>, crate::error::AppError> {
        Ok(None)
    }
    async fn browse_artist_recordings(
        &self,
        _a: &str,
        _n: &str,
        _l: usize,
        _o: usize,
        _x: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingMeta>, crate::error::AppError> {
        Ok(Vec::new())
    }
    async fn explore_lb_radio_prompt(
        &self,
        _p: &str,
        _m: crate::recommendations::types::LbRadioMode,
        _x: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingMeta>, crate::error::AppError> {
        Ok(Vec::new())
    }
    async fn genre_metadata(
        &self,
        _a: &str,
        _t: &str,
        _duration_ms: Option<u64>,
        _x: &Arc<AtomicBool>,
    ) -> Result<Option<ProviderGenreMeta>, crate::error::AppError> {
        if self.fail {
            return Err(crate::error::AppError::MusicBrainz {
                code: 503,
                message: "HTTP 503".to_string(),
            });
        }
        Ok(self.meta.clone())
    }
}

fn meta(tags: &[&str]) -> ProviderGenreMeta {
    ProviderGenreMeta {
        recording_mbid: Some("mbid-1".to_string()),
        duration_ms: Some(192_000),
        tags: tags.iter().map(|s| s.to_string()).collect(),
        source: "musicbrainz",
    }
}

#[test]
fn enriches_and_caches_genres() {
    let pool = HttpPool::new().unwrap();
    pool.runtime().block_on(async {
        let db = Database::open_in_memory().unwrap();
        let enricher = GenreEnricher::new(db.clone());
        let provider = StubProvider {
            meta: Some(meta(&["ambient", "chill vibes", "IDM"])),
            fail: false,
        };
        let cancel = Arc::new(AtomicBool::new(false));

        let r = enricher
            .resolve(
                &provider,
                "C418",
                "Sweden",
                Some(192_000),
                None,
                &[],
                &[],
                Some("mbid-1"),
                &cancel,
            )
            .await;
        assert_eq!(r.genres, vec!["Ambient".to_string(), "IDM".to_string()]);
        assert_eq!(r.source, "stub");

        // Second call is served from cache (provider would still return same).
        let r2 = enricher
            .resolve(
                &provider,
                "C418",
                "Sweden",
                Some(192_000),
                None,
                &[],
                &[],
                Some("mbid-1"),
                &cancel,
            )
            .await;
        assert_eq!(r2.genres, r.genres);
        assert!(enricher.inflight.lock().unwrap().is_empty());
    });
}

#[test]
fn resolves_and_caches_genres_without_an_input_mbid() {
    let pool = HttpPool::new().unwrap();
    pool.runtime().block_on(async {
        let db = Database::open_in_memory().unwrap();
        let enricher = GenreEnricher::new(db);
        let provider = StubProvider {
            meta: Some(meta(&[
                "breakcore",
                "Obscure Microgenre",
                "late bus commute",
            ])),
            fail: false,
        };
        let cancel = Arc::new(AtomicBool::new(false));

        let resolved = enricher
            .resolve(
                &provider,
                "C418",
                "Sweden",
                Some(192_000),
                None,
                &[],
                &["uploader note".into()],
                None,
                &cancel,
            )
            .await;

        assert_eq!(resolved.genres, vec!["Breakcore"]);
        assert_eq!(resolved.recording_mbid.as_deref(), Some("mbid-1"));
        let cached = enricher
            .cached(provider.name(), "C418", "Sweden", Some(192_000), None)
            .unwrap();
        assert_eq!(cached.genres, vec!["Breakcore"]);
        assert_eq!(
            cached.tags,
            [
                "uploader note",
                "breakcore",
                "Obscure Microgenre",
                "late bus commute"
            ]
        );
    });
}

#[test]
fn no_mbid_uses_genre_lookup_but_different_mbid_does_not_reuse_tags() {
    let pool = HttpPool::new().unwrap();
    pool.runtime().block_on(async {
        let enricher = GenreEnricher::new(Database::open_in_memory().unwrap());
        let provider = StubProvider {
            meta: Some(meta(&["ambient"])),
            fail: false,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let matched = enricher
            .resolve(
                &provider,
                "C418",
                "Sweden",
                Some(192_000),
                None,
                &[],
                &[],
                Some("mbid-1"),
                &cancel,
            )
            .await;
        assert!(!matched.genres.is_empty());
        let other = enricher
            .resolve(
                &provider,
                "C418",
                "Sweden",
                Some(192_000),
                None,
                &[],
                &[],
                Some("mbid-2"),
                &cancel,
            )
            .await;
        assert!(other.genres.is_empty());
        let unknown = enricher
            .resolve(
                &provider,
                "C418",
                "Sweden",
                Some(192_000),
                None,
                &[],
                &[],
                None,
                &cancel,
            )
            .await;
        assert_eq!(unknown.genres, vec!["Ambient"]);
        assert_eq!(unknown.recording_mbid.as_deref(), Some("mbid-1"));
    });
}

#[test]
fn duration_mismatch_rejects_mbid_tags_and_isolates_cache() {
    let pool = HttpPool::new().unwrap();
    pool.runtime().block_on(async {
        let enricher = GenreEnricher::new(Database::open_in_memory().unwrap());
        let provider = StubProvider {
            meta: Some(meta(&["ambient"])),
            fail: false,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let resolve = |duration| {
            enricher.resolve(
                &provider,
                "C418",
                "Sweden",
                Some(duration),
                None,
                &[],
                &[],
                Some("mbid-1"),
                &cancel,
            )
        };
        assert_eq!(resolve(192_000).await.genres, vec!["Ambient"]);
        let mismatch = resolve(109_000).await;
        assert!(mismatch.genres.is_empty());
        assert!(mismatch.tags.is_empty());
        assert!(mismatch.recording_mbid.is_none());
        assert_eq!(resolve(192_000).await.genres, vec!["Ambient"]);
    });
}

#[test]
fn no_mbid_preserves_source_and_does_not_cache() {
    let pool = HttpPool::new().unwrap();
    pool.runtime().block_on(async {
        let db = Database::open_in_memory().unwrap();
        let enricher = GenreEnricher::new(db.clone());
        let provider = StubProvider {
            meta: None,
            fail: true,
        };
        let cancel = Arc::new(AtomicBool::new(false));

        let r = enricher
            .resolve(
                &provider,
                "Unknown",
                "Track",
                None,
                None,
                &[],
                &[],
                None,
                &cancel,
            )
            .await;
        assert!(r.genres.is_empty());
        assert_eq!(r.source, "unknown");
        assert!(enricher.inflight.lock().unwrap().is_empty());
        let genres = vec!["rock".to_string()];
        let source = enricher
            .resolve(
                &provider,
                "Artist",
                "Track",
                None,
                Some("yandex"),
                &genres,
                &[],
                None,
                &cancel,
            )
            .await;
        assert_eq!(source.source, "yandex");
        assert_eq!(source.genres, vec!["Rock"]);
        let unknown_source = enricher
            .resolve(
                &provider,
                "Artist",
                "Track",
                None,
                None,
                &genres,
                &[],
                None,
                &cancel,
            )
            .await;
        assert_eq!(unknown_source.source, "unknown");
        let failed = enricher
            .resolve(
                &provider,
                "Artist",
                "Track",
                None,
                Some("yandex"),
                &genres,
                &[],
                Some("mbid-1"),
                &cancel,
            )
            .await;
        assert_eq!(failed.source, "yandex");
        let count: i64 = db
            .with_conn(|conn| {
                Ok(conn.query_row("SELECT COUNT(*) FROM genre_cache", [], |row| row.get(0))?)
            })
            .unwrap();
        assert_eq!(count, 0);
    });
}

#[test]
fn transient_error_is_not_cached_negative() {
    let pool = HttpPool::new().unwrap();
    pool.runtime().block_on(async {
        let db = Database::open_in_memory().unwrap();
        let enricher = GenreEnricher::new(db.clone());
        let provider = StubProvider {
            meta: None,
            fail: true,
        };
        let cancel = Arc::new(AtomicBool::new(false));

        let r = enricher
            .resolve(
                &provider,
                "Dora",
                "Doradura",
                None,
                None,
                &[],
                &[],
                Some("mbid-1"),
                &cancel,
            )
            .await;
        assert!(r.genres.is_empty());
        let key = format!(
            "genre-v4:{}",
            serde_json::json!([
                "Dora",
                "Doradura",
                None::<u64>,
                None::<String>,
                Some("mbid-1"),
                Vec::<String>::new(),
                Vec::<String>::new()
            ])
        );
        assert!(enricher.get_cached(&key).is_none());
    });
}

fn candidate_track(
    genres: &[&str],
    source: Option<&str>,
    level: Option<GenreSourceLevel>,
    confidence: Option<f64>,
) -> TrackIdentity {
    let mut track = crate::recommendations::evaluation::fixtures::offline_catalog_tracks()
        .into_iter()
        .next()
        .expect("fixture track");
    track.genres = genres.iter().map(|genre| genre.to_string()).collect();
    track.genre_source = source.map(str::to_string);
    track.genre_source_level = level;
    track.genre_confidence = confidence;
    track
}

#[test]
fn broad_electronic_candidate_needs_enrichment() {
    let track = candidate_track(
        &["Electronic"],
        Some("musicbrainz"),
        Some(GenreSourceLevel::Track),
        Some(1.0),
    );
    assert!(needs_enrichment(&track));
}

#[test]
fn reliable_breakcore_candidate_does_not_need_enrichment() {
    let track = candidate_track(
        &["Breakcore"],
        Some("musicbrainz"),
        Some(GenreSourceLevel::Track),
        Some(1.0),
    );
    assert!(!needs_enrichment(&track));
}

#[test]
fn weak_source_microgenre_still_needs_enrichment() {
    let track = candidate_track(
        &["Breakcore"],
        Some("musicbrainz_artist"),
        Some(GenreSourceLevel::Artist),
        Some(0.9),
    );
    assert!(needs_enrichment(&track));
}

#[test]
fn missing_genres_need_enrichment() {
    assert!(needs_enrichment(&candidate_track(&[], None, None, None)));
}

#[test]
fn broad_provider_genres_do_not_replace_existing_microgenre() {
    let pool = HttpPool::new().unwrap();
    pool.runtime().block_on(async {
        let enricher = GenreEnricher::new(Database::open_in_memory().unwrap());
        let provider = StubProvider {
            meta: Some(meta(&["electronic"])),
            fail: false,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let resolved = enricher
            .resolve(
                &provider,
                "C418",
                "Sweden",
                Some(192_000),
                Some("soundcloud"),
                &["Breakcore".to_string()],
                &[],
                Some("mbid-1"),
                &cancel,
            )
            .await;
        assert_eq!(resolved.genres, vec!["Breakcore".to_string()]);
        assert_eq!(resolved.source, "soundcloud");
    });
}

#[test]
fn real_client_constructs() {
    let db = Database::open_in_memory().unwrap();
    let cache = ResponseCache::new(db, 3600);
    let pool = HttpPool::new().unwrap();
    let client = ListenBrainzClient::new(&pool, ListenBrainzConfig::default(), None, cache);
    assert!(!client.has_token());
}
