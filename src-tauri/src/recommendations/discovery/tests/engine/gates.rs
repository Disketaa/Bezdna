use super::*;

#[test]
fn discovery_respects_artist_cap_and_actual_buffer_need() {
    use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
    use crate::recommendations::config::RecommendationEngineConfig;
    use crate::recommendations::fatigue::diagnostics::PoolReplenishStatus;
    use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
    use crate::recommendations::intelligence::ListeningIntelligenceEngine;
    use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind};
    use crate::recommendations::ranking::{
        config::RankingV2Config, engine::BezdnaRankingEngine, scoring::RankingContext,
    };
    use std::collections::HashSet;

    let track = crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);
    let origin = CandidateOrigin {
        provider: "test".into(),
        source_kind: CandidateSourceKind::Mock,
        station_id: None,
        seed_ref: None,
        raw_score: None,
        requested_language_constraint: None,
    };
    let items = (0..2)
        .map(|i| {
            let mut track = track.clone();
            track.title = format!("Distinct song {i}");
            track.canonical_key = format!("distinct-{i}");
            PooledCandidate {
                track,
                primary_origin: origin.clone(),
                all_origins: vec![origin.clone()],
                seed_label: None,
                fetched_at: 100,
                source_rank: i,
                profile_link: None,
                playable: true,
                cache_hit: false,
            }
        })
        .collect();
    let pool = CandidatePool {
        items,
        target_size: 2,
        created_at: 100,
    };
    let snap = ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
    let mut ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(
        &pool,
        &snap,
        &RankingContext::default(),
    );
    for item in &mut ranked {
        item.breakdown.final_score = 0.9;
    }
    let strict = FatigueEngine::new(FatigueConfig::default()).apply_strict(
        ranked.clone(),
        &HashSet::new(),
        &HashSet::new(),
        2,
        100,
    );
    assert_eq!(strict.items.len(), 1);
    assert!(matches!(
        strict.diagnostics.replenish_status,
        Some(PoolReplenishStatus::NeedsReplenishment { .. })
    ));
    let relaxed = FatigueEngine::new(FatigueConfig::default()).apply(
        ranked.clone(),
        &HashSet::new(),
        &HashSet::new(),
        2,
        100,
    );
    assert_eq!(relaxed.items.len(), 2);
    assert!(relaxed.diagnostics.max_relaxation_used.is_some());
    let config = FatigueConfig {
        forbid_consecutive_primary_artist: false,
        max_artist_in_last_5: usize::MAX,
        max_artist_in_last_20: usize::MAX,
        ..FatigueConfig::default()
    };
    let adjusted =
        FatigueEngine::new(config).apply(ranked, &HashSet::new(), &HashSet::new(), 2, 100);
    let mut single = FatigueResult {
        items: adjusted.items.clone(),
        diagnostics: adjusted.diagnostics.clone(),
    };
    single.diagnostics.replenish_status = Some(PoolReplenishStatus::NeedsReplenishment {
        reason: "larger pool request".into(),
    });
    let result = DiscoveryEngine::default().select(single, &snap, 1);
    assert_eq!(result.decisions.len(), 1);
    assert!(!result.diagnostics.needs_candidate_replenishment);
    let result = DiscoveryEngine::default().select_with_projected_artists(
        adjusted,
        &snap,
        2,
        GenreAffinityPreset::Balanced,
        DiscoveryPreset::Balanced,
        Some(Vec::new()),
    );
    assert_eq!(result.decisions.len(), 1);
    assert!(result.diagnostics.needs_candidate_replenishment);
}

