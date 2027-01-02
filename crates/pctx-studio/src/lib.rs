//! Local cinematic production engine for **pctx Studio**.
//!
//! - `schema`: strict serde contracts for `shotlist.json` and `studio.config.json`
//! - `doctor`: hardware & toolchain probing (`UltraCuda`, `BalancedGpuOrOnnx`, `RustFallback`)
//! - `worker`: isolated Python worker IPC bridge (`~/.pctx/studio/venv`, `~/.pctx/studio/models`)
//! - `pipeline`: Asset Lab (`cutout` with pure-Rust fallback, `depth`, `upscale`, `slice-video`, `optimize`)
//! - `rigs`: 5 pre-calibrated cinematic JS rigs + `director-bridge.js` embedded via `include_str!`
//! - `jobs`: async job queue returning immediately with progress events broadcast to `/ws/telemetry`

pub mod doctor;
pub mod jobs;
pub mod pipeline;
pub mod rigs;
pub mod schema;
pub mod worker;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum StudioError {
    #[error("validation error: {0}")]
    Validation(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),
    #[error("worker unavailable: {0}")]
    WorkerUnavailable(String),
    #[error("worker failed: {0}")]
    WorkerFailed(String),
    #[error("external tool missing: {0}")]
    ToolMissing(String),
    #[error("external tool failed: {0}")]
    ToolFailed(String),
    #[error("job not found: {0}")]
    JobNotFound(String),
}

pub type StudioResult<T> = std::result::Result<T, StudioError>;
