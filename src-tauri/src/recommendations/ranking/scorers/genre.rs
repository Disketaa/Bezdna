use crate::recommendations::intelligence::genre::classify_genre;
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::ranking::features::CandidateFeatures;
use crate::recommendations::ranking::normalization::normalize_signed_affinity;
use crate::recommendations::ranking::scorers::{CandidateScorer, ScorerOutput};
use crate::recommendations::ranking::scoring::RankingContext;

pub struct GenreScorer;

fn is_adjacent_genre(a: &str, b: &str) -> bool {
    let pair = (a.to_lowercase(), b.to_lowercase());
    matches!(
        (pair.0.as_str(), pair.1.as_str()),
        ("breakcore", "idm")
            | ("idm", "breakcore")
            | ("breakcore", "drum and bass")
            | ("drum and bass", "breakcore")
            | ("drum and bass", "jungle")
            | ("jungle", "drum and bass")
            | ("ambient", "dark ambient")
            | ("dark ambient", "ambient")
            | ("ambient", "drone")
            | ("drone", "ambient")
            | ("ambient", "idm")
            | ("idm", "ambient")
            | ("trip hop", "downtempo")
            | ("downtempo", "trip hop")
    )
}

impl CandidateScorer for GenreScorer {
    fn name(&self) -> &'static str {
        "genre"
    }

    fn score(
        &self,
        f: &CandidateFeatures,
        ctx: &RankingContext,
        snap: &UserTasteSnapshot,
    ) -> ScorerOutput {
        if f.direct_genres.is_empty() {
            return ScorerOutput::default();
        }

        // Use precomputed targets when available to avoid repeating genre
        // normalization across every candidate in the pool.
        let mut owned_direct: Vec<(String, f64)>;
        let target_direct: &[(String, f64)] = if !ctx.precomputed_target_genres.is_empty() {
            &ctx.precomputed_target_genres
        } else {
            owned_direct = ctx
                .seed_genres
                .iter()
                .filter_map(|g| classify_genre(g).map(|c| (c.name, 1.0)))
                .collect();
            if owned_direct.is_empty() {
                for (g, v) in &snap.timescales.session.genres {
                    if *v > 0.0 {
                        owned_direct.push((g.clone(), normalize_signed_affinity(*v, 6.0)));
                    }
                }
            }
            if owned_direct.is_empty() {
                for (g, s) in &snap.timescales.long_term.genres {
                    if s.value > 0.0 {
                        owned_direct.push((g.clone(), normalize_signed_affinity(s.value, 10.0)));
                    }
                }
            }
            &owned_direct
        };

        if target_direct.is_empty() {
            return ScorerOutput::default();
        }

        let owned_broad: Vec<String>;
        let target_broad: &[String] = if !ctx.precomputed_target_broad.is_empty() {
            &ctx.precomputed_target_broad
        } else {
            owned_broad = target_direct
                .iter()
                .filter_map(|(g, _)| classify_genre(g).and_then(|c| c.parent_broad))
                .collect();
            &owned_broad
        };

        let mut best: f64 = 0.15; // mismatch baseline when known genres don't overlap
        let mut exact_hit = false;

        for cand_g in &f.direct_genres {
            for (tgt_g, w) in target_direct {
                if cand_g.eq_ignore_ascii_case(tgt_g) {
                    let s = (0.75 + 0.25 * w).clamp(0.0, 1.0);
                    if s > best {
                        best = s;
                        exact_hit = true;
                    }
                } else if is_adjacent_genre(cand_g, tgt_g) {
                    best = best.max(0.55);
                }
            }
        }

        if !exact_hit {
            for cand_b in &f.broad_genres {
                if target_broad
                    .iter()
                    .any(|tb| tb.eq_ignore_ascii_case(cand_b))
                    || target_direct
                        .iter()
                        .any(|(tg, _)| tg.eq_ignore_ascii_case(cand_b))
                {
                    best = best.max(0.65);
                }
            }
        }

        let mut reasons = Vec::new();
        if exact_hit {
            reasons.push("Exact genre/microgenre match".to_string());
        } else if best >= 0.65 {
            reasons.push("Broad genre family match".to_string());
        }

        ScorerOutput {
            score: best,
            confidence: 0.85,
            available: true,
            reasons,
        }
    }
}
