/*! SQLite persistence and history rebuild for Fatigue Engine. */

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::recommendations::config::RecommendationEngineConfig;
use crate::recommendations::error::RecommendationError;
use crate::recommendations::fatigue::artist::ArtistFatigueStore;
use crate::recommendations::fatigue::config::FatigueConfig;
use crate::recommendations::fatigue::exposure::ExposureTracker;
use crate::recommendations::fatigue::track::TrackFatigueStore;
use crate::recommendations::intelligence::persistence::ProfilePersistence;
use crate::recommendations::listening::{ListeningEventKind, RichListeningEvent};

pub const FATIGUE_MODEL_VERSION: u32 = 3;
pub(crate) const FATIGUE_SETTING_KEY: &str = "fatigue_state_v1";
const FATIGUE_V1_BACKUP_SETTING_KEY: &str = "fatigue_state_v1_backup";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FatigueSnapshot {
    pub model_version: u32,
    pub tracks: TrackFatigueStore,
    pub artists: ArtistFatigueStore,
    pub exposure: ExposureTracker,
}

pub struct FatiguePersistence;

impl FatiguePersistence {
    pub fn save_snapshot(db: &Database, snap: &FatigueSnapshot) -> Result<(), RecommendationError> {
        let json =
            serde_json::to_string(snap).map_err(|e| RecommendationError::Storage(e.to_string()))?;
        db.set_setting(FATIGUE_SETTING_KEY, &json)
            .map_err(|e| RecommendationError::Storage(e.to_string()))
    }

    pub fn load_snapshot(db: &Database) -> Result<Option<FatigueSnapshot>, RecommendationError> {
        let Some(snapshot) = Self::load_snapshot_any(db)? else {
            return Ok(None);
        };
        Ok((snapshot.model_version == FATIGUE_MODEL_VERSION).then_some(snapshot))
    }

    pub(crate) fn load_snapshot_any(
        db: &Database,
    ) -> Result<Option<FatigueSnapshot>, RecommendationError> {
        let raw = db
            .get_setting(FATIGUE_SETTING_KEY)
            .map_err(|e| RecommendationError::Storage(e.to_string()))?;
        let Some(json) = raw else {
            return Ok(None);
        };
        serde_json::from_str::<FatigueSnapshot>(&json)
            .map(Some)
            .map_err(|e| RecommendationError::Storage(e.to_string()))
    }

    pub(crate) fn migrate_v1_snapshot(
        db: &Database,
        mut snapshot: FatigueSnapshot,
        cfg: &FatigueConfig,
    ) -> Result<(FatigueSnapshot, usize, usize), RecommendationError> {
        if db
            .get_setting(FATIGUE_V1_BACKUP_SETTING_KEY)
            .map_err(|e| RecommendationError::Storage(e.to_string()))?
            .is_none()
        {
            let backup = serde_json::to_string(&snapshot)
                .map_err(|e| RecommendationError::Storage(e.to_string()))?;
            db.set_setting(FATIGUE_V1_BACKUP_SETTING_KEY, &backup)
                .map_err(|e| RecommendationError::Storage(e.to_string()))?;
        }

        let events = ProfilePersistence::load_all_history_events(db)?;
        let (legacy_tracks, corrected_tracks) = rebuild_track_stores(&events, cfg);
        let mut repaired_tracks = snapshot.tracks.clone();
        let mut repaired_original_keys = Vec::new();
        let mut repaired_count = 0;
        let mut unverified_count = 0;

        for (key, saved) in &snapshot.tracks.tracks {
            let Some(legacy) = legacy_tracks.tracks.get(key) else {
                unverified_count += 1;
                continue;
            };
            let Some(corrected) = corrected_tracks.tracks.get(key) else {
                unverified_count += 1;
                continue;
            };
            if legacy == corrected {
                continue;
            }
            if legacy == saved {
                repaired_tracks
                    .tracks
                    .insert(key.clone(), corrected.clone());
                repaired_original_keys.push(key.clone());
                repaired_count += 1;
            } else {
                unverified_count += 1;
            }
        }

        for (key, saved) in &snapshot.tracks.base_recordings {
            let Some(legacy) = legacy_tracks.base_recordings.get(key) else {
                continue;
            };
            let Some(corrected) = corrected_tracks.base_recordings.get(key) else {
                continue;
            };
            if legacy != corrected && legacy == saved {
                repaired_tracks
                    .base_recordings
                    .insert(key.clone(), corrected.clone());
            }
        }

        for key in repaired_original_keys {
            let saved = snapshot.tracks.base_recordings.get(&key);
            let legacy = legacy_tracks.base_recordings.get(&key);
            if saved == legacy {
                if let Some(corrected) = corrected_tracks.base_recordings.get(&key) {
                    repaired_tracks
                        .base_recordings
                        .insert(key, corrected.clone());
                }
            }
        }

        snapshot.tracks = repaired_tracks;
        Self::restore_recording_groups(db, &mut snapshot, cfg)?;
        Ok((snapshot, repaired_count, unverified_count))
    }

