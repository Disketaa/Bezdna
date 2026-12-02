use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::ranking::features::CandidateFeatures;
use crate::recommendations::ranking::normalization::{apply_confidence, normalize_signed_affinity};
use crate::recommendations::ranking::scorers::{CandidateScorer, ScorerOutput};
use crate::recommendations::ranking::scoring::RankingContext;

pub struct SessionScorer;

impl CandidateScorer for SessionScorer {
    fn name(&self) -> &'static str {
        "session"
    }

    fn score(
        &self,
        f: &CandidateFeatures,
        _ctx: &RankingContext,
        snap: &UserTasteSnapshot,
    ) -> ScorerOutput {
        let sess_count = snap.timescales.session.interactions.len();
        if sess_count == 0 {
            return ScorerOutput::default();
        }
        let has_artist = f.session_artist_raw.abs() > 1e-6;
        let has_track = f.session_track_raw.abs() > 1e-6;
        if !has_artist && !has_track {
            return ScorerOutput {
                score: 0.5,
                confidence: (sess_count as f64 / 10.0).clamp(0.1, 0.5),
                available: false,
                reasons: Vec::new(),
                genre_match: None,
            };
        }

        let raw = f.session_artist_raw * 0.70 + f.session_track_raw * 0.30;
        let norm = normalize_signed_affinity(raw, 8.0);
        let conf = (sess_count as f64 / 8.0).clamp(0.25, 1.0);
        ScorerOutput {
            score: apply_confidence(norm, conf),
            confidence: conf,
            available: true,
            reasons: Vec::new(),
            genre_match: None,
        }
    }
}
