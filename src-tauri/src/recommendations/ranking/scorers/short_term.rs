use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::ranking::features::CandidateFeatures;
use crate::recommendations::ranking::normalization::{apply_confidence, normalize_signed_affinity};
use crate::recommendations::ranking::scorers::{CandidateScorer, ScorerOutput};
use crate::recommendations::ranking::scoring::RankingContext;

pub struct ShortTermScorer;

impl CandidateScorer for ShortTermScorer {
    fn name(&self) -> &'static str {
        "short_term"
    }

    fn score(
        &self,
        f: &CandidateFeatures,
        _ctx: &RankingContext,
        _snap: &UserTasteSnapshot,
    ) -> ScorerOutput {
        let has_signal =
            f.short_term_artist_raw.abs() > 1e-6 || f.short_term_track_raw.abs() > 1e-6;
        if !has_signal {
            return ScorerOutput::default();
        }
        let raw = f.short_term_artist_raw * 0.70 + f.short_term_track_raw * 0.30;
        let norm = normalize_signed_affinity(raw, 10.0);
        let conf = f.artist_confidence.max(0.35);
        ScorerOutput {
            score: apply_confidence(norm, conf),
            confidence: conf,
            available: true,
            reasons: Vec::new(),
            genre_match: None,
        }
    }
}
