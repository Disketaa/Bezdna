/*! Deterministic explainability builder strictly backed by observed features. */

use crate::recommendations::ranking::features::CandidateFeatures;

pub fn build_reasons(
    features: &CandidateFeatures,
    session_score: f64,
    short_term_score: f64,
    long_term_score: f64,
    genre_score: f64,
    genre_available: bool,
    extra_reasons: Vec<String>,
) -> Vec<String> {
    let mut reasons = Vec::new();
    if session_score >= 0.62 {
        reasons.push("High alignment with current session direction".to_string());
    }
    if short_term_score >= 0.62 {
        reasons.push("Matches recent 7-day listening interest".to_string());
    }
    if long_term_score >= 0.62 {
        if features.similar_artist_proof_affinity > 0.0 && !features.is_known_artist {
            reasons.push("Positive interactions with similar artists".to_string());
        } else {
            reasons.push("Strong long-term artist/track affinity".to_string());
        }
    }
    if genre_available && genre_score >= 0.70 {
        reasons.push("Musical genre match".to_string());
    }
    for r in extra_reasons {
        if !reasons.contains(&r) {
            reasons.push(r);
        }
    }
    if features
        .missing_features
        .iter()
        .any(|m| m == "track_history")
        && reasons.is_empty()
    {
        reasons.push("Insufficient track-specific history; ranked via context signals".to_string());
    }
    reasons
}
