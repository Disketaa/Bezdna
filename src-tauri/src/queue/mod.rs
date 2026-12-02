//! Replenishable radio playback queue with cancellation and prefetch support.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::recommendations::ranking::RankedCandidate;
use crate::recommendations::types::{RadioMode, RadioQueueSnapshot, RadioTrackItem};

#[derive(Debug)]
struct QueueInner {
    session_id: u64,
    mode: RadioMode,
    discovery_depth: u8,
    items: Vec<RadioTrackItem>,
    current_index: Option<usize>,
    pending_candidates: VecDeque<RankedCandidate>,
    cancel_token: Arc<AtomicBool>,
    regenerating: bool,
    status_message: Option<String>,
    generation_counter: u64,
}

#[derive(Clone)]
pub struct RadioQueue {
    inner: Arc<Mutex<QueueInner>>,
}

impl RadioQueue {
    pub fn new(default_depth: u8) -> Self {
        Self {
            inner: Arc::new(Mutex::new(QueueInner {
                session_id: 0,
                mode: RadioMode::ForYou,
                discovery_depth: default_depth.min(100),
                items: Vec::new(),
                current_index: None,
                pending_candidates: VecDeque::new(),
                cancel_token: Arc::new(AtomicBool::new(false)),
                regenerating: false,
                status_message: None,
                generation_counter: 0,
            })),
        }
    }

    /// Cancels any in-flight generation and starts a new radio session.
    /// Returns `(new_session_id, new_cancel_token)`.
    pub fn begin_session(&self, mode: RadioMode, discovery_depth: u8) -> (u64, Arc<AtomicBool>) {
        let mut guard = self.inner.lock().expect("radio queue lock");
        guard.cancel_token.store(true, Ordering::Release);
        guard.session_id += 1;
        guard.mode = mode;
        guard.discovery_depth = discovery_depth.min(100);
        guard.items.clear();
        guard.current_index = None;
        guard.pending_candidates.clear();
        guard.regenerating = true;
        guard.status_message = None;
        guard.generation_counter += 1;
        let new_cancel = Arc::new(AtomicBool::new(false));
        guard.cancel_token = Arc::clone(&new_cancel);
        (guard.session_id, new_cancel)
    }

    pub fn cancel_current(&self) {
        let guard = self.inner.lock().expect("radio queue lock");
        guard.cancel_token.store(true, Ordering::Release);
    }

    pub fn set_discovery_depth(&self, depth: u8) -> (u64, RadioMode) {
        let mut guard = self.inner.lock().expect("radio queue lock");
        guard.discovery_depth = depth.min(100);
        (guard.session_id, guard.mode.clone())
    }

    pub fn finish_initial_load(
        &self,
        session_id: u64,
        items: Vec<RadioTrackItem>,
        remaining_candidates: Vec<RankedCandidate>,
        status_message: Option<String>,
    ) -> bool {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if guard.session_id != session_id {
            return false;
        }
        guard.items = items;
        guard.current_index = if guard.items.is_empty() {
            None
        } else {
            Some(0)
        };
        guard.pending_candidates = VecDeque::from(remaining_candidates);
        guard.regenerating = false;
        guard.status_message = status_message;
        true
    }

    pub fn append_replenished(
        &self,
        session_id: u64,
        new_items: Vec<RadioTrackItem>,
        new_pending: Option<Vec<RankedCandidate>>,
        status_message: Option<String>,
    ) -> bool {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if guard.session_id != session_id {
            return false;
        }
        for item in new_items {
            if !guard
                .items
                .iter()
                .any(|existing| existing.canonical_key == item.canonical_key)
            {
                guard.items.push(item);
            }
        }
        if let Some(pending) = new_pending {
            guard.pending_candidates = VecDeque::from(pending);
        }
        guard.regenerating = false;
        if status_message.is_some() {
            guard.status_message = status_message;
        }
        true
    }

