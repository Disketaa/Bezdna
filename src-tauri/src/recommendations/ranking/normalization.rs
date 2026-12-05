/*! Signal normalization and confidence-pulling helpers for Ranking. */

/** Maps a signed raw affinity into `[0.0, 1.0]` with `0.0 -> 0.5` (neutral). */
pub fn normalize_signed_affinity(raw: f64, scale: f64) -> f64 {
    if !raw.is_finite() || scale <= 0.0 {
        return 0.5;
    }
    0.5 * (1.0 + (raw / scale).tanh())
}

/** Pulls an estimate toward neutral `0.5` when confidence is low (`0.0..=1.0`). */
pub fn apply_confidence(score: f64, confidence: f64) -> f64 {
    let c = confidence.clamp(0.0, 1.0);
    0.5 + c * (score.clamp(0.0, 1.0) - 0.5)
}

/** Normalizes 0-based `source_rank` within a list of size `list_size` into `[0.3, 1.0]`. */
pub fn normalize_source_rank(rank: usize, list_size: usize) -> f64 {
    if list_size <= 1 {
        return 0.7;
    }
    let pos = (rank.min(list_size - 1)) as f64 / (list_size - 1) as f64;
    1.0 - 0.7 * pos
}
