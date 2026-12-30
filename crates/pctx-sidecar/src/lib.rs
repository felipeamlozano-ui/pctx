pub mod classifier;
pub mod hybrid;
pub mod idle_guard;
pub mod models;
pub mod probe;
pub mod tiers;

use thiserror::Error;

/// Error type shared across `pctx-sidecar` components.
#[derive(Debug, Error)]
pub enum SidecarError {
    #[error("layer disabled: {0}")]
    LayerDisabled(String),
    #[error("model load failed: {0}")]
    LoadFailed(String),
    #[error("inference failed: {0}")]
    InferenceFailed(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("internal lock poisoned")]
    LockPoisoned,
}
