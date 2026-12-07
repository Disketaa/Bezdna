use super::*;
use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;

#[test]
fn original_and_remix_update_exact_and_base_records_once_each() {
    for is_remix in [false, true] {
        let mut track = offline_catalog_tracks().remove(0);
        if is_remix {
            track.title = "Roygbiv (Club Remix)".into();
            track.canonical_key =
                format!("{}::remix", TrackFatigueStore::base_recording_key(&track));
            track.version_kind = TrackVersionKind::Remix;
        }
        let base_key = TrackFatigueStore::base_recording_key(&track);
        assert_eq!(track.canonical_key != base_key, is_remix);

        let mut store = TrackFatigueStore::default();
        store.record_play(
            &track,
            if is_remix { 20_000 } else { 12_000 },
            !is_remix,
            is_remix,
            100,
            3_600.0,
        );

        let exact = &store.tracks[&track.canonical_key];
        let base = &store.base_recordings[&base_key];
        for record in [exact, base] {
            assert_eq!(record.play_timestamps.len(), 1);
            assert_eq!(record.recent_skip_count, u32::from(!is_remix));
            assert_eq!(record.replay_count, u32::from(is_remix));
        }
        if !is_remix {
            assert_eq!(exact.total_listened_ms, 12_000);
            assert_eq!(exact.fatigue_load, 1.5);
        }
    }
}

#[test]
fn original_and_bracketed_remix_share_recording_fatigue() {
    let mut original = offline_catalog_tracks().remove(0);
    original.title = "Roygbiv".into();
    original.canonical_key = TrackFatigueStore::base_recording_key(&original);
    original.version_kind = TrackVersionKind::Original;
    let mut remix = original.clone();
    remix.title = "Roygbiv (Club Remix)".into();
    remix.canonical_key = format!("{}::remix", TrackFatigueStore::base_recording_key(&remix));
    remix.version_kind = TrackVersionKind::Remix;
    let cfg = FatigueConfig::default();
    for (played, candidate) in [(&original, &remix), (&remix, &original)] {
        let mut store = TrackFatigueStore::default();
        store.record_play(
            played,
            1_000,
            false,
            false,
            100,
            cfg.track_recovery_half_life_secs,
        );
        assert!(
            store
                .track_and_recording_fatigue(candidate, false, &cfg, 100)
                .1
                > 0.0
        );
    }
    remix.title = "Roygbiv (Part Two)".into();
    assert_ne!(
        TrackFatigueStore::recording_group_key(&original),
        TrackFatigueStore::recording_group_key(&remix)
    );
}

#[test]
fn old_fatigue_snapshot_remains_readable_without_double_counting() {
    let track = offline_catalog_tracks().remove(0);
    let cfg = FatigueConfig::default();
    let mut store = TrackFatigueStore::default();
    store.record_play(
        &track,
        1_000,
        false,
        false,
        100,
        cfg.track_recovery_half_life_secs,
    );
    let expected = store
        .track_and_recording_fatigue(&track, false, &cfg, 100)
        .1;
    let mut value = serde_json::to_value(&store).unwrap();
    value.as_object_mut().unwrap().remove("recording_groups");
    let restored: TrackFatigueStore = serde_json::from_value(value).unwrap();
    assert_eq!(
        restored
            .track_and_recording_fatigue(&track, false, &cfg, 100)
            .1,
        expected
    );
}

#[test]
fn recording_cooldown_blocks_other_versions_for_six_hours() {
    let cfg = FatigueConfig::default();
    for (base_title, var_title, var_key, var_kind, check_offset) in [
        (
            "Song",
            "Song (Club Remix)",
            Some("remix"),
            TrackVersionKind::Remix,
            1,
        ),
        (
            "Song",
            "Song (Remastered)",
            None,
            TrackVersionKind::Original,
            cfg.favorite_cooldown_secs,
        ),
        (
            "Moog City",
            "moog city (ambient)",
            Some("moog_city_ambient"),
            TrackVersionKind::Original,
            60,
        ),
    ] {
        let mut original = offline_catalog_tracks().remove(0);
        original.title = base_title.into();
        original.canonical_key = TrackFatigueStore::base_recording_key(&original);
        let mut variant = original.clone();
        variant.title = var_title.into();
        if let Some(k) = var_key {
            variant.canonical_key =
                format!("{}::{k}", TrackFatigueStore::base_recording_key(&variant));
        }
        variant.version_kind = var_kind;

        assert!(
            TrackFatigueStore::same_recording(&original, &variant),
            "{var_title}"
        );
        let mut store = TrackFatigueStore::default();
        store.record_play(
            &original,
            1_000,
            false,
            false,
            100,
            cfg.track_recovery_half_life_secs,
        );
        assert!(matches!(
            store.cooldown_status(&variant, true, &cfg, 100 + check_offset),
            CooldownStatus::Active { ref reason, .. } if reason == "recording_cooldown"
        ));
        assert_eq!(
            store.cooldown_status(&variant, true, &cfg, 100 + cfg.recording_cooldown_secs),
            CooldownStatus::Clear
        );
    }

    let mut original = offline_catalog_tracks().remove(0);
    original.title = "Song".into();
    original.canonical_key = TrackFatigueStore::base_recording_key(&original);
    let mut part_two = original.clone();
    part_two.title = "Song (Part Two)".into();
    part_two.canonical_key = TrackFatigueStore::base_recording_key(&part_two);
    let mut store = TrackFatigueStore::default();
    store.record_play(
        &original,
        1_000,
        false,
        false,
        100,
        cfg.track_recovery_half_life_secs,
    );
    assert_eq!(
        store.cooldown_status(&original, true, &cfg, 100 + cfg.favorite_cooldown_secs),
        CooldownStatus::Clear
    );
    assert_eq!(
        store.cooldown_status(&part_two, false, &cfg, 101),
        CooldownStatus::Clear
    );
}

