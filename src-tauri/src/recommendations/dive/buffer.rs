//! Unified playback queue buffer respecting Manual / Playlist / Album / Dive origins.
//!
//! Supports 1000+ items, never deletes or reorders manual entries, never interrupts
//! the currently playing track, and preserves played history for `Previous`.

use serde::{Deserialize, Serialize};

use crate::recommendations::discovery::DiscoveryDecision;
use crate::recommendations::dive::state::{RepeatMode, TrackLifecycleStage};
use crate::recommendations::models::TrackIdentity;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueItemOrigin {
    Manual,
    Playlist,
    Album,
    Dive,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueEntry {
    pub entry_id: String,
    pub track: TrackIdentity,
    pub origin: QueueItemOrigin,
    pub pinned: bool,
    pub stage: TrackLifecycleStage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discovery: Option<DiscoveryDecision>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct UnifiedQueue {
    pub items: Vec<QueueEntry>,
    pub current_index: Option<usize>,
    pub played_history: Vec<QueueEntry>,
    /** Occurrence IDs for history created by queue navigation. Legacy entries
    have no occurrence ID; queue-entry IDs remain unchanged. */
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) played_occurrence_ids: Vec<Option<String>>,
    pub repeat_mode: RepeatMode,
    pub shuffle: bool,
    pub paused: bool,
    next_seq: u64,
}

impl UnifiedQueue {
    fn next_entry_id(&mut self, prefix: &str) -> String {
        self.next_seq += 1;
        format!("{prefix}-{}", self.next_seq)
    }

    pub fn push_user_track(&mut self, track: TrackIdentity, origin: QueueItemOrigin) -> String {
        let id = self.next_entry_id("user");
        let entry = QueueEntry {
            entry_id: id.clone(),
            track,
            origin,
            pinned: true,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        };
        // Insert user-added manual/playlist/album items ahead of unpinned future Dive buffer
        let insert_pos = self.future_dive_start_index();
        self.items.insert(insert_pos, entry);
        if self.current_index.is_none() && !self.items.is_empty() {
            self.current_index = Some(0);
        }
        id
    }

    pub fn push_user_batch(&mut self, tracks: Vec<TrackIdentity>, origin: QueueItemOrigin) {
        for (insert_pos, track) in (self.future_dive_start_index()..).zip(tracks) {
            let id = self.next_entry_id("user");
            self.items.insert(
                insert_pos,
                QueueEntry {
                    entry_id: id,
                    track,
                    origin,
                    pinned: true,
                    stage: TrackLifecycleStage::Buffered,
                    discovery: None,
                },
            );
        }
        if self.current_index.is_none() && !self.items.is_empty() {
            self.current_index = Some(0);
        }
    }

    /** Index where unpinned future `Dive` items begin (strictly after current & manual items). */
    fn future_dive_start_index(&self) -> usize {
        let after_current = self.current_index.map(|i| i + 1).unwrap_or(0);
        let mut idx = after_current.min(self.items.len());
        while idx < self.items.len() {
            let item = &self.items[idx];
            if item.origin == QueueItemOrigin::Dive && !item.pinned {
                break;
            }
            idx += 1;
        }
        idx
    }

    pub fn current_track(&self) -> Option<&QueueEntry> {
        self.current_index.and_then(|i| self.items.get(i))
    }

    pub fn future_dive_count(&self) -> usize {
        let after_current = self.current_index.map(|i| i + 1).unwrap_or(0);
        self.items
            .iter()
            .skip(after_current)
            .filter(|e| e.origin == QueueItemOrigin::Dive && !e.pinned)
            .count()
    }

    pub(crate) fn contains_track(&self, track: &TrackIdentity) -> bool {
        self.items.iter().any(|entry| {
            entry.track.canonical_key == track.canonical_key
                || entry.track.external_refs.iter().any(|existing| {
                    track.external_refs.iter().any(|candidate| {
                        existing.provider == candidate.provider
                            && existing.external_id == candidate.external_id
                    })
                })
        })
    }

    pub(crate) fn contains_scheduled_recording(&self, track: &TrackIdentity) -> bool {
        self.items
            .iter()
            .skip(self.current_index.unwrap_or(0))
            .any(|entry| {
                crate::recommendations::fatigue::track::TrackFatigueStore::same_recording(
                    &entry.track,
                    track,
                )
            })
    }

    pub fn manual_count(&self) -> usize {
        self.items
            .iter()
            .filter(|e| e.origin != QueueItemOrigin::Dive || e.pinned)
            .count()
    }

    /** Appends Dive buffer items up to `target_buffer` without touching Manual/Playlist/Album
    items or the currently playing track. */
    pub fn fill_dive_buffer(&mut self, decisions: Vec<DiscoveryDecision>, target_buffer: usize) {
        self.fill_dive_buffer_with_limit(decisions, target_buffer.clamp(3, 5));
    }

    pub(crate) fn fill_dive_buffer_with_limit(
        &mut self,
        decisions: Vec<DiscoveryDecision>,
        cap: usize,
    ) {
        if self.current_index.is_none() && !self.items.is_empty() {
            self.current_index = Some(0);
        }
        for dec in decisions {
            if self.future_dive_count() >= cap {
                break;
            }
            let track = &dec.item.item.candidate.track;
            if self.contains_track(track) || self.contains_scheduled_recording(track) {
                continue;
            }
            let id = self.next_entry_id("dive");
            let track = track.clone();
            self.items.push(QueueEntry {
                entry_id: id,
                track,
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: Some(dec),
            });
            if self.current_index.is_none() {
                self.current_index = Some(0);
            }
        }
    }

    /** Replaces only unpinned future Dive items when profile shifts significantly. */
    pub fn replace_future_dive_buffer(
        &mut self,
        decisions: Vec<DiscoveryDecision>,
        target_buffer: usize,
    ) {
        self.remove_future_dive_items();
        self.fill_dive_buffer(decisions, target_buffer);
    }

    /** Removes ONLY unpinned future Dive items (called on `dive_disable`). */
    pub fn remove_future_dive_items(&mut self) {
        self.remove_future_dive_items_where(|_| true);
    }

    /** Removes selected unpinned future Dive items without touching the current
    track, played history, manual entries or pinned items. */
    pub fn remove_future_dive_items_where(
        &mut self,
        mut predicate: impl FnMut(&QueueEntry) -> bool,
    ) {
        let after_current = self.current_index.map(|i| i + 1).unwrap_or(0);
        if after_current >= self.items.len() {
            return;
        }
        let mut kept = self.items[..after_current].to_vec();
        for item in self.items.drain(after_current..) {
            let removable = item.origin == QueueItemOrigin::Dive && !item.pinned;
            if !(removable && predicate(&item)) {
                kept.push(item);
            }
        }
        self.items = kept;
    }

    /** Pin/move a Dive item when the user manually moves or pins it. */
    pub fn pin_entry(&mut self, entry_id: &str) -> bool {
        if let Some(entry) = self.items.iter_mut().find(|e| e.entry_id == entry_id) {
            entry.pinned = true;
            true
        } else {
            false
        }
    }

    /** Advances playback respecting `RepeatTrack` and `RepeatQueue`. */
    pub fn advance_next(&mut self) -> Option<&QueueEntry> {
        let curr = self.current_index?;
        if let Some(played) = self.items.get(curr).cloned() {
            self.played_occurrence_ids
                .resize(self.played_history.len(), None);
            self.played_history.push(played);
            self.played_occurrence_ids
                .push(Some(uuid::Uuid::new_v4().to_string()));
        }
        if self.repeat_mode == RepeatMode::RepeatTrack {
            return self.items.get(curr);
        }
        if curr + 1 < self.items.len() {
            self.current_index = Some(curr + 1);
            self.items.get(curr + 1)
        } else if self.repeat_mode == RepeatMode::RepeatQueue && !self.items.is_empty() {
            self.current_index = Some(0);
            self.items.first()
        } else {
            None
        }
    }

    /** Moves to previous track using played history without generating new recommendations. */
    pub fn go_previous(&mut self) -> Option<&QueueEntry> {
        if let Some(curr) = self.current_index {
            if curr > 0 {
                if let Some(played) = self.items.get(curr).cloned() {
                    self.played_occurrence_ids
                        .resize(self.played_history.len(), None);
                    self.played_history.push(played);
                    self.played_occurrence_ids
                        .push(Some(format!("previous:{}", uuid::Uuid::new_v4())));
                }
                self.current_index = Some(curr - 1);
                return self.items.get(curr - 1);
            }
        }
        self.played_history
            .iter()
            .enumerate()
            .rev()
            .find(|(index, _)| {
                !self
                    .played_occurrence_ids
                    .get(*index)
                    .and_then(Option::as_deref)
                    .is_some_and(|id| id.starts_with("previous:"))
            })
            .map(|(_, entry)| entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::models::ExternalRef;

    fn entry(id: &str, origin: QueueItemOrigin, pinned: bool) -> QueueEntry {
        let track = serde_json::from_value(serde_json::json!({
            "id": id, "canonical_key": id, "title": id, "normalized_title": id,
            "artists": [], "version_kind": "original"
        }))
        .unwrap();
        QueueEntry {
            entry_id: id.into(),
            track,
            origin,
            pinned,
            stage: TrackLifecycleStage::Buffered,
            discovery: None,
        }
    }

    #[test]
    fn invalidation_keeps_current_manual_and_pinned_entries_in_order() {
        let mut queue = UnifiedQueue {
            items: vec![
                entry("current", QueueItemOrigin::Dive, false),
                entry("manual", QueueItemOrigin::Manual, true),
                entry("wave", QueueItemOrigin::Dive, false),
                entry("pinned", QueueItemOrigin::Dive, true),
                entry("album", QueueItemOrigin::Album, true),
            ],
            current_index: Some(0),
            ..UnifiedQueue::default()
        };
        queue.remove_future_dive_items();
        let ids: Vec<_> = queue
            .items
            .iter()
            .map(|item| item.entry_id.as_str())
            .collect();
        assert_eq!(ids, ["current", "manual", "pinned", "album"]);
        assert_eq!(queue.current_index, Some(0));
    }

    #[test]
    fn queue_recognizes_same_track_by_canonical_key_or_provider_reference() {
        let existing = entry("canonical-track", QueueItemOrigin::Dive, false);
        let mut queue = UnifiedQueue {
            items: vec![existing],
            current_index: Some(0),
            ..UnifiedQueue::default()
        };

        let same_canonical = entry("canonical-track", QueueItemOrigin::Dive, false);
        assert!(queue.contains_track(&same_canonical.track));

        queue.items[0].track.external_refs = vec![ExternalRef::new("yandex", "ym:42")];
        let mut same_provider_track = entry("different-canonical", QueueItemOrigin::Dive, false);
        same_provider_track.track.external_refs = vec![ExternalRef::new("yandex", "ym:42")];
        assert!(queue.contains_track(&same_provider_track.track));

        let different_track = entry("another-track", QueueItemOrigin::Dive, false);
        assert!(!queue.contains_track(&different_track.track));
    }

    #[test]
    fn scheduled_manual_version_blocks_automatic_version_without_changing_queue() {
        use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
        let mut original = offline_catalog_tracks().remove(0);
        original.title = "Song".into();
        let mut remix = original.clone();
        remix.title = "Song (Club Remix)".into();
        let mut queue = UnifiedQueue::default();
        queue.push_user_track(original, QueueItemOrigin::Manual);
        assert!(queue.contains_scheduled_recording(&remix));
        queue.push_user_track(remix, QueueItemOrigin::Manual);
        assert_eq!(queue.items.len(), 2);
    }
}
