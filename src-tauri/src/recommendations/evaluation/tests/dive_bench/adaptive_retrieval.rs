use super::*;

#[test]
fn phase8_adaptive_retrieval_validation_metrics() {
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use async_trait::async_trait;

    use crate::recommendations::dive::{DiveSeedContext, LanguageAffinityPreset};
    use crate::recommendations::error::RecommendationError;
    use crate::recommendations::language::LanguageHint;
    use crate::recommendations::models::{CandidateSourceKind, RecommendationCandidate};
    use crate::recommendations::providers::{
        make_candidate, CatalogPage, CatalogProvider, ProviderCapabilities,
        RecommendationCandidateProvider, TrackResolver,
    };
    use crate::sources::StreamInfo;

    struct AdaptiveScenarioProvider {
        primary_radio: Vec<TrackIdentity>,
        secondary_radio: Vec<TrackIdentity>,
        similar_artists_map: HashMap<String, Vec<ArtistIdentity>>,
        popular_by_artist: HashMap<String, Vec<TrackIdentity>>,
        discography_by_artist: HashMap<String, Vec<TrackIdentity>>,
        artists: Vec<ArtistIdentity>,
        requests: AtomicUsize,
        fail_first_anchor_radio: bool,
        delay_ms: u64,
        exhaust_primary_after: usize,
        primary_calls: AtomicUsize,
    }

    impl AdaptiveScenarioProvider {
        fn bump(&self) {
            self.requests.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[async_trait]
    impl CatalogProvider for AdaptiveScenarioProvider {
        fn provider_id(&self) -> &'static str {
            "yandex"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                personal_wave: true,
                track_radio: true,
                artist_radio: true,
                genre_radio: false,
                similar_artists: true,
                artist_popular_tracks: true,
                artist_discography: true,
                new_releases: false,
                catalog_search: false,
                stream_resolve: false,
            }
        }

        async fn search_tracks(
            &self,
            _query: &str,
            _limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            Ok(vec![])
        }

        async fn get_track(
            &self,
            _external_track_id: &str,
        ) -> Result<Option<TrackIdentity>, RecommendationError> {
            Ok(None)
        }

        async fn get_artist_popular(
            &self,
            external_artist_id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            if self.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            }
            self.bump();
            Ok(self
                .popular_by_artist
                .get(external_artist_id)
                .cloned()
                .unwrap_or_default())
        }

        async fn get_artist_discography(
            &self,
            external_artist_id: &str,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            self.get_artist_popular(external_artist_id).await
        }

        async fn get_artist_discography_page(
            &self,
            external_artist_id: &str,
            cursor: Option<&str>,
            limit: usize,
        ) -> Result<CatalogPage<Vec<TrackIdentity>>, RecommendationError> {
            if self.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            }
            self.bump();
            let offset = cursor.and_then(|c| c.parse::<usize>().ok()).unwrap_or(0);
            let tracks = self
                .discography_by_artist
                .get(external_artist_id)
                .map(|list| list.as_slice())
                .unwrap_or(&[]);
            let items: Vec<_> = tracks.iter().skip(offset).take(limit).cloned().collect();
            let next_cursor =
                (offset + items.len() < tracks.len()).then(|| (offset + items.len()).to_string());
            Ok(CatalogPage::Page { items, next_cursor })
        }

        async fn get_similar_artists(
            &self,
            external_artist_id: &str,
        ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
            if self.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            }
            self.bump();
            Ok(self
                .similar_artists_map
                .get(external_artist_id)
                .cloned()
                .unwrap_or_else(|| self.artists.clone()))
        }

        async fn get_new_releases(
            &self,
            _limit: usize,
        ) -> Result<Vec<TrackIdentity>, RecommendationError> {
            Ok(vec![])
        }
    }

    #[async_trait]
    impl RecommendationCandidateProvider for AdaptiveScenarioProvider {
        fn provider_id(&self) -> &'static str {
            "yandex"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            CatalogProvider::capabilities(self)
        }

        async fn personal_wave(
            &self,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            if self.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            }
            self.bump();
            Ok(self
                .primary_radio
                .iter()
                .take(limit)
                .cloned()
                .map(|t| {
                    let playable = t.playable_default();
                    make_candidate(
                        t,
                        "yandex",
                        CandidateSourceKind::PersonalWave,
                        Some("user:onyourwave".into()),
                        None,
                        playable,
                    )
                })
                .collect())
        }

        async fn track_radio(
            &self,
            external_track_id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            if self.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            }
            self.bump();
            let list = if external_track_id == "ym:1" || external_track_id == "1" {
                let count = self.primary_calls.fetch_add(1, Ordering::Relaxed);
                if self.fail_first_anchor_radio && count == 0 {
                    return Err(RecommendationError::ProviderUnavailable {
                        provider: "yandex".into(),
                        message: "simulated transient failure".into(),
                    });
                }
                if self.exhaust_primary_after > 0 && count >= self.exhaust_primary_after {
                    &self.primary_radio[..self.primary_radio.len().min(6)]
                } else {
                    &self.primary_radio
                }
            } else {
                &self.secondary_radio
            };
            Ok(list
                .iter()
                .take(limit)
                .cloned()
                .map(|t| {
                    let playable = t.playable_default();
                    make_candidate(
                        t,
                        "yandex",
                        CandidateSourceKind::TrackRadio,
                        Some(format!("track:{external_track_id}")),
                        Some(external_track_id.to_string()),
                        playable,
                    )
                })
                .collect())
        }

        async fn artist_radio(
            &self,
            external_artist_id: &str,
            limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            if self.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            }
            self.bump();
            let list = self
                .popular_by_artist
                .get(external_artist_id)
                .map(Vec::as_slice)
                .unwrap_or(&self.primary_radio);
            Ok(list
                .iter()
                .take(limit)
                .cloned()
                .map(|t| {
                    let playable = t.playable_default();
                    make_candidate(
                        t,
                        "yandex",
                        CandidateSourceKind::ArtistRadio,
                        Some(format!("artist:{external_artist_id}")),
                        Some(external_artist_id.to_string()),
                        playable,
                    )
                })
                .collect())
        }

        async fn genre_radio(
            &self,
            _genre: &str,
            _limit: usize,
        ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
            Ok(vec![])
        }
    }

    #[async_trait]
    impl TrackResolver for AdaptiveScenarioProvider {
        fn provider_id(&self) -> &'static str {
            "yandex"
        }

        async fn resolve_stream(
            &self,
            _external_track_id: &str,
        ) -> Result<StreamInfo, RecommendationError> {
            Err(RecommendationError::InvalidSeed("unused".into()))
        }
    }

    trait PlayableHint {
        fn playable_default(&self) -> bool;
    }
    impl PlayableHint for TrackIdentity {
        fn playable_default(&self) -> bool {
            !self.title.contains("[UNPLAYABLE]")
        }
    }

    fn make_ym_track(id: usize, artist_idx: usize, genre: &str, playable: bool) -> TrackIdentity {
        let suffix = if playable { "" } else { " [UNPLAYABLE]" };
        let raw = Track {
            id: format!("ym:{id}"),
            title: format!("Track {id}{suffix}"),
            artist: format!("Artist {artist_idx}"),
            duration_ms: 200_000,
            release_year: Some(2024),
            thumbnail_url: None,
            avatar_url: None,
            artist_id: Some(format!("{artist_idx}")),
            artist_credits: vec![],
            permalink_url: None,
            playable,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: vec![genre.to_string()],
            tags: vec![],
            genre_source: Some("musicbrainz".into()),
            genre_source_level: None,
            genre_confidence: Some(1.0),
            recording_mbid: None,
        };
        TrackIdentity::from_source_track(&raw, "yandex")
    }

    fn percentile(sorted: &[u64], pct: f64) -> u64 {
        if sorted.is_empty() {
            return 0;
        }
        let idx = ((sorted.len() - 1) as f64 * pct).round() as usize;
        sorted[idx.min(sorted.len() - 1)]
    }

    #[derive(Default)]
    struct ScenarioMetrics {
        name: &'static str,
        steps: usize,
        filled_steps: usize,
        starved_steps: usize,
        refill_latencies_ms: Vec<u64>,
        api_requests: usize,
        unique_tracks: HashSet<String>,
        relevant_tracks: usize,
        total_played: usize,
    }

    impl ScenarioMetrics {
        fn report(&self) {
            let mut lats = self.refill_latencies_ms.clone();
            lats.sort_unstable();
            let fill_rate = if self.steps > 0 {
                (self.filled_steps as f64 / self.steps as f64) * 100.0
            } else {
                0.0
            };
            let starvation_rate = if self.steps > 0 {
                (self.starved_steps as f64 / self.steps as f64) * 100.0
            } else {
                0.0
            };
            let p50 = percentile(&lats, 0.50);
            let p95 = percentile(&lats, 0.95);
            let req_per_cand = if self.unique_tracks.is_empty() {
                self.api_requests as f64
            } else {
                self.api_requests as f64 / self.unique_tracks.len() as f64
            };
            let relevance = if self.total_played > 0 {
                (self.relevant_tracks as f64 / self.total_played as f64) * 100.0
            } else {
                0.0
            };
            println!(
                "PHASE8_METRIC scenario={} fill_rate={:.1}% starvation_rate={:.1}% p50_ms={} p95_ms={} reqs={} unique_yield={} req_per_eligible={:.2} relevance={:.1}%",
                self.name, fill_rate, starvation_rate, p50, p95, self.api_requests, self.unique_tracks.len(), req_per_cand, relevance
            );
        }
    }

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        // Build rich multi-artist, multi-genre catalog (24 artists)
        let artists: Vec<ArtistIdentity> = (1..=24)
            .map(|i| {
                ArtistIdentity::from_provider("yandex", Some(&i.to_string()), format!("Artist {i}"))
            })
            .collect();
        let mut similar_artists_map: HashMap<String, Vec<ArtistIdentity>> = HashMap::new();
        similar_artists_map.insert("1".into(), artists[1..9].to_vec());
        for a in 2..=9 {
            similar_artists_map.insert(a.to_string(), artists[9..24].to_vec());
        }

        let mut popular_by_artist = HashMap::new();
        let mut discography_by_artist = HashMap::new();
        for a in 1..=24 {
            let mut pop = Vec::new();
            for t in 0..2 {
                pop.push(make_ym_track(a * 100 + t, a, "electronic", true));
            }
            popular_by_artist.insert(a.to_string(), pop);
            let mut disc = Vec::new();
            for t in 0..12 {
                disc.push(make_ym_track(a * 1000 + t, a, "electronic", true));
            }
            discography_by_artist.insert(a.to_string(), disc);
        }

        let make_seed_track = || Track {
            id: "ym:1".into(),
            title: "Anchor".into(),
            artist: "Artist 1".into(),
            duration_ms: 200_000,
            release_year: Some(2024),
            thumbnail_url: None,
            avatar_url: None,
            artist_id: Some("1".into()),
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: vec!["electronic".into()],
            tags: vec![],
            genre_source: Some("musicbrainz".into()),
            genre_source_level: None,
            genre_confidence: Some(1.0),
            recording_mbid: None,
        };

        // Scenario 1: Large pool with few eligible candidates (145 unplayable + 5 playable in primary radio)
        {
            let mut primary = Vec::new();
            for i in 0..145 {
                primary.push(make_ym_track(50_000 + i, (i % 12) + 2, "electronic", false));
            }
            for i in 0..5 {
                primary.push(make_ym_track(60_000 + i, (i % 5) + 2, "electronic", true));
            }
            let prov = Arc::new(AdaptiveScenarioProvider {
                primary_radio: primary,
                secondary_radio: (0..30)
                    .map(|i| make_ym_track(70_000 + i, (i % 18) + 6, "electronic", true))
                    .collect(),
                similar_artists_map: similar_artists_map.clone(),
                popular_by_artist: popular_by_artist.clone(),
                discography_by_artist: discography_by_artist.clone(),
                artists: artists.clone(),
                requests: AtomicUsize::new(0),
                fail_first_anchor_radio: false,
                delay_ms: 15,
                exhaust_primary_after: 0,
                primary_calls: AtomicUsize::new(0),
            });
            let reg = Arc::new(RegisteredProvider {
                id: "yandex",
                enabled: true,
                catalog: prov.clone(),
                recommendations: prov.clone(),
                resolver: prov.clone(),
            });
            let db = Database::open_in_memory().unwrap();
            let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
                Default::default(),
            )));
            let wc = DiveController::new(db, intel, Some(reg));
            wc.set_language_affinity_preset(LanguageAffinityPreset::Flexible)
                .unwrap();
            let seed_raw = make_seed_track();
            let seed_ctx = DiveSeedContext::from_track(Some(&seed_raw));
            let mut now = 1_760_000_000;
            wc.enable_with_seed(seed_ctx, now).await;
            let mut m = ScenarioMetrics {
                name: "large_pool_few_eligible",
                ..Default::default()
            };
            for step in 0..30 {
                m.steps += 1;
                now += 40;
                if let Some(entry) = wc.next_track(now) {
                    m.filled_steps += 1;
                    m.unique_tracks.insert(entry.track.canonical_key.clone());
                    m.total_played += 1;
                    if entry
                        .track
                        .genres
                        .iter()
                        .any(|g| g.eq_ignore_ascii_case("electronic"))
                    {
                        m.relevant_tracks += 1;
                    }
                    wc.on_playback_event(
                        ev(
                            &format!("s1-{step}"),
                            entry.track,
                            ListeningEventKind::PlaybackEnd,
                            now,
                            0.95,
                        ),
                        None,
                        now,
                    );
                } else {
                    m.starved_steps += 1;
                    let t0 = Instant::now();
                    wc.refill_if_needed(None, None, now).await;
                    m.refill_latencies_ms.push(t0.elapsed().as_millis() as u64);
                }
                wc.refill_if_needed(None, None, now).await;
                if let Some(lat) = wc.get_diagnostics().last_refill_latency_ms {
                    m.refill_latencies_ms.push(lat);
                }
            }
            m.api_requests = prov.requests.load(Ordering::Relaxed);
            m.report();
            assert!(
                m.filled_steps >= 25,
                "large_pool_few_eligible filled={}/{}",
                m.filled_steps,
                m.steps
            );
        }

        // Scenario 2: Rapid track skipping (every 2s, faster than 30s cooldown)
        {
            let prov = Arc::new(AdaptiveScenarioProvider {
                primary_radio: (0..18)
                    .map(|i| make_ym_track(20_000 + i, (i % 15) + 2, "electronic", true))
                    .collect(),
                secondary_radio: (0..30)
                    .map(|i| make_ym_track(21_000 + i, (i % 18) + 6, "electronic", true))
                    .collect(),
                similar_artists_map: similar_artists_map.clone(),
                popular_by_artist: popular_by_artist.clone(),
                discography_by_artist: discography_by_artist.clone(),
                artists: artists.clone(),
                requests: AtomicUsize::new(0),
                fail_first_anchor_radio: false,
                delay_ms: 15,
                exhaust_primary_after: 0,
                primary_calls: AtomicUsize::new(0),
            });
            let reg = Arc::new(RegisteredProvider {
                id: "yandex",
                enabled: true,
                catalog: prov.clone(),
                recommendations: prov.clone(),
                resolver: prov.clone(),
            });
            let db = Database::open_in_memory().unwrap();
            let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
                Default::default(),
            )));
            let wc = DiveController::new(db, intel, Some(reg));
            wc.set_language_affinity_preset(LanguageAffinityPreset::Flexible)
                .unwrap();
            let mut now = 1_760_000_000;
            let seed_track = make_seed_track();
            wc.enable_with_seed(DiveSeedContext::from_track(Some(&seed_track)), now)
                .await;
            let mut m = ScenarioMetrics {
                name: "rapid_skipping",
                ..Default::default()
            };
            for step in 0..30 {
                m.steps += 1;
                now += 2;
                if let Some(entry) = wc.next_track(now) {
                    m.filled_steps += 1;
                    m.unique_tracks.insert(entry.track.canonical_key.clone());
                    m.total_played += 1;
                    if entry
                        .track
                        .genres
                        .iter()
                        .any(|g| g.eq_ignore_ascii_case("electronic"))
                    {
                        m.relevant_tracks += 1;
                    }
                    wc.on_playback_event(
                        ev(
                            &format!("s2-{step}"),
                            entry.track,
                            ListeningEventKind::Skip,
                            now,
                            0.05,
                        ),
                        None,
                        now,
                    );
                } else {
                    m.starved_steps += 1;
                    let t0 = Instant::now();
                    wc.refill_if_needed(None, None, now).await;
                    m.refill_latencies_ms.push(t0.elapsed().as_millis() as u64);
                }
                wc.refill_if_needed(None, None, now).await;
            }
            if let Some(lat) = wc.get_diagnostics().last_refill_latency_ms {
                m.refill_latencies_ms.push(lat);
            }
            m.api_requests = prov.requests.load(Ordering::Relaxed);
            m.report();
            assert!(
                m.filled_steps >= 28,
                "rapid_skipping filled={}/{}",
                m.filled_steps,
                m.steps
            );
        }

        // Scenario 3: Language (SourceLanguage) + Artist diversity restrictions
        {
            let mut primary = Vec::new();
            for i in 0..20 {
                primary.push(make_ym_track(30_000 + i, 1, "electronic", true));
            }
            for i in 20..40 {
                primary.push(make_ym_track(30_000 + i, (i % 10) + 2, "electronic", true));
            }
            let prov = Arc::new(AdaptiveScenarioProvider {
                primary_radio: primary,
                secondary_radio: (0..30)
                    .map(|i| make_ym_track(31_000 + i, (i % 16) + 7, "electronic", true))
                    .collect(),
                similar_artists_map: similar_artists_map.clone(),
                popular_by_artist: popular_by_artist.clone(),
                discography_by_artist: discography_by_artist.clone(),
                artists: artists.clone(),
                requests: AtomicUsize::new(0),
                fail_first_anchor_radio: false,
                delay_ms: 10,
                exhaust_primary_after: 0,
                primary_calls: AtomicUsize::new(0),
            });
            let reg = Arc::new(RegisteredProvider {
                id: "yandex",
                enabled: true,
                catalog: prov.clone(),
                recommendations: prov.clone(),
                resolver: prov.clone(),
            });
            let db = Database::open_in_memory().unwrap();
            let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
                Default::default(),
            )));
            let wc = DiveController::new(db, intel, Some(reg));
            let mut now = 1_760_000_000;
            {
                let mut g = wc.inner.lock().unwrap();
                g.language_cache
                    .insert("ym:1".into(), (LanguageHint::known("rus", 0.95), now));
                for i in 0..20 {
                    g.language_cache.insert(
                        format!("ym:{}", 30_000 + i),
                        (LanguageHint::known("rus", 0.95), now),
                    );
                }
                for i in 20..40 {
                    let lang = if i % 4 == 0 { "rus" } else { "eng" };
                    g.language_cache.insert(
                        format!("ym:{}", 30_000 + i),
                        (LanguageHint::known(lang, 0.95), now),
                    );
                }
                for i in 0..30 {
                    g.language_cache.insert(
                        format!("ym:{}", 31_000 + i),
                        (LanguageHint::known("rus", 0.95), now),
                    );
                }
                for a in 1..=24 {
                    for t in 0..12 {
                        g.language_cache.insert(
                            format!("ym:{}", a * 100 + t),
                            (LanguageHint::known("rus", 0.95), now),
                        );
                        g.language_cache.insert(
                            format!("ym:{}", a * 1000 + t),
                            (LanguageHint::known("rus", 0.95), now),
                        );
                    }
                }
            }
            let seed_track_3 = make_seed_track();
            wc.enable_with_seed(DiveSeedContext::from_track(Some(&seed_track_3)), now)
                .await;
            let mut m = ScenarioMetrics {
                name: "lang_and_artist_diversity",
                ..Default::default()
            };
            for step in 0..25 {
                m.steps += 1;
                now += 40;
                if let Some(entry) = wc.next_track(now) {
                    m.filled_steps += 1;
                    m.unique_tracks.insert(entry.track.canonical_key.clone());
                    m.total_played += 1;
                    if entry
                        .track
                        .genres
                        .iter()
                        .any(|g| g.eq_ignore_ascii_case("electronic"))
                    {
                        m.relevant_tracks += 1;
                    }
                    wc.on_playback_event(
                        ev(
                            &format!("s3-{step}"),
                            entry.track,
                            ListeningEventKind::PlaybackEnd,
                            now,
                            0.95,
                        ),
                        None,
                        now,
                    );
                } else {
                    m.starved_steps += 1;
                    let t0 = Instant::now();
                    wc.refill_if_needed(None, None, now).await;
                    m.refill_latencies_ms.push(t0.elapsed().as_millis() as u64);
                }
                tokio::time::sleep(Duration::from_millis(60)).await;
            }
            if let Some(lat) = wc.get_diagnostics().last_refill_latency_ms {
                m.refill_latencies_ms.push(lat);
            }
            m.api_requests = prov.requests.load(Ordering::Relaxed);
            m.report();
            assert!(
                m.filled_steps >= 24,
                "lang_and_artist_diversity filled={}/{}",
                m.filled_steps,
                m.steps
            );
        }

        // Scenario 4: Repeated / exhausted provider responses
        {
            let primary: Vec<_> = (0..6)
                .map(|i| make_ym_track(40_000 + i, (i % 4) + 2, "electronic", true))
                .collect();
            let prov = Arc::new(AdaptiveScenarioProvider {
                primary_radio: primary,
                secondary_radio: vec![],
                similar_artists_map: HashMap::new(),
                popular_by_artist: HashMap::new(),
                discography_by_artist: HashMap::new(),
                artists: vec![],
                requests: AtomicUsize::new(0),
                fail_first_anchor_radio: false,
                delay_ms: 0,
                exhaust_primary_after: 1,
                primary_calls: AtomicUsize::new(0),
            });
            let reg = Arc::new(RegisteredProvider {
                id: "yandex",
                enabled: true,
                catalog: prov.clone(),
                recommendations: prov.clone(),
                resolver: prov.clone(),
            });
            let db = Database::open_in_memory().unwrap();
            let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
                Default::default(),
            )));
            let wc = DiveController::new(db, intel, Some(reg));
            wc.set_language_affinity_preset(LanguageAffinityPreset::Flexible)
                .unwrap();
            let mut now = 1_760_000_000;
            let seed_track = make_seed_track();
            wc.enable_with_seed(DiveSeedContext::from_track(Some(&seed_track)), now)
                .await;
            let mut m = ScenarioMetrics {
                name: "repeated_exhausted_provider",
                ..Default::default()
            };
            for step in 0..10 {
                m.steps += 1;
                now += 40;
                if let Some(entry) = wc.next_track(now) {
                    m.filled_steps += 1;
                    m.unique_tracks.insert(entry.track.canonical_key.clone());
                    m.total_played += 1;
                    if entry
                        .track
                        .genres
                        .iter()
                        .any(|g| g.eq_ignore_ascii_case("electronic"))
                    {
                        m.relevant_tracks += 1;
                    }
                    wc.on_playback_event(
                        ev(
                            &format!("s4-{step}"),
                            entry.track,
                            ListeningEventKind::PlaybackEnd,
                            now,
                            0.95,
                        ),
                        None,
                        now,
                    );
                } else {
                    m.starved_steps += 1;
                    let t0 = Instant::now();
                    wc.refill_if_needed(None, None, now).await;
                    m.refill_latencies_ms.push(t0.elapsed().as_millis() as u64);
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            m.api_requests = prov.requests.load(Ordering::Relaxed);
            m.report();
            assert!(
                m.api_requests <= 35,
                "exhausted provider caused excessive requests: {}",
                m.api_requests
            );
        }

        // Scenario 5 & 6: Slow / failed retrieval + recovery after buffer exhaustion
        {
            let prov = Arc::new(AdaptiveScenarioProvider {
                primary_radio: (0..25)
                    .map(|i| make_ym_track(80_000 + i, (i % 16) + 2, "electronic", true))
                    .collect(),
                secondary_radio: (0..25)
                    .map(|i| make_ym_track(81_000 + i, (i % 18) + 6, "electronic", true))
                    .collect(),
                similar_artists_map: similar_artists_map.clone(),
                popular_by_artist: popular_by_artist.clone(),
                discography_by_artist: discography_by_artist.clone(),
                artists: artists.clone(),
                requests: AtomicUsize::new(0),
                fail_first_anchor_radio: true,
                delay_ms: 40,
                exhaust_primary_after: 0,
                primary_calls: AtomicUsize::new(0),
            });
            let reg = Arc::new(RegisteredProvider {
                id: "yandex",
                enabled: true,
                catalog: prov.clone(),
                recommendations: prov.clone(),
                resolver: prov.clone(),
            });
            let db = Database::open_in_memory().unwrap();
            let intel = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
                Default::default(),
            )));
            let wc = DiveController::new(db, intel, Some(reg));
            wc.set_language_affinity_preset(LanguageAffinityPreset::Flexible)
                .unwrap();
            let mut now = 1_760_000_000;
            let t0 = Instant::now();
            let seed_track_5 = make_seed_track();
            wc.enable_with_seed(DiveSeedContext::from_track(Some(&seed_track_5)), now)
                .await;
            let mut m = ScenarioMetrics {
                name: "slow_failed_and_recovery",
                ..Default::default()
            };
            m.refill_latencies_ms.push(t0.elapsed().as_millis() as u64);
            // Simulate buffer exhaustion by dropping buffer & pool, then recovering
            {
                let mut g = wc.inner.lock().unwrap();
                g.queue.remove_future_dive_items();
                g.pool.items.clear();
                g.state = DiveState::Degraded;
            }
            for _step in 0..12 {
                m.steps += 1;
                now += 40;
                if let Some(entry) = wc.next_track(now) {
                    m.filled_steps += 1;
                    m.unique_tracks.insert(entry.track.canonical_key.clone());
                    m.total_played += 1;
                    if entry
                        .track
                        .genres
                        .iter()
                        .any(|g| g.eq_ignore_ascii_case("electronic"))
                    {
                        m.relevant_tracks += 1;
                    }
                } else {
                    m.starved_steps += 1;
                    let r0 = Instant::now();
                    wc.refill_after_unsuccessful_append(now).await;
                    m.refill_latencies_ms.push(r0.elapsed().as_millis() as u64);
                    if let Some(entry) = wc.next_track(now) {
                        m.filled_steps += 1;
                        m.unique_tracks.insert(entry.track.canonical_key.clone());
                        m.total_played += 1;
                        if entry
                            .track
                            .genres
                            .iter()
                            .any(|g| g.eq_ignore_ascii_case("electronic"))
                        {
                            m.relevant_tracks += 1;
                        }
                    }
                }
                wc.refill_if_needed(None, None, now).await;
            }
            m.api_requests = prov.requests.load(Ordering::Relaxed);
            m.report();
            assert!(
                m.filled_steps >= 11,
                "slow_failed_and_recovery filled={}/{}",
                m.filled_steps,
                m.steps
            );
            assert!(
                prov.primary_calls.load(Ordering::Relaxed) > 0,
                "slow_failed_and_recovery did not exercise the failing anchor request"
            );
        }
    });
}
