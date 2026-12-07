/*! Integration tests and 500+ recommendation evaluation across
Breakcore, House, Ambient, Industrial Ambient, IDM, Drum and Bass, Dark Ambient, and Jungle. */

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use bezdna_lib::config::Config;
use bezdna_lib::db::Database;
use bezdna_lib::error::AppError;
use bezdna_lib::http_pool::HttpPool;
use bezdna_lib::recommendations::types::{
    LbRadioMode, ProviderArtistRadioItem, ProviderArtistSim, ProviderPopularity,
    ProviderRecordingMeta, ProviderRecordingSim, ProviderTagRecording, ProviderTagSim,
    RecommendationProvider,
};
use bezdna_lib::recommendations::{RadioMode, RecommendationEngine};
use bezdna_lib::sources::{MusicSource, StreamInfo, Track};

const GENRES: [&str; 8] = [
    "Breakcore",
    "House",
    "Ambient",
    "Industrial Ambient",
    "IDM",
    "Drum and Bass",
    "Dark Ambient",
    "Jungle",
];

#[derive(Clone)]
struct SimRecording {
    mbid: String,
    artist_mbid: String,
    artist: String,
    title: String,
    genre: String,
    user_count: u64,
    listen_count: u64,
    duration_ms: u64,
    playable: bool,
    rank: usize,
}

struct MockListenBrainzWorld {
    recordings: Vec<SimRecording>,
    adjacent_genres: HashMap<String, Vec<String>>,
    api_calls: AtomicUsize,
    fail_all: AtomicBool,
}

impl MockListenBrainzWorld {
    fn new() -> Self {
        let mut recordings = Vec::new();
        let mut adj = HashMap::new();
        adj.insert(
            "breakcore".to_string(),
            vec![
                "idm".to_string(),
                "jungle".to_string(),
                "drum and bass".to_string(),
            ],
        );
        adj.insert(
            "house".to_string(),
            vec!["idm".to_string(), "ambient".to_string()],
        );
        adj.insert(
            "ambient".to_string(),
            vec!["dark ambient".to_string(), "industrial ambient".to_string()],
        );
        adj.insert(
            "industrial ambient".to_string(),
            vec!["dark ambient".to_string(), "ambient".to_string()],
        );
        adj.insert(
            "idm".to_string(),
            vec!["breakcore".to_string(), "ambient".to_string()],
        );
        adj.insert(
            "drum and bass".to_string(),
            vec!["jungle".to_string(), "breakcore".to_string()],
        );
        adj.insert(
            "dark ambient".to_string(),
            vec!["industrial ambient".to_string(), "ambient".to_string()],
        );
        adj.insert(
            "jungle".to_string(),
            vec!["drum and bass".to_string(), "breakcore".to_string()],
        );

        // 8 genres * 15 artists * 6 recordings = 720 unique recordings
        for (g_idx, genre) in GENRES.iter().enumerate() {
            for a_idx in 0..15usize {
                let artist = format!("{genre} Artist {}", a_idx + 1);
                let artist_mbid = format!("art-{g_idx}-{a_idx}");
                let user_count = match a_idx {
                    0..=2 => 30_000,
                    3..=8 => 5_000,
                    _ => 450,
                };
                for t_idx in 0..6usize {
                    let rank = a_idx * 6 + t_idx + 1;
                    // Inject some unavailable / SNIP-only tracks (~8%)
                    let playable = !((a_idx + t_idx) % 13 == 0);
                    recordings.push(SimRecording {
                        mbid: format!("rec-{g_idx}-{a_idx}-{t_idx}"),
                        artist_mbid: artist_mbid.clone(),
                        artist: artist.clone(),
                        title: format!("{genre} Piece {a_idx}-{t_idx}"),
                        genre: genre.to_lowercase(),
                        user_count,
                        listen_count: user_count * 7,
                        duration_ms: 205_000 + (t_idx as u64 * 14_000),
                        playable,
                        rank,
                    });
                }
            }
        }

        Self {
            recordings,
            adjacent_genres: adj,
            api_calls: AtomicUsize::new(0),
            fail_all: AtomicBool::new(false),
        }
    }

