//! Artist Intelligence: per-artist behavioral metrics, multi-artist weight
//! splitting, single-skip protection, and dynamic artist onboarding.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::recommendations::intelligence::feedback::{FeedbackSignal, FeedbackSignalKind};
use crate::recommendations::intelligence::timescale::MultiTimescaleProfile;
use crate::recommendations::listening::{ListeningEventKind, RichListeningEvent};
use crate::recommendations::models::{ArtistIdentity, BezdnaArtistId, BezdnaTrackId, ExternalRef};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtistIntelligence {
    pub artist_id: BezdnaArtistId,
    pub display_name: String,
    pub external_refs: Vec<ExternalRef>,
    pub play_count: u64,
    pub unique_tracks: HashSet<BezdnaTrackId>,
    pub total_listened_ms: u64,
    pub completion_sum: f64,
    pub skip_count: u64,
    pub like_count: u64,
    pub manual_select_count: u64,
    pub last_interacted_at: Option<i64>,
    pub long_term_affinity: f64,
    pub short_term_affinity: f64,
    pub session_affinity: f64,
    pub confidence_score: f64,
    pub interaction_count: u64,
}

impl ArtistIntelligence {
    pub fn new(identity: &ArtistIdentity) -> Self {
        Self {
            artist_id: identity.id.clone(),
            display_name: identity.name.clone(),
            external_refs: identity.external_refs.clone(),
            play_count: 0,
            unique_tracks: HashSet::new(),
            total_listened_ms: 0,
            completion_sum: 0.0,
            skip_count: 0,
            like_count: 0,
            manual_select_count: 0,
            last_interacted_at: None,
            long_term_affinity: 0.0,
            short_term_affinity: 0.0,
            session_affinity: 0.0,
            confidence_score: 0.0,
            interaction_count: 0,
        }
    }

    pub fn unique_tracks_count(&self) -> usize {
        self.unique_tracks.len()
    }

    pub fn completion_rate(&self) -> f64 {
        if self.play_count == 0 {
            0.0
        } else {
            (self.completion_sum / self.play_count as f64).clamp(0.0, 1.0)
        }
    }

    pub fn skip_rate(&self) -> f64 {
        if self.play_count == 0 {
            0.0
        } else {
            (self.skip_count as f64 / self.play_count as f64).clamp(0.0, 1.0)
        }
    }

    /// Single-skip protection: a single skip of one track never marks the
    /// artist as disliked.
    pub fn is_disliked(&self) -> bool {
        self.play_count >= 3 && self.skip_rate() > 0.75 && self.long_term_affinity < -2.0
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ArtistIntelligenceStore {
    pub artists: HashMap<String, ArtistIntelligence>,
}

impl ArtistIntelligenceStore {
    /// Splits event weight evenly across all credited artists on the track
    /// so multi-artist collaborations never double-count total weight.
    pub fn artist_shares(artists: &[ArtistIdentity]) -> Vec<(String, f64)> {
        if artists.is_empty() {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let unique: Vec<_> = artists.iter().filter(|a| seen.insert(&a.id.0)).collect();
        let share = 1.0 / unique.len() as f64;
        unique
            .into_iter()
            .map(|a| (a.id.0.clone(), share))
            .collect()
    }

    pub fn record_event(
        &mut self,
        event: &RichListeningEvent,
        signal: Option<&FeedbackSignal>,
        timescales: &MultiTimescaleProfile,
        confidence_k: f64,
        now: i64,
    ) {
        let artists = event.effective_artists();
        if artists.is_empty() {
            return;
        }
        let ts = event.ended_at.max(event.started_at);

        let mut seen = HashSet::new();
        for artist in artists {
            if !seen.insert(&artist.id.0) {
                continue;
            }
            let entry = self
                .artists
                .entry(artist.id.0.clone())
                .or_insert_with(|| ArtistIntelligence::new(artist));

            for ext in &artist.external_refs {
                if !entry
                    .external_refs
                    .iter()
                    .any(|e| e.provider == ext.provider && e.external_id == ext.external_id)
                {
                    entry.external_refs.push(ext.clone());
                }
            }

            match event.kind {
                ListeningEventKind::PlaybackEnd | ListeningEventKind::Skip => {
                    entry.play_count += 1;
                    entry.unique_tracks.insert(event.track.id.clone());
                    entry.total_listened_ms += event.actual_listened_ms;
                    entry.completion_sum += event.computed_completion_ratio();
                    if matches!(
                        signal.map(|s| s.kind),
                        Some(FeedbackSignalKind::SkipUnder5s | FeedbackSignalKind::SkipUnder15Pct)
                    ) {
                        entry.skip_count += 1;
                    }
                }
                ListeningEventKind::Like => entry.like_count += 1,
                ListeningEventKind::Unlike => entry.like_count = entry.like_count.saturating_sub(1),
                ListeningEventKind::ManualSelect => entry.manual_select_count += 1,
                _ => {}
            }

            entry.interaction_count += 1;
            entry.last_interacted_at = Some(ts.max(entry.last_interacted_at.unwrap_or(0)));
            let (lt, st, sess) = timescales.artist_affinities_at(&artist.id.0, now);
            entry.long_term_affinity = lt;
            entry.short_term_affinity = st;
            entry.session_affinity = sess;
            entry.confidence_score = entry.interaction_count as f64
                / (entry.interaction_count as f64 + confidence_k.max(1.0));
        }
    }

    pub fn refresh_affinities(&mut self, timescales: &MultiTimescaleProfile, now: i64) {
        for (id, entry) in &mut self.artists {
            let (lt, st, sess) = timescales.artist_affinities_at(id, now);
            entry.long_term_affinity = lt;
            entry.short_term_affinity = st;
            entry.session_affinity = sess;
        }
    }
}
