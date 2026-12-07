use super::*;

#[test]
fn uninformative_context_does_not_block_candidates() {
    let config = DiscoveryConfig::default();

    assert_eq!(
        context_selection_tier(
            &ContextCompatibility::default(),
            FamiliarityCategory::UnexploredTerritory,
            false,
            false,
            &config,
        ),
        Some(ContextTier::Acceptable)
    );
}

#[test]
fn explicit_likes_do_not_override_confirmed_genre_mismatch() {
    let config = DiscoveryConfig::default();
    let low_context =
        ContextCompatibility::calculate(0.15, 0.5, 0.5, 1.0, 0.0, 0.0, Some(GenreMatch::Mismatch));

    assert_eq!(
        context_selection_tier(
            &low_context,
            FamiliarityCategory::FamiliarTrack,
            true,
            true,
            &config,
        ),
        None
    );
    assert_eq!(
        context_selection_tier(
            &low_context,
            FamiliarityCategory::UnexploredTerritory,
            true,
            true,
            &config,
        ),
        None
    );
    assert_eq!(
        context_selection_tier(
            &ContextCompatibility::default(),
            FamiliarityCategory::FamiliarTrack,
            true,
            true,
            &config,
        ),
        Some(ContextTier::Acceptable)
    );
}

#[test]
fn unknown_genres_require_a_confirmed_relationship_when_anchor_is_informative() {
    let config = DiscoveryConfig::default();
    let unknown_without_relationship = ContextCompatibility::default();
    let unknown_with_artist_relationship =
        ContextCompatibility::calculate(0.5, 1.0, 0.5, 0.0, 1.0, 0.0, Some(GenreMatch::Unknown));

    assert_eq!(
        context_selection_tier(
            &unknown_without_relationship,
            FamiliarityCategory::UnexploredTerritory,
            false,
            true,
            &config,
        ),
        None
    );
    assert_eq!(
        context_selection_tier(
            &unknown_with_artist_relationship,
            FamiliarityCategory::RelatedArtist,
            false,
            true,
            &config,
        ),
        Some(ContextTier::Preferred)
    );
}

#[test]
fn fallback_tier_respects_track_artist_genre_adjacency_unknown_and_familiar_order() {
    let config = DiscoveryConfig::default();
    let strongly_relevant =
        ContextCompatibility::calculate(1.0, 0.5, 0.5, 1.0, 0.0, 0.0, Some(GenreMatch::Exact));
    let track_radio =
        ContextCompatibility::calculate(0.5, 0.5, 1.0, 0.0, 0.0, 1.0, Some(GenreMatch::Unknown));
    let artist_radio =
        ContextCompatibility::calculate(0.5, 1.0, 0.5, 0.0, 1.0, 0.0, Some(GenreMatch::Unknown));
    let genre_radio = ContextCompatibility::calculate(
        0.55,
        0.5,
        0.5,
        1.0,
        0.0,
        0.0,
        Some(GenreMatch::BroadMatch),
    );
    let adjacent =
        ContextCompatibility::calculate(0.60, 0.5, 0.5, 0.50, 0.0, 0.0, Some(GenreMatch::Related));
    let broad_unlinked = ContextCompatibility::calculate(
        0.55,
        0.5,
        0.5,
        0.50,
        0.0,
        0.0,
        Some(GenreMatch::BroadMatch),
    );
    let unknown_with_link =
        ContextCompatibility::calculate(0.4, 0.5, 0.65, 0.25, 0.0, 0.65, Some(GenreMatch::Unknown));
    let familiar = ContextCompatibility::default();

    let tiers = [
        fallback_tier(
            &strongly_relevant,
            FamiliarityCategory::NewArtist,
            &CooldownStatus::Clear,
            false,
            false,
            false,
            &config,
        ),
        fallback_tier(
            &track_radio,
            FamiliarityCategory::NewArtist,
            &CooldownStatus::Clear,
            true,
            false,
            false,
            &config,
        ),
        fallback_tier(
            &artist_radio,
            FamiliarityCategory::RelatedArtist,
            &CooldownStatus::Clear,
            false,
            true,
            false,
            &config,
        ),
        fallback_tier(
            &genre_radio,
            FamiliarityCategory::NewArtist,
            &CooldownStatus::Clear,
            false,
            false,
            true,
            &config,
        ),
        fallback_tier(
            &adjacent,
            FamiliarityCategory::AdjacentGenre,
            &CooldownStatus::Clear,
            false,
            false,
            false,
            &config,
        ),
        fallback_tier(
            &unknown_with_link,
            FamiliarityCategory::RelatedArtist,
            &CooldownStatus::Clear,
            false,
            false,
            false,
            &config,
        ),
        fallback_tier(
            &broad_unlinked,
            FamiliarityCategory::AdjacentGenre,
            &CooldownStatus::Clear,
            false,
            false,
            false,
            &config,
        ),
        fallback_tier(
            &familiar,
            FamiliarityCategory::FamiliarTrack,
            &CooldownStatus::Clear,
            false,
            false,
            false,
            &config,
        ),
    ];

    assert_eq!(
        tiers,
        [
            FallbackTier::StrongContext,
            FallbackTier::TrackRadio,
            FallbackTier::ArtistRadio,
            FallbackTier::GenreRadio,
            FallbackTier::AdjacentGenre,
            FallbackTier::UnknownWithRelationship,
            FallbackTier::BroadGenre,
            FallbackTier::FamiliarAfterCooldown,
        ]
    );
    assert!(FallbackTier::UnknownWithRelationship < FallbackTier::AdjacentGenre);
    assert!(FallbackTier::RelationshipBackedConflict < FallbackTier::BroadGenre);
}