    pub(crate) fn restore_recording_groups(
        db: &Database,
        snapshot: &mut FatigueSnapshot,
        cfg: &FatigueConfig,
    ) -> Result<(), RecommendationError> {
        let events = ProfilePersistence::load_all_history_events(db)?;
        let verified: Vec<_> = events
            .into_iter()
            .filter(|event| {
                snapshot
                    .tracks
                    .tracks
                    .contains_key(&event.track.canonical_key)
            })
            .collect();
        let (_, reconstructed) = rebuild_track_stores(&verified, cfg);
        for (group, versions) in reconstructed.recording_group_versions {
            let existing = snapshot
                .tracks
                .recording_group_versions
                .entry(group)
                .or_default();
            for (key, timestamp) in versions {
                let last = existing.entry(key).or_insert(timestamp);
                *last = (*last).max(timestamp);
            }
        }
        snapshot.model_version = FATIGUE_MODEL_VERSION;
        Self::save_snapshot(db, snapshot)
    }

    pub fn rebuild_from_history(
        db: &Database,
        cfg: &FatigueConfig,
    ) -> Result<FatigueSnapshot, RecommendationError> {
        let events =
            ProfilePersistence::load_history_events(db, &RecommendationEngineConfig::default())?;
        let mut tracks = TrackFatigueStore::default();
        let mut artists = ArtistFatigueStore::default();
        let exposure = ExposureTracker::default();

        for ev in events {
            let ts = ev.ended_at.max(ev.started_at);
            let is_skip = matches!(ev.kind, ListeningEventKind::Skip);
            let is_replay = matches!(ev.kind, ListeningEventKind::Replay);
            tracks.record_play(
                &ev.track,
                ev.actual_listened_ms,
                is_skip,
                is_replay,
                ts,
                cfg.track_recovery_half_life_secs,
            );
            artists.record_play(
                ev.effective_artists(),
                cfg.guest_artist_weight,
                ts,
                cfg.artist_recovery_half_life_secs,
            );
        }

        Ok(FatigueSnapshot {
            model_version: FATIGUE_MODEL_VERSION,
            tracks,
            artists,
            exposure,
        })
    }
}

fn rebuild_track_stores(
    events: &[RichListeningEvent],
    cfg: &FatigueConfig,
) -> (TrackFatigueStore, TrackFatigueStore) {
    let mut legacy = TrackFatigueStore::default();
    let mut corrected = TrackFatigueStore::default();
    for event in events {
        let now = event.ended_at.max(event.started_at);
        let is_skip = matches!(event.kind, ListeningEventKind::Skip);
        let is_replay = matches!(event.kind, ListeningEventKind::Replay);
        corrected.record_play(
            &event.track,
            event.actual_listened_ms,
            is_skip,
            is_replay,
            now,
            cfg.track_recovery_half_life_secs,
        );
        record_v1_play(
            &mut legacy,
            &event.track,
            event.actual_listened_ms,
            is_skip,
            is_replay,
            now,
            cfg.track_recovery_half_life_secs,
        );
    }
    (legacy, corrected)
}

