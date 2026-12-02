//! Discovery Engine: controlled exploration over Fatigue-adjusted
//! recommendations without mutating user taste profiles or bypassing Fatigue.

use std::collections::{HashMap, VecDeque};

use crate::recommendations::discovery::artist_graph::DiscoveryArtistGraph;
use crate::recommendations::discovery::confidence::evaluate_discovery_confidence;
use crate::recommendations::discovery::config::DiscoveryConfig;
use crate::recommendations::discovery::diagnostics::{
    DiscoveryDecision, DiscoveryDiagnostics, DiscoveryReason,
};
use crate::recommendations::discovery::exploration::AdaptiveExplorationState;
use crate::recommendations::discovery::familiarity::{classify_familiarity, FamiliarityCategory};
use crate::recommendations::discovery::feedback::ProgressiveArtistDiscovery;
use crate::recommendations::discovery::novelty::user_novelty_score;
use crate::recommendations::fatigue::diagnostics::{FatigueAdjustedItem, PoolReplenishStatus};
use crate::recommendations::fatigue::FatigueResult;
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;

pub struct DiscoveryResult {
    pub decisions: Vec<DiscoveryDecision>,
    pub diagnostics: DiscoveryDiagnostics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum QuotaBucket {
    FamiliarTrack,
    NewTrackFamiliarArtist,
    RelatedOrNewArtist,
    AdjacentGenre,
    Experimental,
}

impl QuotaBucket {
    fn from_category(cat: FamiliarityCategory) -> Self {
        match cat {
            FamiliarityCategory::FamiliarTrack => Self::FamiliarTrack,
            FamiliarityCategory::NewTrackFamiliarArtist => Self::NewTrackFamiliarArtist,
            FamiliarityCategory::RelatedArtist | FamiliarityCategory::NewArtist => {
                Self::RelatedOrNewArtist
            }
            FamiliarityCategory::AdjacentGenre => Self::AdjacentGenre,
            FamiliarityCategory::UnexploredTerritory => Self::Experimental,
        }
    }
}

pub struct DiscoveryEngine {
    config: DiscoveryConfig,
    graph: DiscoveryArtistGraph,
    exploration: AdaptiveExplorationState,
    progressive: ProgressiveArtistDiscovery,
    recent_is_discovery: VecDeque<bool>,
}

impl DiscoveryEngine {
    pub fn new(config: DiscoveryConfig) -> Self {
        let graph = DiscoveryArtistGraph::new(config.artist_graph_cache_cap);
        let exploration = AdaptiveExplorationState::new(&config);
        Self {
            config,
            graph,
            exploration,
            progressive: ProgressiveArtistDiscovery::default(),
            recent_is_discovery: VecDeque::with_capacity(20),
        }
    }

    pub fn graph_mut(&mut self) -> &mut DiscoveryArtistGraph {
        &mut self.graph
    }

    pub fn exploration(&self) -> &AdaptiveExplorationState {
        &self.exploration
    }

    pub fn progressive(&self) -> &ProgressiveArtistDiscovery {
        &self.progressive
    }

    pub fn record_reaction(
        &mut self,
        artist_id: &str,
        is_discovery: bool,
        positive: bool,
        negative: bool,
        auto_played_only: bool,
        is_manual_discography_browse: bool,
    ) -> bool {
        let adopted = self.progressive.record_reaction(
            artist_id,
            positive,
            negative,
            auto_played_only,
            &self.config,
        );
        if is_discovery && !auto_played_only {
            self.exploration.record_discovery_reaction(
                positive,
                is_manual_discography_browse,
                &self.config,
            );
        }
        adopted
    }

