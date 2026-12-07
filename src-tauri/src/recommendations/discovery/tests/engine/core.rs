use super::*;

#[test]
fn composition_restrictions_hold_in_every_fallback_tier() {
    use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
    use crate::recommendations::config::RecommendationEngineConfig;
    use crate::recommendations::fatigue::diagnostics::PoolReplenishStatus;
    use crate::recommendations::fatigue::persistence::FatigueSnapshot;
    use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
    use crate::recommendations::intelligence::ListeningIntelligenceEngine;
    use crate::recommendations::models::{
        ArtistIdentity, CandidateOrigin, TrackIdentity, TrackVersionKind,
    };
    use crate::recommendations::ranking::{
        config::RankingV2Config, engine::BezdnaRankingEngine, scoring::RankingContext,
    };
    use std::collections::HashSet;

    let template = crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);
    let mut original = template.clone();
    original.canonical_key = "original".into();
    original.title = "Song".into();
    original.version_kind = TrackVersionKind::Original;
    let mut remix = original.clone();
    remix.canonical_key = "remix".into();
    remix.title = "Song (Club Remix)".into();
    remix.version_kind = TrackVersionKind::Remix;
    let mut unrelated = template;
    unrelated.canonical_key = "unrelated".into();
    unrelated.title = "Another Song".into();
    unrelated.artists = vec![ArtistIdentity::from_provider(
        "test",
        Some("other"),
        "Other",
    )];

    let played_at = 100;
    let now = played_at + 1;
    let config = FatigueConfig::default();
    let mut history = FatigueSnapshot::default();
    history.tracks.record_play(
        &original,
        1_000,
        false,
        false,
        played_at,
        config.track_recovery_half_life_secs,
    );
    let cold = FatigueEngine::new(config.clone());
    let hot = FatigueEngine::from_snapshot(config, history);
    assert!(matches!(
        hot.cooldown_status(&remix, false, now),
        CooldownStatus::Active { ref reason, .. } if reason == "recording_cooldown"
    ));
    assert_eq!(
        hot.cooldown_status(&unrelated, false, now),
        CooldownStatus::Clear
    );

    for tier in [
        FallbackTier::StrongContext,
        FallbackTier::TrackRadio,
        FallbackTier::ArtistRadio,
        FallbackTier::GenreRadio,
        FallbackTier::AdjacentGenre,
        FallbackTier::UnknownWithRelationship,
        FallbackTier::RelationshipBackedConflict,
        FallbackTier::BroadGenre,
        FallbackTier::FamiliarAfterCooldown,
        FallbackTier::Degraded,
    ] {
        let mut context = ContextCompatibility::default();
        let source = match tier {
            FallbackTier::TrackRadio => CandidateSourceKind::TrackRadio,
            FallbackTier::ArtistRadio => CandidateSourceKind::ArtistRadio,
            FallbackTier::GenreRadio => CandidateSourceKind::GenreRadio,
            _ => CandidateSourceKind::Mock,
        };
        match tier {
            FallbackTier::StrongContext => {
                context.score = 0.9;
                context.confidence = 1.0;
                context.genre_match = Some(GenreMatch::Exact);
            }
            FallbackTier::TrackRadio | FallbackTier::UnknownWithRelationship => {
                context.confidence = 1.0;
                context.genre_match = Some(GenreMatch::Unknown);
                context.seed_relationship = 0.8;
                context.seed_confidence = 1.0;
            }
            FallbackTier::ArtistRadio => {
                context.confidence = 1.0;
                context.genre_match = Some(GenreMatch::Unknown);
                context.artist_relationship = 0.8;
                context.artist_confidence = 1.0;
            }
            FallbackTier::RelationshipBackedConflict => {
                context.score = 0.60;
                context.confidence = 0.85;
                context.genre_compatibility = 0.15;
                context.genre_confidence = 0.65;
                context.genre_match = Some(GenreMatch::Mismatch);
                context.artist_relationship = 0.85;
                context.artist_confidence = 0.85;
                context.evidence_state = CompatibilityState::RelationshipBackedConflict;
            }
            FallbackTier::GenreRadio | FallbackTier::BroadGenre => {
                context.confidence = 1.0;
                context.genre_match = Some(GenreMatch::BroadMatch);
                context.genre_compatibility = 0.55;
                context.genre_confidence = 0.50;
            }
            FallbackTier::AdjacentGenre => {
                context.confidence = 0.50;
                context.genre_match = Some(GenreMatch::Related);
                context.genre_compatibility = 0.60;
                context.genre_confidence = 0.50;
            }
            FallbackTier::FamiliarAfterCooldown | FallbackTier::Degraded => {}
        }
        let mut snap =
            ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
        let discovery = DiscoveryEngine::default();
        for track in [&original, &remix, &unrelated] {
            if tier == FallbackTier::FamiliarAfterCooldown {
                snap.timescales
                    .long_term
                    .tracks
                    .insert(track.canonical_key.clone(), Default::default());
            }
        }
        let run = |fatigue: &FatigueEngine, tracks: &[(&TrackIdentity, f64)], limit| {
            let origin = CandidateOrigin {
                provider: "test".into(),
                source_kind: source,
                station_id: None,
                seed_ref: None,
                raw_score: None,
                requested_language_constraint: None,
            };
            let pool = CandidatePool {
                items: tracks
                    .iter()
                    .enumerate()
                    .map(|(i, &(track, _))| PooledCandidate {
                        track: track.clone(),
                        primary_origin: origin.clone(),
                        all_origins: vec![origin.clone()],
                        seed_label: None,
                        fetched_at: now,
                        source_rank: i,
                        profile_link: None,
                        playable: true,
                        cache_hit: false,
                    })
                    .collect(),
                target_size: tracks.len(),
                created_at: now,
            };
            let mut ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(
                &pool,
                &snap,
                &RankingContext::default(),
            );
            for item in &mut ranked {
                item.breakdown.final_score = tracks[item.candidate.source_rank].1;
                item.breakdown.context_compatibility = context.clone();
            }
            let adjusted = fatigue.apply(ranked, &HashSet::new(), &HashSet::new(), limit, now);
            let diagnostics = adjusted.diagnostics.clone();
            (
                discovery.clone().select(adjusted, &snap, limit),
                diagnostics,
            )
        };
        let assert_selected = |result: &DiscoveryResult, keys: &[&str]| {
            assert_eq!(result.decisions.len(), keys.len(), "{tier:?}");
            for (decision, key) in result.decisions.iter().zip(keys) {
                assert_eq!(
                    &decision.item.item.candidate.track.canonical_key, key,
                    "{tier:?}"
                );
                assert_eq!(decision.fallback_state, format!("{tier:?}"));
            }
        };
        let assert_scheduled = |result: &DiscoveryResult| {
            assert_eq!(result.rejections.len(), 1, "{tier:?}");
            let rejected = &result.rejections[0];
            assert_eq!(rejected.item.item.candidate.track.canonical_key, "remix");
            assert!(matches!(
                rejected.reason,
                DiscoveryRejectionReason::BufferLimit
            ));
            assert_eq!(
                rejected.fallback_state.as_deref(),
                Some("recording_already_scheduled")
            );
        };
        let original = (&original, 0.95);
        let remix = (&remix, 0.85);
        let unrelated = (&unrelated, 0.75);

        let (control, _) = run(&cold, &[remix, unrelated], 2);
        assert_selected(&control, &["remix", "unrelated"]);

        let (scheduled, _) = run(&cold, &[original, remix, unrelated], 3);
        assert_selected(&scheduled, &["original", "unrelated"]);
        assert_scheduled(&scheduled);
        let (starved, _) = run(&cold, &[original, remix], 2);
        assert_selected(&starved, &["original"]);
        assert_scheduled(&starved);
        assert!(
            starved.diagnostics.needs_candidate_replenishment,
            "{tier:?}"
        );

        let (cooled, fatigue) = run(&hot, &[remix, unrelated], 2);
        assert_selected(&cooled, &["unrelated"]);
        assert_eq!(fatigue.cooldown_blocked_count, 1, "{tier:?}");
        assert_eq!(fatigue.cooldown_relaxed_count, 0, "{tier:?}");
        let (starved, fatigue) = run(&hot, &[remix], 1);
        assert_selected(&starved, &[]);
        assert_eq!(fatigue.cooldown_blocked_count, 1, "{tier:?}");
        assert!(matches!(
            fatigue.replenish_status,
            Some(PoolReplenishStatus::NeedsReplenishment { .. })
        ));
        assert!(
            starved.diagnostics.needs_candidate_replenishment,
            "{tier:?}"
        );
    }
}

