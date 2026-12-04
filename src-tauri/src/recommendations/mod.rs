pub mod cache;
pub mod candidates;
pub mod catalog;
pub mod config;
pub mod discovery;
pub mod dive;
pub mod diversity;
pub mod engine;
pub mod enrich;
pub mod error;
pub mod evaluation;
pub mod exploration;
pub mod fatigue;
pub mod feedback;
pub mod history;
pub mod intelligence;
pub mod language;
// Experimental only until an evaluation with independent labels meets acceptance.
#[cfg(test)]
mod language_prior;
pub mod listenbrainz;
pub mod listening;
pub mod matching;
pub mod models;
pub mod profile;
pub mod providers;
pub mod ranking;
pub mod storage;
pub mod trace;
pub mod types;

pub use engine::{FoundationEngine, RecommendationEngine, RecommendationSettingsSnapshot};
pub use enrich::{GenreEnricher, ResolvedGenre};
pub use types::{
    DiscoveryTier, FeedbackType, PopularityTier, RadioMode, RadioQueueSnapshot, RadioTrackItem,
    RecommendationProvider,
};
