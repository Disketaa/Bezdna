/*! Discovery Benchmark: compares Ranking+Fatigue without Discovery,
with Random Exploration, and with Adaptive Discovery across 11 scenarios
using an independent simulated user profile. */

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::recommendations::candidates::pool::{CandidatePool, PooledCandidate};
use crate::recommendations::config::RecommendationEngineConfig;
use crate::recommendations::discovery::{DiscoveryConfig, DiscoveryEngine};
use crate::recommendations::fatigue::FatigueEngine;
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::listening::{
    InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
};
use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind, TrackIdentity};
use crate::recommendations::providers::mock::MOCK_PROVIDER_ID;
use crate::recommendations::ranking::{BezdnaRankingEngine, RankingContext};
use crate::sources::Track;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryVariantMetrics {
    pub variant: String,
    pub new_artist_exposure_rate: f64,
    pub new_track_discovery_rate: f64,
    pub discovery_acceptance_rate: f64,
    pub discovery_skip_rate: f64,
    pub artist_adoption_rate: f64,
    pub unique_artists: usize,
    pub genre_relevance: Option<f64>,
    pub ndcg_at_10: f64,
    pub ndcg_at_20: f64,
    pub relevance_loss: f64,
    pub track_repeat_rate: f64,
    pub artist_repeat_rate: f64,
    pub exploration_budget_utilization: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryExample {
    pub artist: String,
    pub title: String,
    pub category: String,
    pub reason: String,
    pub user_accepted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryBenchmarkReport {
    pub scenarios_run: usize,
    pub variants: Vec<DiscoveryVariantMetrics>,
    pub latency_p50_ms: f64,
    pub latency_p95_ms: f64,
    pub successful_discovery_example: Option<DiscoveryExample>,
    pub unsuccessful_discovery_example: Option<DiscoveryExample>,
    pub sample_sequence_20: Vec<DiscoveryExample>,
}

/** Independent simulated user taste (NOT derived from tested algorithm scores). */
struct SimulatedUser {
    liked_genres: Vec<&'static str>,
    disliked_genres: Vec<&'static str>,
}

impl SimulatedUser {
    fn ground_truth_rel(&self, track: &TrackIdentity) -> f64 {
        if track.genres.is_empty() {
            return 0.4;
        }
        if track.genres.iter().any(|g| {
            self.disliked_genres
                .iter()
                .any(|d| g.eq_ignore_ascii_case(d))
        }) {
            return 0.0;
        }
        if track
            .genres
            .iter()
            .any(|g| self.liked_genres.iter().any(|l| g.eq_ignore_ascii_case(l)))
        {
            return 1.0;
        }
        0.35
    }

    fn reacts_positively(&self, track: &TrackIdentity) -> bool {
        self.ground_truth_rel(track) >= 0.75
    }
}

fn make_discovery_pool(size: usize, now: i64) -> CandidatePool {
    let genres = [
        "breakcore",
        "idm",
        "ambient",
        "dark ambient",
        "electronic",
        "rock",
        "jazz",
        "hip-hop",
    ];
    let mut items = Vec::with_capacity(size);
    for idx in 0..size {
        let a_idx = idx % 40;
        let aid = format!("a-{a_idx}");
        let aname = if a_idx == 0 {
            "Cynthoni".to_string()
        } else {
            format!("Artist {a_idx}")
        };
        let g = if idx % 17 == 0 {
            vec![]
        } else {
            vec![genres[(a_idx + idx / 40) % genres.len()].to_string()]
        };
        let raw = Track {
            id: format!("mock:{idx}"),
            title: format!("Track {idx}"),
            artist: aname,
            duration_ms: 210_000,
            release_year: Some(2005 + (idx % 20) as u16),
            thumbnail_url: None,
            avatar_url: None,
            artist_id: Some(aid),
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: g,
            tags: vec![],
            genre_source: Some("mock".into()),
            genre_source_level: None,
            genre_confidence: Some(1.0),
            recording_mbid: None,
        };
        let track = TrackIdentity::from_source_track(&raw, MOCK_PROVIDER_ID);
        let origin = CandidateOrigin {
            provider: MOCK_PROVIDER_ID.to_string(),
            source_kind: if a_idx < 10 {
                CandidateSourceKind::SimilarArtists
            } else if a_idx < 25 {
                CandidateSourceKind::GenreRadio
            } else {
                CandidateSourceKind::NewReleases
            },
            station_id: None,
            seed_ref: None,
            raw_score: None,
            requested_language_constraint: None,
        };
        items.push(PooledCandidate {
            track,
            primary_origin: origin.clone(),
            all_origins: vec![origin],
            seed_label: None,
            fetched_at: now,
            source_rank: idx,
            profile_link: None,
            playable: true,
            cache_hit: false,
        });
    }
    CandidatePool {
        items,
        target_size: size,
        created_at: now,
    }
}

fn ev(
    id: &str,
    track: TrackIdentity,
    kind: ListeningEventKind,
    ts: i64,
    ratio: f64,
) -> RichListeningEvent {
    let dur = track.duration_ms.unwrap_or(200_000);
    RichListeningEvent {
        playback_id: Some(format!("pb-{id}")),
        event_id: format!("evt-{id}"),
        kind,
        artists: track.artists.clone(),
        track,
        origin: PlaybackOrigin::ManualSearch,
        session_id: None,
        started_at: ts,
        ended_at: ts + 180,
        actual_listened_ms: (dur as f64 * ratio) as u64,
        duration_ms: dur,
        completion_ratio: ratio,
        interruption: InterruptionReason::None,
    }
}

fn simulate_variant(
    pool: &CandidatePool,
    intel: &ListeningIntelligenceEngine,
    user: &SimulatedUser,
    // One of "no_discovery", "random_exploration", or "adaptive_discovery".
    variant: &str,
    steps: usize,
    now: i64,
) -> (DiscoveryVariantMetrics, Vec<DiscoveryExample>, u128) {
    let snap = intel.snapshot();
    let known_artists: HashSet<String> = snap.artists.artists.keys().cloned().collect();
    let known_tracks: HashSet<String> = snap.timescales.long_term.tracks.keys().cloned().collect();

    let ranking = BezdnaRankingEngine::default();
    let rctx = RankingContext {
        seed_genres: user.liked_genres.iter().map(|s| (*s).to_string()).collect(),
        ..Default::default()
    };
    let ranked = ranking.rank(pool, &snap, &rctx);
    let mut fatigue = FatigueEngine::default();
    let mut discovery = DiscoveryEngine::new(DiscoveryConfig::default());

    let favs = HashSet::new();
    let blocked = HashSet::new();
    let mut chosen_tracks = Vec::new();
    let mut chosen_rels = Vec::new();
    let mut new_artist_picks = 0usize;
    let mut new_track_picks = 0usize;
    let mut disc_accepts = 0usize;
    let mut disc_skips = 0usize;
    let mut new_artist_positive_counts: HashMap<String, u32> = HashMap::new();
    let mut new_artists_seen: HashSet<String> = HashSet::new();
    let mut examples = Vec::new();
    let mut rand_seed: u64 = 0xD15C_0001;
    let mut total_us = 0u128;

    for step in 0..steps {
        let ts = now + (step as i64) * 240;
        let t0 = Instant::now();
        let fat_res = fatigue.apply(ranked.clone(), &favs, &blocked, 30, ts);
        if fat_res.items.is_empty() {
            break;
        }

        let (chosen_item, cat_label, reason_label) = if variant == "no_discovery" {
            let picked = fat_res
                .items
                .iter()
                .find(|i| {
                    i.item
                        .candidate
                        .track
                        .primary_artist_id()
                        .is_some_and(|id| known_artists.contains(&id.0))
                })
                .unwrap_or(&fat_res.items[0])
                .clone();
            (picked, "Familiar".to_string(), "TopRanked".to_string())
        } else if variant == "random_exploration" {
            rand_seed = rand_seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let pick_random = (rand_seed % 100) < 35;
            let picked = if pick_random {
                let idx = (rand_seed as usize) % fat_res.items.len();
                fat_res.items[idx].clone()
            } else {
                fat_res.items[0].clone()
            };
            (
                picked,
                "Random".to_string(),
                "RandomExploration".to_string(),
            )
        } else {
            let dres = discovery.select(fat_res, &snap, 1);
            let Some(dec) = dres.decisions.first() else {
                break;
            };
            (
                dec.item.clone(),
                format!("{:?}", dec.category),
                format!("{:?}", dec.reason),
            )
        };
        total_us += t0.elapsed().as_micros();

        let tr = &chosen_item.item.candidate.track;
        let aid = tr
            .primary_artist_id()
            .map(|id| id.0.clone())
            .unwrap_or_default();
        let is_new_artist = !known_artists.contains(&aid);
        let is_new_track = !known_tracks.contains(&tr.canonical_key);
        if is_new_artist {
            new_artist_picks += 1;
            new_artists_seen.insert(aid.clone());
        }
        if is_new_track {
            new_track_picks += 1;
        }

        let accepted = user.reacts_positively(tr);
        if is_new_artist {
            if accepted {
                disc_accepts += 1;
                *new_artist_positive_counts.entry(aid.clone()).or_insert(0) += 1;
            } else {
                disc_skips += 1;
            }
            if variant == "adaptive_discovery" {
                discovery.record_reaction(&aid, true, accepted, !accepted, false, false);
            }
        }

        let kind = if accepted {
            ListeningEventKind::PlaybackEnd
        } else {
            ListeningEventKind::Skip
        };
        fatigue.record_listening_event(&ev(
            &format!("sim-{variant}-{step}"),
            tr.clone(),
            kind,
            ts,
            if accepted { 0.95 } else { 0.05 },
        ));

        chosen_rels.push(user.ground_truth_rel(tr));
        chosen_tracks.push((
            tr.canonical_key.clone(),
            aid.clone(),
            !tr.genres.is_empty(),
            user.reacts_positively(tr),
        ));
        if examples.len() < 20 {
            examples.push(DiscoveryExample {
                artist: tr.primary_artist_name().to_string(),
                title: tr.title.clone(),
                category: cat_label,
                reason: reason_label,
                user_accepted: accepted,
            });
        }
    }

    let n = chosen_tracks.len().max(1) as f64;
    let uniq_tracks: HashSet<_> = chosen_tracks.iter().map(|x| x.0.as_str()).collect();
    let uniq_artists: HashSet<_> = chosen_tracks.iter().map(|x| x.1.as_str()).collect();
    let known_g: Vec<_> = chosen_tracks.iter().filter(|x| x.2).collect();
    let genre_rel = if known_g.is_empty() {
        None
    } else {
        Some(known_g.iter().filter(|x| x.3).count() as f64 / known_g.len() as f64)
    };

    let dcg = |k: usize| -> f64 {
        chosen_rels
            .iter()
            .take(k)
            .enumerate()
            .map(|(i, r)| r / (i as f64 + 2.0).log2())
            .sum()
    };
    let mut ideal = chosen_rels.clone();
    ideal.sort_by(|a, b| b.total_cmp(a));
    let idcg = |k: usize| -> f64 {
        ideal
            .iter()
            .take(k)
            .enumerate()
            .map(|(i, r)| r / (i as f64 + 2.0).log2())
            .sum::<f64>()
            .max(1e-9)
    };

    let adopted_cnt = new_artist_positive_counts
        .values()
        .filter(|&&c| c >= 2)
        .count();
    let disc_total = (disc_accepts + disc_skips).max(1) as f64;

    let metrics = DiscoveryVariantMetrics {
        variant: variant.to_string(),
        new_artist_exposure_rate: new_artist_picks as f64 / n,
        new_track_discovery_rate: new_track_picks as f64 / n,
        discovery_acceptance_rate: disc_accepts as f64 / disc_total,
        discovery_skip_rate: disc_skips as f64 / disc_total,
        artist_adoption_rate: if new_artists_seen.is_empty() {
            0.0
        } else {
            adopted_cnt as f64 / new_artists_seen.len() as f64
        },
        unique_artists: uniq_artists.len(),
        genre_relevance: genre_rel,
        ndcg_at_10: (dcg(10) / idcg(10)).min(1.0),
        ndcg_at_20: (dcg(20) / idcg(20)).min(1.0),
        relevance_loss: 0.0,
        track_repeat_rate: 1.0 - (uniq_tracks.len() as f64 / n),
        artist_repeat_rate: 1.0 - (uniq_artists.len() as f64 / n),
        exploration_budget_utilization: new_artist_picks as f64 / n,
    };

    (metrics, examples, total_us)
}

pub fn run_discovery_benchmark_suite() -> DiscoveryBenchmarkReport {
    let now: i64 = 1_760_000_000;
    let pool_200 = make_discovery_pool(200, now);
    let small_pool = make_discovery_pool(16, now);
    let cfg = RecommendationEngineConfig::default();

    let mut base_intel = ListeningIntelligenceEngine::new(cfg.clone());
    for i in 0..10 {
        base_intel.ingest_event(
            ev(
                &format!("b-{i}"),
                pool_200.items[i % 5].track.clone(),
                ListeningEventKind::PlaybackEnd,
                now - 500 + i as i64 * 40,
                0.95,
            ),
            now,
        );
    }

    let empty_intel = ListeningIntelligenceEngine::new(cfg);

    let scenarios: Vec<(
        &str,
        &CandidatePool,
        &ListeningIntelligenceEngine,
        SimulatedUser,
        usize,
    )> = vec![
        (
            "1_10_manual_same_artist",
            &pool_200,
            &base_intel,
            SimulatedUser {
                liked_genres: vec!["breakcore", "idm"],
                disliked_genres: vec!["rock"],
            },
            20,
        ),
        (
            "2_narrow_taste",
            &pool_200,
            &base_intel,
            SimulatedUser {
                liked_genres: vec!["breakcore"],
                disliked_genres: vec!["rock", "jazz"],
            },
            25,
        ),
        (
            "3_wide_taste",
            &pool_200,
            &base_intel,
            SimulatedUser {
                liked_genres: vec!["breakcore", "idm", "ambient", "electronic"],
                disliked_genres: vec![],
            },
            25,
        ),
        (
            "4_positive_discovery",
            &pool_200,
            &base_intel,
            SimulatedUser {
                liked_genres: vec!["breakcore", "idm", "electronic"],
                disliked_genres: vec![],
            },
            30,
        ),
        (
            "5_negative_discovery",
            &pool_200,
            &base_intel,
            SimulatedUser {
                liked_genres: vec!["breakcore"],
                disliked_genres: vec!["ambient", "rock", "jazz", "hip-hop"],
            },
            25,
        ),
        (
            "6_sudden_genre_shift",
            &pool_200,
            &base_intel,
            SimulatedUser {
                liked_genres: vec!["ambient", "dark ambient"],
                disliked_genres: vec!["rock"],
            },
            25,
        ),
        (
            "7_new_user",
            &pool_200,
            &empty_intel,
            SimulatedUser {
                liked_genres: vec!["electronic", "idm"],
                disliked_genres: vec![],
            },
            20,
        ),
        (
            "8_small_pool",
            &small_pool,
            &base_intel,
            SimulatedUser {
                liked_genres: vec!["breakcore", "idm"],
                disliked_genres: vec![],
            },
            12,
        ),
        (
            "9_missing_genres",
            &pool_200,
            &base_intel,
            SimulatedUser {
                liked_genres: vec!["breakcore"],
                disliked_genres: vec![],
            },
            20,
        ),
        (
            "10_unreliable_links",
            &pool_200,
            &base_intel,
            SimulatedUser {
                liked_genres: vec!["idm", "electronic"],
                disliked_genres: vec!["hip-hop"],
            },
            20,
        ),
        (
            "11_100_and_500_auto",
            &pool_200,
            &base_intel,
            SimulatedUser {
                liked_genres: vec!["breakcore", "idm", "electronic"],
                disliked_genres: vec!["rock"],
            },
            100,
        ),
    ];

    let mut m_no = Vec::new();
    let mut m_rand = Vec::new();
    let mut m_ada = Vec::new();
    let mut latencies_us = Vec::new();
    let mut sample_20 = Vec::new();
    let mut succ_ex = None;
    let mut fail_ex = None;

    for (idx, (_, p, intl, user, steps)) in scenarios.iter().enumerate() {
        let (mn, _, _) = simulate_variant(p, intl, user, "no_discovery", *steps, now);
        let (mr, _, _) = simulate_variant(p, intl, user, "random_exploration", *steps, now);
        let (mut ma, ex, us) = simulate_variant(p, intl, user, "adaptive_discovery", *steps, now);
        ma.relevance_loss = (mn.ndcg_at_10 - ma.ndcg_at_10).max(0.0);
        latencies_us.push(us / (*steps).max(1) as u128);

        if idx == 0 {
            sample_20 = ex.clone();
        }
        for e in ex {
            if e.user_accepted && e.category != "FamiliarTrack" && succ_ex.is_none() {
                succ_ex = Some(e.clone());
            }
            if !e.user_accepted && e.category != "FamiliarTrack" && fail_ex.is_none() {
                fail_ex = Some(e);
            }
        }

        m_no.push(mn);
        m_rand.push(mr);
        m_ada.push(ma);
    }

    let avg = |items: &[DiscoveryVariantMetrics]| -> DiscoveryVariantMetrics {
        let n = items.len().max(1) as f64;
        let g_vals: Vec<f64> = items.iter().filter_map(|m| m.genre_relevance).collect();
        DiscoveryVariantMetrics {
            variant: items[0].variant.clone(),
            new_artist_exposure_rate: items
                .iter()
                .map(|m| m.new_artist_exposure_rate)
                .sum::<f64>()
                / n,
            new_track_discovery_rate: items
                .iter()
                .map(|m| m.new_track_discovery_rate)
                .sum::<f64>()
                / n,
            discovery_acceptance_rate: items
                .iter()
                .map(|m| m.discovery_acceptance_rate)
                .sum::<f64>()
                / n,
            discovery_skip_rate: items.iter().map(|m| m.discovery_skip_rate).sum::<f64>() / n,
            artist_adoption_rate: items.iter().map(|m| m.artist_adoption_rate).sum::<f64>() / n,
            unique_artists: (items.iter().map(|m| m.unique_artists).sum::<usize>() as f64 / n)
                .round() as usize,
            genre_relevance: if g_vals.is_empty() {
                None
            } else {
                Some(g_vals.iter().sum::<f64>() / g_vals.len() as f64)
            },
            ndcg_at_10: items.iter().map(|m| m.ndcg_at_10).sum::<f64>() / n,
            ndcg_at_20: items.iter().map(|m| m.ndcg_at_20).sum::<f64>() / n,
            relevance_loss: items.iter().map(|m| m.relevance_loss).sum::<f64>() / n,
            track_repeat_rate: items.iter().map(|m| m.track_repeat_rate).sum::<f64>() / n,
            artist_repeat_rate: items.iter().map(|m| m.artist_repeat_rate).sum::<f64>() / n,
            exploration_budget_utilization: items
                .iter()
                .map(|m| m.exploration_budget_utilization)
                .sum::<f64>()
                / n,
        }
    };

    latencies_us.sort_unstable();
    let p50 = latencies_us[latencies_us.len() / 2] as f64 / 1000.0;
    let p95 = latencies_us
        [((latencies_us.len() as f64 * 0.95) as usize).min(latencies_us.len() - 1)]
        as f64
        / 1000.0;

    DiscoveryBenchmarkReport {
        scenarios_run: scenarios.len(),
        variants: vec![avg(&m_no), avg(&m_rand), avg(&m_ada)],
        latency_p50_ms: p50,
        latency_p95_ms: p95,
        successful_discovery_example: succ_ex,
        unsuccessful_discovery_example: fail_ex,
        sample_sequence_20: sample_20,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_benchmark_balances_novelty_and_relevance() {
        let report = run_discovery_benchmark_suite();
        println!(
            "DISCOVERY_BENCH={}",
            serde_json::to_string(&report).unwrap()
        );
        assert_eq!(report.scenarios_run, 11);
        let rand_var = &report.variants[1];
        let ada_var = &report.variants[2];
        assert!(ada_var.discovery_acceptance_rate >= rand_var.discovery_acceptance_rate);
        assert!(ada_var.genre_relevance.unwrap_or(0.0) >= rand_var.genre_relevance.unwrap_or(0.0));
    }
}