#[test]
fn diversity_in_discovery_and_fallback_comparison() {
    use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
    use crate::recommendations::config::RecommendationEngineConfig;
    use crate::recommendations::fatigue::{FatigueConfig, FatigueEngine};
    use crate::recommendations::intelligence::ListeningIntelligenceEngine;
    use crate::recommendations::models::{ArtistIdentity, CandidateOrigin, CandidateSourceKind};
    use crate::recommendations::ranking::{
        config::RankingV2Config, engine::BezdnaRankingEngine, scoring::RankingContext,
    };
    use std::collections::{HashMap, HashSet};
    for scenario in ["A", "B", "C", "E"] {
        let template =
            crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);
        let origin = CandidateOrigin {
            provider: "test".into(),
            source_kind: CandidateSourceKind::TrackRadio,
            station_id: None,
            seed_ref: None,
            raw_score: None,
            requested_language_constraint: None,
        };
        let items = (0..20)
            .map(|i| {
                let mut track = template.clone();
                let artist = if scenario == "C" || i < 8 {
                    "A".to_string()
                } else if scenario == "B" && i < 16 {
                    "B".to_string()
                } else {
                    format!("tail-{i}")
                };
                track.artists = vec![ArtistIdentity::from_provider(
                    "test",
                    Some(&artist),
                    &artist,
                )];
                if scenario == "E" && (i == 8 || i == 9) {
                    let mut collaborator =
                        ArtistIdentity::from_provider("other", Some("linked-a"), "alias A");
                    collaborator.link_external_ref(
                        crate::recommendations::models::ExternalRef::new("test", "A"),
                    );
                    track.artists.push(collaborator.clone());
                    track.artists.push(collaborator);
                }
                track.title = format!("Song {i}");
                track.canonical_key = format!("track-{i}");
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
            target_size: 20,
            created_at: 100,
        };
        let snap =
            ListeningIntelligenceEngine::new(RecommendationEngineConfig::default()).snapshot();
        let mut ranked = BezdnaRankingEngine::new(RankingV2Config::default()).rank(
            &pool,
            &snap,
            &RankingContext::default(),
        );
        for item in &mut ranked {
            item.breakdown.final_score = 0.95 - item.candidate.source_rank as f64 * 0.02;
        }
        let config = FatigueConfig {
            forbid_consecutive_primary_artist: false,
            max_artist_in_last_5: usize::MAX,
            max_artist_in_last_20: usize::MAX,
            ..FatigueConfig::default()
        };
        let adjusted =
            FatigueEngine::new(config).apply(ranked, &HashSet::new(), &HashSet::new(), 20, 100);
        let anchor = pool.items[0].track.clone();
        let before_input = FatigueResult {
            items: adjusted.items.clone(),
            diagnostics: adjusted.diagnostics.clone(),
        };
        let mut baseline_engine = DiscoveryEngine::default();
        let mut modified_engine = baseline_engine.clone();
        let before = baseline_engine.select_with_projected_artists(
            before_input,
            &snap,
            10,
            GenreAffinityPreset::Balanced,
            DiscoveryPreset::Balanced,
            None,
        );
        let after = modified_engine.select_with_projected_artists(
            adjusted,
            &snap,
            10,
            GenreAffinityPreset::Balanced,
            DiscoveryPreset::Balanced,
            Some(vec![anchor.clone()]),
        );
        let mut history = vec![anchor];
        let policy =
            crate::recommendations::dive::artist_diversity::ArtistDiversityPolicy::default();
        for decision in &after.decisions {
            assert!(policy
                .check(&history, &decision.item.item.candidate.track)
                .is_ok());
            history.push(decision.item.item.candidate.track.clone());
        }
        if scenario == "A" {
            assert_eq!(after.decisions.len(), 10);
        }
        if scenario == "C" {
            assert!(after.decisions.is_empty());
            assert!(after.diagnostics.needs_candidate_replenishment);
        }
        assert!(before.decisions.windows(2).any(|w| w[0]
            .item
            .item
            .candidate
            .track
            .primary_artist_id()
            == w[1].item.item.candidate.track.primary_artist_id()));
        assert!(after.rejections.iter().any(|r| matches!(
            r.reason,
            DiscoveryRejectionReason::ArtistDiversityConsecutive
                | DiscoveryRejectionReason::ArtistDiversityShortWindow
                | DiscoveryRejectionReason::ArtistDiversityLongWindow
        )));
        for (name, result) in [("before", &before), ("after", &after)] {
            let mut counts = HashMap::<String, usize>::new();
            let mut streak = 0;
            let mut longest = 0;
            let mut last = String::new();
            let mut relevance = 0.0;
            for d in &result.decisions {
                let artist = d.item.item.candidate.track.primary_artist_name().to_owned();
                *counts.entry(artist.clone()).or_default() += 1;
                streak = if last == artist { streak + 1 } else { 1 };
                longest = longest.max(streak);
                last = artist;
                relevance += d.item.item.breakdown.final_score;
            }
            println!("{scenario} {name}: selected={} unique={} concentration={} longest={} mean_relevance={:.3} fill={}/10 starvation={} requests=0", result.decisions.len(), counts.len(), counts.values().max().copied().unwrap_or(0), longest, relevance / result.decisions.len().max(1) as f64, result.decisions.len(), result.diagnostics.needs_candidate_replenishment);
        }
    }
}
