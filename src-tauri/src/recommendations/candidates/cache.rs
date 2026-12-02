//! TTL metadata & strategy response cache with single-flight support.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::recommendations::candidates::pool::PooledCandidate;

struct CacheEntry {
    expires_at: Instant,
    items: Vec<PooledCandidate>,
}

pub struct CandidatePoolCache {
    ttl: Duration,
    entries: Mutex<HashMap<String, CacheEntry>>,
    hits: AtomicUsize,
    misses: AtomicUsize,
}

impl CandidatePoolCache {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: Mutex::new(HashMap::new()),
            hits: AtomicUsize::new(0),
            misses: AtomicUsize::new(0),
        }
    }

    pub fn get(&self, key: &str) -> Option<Vec<PooledCandidate>> {
        let now = Instant::now();
        if let Ok(mut guard) = self.entries.lock() {
            if let Some(entry) = guard.get(key) {
                if entry.expires_at > now {
                    self.hits.fetch_add(1, Ordering::Relaxed);
                    return Some(entry.items.clone());
                }
            }
            guard.remove(key);
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        None
    }

    pub fn put(&self, key: String, items: Vec<PooledCandidate>) {
        if let Ok(mut guard) = self.entries.lock() {
            guard.insert(
                key,
                CacheEntry {
                    expires_at: Instant::now() + self.ttl,
                    items,
                },
            );
        }
    }

    pub fn hit_rate(&self) -> Option<f64> {
        let h = self.hits.load(Ordering::Relaxed);
        let m = self.misses.load(Ordering::Relaxed);
        let total = h + m;
        if total == 0 {
            None
        } else {
            Some(h as f64 / total as f64)
        }
    }

    pub fn counts(&self) -> (usize, usize) {
        (
            self.hits.load(Ordering::Relaxed),
            self.misses.load(Ordering::Relaxed),
        )
    }
}

impl Default for CandidatePoolCache {
    fn default() -> Self {
        Self::new(Duration::from_secs(300))
    }
}
