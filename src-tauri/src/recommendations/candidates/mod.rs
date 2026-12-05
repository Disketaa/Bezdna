/*! Candidate generation modules, including the legacy radio pipeline. */

pub mod budget;
pub mod cache;
pub mod deduplication;
pub mod diagnostics;
pub mod engine;
pub mod expansion;
pub mod legacy;
pub mod pool;
pub mod scheduler;
pub mod strategies;

pub use engine::CandidateEngine;
pub use legacy::{candidate_context, CandidateGenerator};
pub use pool::{CandidatePool, PooledCandidate};
pub use scheduler::SchedulerConfig;
