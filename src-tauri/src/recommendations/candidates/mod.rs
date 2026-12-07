/*! Candidate generation modules. */

pub mod budget;
pub mod cache;
pub mod deduplication;
pub mod diagnostics;
pub mod engine;
pub mod expansion;
pub mod pool;
pub mod scheduler;
pub mod strategies;

pub use engine::CandidateEngine;
pub use pool::{CandidatePool, PooledCandidate};
pub use scheduler::SchedulerConfig;
