use super::*;
use crate::recommendations::candidates::pool::PooledCandidate;
use crate::recommendations::config::RecommendationEngineConfig;
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::models::{ArtistIdentity, CandidateOrigin, CandidateSourceKind};

#[test]
fn verified_anchor_relationship_outscores_unrelated_profile_familiarity_with_broad_genre() {
    let mut snap =
        ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
    snap.cold_start_stage = ColdStartStage::EstablishedProfile;
    let template = crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);
    let mut broad_fam = template.clone();
    broad_fam.canonical_key = "broad_fam".into();
    broad_fam.artists = vec![ArtistIdentity::from_provider(
        "test",
        Some("fam"),
        "Familiar Broad Artist",
    )];
    broad_fam.genres = vec!["Electronic".into()];

    let mut fam_artist_state =
        crate::recommendations::intelligence::artist::ArtistIntelligence::new(
            &broad_fam.artists[0],
        );
    fam_artist_state.long_term_affinity = 6.0;
    fam_artist_state.short_term_affinity = 4.0;
    fam_artist_state.confidence_score = 0.8;
    snap.artists
        .artists
        .insert(broad_fam.artists[0].id.0.clone(), fam_artist_state);

    let mut anchor_linked = template;
    anchor_linked.canonical_key = "anchor_linked".into();
    anchor_linked.artists = vec![ArtistIdentity::from_provider(
        "test",
        Some("linked"),
        "Anchor Linked Artist",
    )];
    anchor_linked.genres = vec!["Electronic".into()];

    let pool = CandidatePool {
        items: vec![
            PooledCandidate {
                track: broad_fam,
                primary_origin: CandidateOrigin {
                    provider: "test".into(),
                    source_kind: CandidateSourceKind::PersonalWave,
                    station_id: None,
                    seed_ref: None,
                    raw_score: None,
                    requested_language_constraint: None,
                },
                all_origins: Vec::new(),
                seed_label: None,
                fetched_at: 100,
                source_rank: 0,
                profile_link: None,
                playable: true,
                cache_hit: false,
            },
            PooledCandidate {
                track: anchor_linked,
                primary_origin: CandidateOrigin {
                    provider: "test".into(),
                    source_kind: CandidateSourceKind::TrackRadio,
                    station_id: None,
                    seed_ref: Some("seed-track".into()),
                    raw_score: None,
                    requested_language_constraint: None,
                },
                all_origins: Vec::new(),
                seed_label: None,
                fetched_at: 100,
                source_rank: 1,
                profile_link: None,
                playable: true,
                cache_hit: false,
            },
        ],
        target_size: 2,
        created_at: 100,
    };
    let ctx = RankingContext {
        anchor_track_id: Some("seed-track".into()),
        seed_genres: vec!["Electronic".into()],
        ..RankingContext::default()
    };
    let ranked = BezdnaRankingEngine::default().rank(&pool, &snap, &ctx);
    assert_eq!(ranked[0].candidate.track.canonical_key, "anchor_linked");
    assert!(ranked[0].breakdown.final_score > ranked[1].breakdown.final_score);
}

