use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use crate::error::AppError;
use crate::recommendations::cache::ResponseCache;
use crate::recommendations::exploration::ExplorationEngine;
use crate::recommendations::profile::TasteProfileStore;
use crate::recommendations::types::{
    canonical_track_key, normalize_artist, normalize_tag, normalize_title, CandidateChannel,
    CandidateProvenance, DiscoveryTier, LbRadioMode, ProviderRecordingMeta, RadioMode,
    RecommendationCandidate, RecommendationProvider,
};

const COLD_START_TAGS: [&str; 8] = [
    "breakcore",
    "house",
    "ambient",
    "industrial ambient",
    "idm",
    "drum and bass",
    "dark ambient",
    "jungle",
];

#[derive(Debug, Clone)]
pub struct GenerationStats {
    pub api_requests: usize,
    pub raw_candidates: usize,
    pub deduplicated_candidates: usize,
}

struct ApiBudget {
    used: AtomicUsize,
    limit: usize,
    generation: u64,
    cancel: Arc<AtomicBool>,
}

impl ApiBudget {
    fn new(limit: usize, generation: u64, cancel: Arc<AtomicBool>) -> Self {
        Self {
            used: AtomicUsize::new(0),
            limit: limit.max(1),
            generation,
            cancel,
        }
    }

    fn try_consume(&self) -> bool {
        if self.cancel.load(Ordering::Acquire) {
            return false;
        }
        let prev = self.used.fetch_add(1, Ordering::AcqRel);
        if prev >= self.limit {
            self.used.fetch_sub(1, Ordering::AcqRel);
            false
        } else {
            true
        }
    }

    fn count(&self) -> usize {
        self.used.load(Ordering::Acquire)
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}

struct PendingMbidItem {
    recording_mbid: String,
    provenance: CandidateProvenance,
    tier: DiscoveryTier,
    tags: Vec<String>,
    related_artists: Vec<String>,
    related_recordings: Vec<String>,
    listen_count_hint: Option<u64>,
    catalog_rank: Option<usize>,
}

pub struct CandidateGenerator;

impl CandidateGenerator {
    #[allow(clippy::too_many_arguments)]
    pub async fn generate(
        provider: &dyn RecommendationProvider,
        profile: &TasteProfileStore,
        cache: &ResponseCache,
        mode: &RadioMode,
        discovery_depth: u8,
        budget_limit: usize,
        seed_rng: u64,
        generation: u64,
        cancel: Arc<AtomicBool>,
    ) -> Result<(Vec<RecommendationCandidate>, GenerationStats), AppError> {
        // Mix the generation counter into the RNG so successive regenerations
        // explore different pages/seeds instead of replaying the same top-N.
        let seed_rng = seed_rng ^ generation.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let budget = ApiBudget::new(budget_limit, generation, Arc::clone(&cancel));
        let mut pool: HashMap<String, RecommendationCandidate> = HashMap::new();
        let mut mbid_index: HashMap<String, String> = HashMap::new();
        let mut pending_mbids: Vec<PendingMbidItem> = Vec::new();
        let mut raw_count = 0usize;

        match mode {
            RadioMode::ForYou => {
                Self::generate_for_you(
                    provider,
                    profile,
                    discovery_depth,
                    &budget,
                    seed_rng,
                    &mut pending_mbids,
                    &mut pool,
                    &mut mbid_index,
                    &mut raw_count,
                    &cancel,
                )
                .await;
            }
            RadioMode::GenreRadio { genre } => {
                Self::explore_genre_scene(
                    provider,
                    genre,
                    discovery_depth,
                    &budget,
                    seed_rng,
                    &mut pending_mbids,
                    &cancel,
                )
                .await;
            }
            RadioMode::TrackRadio { artist, title, .. } => {
                Self::generate_track_radio(
                    provider,
                    artist,
                    title,
                    discovery_depth,
                    &budget,
                    seed_rng,
                    &mut pending_mbids,
                    &mut pool,
                    &mut mbid_index,
                    &mut raw_count,
                    &cancel,
                )
                .await;
            }
            RadioMode::ArtistRadio { artist } => {
                Self::generate_artist_radio(
                    provider,
                    artist,
                    discovery_depth,
                    &budget,
                    seed_rng,
                    &mut pending_mbids,
                    &mut pool,
                    &mut mbid_index,
                    &mut raw_count,
                    &cancel,
                )
                .await;
            }
            RadioMode::DeepDiscovery { seed_genre } => {
                Self::generate_deep_discovery(
                    provider,
                    profile,
                    seed_genre.as_deref(),
                    discovery_depth.max(70),
                    &budget,
                    seed_rng,
                    &mut pending_mbids,
                    &cancel,
                )
                .await;
            }
        }

        // Batch-enrich all discovered recording MBIDs with metadata & popularity
        if !pending_mbids.is_empty() && !cancel.load(Ordering::Acquire) {
            Self::hydrate_pending_mbids(
                provider,
                &pending_mbids,
                &budget,
                &mut pool,
                &mut mbid_index,
                &mut raw_count,
                &cancel,
            )
            .await;
        }

        // Local cached fallback if external endpoints were unreachable or returned empty
        if pool.is_empty() && !cancel.load(Ordering::Acquire) {
            let tag_hint = match mode {
                RadioMode::GenreRadio { genre } => Some(genre.as_str()),
                RadioMode::DeepDiscovery { seed_genre } => seed_genre.as_deref(),
                _ => None,
            };
            if let Ok(fallback) = cache.load_fallback_candidates(tag_hint, 30) {
                for c in fallback {
                    raw_count += 1;
                    pool.insert(c.canonical_key.clone(), c);
                }
            }
        }

        let candidates: Vec<RecommendationCandidate> = pool.into_values().collect();
        if !candidates.is_empty() {
            let context = candidate_context(mode);
            let _ = cache.store_candidates(&candidates, &context);
        }

        let stats = GenerationStats {
            api_requests: budget.count(),
            raw_candidates: raw_count,
            deduplicated_candidates: candidates.len(),
        };
        Ok((candidates, stats))
    }