    pub fn set_regenerating(
        &self,
        session_id: u64,
        regenerating: bool,
        status_message: Option<String>,
    ) {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if guard.session_id == session_id {
            guard.regenerating = regenerating;
            if status_message.is_some() {
                guard.status_message = status_message;
            }
        }
    }

    pub fn set_current_index(&self, index: usize) -> Option<RadioTrackItem> {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if index < guard.items.len() {
            guard.current_index = Some(index);
            Some(guard.items[index].clone())
        } else {
            None
        }
    }

    pub fn remove_by_track_id(&self, track_id: &str) -> bool {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if let Some(pos) = guard.items.iter().position(|i| i.track.id == track_id) {
            guard.items.remove(pos);
            if let Some(cur) = guard.current_index {
                if guard.items.is_empty() {
                    guard.current_index = None;
                } else if pos < cur {
                    guard.current_index = Some(cur - 1);
                } else if cur >= guard.items.len() {
                    guard.current_index = Some(guard.items.len() - 1);
                }
            }
            return true;
        }
        false
    }

    pub fn drop_unplayed_tail(&self, session_id: u64) {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if guard.session_id != session_id {
            return;
        }
        let keep_len = guard.current_index.map(|i| i + 1).unwrap_or(0);
        guard.items.truncate(keep_len);
        guard.pending_candidates.clear();
    }

    pub fn pop_pending_candidates(
        &self,
        session_id: u64,
        count: usize,
    ) -> Option<Vec<RankedCandidate>> {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if guard.session_id != session_id {
            return None;
        }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            if let Some(c) = guard.pending_candidates.pop_front() {
                out.push(c);
            } else {
                break;
            }
        }
        Some(out)
    }

    pub fn needs_replenishment(
        &self,
        threshold: usize,
    ) -> Option<(u64, RadioMode, u8, Arc<AtomicBool>, usize, u64)> {
        let mut guard = self.inner.lock().expect("radio queue lock");
        if guard.regenerating || guard.session_id == 0 {
            return None;
        }
        let remaining = match guard.current_index {
            Some(idx) => guard.items.len().saturating_sub(idx + 1),
            None => guard.items.len(),
        };
        if remaining <= threshold {
            guard.regenerating = true;
            guard.generation_counter += 1;
            Some((
                guard.session_id,
                guard.mode.clone(),
                guard.discovery_depth,
                Arc::clone(&guard.cancel_token),
                guard.pending_candidates.len(),
                guard.generation_counter,
            ))
        } else {
            None
        }
    }

    pub fn snapshot(&self, has_optional_token: bool) -> RadioQueueSnapshot {
        let guard = self.inner.lock().expect("radio queue lock");
        RadioQueueSnapshot {
            session_id: guard.session_id,
            mode: guard.mode.clone(),
            discovery_depth: guard.discovery_depth,
            items: guard.items.clone(),
            current_index: guard.current_index,
            has_optional_token,
            status_message: guard.status_message.clone(),
            regenerating: guard.regenerating,
        }
    }

    /// Synchronizes future unplayed items from `WaveController` into the existing
    /// playback queue without interrupting the currently playing track.
    pub fn sync_wave_items(&self, wave_items: Vec<RadioTrackItem>) {
        let mut guard = self.inner.lock().expect("radio queue lock");
        let keep_len = guard.current_index.map(|i| i + 1).unwrap_or(0);
        guard.items.truncate(keep_len);
        for item in wave_items {
            if !guard
                .items
                .iter()
                .any(|e| e.canonical_key == item.canonical_key)
            {
                guard.items.push(item);
            }
        }
        if guard.current_index.is_none() && !guard.items.is_empty() {
            guard.current_index = Some(0);
        }
        guard.regenerating = false;
    }

    /// Removes future unplayed Wave items when Wave is disabled.
    pub fn clear_future_wave_items(&self) {
        let mut guard = self.inner.lock().expect("radio queue lock");
        let keep_len = guard.current_index.map(|i| i + 1).unwrap_or(0);
        guard.items.truncate(keep_len);
        guard.pending_candidates.clear();
        guard.regenerating = false;
    }
}
