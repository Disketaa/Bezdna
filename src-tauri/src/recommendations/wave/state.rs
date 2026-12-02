//! Wave state machine & playback compatibility modes.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum WaveState {
    Disabled,
    Initializing,
    Active,
    Refilling,
    Degraded,
    Exhausted,
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    #[default]
    Off,
    RepeatTrack,
    RepeatQueue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackLifecycleStage {
    Candidate,
    Buffered,
    Shown,
    PlaybackStarted,
    Listened,
    Skipped,
}
