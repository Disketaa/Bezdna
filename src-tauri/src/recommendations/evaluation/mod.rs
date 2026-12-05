/*! Offline Benchmark Framework for the Bezdna Recommendation Engine. */

pub mod candidate_bench;
pub mod discovery_bench;
pub mod dive_bench;
pub mod fatigue_bench;
pub mod fixtures;
pub mod listening_bench;
pub mod metrics;
pub mod ranking_bench;
pub mod runner;
pub mod scenarios;
pub mod simulation;

pub use metrics::BenchmarkMetrics;
pub use runner::{BenchmarkRunner, BenchmarkSuiteReport, ScenarioReport};
pub use scenarios::{build_scenario, SimulationScenario, SimulationScenarioKind};
