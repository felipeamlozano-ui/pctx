pub mod config;
pub mod scorer;
pub mod simhash;
pub mod solver;

pub use config::ScorerConfig;
pub use scorer::{
    ContextBlock, ContextScorer, DominantFactor, HealthBreakdown, TurnTelemetry,
};
pub use simhash::{hamming_distance, simhash64};
pub use solver::{OptimalHorizonSolver, ResetReason, ResetRecommendation, SolverOutput};