#[test]
fn dive_preset_adjustments_are_independent_and_balanced_is_neutral() {
    let exact =
        ContextCompatibility::calculate(1.0, 0.5, 0.5, 1.0, 0.0, 0.0, Some(GenreMatch::Exact));
    let unknown = ContextCompatibility::default();
    let familiar = FamiliarityCategory::FamiliarTrack;
    let new = FamiliarityCategory::NewArtist;
    assert_eq!(
        preset_adjustment(
            GenreAffinityPreset::Balanced,
            DiscoveryPreset::Balanced,
            &exact,
            familiar
        ),
        0.0
    );
    assert!(
        preset_adjustment(
            GenreAffinityPreset::Strict,
            DiscoveryPreset::Balanced,
            &exact,
            familiar
        ) > 0.0
    );
    assert!(
        preset_adjustment(
            GenreAffinityPreset::Broad,
            DiscoveryPreset::Balanced,
            &exact,
            familiar
        ) < 0.0
    );
    assert_eq!(
        preset_adjustment(
            GenreAffinityPreset::Strict,
            DiscoveryPreset::Balanced,
            &unknown,
            familiar
        ),
        0.0
    );
    assert!(
        preset_adjustment(
            GenreAffinityPreset::Balanced,
            DiscoveryPreset::Familiar,
            &exact,
            familiar
        ) > preset_adjustment(
            GenreAffinityPreset::Balanced,
            DiscoveryPreset::Familiar,
            &exact,
            new
        )
    );
    assert!(
        preset_adjustment(
            GenreAffinityPreset::Balanced,
            DiscoveryPreset::Exploratory,
            &exact,
            familiar
        ) < preset_adjustment(
            GenreAffinityPreset::Balanced,
            DiscoveryPreset::Exploratory,
            &exact,
            new
        )
    );
}

#[test]
fn test_f_indie_anchor_gates_unrelated_genres_but_keeps_adjacent_candidates() {
    let config = DiscoveryConfig::default();
    let indie_rock =
        ContextCompatibility::calculate(1.0, 0.5, 0.5, 1.0, 0.0, 0.0, Some(GenreMatch::Exact));
    let alternative =
        ContextCompatibility::calculate(0.75, 0.5, 0.5, 1.0, 0.0, 0.0, Some(GenreMatch::Related));
    let russian_hip_hop =
        ContextCompatibility::calculate(0.15, 0.5, 0.5, 1.0, 0.0, 0.0, Some(GenreMatch::Mismatch));

    assert_eq!(
        context_selection_tier(
            &indie_rock,
            FamiliarityCategory::FamiliarTrack,
            false,
            true,
            &config,
        ),
        Some(ContextTier::Preferred)
    );
    assert_eq!(
        context_selection_tier(
            &alternative,
            FamiliarityCategory::NewArtist,
            false,
            true,
            &config,
        ),
        Some(ContextTier::Acceptable)
    );
    assert_eq!(
        context_selection_tier(
            &russian_hip_hop,
            FamiliarityCategory::NewArtist,
            false,
            true,
            &config,
        ),
        None
    );
}

#[test]
fn test_h_familiar_artist_affinity_without_anchor_link_does_not_override_mismatch() {
    let config = DiscoveryConfig::default();
    let house_by_unrelated_familiar_artist = ContextCompatibility::evaluate(
        0.15,
        0.5,
        0.5,
        0.5,
        1.0,
        0.0,
        0.0,
        0.0,
        Some(GenreMatch::Mismatch),
    );

    assert!(
        house_by_unrelated_familiar_artist.confidence >= config.min_context_confidence_for_gate
    );
    assert!(house_by_unrelated_familiar_artist.score < config.min_context_compatibility);
    assert_eq!(
        context_selection_tier(
            &house_by_unrelated_familiar_artist,
            FamiliarityCategory::NewTrackFamiliarArtist,
            false,
            true,
            &config,
        ),
        None
    );
}