    #[allow(clippy::too_many_arguments)]
    async fn generate_for_you(
        provider: &dyn RecommendationProvider,
        profile: &TasteProfileStore,
        depth: u8,
        budget: &ApiBudget,
        seed_rng: u64,
        pending: &mut Vec<PendingMbidItem>,
        pool: &mut HashMap<String, RecommendationCandidate>,
        mbid_index: &mut HashMap<String, String>,
        raw_count: &mut usize,
        cancel: &Arc<AtomicBool>,
    ) {
        let now = crate::db::now_epoch();
        let seed_tracks = profile.top_seed_tracks(3).unwrap_or_default();
        let seed_artists = profile.top_seed_artists(3).unwrap_or_default();
        let mut seed_tags = profile.session_top_tags(2, now);
        for t in profile.top_seed_tags(3).unwrap_or_default() {
            if !seed_tags
                .iter()
                .any(|x| x.name.eq_ignore_ascii_case(&t.name))
            {
                seed_tags.push(t);
            }
        }

        // 1. Recording discovery from liked/top tracks
        for st in seed_tracks.iter().take(2) {
            if budget.cancelled() {
                break;
            }
            let rec_mbid = if let Some(m) = st.recording_mbid.clone() {
                Some(m)
            } else if budget.try_consume() {
                provider
                    .resolve_recording_mbid(&st.artist, &st.title, cancel)
                    .await
                    .ok()
                    .flatten()
                    .and_then(|m| m.recording_mbid)
            } else {
                None
            };

            if let Some(mbid) = rec_mbid {
                if budget.try_consume() {
                    if let Ok(sims) = provider.similar_recordings(&mbid, 18, cancel).await {
                        let seed_label = format!("{} — {}", st.artist, st.title);
                        for (idx, sim) in sims.into_iter().enumerate() {
                            let cal = calibrate_labs_score(sim.score, idx);
                            let tier = if idx < 7 {
                                DiscoveryTier::Close
                            } else {
                                DiscoveryTier::Adjacent
                            };
                            pending.push(PendingMbidItem {
                                recording_mbid: sim.recording_mbid,
                                provenance: CandidateProvenance {
                                    channel: CandidateChannel::RecordingDiscovery,
                                    seed_label: seed_label.clone(),
                                    hop_distance: 1,
                                    calibrated_similarity: cal,
                                    path: vec![seed_label.clone()],
                                },
                                tier,
                                tags: Vec::new(),
                                related_artists: Vec::new(),
                                related_recordings: vec![mbid.clone()],
                                listen_count_hint: None,
                                catalog_rank: Some(idx + 1),
                            });
                        }
                    }
                }
            }
        }

        // 2. Artist discovery from favorite artists
        let (pop_begin, pop_end) = depth_to_pop_range(depth);
        let lb_mode = depth_to_lb_mode(depth);
        for sa in seed_artists.iter().take(2) {
            if budget.cancelled() {
                break;
            }
            let artist_mbid = if let Some(m) = sa.artist_mbid.clone() {
                Some(m)
            } else if budget.try_consume() {
                provider
                    .resolve_artist_mbid(&sa.name, cancel)
                    .await
                    .ok()
                    .flatten()
                    .map(|(id, _)| id)
            } else {
                None
            };

            if let Some(ambid) = artist_mbid {
                if budget.try_consume() {
                    if let Ok(items) = provider
                        .artist_radio_recordings(&ambid, lb_mode, 6, 4, pop_begin, pop_end, cancel)
                        .await
                    {
                        for (idx, it) in items.into_iter().enumerate() {
                            let tier = ExplorationEngine::classify_tier(1, false, Some(idx + 1));
                            pending.push(PendingMbidItem {
                                recording_mbid: it.recording_mbid,
                                provenance: CandidateProvenance {
                                    channel: CandidateChannel::ArtistDiscovery,
                                    seed_label: sa.name.clone(),
                                    hop_distance: 1,
                                    calibrated_similarity: calibrate_artist_radio_rank(idx),
                                    path: vec![sa.name.clone(), it.similar_artist_name.clone()],
                                },
                                tier,
                                tags: Vec::new(),
                                related_artists: vec![sa.name.clone()],
                                related_recordings: Vec::new(),
                                listen_count_hint: Some(it.total_listen_count),
                                catalog_rank: Some(idx + 1),
                            });
                        }
                    }
                }
            }
        }

        // 3. Genre discovery + cold-start fallback
        if seed_tags.is_empty() {
            let idx = (seed_rng as usize) % COLD_START_TAGS.len();
            Self::explore_genre_scene(
                provider,
                COLD_START_TAGS[idx],
                depth,
                budget,
                seed_rng,
                pending,
                cancel,
            )
            .await;
        } else {
            for tag in seed_tags.iter().take(2) {
                if budget.cancelled() {
                    break;
                }
                Self::explore_genre_scene(
                    provider, &tag.name, depth, budget, seed_rng, pending, cancel,
                )
                .await;
            }
        }

        // Optional prompt-based LB Radio boost when user token is configured
        if provider.has_optional_auth() && !seed_artists.is_empty() && budget.try_consume() {
            let prompt = format!("artist:({})", seed_artists[0].name);
            if let Ok(metas) = provider
                .explore_lb_radio_prompt(&prompt, lb_mode, cancel)
                .await
            {
                for meta in metas.into_iter().take(12) {
                    *raw_count += 1;
                    merge_meta_candidate(
                        pool,
                        mbid_index,
                        meta,
                        &[seed_artists[0].name.clone()],
                        &[],
                        CandidateProvenance {
                            channel: CandidateChannel::ArtistDiscovery,
                            seed_label: seed_artists[0].name.clone(),
                            hop_distance: 1,
                            calibrated_similarity: 0.78,
                            path: vec![seed_artists[0].name.clone()],
                        },
                        DiscoveryTier::Close,
                    );
                }
            }
        }
    }

