/*! Feedback Engine: converts user actions into weighted taste signals. */

use serde::{Deserialize, Serialize};

use crate::recommendations::config::FeedbackWeightsV2Config;
use crate::recommendations::listening::{ListeningEventKind, RichListeningEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackSignalKind {
    Like,
    Unlike,
    AddToPlaylist,
    ManualReplay,
    ManualSelect,
    Listen90,
    Listen50To90,
    Listen15To50,
    SkipUnder15Pct,
    SkipUnder5s,
    ExplicitDislike,
    ArtistPageVisit,
    RecommendationSelect,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackSignal {
    pub kind: FeedbackSignalKind,
    pub raw_weight: f64,
    pub effective_weight: f64,
    pub is_explicit_dislike: bool,
    pub is_positive: bool,
    pub timestamp: i64,
}

#[derive(Debug, Clone)]
pub struct FeedbackEngineV2 {
    weights: FeedbackWeightsV2Config,
}

impl FeedbackEngineV2 {
    pub fn new(weights: FeedbackWeightsV2Config) -> Self {
        Self { weights }
    }

    pub fn weights(&self) -> &FeedbackWeightsV2Config {
        &self.weights
    }

    /** Evaluates a `RichListeningEvent` into a single mutually exclusive
    `FeedbackSignal` with repeat dampening for repeated plays. */
    pub fn evaluate(
        &self,
        event: &RichListeningEvent,
        track_repeat_count: u32,
    ) -> Option<FeedbackSignal> {
        if event.interruption.is_non_negative_interruption()
            && matches!(
                event.kind,
                ListeningEventKind::PlaybackEnd | ListeningEventKind::Skip
            )
        {
            return None;
        }

        let ts = event.ended_at.max(event.started_at);
        let (kind, raw_weight, is_explicit_dislike) = match event.kind {
            ListeningEventKind::Like => (FeedbackSignalKind::Like, self.weights.like, false),
            ListeningEventKind::Unlike => (FeedbackSignalKind::Unlike, 0.0, false),
            ListeningEventKind::Dislike => (
                FeedbackSignalKind::ExplicitDislike,
                self.weights.explicit_dislike,
                true,
            ),
            ListeningEventKind::AddToPlaylist => (
                FeedbackSignalKind::AddToPlaylist,
                self.weights.add_to_playlist,
                false,
            ),
            ListeningEventKind::Replay => (
                FeedbackSignalKind::ManualReplay,
                self.weights.manual_replay,
                false,
            ),
            ListeningEventKind::ManualSelect => (
                FeedbackSignalKind::ManualSelect,
                self.weights.manual_select,
                false,
            ),
            ListeningEventKind::RecommendationSelect => (
                FeedbackSignalKind::RecommendationSelect,
                self.weights.recommendation_select,
                false,
            ),
            ListeningEventKind::ArtistPageVisit => (
                FeedbackSignalKind::ArtistPageVisit,
                self.weights.artist_page_visit,
                false,
            ),
            ListeningEventKind::PlaybackStart => return None,
            ListeningEventKind::PlaybackEnd | ListeningEventKind::Skip => {
                let ratio = event.computed_completion_ratio();
                if event.actual_listened_ms < 5_000
                    && matches!(event.kind, ListeningEventKind::Skip)
                {
                    (
                        FeedbackSignalKind::SkipUnder5s,
                        self.weights.skip_under_5s,
                        false,
                    )
                } else if ratio < 0.15 {
                    if event.actual_listened_ms < 5_000 {
                        (
                            FeedbackSignalKind::SkipUnder5s,
                            self.weights.skip_under_5s,
                            false,
                        )
                    } else {
                        (
                            FeedbackSignalKind::SkipUnder15Pct,
                            self.weights.skip_under_15_pct,
                            false,
                        )
                    }
                } else if ratio < 0.50 {
                    (
                        FeedbackSignalKind::Listen15To50,
                        self.weights.listen_15_50,
                        false,
                    )
                } else if ratio <= 0.90 {
                    (
                        FeedbackSignalKind::Listen50To90,
                        self.weights.listen_50_90,
                        false,
                    )
                } else {
                    (FeedbackSignalKind::Listen90, self.weights.listen_90, false)
                }
            }
        };

        let dampened = if raw_weight > 0.0
            && track_repeat_count > 1
            && matches!(
                kind,
                FeedbackSignalKind::Listen90
                    | FeedbackSignalKind::Listen50To90
                    | FeedbackSignalKind::ManualReplay
                    | FeedbackSignalKind::ManualSelect
            ) {
            raw_weight
                / (1.0 + self.weights.repeat_dampening.max(0.0) * (track_repeat_count - 1) as f64)
        } else {
            raw_weight
        };

        Some(FeedbackSignal {
            kind,
            raw_weight,
            effective_weight: dampened,
            is_explicit_dislike,
            is_positive: dampened > 0.0,
            timestamp: ts,
        })
    }
}

impl Default for FeedbackEngineV2 {
    fn default() -> Self {
        Self::new(FeedbackWeightsV2Config::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
    use crate::recommendations::listening::{InterruptionReason, PlaybackOrigin};

    fn make_playback(
        actual_ms: u64,
        duration_ms: u64,
        kind: ListeningEventKind,
    ) -> RichListeningEvent {
        let track = offline_catalog_tracks().remove(0);
        RichListeningEvent {
            playback_id: Some("pb".into()),
            event_id: "evt".into(),
            kind,
            artists: track.artists.clone(),
            track,
            origin: PlaybackOrigin::ManualSearch,
            session_id: Some("s1".into()),
            started_at: 1000,
            ended_at: 1000 + (actual_ms / 1000) as i64,
            actual_listened_ms: actual_ms,
            duration_ms,
            completion_ratio: actual_ms as f64 / duration_ms.max(1) as f64,
            interruption: InterruptionReason::None,
        }
    }

    #[test]
    fn classifies_mutually_exclusive_listen_tiers_and_dampens_repeats() {
        let engine = FeedbackEngineV2::default();
        let s5 = engine
            .evaluate(&make_playback(3_000, 200_000, ListeningEventKind::Skip), 1)
            .unwrap();
        assert_eq!(s5.kind, FeedbackSignalKind::SkipUnder5s);
        assert!((s5.effective_weight - (-2.0)).abs() < 1e-9);

        let s15 = engine
            .evaluate(&make_playback(15_000, 200_000, ListeningEventKind::Skip), 1)
            .unwrap();
        assert_eq!(s15.kind, FeedbackSignalKind::SkipUnder15Pct);
        assert!((s15.effective_weight - (-1.5)).abs() < 1e-9);

        let s30 = engine
            .evaluate(
                &make_playback(60_000, 200_000, ListeningEventKind::PlaybackEnd),
                1,
            )
            .unwrap();
        assert_eq!(s30.kind, FeedbackSignalKind::Listen15To50);
        assert!((s30.effective_weight - 0.0).abs() < 1e-9);

        let s90_first = engine
            .evaluate(
                &make_playback(190_000, 200_000, ListeningEventKind::PlaybackEnd),
                1,
            )
            .unwrap();
        let s90_repeat = engine
            .evaluate(
                &make_playback(190_000, 200_000, ListeningEventKind::PlaybackEnd),
                4,
            )
            .unwrap();
        assert!(s90_repeat.effective_weight < s90_first.effective_weight);
    }
}
