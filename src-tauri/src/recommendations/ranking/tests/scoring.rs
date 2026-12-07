use super::*;
use crate::recommendations::models::CandidateOrigin;

fn features(
    artist_ids: &[&str],
    similar_artist_source_ids: &[&str],
    origins: Vec<CandidateOrigin>,
) -> CandidateFeatures {
    CandidateFeatures {
        track_key: "track".into(),
        artist_ids: artist_ids.iter().map(|id| (*id).into()).collect(),
        similar_artist_source_ids: similar_artist_source_ids
            .iter()
            .map(|id| (*id).into())
            .collect(),
        origins,
        direct_genres: Vec::new(),
        broad_genres: Vec::new(),
        session_artist_raw: 0.0,
        session_track_raw: 0.0,
        short_term_artist_raw: 0.0,
        short_term_track_raw: 0.0,
        long_term_artist_raw: 0.0,
        long_term_track_raw: 0.0,
        artist_confidence: 0.0,
        is_known_artist: false,
        similar_artist_proof_affinity: 0.0,
        source_rank: 0,
        source_kind: CandidateSourceKind::Mock,
        missing_features: Vec::new(),
    }
}

fn origin(source_kind: CandidateSourceKind, seed_ref: Option<&str>) -> CandidateOrigin {
    CandidateOrigin {
        provider: "yandex".into(),
        source_kind,
        station_id: None,
        seed_ref: seed_ref.map(str::to_string),
        raw_score: None,
        requested_language_constraint: None,
    }
}

#[test]
fn context_compatibility_uses_confidence_weighted_fusion() {
    let compatibility = ContextCompatibility::evaluate(
        1.0,
        0.8,
        0.5,
        0.4,
        0.7,
        0.5,
        0.0,
        0.3,
        Some(GenreMatch::Thematic),
    );

    let w_g = 0.60 * 0.7;
    let w_a = 0.55 * 0.5;
    let expected_score = (w_g * 1.0 + w_a * 0.8) / (w_g + w_a);
    let expected_conf = 1.0 - (1.0 - 0.7) * (1.0 - 0.5);
    assert!((compatibility.score - expected_score).abs() < 1e-12);
    assert!((compatibility.confidence - expected_conf).abs() < 1e-12);
    assert_eq!(compatibility.genre_match, Some(GenreMatch::Thematic));
    assert_eq!(
        compatibility.evidence_state,
        CompatibilityState::ConfirmedCompatible
    );
}

#[test]
fn context_compatibility_clamps_components_and_handles_non_finite_values() {
    let clamped = ContextCompatibility::calculate(-1.0, 2.0, 0.5, f64::NAN, 1.0, -1.0, None);
    assert_eq!(clamped.genre_compatibility, 0.0);
    assert_eq!(clamped.artist_relationship, 1.0);
    assert_eq!(clamped.seed_relationship, 0.5);
    assert_eq!(clamped.score, 1.0);
    assert_eq!(clamped.confidence, 1.0);
    assert_eq!(clamped.genre_confidence, 0.0);
    assert_eq!(clamped.artist_confidence, 1.0);
    assert_eq!(clamped.seed_confidence, 0.0);

    let non_finite = ContextCompatibility::calculate(
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        0.0,
        0.0,
        0.0,
        None,
    );
    assert_eq!(non_finite.score, 0.5);
    assert_eq!(
        non_finite.evidence_state,
        CompatibilityState::InsufficientMetadata
    );
    assert!((0.0..=1.0).contains(&non_finite.score));
}

#[test]
fn artist_relationship_requires_confirmed_identity_or_expansion_proof() {
    let ctx = RankingContext {
        anchor_artist_ids: vec!["bzd:artist:yandex:anchor".into()],
        ..RankingContext::default()
    };
    assert_eq!(
        artist_relationship(
            &features(&["bzd:artist:yandex:anchor"], &[], Vec::new()),
            &ctx,
            None,
        ),
        (1.0, 1.0)
    );
    assert_eq!(
        artist_relationship(
            &features(&[], &["bzd:artist:yandex:anchor"], Vec::new()),
            &ctx,
            None,
        ),
        (0.85, 0.85)
    );
    assert_eq!(
        artist_relationship(
            &features(&["bzd:artist:yandex:other"], &[], Vec::new()),
            &ctx,
            None,
        ),
        (0.5, 0.0)
    );
}

#[test]
fn unverified_genre_radio_seed_cannot_supply_relationship_evidence() {
    let ctx = RankingContext {
        seed_genres: vec!["Obscure Microgenre".into()],
        ..RankingContext::default()
    };
    let candidate = features(
        &[],
        &[],
        vec![origin(
            CandidateSourceKind::GenreRadio,
            Some("obscure microgenre"),
        )],
    );
    assert_eq!(
        seed_relationship(&candidate, &ctx, Some(GenreMatch::Unknown)),
        (0.5, 0.0)
    );
}

