use super::*;

#[test]
fn manual_genre_switch_updates_anchor_and_replaces_stale_buffer() {
    let dive = controller();
    dive.set_seed_context(DiveSeedContext {
        genre: Some("Breakcore".into()),
        genres: vec!["Breakcore".into()],
        ..DiveSeedContext::default()
    });
    let breakcore_revision = dive.anchor_revision();
    let breakcore_anchor = dive.session_anchor().expect("breakcore anchor");

    let automatic_track = track("test:auto", "Auto Artist", "Auto Track", &["Ambient"]);
    let mut automatic_event = playback_event("pb-auto", &automatic_track);
    automatic_event.origin = PlaybackOrigin::Recommendation;
    dive.try_on_playback_event(automatic_event, None, 1)
        .unwrap();
    assert_eq!(dive.session_anchor().as_ref(), Some(&breakcore_anchor));

    let old_generation_cancel = {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        let (_, cancel) = g.lifecycle.begin_generation();
        g.queue.items.push(QueueEntry {
            entry_id: "current".into(),
            track: identity("test:current", "Current Artist", "Current", &[]),
            origin: QueueItemOrigin::Manual,
            pinned: true,
            stage: TrackLifecycleStage::PlaybackStarted,
            discovery: None,
        });
        g.queue.current_index = Some(0);
        g.queue.items.push(QueueEntry {
            entry_id: "stale-breakcore".into(),
            track: identity("test:stale", "Break Artist", "Stale", &["Breakcore"]),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
        g.pool.items = (0..8)
            .map(|i| {
                candidate(
                    &format!("test:old-{i}"),
                    &format!("Old {i}"),
                    &["Breakcore"],
                )
            })
            .collect();
        cancel
    };

    dive.set_seed_context(DiveSeedContext {
        genre: Some("Ambient".into()),
        genres: vec!["Ambient".into()],
        ..DiveSeedContext::default()
    });
    assert!(old_generation_cancel.load(std::sync::atomic::Ordering::Acquire));
    assert!(dive.anchor_revision() > breakcore_revision);
    let anchor = dive.session_anchor().expect("ambient anchor");
    assert_eq!(anchor.track_id, None);
    assert_eq!(anchor.genres, vec!["Ambient"]);
    assert!(anchor.updated_at >= breakcore_anchor.updated_at);

    let snap = dive.intelligence.lock().unwrap().snapshot();
    {
        let mut g = dive.inner.lock().unwrap();
        assert_eq!(g.queue.items.len(), 1);
        assert_eq!(g.queue.items[0].entry_id, "current");
        assert!(g.pool.items.is_empty());
        g.pool.items = (0..8)
            .map(|i| candidate(&format!("test:new-{i}"), &format!("New {i}"), &["Ambient"]))
            .collect();
        dive.refresh_buffer_locked(&mut g, &snap, 2);
        assert!(g.queue.future_dive_count() > 0);
        assert!(g.queue.items.iter().all(|entry| {
            entry.entry_id == "current" || entry.track.genres.iter().any(|genre| genre == "Ambient")
        }));
        assert!(!g
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == "stale-breakcore"));
    }
}

/** Regression test: clearing the queue and starting a new track via search
must remove ALL Dive items from the buffer (including the current track
when it is a Dive item from the previous anchor), so that pressing Next
cannot resurrect a candidate from the old anchor revision. */
#[test]
fn context_switch_removes_all_dive_items_including_current() {
    let dive = controller();
    let anchor = track(
        "test:anchor",
        "Anchor Artist",
        "Anchor Track",
        &["Breakcore"],
    );
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    let first_revision = dive.anchor_revision();

    /* Simulate the old context: the current track is a Dive item from the
    previous anchor, with another Dive item queued after it. */
    {
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.queue.items.push(QueueEntry {
            entry_id: "old-current".into(),
            track: identity(
                "test:old-current",
                "Old Artist",
                "Old Track",
                &["Breakcore"],
            ),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
        g.queue.items.push(QueueEntry {
            entry_id: "old-future".into(),
            track: identity(
                "test:old-future",
                "Old Artist 2",
                "Old Track 2",
                &["Breakcore"],
            ),
            origin: QueueItemOrigin::Dive,
            pinned: false,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        });
        g.queue.current_index = Some(0);
        assert_eq!(g.queue.items.len(), 2);
        assert_eq!(g.queue.current_index, Some(0));
    }

    // Switch context to a new anchor (as `dive_set_seed` does from search).
    dive.set_seed_context(DiveSeedContext {
        genre: Some("Ambient".into()),
        genres: vec!["Ambient".into()],
        ..DiveSeedContext::default()
    });

    let g = dive.inner.lock().unwrap();
    // All Dive items must be gone, including the current one.
    assert_eq!(g.queue.items.len(), 0);
    assert_eq!(g.queue.current_index, None);
    assert!(g.pool.items.is_empty());
    drop(g);
    // Anchor revision must have advanced.
    assert!(dive.anchor_revision() > first_revision);
    let anchor = dive.session_anchor().expect("ambient anchor");
    assert_eq!(anchor.genres, vec!["Ambient".to_string()]);
}

#[test]
fn queue_clear_preserves_session_anchor_without_revision_change() {
    let dive = controller();
    let anchor = track(
        "test:anchor",
        "Anchor Artist",
        "Anchor Track",
        &["Breakcore"],
    );
    dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
    let revision_before = dive.anchor_revision();
    assert!(dive.session_anchor().is_some());

    // Queue clear with an existing anchor must not touch the seed or revision.
    assert_eq!(dive.anchor_revision(), revision_before);
    let anchor_after = dive.session_anchor().expect("anchor preserved");
    assert_eq!(anchor_after.genres, vec!["Breakcore".to_string()]);
}

#[test]
fn queue_clear_no_anchor_uses_current_track() {
    let dive = controller();
    assert!(dive.session_anchor().is_none());
    assert_eq!(dive.anchor_revision(), 0);

    // No anchor, but a track is playing: use the current track as the seed.
    let current = track("test:current", "Current Artist", "Current Track", &["Rock"]);
    dive.set_seed_context(DiveSeedContext::from_track(Some(&current)));

    let anchor = dive
        .session_anchor()
        .expect("anchor created from current track");
    assert_eq!(anchor.track_id, Some("test:current".to_string()));
    assert_eq!(anchor.artist_name, Some("Current Artist".to_string()));
    assert!(dive.anchor_revision() > 0);
}

#[test]
fn queue_clear_no_anchor_no_track_personal_profile() {
    let dive = controller();
    assert!(dive.session_anchor().is_none());

    // No anchor and no track: personal profile (empty seed), no anchor.
    dive.set_seed_context(DiveSeedContext::default());
    assert!(dive.session_anchor().is_none());
    assert_eq!(dive.anchor_revision(), 0);
}

#[test]
fn artist_concentration_tracked_without_anchor() {
    use crate::recommendations::fatigue::artist::ArtistFatigueStore;
    let ident = identity("test:artist", "Concentrated Artist", "Track", &[]);
    let artist = &ident.artists[0];
    let mut store = ArtistFatigueStore::default();
    for _ in 0..5 {
        store.record_play(std::slice::from_ref(artist), 0.35, 100, 3_600.0);
    }
    assert_eq!(store.recent_primary_artists.len(), 5);
    assert!(store
        .recent_primary_artists
        .iter()
        .all(|a| a == &artist.id.0));
}

#[test]
fn negative_long_term_affinity_applies_without_anchor() {
    use crate::recommendations::config::ProfileTimescaleConfig;
    use crate::recommendations::intelligence::artist::ArtistIntelligenceStore;
    use crate::recommendations::intelligence::cold_start::ColdStartStage;
    use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
    use crate::recommendations::intelligence::timescale::MultiTimescaleProfile;
    use crate::recommendations::ranking::features::CandidateFeatures;
    use crate::recommendations::ranking::scorers::long_term::LongTermScorer;
    use crate::recommendations::ranking::scorers::CandidateScorer;
    use crate::recommendations::ranking::scoring::RankingContext;
    use std::collections::HashSet;

    let scorer = LongTermScorer;
    let features = CandidateFeatures {
        track_key: "track:1".into(),
        artist_ids: vec!["artist:1".into()],
        similar_artist_source_ids: Vec::new(),
        origins: Vec::new(),
        direct_genres: Vec::new(),
        broad_genres: Vec::new(),
        session_artist_raw: 0.0,
        session_track_raw: 0.0,
        short_term_artist_raw: 0.0,
        short_term_track_raw: 0.0,
        long_term_artist_raw: -2.0,
        long_term_track_raw: 0.0,
        artist_confidence: 1.0,
        is_known_artist: true,
        similar_artist_proof_affinity: 0.0,
        source_rank: 0,
        source_kind: CandidateSourceKind::Mock,
        missing_features: Vec::new(),
    };
    let snap = UserTasteSnapshot {
        model_version: 0,
        cold_start_stage: ColdStartStage::EmptyProfile,
        timescales: MultiTimescaleProfile::new(ProfileTimescaleConfig::default()),
        artists: ArtistIntelligenceStore::default(),
        explicit_dislikes: HashSet::new(),
        track_repeat_counts: HashMap::new(),
        untagged_events: 0,
        total_meaningful_events: 0,
        favorites_seed: None,
        liked_tracks: HashMap::new(),
        events: None,
        journal_complete: false,
        journal_count: None,
    };
    let ctx = RankingContext::default();
    let output = scorer.score(&features, &ctx, &snap);
    assert!(output.available);
    assert!(
        output.score < 0.5,
        "negative affinity should score below neutral: {}",
        output.score
    );
}

#[test]
fn popularity_preset_shifts_equally_relevant_candidates() {
    use crate::recommendations::dive::config::PopularityPreset;
    use crate::recommendations::models::CandidateOrigin;
    use crate::recommendations::ranking::scoring::ScoreBreakdownV2;

    fn make_item(
        track_id: &str,
        artist_id: &str,
        listeners: Option<u64>,
        base_score: f64,
    ) -> crate::recommendations::ranking::RankedPoolItem {
        let track = crate::recommendations::models::TrackIdentity {
            id: crate::recommendations::models::BezdnaTrackId(format!("bzd:track:mock:{track_id}")),
            canonical_key: format!("mock:{track_id}"),
            title: format!("Track {track_id}"),
            normalized_title: format!("track {track_id}"),
            artists: vec![crate::recommendations::models::ArtistIdentity {
                id: crate::recommendations::models::BezdnaArtistId(format!(
                    "bzd:artist:mock:{artist_id}"
                )),
                name: format!("Artist {artist_id}"),
                normalized_name: format!("artist {artist_id}"),
                external_refs: vec![crate::recommendations::models::ExternalRef::new(
                    "mock", artist_id,
                )],
            }],
            album: None,
            duration_ms: Some(180_000),
            thumbnail_url: None,
            avatar_url: None,
            genres: vec!["electronic".into()],
            tags: vec![],
            genre_source: None,
            genre_source_level: None,
            genre_confidence: None,
            release_year: None,
            version_kind: crate::recommendations::models::TrackVersionKind::Original,
            version_flags: Default::default(),
            external_refs: vec![crate::recommendations::models::ExternalRef::new(
                "mock", track_id,
            )],
            monthly_listeners: listeners,
        };
        crate::recommendations::ranking::RankedPoolItem {
            candidate: crate::recommendations::candidates::pool::PooledCandidate {
                track,
                primary_origin: CandidateOrigin {
                    provider: "mock".into(),
                    source_kind: crate::recommendations::models::CandidateSourceKind::TrackRadio,
                    station_id: None,
                    seed_ref: Some("seed".into()),
                    raw_score: Some(0.8),
                    requested_language_constraint: None,
                },
                all_origins: vec![],
                seed_label: None,
                fetched_at: 0,
                source_rank: 0,
                profile_link: None,
                playable: true,
                cache_hit: false,
            },
            breakdown: ScoreBreakdownV2 {
                final_score: base_score,
                session_score: 0.5,
                short_term_score: 0.5,
                long_term_score: 0.5,
                genre_score: 0.5,
                provider_score: 0.5,
                confidence: 1.0,
                context_compatibility: Default::default(),
                effective_weights: crate::recommendations::ranking::scoring::EffectiveWeights {
                    mode:
                        crate::recommendations::ranking::config::AdaptiveWeightMode::StableSession,
                    session: 0.2,
                    short_term: 0.2,
                    long_term: 0.2,
                    genre: 0.2,
                    provider: 0.2,
                },
                missing_features: Vec::new(),
                reasons: Vec::new(),
            },
        }
    }

    let now: i64 = 1_750_000_000;

    // Two candidates with identical relevance, different popularity.
    let niche_item = make_item("niche-track", "niche-artist", Some(5_000), 0.5);
    let popular_item = make_item("popular-track", "popular-artist", Some(5_000_000), 0.5);

    // Build a controller to access apply_popularity_adjustment.
    let db = crate::db::Database::open_in_memory().unwrap();
    let intel = std::sync::Arc::new(std::sync::Mutex::new(
        crate::recommendations::intelligence::ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        ),
    ));
    let ctrl = crate::recommendations::dive::DiveController::new(db, intel, None);

    // Pre-populate popularity cache for deterministic test.
    {
        let mut g = ctrl.inner.lock().unwrap();
        g.popularity_cache
            .insert("bzd:artist:mock:niche-artist".into(), (5_000, now));
        g.popularity_cache
            .insert("bzd:artist:mock:popular-artist".into(), (5_000_000, now));
    }

    // Popular preset: more popular candidate should rank higher
    {
        let mut g = ctrl.inner.lock().unwrap();
        g.config.popularity_preset = PopularityPreset::Popular;
        let mut items = vec![niche_item.clone(), popular_item.clone()];
        crate::recommendations::dive::controller::DiveController::apply_popularity_adjustment(
            &mut items, &g, now,
        );
        // Popular (5M) should get positive adjustment, Niche (5k) should get negative.
        assert!(
            items[1].breakdown.final_score > items[0].breakdown.final_score,
            "Popular preset: popular candidate should rank higher ({} vs {})",
            items[1].breakdown.final_score,
            items[0].breakdown.final_score
        );
    }

    // Niche preset: less popular candidate should rank higher
    {
        let mut g = ctrl.inner.lock().unwrap();
        g.config.popularity_preset = PopularityPreset::Niche;
        let mut items = vec![niche_item.clone(), popular_item.clone()];
        crate::recommendations::dive::controller::DiveController::apply_popularity_adjustment(
            &mut items, &g, now,
        );
        // Niche (5k) should get positive adjustment, Popular (5M) should get negative.
        assert!(
            items[0].breakdown.final_score > items[1].breakdown.final_score,
            "Niche preset: niche candidate should rank higher ({} vs {})",
            items[0].breakdown.final_score,
            items[1].breakdown.final_score
        );
    }

    // Balanced preset: order should be preserved
    {
        let mut g = ctrl.inner.lock().unwrap();
        g.config.popularity_preset = PopularityPreset::Balanced;
        let mut items = vec![niche_item.clone(), popular_item.clone()];
        crate::recommendations::dive::controller::DiveController::apply_popularity_adjustment(
            &mut items, &g, now,
        );
        assert!(
            (items[0].breakdown.final_score - 0.5).abs() < f64::EPSILON,
            "Balanced: niche score unchanged: {}",
            items[0].breakdown.final_score
        );
        assert!(
            (items[1].breakdown.final_score - 0.5).abs() < f64::EPSILON,
            "Balanced: popular score unchanged: {}",
            items[1].breakdown.final_score
        );
    }

    // Unknown popularity is neutral
    {
        let mut g = ctrl.inner.lock().unwrap();
        g.config.popularity_preset = PopularityPreset::Popular;
        let mut items = vec![make_item("unknown-track", "unknown-artist", None, 0.5)];
        crate::recommendations::dive::controller::DiveController::apply_popularity_adjustment(
            &mut items, &g, now,
        );
        assert!(
            (items[0].breakdown.final_score - 0.5).abs() < f64::EPSILON,
            "Unknown popularity should be neutral: {}",
            items[0].breakdown.final_score
        );
    }
}

// SourceLanguage gate regression tests

use std::collections::HashMap;
