use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::ranking::features::CandidateFeatures;
use crate::recommendations::ranking::normalization::{apply_confidence, normalize_signed_affinity};
use crate::recommendations::ranking::scorers::{CandidateScorer, ScorerOutput};
use crate::recommendations::ranking::scoring::RankingContext;

pub struct LongTermScorer;

impl CandidateScorer for LongTermScorer {
    fn name(&self) -> &'static str {
        "long_term"
    }

    fn score(
        &self,
        f: &CandidateFeatures,
        _ctx: &RankingContext,
        _snap: &UserTasteSnapshot,
    ) -> ScorerOutput {
        let has_known = f.long_term_artist_raw.abs() > 1e-6 || f.long_term_track_raw.abs() > 1e-6;
        if has_known {
            let raw = f.long_term_artist_raw * 0.70 + f.long_term_track_raw * 0.30;
            let norm = normalize_signed_affinity(raw, 12.0);
            let conf = f.artist_confidence.max(0.30);
            return ScorerOutput {
                score: apply_confidence(norm, conf),
                confidence: conf,
                available: true,
                reasons: Vec::new(),
                genre_match: None,
            };
        }

        /* Unknown artist with confirmed similar-artist proof gets a mild positive prior
        without penalizing genuinely new artists without proof. */
        if f.similar_artist_proof_affinity > 0.0 {
            let norm = normalize_signed_affinity(f.similar_artist_proof_affinity * 0.5, 12.0);
            return ScorerOutput {
                score: apply_confidence(norm, 0.55),
                confidence: 0.55,
                available: true,
                reasons: vec!["Positive interactions with similar artists".to_string()],
                genre_match: None,
            };
        }

        ScorerOutput::default()
    }
}
