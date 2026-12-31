pub mod classifier;
pub mod hybrid;
pub mod idle_guard;
pub mod model2vec;
pub mod models;
pub mod probe;
pub mod runtime;
pub mod tiers;

use std::sync::OnceLock;
use thiserror::Error;

/// Process-wide lazily loaded sidecar runtime shared across CLI, MCP, and daemon.
pub fn global_runtime() -> &'static runtime::SidecarRuntime {
    static INSTANCE: OnceLock<runtime::SidecarRuntime> = OnceLock::new();
    INSTANCE.get_or_init(runtime::SidecarRuntime::new)
}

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