#[test]
fn seed_relationship_confirms_matching_radio_seeds_without_double_counting() {
    let ctx = RankingContext {
        anchor_track_id: Some("ym:anchor-track".into()),
        anchor_artist_ids: vec!["bzd:artist:yandex:anchor".into()],
        anchor_artist_refs: vec![ExternalRef::new("yandex", "anchor")],
        seed_genres: vec!["Breakcore".into()],
        ..RankingContext::default()
    };
    let track_radio = features(
        &[],
        &[],
        vec![origin(
            CandidateSourceKind::TrackRadio,
            Some("ym:anchor-track"),
        )],
    );
    assert_eq!(seed_relationship(&track_radio, &ctx, None), (1.0, 1.0));

    let artist_radio = origin(CandidateSourceKind::ArtistRadio, Some("anchor"));
    let artist_radio_features = features(&[], &[], vec![artist_radio.clone(), artist_radio]);
    assert_eq!(
        seed_relationship(&artist_radio_features, &ctx, None),
        (0.95, 1.0)
    );

    let same_artist = features(
        &["bzd:artist:yandex:anchor"],
        &[],
        vec![origin(CandidateSourceKind::ArtistRadio, Some("anchor"))],
    );
    assert_eq!(seed_relationship(&same_artist, &ctx, None), (0.5, 0.0));
}

#[test]
fn personal_wave_supplies_zero_anchor_seed_confidence_and_no_anchor_is_neutral() {
    let personal_wave = features(
        &[],
        &[],
        vec![origin(CandidateSourceKind::PersonalWave, None)],
    );
    let with_anchor = RankingContext {
        seed_genres: vec!["Breakcore".into()],
        ..RankingContext::default()
    };
    assert_eq!(
        seed_relationship(&personal_wave, &with_anchor, None),
        (0.5, 0.0)
    );
    assert_eq!(
        seed_relationship(&personal_wave, &RankingContext::default(), None),
        (0.5, 0.0)
    );
}

#[test]
fn genre_mismatch_does_not_invalidate_artist_or_track_relationships() {
    let ctx = RankingContext {
        anchor_track_id: Some("ym:anchor-track".into()),
        anchor_artist_ids: vec!["bzd:artist:yandex:anchor".into()],
        ..RankingContext::default()
    };
    let candidate = features(
        &[],
        &["bzd:artist:yandex:anchor"],
        vec![origin(
            CandidateSourceKind::TrackRadio,
            Some("ym:anchor-track"),
        )],
    );

    let artist = artist_relationship(&candidate, &ctx, Some(GenreMatch::Mismatch));
    let track = track_relationship(&candidate, &ctx);
    let seed = seed_relationship(&candidate, &ctx, Some(GenreMatch::Mismatch));
    assert_eq!(artist, (0.85, 0.85));
    assert_eq!(track, (1.0, 1.0));
    assert_eq!(seed, (1.0, 1.0));

    let compat = ContextCompatibility::evaluate(
        0.15,
        artist.0,
        track.0,
        seed.0,
        0.65,
        artist.1,
        track.1,
        seed.1,
        Some(GenreMatch::Mismatch),
    );
    assert_eq!(
        compat.evidence_state,
        CompatibilityState::RelationshipBackedConflict
    );
    assert!(compat.has_confirmed_relationship());
    assert!(compat.score >= 0.45);
}

#[test]
fn confirmed_mismatch_is_distinguished_from_insufficient_metadata() {
    let mismatch = ContextCompatibility::evaluate(
        0.15,
        0.5,
        0.5,
        0.5,
        0.65,
        0.0,
        0.0,
        0.0,
        Some(GenreMatch::Mismatch),
    );
    assert_eq!(
        mismatch.evidence_state,
        CompatibilityState::ConfirmedMismatch
    );

    let noisy_mismatch = ContextCompatibility::evaluate(
        0.40,
        0.5,
        0.5,
        0.5,
        0.08,
        0.0,
        0.0,
        0.0,
        Some(GenreMatch::Mismatch),
    );
    assert_eq!(
        noisy_mismatch.evidence_state,
        CompatibilityState::InsufficientMetadata
    );
}

#[test]
fn similar_artists_and_normalized_bzd_track_ids_resolve_relationships() {
    let ctx = RankingContext {
        anchor_track_id: Some("bzd:track:yandex:100".into()),
        anchor_artist_ids: vec!["bzd:artist:yandex:art-mon".into()],
        seed_genres: vec!["Electronic".into()],
        ..RankingContext::default()
    };
    let track_cand = features(
        &[],
        &[],
        vec![origin(CandidateSourceKind::TrackRadio, Some("100"))],
    );
    assert_eq!(track_relationship(&track_cand, &ctx), (1.0, 1.0));

    let sim_cand = features(
        &[],
        &[],
        vec![origin(CandidateSourceKind::SimilarArtists, Some("art-mon"))],
    );
    assert_eq!(
        artist_relationship(&sim_cand, &ctx, Some(GenreMatch::Mismatch)),
        (0.85, 0.85)
    );
    assert_eq!(
        seed_relationship(&sim_cand, &ctx, Some(GenreMatch::Mismatch)),
        (0.85, 0.85)
    );

    let genre_radio_broad = features(
        &[],
        &[],
        vec![origin(CandidateSourceKind::GenreRadio, Some("electronic"))],
    );
    assert_eq!(
        seed_relationship(&genre_radio_broad, &ctx, Some(GenreMatch::BroadMatch)),
        (0.65, 0.65)
    );
}