    fn set_outage(&self, down: bool) {
        self.fail_all.store(down, Ordering::Release);
    }

    fn check_outage(&self) -> Result<(), AppError> {
        if self.fail_all.load(Ordering::Acquire) {
            return Err(AppError::ListenBrainz {
                code: 503,
                message: "simulated outage".to_string(),
            });
        }
        Ok(())
    }
}

#[async_trait]
impl RecommendationProvider for MockListenBrainzWorld {
    fn name(&self) -> &'static str {
        "mock_listenbrainz"
    }

    fn has_optional_auth(&self) -> bool {
        false
    }

    async fn tag_radio_recordings(
        &self,
        tags: &[String],
        _pop_begin: u8,
        _pop_end: u8,
        count: usize,
        _cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderTagRecording>, AppError> {
        self.api_calls.fetch_add(1, Ordering::Relaxed);
        self.check_outage()?;
        let norm_tags: HashSet<String> = tags.iter().map(|t| t.to_lowercase()).collect();
        Ok(self
            .recordings
            .iter()
            .filter(|r| norm_tags.contains(&r.genre))
            .take(count)
            .enumerate()
            .map(|(i, r)| ProviderTagRecording {
                recording_mbid: r.mbid.clone(),
                percent: (98.0 - i as f64 * 1.2).max(15.0),
                source: "recording".to_string(),
                tag_count: 4,
            })
            .collect())
    }

    async fn artist_radio_recordings(
        &self,
        artist_mbid: &str,
        _mode: LbRadioMode,
        _max_similar_artists: usize,
        _max_recordings_per_artist: usize,
        _pop_begin: u8,
        _pop_end: u8,
        _cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderArtistRadioItem>, AppError> {
        self.api_calls.fetch_add(1, Ordering::Relaxed);
        self.check_outage()?;
        let seed_genre = self
            .recordings
            .iter()
            .find(|r| r.artist_mbid == artist_mbid)
            .map(|r| r.genre.clone())
            .unwrap_or_else(|| "idm".to_string());

        Ok(self
            .recordings
            .iter()
            .filter(|r| r.genre == seed_genre && r.artist_mbid != artist_mbid)
            .take(24)
            .map(|r| ProviderArtistRadioItem {
                recording_mbid: r.mbid.clone(),
                similar_artist_mbid: r.artist_mbid.clone(),
                similar_artist_name: r.artist.clone(),
                total_listen_count: r.listen_count,
            })
            .collect())
    }

    async fn similar_artists(
        &self,
        artist_mbid: &str,
        limit: usize,
        _cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderArtistSim>, AppError> {
        self.api_calls.fetch_add(1, Ordering::Relaxed);
        self.check_outage()?;
        let seed_genre = self
            .recordings
            .iter()
            .find(|r| r.artist_mbid == artist_mbid)
            .map(|r| r.genre.clone())
            .unwrap_or_else(|| "breakcore".to_string());

        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for r in &self.recordings {
            if r.genre == seed_genre
                && r.artist_mbid != artist_mbid
                && seen.insert(r.artist_mbid.clone())
            {
                out.push(ProviderArtistSim {
                    artist_mbid: r.artist_mbid.clone(),
                    name: r.artist.clone(),
                    score: (600.0 - out.len() as f64 * 35.0).max(50.0),
                });
                if out.len() >= limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    async fn similar_recordings(
        &self,
        recording_mbid: &str,
        limit: usize,
        _cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingSim>, AppError> {
        self.api_calls.fetch_add(1, Ordering::Relaxed);
        self.check_outage()?;
        let seed_genre = self
            .recordings
            .iter()
            .find(|r| r.mbid == recording_mbid)
            .map(|r| r.genre.clone())
            .unwrap_or_else(|| "idm".to_string());

        Ok(self
            .recordings
            .iter()
            .filter(|r| r.genre == seed_genre && r.mbid != recording_mbid)
            .take(limit)
            .enumerate()
            .map(|(i, r)| ProviderRecordingSim {
                recording_mbid: r.mbid.clone(),
                artist: Some(r.artist.clone()),
                title: Some(r.title.clone()),
                score: (0.95 - i as f64 * 0.02).max(0.20),
            })
            .collect())
    }

    async fn similar_tags(
        &self,
        tag: &str,
        limit: usize,
        _cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderTagSim>, AppError> {
        self.api_calls.fetch_add(1, Ordering::Relaxed);
        self.check_outage()?;
        Ok(self
            .adjacent_genres
            .get(&tag.to_lowercase())
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .take(limit)
            .enumerate()
            .map(|(i, t)| ProviderTagSim {
                tag: t,
                count: 1000 - i as u64 * 200,
            })
            .collect())
    }

    async fn recording_metadata_batch(
        &self,
        recording_mbids: &[String],
        _cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingMeta>, AppError> {
        self.api_calls.fetch_add(1, Ordering::Relaxed);
        self.check_outage()?;
        let wanted: HashSet<&String> = recording_mbids.iter().collect();
        Ok(self
            .recordings
            .iter()
            .filter(|r| wanted.contains(&r.mbid))
            .map(|r| ProviderRecordingMeta {
                recording_mbid: Some(r.mbid.clone()),
                artist_mbid: Some(r.artist_mbid.clone()),
                artist: r.artist.clone(),
                title: r.title.clone(),
                // Simulate sparse duration metadata on ~20% of recordings
                duration_ms: if r.rank % 5 == 0 {
                    None
                } else {
                    Some(r.duration_ms)
                },
                release_year: Some(2022),
                tags: vec![r.genre.clone()],
                total_listen_count: None,
                total_user_count: None,
                catalog_rank: Some(r.rank),
            })
            .collect())
    }

    async fn recording_popularity_batch(
        &self,
        recording_mbids: &[String],
        _cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderPopularity>, AppError> {
        self.api_calls.fetch_add(1, Ordering::Relaxed);
        self.check_outage()?;
        let wanted: HashSet<&String> = recording_mbids.iter().collect();
        Ok(self
            .recordings
            .iter()
            .filter(|r| wanted.contains(&r.mbid))
            .map(|r| ProviderPopularity {
                mbid: r.mbid.clone(),
                total_listen_count: r.listen_count,
                total_user_count: r.user_count,
            })
            .collect())
    }

    async fn resolve_artist_mbid(
        &self,
        artist: &str,
        _cancel: &Arc<AtomicBool>,
    ) -> Result<Option<(String, String)>, AppError> {
        self.api_calls.fetch_add(1, Ordering::Relaxed);
        self.check_outage()?;
        Ok(self
            .recordings
            .iter()
            .find(|r| r.artist.eq_ignore_ascii_case(artist))
            .map(|r| (r.artist_mbid.clone(), r.artist.clone())))
    }

    async fn resolve_recording_mbid(
        &self,
        artist: &str,
        title: &str,
        _cancel: &Arc<AtomicBool>,
    ) -> Result<Option<ProviderRecordingMeta>, AppError> {
        self.api_calls.fetch_add(1, Ordering::Relaxed);
        self.check_outage()?;
        Ok(self
            .recordings
            .iter()
            .find(|r| r.artist.eq_ignore_ascii_case(artist) && r.title.eq_ignore_ascii_case(title))
            .map(|r| ProviderRecordingMeta {
                recording_mbid: Some(r.mbid.clone()),
                artist_mbid: Some(r.artist_mbid.clone()),
                artist: r.artist.clone(),
                title: r.title.clone(),
                duration_ms: Some(r.duration_ms),
                release_year: Some(2022),
                tags: vec![r.genre.clone()],
                total_listen_count: Some(r.listen_count),
                total_user_count: Some(r.user_count),
                catalog_rank: Some(r.rank),
            }))
    }

    async fn browse_artist_recordings(
        &self,
        artist_mbid: &str,
        _artist_name: &str,
        limit: usize,
        offset: usize,
        _cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingMeta>, AppError> {
        self.api_calls.fetch_add(1, Ordering::Relaxed);
        self.check_outage()?;
        Ok(self
            .recordings
            .iter()
            .filter(|r| r.artist_mbid == artist_mbid)
            .skip(offset)
            .take(limit)
            .enumerate()
            .map(|(i, r)| ProviderRecordingMeta {
                recording_mbid: Some(r.mbid.clone()),
                artist_mbid: Some(r.artist_mbid.clone()),
                artist: r.artist.clone(),
                title: r.title.clone(),
                duration_ms: Some(r.duration_ms),
                release_year: Some(2022),
                tags: vec![r.genre.clone()],
                total_listen_count: Some(r.listen_count),
                total_user_count: Some(r.user_count),
                catalog_rank: Some(offset + i + 1),
            })
            .collect())
    }

    async fn explore_lb_radio_prompt(
        &self,
        _prompt: &str,
        _mode: LbRadioMode,
        _cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingMeta>, AppError> {
        Ok(Vec::new())
    }
}

struct MockSoundCloudSource {
    recordings: Vec<SimRecording>,
}

impl MockSoundCloudSource {
    fn from_world(w: &MockListenBrainzWorld) -> Self {
        Self {
            recordings: w.recordings.clone(),
        }
    }

    fn native_track(&self, idx: usize, r: &SimRecording) -> Track {
        Track {
            id: format!("sc:ok:{idx}"),
            title: r.title.clone(),
            artist: r.artist.clone(),
            duration_ms: r.duration_ms,
            release_year: None,
            thumbnail_url: None,
            avatar_url: None,
            artist_id: None,
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: Vec::new(),
            tags: Vec::new(),
            genre_source: None,
            genre_source_level: None,
            genre_confidence: None,
            recording_mbid: None,
        }
    }
}

#[async_trait]
impl MusicSource for MockSoundCloudSource {
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<Track>, AppError> {
        let q = query.to_lowercase();
        let mut results = Vec::new();
        for (idx, r) in self.recordings.iter().enumerate() {
            let combined = format!("{} {}", r.artist, r.title).to_lowercase();
            if q.split_whitespace().all(|tok| combined.contains(tok)) {
                // Always inject a Nightcore trap upload first
                results.push(Track {
                    id: format!("sc:trap:{idx}"),
                    title: format!("{} (Nightcore Sped Up)", r.title),
                    artist: "NightcoreChannel".to_string(),
                    duration_ms: 130_000,
                    release_year: None,
                    thumbnail_url: None,
                    avatar_url: None,
                    artist_id: None,
                    artist_credits: vec![],
                    permalink_url: None,
                    playable: true,
                    unavailable_kind: None,
                    unavailable_reason: None,
                    genres: Vec::new(),
                    tags: Vec::new(),
                    genre_source: None,
                    genre_source_level: None,
                    genre_confidence: None,
                    recording_mbid: None,
                });
                // Also inject an unplayable SNIP upload before the real track if playable
                results.push(Track {
                    id: format!("sc:snip:{idx}"),
                    title: r.title.clone(),
                    artist: r.artist.clone(),
                    duration_ms: r.duration_ms,
                    release_year: None,
                    thumbnail_url: None,
                    avatar_url: None,
                    artist_id: None,
                    artist_credits: vec![],
                    permalink_url: None,
                    playable: true,
                    unavailable_kind: None,
                    unavailable_reason: None,
                    genres: Vec::new(),
                    tags: Vec::new(),
                    genre_source: None,
                    genre_source_level: None,
                    genre_confidence: None,
                    recording_mbid: None,
                });
                if r.playable {
                    results.push(Track {
                        id: format!("sc:ok:{idx}"),
                        title: format!("{} (Official Audio)", r.title),
                        artist: r.artist.clone(),
                        duration_ms: r.duration_ms,
                        release_year: None,
                        thumbnail_url: None,
                        avatar_url: None,
                        artist_id: None,
                        artist_credits: vec![],
                        permalink_url: None,
                        playable: true,
                        unavailable_kind: None,
                        unavailable_reason: None,
                        genres: Vec::new(),
                        tags: Vec::new(),
                        genre_source: None,
                        genre_source_level: None,
                        genre_confidence: None,
                        recording_mbid: None,
                    });
                }
                if results.len() >= limit {
                    break;
                }
            }
        }
        Ok(results)
    }

    async fn resolve(&self, track_id: &str) -> Result<StreamInfo, AppError> {
        if track_id.starts_with("sc:snip:") || track_id.starts_with("sc:trap:") {
            return Err(AppError::Source(
                "soundcloud preview (30s) not playable".into(),
            ));
        }
        Ok(StreamInfo {
            url: format!("https://cf-media.sndcdn.com/{track_id}.mp3"),
            mime: "audio/mpeg".to_string(),
        })
    }

    async fn artist_catalog(
        &self,
        artist_query: &str,
        limit: usize,
    ) -> Result<Vec<Track>, AppError> {
        let q = artist_query.to_lowercase();
        Ok(self
            .recordings
            .iter()
            .enumerate()
            .filter(|(_, r)| r.playable && r.artist.to_lowercase().contains(&q))
            .take(limit.max(50))
            .map(|(idx, r)| self.native_track(idx, r))
            .collect())
    }

    async fn tag_catalog(&self, tag: &str, limit: usize) -> Result<Vec<Track>, AppError> {
        let t = tag.to_lowercase();
        Ok(self
            .recordings
            .iter()
            .enumerate()
            .filter(|(_, r)| r.playable && r.genre == t)
            .take(limit.max(50))
            .map(|(idx, r)| self.native_track(idx, r))
            .collect())
    }

    async fn related_tracks(&self, track_id: &str, limit: usize) -> Result<Vec<Track>, AppError> {
        let idx: usize = track_id
            .rsplit(':')
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(usize::MAX);
        let genre = self
            .recordings
            .get(idx)
            .map(|r| r.genre.clone())
            .unwrap_or_default();
        Ok(self
            .recordings
            .iter()
            .enumerate()
            .filter(|(i, r)| r.playable && r.genre == genre && *i != idx)
            .take(limit.max(50))
            .map(|(i, r)| self.native_track(i, r))
            .collect())
    }
}

#[test]
fn handles_api_outage_via_cached_fallback_and_rapid_context_switching() {
    let pool = HttpPool::new().unwrap();
    let db = Database::open_in_memory().unwrap();
    let provider = Arc::new(MockListenBrainzWorld::new());
    let source = Arc::new(MockSoundCloudSource::from_world(&provider));
    let engine = RecommendationEngine::with_provider(
        db,
        pool.clone(),
        Config::default(),
        source,
        provider.clone(),
    );

    pool.runtime().block_on(async {
        // 1. Warm local candidate cache with a normal run
        let snap1 = engine
            .start_radio(
                RadioMode::GenreRadio {
                    genre: "Ambient".to_string(),
                },
                Some(50),
            )
            .await
            .unwrap();
        assert!(!snap1.items.is_empty());

        // 2. Simulate full ListenBrainz API outage -> engine must fall back to local cache gracefully
        provider.set_outage(true);
        let snap_fallback = engine
            .start_radio(
                RadioMode::GenreRadio {
                    genre: "Ambient".to_string(),
                },
                Some(50),
            )
            .await
            .unwrap();
        assert!(
            !snap_fallback.items.is_empty(),
            "expected cached candidate fallback during API outage"
        );
        provider.set_outage(false);

        // 3. Rapid concurrent context switching cancels obsolete sessions cleanly
        let e1 = engine.clone();
        let e2 = engine.clone();
        let h1 = tokio::spawn(async move {
            e1.start_radio(
                RadioMode::GenreRadio {
                    genre: "Jungle".to_string(),
                },
                Some(25),
            )
            .await
        });
        let h2 = tokio::spawn(async move {
            e2.start_radio(
                RadioMode::ArtistRadio {
                    artist: "IDM Artist 1".to_string(),
                },
                Some(75),
            )
            .await
        });
        let r1 = h1.await.unwrap();
        let r2 = h2.await.unwrap();
        assert!(r1.is_ok() && r2.is_ok());
        assert!(engine.snapshot().session_id >= 4);
    });
}

/** Validation: five consecutive recommendation batches per genre, measuring
consecutive-batch overlap (Jaccard + direct recording overlap), cross-genre
overlap, unique recording/artist counts, genre relevance and playable rate. */
#[test]
fn validation_five_batches_per_genre() {
    let genres = ["Breakcore", "House", "Ambient", "Industrial Ambient", "IDM"];
    let pool = HttpPool::new().unwrap();

    /* One shared DB/engine across all genres so candidate + exposure caches are
    shared — this is what makes cross-genre leak prevention meaningful. */
    let db = Database::open_in_memory().unwrap();
    let provider = Arc::new(MockListenBrainzWorld::new());
    let source = Arc::new(MockSoundCloudSource::from_world(&provider));
    let engine = RecommendationEngine::with_provider(
        db,
        pool.clone(),
        Config::default(),
        source,
        provider.clone(),
    );

    let mut per_genre_sets: Vec<HashSet<String>> = Vec::new();
    let mut all_unique_artists: HashSet<String> = HashSet::new();
    let mut total_items = 0usize;
    let mut total_playable = 0usize;
    let mut total_genre_relevant = 0usize;
    let mut max_consecutive_jaccard = 0.0f64;

    for genre in genres {
        let mut prev_keys: HashSet<String> = HashSet::new();
        let mut genre_keys: HashSet<String> = HashSet::new();

        pool.runtime().block_on(async {
            for _batch in 0..5 {
                let snap = engine
                    .start_radio(
                        RadioMode::GenreRadio {
                            genre: genre.to_string(),
                        },
                        Some(50),
                    )
                    .await
                    .unwrap();
                assert!(!snap.items.is_empty(), "empty batch for {genre}");

                let batch_keys: HashSet<String> =
                    snap.items.iter().map(|i| i.canonical_key.clone()).collect();
                total_items += snap.items.len();
                for item in &snap.items {
                    if item
                        .debug
                        .as_ref()
                        .and_then(|d| d.genre_relevance)
                        .unwrap_or(0.0)
                        >= 0.35
                    {
                        total_genre_relevant += 1;
                    }
                    if item.track.playable {
                        total_playable += 1;
                    }
                    all_unique_artists.insert(item.track.artist.to_lowercase());
                }

                if !prev_keys.is_empty() {
                    let inter = prev_keys.intersection(&batch_keys).count() as f64;
                    let union = prev_keys.union(&batch_keys).count() as f64;
                    let jac = if union > 0.0 { inter / union } else { 0.0 };
                    max_consecutive_jaccard = max_consecutive_jaccard.max(jac);
                    // At least 80% new recordings vs the previous batch.
                    let new_ratio = 1.0 - inter / prev_keys.len() as f64;
                    assert!(
                        new_ratio >= 0.80,
                        "{genre}: only {:.0}% new vs previous batch",
                        new_ratio * 100.0
                    );
                }
                prev_keys = batch_keys.clone();
                genre_keys.extend(batch_keys);
            }
        });
        per_genre_sets.push(genre_keys);
    }

    // Cross-genre overlap: Jaccard between every pair of genre key sets.
    let mut max_cross_genre_jaccard = 0.0f64;
    for i in 0..per_genre_sets.len() {
        for j in (i + 1)..per_genre_sets.len() {
            let a = &per_genre_sets[i];
            let b = &per_genre_sets[j];
            let inter = a.intersection(b).count() as f64;
            let union = a.union(b).count() as f64;
            let jac = if union > 0.0 { inter / union } else { 0.0 };
            max_cross_genre_jaccard = max_cross_genre_jaccard.max(jac);
        }
    }

    let genre_relevance_rate = total_genre_relevant as f64 / total_items as f64;
    let playable_rate = total_playable as f64 / total_items as f64;

    println!(
        "VALIDATION: items={total_items} unique_artists={} genre_relevance={:.1}% playable={:.1}% max_consecutive_jaccard={:.3} max_cross_genre_jaccard={:.3}",
        all_unique_artists.len(),
        genre_relevance_rate * 100.0,
        playable_rate * 100.0,
        max_consecutive_jaccard,
        max_cross_genre_jaccard,
    );

    assert!(genre_relevance_rate >= 0.95, "genre relevance too low");
    assert!(playable_rate >= 0.99, "playable rate too low");
    assert!(
        max_consecutive_jaccard < 0.80,
        "consecutive batches too similar: {max_consecutive_jaccard:.3}"
    );
    assert!(
        max_cross_genre_jaccard < 0.20,
        "cross-genre contamination: {max_cross_genre_jaccard:.3}"
    );
    assert!(
        all_unique_artists.len() >= genres.len() * 5,
        "too few unique artists"
    );
}