#[test]
fn low_confidence_mismatch_with_verified_anchor_gets_bounded_bonus_while_unlinked_does_not() {
    use crate::recommendations::candidates::pool::ProfileAffinityLink;
    use crate::recommendations::models::TrackIdentity;
    use crate::sources::GenreSourceLevel;

    let snap = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
    let make = |key: &str, aid: &str, genres: &[&str], level: GenreSourceLevel| -> TrackIdentity {
        let mut t =
            crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);
        t.canonical_key = key.into();
        t.artists = vec![ArtistIdentity::from_provider("test", Some(aid), aid)];
        t.genres = genres.iter().map(|s| (*s).to_string()).collect();
        t.genre_source_level = Some(level);
        t
    };

    let anchor = make("anchor", "a0", &["Electronic"], GenreSourceLevel::Track);
    let clean = make("clean", "a1", &["Electronic"], GenreSourceLevel::Artist);
    let conflict_low = make(
        "conflict_low",
        "a2",
        &["Indie", "Pop"],
        GenreSourceLevel::Artist,
    );
    let conflict_high = make(
        "conflict_high",
        "a3",
        &["Black Metal"],
        GenreSourceLevel::Track,
    );
    let unlinked = make("unlinked", "a4", &["Black Metal"], GenreSourceLevel::Track);

    let pool = CandidatePool {
        items: vec![
            PooledCandidate {
                track: clean,
                primary_origin: CandidateOrigin {
                    provider: "test".into(),
                    source_kind: CandidateSourceKind::SimilarArtists,
                    station_id: None,
                    seed_ref: Some("a0".into()),
                    raw_score: None,
                    requested_language_constraint: None,
                },
                all_origins: Vec::new(),
                seed_label: None,
                fetched_at: 100,
                source_rank: 0,
                profile_link: Some(ProfileAffinityLink {
                    long_term_affinity: 0.7,
                    short_term_affinity: 0.7,
                    session_affinity: 0.7,
                    matched_via: format!("similar_artists:{}", anchor.artists[0].id.0),
                    additional_similar_artist_ids: Vec::new(),
                }),
                playable: true,
                cache_hit: false,
            },
            PooledCandidate {
                track: conflict_low,
                primary_origin: CandidateOrigin {
                    provider: "test".into(),
                    source_kind: CandidateSourceKind::SimilarArtists,
                    station_id: None,
                    seed_ref: Some("a0".into()),
                    raw_score: None,
                    requested_language_constraint: None,
                },
                all_origins: Vec::new(),
                seed_label: None,
                fetched_at: 100,
                source_rank: 1,
                profile_link: Some(ProfileAffinityLink {
                    long_term_affinity: 0.7,
                    short_term_affinity: 0.7,
                    session_affinity: 0.7,
                    matched_via: format!("similar_artists:{}", anchor.artists[0].id.0),
                    additional_similar_artist_ids: Vec::new(),
                }),
                playable: true,
                cache_hit: false,
            },
            PooledCandidate {
                track: conflict_high,
                primary_origin: CandidateOrigin {
                    provider: "test".into(),
                    source_kind: CandidateSourceKind::SimilarArtists,
                    station_id: None,
                    seed_ref: Some("a0".into()),
                    raw_score: None,
                    requested_language_constraint: None,
                },
                all_origins: Vec::new(),
                seed_label: None,
                fetched_at: 100,
                source_rank: 1,
                profile_link: Some(ProfileAffinityLink {
                    long_term_affinity: 0.7,
                    short_term_affinity: 0.7,
                    session_affinity: 0.7,
                    matched_via: format!("similar_artists:{}", anchor.artists[0].id.0),
                    additional_similar_artist_ids: Vec::new(),
                }),
                playable: true,
                cache_hit: false,
            },
            PooledCandidate {
                track: unlinked,
                primary_origin: CandidateOrigin {
                    provider: "test".into(),
                    source_kind: CandidateSourceKind::PersonalWave,
                    station_id: None,
                    seed_ref: None,
                    raw_score: None,
                    requested_language_constraint: None,
                },
                all_origins: Vec::new(),
                seed_label: None,
                fetched_at: 100,
                source_rank: 2,
                profile_link: None,
                playable: true,
                cache_hit: false,
            },
        ],
        target_size: 4,
        created_at: 100,
    };
    let ctx = RankingContext {
        anchor_artist_ids: vec![anchor.artists[0].id.0.clone()],
        seed_genres: vec!["Electronic".into()],
        ..RankingContext::default()
    };
    let ranked = BezdnaRankingEngine::default().rank(&pool, &snap, &ctx);
    assert_eq!(ranked[0].candidate.track.canonical_key, "clean");
    assert_eq!(ranked[1].candidate.track.canonical_key, "conflict_low");
    assert_eq!(ranked[2].candidate.track.canonical_key, "conflict_high");
    assert_eq!(ranked[3].candidate.track.canonical_key, "unlinked");
    assert!(ranked[0].breakdown.final_score > ranked[1].breakdown.final_score);
    assert!(ranked[1].breakdown.final_score > ranked[2].breakdown.final_score);
    assert!(ranked[3].breakdown.final_score < 0.50);
}