    async fn explore_genre_scene(
        provider: &dyn RecommendationProvider,
        genre: &str,
        depth: u8,
        budget: &ApiBudget,
        seed_rng: u64,
        pending: &mut Vec<PendingMbidItem>,
        cancel: &Arc<AtomicBool>,
    ) {
        let (pop_begin, pop_end) = depth_to_pop_range(depth);

        // 1. Primary genre tag recordings via LB Radio Tags
        if budget.try_consume() {
            if let Ok(mut rows) = provider
                .tag_radio_recordings(&[genre.to_string()], pop_begin, pop_end, 40, cancel)
                .await
            {
                // Rotate by generation so successive regenerations surface
                // different pages instead of replaying the same top-N.
                if !rows.is_empty() && budget.generation > 0 {
                    let shift = (budget.generation as usize * 7) % rows.len();
                    rows.rotate_left(shift);
                }
                let picked = pick_weighted_tag_indices(&rows, 28, seed_rng);
                for (rank_pos, idx) in picked.into_iter().enumerate() {
                    let row = &rows[idx];
                    let cal = calibrate_tag_percent(row.percent, row.tag_count, false);
                    let tier = ExplorationEngine::classify_tier(
                        if row.percent >= 50.0 { 0 } else { 1 },
                        false,
                        Some(rank_pos + 1),
                    );
                    pending.push(PendingMbidItem {
                        recording_mbid: row.recording_mbid.clone(),
                        provenance: CandidateProvenance {
                            channel: CandidateChannel::GenreDiscovery,
                            seed_label: genre.to_string(),
                            hop_distance: 1,
                            calibrated_similarity: cal,
                            path: vec![genre.to_string()],
                        },
                        tier,
                        tags: vec![genre.to_string()],
                        related_artists: Vec::new(),
                        related_recordings: Vec::new(),
                        listen_count_hint: None,
                        catalog_rank: Some(rank_pos + 1),
                    });
                }
            }
        }

        // 2. Adjacent genres via ListenBrainz Labs tag-similarity
        if depth >= 15 && budget.try_consume() {
            if let Ok(adj_tags) = provider.similar_tags(genre, 10, cancel).await {
                let num_adj = if depth >= 65 { 3 } else { 2 };
                let filtered: Vec<_> = adj_tags
                    .into_iter()
                    .filter(|t| normalize_tag(&t.tag) != normalize_tag(genre))
                    .collect();
                let picked = pick_diverse_indices(filtered.len(), num_adj, seed_rng ^ 0x51A7);
                for t_idx in picked {
                    let adj = &filtered[t_idx];
                    if !budget.try_consume() {
                        break;
                    }
                    if let Ok(rows) = provider
                        .tag_radio_recordings(
                            std::slice::from_ref(&adj.tag),
                            pop_begin.saturating_sub(10),
                            pop_end,
                            20,
                            cancel,
                        )
                        .await
                    {
                        for (r_idx, row) in rows.into_iter().take(12).enumerate() {
                            let cal = calibrate_tag_percent(row.percent, row.tag_count, true);
                            let tier = ExplorationEngine::classify_tier(2, true, Some(r_idx + 1));
                            pending.push(PendingMbidItem {
                                recording_mbid: row.recording_mbid,
                                provenance: CandidateProvenance {
                                    channel: CandidateChannel::AdjacentGenre,
                                    seed_label: format!("{genre} → {}", adj.tag),
                                    hop_distance: 2,
                                    calibrated_similarity: cal,
                                    path: vec![genre.to_string(), adj.tag.clone()],
                                },
                                tier,
                                tags: vec![adj.tag.clone()],
                                related_artists: Vec::new(),
                                related_recordings: Vec::new(),
                                listen_count_hint: None,
                                catalog_rank: Some(r_idx + 1),
                            });
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn generate_track_radio(
        provider: &dyn RecommendationProvider,
        artist: &str,
        title: &str,
        depth: u8,
        budget: &ApiBudget,
        seed_rng: u64,
        pending: &mut Vec<PendingMbidItem>,
        pool: &mut HashMap<String, RecommendationCandidate>,
        mbid_index: &mut HashMap<String, String>,
        raw_count: &mut usize,
        cancel: &Arc<AtomicBool>,
    ) {
        let seed_label = format!("{artist} — {title}");
        let resolved = if budget.try_consume() {
            provider
                .resolve_recording_mbid(artist, title, cancel)
                .await
                .ok()
                .flatten()
        } else {
            None
        };

        let rec_mbid = resolved.as_ref().and_then(|r| r.recording_mbid.clone());
        let mut artist_mbid = resolved.as_ref().and_then(|r| r.artist_mbid.clone());
        let mut seed_tags = resolved.map(|r| r.tags).unwrap_or_default();

        if let Some(ref rmbid) = rec_mbid {
            if seed_tags.is_empty() && budget.try_consume() {
                if let Ok(metas) = provider
                    .recording_metadata_batch(std::slice::from_ref(rmbid), cancel)
                    .await
                {
                    if let Some(m) = metas.into_iter().next() {
                        seed_tags = m.tags;
                        if artist_mbid.is_none() {
                            artist_mbid = m.artist_mbid;
                        }
                    }
                }
            }

            // Hop 1: similar recordings via Labs
            if budget.try_consume() {
                if let Ok(sims) = provider.similar_recordings(rmbid, 25, cancel).await {
                    let hop1_mbid = sims.first().map(|s| s.recording_mbid.clone());
                    for (idx, sim) in sims.into_iter().enumerate() {
                        let cal = calibrate_labs_score(sim.score, idx);
                        let tier = if idx < 8 {
                            DiscoveryTier::Close
                        } else {
                            DiscoveryTier::Adjacent
                        };
                        pending.push(PendingMbidItem {
                            recording_mbid: sim.recording_mbid,
                            provenance: CandidateProvenance {
                                channel: CandidateChannel::RecordingDiscovery,
                                seed_label: seed_label.clone(),
                                hop_distance: 1,
                                calibrated_similarity: cal,
                                path: vec![seed_label.clone()],
                            },
                            tier,
                            tags: seed_tags.iter().take(2).cloned().collect(),
                            related_artists: vec![artist.to_string()],
                            related_recordings: vec![rmbid.clone()],
                            listen_count_hint: None,
                            catalog_rank: Some(idx + 1),
                        });
                    }

                    // Hop 2: graph walk from top similar recording -> similar recordings
                    if depth >= 35 {
                        if let Some(h1) = hop1_mbid {
                            if budget.try_consume() {
                                if let Ok(hop2) = provider.similar_recordings(&h1, 12, cancel).await
                                {
                                    for (idx, sim) in hop2.into_iter().enumerate() {
                                        let cal = calibrate_labs_score(sim.score, idx) * 0.76;
                                        pending.push(PendingMbidItem {
                                            recording_mbid: sim.recording_mbid,
                                            provenance: CandidateProvenance {
                                                channel: CandidateChannel::GraphExploration,
                                                seed_label: seed_label.clone(),
                                                hop_distance: 2,
                                                calibrated_similarity: cal,
                                                path: vec![
                                                    seed_label.clone(),
                                                    sim.artist
                                                        .unwrap_or_else(|| "Related".to_string()),
                                                ],
                                            },
                                            tier: DiscoveryTier::Experimental,
                                            tags: Vec::new(),
                                            related_artists: Vec::new(),
                                            related_recordings: vec![h1.clone()],
                                            listen_count_hint: None,
                                            catalog_rank: Some(idx + 1),
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Artist expansion fallback/complement
        if artist_mbid.is_none() && budget.try_consume() {
            artist_mbid = provider
                .resolve_artist_mbid(artist, cancel)
                .await
                .ok()
                .flatten()
                .map(|(id, _)| id);
        }
        if let Some(ambid) = artist_mbid {
            Self::expand_artist_radio_and_graph(
                provider, &ambid, artist, depth, budget, seed_rng, pending, pool, mbid_index,
                raw_count, cancel,
            )
            .await;
        }

        if let Some(primary_tag) = seed_tags.first() {
            if depth >= 25 {
                Self::explore_genre_scene(
                    provider,
                    primary_tag,
                    depth,
                    budget,
                    seed_rng,
                    pending,
                    cancel,
                )
                .await;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn generate_artist_radio(
        provider: &dyn RecommendationProvider,
        artist: &str,
        depth: u8,
        budget: &ApiBudget,
        seed_rng: u64,
        pending: &mut Vec<PendingMbidItem>,
        pool: &mut HashMap<String, RecommendationCandidate>,
        mbid_index: &mut HashMap<String, String>,
        raw_count: &mut usize,
        cancel: &Arc<AtomicBool>,
    ) {
        let Some((artist_mbid, resolved_name)) = (if budget.try_consume() {
            provider
                .resolve_artist_mbid(artist, cancel)
                .await
                .ok()
                .flatten()
        } else {
            None
        }) else {
            return;
        };

        // Deep catalog sampling for seed artist (non-zero offset based on seed_rng)
        if budget.try_consume() {
            let offset = ((seed_rng % 3) * 8) as usize;
            if let Ok(recs) = provider
                .browse_artist_recordings(&artist_mbid, &resolved_name, 15, offset, cancel)
                .await
            {
                for meta in sample_catalog(&recs, 4, seed_rng) {
                    *raw_count += 1;
                    merge_meta_candidate(
                        pool,
                        mbid_index,
                        meta,
                        &[],
                        &[],
                        CandidateProvenance {
                            channel: CandidateChannel::ArtistDiscovery,
                            seed_label: resolved_name.clone(),
                            hop_distance: 1,
                            calibrated_similarity: 0.78,
                            path: vec![resolved_name.clone()],
                        },
                        DiscoveryTier::Close,
                    );
                }
            }
        }

        Self::expand_artist_radio_and_graph(
            provider,
            &artist_mbid,
            &resolved_name,
            depth,
            budget,
            seed_rng,
            pending,
            pool,
            mbid_index,
            raw_count,
            cancel,
        )
        .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn expand_artist_radio_and_graph(
        provider: &dyn RecommendationProvider,
        artist_mbid: &str,
        artist_name: &str,
        depth: u8,
        budget: &ApiBudget,
        seed_rng: u64,
        pending: &mut Vec<PendingMbidItem>,
        pool: &mut HashMap<String, RecommendationCandidate>,
        mbid_index: &mut HashMap<String, String>,
        raw_count: &mut usize,
        cancel: &Arc<AtomicBool>,
    ) {
        let (pop_begin, pop_end) = depth_to_pop_range(depth);
        let lb_mode = depth_to_lb_mode(depth);

        // 1. LB Radio Artist endpoint (includes similar artists + their recordings)
        if budget.try_consume() {
            if let Ok(items) = provider
                .artist_radio_recordings(artist_mbid, lb_mode, 10, 4, pop_begin, pop_end, cancel)
                .await
            {
                for (idx, it) in items.into_iter().enumerate() {
                    let tier = ExplorationEngine::classify_tier(1, false, Some(idx + 1));
                    pending.push(PendingMbidItem {
                        recording_mbid: it.recording_mbid,
                        provenance: CandidateProvenance {
                            channel: CandidateChannel::ArtistDiscovery,
                            seed_label: artist_name.to_string(),
                            hop_distance: 1,
                            calibrated_similarity: calibrate_artist_radio_rank(idx),
                            path: vec![artist_name.to_string(), it.similar_artist_name],
                        },
                        tier,
                        tags: Vec::new(),
                        related_artists: vec![artist_name.to_string()],
                        related_recordings: Vec::new(),
                        listen_count_hint: Some(it.total_listen_count),
                        catalog_rank: Some(idx + 1),
                    });
                }
            }
        }

        // 2. Labs similar-artists -> MusicBrainz catalog cuts (not just top hits)
        if budget.try_consume() {
            if let Ok(sim_artists) = provider.similar_artists(artist_mbid, 12, cancel).await {
                let picked = pick_diverse_indices(sim_artists.len(), 3, seed_rng ^ 0x7777);
                for a_idx in picked {
                    let sa = &sim_artists[a_idx];
                    if !budget.try_consume() {
                        break;
                    }
                    let offset = ((seed_rng ^ (a_idx as u64)) % 2 * 6) as usize;
                    if let Ok(recs) = provider
                        .browse_artist_recordings(&sa.artist_mbid, &sa.name, 12, offset, cancel)
                        .await
                    {
                        for meta in sample_catalog(&recs, 4, seed_rng ^ (a_idx as u64)) {
                            *raw_count += 1;
                            let cal = calibrate_labs_score(sa.score, a_idx) * 0.85;
                            let tier = ExplorationEngine::classify_tier(
                                if depth >= 60 { 2 } else { 1 },
                                false,
                                meta.catalog_rank,
                            );
                            merge_meta_candidate(
                                pool,
                                mbid_index,
                                meta,
                                &[artist_name.to_string()],
                                &[],
                                CandidateProvenance {
                                    channel: CandidateChannel::GraphExploration,
                                    seed_label: artist_name.to_string(),
                                    hop_distance: 2,
                                    calibrated_similarity: cal,
                                    path: vec![artist_name.to_string(), sa.name.clone()],
                                },
                                tier,
                            );
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn generate_deep_discovery(
        provider: &dyn RecommendationProvider,
        profile: &TasteProfileStore,
        seed_genre: Option<&str>,
        depth: u8,
        budget: &ApiBudget,
        seed_rng: u64,
        pending: &mut Vec<PendingMbidItem>,
        cancel: &Arc<AtomicBool>,
    ) {
        let genre = seed_genre
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                profile
                    .top_seed_tags(1)
                    .ok()
                    .and_then(|v| v.into_iter().next().map(|t| t.name))
            })
            .unwrap_or_else(|| {
                COLD_START_TAGS[(seed_rng as usize) % COLD_START_TAGS.len()].to_string()
            });

        // Underground-biased popularity range (0..70) + adjacent tags
        if budget.try_consume() {
            if let Ok(adj_tags) = provider.similar_tags(&genre, 12, cancel).await {
                let picked = pick_diverse_indices(adj_tags.len(), 3, seed_rng ^ 0xBEEF);
                for idx in picked {
                    let adj = &adj_tags[idx];
                    if !budget.try_consume() {
                        break;
                    }
                    if let Ok(rows) = provider
                        .tag_radio_recordings(std::slice::from_ref(&adj.tag), 0, 70, 20, cancel)
                        .await
                    {
                        for (r_idx, row) in rows.into_iter().take(12).enumerate() {
                            pending.push(PendingMbidItem {
                                recording_mbid: row.recording_mbid,
                                provenance: CandidateProvenance {
                                    channel: CandidateChannel::GraphExploration,
                                    seed_label: format!("{genre} → {}", adj.tag),
                                    hop_distance: 2,
                                    calibrated_similarity: calibrate_tag_percent(
                                        row.percent,
                                        row.tag_count,
                                        true,
                                    ),
                                    path: vec![genre.clone(), adj.tag.clone()],
                                },
                                tier: DiscoveryTier::Experimental,
                                tags: vec![adj.tag.clone()],
                                related_artists: Vec::new(),
                                related_recordings: Vec::new(),
                                listen_count_hint: None,
                                catalog_rank: Some(r_idx + 1),
                            });
                        }
                    }
                }
            }
        }

        Self::explore_genre_scene(provider, &genre, depth, budget, seed_rng, pending, cancel).await;
    }

    async fn hydrate_pending_mbids(
        provider: &dyn RecommendationProvider,
        pending: &[PendingMbidItem],
        budget: &ApiBudget,
        pool: &mut HashMap<String, RecommendationCandidate>,
        mbid_index: &mut HashMap<String, String>,
        raw_count: &mut usize,
        cancel: &Arc<AtomicBool>,
    ) {
        let mut by_mbid: HashMap<String, Vec<&PendingMbidItem>> = HashMap::new();
        let mut ordered_mbids: Vec<String> = Vec::new();
        for item in pending {
            if !by_mbid.contains_key(&item.recording_mbid) {
                ordered_mbids.push(item.recording_mbid.clone());
            }
            by_mbid
                .entry(item.recording_mbid.clone())
                .or_default()
                .push(item);
        }
        ordered_mbids.truncate(50);

        let mut meta_map: HashMap<String, ProviderRecordingMeta> = HashMap::new();
        for chunk in ordered_mbids.chunks(25) {
            if !budget.try_consume() {
                break;
            }
            if let Ok(metas) = provider.recording_metadata_batch(chunk, cancel).await {
                for m in metas {
                    if let Some(ref id) = m.recording_mbid {
                        meta_map.insert(id.clone(), m);
                    }
                }
            }
        }

        let mut pop_map: HashMap<String, (u64, u64)> = HashMap::new();
        let meta_mbids: Vec<String> = meta_map.keys().cloned().collect();
        if !meta_mbids.is_empty() && budget.try_consume() {
            if let Ok(pops) = provider
                .recording_popularity_batch(&meta_mbids, cancel)
                .await
            {
                for p in pops {
                    pop_map.insert(p.mbid, (p.total_listen_count, p.total_user_count));
                }
            }
        }

        for mbid in ordered_mbids {
            let Some(mut meta) = meta_map.remove(&mbid) else {
                continue;
            };
            if let Some(&(listens, users)) = pop_map.get(&mbid) {
                meta.total_listen_count = Some(listens);
                meta.total_user_count = Some(users);
            }
            if let Some(items) = by_mbid.get(&mbid) {
                for item in items {
                    *raw_count += 1;
                    let mut enriched = meta.clone();
                    if enriched.total_listen_count.is_none() {
                        enriched.total_listen_count = item.listen_count_hint;
                    }
                    enriched.catalog_rank = enriched.catalog_rank.or(item.catalog_rank);
                    for t in &item.tags {
                        if !enriched.tags.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                            enriched.tags.push(t.clone());
                        }
                    }
                    merge_meta_candidate(
                        pool,
                        mbid_index,
                        enriched,
                        &item.related_artists,
                        &item.related_recordings,
                        item.provenance.clone(),
                        item.tier,
                    );
                }
            }
        }
    }
}

/// The genre/context label used to isolate candidate caches and exposure
/// records for a given radio mode.
pub fn candidate_context(mode: &RadioMode) -> String {
    match mode {
        RadioMode::GenreRadio { genre } => normalize_tag(genre),
        RadioMode::DeepDiscovery { seed_genre } => seed_genre
            .as_deref()
            .map(normalize_tag)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "deep_discovery".to_string()),
        RadioMode::TrackRadio { .. } => "track_radio".to_string(),
        RadioMode::ArtistRadio { .. } => "artist_radio".to_string(),
        RadioMode::ForYou => "for_you".to_string(),
    }
}

pub fn depth_to_lb_mode(depth: u8) -> LbRadioMode {
    if depth <= 30 {
        LbRadioMode::Easy
    } else if depth <= 70 {
        LbRadioMode::Medium
    } else {
        LbRadioMode::Hard
    }
}

pub fn depth_to_pop_range(depth: u8) -> (u8, u8) {
    let d = depth.min(100);
    if d <= 25 {
        (30, 100)
    } else if d <= 60 {
        (15, 100)
    } else if d <= 85 {
        (5, 90)
    } else {
        (0, 75)
    }
}

fn pick_weighted_tag_indices(
    rows: &[crate::recommendations::types::ProviderTagRecording],
    count: usize,
    seed: u64,
) -> Vec<usize> {
    if rows.len() <= count {
        return (0..rows.len()).collect();
    }
    // Keep top high-tag-match rows + diverse sample across remainder
    let mut ranked: Vec<usize> = (0..rows.len()).collect();
    ranked.sort_by(|&a, &b| {
        let sa = rows[a].percent * (1.0 + (rows[a].tag_count as f64).ln_1p() * 0.25);
        let sb = rows[b].percent * (1.0 + (rows[b].tag_count as f64).ln_1p() * 0.25);
        sb.total_cmp(&sa)
    });
    let head_n = (count / 2).min(ranked.len());
    let mut out = ranked[..head_n].to_vec();
    let tail = &ranked[head_n..];
    for i in pick_diverse_indices(tail.len(), count - head_n, seed) {
        out.push(tail[i]);
    }
    out
}

pub fn sample_catalog(
    tracks: &[ProviderRecordingMeta],
    count: usize,
    seed: u64,
) -> Vec<ProviderRecordingMeta> {
    if tracks.len() <= count {
        return tracks.to_vec();
    }
    let mut picked_indices = Vec::with_capacity(count);
    let top_idx = (seed as usize) % tracks.len().min(2);
    picked_indices.push(top_idx);

    let deeper = pick_diverse_indices(
        tracks.len().saturating_sub(2),
        count - 1,
        seed ^ 0x9E37_79B9,
    );
    for d in deeper {
        let idx = d + 2;
        if idx < tracks.len() && !picked_indices.contains(&idx) {
            picked_indices.push(idx);
        }
    }
    picked_indices
        .into_iter()
        .map(|i| tracks[i].clone())
        .collect()
}

pub fn pick_diverse_indices(len: usize, count: usize, seed: u64) -> Vec<usize> {
    if len == 0 || count == 0 {
        return Vec::new();
    }
    if len <= count {
        return (0..len).collect();
    }
    let mut indices: Vec<usize> = (0..len).collect();
    let mut state = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    for i in (1..indices.len()).rev() {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let j = (z as usize) % (i + 1);
        indices.swap(i, j);
    }
    indices.truncate(count);
    indices
}

pub fn calibrate_tag_percent(percent: f64, tag_count: u64, adjacent_tag: bool) -> f64 {
    let p = (percent / 100.0).clamp(0.05, 1.0);
    let count_boost = ((tag_count as f64).ln_1p() / 3.0).min(0.25);
    let base = 0.35 + 0.45 * p.sqrt() + count_boost * 0.4;
    let factor = if adjacent_tag { 0.72 } else { 1.0 };
    (base * factor).clamp(0.10, 1.0)
}

pub fn calibrate_artist_radio_rank(rank_idx: usize) -> f64 {
    (0.84 / (1.0 + 0.045 * rank_idx as f64)).clamp(0.20, 0.90)
}

pub fn calibrate_labs_score(score: f64, rank_idx: usize) -> f64 {
    let rank_decay = 1.0 / (1.0 + 0.05 * rank_idx as f64);
    let norm = if score > 1.0 {
        (score / (score + 100.0)).clamp(0.2, 0.95)
    } else {
        score.clamp(0.2, 0.95)
    };
    (0.35 + 0.55 * norm * rank_decay).clamp(0.15, 0.95)
}

#[allow(clippy::too_many_arguments)]
pub fn merge_meta_candidate(
    pool: &mut HashMap<String, RecommendationCandidate>,
    mbid_index: &mut HashMap<String, String>,
    meta: ProviderRecordingMeta,
    related_artists: &[String],
    related_recordings: &[String],
    provenance: CandidateProvenance,
    tier: DiscoveryTier,
) {
    let norm_artist = normalize_artist(&meta.artist);
    let norm_title = normalize_title(&meta.title);
    if norm_artist.is_empty() || norm_title.is_empty() {
        return;
    }

    // Deduplicate by recording_mbid first, then by normalized canonical_track_key
    let canonical = canonical_track_key(&meta.artist, &meta.title);
    let key = if let Some(ref mbid) = meta.recording_mbid {
        if let Some(existing_key) = mbid_index.get(mbid) {
            existing_key.clone()
        } else {
            mbid_index.insert(mbid.clone(), canonical.clone());
            canonical
        }
    } else {
        canonical
    };

    let entry = pool
        .entry(key.clone())
        .or_insert_with(|| RecommendationCandidate {
            canonical_key: key,
            recording_mbid: meta.recording_mbid.clone(),
            artist_mbid: meta.artist_mbid.clone(),
            artist: meta.artist.trim().to_string(),
            title: meta.title.trim().to_string(),
            normalized_artist: norm_artist,
            normalized_title: norm_title,
            duration_ms: meta.duration_ms,
            total_listen_count: meta.total_listen_count,
            total_user_count: meta.total_user_count,
            catalog_rank: meta.catalog_rank,
            tags: Vec::new(),
            related_artists: Vec::new(),
            related_recordings: Vec::new(),
            provenances: Vec::new(),
            tier,
            native_track: None,
        });

    if entry.recording_mbid.is_none() {
        entry.recording_mbid = meta.recording_mbid;
    }
    if entry.artist_mbid.is_none() {
        entry.artist_mbid = meta.artist_mbid;
    }
    if entry.duration_ms.is_none() {
        entry.duration_ms = meta.duration_ms;
    }
    if entry.total_listen_count.is_none() || meta.total_listen_count > entry.total_listen_count {
        entry.total_listen_count = meta.total_listen_count.or(entry.total_listen_count);
    }
    if entry.total_user_count.is_none() || meta.total_user_count > entry.total_user_count {
        entry.total_user_count = meta.total_user_count.or(entry.total_user_count);
    }
    if let Some(rank) = meta.catalog_rank {
        entry.catalog_rank = Some(entry.catalog_rank.map_or(rank, |old| old.min(rank)));
    }

    let mut existing_tags: HashSet<String> = entry.tags.iter().map(|t| normalize_tag(t)).collect();
    for t in meta.tags {
        let nt = normalize_tag(&t);
        if !nt.is_empty() && existing_tags.insert(nt) {
            entry.tags.push(t.trim().to_string());
        }
    }
    for ra in related_artists {
        let nra = normalize_artist(ra);
        if !nra.is_empty() && !entry.related_artists.contains(&nra) {
            entry.related_artists.push(nra);
        }
    }
    for rr in related_recordings {
        if !rr.is_empty() && !entry.related_recordings.contains(rr) {
            entry.related_recordings.push(rr.clone());
        }
    }
    if matches!(
        (entry.tier, tier),
        (
            DiscoveryTier::Experimental,
            DiscoveryTier::Adjacent | DiscoveryTier::Close
        ) | (DiscoveryTier::Adjacent, DiscoveryTier::Close)
    ) {
        entry.tier = tier;
    }
    entry.provenances.push(provenance);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_by_mbid_and_canonical_key() {
        let mut pool = HashMap::new();
        let mut mbids = HashMap::new();

        merge_meta_candidate(
            &mut pool,
            &mut mbids,
            ProviderRecordingMeta {
                recording_mbid: Some("mbid-1".to_string()),
                artist_mbid: Some("ambid-1".to_string()),
                artist: "Aphex Twin".to_string(),
                title: "Flim".to_string(),
                duration_ms: Some(177_000),
                release_year: Some(1997),
                tags: vec!["idm".to_string()],
                total_listen_count: Some(100_000),
                total_user_count: Some(10_000),
                catalog_rank: Some(2),
            },
            &[],
            &[],
            CandidateProvenance {
                channel: CandidateChannel::RecordingDiscovery,
                seed_label: "Seed".to_string(),
                hop_distance: 1,
                calibrated_similarity: 0.85,
                path: vec![],
            },
            DiscoveryTier::Close,
        );

        merge_meta_candidate(
            &mut pool,
            &mut mbids,
            ProviderRecordingMeta {
                recording_mbid: Some("mbid-1".to_string()),
                artist_mbid: None,
                artist: "aphex twin".to_string(),
                title: "Flim [Remastered]".to_string(),
                duration_ms: None,
                release_year: None,
                tags: vec!["electronic".to_string(), "IDM".to_string()],
                total_listen_count: None,
                total_user_count: None,
                catalog_rank: Some(5),
            },
            &["Squarepusher".to_string()],
            &[],
            CandidateProvenance {
                channel: CandidateChannel::GenreDiscovery,
                seed_label: "idm".to_string(),
                hop_distance: 1,
                calibrated_similarity: 0.72,
                path: vec![],
            },
            DiscoveryTier::Adjacent,
        );

        assert_eq!(pool.len(), 1);
        let c = pool.values().next().unwrap();
        assert_eq!(c.provenances.len(), 2);
        assert_eq!(c.tags.len(), 2);
        assert_eq!(c.tier, DiscoveryTier::Close);
    }

    #[test]
    fn catalog_sampling_picks_deeper_cuts() {
        let recs: Vec<ProviderRecordingMeta> = (1..=15)
            .map(|r| ProviderRecordingMeta {
                recording_mbid: Some(format!("rec-{r}")),
                artist_mbid: None,
                artist: "Artist".to_string(),
                title: format!("Track {r}"),
                duration_ms: None,
                release_year: None,
                tags: Vec::new(),
                total_listen_count: None,
                total_user_count: None,
                catalog_rank: Some(r),
            })
            .collect();
        let sampled = sample_catalog(&recs, 4, 42);
        assert_eq!(sampled.len(), 4);
        assert!(sampled.iter().any(|t| t.catalog_rank.unwrap_or(0) > 2));
    }
}
