//! Infinite Wave orchestration subsystem.

pub mod buffer;
pub mod config;
pub mod controller;
pub mod diagnostics;
pub mod feedback;
pub mod lifecycle;
pub mod persistence;
pub mod refill;
pub mod state;

pub use buffer::{QueueEntry, QueueItemOrigin, UnifiedQueue};
pub use config::WaveConfig;
pub use controller::{EnrichmentApplyResult, EnrichmentContext, WaveController};
pub use diagnostics::WaveDiagnostics;
pub use state::{
    RepeatMode, SessionAnchor, TrackLifecycleStage, WaveSeedContext, WaveSeedTrack, WaveState,
};