    pub fn select(
        &mut self,
        fatigue_res: FatigueResult,
        snap: &UserTasteSnapshot,
        limit: usize,
    ) -> DiscoveryResult {
        let needs_replenishment = matches!(
            fatigue_res.diagnostics.replenish_status,
            Some(PoolReplenishStatus::NeedsReplenishment { .. })
        );
        let seed_artist_ids: Vec<String> = snap
            .artists
            .artists
            .values()
            .filter(|a| a.session_affinity > 0.0 || a.short_term_affinity > 0.0)
            .map(|a| a.artist_id.0.clone())
            .take(3)
            .collect();

        for item in &fatigue_res.items {
            self.graph
                .ingest_candidate_context(&item.item.candidate, &seed_artist_ids);
        }

        let strong_session = snap.timescales.session.interactions.len() >= 8;
        self.exploration.refresh_mode(strong_session, false);

        let (q_fam, q_new_tr_fam, q_rel_art, q_adj, q_exp) =
            self.exploration.effective_shares(&self.config);
        let acceptance = self.exploration.acceptance_rate();

        struct ScoredCand {
            item: FatigueAdjustedItem,
            cat: FamiliarityCategory,
            bucket: QuotaBucket,
            conf: f64,
            novelty: f64,
            combined: f64,
        }

        let mut pool: Vec<ScoredCand> = fatigue_res
            .items
            .into_iter()
            .filter_map(|item| {
                let cat = classify_familiarity(
                    &item.item.candidate.track,
                    snap,
                    &self.graph,
                    &self.progressive.adopted_artists,
                );
                let conf_res = evaluate_discovery_confidence(
                    &item,
                    cat,
                    &self.graph,
                    acceptance,
                    &self.config,
                );
                if !conf_res.passes_relevance_floor {
                    return None;
                }
                let prog_boost = item
                    .item
                    .candidate
                    .track
                    .primary_artist_id()
                    .map(|id| self.progressive.progressive_boost(&id.0))
                    .unwrap_or(0.0);
                let novelty = user_novelty_score(cat);
                let combined = (item.fatigue.adjusted_score + prog_boost).clamp(0.0, 1.2);
                Some(ScoredCand {
                    item,
                    cat,
                    bucket: QuotaBucket::from_category(cat),
                    conf: conf_res.confidence,
                    novelty,
                    combined,
                })
            })
            .collect();

        let target_for = |b: QuotaBucket| -> f64 {
            let share = match b {
                QuotaBucket::FamiliarTrack => q_fam,
                QuotaBucket::NewTrackFamiliarArtist => q_new_tr_fam,
                QuotaBucket::RelatedOrNewArtist => q_rel_art,
                QuotaBucket::AdjacentGenre => q_adj,
                QuotaBucket::Experimental => q_exp,
            };
            (limit as f64) * share
        };

        let mut counts: HashMap<QuotaBucket, usize> = HashMap::new();
        let mut new_artist_batch_counts: HashMap<String, usize> = HashMap::new();
        let mut selected = Vec::with_capacity(limit.min(pool.len()));
        let mut diag = DiscoveryDiagnostics::default();
        let recent_disc = self.recent_is_discovery.iter().filter(|&&d| d).count();
        let recent_len = self.recent_is_discovery.len();
        let mut new_artist_slots_used = 0usize;

        while selected.len() < limit && !pool.is_empty() {
            let has_familiar_left = pool.iter().any(|c| {
                matches!(
                    c.cat,
                    FamiliarityCategory::FamiliarTrack
                        | FamiliarityCategory::NewTrackFamiliarArtist
                )
            });
            let total_window = (recent_len + selected.len() + 1) as f64;
            let disc_so_far = (recent_disc + new_artist_slots_used + 1) as f64;
            let would_exceed_budget =
                (disc_so_far / total_window) > self.config.max_exploration_ratio;
            let best_idx = pool
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    let is_new_art = matches!(
                        c.cat,
                        FamiliarityCategory::RelatedArtist
                            | FamiliarityCategory::NewArtist
                            | FamiliarityCategory::AdjacentGenre
                            | FamiliarityCategory::UnexploredTerritory
                    );
                    if is_new_art && has_familiar_left && would_exceed_budget {
                        return false;
                    }
                    // Progressive Artist Discovery: do not dump multiple tracks of an
                    // unadopted new artist in a single batch.
                    if is_new_art {
                        if let Some(aid) = c.item.item.candidate.track.primary_artist_id() {
                            if !self.progressive.adopted_artists.contains(&aid.0)
                                && new_artist_batch_counts.get(&aid.0).copied().unwrap_or(0) >= 1
                            {
                                return false;
                            }
                        }
                    }
                    true
                })
                .max_by(|(_, a), (_, b)| {
                    let deficit_a = (target_for(a.bucket)
                        - *counts.get(&a.bucket).unwrap_or(&0) as f64)
                        .max(0.0);
                    let deficit_b = (target_for(b.bucket)
                        - *counts.get(&b.bucket).unwrap_or(&0) as f64)
                        .max(0.0);
                    let score_a = a.combined + 0.12 * deficit_a.min(2.0);
                    let score_b = b.combined + 0.12 * deficit_b.min(2.0);
                    score_a.total_cmp(&score_b)
                })
                .map(|(i, _)| i);

