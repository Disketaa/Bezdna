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
mod tests {
    use super::*;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;

    fn sample_event(
        event_id: &str,
        playback_id: Option<&str>,
        kind: ListeningEventKind,
        ts: i64,
        interruption: InterruptionReason,
    ) -> RichListeningEvent {
        let track = offline_catalog_tracks().remove(0);
        RichListeningEvent {
            playback_id: playback_id.map(str::to_string),
            event_id: event_id.to_string(),
            kind,
            artists: track.artists.clone(),
            track,
            origin: PlaybackOrigin::ManualSearch,
            session_id: None,
            started_at: ts,
            ended_at: ts + 180,
            actual_listened_ms: 150_000,
            duration_ms: 151_000,
            completion_ratio: 0.99,
            interruption,
        }
    }

    #[test]
    fn deduplicates_duplicate_playback_end_and_ignores_network_errors() {
        let mut pipe = ListeningEventPipeline::default();
        let mut e1 = sample_event(
            "e1",
            Some("pb-1"),
            ListeningEventKind::PlaybackEnd,
            1_000,
            InterruptionReason::None,
        );
        let mut e1_dup = sample_event(
            "e2",
            Some("pb-1"),
            ListeningEventKind::PlaybackEnd,
            1_000,
            InterruptionReason::None,
        );
        let mut net_err = sample_event(
            "e3",
            Some("pb-2"),
            ListeningEventKind::Skip,
            1_200,
            InterruptionReason::NetworkError,
        );

        assert!(matches!(
            pipe.ingest(&mut e1),
            EventAcceptResult::Accepted {
                new_session_started: true,
                ..
            }
        ));
        assert_eq!(
            pipe.ingest(&mut e1_dup),
            EventAcceptResult::DuplicateIgnored
        );
        assert_eq!(
            pipe.ingest(&mut net_err),
            EventAcceptResult::IgnoredNonNegativeInterruption
        );
    }

    #[test]
    fn allows_different_event_kinds_for_same_playback_id() {
        let mut pipe = ListeningEventPipeline::default();
        let mut start = sample_event(
            "e-start",
            Some("pb-42"),
            ListeningEventKind::PlaybackStart,
            1_000,
            InterruptionReason::None,
        );
        let mut like = sample_event(
            "e-like",
            Some("pb-42"),
            ListeningEventKind::Like,
            1_050,
            InterruptionReason::None,
        );
        let mut end = sample_event(
            "e-end",
            Some("pb-42"),
            ListeningEventKind::PlaybackEnd,
            1_000,
            InterruptionReason::None,
        );
        let mut end_dup = sample_event(
            "e-end-2",
            Some("pb-42"),
            ListeningEventKind::PlaybackEnd,
            1_000,
            InterruptionReason::None,
        );

        assert!(matches!(
            pipe.ingest(&mut start),
            EventAcceptResult::Accepted { .. }
        ));
        assert!(matches!(
            pipe.ingest(&mut like),
            EventAcceptResult::Accepted { .. }
        ));
        assert!(matches!(
            pipe.ingest(&mut end),
            EventAcceptResult::Accepted { .. }
        ));
        assert_eq!(
            pipe.ingest(&mut end_dup),
            EventAcceptResult::DuplicateIgnored
        );
    }

    #[test]
    fn repeated_like_actions_use_event_identity_not_playback_slot() {
        let mut pipe = ListeningEventPipeline::default();
        for (id, kind) in [
            ("like-1", ListeningEventKind::Like),
            ("unlike", ListeningEventKind::Unlike),
            ("like-2", ListeningEventKind::Like),
        ] {
            let mut event = sample_event(id, Some("pb-1"), kind, 1000, InterruptionReason::None);
            assert!(matches!(
                pipe.ingest(&mut event),
                EventAcceptResult::Accepted { .. }
            ));
            assert_eq!(pipe.ingest(&mut event), EventAcceptResult::DuplicateIgnored);
        }
    }

    #[test]
    fn handles_late_out_of_order_events_on_rapid_switching() {
        let mut pipe = ListeningEventPipeline::default();
        let mut pb2_start = sample_event(
            "e-pb2-start",
            Some("pb-2"),
            ListeningEventKind::PlaybackStart,
            2_000,
            InterruptionReason::None,
        );
        let mut pb1_late_end = sample_event(
            "e-pb1-late",
            Some("pb-1"),
            ListeningEventKind::Skip,
            1_000,
            InterruptionReason::None,
        );
        let mut pb2_end = sample_event(
            "e-pb2-end",
            Some("pb-2"),
            ListeningEventKind::PlaybackEnd,
            2_010,
            InterruptionReason::None,
        );

        assert!(matches!(
            pipe.ingest(&mut pb2_start),
            EventAcceptResult::Accepted { .. }
        ));
        assert!(matches!(
            pipe.ingest(&mut pb1_late_end),
            EventAcceptResult::Accepted { .. }
        ));
        assert!(matches!(
            pipe.ingest(&mut pb2_end),
            EventAcceptResult::Accepted { .. }
        ));
        // Both belong to the same active session without backward clock regression
        assert_eq!(pb2_start.session_id, pb2_end.session_id);
    }

    #[test]
    fn starts_new_session_after_30_minutes_inactivity() {
        let mut pipe = ListeningEventPipeline::default();
        let mut e1 = sample_event(
            "e1",
            Some("pb-1"),
            ListeningEventKind::PlaybackEnd,
            1_000,
            InterruptionReason::None,
        );
        let mut e2 = sample_event(
            "e2",
            Some("pb-2"),
            ListeningEventKind::PlaybackEnd,
            // More than 30 minutes after ended_at (1180).
            1_000 + 2_500,
            InterruptionReason::None,
        );

        let r1 = pipe.ingest(&mut e1);
        let r2 = pipe.ingest(&mut e2);
        assert!(matches!(
            r1,
            EventAcceptResult::Accepted {
                new_session_started: true,
                ..
            }
        ));
        assert!(matches!(
            r2,
            EventAcceptResult::Accepted {
                new_session_started: true,
                ..
            }
        ));
        assert_ne!(e1.session_id, e2.session_id);
    }
}
