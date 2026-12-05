/*! Infinite Dive orchestration subsystem. */

pub(crate) mod artist_diversity;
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
pub use config::{
    DiscoveryPreset, DiveConfig, GenreAffinityPreset, LanguageAffinityPreset, PopularityPreset,
};
pub use controller::{DiveController, EnrichmentApplyResult, EnrichmentContext};
pub use diagnostics::DiveDiagnostics;
pub use state::{
    DiveSeedContext, DiveSeedTrack, DiveState, RepeatMode, SessionAnchor, TrackLifecycleStage,
};