            let idx = match best_idx {
                Some(i) => i,
                None => 0,
            };
            let chosen = pool.remove(idx);
            *counts.entry(chosen.bucket).or_insert(0) += 1;

            let is_new_chosen = matches!(
                chosen.cat,
                FamiliarityCategory::RelatedArtist
                    | FamiliarityCategory::NewArtist
                    | FamiliarityCategory::AdjacentGenre
                    | FamiliarityCategory::UnexploredTerritory
            );
            if self.recent_is_discovery.len() >= 20 {
                self.recent_is_discovery.pop_front();
            }
            self.recent_is_discovery.push_back(is_new_chosen);
            if is_new_chosen {
                new_artist_slots_used += 1;
                if has_familiar_left && !would_exceed_budget {
                    diag.intentional_exploration_count += 1;
                } else if !has_familiar_left {
                    diag.forced_discovery_no_familiar_count += 1;
                } else {
                    diag.forced_discovery_fatigue_count += 1;
                }
                if let Some(aid) = chosen.item.item.candidate.track.primary_artist_id() {
                    *new_artist_batch_counts.entry(aid.0.clone()).or_insert(0) += 1;
                }
            }

            let reason = match chosen.cat {
                FamiliarityCategory::FamiliarTrack => {
                    diag.familiar_track_count += 1;
                    DiscoveryReason::FamiliarFavorite
                }
                FamiliarityCategory::NewTrackFamiliarArtist => {
                    diag.new_track_familiar_artist_count += 1;
                    DiscoveryReason::NewCutFromKnownArtist
                }
                FamiliarityCategory::RelatedArtist => {
                    diag.related_artist_count += 1;
                    DiscoveryReason::SimilarArtistDiscovery
                }
                FamiliarityCategory::NewArtist => {
                    diag.new_artist_count += 1;
                    DiscoveryReason::GenreSceneDiscovery
                }
                FamiliarityCategory::AdjacentGenre => {
                    diag.adjacent_genre_count += 1;
                    DiscoveryReason::AdjacentGenreBridge
                }
                FamiliarityCategory::UnexploredTerritory => {
                    diag.experimental_count += 1;
                    DiscoveryReason::ExperimentalExploration
                }
            };

            let explanation = format!(
                "{:?} ({:?}, conf={:.2}, novelty={:.2})",
                reason, self.exploration.mode, chosen.conf, chosen.novelty
            );

            selected.push(DiscoveryDecision {
                item: chosen.item,
                category: chosen.cat,
                reason,
                confidence: chosen.conf,
                exploration_mode: self.exploration.mode,
                novelty: chosen.novelty,
                explanation,
            });
        }

        diag.selected_count = selected.len();
        let new_disc = diag.related_artist_count
            + diag.new_artist_count
            + diag.adjacent_genre_count
            + diag.experimental_count;
        diag.exploration_budget_utilization = if selected.is_empty() {
            0.0
        } else {
            new_disc as f64 / selected.len() as f64
        };
        diag.needs_candidate_replenishment = needs_replenishment || selected.len() < limit;

        DiscoveryResult {
            decisions: selected,
            diagnostics: diag,
        }
    }
}

impl Default for DiscoveryEngine {
    fn default() -> Self {
        Self::new(DiscoveryConfig::default())
    }
}