#[test]
fn discovery_quotas_do_not_promote_weak_candidate_over_much_more_relevant_alternative() {
    use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
    use crate::recommendations::config::RecommendationEngineConfig;
    use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
    use crate::recommendations::intelligence::ListeningIntelligenceEngine;
    use crate::recommendations::models::{ArtistIdentity, CandidateOrigin};
    use crate::recommendations::ranking::{
        config::RankingV2Config, engine::BezdnaRankingEngine, scoring::RankingContext,
    };
    use std::collections::HashSet;

    let mut snap =
        ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
    let template = crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);

    let mut strong = template.clone();
    strong.canonical_key = "strong_rel".into();
    strong.artists = vec![ArtistIdentity::from_provider("test", Some("a1"), "Strong")];
    strong.genres = vec!["Ambient".into()];
    snap.timescales
        .long_term
        .tracks
        .insert("strong_rel".into(), Default::default());

    let mut weak = template;
    weak.canonical_key = "weak_disc".into();
    weak.artists = vec![ArtistIdentity::from_provider("test", Some("a2"), "Weak")];
    weak.genres = vec!["Electronic".into()];

    let origin = CandidateOrigin {
        provider: "test".into(),
        source_kind: CandidateSourceKind::GenreRadio,
        station_id: None,
        seed_ref: Some("Ambient".into()),
        raw_score: None,
        requested_language_constraint: None,
    };
    let pool = CandidatePool {
        items: vec![strong, weak]
            .into_iter()
            .enumerate()
            .map(|(i, track)| PooledCandidate {
                track,
                primary_origin: origin.clone(),
                all_origins: vec![origin.clone()],
                seed_label: None,
                fetched_at: 100,
                source_rank: i,
                profile_link: None,
                playable: true,
                cache_hit: false,
            })
            .collect(),
        target_size: 2,
        created_at: 100,
    };
    let mut ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(
        &pool,
        &snap,
        &RankingContext::default(),
    );
    for item in &mut ranked {
        if item.candidate.track.canonical_key == "strong_rel" {
            item.breakdown.final_score = 0.72;
            item.breakdown.context_compatibility.score = 0.85;
            item.breakdown.context_compatibility.confidence = 0.85;
            item.breakdown.context_compatibility.genre_match = Some(GenreMatch::Exact);
        } else {
            item.breakdown.final_score = 0.50;
            item.breakdown.context_compatibility.score = 0.55;
            item.breakdown.context_compatibility.confidence = 0.50;
            item.breakdown.context_compatibility.genre_match = Some(GenreMatch::BroadMatch);
        }
    }
    let fat = FatigueEngine::new(FatigueConfig::default()).apply(
        ranked,
        &HashSet::new(),
        &HashSet::new(),
        2,
        100,
    );
    let res = DiscoveryEngine::default().select(fat, &snap, 1);
    assert_eq!(res.decisions.len(), 1);
    assert_eq!(
        res.decisions[0].item.item.candidate.track.canonical_key,
        "strong_rel"
    );
}

#[test]
fn artist_graph_ignores_genre_radio_and_personal_wave_for_related_artist_edges() {
    use crate::recommendations::candidates::pool::PooledCandidate;
    use crate::recommendations::models::CandidateOrigin;

    let track = crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);
    let artist_id = track.primary_artist_id().unwrap().0.clone();
    let mut graph = DiscoveryArtistGraph::new(32);
    let genre_origin = CandidateOrigin {
        provider: "test".into(),
        source_kind: CandidateSourceKind::GenreRadio,
        station_id: None,
        seed_ref: Some("Ambient".into()),
        raw_score: None,
        requested_language_constraint: None,
    };
    let wave_origin = CandidateOrigin {
        provider: "test".into(),
        source_kind: CandidateSourceKind::PersonalWave,
        station_id: None,
        seed_ref: None,
        raw_score: None,
        requested_language_constraint: None,
    };
    let cand = PooledCandidate {
        track,
        primary_origin: genre_origin.clone(),
        all_origins: vec![genre_origin, wave_origin],
        seed_label: None,
        fetched_at: 100,
        source_rank: 0,
        profile_link: None,
        playable: true,
        cache_hit: false,
    };
    graph.ingest_candidate_context(&cand, &["seed_artist".into()]);
    assert!(graph.best_edge_to(&artist_id).is_none());
}