fn record_v1_play(
    tracks: &mut TrackFatigueStore,
    track: &crate::recommendations::models::TrackIdentity,
    listened_ms: u64,
    is_skip: bool,
    is_replay: bool,
    now: i64,
    half_life_secs: f64,
) {
    let exact_key = track.canonical_key.clone();
    let base_key = TrackFatigueStore::base_recording_key(track);
    for key in [exact_key.clone(), base_key] {
        let map = if key == exact_key {
            &mut tracks.tracks
        } else {
            &mut tracks.base_recordings
        };
        map.entry(key).or_default().record_play(
            listened_ms,
            is_skip,
            is_replay,
            now,
            half_life_secs,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
    use crate::recommendations::fatigue::track::TrackPlayRecord;

    #[test]
    fn recording_group_migration_preserves_existing_data_and_is_idempotent() {
        let db = Database::open_in_memory().unwrap();
        let track = offline_catalog_tracks().remove(0);
        let played_at = 1_700_000_000;
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO listening_history (canonical_key, provider_track_id, artist, title, actual_listened_ms, duration_ms, completion_ratio, played_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![&track.canonical_key, "mock:1", track.primary_artist_name(), &track.title, 10_000i64, 150_000i64, 0.5f64, played_at],
            )?;
            Ok(())
        }).unwrap();
        let cfg = FatigueConfig::default();
        let events = ProfilePersistence::load_all_history_events(&db).unwrap();
        let (_, reconstructed) = rebuild_track_stores(&events, &cfg);
        let mut snapshot = FatigueSnapshot {
            model_version: 2,
            tracks: reconstructed.clone(),
            ..Default::default()
        };
        snapshot.tracks.recording_groups.clear();
        snapshot.tracks.recording_group_versions.clear();
        let exact_before = snapshot.tracks.tracks.clone();
        FatiguePersistence::restore_recording_groups(&db, &mut snapshot, &cfg).unwrap();
        assert_eq!(snapshot.model_version, FATIGUE_MODEL_VERSION);
        assert_eq!(snapshot.tracks.tracks, exact_before);
        assert!(snapshot.tracks.recording_groups.is_empty());
        assert_eq!(
            snapshot.tracks.recording_group_versions,
            reconstructed.recording_group_versions
        );
        let first = serde_json::to_value(&snapshot).unwrap();
        FatiguePersistence::restore_recording_groups(&db, &mut snapshot, &cfg).unwrap();
        assert_eq!(serde_json::to_value(&snapshot).unwrap(), first);
    }

    #[test]
    fn v1_migration_repairs_only_proven_double_counts_and_keeps_backup() {
        let db = Database::open_in_memory().unwrap();
        let track = offline_catalog_tracks().remove(0);
        let played_at = 1_700_000_000;
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO listening_history (
                    canonical_key, provider_track_id, artist, title,
                    actual_listened_ms, duration_ms, completion_ratio,
                    played_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    &track.canonical_key,
                    "mock:1",
                    track.primary_artist_name(),
                    &track.title,
                    10_000i64,
                    150_000i64,
                    0.1f64,
                    played_at
                ],
            )?;
            Ok(())
        })
        .unwrap();

        let config = FatigueConfig::default();
        let events = ProfilePersistence::load_all_history_events(&db).unwrap();
        let (legacy_tracks, corrected_tracks) = rebuild_track_stores(&events, &config);
        let key = track.canonical_key.clone();
        assert_eq!(legacy_tracks.tracks[&key].total_listened_ms, 20_000);
        assert!(!legacy_tracks.base_recordings.contains_key(&key));
        assert_eq!(corrected_tracks.tracks[&key].total_listened_ms, 10_000);
        let mut snapshot = FatigueSnapshot {
            model_version: 1,
            tracks: legacy_tracks,
            ..Default::default()
        };
        let unmatched_key = "preserve::unverified".to_string();
        snapshot.tracks.tracks.insert(
            unmatched_key.clone(),
            TrackPlayRecord {
                total_listened_ms: 99_000,
                last_updated_at: played_at,
                ..Default::default()
            },
        );
        let artists_before = serde_json::to_value(&snapshot.artists).unwrap();
        let exposure_before = serde_json::to_value(&snapshot.exposure).unwrap();
        db.set_setting(
            FATIGUE_SETTING_KEY,
            &serde_json::to_string(&snapshot).unwrap(),
        )
        .unwrap();

        let (migrated, repaired_count, unverified_count) =
            FatiguePersistence::migrate_v1_snapshot(&db, snapshot, &config).unwrap();

        assert_eq!(migrated.model_version, FATIGUE_MODEL_VERSION);
        assert_eq!(repaired_count, 1);
        assert_eq!(unverified_count, 1);
        assert_eq!(migrated.tracks.tracks[&key], corrected_tracks.tracks[&key]);
        assert_eq!(
            migrated.tracks.base_recordings[&key],
            corrected_tracks.base_recordings[&key]
        );
        assert_eq!(
            migrated.tracks.tracks[&unmatched_key].total_listened_ms,
            99_000
        );
        assert_eq!(
            serde_json::to_value(&migrated.artists).unwrap(),
            artists_before
        );
        assert_eq!(
            serde_json::to_value(&migrated.exposure).unwrap(),
            exposure_before
        );
        assert!(db
            .get_setting(FATIGUE_V1_BACKUP_SETTING_KEY)
            .unwrap()
            .is_some());
    }
}
