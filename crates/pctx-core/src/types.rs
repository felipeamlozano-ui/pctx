use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PctxError {
    #[error("stage failed: {0}")]
    Stage(String),
    #[error("config error: {0}")]
    Config(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("toml error: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, PctxError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Transcribe,
    Audit,
    Explain,
    Pipeline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageId {
    Classify,
    Normalize,
    Deentity,
    Artifactize,
    Scope,
    Contract,
    Restore,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fact {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub applied: BTreeSet<StageId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intent {
    pub raw: String,
    pub task: TaskKind,
    pub facts: Vec<Fact>,
    pub placeholders: BTreeMap<String, String>,
    pub manifest: Manifest,
}

impl Intent {
    pub fn new(raw: impl Into<String>, task: TaskKind) -> Self {
        Self {
            raw: raw.into(),
            task,
            facts: Vec::new(),
            placeholders: BTreeMap::new(),
            manifest: Manifest::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileConfig {
    pub active_profile: String,
    pub budget_bytes: usize,
    pub max_expanded_lines: usize,
    pub min_prompt_chars_for_contract: usize,
    pub contract_header: String,
}

impl Default for ProfileConfig {
    fn default() -> Self {
        Self {
            active_profile: "economy".to_string(),
            budget_bytes: 6144,
            max_expanded_lines: 45,
            min_prompt_chars_for_contract: 240,
            contract_header: "[CONTRACT: concise, cite file:line, no filler]".to_string(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Ctx {
    pub workspace: PathBuf,
    pub rules_dir: PathBuf,
    pub artifact_path: Option<String>,
    pub profile: ProfileConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Modified,
    Skipped,
}

pub trait Stage: Send + Sync {
    fn id(&self) -> StageId;
    fn apply(&self, intent: &mut Intent, ctx: &Ctx) -> Result<Applied>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compiled {
    pub intent: Intent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunMetric {
    pub timestamp_ms: u128,
    #[serde(default = "default_op")]
    pub op: String,
    pub profile: String,
    pub raw_bytes: usize,
    pub refined_bytes: usize,
    pub context_bytes: usize,
    pub total_repo_bytes: usize,
    pub saved_pct: f64,
    pub manifest: Manifest,
    #[serde(default)]
    pub duration_ms: u128,
    #[serde(default)]
    pub prompt_preview: String,
    #[serde(default)]
    pub refined_preview: String,
    #[serde(default)]
    pub total_repo_files: usize,
    #[serde(default)]
    pub selected_files: usize,
    #[serde(default)]
    pub selected_paths: Vec<String>,
    #[serde(default)]
    pub redactions: usize,
    #[serde(default)]
    pub facts_count: usize,
    #[serde(default)]
    pub budget_bytes: usize,
    #[serde(default)]
    pub health_score: Option<f64>,
    #[serde(default)]
    pub n_star: Option<usize>,
    #[serde(default)]
    pub remaining_turns: Option<usize>,
    #[serde(default)]
    pub dominant_factor: Option<String>,
    #[serde(default)]
    pub prefix_cache_hit_ratio: Option<f64>,
}

fn default_op() -> String {
    "prepare".to_string()
}
