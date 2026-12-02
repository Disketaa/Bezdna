//! Multi-Timescale User Profile: Long-term (90d / 30d half-life),
//! Short-term (7d / 2d half-life), and Session (last 10-20 interactions).
//!
//! Each profile is maintained and exposed independently without collapsing
//! them into a single opaque score.

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::recommendations::config::ProfileTimescaleConfig;
use crate::recommendations::intelligence::feedback::FeedbackSignalKind;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DecayedScore {
    pub value: f64,
    pub interactions: u64,
    pub last_updated_at: i64,
}

impl DecayedScore {
    pub fn apply(&mut self, delta: f64, now: i64, half_life_secs: f64, window_secs: Option<i64>) {
        if let Some(max_age) = window_secs {
            if self.last_updated_at > 0 && now.saturating_sub(self.last_updated_at) > max_age {
                self.value = 0.0;
            }
        }
        self.decay_to(now, half_life_secs);
        self.value += delta;
        self.interactions += 1;
        self.last_updated_at = now.max(self.last_updated_at);
    }

    pub fn decay_to(&mut self, now: i64, half_life_secs: f64) {
        if self.last_updated_at > 0 && now > self.last_updated_at && half_life_secs > 0.0 {
            let age_secs = (now - self.last_updated_at) as f64;
            let factor = 0.5_f64.powf(age_secs / half_life_secs);
            self.value *= factor;
            self.last_updated_at = now;
        }
    }

