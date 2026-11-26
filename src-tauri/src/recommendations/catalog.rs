//! Catalog-aware progressive fallback for candidate generation.
//!
//! When external (ListenBrainz/MusicBrainz) recording recommendations cannot be
//! matched to the playback catalog, the engine must not terminate. This module
//! produces *native* candidates directly from the playback source (SoundCloud)
//! using artist-level, related-track, and genre/tag discovery. Native candidates
//! already exist in the catalog, so they bypass external recording matching while
//! still being stream-verified for availability/DRM before entering the queue.
//!
//! Fallback stages (in priority order):
//!   2. Artist catalog discovery      (`SoundCloudArtistCatalog`)
//!   3. Related-track expansion       (`SoundCloudRelated`)
//!   4. Genre / tag discovery         (`SoundCloudTagDiscovery`)
//!
//! All stages share a bounded request budget and never lower recording-matching
//! accuracy: native candidates are only produced from the catalog itself.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::recommendations::types::{
    canonical_track_key, normalize_artist, normalize_title, CandidateChannel, CandidateProvenance,
    DiscoveryTier, RecommendationCandidate,
};
use crate::sources::{MusicSource, Track};

/// Seed material for catalog discovery, derived from the radio mode and taste
/// profile. Genres preserve the user's selected genre; artists enable
/// artist-level discovery when exact recording matching fails.
#[derive(Debug, Clone, Default)]
pub struct CatalogSeed {
    pub genres: Vec<String>,
    pub artists: Vec<String>,
}

impl CatalogSeed {
    pub fn is_empty(&self) -> bool {
        self.genres.is_empty() && self.artists.is_empty()
    }
}

#[derive(Debug, Clone, Default)]
pub struct CatalogStats {
    pub stages_attempted: Vec<&'static str>,
    pub native_candidates: usize,
    pub rejected: usize,
    pub requests: usize,
}

struct Budget {
    used: usize,
    limit: usize,
    cancel: Arc<AtomicBool>,
}

impl Budget {
    fn new(limit: usize, cancel: Arc<AtomicBool>) -> Self {
        Self {
            used: 0,
            limit: limit.max(1),
            cancel,
        }
    }

