//! Async pool refill with bounded retries, exponential backoff, and cancellation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::recommendations::candidates::diagnostics::CandidateEngineDiagnostics;
use crate::recommendations::candidates::pool::CandidatePool;
use crate::recommendations::candidates::CandidateEngine;
use crate::recommendations::dive::config::DiveConfig;
use crate::recommendations::dive::state::DiveSeedContext;
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::models::provider_for_track_id;
use crate::recommendations::providers::RegisteredProvider;

pub struct RefillOutcome {
    pub generation_id: u64,
    pub pool: CandidatePool,
    pub diagnostics: CandidateEngineDiagnostics,
    pub latency_ms: u64,
}

fn anchor_track<'a>(
    seed: &'a DiveSeedContext,
    provider: &str,
) -> Option<&'a crate::recommendations::dive::state::DiveSeedTrack> {
    seed.track.as_ref().filter(|track| {
        let id = track.provider_track_id.as_str();
        id.split_once(':')
            .is_some_and(|(prefix, value)| !prefix.is_empty() && !value.trim().is_empty())
            && provider_for_track_id(id) == provider
    })
}

fn anchor_artist_ids<'a>(seed: &'a DiveSeedContext, provider: &str) -> &'a [String] {
    if seed.artist_provider() == Some(provider) {
        &seed.artist_ids
    } else {
        &[]
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_pool_refill(
    candidate_engine: &CandidateEngine,
    provider: Arc<RegisteredProvider>,
    snapshot: &UserTasteSnapshot,
    seed: DiveSeedContext,
    session_id: String,
    generation_id: u64,
    cfg: &DiveConfig,
    now: i64,
    cancel: &Arc<AtomicBool>,
) -> Option<RefillOutcome> {
    let t0 = Instant::now();
    let mut attempt = 0u32;

    loop {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let (pool, diag) = candidate_engine
            .generate_pool_with_artists(
                Arc::clone(&provider),
                snapshot,
                anchor_track(&seed, provider.id)
                    .map(|track| (track.provider_track_id.clone(), track.label.clone())),
                seed.genre.clone(),
                anchor_artist_ids(&seed, provider.id),
                seed.artist_name.as_deref(),
                session_id.clone(),
                now,
                cancel,
            )
            .await;

        if cancel.load(Ordering::Acquire) {
            return None;
        }

        if !pool.items.is_empty() || attempt >= cfg.max_retries {
            return Some(RefillOutcome {
                generation_id,
                pool,
                diagnostics: diag,
                latency_ms: t0.elapsed().as_millis() as u64,
            });
        }

        attempt += 1;
        let backoff = cfg.base_backoff_ms.saturating_mul(1u64 << (attempt - 1));
        tokio::time::sleep(Duration::from_millis(backoff.min(5_000))).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::dive::state::DiveSeedTrack;

    #[test]
    fn artist_ids_require_a_matching_explicit_track_provider() {
        let mut seed = DiveSeedContext {
            artist_ids: vec!["artist-1".into()],
            ..DiveSeedContext::default()
        };
        assert!(anchor_artist_ids(&seed, "yandex").is_empty());
        seed.artist_provider = Some("yandex".into());
        assert_eq!(anchor_artist_ids(&seed, "yandex"), seed.artist_ids);
        assert!(anchor_artist_ids(&seed, "soundcloud").is_empty());
        seed.artist_provider = None;
        for id in ["sc:123", "123", "ym:", ":123", "bzd:track:yandex:123"] {
            seed.track = Some(DiveSeedTrack {
                provider_track_id: id.into(),
                label: String::new(),
                artist: String::new(),
                title: String::new(),
                duration_ms: None,
                recording_mbid: None,
                tags: Vec::new(),
            });
            assert!(anchor_artist_ids(&seed, "yandex").is_empty(), "{id}");
            assert!(anchor_track(&seed, "yandex").is_none(), "{id}");
        }
        seed.track.as_mut().unwrap().provider_track_id = "ym:123".into();
        assert_eq!(anchor_artist_ids(&seed, "yandex"), seed.artist_ids);
        assert!(anchor_track(&seed, "yandex").is_some());
        assert!(anchor_artist_ids(&seed, "soundcloud").is_empty());
        assert!(anchor_track(&seed, "soundcloud").is_none());
        seed.track.as_mut().unwrap().provider_track_id = "mock:123".into();
        assert_eq!(anchor_artist_ids(&seed, "mock"), seed.artist_ids);
        assert!(anchor_track(&seed, "mock").is_some());
    }
}