    pub fn value_at(&self, now: i64, half_life_secs: f64, window_secs: Option<i64>) -> f64 {
        if self.last_updated_at <= 0 {
            return 0.0;
        }
        let age = now.saturating_sub(self.last_updated_at);
        if let Some(max_age) = window_secs {
            if age > max_age {
                return 0.0;
            }
        }
        if age <= 0 || half_life_secs <= 0.0 {
            return self.value;
        }
        self.value * 0.5_f64.powf(age as f64 / half_life_secs)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TimescaleSlice {
    pub artists: HashMap<String, DecayedScore>,
    pub genres: HashMap<String, DecayedScore>,
    pub tracks: HashMap<String, DecayedScore>,
}

impl TimescaleSlice {
    pub fn recalculate_decay(&mut self, now: i64, half_life_secs: f64, window_secs: i64) {
        for map in [&mut self.artists, &mut self.genres, &mut self.tracks] {
            map.retain(|_, score| {
                if score.last_updated_at > 0
                    && now.saturating_sub(score.last_updated_at) > window_secs
                {
                    return false;
                }
                score.decay_to(now, half_life_secs);
                true
            });
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInteraction {
    pub session_id: String,
    pub track_key: String,
    pub artist_shares: Vec<(String, f64)>,
    pub genres: Vec<String>,
    pub signal_kind: FeedbackSignalKind,
    pub weight: f64,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionSlice {
    pub session_id: Option<String>,
    pub interactions: VecDeque<SessionInteraction>,
    pub artists: HashMap<String, f64>,
    pub genres: HashMap<String, f64>,
    pub tracks: HashMap<String, f64>,
}

impl SessionSlice {
    pub fn record(&mut self, mut item: SessionInteraction, max_interactions: usize) {
        if self.session_id.as_deref() != Some(item.session_id.as_str()) {
            self.session_id = Some(item.session_id.clone());
            self.interactions.clear();
        }
        // Session profile has heightened sensitivity to manual selection and skips.
        let sensitivity = match item.signal_kind {
            FeedbackSignalKind::ManualSelect
            | FeedbackSignalKind::SkipUnder5s
            | FeedbackSignalKind::SkipUnder15Pct => 1.35,
            _ => 1.0,
        };
        item.weight *= sensitivity;

        let cap = max_interactions.clamp(10, 20);
        if self.interactions.len() >= cap {
            self.interactions.pop_front();
        }
        self.interactions.push_back(item);
        self.recompute_maps();
    }

    pub fn recompute_maps(&mut self) {
        self.artists.clear();
        self.genres.clear();
        self.tracks.clear();

        let len = self.interactions.len();
        for (idx, item) in self.interactions.iter().enumerate() {
            // More recent interactions in the session carry higher weight.
            let recency = 0.5 + 0.5 * ((idx + 1) as f64 / len.max(1) as f64);
            let w = item.weight * recency;
            *self.tracks.entry(item.track_key.clone()).or_insert(0.0) += w;
            for (artist_id, share) in &item.artist_shares {
                *self.artists.entry(artist_id.clone()).or_insert(0.0) += w * share;
            }
            let genre_share = 1.0 / item.genres.len().max(1) as f64;
            for genre in &item.genres {
                *self.genres.entry(genre.clone()).or_insert(0.0) += w * genre_share;
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultiTimescaleProfile {
    pub long_term: TimescaleSlice,
    pub short_term: TimescaleSlice,
    pub session: SessionSlice,
    pub config: ProfileTimescaleConfig,
}

impl MultiTimescaleProfile {
    pub fn new(config: ProfileTimescaleConfig) -> Self {
        Self {
            long_term: TimescaleSlice::default(),
            short_term: TimescaleSlice::default(),
            session: SessionSlice::default(),
            config,
        }
    }

    pub fn long_term_half_life_secs(&self) -> f64 {
        self.config.long_term_half_life_days * 86_400.0
    }

    pub fn long_term_window_secs(&self) -> i64 {
        self.config.long_term_window_days * 86_400
    }

    pub fn short_term_half_life_secs(&self) -> f64 {
        self.config.short_term_half_life_days * 86_400.0
    }

    pub fn short_term_window_secs(&self) -> i64 {
        self.config.short_term_window_days * 86_400
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_interaction(
        &mut self,
        session_id: &str,
        track_key: &str,
        artist_shares: &[(String, f64)],
        genres: &[String],
        signal_kind: FeedbackSignalKind,
        weight: f64,
        timestamp: i64,
    ) {
        let lt_hl = self.long_term_half_life_secs();
        let lt_win = Some(self.long_term_window_secs());
        let st_hl = self.short_term_half_life_secs();
        let st_win = Some(self.short_term_window_secs());

        self.long_term
            .tracks
            .entry(track_key.to_string())
            .or_default()
            .apply(weight, timestamp, lt_hl, lt_win);
        self.short_term
            .tracks
            .entry(track_key.to_string())
            .or_default()
            .apply(weight, timestamp, st_hl, st_win);

        for (artist_id, share) in artist_shares {
            let delta = weight * share;
            self.long_term
                .artists
                .entry(artist_id.clone())
                .or_default()
                .apply(delta, timestamp, lt_hl, lt_win);
            self.short_term
                .artists
                .entry(artist_id.clone())
                .or_default()
                .apply(delta, timestamp, st_hl, st_win);
        }

        if !genres.is_empty() {
            let g_share = 1.0 / genres.len() as f64;
            for g in genres {
                let delta = weight * g_share;
                self.long_term
                    .genres
                    .entry(g.clone())
                    .or_default()
                    .apply(delta, timestamp, lt_hl, lt_win);
                self.short_term
                    .genres
                    .entry(g.clone())
                    .or_default()
                    .apply(delta, timestamp, st_hl, st_win);
            }
        }

        self.session.record(
            SessionInteraction {
                session_id: session_id.to_string(),
                track_key: track_key.to_string(),
                artist_shares: artist_shares.to_vec(),
                genres: genres.to_vec(),
                signal_kind,
                weight,
                timestamp,
            },
            self.config.session_max_interactions,
        );
    }

    /// Applies genre evidence discovered asynchronously (for example by
    /// metadata enrichment) without creating a listening event. Only the
    /// genre timescales are touched: track and artist affinity stay driven by
    /// real playback, so enrichment cannot double-count a listen.
    pub fn apply_genre_evidence(&mut self, genres: &[String], weight: f64, now: i64) {
        if genres.is_empty() || weight <= 0.0 {
            return;
        }
        let lt_hl = self.long_term_half_life_secs();
        let lt_win = Some(self.long_term_window_secs());
        let st_hl = self.short_term_half_life_secs();
        let st_win = Some(self.short_term_window_secs());
        let share = weight / genres.len() as f64;
        for genre in genres {
            self.long_term
                .genres
                .entry(genre.clone())
                .or_default()
                .apply(share, now, lt_hl, lt_win);
            self.short_term
                .genres
                .entry(genre.clone())
                .or_default()
                .apply(share, now, st_hl, st_win);
        }
    }

    pub fn recalculate_decay(&mut self, now: i64) {
        self.long_term.recalculate_decay(
            now,
            self.long_term_half_life_secs(),
            self.long_term_window_secs(),
        );
        self.short_term.recalculate_decay(
            now,
            self.short_term_half_life_secs(),
            self.short_term_window_secs(),
        );
    }

    pub fn artist_affinities_at(&self, artist_id: &str, now: i64) -> (f64, f64, f64) {
        let lt = self
            .long_term
            .artists
            .get(artist_id)
            .map(|s| {
                s.value_at(
                    now,
                    self.long_term_half_life_secs(),
                    Some(self.long_term_window_secs()),
                )
            })
            .unwrap_or(0.0);
        let st = self
            .short_term
            .artists
            .get(artist_id)
            .map(|s| {
                s.value_at(
                    now,
                    self.short_term_half_life_secs(),
                    Some(self.short_term_window_secs()),
                )
            })
            .unwrap_or(0.0);
        let sess = self.session.artists.get(artist_id).copied().unwrap_or(0.0);
        (lt, st, sess)
    }
}