#[test]
fn confirmed_artist_or_track_relationship_stays_eligible_as_conflict_fallback() {
    let config = DiscoveryConfig::default();
    let mismatch_with_origin_relationship =
        ContextCompatibility::calculate(0.45, 1.0, 1.0, 1.0, 1.0, 1.0, Some(GenreMatch::Mismatch));

    assert_eq!(
        mismatch_with_origin_relationship.evidence_state,
        CompatibilityState::RelationshipBackedConflict
    );
    assert_eq!(
        context_selection_tier(
            &mismatch_with_origin_relationship,
            FamiliarityCategory::RelatedArtist,
            false,
            true,
            &config,
        ),
        Some(ContextTier::Acceptable)
    );
    assert_eq!(
        fallback_tier(
            &mismatch_with_origin_relationship,
            FamiliarityCategory::RelatedArtist,
            &CooldownStatus::Clear,
            false,
            true,
            false,
            &config,
        ),
        FallbackTier::RelationshipBackedConflict
    );
}

#[test]
fn familiarity_popularity_and_quotas_never_override_confirmed_mismatch() {
    use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
    use crate::recommendations::config::RecommendationEngineConfig;
    use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
    use crate::recommendations::intelligence::timescale::DecayedScore;
    use crate::recommendations::intelligence::ListeningIntelligenceEngine;
    use crate::recommendations::models::{ArtistIdentity, CandidateOrigin};
    use crate::recommendations::ranking::{
        config::RankingV2Config, engine::BezdnaRankingEngine, scoring::RankingContext,
    };
    use std::collections::HashSet;

    let tracks = crate::recommendations::evaluation::fixtures::offline_catalog_tracks();
    let mut familiar_mismatch = tracks[0].clone();
    familiar_mismatch.canonical_key = "fam-mismatch".into();
    familiar_mismatch.artists = vec![ArtistIdentity::from_provider(
        "yandex",
        Some("unrelated-fam"),
        "Slipknot",
    )];
    familiar_mismatch.genres = vec!["metal".into()];

    let mut compatible = tracks[1].clone();
    compatible.canonical_key = "compat-new".into();
    compatible.artists = vec![ArtistIdentity::from_provider(
        "yandex",
        Some("compat-art"),
        "Brian Eno",
    )];
    compatible.genres = vec!["ambient".into()];

    let origin = CandidateOrigin {
        provider: "yandex".into(),
        source_kind: CandidateSourceKind::PersonalWave,
        station_id: None,
        seed_ref: None,
        raw_score: None,
        requested_language_constraint: None,
    };
    let pool = CandidatePool {
        items: vec![familiar_mismatch.clone(), compatible]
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
    let mut snap =
        ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
    snap.liked_tracks.insert(
        familiar_mismatch.canonical_key.clone(),
        crate::recommendations::intelligence::LikeRecord {
            weight: 1.0,
            timestamp: 100,
            artist_shares: vec![("unrelated-fam".into(), 1.0)],
            genres: vec!["metal".into()],
        },
    );
    snap.timescales.long_term.tracks.insert(
        familiar_mismatch.canonical_key.clone(),
        DecayedScore::default(),
    );

    let ctx = RankingContext {
        seed_genres: vec!["ambient".into()],
        ..RankingContext::default()
    };
    let mut ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(&pool, &snap, &ctx);
    for item in &mut ranked {
        if item.candidate.track.canonical_key == "fam-mismatch" {
            item.breakdown.final_score = 0.99;
            item.breakdown.provider_score = 1.0;
        } else {
            item.breakdown.final_score = 0.55;
        }
    }
    let adjusted = FatigueEngine::new(FatigueConfig::default()).apply(
        ranked,
        &HashSet::new(),
        &HashSet::new(),
        2,
        100,
    );
    let res = DiscoveryEngine::default().select(adjusted, &snap, 2);

    assert!(res
        .decisions
        .iter()
        .all(|d| d.item.item.candidate.track.canonical_key != "fam-mismatch"));
    assert!(res.rejections.iter().any(|r| {
        r.item.item.candidate.track.canonical_key == "fam-mismatch"
            && matches!(r.reason, DiscoveryRejectionReason::ContextGate)
    }));
}
