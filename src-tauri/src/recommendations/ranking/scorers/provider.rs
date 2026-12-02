use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::models::CandidateSourceKind;
use crate::recommendations::ranking::features::CandidateFeatures;
use crate::recommendations::ranking::normalization::normalize_source_rank;
use crate::recommendations::ranking::scorers::{CandidateScorer, ScorerOutput};
use crate::recommendations::ranking::scoring::RankingContext;

pub struct ProviderScorer;

impl CandidateScorer for ProviderScorer {
    fn name(&self) -> &'static str {
        "provider"
    }

    fn score(
        &self,
        f: &CandidateFeatures,
        ctx: &RankingContext,
        _snap: &UserTasteSnapshot,
    ) -> ScorerOutput {
        let source_key = format!("{:?}", f.source_kind);
        let list_size = ctx
            .source_list_sizes
            .get(&source_key)
            .copied()
            .unwrap_or(20);
        let rank_norm = normalize_source_rank(f.source_rank, list_size);

        // PersonalWave is capped so it never dictates final personalized ranking.
        let capped = match f.source_kind {
            CandidateSourceKind::PersonalWave => rank_norm.min(0.65),
            _ => rank_norm,
        };

        ScorerOutput {
            score: capped,
            confidence: 0.6,
            available: true,
            reasons: Vec::new(),
            genre_match: None,
        }
    }
}
