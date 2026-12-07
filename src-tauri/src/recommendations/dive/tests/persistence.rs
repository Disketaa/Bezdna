use super::*;

#[test]
fn retrieval_toggle_persists_and_cancels_only_on_change() {
    let dive = controller_with_reservable_buffer();
    dive.set_experimental_russian_rotor(false).unwrap();
    let before = dive.queue_snapshot();
    let (old_id, old_cancel) = dive.inner.lock().unwrap().lifecycle.begin_generation();
    assert!(
        dive.set_experimental_russian_rotor(true)
            .unwrap()
            .experimental_russian_rotor
    );
    let after = dive.queue_snapshot();
    assert_eq!(
        before.items.iter().map(|e| &e.entry_id).collect::<Vec<_>>(),
        after.items.iter().map(|e| &e.entry_id).collect::<Vec<_>>()
    );
    assert_eq!(before.current_index, after.current_index);
    assert!(old_cancel.load(std::sync::atomic::Ordering::Acquire));
    assert!(!dive.inner.lock().unwrap().lifecycle.is_current(old_id));
    assert!(
        DivePersistence::load(&dive.db)
            .unwrap()
            .unwrap()
            .config
            .experimental_russian_rotor
    );
    let (id, cancel) = dive.inner.lock().unwrap().lifecycle.begin_generation();
    dive.set_experimental_russian_rotor(true).unwrap();
    assert!(!cancel.load(std::sync::atomic::Ordering::Acquire));
    assert!(dive.inner.lock().unwrap().lifecycle.is_current(id));
}