#[test]
fn composition_versions_and_negative_titles_are_conservative() {
    let mut original = offline_catalog_tracks().remove(0);
    original.title = "Ева".into();
    let version = |title: &str| {
        let mut t = original.clone();
        t.title = title.into();
        t
    };
    for title in [
        "Ева (Club Remix)",
        "Ева (Slowed)",
        "Ева (Sped Up)",
        "Ева (Remastered)",
        "Ева (Acoustic)",
        "Ева (Radio Edit)",
    ] {
        assert!(
            TrackFatigueStore::same_recording(&original, &version(title)),
            "{title}"
        );
    }
    for title in [
        "Ева (Cover)",
        "Ева (Instrumental)",
        "Ева (Mashup)",
        "Ева (Part Two)",
        "Ева 2",
    ] {
        assert!(
            !TrackFatigueStore::same_recording(&original, &version(title)),
            "{title}"
        );
    }
    let mut other = version("Ева (Remix)");
    other.artists[0].name = "Другой исполнитель".into();
    assert!(!TrackFatigueStore::same_recording(&original, &other));
}

#[test]
fn unverified_collaborations_do_not_share_recording_cooldown() {
    use crate::recommendations::models::ArtistIdentity;
    let mut first = offline_catalog_tracks().remove(0);
    first.title = "Song (Remix)".into();
    first.canonical_key = "first version".into();
    first.artists.push(ArtistIdentity::from_provider(
        "test",
        Some("one"),
        "Guest One",
    ));
    let mut second = first.clone();
    second.canonical_key = "second version".into();
    second.artists[1] = ArtistIdentity::from_provider("test", Some("two"), "Guest Two");
    let cfg = FatigueConfig::default();
    let mut store = TrackFatigueStore::default();
    store.record_play(
        &first,
        1000,
        false,
        false,
        100,
        cfg.track_recovery_half_life_secs,
    );
    assert_eq!(
        store.cooldown_status(&second, false, &cfg, 101),
        CooldownStatus::Clear
    );
    assert_eq!(
        store.cooldown_status(&first, false, &cfg, 101),
        CooldownStatus::Active {
            remaining_secs: cfg.normal_cooldown_secs - 1,
            reason: "normal_cooldown".into(),
        },
    );
}

#[test]
fn remix_with_additional_artist_remains_unverified_without_a_work_link() {
    use crate::recommendations::models::ArtistIdentity;
    let mut original = offline_catalog_tracks().remove(0);
    original.title = "Song".into();
    let mut remix = original.clone();
    remix.title = "Song (Remix)".into();
    remix.artists.push(ArtistIdentity::from_provider(
        "test",
        Some("remixer"),
        "Remixer",
    ));
    assert!(!TrackFatigueStore::same_recording(&original, &remix));
}

#[test]
fn cooldown_matches_fatigue_evaluation_for_play_history() {
    let track = offline_catalog_tracks().remove(0);
    let cfg = FatigueConfig::default();
    let mut store = TrackFatigueStore::default();
    for (is_skip, is_replay) in [(false, false), (false, true), (true, false), (true, false)] {
        for favorite in [false, true] {
            for now in [
                100,
                100 + cfg.favorite_cooldown_secs,
                100 + cfg.repeated_skip_cooldown_secs,
            ] {
                assert_eq!(
                    store.cooldown_status(&track, favorite, &cfg, now),
                    store
                        .track_and_recording_fatigue(&track, favorite, &cfg, now)
                        .2
                );
            }
        }
        store.record_play(
            &track,
            1_000,
            is_skip,
            is_replay,
            100,
            cfg.track_recovery_half_life_secs,
        );
    }
    assert!(
        matches!(store.cooldown_status(&track, true, &cfg, 101), CooldownStatus::Active { ref reason, .. } if reason == "repeated_skip_cooldown")
    );
    assert_eq!(
        store.cooldown_status(&track, true, &cfg, 100 + cfg.repeated_skip_cooldown_secs),
        CooldownStatus::Clear
    );
}