    fn try_consume(&mut self) -> bool {
        if self.cancel.load(Ordering::Acquire) || self.used >= self.limit {
            return false;
        }
        self.used += 1;
        true
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}

/// Run progressive catalog fallback and return native candidates plus stats.
///
/// `budget_limit` bounds the number of source requests. The selected genre and
/// discovery depth are preserved by the caller and only used to shape discovery
/// breadth here.
pub async fn discover_native_candidates(
    source: &dyn MusicSource,
    seed: &CatalogSeed,
    depth: u8,
    budget_limit: usize,
    cancel: Arc<AtomicBool>,
) -> (Vec<RecommendationCandidate>, CatalogStats) {
    let mut budget = Budget::new(budget_limit, cancel);
    let mut stats = CatalogStats::default();
    let mut out: Vec<RecommendationCandidate> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut native_seeds: Vec<Track> = Vec::new();

    if seed.is_empty() {
        return (out, stats);
    }

    // Stage 2: artist-level catalog discovery.
    if !seed.artists.is_empty() {
        stats.stages_attempted.push("artist_catalog");
        for artist in seed.artists.iter().take(3) {
            if budget.cancelled() || !budget.try_consume() {
                break;
            }
            stats.requests += 1;
            match source.artist_catalog(artist, 20).await {
                Ok(tracks) => {
                    for track in tracks {
                        if let Some(c) = native_candidate(
                            track,
                            CandidateChannel::SoundCloudArtistCatalog,
                            artist,
                            DiscoveryTier::Close,
                            seed.genres
                                .first()
                                .map(|g| vec![g.clone()])
                                .unwrap_or_default(),
                            0.72,
                            &mut seen,
                            &mut stats,
                        ) {
                            native_seeds.push(c.native_track.clone().unwrap());
                            out.push(c);
                        }
                    }
                }
                Err(err) => {
                    tracing::debug!(error = %err, artist, "catalog artist discovery failed");
                }
            }
        }
    }

    // Stage 3: related-track expansion from native seeds discovered so far.
    if !native_seeds.is_empty() {
        stats.stages_attempted.push("related_tracks");
        let related_seeds: Vec<Track> = native_seeds.iter().take(3).cloned().collect();
        for seed_track in related_seeds {
            if budget.cancelled() || !budget.try_consume() {
                break;
            }
            stats.requests += 1;
            match source.related_tracks(&seed_track.id, 16).await {
                Ok(tracks) => {
                    for track in tracks {
                        if let Some(c) = native_candidate(
                            track,
                            CandidateChannel::SoundCloudRelated,
                            &seed_track.artist,
                            DiscoveryTier::Adjacent,
                            seed.genres
                                .first()
                                .map(|g| vec![g.clone()])
                                .unwrap_or_default(),
                            0.66,
                            &mut seen,
                            &mut stats,
                        ) {
                            out.push(c);
                        }
                    }
                }
                Err(err) => {
                    tracing::debug!(error = %err, "catalog related-track discovery failed");
                }
            }
        }
    }

    // Stage 4: genre / tag discovery (always attempted; preserves selected genre).
    if !seed.genres.is_empty() {
        stats.stages_attempted.push("tag_catalog");
        let tag_breadth = if depth >= 60 { 3 } else { 2 };
        for genre in seed.genres.iter().take(tag_breadth) {
            if budget.cancelled() || !budget.try_consume() {
                break;
            }
            stats.requests += 1;
            match source.tag_catalog(genre, 24).await {
                Ok(tracks) => {
                    for track in tracks {
                        let tier = if depth >= 60 {
                            DiscoveryTier::Adjacent
                        } else {
                            DiscoveryTier::Experimental
                        };
                        if let Some(c) = native_candidate(
                            track,
                            CandidateChannel::SoundCloudTagDiscovery,
                            genre,
                            tier,
                            vec![genre.clone()],
                            0.60,
                            &mut seen,
                            &mut stats,
                        ) {
                            out.push(c);
                        }
                    }
                }
                Err(err) => {
                    tracing::debug!(error = %err, genre, "catalog tag discovery failed");
                }
            }
        }
    }

    (out, stats)
}

#[allow(clippy::too_many_arguments)]
fn native_candidate(
    track: Track,
    channel: CandidateChannel,
    seed_label: &str,
    tier: DiscoveryTier,
    tags: Vec<String>,
    base_similarity: f64,
    seen: &mut std::collections::HashSet<String>,
    stats: &mut CatalogStats,
) -> Option<RecommendationCandidate> {
    if !track.playable {
        stats.rejected += 1;
        return None;
    }
    let norm_artist = normalize_artist(&track.artist);
    let norm_title = normalize_title(&track.title);
    if norm_artist.is_empty() || norm_title.is_empty() {
        stats.rejected += 1;
        return None;
    }
    let canonical = canonical_track_key(&track.artist, &track.title);
    if !seen.insert(canonical.clone()) {
        return None;
    }
    stats.native_candidates += 1;
    Some(RecommendationCandidate {
        canonical_key: canonical,
        recording_mbid: None,
        artist_mbid: None,
        artist: track.artist.trim().to_string(),
        title: track.title.trim().to_string(),
        normalized_artist: norm_artist,
        normalized_title: norm_title,
        duration_ms: Some(track.duration_ms),
        total_listen_count: None,
        total_user_count: None,
        catalog_rank: None,
        tags,
        related_artists: Vec::new(),
        related_recordings: Vec::new(),
        provenances: vec![CandidateProvenance {
            channel,
            seed_label: seed_label.to_string(),
            hop_distance: 1,
            calibrated_similarity: base_similarity.clamp(0.0, 1.0),
            path: vec![seed_label.to_string()],
        }],
        tier,
        native_track: Some(track),
    })
}
