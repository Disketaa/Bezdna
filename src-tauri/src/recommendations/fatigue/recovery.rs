/*! Exponential fatigue recovery over elapsed time (hours, days, weeks, months). */

/** Applies exponential decay `load * 0.5^(elapsed / half_life)` so fatigue
smoothly recovers over time without accumulating infinite historical penalties. */
pub fn recover_load(load: f64, last_ts: i64, now: i64, half_life_secs: f64) -> f64 {
    if load <= 0.0 || last_ts <= 0 {
        return 0.0;
    }
    let elapsed = (now - last_ts).max(0) as f64;
    if elapsed == 0.0 || half_life_secs <= 0.0 {
        return load;
    }
    let recovered = load * 0.5_f64.powf(elapsed / half_life_secs);
    if recovered < 1e-4 {
        0.0
    } else {
        recovered
    }
}

/** Maps an unbounded recovered load into `[0.0, 1.0]` saturation via `1 - exp(-load / scale)`. */
pub fn saturate_load(load: f64, scale: f64) -> f64 {
    if load <= 0.0 || scale <= 0.0 {
        0.0
    } else {
        (1.0 - (-load / scale).exp()).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fatigue_recovers_over_hours_days_weeks_and_month() {
        let hl = 6.0 * 3600.0; // 6h
        let initial = 4.0;
        let after_6h = recover_load(initial, 1000, 1000 + 6 * 3600, hl);
        let after_24h = recover_load(initial, 1000, 1000 + 24 * 3600, hl);
        let after_7d = recover_load(initial, 1000, 1000 + 7 * 86_400, hl);
        let after_30d = recover_load(initial, 1000, 1000 + 30 * 86_400, hl);

        assert!((after_6h - 2.0).abs() < 1e-6);
        assert!(after_24h < 0.3);
        assert_eq!(after_7d, 0.0);
        assert_eq!(after_30d, 0.0);
    }
}
