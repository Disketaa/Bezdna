/*! Generation ID & cancellation lifecycle guard for Dive tasks. */

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct DiveLifecycle {
    generation_id: u64,
    cancel_token: Arc<AtomicBool>,
    pub stale_tasks_cancelled: usize,
}

impl DiveLifecycle {
    pub fn new() -> Self {
        Self {
            generation_id: 0,
            cancel_token: Arc::new(AtomicBool::new(false)),
            stale_tasks_cancelled: 0,
        }
    }

    pub fn current_generation(&self) -> u64 {
        self.generation_id
    }

    pub fn begin_generation(&mut self) -> (u64, Arc<AtomicBool>) {
        self.cancel_token.store(true, Ordering::Release);
        self.generation_id += 1;
        let next = Arc::new(AtomicBool::new(false));
        self.cancel_token = Arc::clone(&next);
        (self.generation_id, next)
    }

    pub fn cancel_active(&mut self) {
        self.cancel_token.store(true, Ordering::Release);
        self.generation_id += 1;
    }

    pub fn is_current(&self, gen_id: u64) -> bool {
        self.generation_id == gen_id
    }

    pub fn record_stale_discarded(&mut self) {
        self.stale_tasks_cancelled += 1;
    }
}

impl Default for DiveLifecycle {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalidation_cancels_and_rejects_old_generation() {
        let mut lifecycle = DiveLifecycle::new();
        let (old_id, old_cancel) = lifecycle.begin_generation();
        lifecycle.cancel_active();
        assert!(old_cancel.load(Ordering::Acquire));
        assert!(!lifecycle.is_current(old_id));
        let (new_id, new_cancel) = lifecycle.begin_generation();
        assert!(lifecycle.is_current(new_id));
        assert!(!new_cancel.load(Ordering::Acquire));
    }
}