#[test]
fn retrieval_toggle_does_not_publish_or_cancel_on_persistence_failure() {
    let dive = controller();
    dive.set_experimental_russian_rotor(false).unwrap();
    dive.db.with_conn(|conn| {
        conn.execute_batch("CREATE TRIGGER fail_rotor_setting BEFORE UPDATE ON app_settings WHEN NEW.key = 'dive_controller_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
        Ok(())
    }).unwrap();
    let (id, cancel) = dive.inner.lock().unwrap().lifecycle.begin_generation();
    assert!(dive.set_experimental_russian_rotor(true).is_err());
    assert!(!dive.get_config().experimental_russian_rotor);
    assert!(!cancel.load(std::sync::atomic::Ordering::Acquire));
    assert!(dive.inner.lock().unwrap().lifecycle.is_current(id));
}

#[tokio::test]
async fn retrieval_toggle_rejects_result_from_inflight_generation() {
    let dive = std::sync::Arc::new(controller_with_reservable_buffer());
    dive.set_experimental_russian_rotor(false).unwrap();
    let (generation, cancelled) = dive.inner.lock().unwrap().lifecycle.begin_generation();
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let worker = {
        let dive = dive.clone();
        let started = started.clone();
        let release = release.clone();
        tokio::spawn(async move {
            started.notify_one();
            release.notified().await;
            dive.inner.lock().unwrap().lifecycle.is_current(generation)
        })
    };
    started.notified().await;
    let before = dive.queue_snapshot();
    dive.set_experimental_russian_rotor(true).unwrap();
    release.notify_one();
    assert!(!worker.await.unwrap());
    assert!(cancelled.load(std::sync::atomic::Ordering::Acquire));
    assert_eq!(before.items.len(), dive.queue_snapshot().items.len());
}

#[test]
fn dive_user_presets_are_persisted_independently_across_restart() {
    use crate::recommendations::dive::{
        DiscoveryPreset, GenreAffinityPreset, LanguageAffinityPreset,
    };
    let dive = controller();
    dive.set_genre_affinity_preset(GenreAffinityPreset::Strict)
        .unwrap();
    dive.set_discovery_preset(DiscoveryPreset::Familiar)
        .unwrap();
    dive.set_language_affinity_preset(LanguageAffinityPreset::Balanced)
        .unwrap();
    let restored = DiveController::new(dive.db.clone(), dive.intelligence.clone(), None);
    assert_eq!(
        restored.get_config().genre_affinity_preset,
        GenreAffinityPreset::Strict
    );
    assert_eq!(
        restored.get_config().discovery_preset,
        DiscoveryPreset::Familiar
    );
    assert_eq!(
        restored.get_config().language_affinity_preset,
        LanguageAffinityPreset::Balanced
    );
    restored
        .set_genre_affinity_preset(GenreAffinityPreset::Broad)
        .unwrap();
    assert_eq!(
        restored.get_config().discovery_preset,
        DiscoveryPreset::Familiar
    );
}

#[test]
fn restart_restores_anchor_and_fallback_never_replaces_it() {
    let dive = controller();
    let seed = DiveSeedContext {
        artist_ids: vec!["123".into()],
        artist_provider: Some("yandex".into()),
        genres: vec!["Video Game Soundtrack".into()],
        genre: Some("Video Game Soundtrack".into()),
        ..DiveSeedContext::default()
    };
    dive.set_seed_context(seed.clone());
    let restored = DiveController::new(dive.db.clone(), dive.intelligence.clone(), None);
    assert_eq!(restored.seed_context(), seed);
    assert_eq!(
        restored.session_anchor().unwrap().genres,
        vec!["Video Game Soundtrack"]
    );
    restored.restore_missing_anchor(DiveSeedContext {
        genres: vec!["Rock".into()],
        ..DiveSeedContext::default()
    });
    assert_eq!(restored.seed_context(), seed);
}

#[test]
fn old_saved_state_accepts_track_fallback_once() {
    let dive = controller();
    let mut saved = serde_json::to_value(DivePersistedState {
        config: DiveConfig::default(),
        state: DiveState::Active,
        seed: DiveSeedContext::default(),
    })
    .unwrap();
    saved.as_object_mut().unwrap().remove("seed");
    let legacy: DivePersistedState = serde_json::from_value(saved).unwrap();
    DivePersistence::save(&dive.db, &legacy).unwrap();
    let restored = DiveController::new(dive.db.clone(), dive.intelligence.clone(), None);
    assert!(restored.session_anchor().is_none());
    let fallback = DiveSeedContext {
        genres: vec!["Rock".into()],
        ..DiveSeedContext::default()
    };
    restored.restore_missing_anchor(fallback.clone());
    assert_eq!(restored.seed_context(), fallback);
    let restarted = DiveController::new(dive.db.clone(), dive.intelligence.clone(), None);
    assert_eq!(restarted.seed_context(), fallback);
}

#[test]
fn failed_fatigue_load_never_persists_fallback_state() {
    use crate::recommendations::fatigue::persistence::FATIGUE_SETTING_KEY;

    let mut future = FatigueEngine::default().snapshot();
    future.model_version = 999;
    let future = serde_json::to_string(&future).unwrap();
    for raw in ["{broken", future.as_str()] {
        let db = Database::open_in_memory().unwrap();
        db.set_setting(FATIGUE_SETTING_KEY, raw).unwrap();
        assert!(FatigueEngine::load_or_rebuild(&db, FatigueConfig::default()).is_err());
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new(db.clone(), intelligence, None);
        let item = track("test:protected", "Artist", "Track", &[]);
        assert!(dive.record_buffered_track(&item, "entry", 1).is_err());
        let intel = dive.intelligence.lock().unwrap();
        let inner = dive.inner.lock().unwrap();
        assert!(dive.persist_playback_state(&intel, &inner.fatigue).is_err());
        assert_eq!(
            db.get_setting(FATIGUE_SETTING_KEY).unwrap().as_deref(),
            Some(raw)
        );
        assert!(db
            .get_setting(crate::recommendations::intelligence::persistence::SNAPSHOT_SETTING_KEY)
            .unwrap()
            .is_none());
    }
}

#[test]
fn buffered_exposure_save_failure_retries_without_incrementing() {
    use crate::recommendations::fatigue::persistence::FatiguePersistence;
    let (dive, _, db) = commit_controller();
    let item = track("test:retry-exposure", "Artist", "Track", &[]);
    db.with_conn(|conn| {
        conn.execute_batch("CREATE TRIGGER fail_buffered_exposure BEFORE INSERT ON app_settings WHEN NEW.key = 'fatigue_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
        Ok(())
    }).unwrap();
    assert!(dive
        .record_buffered_track(&item, "exact-occurrence", 42)
        .is_err());
    assert!(dive
        .record_buffered_track(&item, "exact-occurrence", 43)
        .is_err());
    db.with_conn(|conn| {
        conn.execute_batch("DROP TRIGGER fail_buffered_exposure")?;
        Ok(())
    })
    .unwrap();
    dive.retry_buffered_exposure().unwrap();
    let saved = FatiguePersistence::load_snapshot(&db).unwrap().unwrap();
    assert_eq!(
        saved
            .exposure
            .records
            .values()
            .map(|record| record.buffered_count)
            .sum::<u32>(),
        1
    );
}

#[test]
fn failed_migration_preserves_snapshot_until_restart_retry() {
    use crate::recommendations::fatigue::persistence::FATIGUE_SETTING_KEY;

    let db = Database::open_in_memory().unwrap();
    let mut snapshot = FatigueEngine::default().snapshot();
    snapshot.model_version = 1;
    let raw = serde_json::to_string(&snapshot).unwrap();
    db.set_setting(FATIGUE_SETTING_KEY, &raw).unwrap();
    db.with_conn(|conn| {
        conn.execute_batch("CREATE TRIGGER fail_fatigue_backup BEFORE INSERT ON app_settings WHEN NEW.key = 'fatigue_state_v1_backup' BEGIN SELECT RAISE(FAIL, 'backup unavailable'); END;")?;
        Ok(())
    }).unwrap();
    let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
        crate::recommendations::config::RecommendationEngineConfig::default(),
    )));
    let dive = DiveController::new(db.clone(), intelligence.clone(), None);
    let item = track("test:protected", "Artist", "Track", &[]);
    assert!(dive.record_buffered_track(&item, "entry", 1).is_err());
    assert_eq!(
        db.get_setting(FATIGUE_SETTING_KEY).unwrap().as_deref(),
        Some(raw.as_str())
    );

    db.with_conn(|conn| {
        conn.execute_batch("DROP TRIGGER fail_fatigue_backup")?;
        Ok(())
    })
    .unwrap();
    assert!(dive.record_buffered_track(&item, "entry-2", 2).is_err());
    let recovered = DiveController::new(db.clone(), intelligence, None);
    assert!(recovered.record_buffered_track(&item, "entry", 3).is_ok());
    assert_eq!(
        crate::recommendations::fatigue::persistence::FatiguePersistence::load_snapshot(&db)
            .unwrap()
            .unwrap()
            .model_version,
        crate::recommendations::fatigue::persistence::FATIGUE_MODEL_VERSION
    );
}
