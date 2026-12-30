use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::types::{PctxError, Result};

/// Abstraction for token counting (BPE exact or fast approximation).
pub trait Tokenizer: Send + Sync {
    fn count_tokens(&self, text: &str) -> usize;
    fn name(&self) -> &'static str;
}

/// Fast deterministic ~4 bytes/token estimator for zero-overhead checks and tests.
#[derive(Debug, Clone, Default)]
pub struct ApproxTokenizer;

impl Tokenizer for ApproxTokenizer {
    #[inline]
    fn count_tokens(&self, text: &str) -> usize {
        if text.is_empty() {
            0
        } else {
            text.len().div_ceil(4)
        }
    }

    fn name(&self) -> &'static str {
        "approx-4b"
    }
}

/// Exact BPE tokenizer backed by `tiktoken-rs` (`cl100k_base`).
pub struct TiktokenTokenizer {
    bpe: tiktoken_rs::CoreBPE,
}

impl TiktokenTokenizer {
    pub fn try_new() -> Result<Self> {
        let bpe = tiktoken_rs::cl100k_base().map_err(|e| {
            PctxError::Config(format!("failed to initialize tiktoken cl100k_base: {e}"))
        })?;
        Ok(Self { bpe })
    }
}

impl Tokenizer for TiktokenTokenizer {
    fn count_tokens(&self, text: &str) -> usize {
        self.bpe.encode_ordinary(text).len()
    }

    fn name(&self) -> &'static str {
        "tiktoken-cl100k"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepresentationMode {
    FullFile,
    AstSkeleton,
    SymbolSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolNode {
    pub name: String,
    pub kind: String,
    pub start_line: usize,
    pub end_line: usize,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkeletonOutput {
    pub language: String,
    pub skeleton: String,
    pub symbols: Vec<SymbolNode>,
    pub original_lines: usize,
    pub skeleton_lines: usize,
}

/// Abstraction for structural AST parsing and skeletonization.
pub trait AstParser: Send + Sync {
    fn parse_symbols(&self, language: &str, content: &str) -> Result<Vec<SymbolNode>>;
    fn skeletonize(&self, language: &str, content: &str) -> Result<SkeletonOutput>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDiff {
    pub path: String,
    pub hunks: Vec<String>,
    pub added_lines: usize,
    pub removed_lines: usize,
}

/// Abstraction for retrieving net workspace diffs since session start.
pub trait DiffProvider: Send + Sync {
    fn net_diff(&self, workspace_id: &str) -> Result<Vec<FileDiff>>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetryEvent {
    pub kind: String,
    pub payload: BTreeMap<String, serde_json::Value>,
}

/// Abstraction for recording structured telemetry without coupling core to I/O.
pub trait TelemetrySink: Send + Sync {
    fn record(&self, event: TelemetryEvent) -> Result<()>;
}

/// Abstraction for content-addressed concurrent caching.
pub trait CacheStore<K, V>: Send + Sync {
    fn get(&self, key: &K) -> Option<Arc<V>>;
    fn insert(&self, key: K, value: Arc<V>);
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    Calls,
    Imports,
    Defines,
    References,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNode {
    pub path: String,
    pub rank: f64,
    pub symbols: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphEdge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphQueryResult {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub cycles: Vec<Vec<String>>,
    pub files_indexed: usize,
    pub reparsed_files: usize,
}

/// Abstraction for incremental CodeGraph querying and PageRank ranking.
pub trait CodeGraphStore: Send + Sync {
    fn query_subgraph(
        &self,
        seeds: &[String],
        depth: usize,
        max_bytes: usize,
    ) -> Result<GraphQueryResult>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEntry {
    pub seq: u64,
    pub agent_id: String,
    pub namespace: String,
    pub key: String,
    pub value: String,
    pub blake3_hash: String,
    pub ttl_turns: Option<u64>,
    pub score: u64,
}

/// Abstraction for shared swarm blackboard & delta-synchronized memory.
pub trait SharedMemoryStore: Send + Sync {
    fn put(
        &self,
        agent_id: &str,
        namespace: &str,
        key: &str,
        value: &str,
        ttl_turns: Option<u64>,
    ) -> Result<u64>;
    fn sync(
        &self,
        since_seq: u64,
        namespace: Option<&str>,
        max_bytes: usize,
    ) -> Result<(u64, Vec<MemoryEntry>)>;
    fn search(
        &self,
        query: &str,
        namespace: Option<&str>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<Vec<MemoryEntry>>;
}
