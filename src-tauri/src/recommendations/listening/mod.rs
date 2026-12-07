//! Listening Event Pipeline ().
//!
//! Captures playback lifecycle, explicit actions, and navigation signals,
//! deduplicates repeated reports for the same playback, manages 30-minute
//! session boundaries, and ensures pauses, seeks, network errors, and app
//! closes are never treated as negative feedback.

use std::collections::{HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::recommendations::models::{ArtistIdentity, TrackIdentity};

pub const DEFAULT_SESSION_GAP_SECS: i64 = 30 * 60;
const DEDUP_CACHE_CAP: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackOrigin {
    ManualSearch,
    Recommendation,
    Playlist,
    ArtistPage,
    Favorites,
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListeningEventKind {
    PlaybackStart,
    PlaybackEnd,
    Skip,
    Replay,
    Like,
    Unlike,
    Dislike,
    AddToPlaylist,
    ManualSelect,
    RecommendationSelect,
    ArtistPageVisit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InterruptionReason {
    #[default]
    None,
    Pause,
    Seek,
    NetworkError,
    AppClose,
}

impl InterruptionReason {
    /** Pauses, seeks, network errors, and app closes must never produce
    negative taste signals. */
    pub fn is_non_negative_interruption(self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RichListeningEvent {
    /** Unique identifier of a single playback instance to prevent double-counting. */
    pub playback_id: Option<String>,
    pub event_id: String,
    pub kind: ListeningEventKind,
    pub track: TrackIdentity,
    #[serde(default)]
    pub artists: Vec<ArtistIdentity>,
    pub origin: PlaybackOrigin,
    pub session_id: Option<String>,
    pub started_at: i64,
    pub ended_at: i64,
    pub actual_listened_ms: u64,
    pub duration_ms: u64,
    pub completion_ratio: f64,
    pub interruption: InterruptionReason,
}

impl RichListeningEvent {
    pub fn effective_artists(&self) -> &[ArtistIdentity] {
        if self.artists.is_empty() {
            &self.track.artists
        } else {
            &self.artists
        }
    }

    pub fn computed_completion_ratio(&self) -> f64 {
        if self.duration_ms == 0 {
            self.completion_ratio.clamp(0.0, 1.0)
        } else {
            (self.actual_listened_ms as f64 / self.duration_ms as f64).clamp(0.0, 1.0)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventAcceptResult {
    Accepted {
        session_id: String,
        new_session_started: bool,
    },
    DuplicateIgnored,
    IgnoredNonNegativeInterruption,
}

/** Stateful pipeline that deduplicates playback events, assigns session IDs
using a 30-minute inactivity gap, and filters non-negative interruptions. */
pub struct ListeningEventPipeline {
    session_gap_secs: i64,
    current_session_id: Option<String>,
    last_playback_ts: Option<i64>,
    session_seq: u64,
    seen_playbacks: HashSet<String>,
    seen_order: VecDeque<String>,
}

impl ListeningEventPipeline {
    pub fn new(session_gap_secs: i64) -> Self {
        Self {
            session_gap_secs: session_gap_secs.max(60),
            current_session_id: None,
            last_playback_ts: None,
            session_seq: 0,
            seen_playbacks: HashSet::new(),
            seen_order: VecDeque::new(),
        }
    }

    pub fn current_session_id(&self) -> Option<&str> {
        self.current_session_id.as_deref()
    }

    /** Validates, deduplicates, and assigns a session ID to an incoming event. */
    pub fn ingest(&mut self, event: &mut RichListeningEvent) -> EventAcceptResult {
        if event.interruption.is_non_negative_interruption()
            && matches!(
                event.kind,
                ListeningEventKind::PlaybackEnd | ListeningEventKind::Skip
            )
        {
            return EventAcceptResult::IgnoredNonNegativeInterruption;
        }

        /* Deduplicate repeated reports of the same event kind within a playback
        (while allowing distinct event kinds like PlaybackStart, Like, and
        PlaybackEnd on the same playback_id). PlaybackEnd and Skip share a
        completion slot so one playback cannot record both. */
        let is_playback_event = matches!(
            event.kind,
            ListeningEventKind::PlaybackStart
                | ListeningEventKind::PlaybackEnd
                | ListeningEventKind::Skip
                | ListeningEventKind::Replay
        );
        let dedup_key = if let Some(pid) = event.playback_id.as_ref().filter(|_| is_playback_event)
        {
            let slot = match event.kind {
                ListeningEventKind::PlaybackEnd | ListeningEventKind::Skip => "Completion",
                ListeningEventKind::PlaybackStart => "PlaybackStart",
                ListeningEventKind::Replay => "Replay",
                ListeningEventKind::Like => "Like",
                ListeningEventKind::Unlike => "Unlike",
                ListeningEventKind::Dislike => "Dislike",
                ListeningEventKind::AddToPlaylist => "AddToPlaylist",
                ListeningEventKind::ManualSelect => "ManualSelect",
                ListeningEventKind::RecommendationSelect => "RecommendationSelect",
                ListeningEventKind::ArtistPageVisit => "ArtistPageVisit",
            };
            format!("pb:{pid}:{slot}")
        } else if matches!(
            event.kind,
            ListeningEventKind::PlaybackEnd | ListeningEventKind::Skip
        ) {
            format!("sig:Completion:{}:{}", event.track.id.0, event.started_at)
        } else {
            format!("evt:{}", event.event_id)
        };

        if self.seen_playbacks.contains(&dedup_key) {
            return EventAcceptResult::DuplicateIgnored;
        }
        self.record_dedup_key(dedup_key);

        let ts = event.ended_at.max(event.started_at);
        let new_session_started = match self.last_playback_ts {
            Some(prev) if ts - prev > self.session_gap_secs => true,
            None => true,
            _ => false,
        };

        if new_session_started {
            self.session_seq += 1;
            self.current_session_id = Some(
                event
                    .session_id
                    .clone()
                    .unwrap_or_else(|| format!("sess-{}-{}", ts, self.session_seq)),
            );
        }
        self.last_playback_ts = Some(self.last_playback_ts.map_or(ts, |prev| prev.max(ts)));

        let session_id = self
            .current_session_id
            .clone()
            .unwrap_or_else(|| format!("sess-{ts}-1"));
        if event.session_id.is_none() {
            event.session_id = Some(session_id.clone());
        }

        EventAcceptResult::Accepted {
            session_id,
            new_session_started,
        }
    }

    fn record_dedup_key(&mut self, key: String) {
        if self.seen_order.len() >= DEDUP_CACHE_CAP {
            if let Some(old) = self.seen_order.pop_front() {
                self.seen_playbacks.remove(&old);
            }
        }
        self.seen_playbacks.insert(key.clone());
        self.seen_order.push_back(key);
    }
}

impl Default for ListeningEventPipeline {
    fn default() -> Self {
        Self::new(DEFAULT_SESSION_GAP_SECS)
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
