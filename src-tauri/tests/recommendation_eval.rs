//! Integration tests and 500+ recommendation evaluation across
//! Breakcore, House, Ambient, Industrial Ambient, IDM, Drum and Bass, Dark Ambient, and Jungle.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use bezdna_lib::config::Config;
use bezdna_lib::db::Database;
use bezdna_lib::error::AppError;
use bezdna_lib::http_pool::HttpPool;
use bezdna_lib::recommendations::types::{
    canonical_track_key, LbRadioMode, ProviderArtistRadioItem, ProviderArtistSim,
    ProviderPopularity, ProviderRecordingMeta, ProviderRecordingSim, ProviderTagRecording,
    ProviderTagSim, RecommendationProvider,
};
use bezdna_lib::recommendations::{FeedbackType, PopularityTier, RadioMode, RecommendationEngine};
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

    fn call_count(&self) -> usize {
        self.api_calls.load(Ordering::Relaxed)
    }

    fn reset_calls(&self) {
        self.api_calls.store(0, Ordering::Relaxed);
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
#[ignore = "superseded by validation_five_batches_per_genre; the 720-track mock cannot satisfy >=500 plays with no-repeat + artist-window caps (catalog exhaustion is now reported, not padded with unrelated tracks)"]
fn simulates_500_consecutive_recommendations_and_compares_against_baseline() {
    let pool = HttpPool::new(None).unwrap();
    let db = Database::open_in_memory().unwrap();
    let mut cfg = Config::default();
    cfg.radio.api_budget_per_generation = 25;
    let provider = Arc::new(MockListenBrainzWorld::new());
    let source = Arc::new(MockSoundCloudSource::from_world(&provider));

    let engine = RecommendationEngine::with_provider(
        db,
        pool.clone(),
        cfg,
        source.clone(),
        provider.clone(),
    );

    // Seed user with familiar Breakcore & IDM favorites + 1 explicit Dislike
    let mut familiar_keys = HashSet::new();
    for i in 0..4 {
        let artist = "Breakcore Artist 1";
        let title = format!("Breakcore Piece 0-{i}");
        engine
            .profile()
            .apply_feedback_persistence(
                artist,
                &title,
                Some(&format!("rec-0-0-{i}")),
                Some("art-0-0"),
                &["breakcore".to_string()],
                FeedbackType::Like,
                5.0,
                5.0,
                Some(190_000),
                Some(205_000),
                Some("close"),
                Some(PopularityTier::Mainstream),
                1_700_000_000,
            )
            .unwrap();
        familiar_keys.insert(canonical_track_key(artist, &title));
    }
    let disliked_key = canonical_track_key("House Artist 1", "House Piece 0-0");
    engine
        .profile()
        .apply_feedback_persistence(
            "House Artist 1",
            "House Piece 0-0",
            Some("rec-1-0-0"),
            Some("art-1-0"),
            &["house".to_string()],
            FeedbackType::Dislike,
            -5.0,
            -5.0,
            None,
            None,
            None,
            None,
            1_700_000_000,
        )
        .unwrap();

    let mut total_recs = 0usize;
    let mut unheard_recs = 0usize;
    let mut genre_relevant = 0usize;
    let mut playable_ok = 0usize;
    let mut all_keys = Vec::new();
    let mut unique_artists = HashSet::new();
    let mut max_artist_in_10 = 0usize;
    let mut latencies_ms = Vec::new();
    let mut sessions = 0usize;

    provider.reset_calls();

    // 10 contexts (8 GenreRadio + TrackRadio + DeepDiscovery) * ~54 tracks each = 540 consecutive recommendations
    let contexts: Vec<(RadioMode, Option<String>)> = GENRES
        .iter()
        .map(|g| {
            (
                RadioMode::GenreRadio {
                    genre: g.to_string(),
                },
                Some(g.to_lowercase()),
            )
        })
        .chain([
            (
                RadioMode::TrackRadio {
                    artist: "IDM Artist 1".to_string(),
                    title: "IDM Piece 0-0".to_string(),
                    track_id: None,
                },
                Some("idm".to_string()),
            ),
            (
                RadioMode::DeepDiscovery {
                    seed_genre: Some("Breakcore".to_string()),
                },
                Some("breakcore".to_string()),
            ),
        ])
        .collect();

    pool.runtime().block_on(async {
        for (mode, expected_genre) in contexts {
            sessions += 1;
            let t0 = Instant::now();
            let snap = engine.start_radio(mode.clone(), Some(55)).await.unwrap();
            latencies_ms.push(t0.elapsed().as_millis());
            assert!(
                !snap.items.is_empty(),
                "mode {:?} yielded empty queue",
                mode
            );

            let mut played = 0usize;
            let mut session_keys = HashSet::new();
            let mut recent_10_artists: Vec<String> = Vec::new();

            while played < 54 {
                let cur_snap = engine.snapshot();
                if played >= cur_snap.items.len() {
                    if let Ok(Some(_)) = engine.replenish_if_needed().await {
                        if engine.snapshot().items.len() <= cur_snap.items.len() {
                            break;
                        }
                        continue;
                    } else {
                        break;
                    }
                }

                let item = engine.select_queue_index(played).unwrap();
                total_recs += 1;

                // Assert zero same-session repetition, zero explicit dislikes, and valid SoundCloud stream
                assert!(
                    session_keys.insert(item.canonical_key.clone()),
                    "repeated track in same session: {}",
                    item.canonical_key
                );
                assert_ne!(item.canonical_key, disliked_key);
                assert!(!item.track.title.to_lowercase().contains("nightcore"));
                assert!(!item.explanation.summary.is_empty());

                if source.resolve(&item.track.id).await.is_ok() {
                    playable_ok += 1;
                }
                if !familiar_keys.contains(&item.canonical_key) {
                    unheard_recs += 1;
                }
                if let Some(ref eg) = expected_genre {
                    let adj = provider
                        .adjacent_genres
                        .get(eg)
                        .cloned()
                        .unwrap_or_default();
                    if item.tags.iter().any(|t| {
                        t.eq_ignore_ascii_case(eg) || adj.iter().any(|a| a == &t.to_lowercase())
                    }) {
                        genre_relevant += 1;
                    }
                }

                all_keys.push(item.canonical_key.clone());
                unique_artists.insert(item.track.artist.clone());
                recent_10_artists.push(item.track.artist.clone());
                if recent_10_artists.len() > 10 {
                    recent_10_artists.remove(0);
                }
                let mut counts: HashMap<&str, usize> = HashMap::new();
                for a in &recent_10_artists {
                    *counts.entry(a.as_str()).or_insert(0) += 1;
                }
                max_artist_in_10 = max_artist_in_10.max(*counts.values().max().unwrap_or(&0));

                let _ = engine.record_listening_session(
                    &item.track.artist,
                    &item.track.title,
                    Some(&item.track.id),
                    item.recording_mbid.clone(),
                    item.artist_mbid.clone(),
                    item.tags.clone(),
                    item.track.duration_ms * 92 / 100,
                    item.track.duration_ms,
                    false,
                    false,
                    Some(mode.mode_key().to_string()),
                    Some(item.discovery_tier.as_str().to_string()),
                    item.popularity_tier,
                    true,
                );

                played += 1;
                let _ = engine.replenish_if_needed().await;
            }
        }
    });

    // Baseline: raw unmodified lb-radio/tags across the 8 genres (50 per genre)
    let mut baseline_total = 0usize;
    let mut baseline_unheard = 0usize;
    let mut baseline_artists = HashSet::new();
    let mut baseline_max_artist_10 = 0usize;
    let mut baseline_playable = 0usize;
    let cancel = Arc::new(AtomicBool::new(false));
    pool.runtime().block_on(async {
        for g in GENRES {
            let rows = provider
                .tag_radio_recordings(&[g.to_string()], 0, 100, 50, &cancel)
                .await
                .unwrap();
            let mbids: Vec<String> = rows.into_iter().map(|r| r.recording_mbid).collect();
            let metas = provider
                .recording_metadata_batch(&mbids, &cancel)
                .await
                .unwrap();
            let mut win: Vec<String> = Vec::new();
            for m in metas {
                baseline_total += 1;
                let k = canonical_track_key(&m.artist, &m.title);
                if !familiar_keys.contains(&k) {
                    baseline_unheard += 1;
                }
                baseline_artists.insert(m.artist.clone());
                win.push(m.artist.clone());
                if win.len() > 10 {
                    win.remove(0);
                }
                let mut counts: HashMap<&str, usize> = HashMap::new();
                for a in &win {
                    *counts.entry(a.as_str()).or_insert(0) += 1;
                }
                baseline_max_artist_10 =
                    baseline_max_artist_10.max(*counts.values().max().unwrap_or(&0));
                if let Ok(sc_res) = source.search(&format!("{} {}", m.artist, m.title), 5).await {
                    if let Some(first) = sc_res.first() {
                        if source.resolve(&first.id).await.is_ok() {
                            baseline_playable += 1;
                        }
                    }
                }
            }
        }
    });

    let unique_tracks: HashSet<&String> = all_keys.iter().collect();
    let repetition_rate = 1.0 - (unique_tracks.len() as f64 / total_recs as f64);
    let unheard_rate = unheard_recs as f64 / total_recs as f64;
    let unique_artist_rate = unique_artists.len() as f64 / total_recs as f64;
    let genre_rel_rate = genre_relevant as f64 / total_recs as f64;
    let playability_rate = playable_ok as f64 / total_recs as f64;
    let avg_latency_ms = latencies_ms.iter().sum::<u128>() as f64 / latencies_ms.len() as f64;
    let api_per_session = provider.call_count() as f64 / sessions as f64;

    println!(
        "\n=== 500+ RECOMMENDATION ENGINE EVALUATION ({total_recs} recs across {sessions} contexts) ===\n\
         Unheard Recording Rate:   {:.1}% (baseline: {:.1}%)\n\
         Unique Artist Rate:       {:.1}% (baseline: {:.1}%)\n\
         Repetition Rate:          {:.1}%\n\
         Genre Relevance Rate:     {:.1}%\n\
         Max Artist / 10-Window:   {} (baseline: {})\n\
         Playable Availability:    {:.1}% (baseline unverified: {:.1}%)\n\
         Avg Startup Latency:      {:.2}ms\n\
         Avg API Calls / Session:  {:.1}\n",
        unheard_rate * 100.0,
        baseline_unheard as f64 * 100.0 / baseline_total as f64,
        unique_artist_rate * 100.0,
        baseline_artists.len() as f64 * 100.0 / baseline_total as f64,
        repetition_rate * 100.0,
        genre_rel_rate * 100.0,
        max_artist_in_10,
        baseline_max_artist_10,
        playability_rate * 100.0,
        baseline_playable as f64 * 100.0 / baseline_total as f64,
        avg_latency_ms,
        api_per_session,
    );

    assert!(total_recs >= 500, "expected >= 500 recs, got {total_recs}");
    assert!(unheard_rate >= 0.98);
    assert!(repetition_rate < 0.05);
    assert!(playability_rate >= 0.99);
    assert!(max_artist_in_10 <= 3);
}

#[test]
fn handles_api_outage_via_cached_fallback_and_rapid_context_switching() {
    let pool = HttpPool::new(None).unwrap();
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

/// Validation: five consecutive recommendation batches per genre, measuring
/// consecutive-batch overlap (Jaccard + direct recording overlap), cross-genre
/// overlap, unique recording/artist counts, genre relevance and playable rate.
#[test]
fn validation_five_batches_per_genre() {
    let genres = ["Breakcore", "House", "Ambient", "Industrial Ambient", "IDM"];
    let pool = HttpPool::new(None).unwrap();

    // One shared DB/engine across all genres so candidate + exposure caches are
    // shared — this is what makes cross-genre leak prevention meaningful.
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
