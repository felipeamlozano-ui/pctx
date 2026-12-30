use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::core::ast::cache::blake3_hash;
use crate::core::ast::AstSkeletonizer;
use crate::core::graph::{
    query_workspace_callees, query_workspace_callers, query_workspace_tests_for,
};
use crate::core::memory::mem_sync;
use crate::core::packer::knapsack::{DegradationLevel, Tier};
use crate::core::ports::{ApproxTokenizer, AstParser, MemoryEntry, Tokenizer};
use crate::types::Result;

pub const DEFAULT_SLICE_BUDGET_TOKENS: usize = 3500;
const MAX_DELTA_FACT_BYTES: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkerRole {
    Backend,
    Tests,
    Docs,
    #[default]
    Generic,
}

impl WorkerRole {
    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "backend" | "core" | "api" | "impl" => Self::Backend,
            "tests" | "test" | "qa" | "verifier" => Self::Tests,
            "docs" | "doc" | "documentation" => Self::Docs,
            _ => Self::Generic,
        }
    }

    pub fn weight_for_path(self, rel_path: &str, is_seed: bool, hop: usize) -> f64 {
        let low = rel_path.to_ascii_lowercase();
        let is_test = low.contains("/tests/")
            || low.starts_with("tests/")
            || low.contains("_test.")
            || low.contains("test_")
            || low.contains(".spec.");
        let is_doc = low.ends_with(".md")
            || low.ends_with(".mdx")
            || low.starts_with("docs/")
            || low.contains("/docs/");
        let is_code = low.ends_with(".rs")
            || low.ends_with(".ts")
            || low.ends_with(".tsx")
            || low.ends_with(".js")
            || low.ends_with(".py")
            || low.ends_with(".go");

        let role_mult = match self {
            WorkerRole::Backend => {
                if is_code && !is_test {
                    2.0
                } else if is_test {
                    0.7
                } else if is_doc {
                    0.5
                } else {
                    1.0
                }
            }
            WorkerRole::Tests => {
                if is_test {
                    2.4
                } else if is_code {
                    1.3
                } else if is_doc {
                    0.4
                } else {
                    0.9
                }
            }
            WorkerRole::Docs => {
                if is_doc {
                    2.4
                } else if is_code && !is_test {
                    1.1
                } else {
                    0.6
                }
            }
            WorkerRole::Generic => 1.0,
        };

        let seed_boost = if is_seed { 4.0 } else { 1.0 };
        let hop_decay = 1.0 / (1.0 + hop as f64 * 0.65);
        role_mult * seed_boost * hop_decay
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SliceRequest {
    pub worker_id: String,
    pub role: WorkerRole,
    /// File paths or symbol names to expand in CodeGraph.
    pub seeds: Vec<String>,
    /// Files pinned into `Tier::Immutable` so all workers share an identical KV prefix.
    #[serde(default)]
    pub shared_prefix_paths: Vec<String>,
    /// Graph expansion depth (clamped to 1..=2).
    #[serde(default = "default_depth")]
    pub depth: usize,
    /// Maximum tokens for the complete slice (defaults to 3500).
    #[serde(default = "default_budget")]
    pub budget_tokens: usize,
    /// Last blackboard sequence number observed by this worker.
    #[serde(default)]
    pub worker_last_seq: u64,
    /// Optional namespace filter (exact or `prefix/*`).
    #[serde(default)]
    pub fact_namespace: Option<String>,
}

fn default_depth() -> usize {
    1
}

fn default_budget() -> usize {
    DEFAULT_SLICE_BUDGET_TOKENS
}

impl Default for SliceRequest {
    fn default() -> Self {
        Self {
            worker_id: "worker".to_string(),
            role: WorkerRole::Generic,
            seeds: Vec::new(),
            shared_prefix_paths: Vec::new(),
            depth: 1,
            budget_tokens: DEFAULT_SLICE_BUDGET_TOKENS,
            worker_last_seq: 0,
            fact_namespace: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SliceBlock {
    pub tier: Tier,
    pub key: String,
    pub level: DegradationLevel,
    pub tokens: usize,
    pub block_hash: String,
    pub prefix_hash: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SliceResponse {
    pub worker_id: String,
    pub role: WorkerRole,
    pub budget_tokens: usize,
    pub total_tokens: usize,
    pub latest_seq: u64,
    pub immutable_prefix_hash: String,
    pub full_prefix_hash: String,
    pub blocks: Vec<SliceBlock>,
    pub delta_facts: Vec<MemoryEntry>,
    pub serialized: String,
}

/// 5-stage deterministic Context Slicer:
/// 1. Expand seeds in CodeGraph (depth 1..=2) via callers/callees/tests_for.
/// 2. Apply role-based weighting (backend, tests, docs, generic).
/// 3. Pack with progressive degradation (FullFile -> AstSkeleton -> SymbolSummary).
/// 4. Attach active delta facts from `memory.redb` where `seq > worker_last_seq`.
/// 5. Emit canonical KV-cache order (`BTreeMap` by `(tier, path)`).
pub fn slice_context(workspace: &Path, req: &SliceRequest) -> Result<SliceResponse> {
    let tokenizer = ApproxTokenizer;
    let skeletonizer = AstSkeletonizer;
    let budget = if req.budget_tokens == 0 {
        DEFAULT_SLICE_BUDGET_TOKENS
    } else {
        req.budget_tokens
    };
    let depth = req.depth.clamp(1, 2);

    // Stage 1: Expand seeds via CodeGraph.
    let shared_set: BTreeSet<String> = req
        .shared_prefix_paths
        .iter()
        .map(|p| normalize_rel(workspace, p))
        .filter(|p| workspace.join(p).is_file())
        .collect();

    let mut discovered: BTreeMap<String, (bool, usize)> = BTreeMap::new();
    let mut frontier: VecDeque<(String, usize)> = VecDeque::new();
    let mut seen_queries: BTreeSet<String> = BTreeSet::new();

    for seed in &req.seeds {
        let norm = normalize_rel(workspace, seed);
        if workspace.join(&norm).is_file() {
            discovered.insert(norm.clone(), (true, 0));
        }
        frontier.push_back((seed.clone(), 0));
    }

    while let Some((target, hop)) = frontier.pop_front() {
        if hop >= depth || !seen_queries.insert(target.clone()) {
            continue;
        }
        let next_hop = hop + 1;

        if let Ok(callers) = query_workspace_callers(workspace, &target, 24) {
            for edge in callers {
                let p = normalize_rel(workspace, &edge.from_path);
                if workspace.join(&p).is_file() {
                    discovered
                        .entry(p.clone())
                        .and_modify(|e| e.1 = e.1.min(next_hop))
                        .or_insert((false, next_hop));
                    if next_hop < depth {
                        frontier.push_back((edge.from_symbol.unwrap_or(p), next_hop));
                    }
                }
            }
        }

        if let Ok(callees) = query_workspace_callees(workspace, &target, 24) {
            for edge in callees {
                let p = normalize_rel(workspace, &edge.to_path);
                if workspace.join(&p).is_file() {
                    discovered
                        .entry(p.clone())
                        .and_modify(|e| e.1 = e.1.min(next_hop))
                        .or_insert((false, next_hop));
                    if next_hop < depth {
                        frontier.push_back((edge.to_symbol.unwrap_or(p), next_hop));
                    }
                }
            }
        }

        if let Ok(tests) = query_workspace_tests_for(workspace, &target) {
            for t in tests {
                let p = normalize_rel(workspace, &t);
                if workspace.join(&p).is_file() {
                    discovered
                        .entry(p)
                        .and_modify(|e| e.1 = e.1.min(next_hop))
                        .or_insert((false, next_hop));
                }
            }
        }
    }

    // Stage 4 (prep for strict budget): Fetch active delta facts from memory.redb.
    let facts_byte_cap = (budget.saturating_mul(4) / 5).clamp(256, MAX_DELTA_FACT_BYTES);
    let (latest_seq, raw_facts) = mem_sync(
        workspace,
        req.worker_last_seq,
        req.fact_namespace.as_deref(),
        facts_byte_cap,
    )
    .unwrap_or((req.worker_last_seq, Vec::new()));

    // Keep delta facts sorted deterministically by (namespace, key, seq).
    let mut delta_facts = raw_facts;
    delta_facts.sort_by(|a, b| {
        a.namespace
            .cmp(&b.namespace)
            .then_with(|| a.key.cmp(&b.key))
            .then_with(|| a.seq.cmp(&b.seq))
    });

    // Reserve budget for facts first (capped at 25% of total budget).
    let facts_budget_cap = budget / 4;
    let mut packed_facts: Vec<(String, String, usize)> = Vec::new();
    let mut used_tokens = 0usize;
    let mut accepted_facts = Vec::new();
    for fact in delta_facts {
        let key = format!("facts/{}/{}", fact.namespace, fact.key);
        let text = format!(
            "[fact #{seq} {ns}/{key} by {agent}] {val}",
            seq = fact.seq,
            ns = fact.namespace,
            key = fact.key,
            agent = fact.agent_id,
            val = fact.value
        );
        let tok = tokenizer.count_tokens(&text);
        if used_tokens + tok > facts_budget_cap && !packed_facts.is_empty() {
            break;
        }
        if used_tokens + tok > budget {
            break;
        }
        used_tokens += tok;
        packed_facts.push((key, text, tok));
        accepted_facts.push(fact);
    }

    // Stage 2 & 3: Weight candidates by role and pack with progressive degradation.
    struct PendingBlock {
        tier: Tier,
        key: String,
        level: DegradationLevel,
        tokens: usize,
        content: String,
    }
    let mut chosen: Vec<PendingBlock> = Vec::new();

    // First pack shared immutable prefix files in deterministic sorted order.
    for rel in &shared_set {
        let full_path = workspace.join(rel);
        let Ok(raw) = fs::read_to_string(&full_path) else {
            continue;
        };
        let remaining = budget.saturating_sub(used_tokens);
        if remaining == 0 {
            break;
        }
        let formatted_full = format!("// {rel}\n{raw}");
        if let Some((level, content, tokens)) = pick_best_representation(
            &skeletonizer,
            &tokenizer,
            rel,
            &raw,
            &formatted_full,
            remaining,
        ) {
            used_tokens += tokens;
            chosen.push(PendingBlock {
                tier: Tier::Immutable,
                key: rel.clone(),
                level,
                tokens,
                content,
            });
        }
    }

    // Build weighted candidate list for non-shared discovered files.
    let mut weighted: Vec<(f64, String, bool, usize)> = discovered
        .into_iter()
        .filter(|(p, _)| !shared_set.contains(p))
        .map(|(p, (is_seed, hop))| {
            let score = req.role.weight_for_path(&p, is_seed, hop);
            (score, p, is_seed, hop)
        })
        .collect();
    weighted.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    for (_score, rel, is_seed, hop) in weighted {
        let remaining = budget.saturating_sub(used_tokens);
        if remaining == 0 {
            break;
        }
        let full_path = workspace.join(&rel);
        let Ok(raw) = fs::read_to_string(&full_path) else {
            continue;
        };
        let formatted_full = format!("// {rel}\n{raw}");
        let tier = if is_seed {
            Tier::Active
        } else if hop == 1 {
            Tier::SemiStable
        } else {
            Tier::Volatile
        };

        if let Some((level, content, tokens)) = pick_best_representation(
            &skeletonizer,
            &tokenizer,
            &rel,
            &raw,
            &formatted_full,
            remaining,
        ) {
            used_tokens += tokens;
            chosen.push(PendingBlock {
                tier,
                key: rel,
                level,
                tokens,
                content,
            });
        }
    }

    // Attach delta facts in Tier::Volatile so immutable prefix stays invariant.
    for (key, content, tokens) in packed_facts {
        chosen.push(PendingBlock {
            tier: Tier::Volatile,
            key,
            level: DegradationLevel::FullFile,
            tokens,
            content,
        });
    }

    // Stage 5: Canonical KV-cache ordering via BTreeMap keyed by (tier, path).
    let mut canonical: BTreeMap<(u8, String), PendingBlock> = BTreeMap::new();
    for item in chosen {
        canonical.insert((item.tier as u8, item.key.clone()), item);
    }

    let mut blocks = Vec::with_capacity(canonical.len());
    let mut serialized = String::new();
    let mut full_hasher = blake3::Hasher::new();
    let mut imm_hasher = blake3::Hasher::new();
    let mut total_tokens = 0usize;

    for ((_, _), blk) in canonical {
        let b_hash = blake3_hash(blk.content.as_bytes());
        full_hasher.update(&b_hash);
        if blk.tier == Tier::Immutable {
            imm_hasher.update(&b_hash);
        }
        let prefix_hash = hex_encode(&full_hasher.finalize().as_bytes()[..16]);

        total_tokens += blk.tokens;
        if !serialized.is_empty() {
            serialized.push('\n');
        }
        serialized.push_str(&blk.content);

        blocks.push(SliceBlock {
            tier: blk.tier,
            key: blk.key,
            level: blk.level,
            tokens: blk.tokens,
            block_hash: hex_encode(&b_hash[..16]),
            prefix_hash,
            content: blk.content,
        });
    }

    let immutable_prefix_hash = hex_encode(&imm_hasher.finalize().as_bytes()[..16]);
    let full_prefix_hash = hex_encode(&full_hasher.finalize().as_bytes()[..16]);

    Ok(SliceResponse {
        worker_id: req.worker_id.clone(),
        role: req.role,
        budget_tokens: budget,
        total_tokens,
        latest_seq,
        immutable_prefix_hash,
        full_prefix_hash,
        blocks,
        delta_facts: accepted_facts,
        serialized,
    })
}

fn pick_best_representation(
    skeletonizer: &AstSkeletonizer,
    tokenizer: &ApproxTokenizer,
    rel: &str,
    raw: &str,
    formatted_full: &str,
    remaining_tokens: usize,
) -> Option<(DegradationLevel, String, usize)> {
    let full_tok = tokenizer.count_tokens(formatted_full);
    if full_tok <= remaining_tokens {
        return Some((
            DegradationLevel::FullFile,
            formatted_full.to_string(),
            full_tok,
        ));
    }

    let lang = detect_lang(rel);
    if let Ok(skel) = skeletonizer.skeletonize(lang, raw) {
        let skel_text = format!("// {rel} (skeleton)\n{}", skel.skeleton);
        let skel_tok = tokenizer.count_tokens(&skel_text);
        if skel_tok <= remaining_tokens {
            return Some((DegradationLevel::AstSkeleton, skel_text, skel_tok));
        }

        let summary_lines: Vec<String> = skel
            .symbols
            .iter()
            .take(24)
            .map(|s| format!("- {} {} (L{})", s.kind, s.name, s.start_line))
            .collect();
        if !summary_lines.is_empty() {
            let summary_text = format!("// {rel} (symbols)\n{}", summary_lines.join("\n"));
            let sum_tok = tokenizer.count_tokens(&summary_text);
            if sum_tok <= remaining_tokens {
                return Some((DegradationLevel::SymbolSummary, summary_text, sum_tok));
            }
        }
    }

    // Minimal one-line fallback summary.
    let fallback = format!("// {rel} ({} lines)", raw.lines().count());
    let fb_tok = tokenizer.count_tokens(&fallback);
    if fb_tok <= remaining_tokens {
        Some((DegradationLevel::SymbolSummary, fallback, fb_tok))
    } else {
        None
    }
}

fn normalize_rel(workspace: &Path, path_str: &str) -> String {
    let p = Path::new(path_str);
    let stripped = p.strip_prefix(workspace).unwrap_or(p);
    stripped
        .to_string_lossy()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string()
}

fn detect_lang(rel: &str) -> &'static str {
    let low = rel.to_ascii_lowercase();
    if low.ends_with(".rs") {
        "rust"
    } else if low.ends_with(".ts") || low.ends_with(".tsx") {
        "typescript"
    } else if low.ends_with(".js") || low.ends_with(".jsx") {
        "javascript"
    } else if low.ends_with(".py") {
        "python"
    } else if low.ends_with(".go") {
        "go"
    } else {
        "text"
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::memory::{mem_advance_epoch, mem_put};
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_ws(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "pctx_slicer_{label}_{}_{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("tests")).unwrap();
        fs::create_dir_all(dir.join("docs")).unwrap();
        dir
    }

    #[test]
    fn orchestrator_and_three_workers_share_canonical_prefix_within_budget() {
        let ws = temp_ws("swarm_4");

        // Shared immutable contract files.
        fs::write(
            ws.join("src/contracts.rs"),
            "pub trait Storage {\n    fn save(&self, k: &str, v: &str);\n}\npub struct Item { pub id: u64 }\n",
        )
        .unwrap();

        // Code files & tests & docs with some bulk to exercise budget packing.
        let mut backend_body = String::from(
            "use crate::contracts::{Item, Storage};\npub fn create_item(id: u64) -> Item { Item { id } }\n",
        );
        for i in 0..80 {
            backend_body.push_str(&format!(
                "pub fn helper_{i}(x: u64) -> u64 {{ x.wrapping_add({i}) }}\n"
            ));
        }
        fs::write(ws.join("src/service.rs"), &backend_body).unwrap();
        fs::write(
            ws.join("tests/service_test.rs"),
            "use crate::service::create_item;\n#[test]\nfn test_create_item() { let _ = create_item(1); }\n",
        )
        .unwrap();
        fs::write(
            ws.join("docs/architecture.md"),
            "# Architecture\n\nUses `Storage` trait and `create_item`.\n",
        )
        .unwrap();

        // Blackboard facts: one expired after epoch tick, one active.
        mem_put(
            &ws,
            "orch",
            "contracts/v1",
            "old_note",
            "stale info",
            Some(1),
        )
        .unwrap();
        mem_advance_epoch(&ws).unwrap();
        let active_seq = mem_put(
            &ws,
            "orch",
            "contracts/v1",
            "schema_v2",
            "Item has id: u64",
            None,
        )
        .unwrap();

        let shared = vec!["src/contracts.rs".to_string()];

        let orch = slice_context(
            &ws,
            &SliceRequest {
                worker_id: "orchestrator".into(),
                role: WorkerRole::Generic,
                seeds: vec!["src/contracts.rs".into()],
                shared_prefix_paths: shared.clone(),
                depth: 2,
                budget_tokens: DEFAULT_SLICE_BUDGET_TOKENS,
                worker_last_seq: 0,
                fact_namespace: Some("contracts/*".into()),
            },
        )
        .unwrap();

        let w_backend = slice_context(
            &ws,
            &SliceRequest {
                worker_id: "w-backend".into(),
                role: WorkerRole::Backend,
                seeds: vec!["src/service.rs".into()],
                shared_prefix_paths: shared.clone(),
                depth: 2,
                budget_tokens: DEFAULT_SLICE_BUDGET_TOKENS,
                worker_last_seq: 0,
                fact_namespace: Some("contracts/*".into()),
            },
        )
        .unwrap();

        let w_tests = slice_context(
            &ws,
            &SliceRequest {
                worker_id: "w-tests".into(),
                role: WorkerRole::Tests,
                seeds: vec!["tests/service_test.rs".into(), "create_item".into()],
                shared_prefix_paths: shared.clone(),
                depth: 2,
                budget_tokens: DEFAULT_SLICE_BUDGET_TOKENS,
                worker_last_seq: 0,
                fact_namespace: Some("contracts/*".into()),
            },
        )
        .unwrap();

        let w_docs = slice_context(
            &ws,
            &SliceRequest {
                worker_id: "w-docs".into(),
                role: WorkerRole::Docs,
                seeds: vec!["docs/architecture.md".into()],
                shared_prefix_paths: shared,
                depth: 1,
                budget_tokens: DEFAULT_SLICE_BUDGET_TOKENS,
                worker_last_seq: active_seq,
                fact_namespace: Some("contracts/*".into()),
            },
        )
        .unwrap();

        for resp in [&orch, &w_backend, &w_tests, &w_docs] {
            assert!(
                resp.total_tokens <= DEFAULT_SLICE_BUDGET_TOKENS,
                "{} exceeded budget: {} > {}",
                resp.worker_id,
                resp.total_tokens,
                DEFAULT_SLICE_BUDGET_TOKENS
            );
            assert_eq!(
                resp.immutable_prefix_hash, orch.immutable_prefix_hash,
                "immutable prefix hash mismatch for {}",
                resp.worker_id
            );
        }

        // w_backend sees only active schema_v2 (old_note expired at epoch 1).
        assert_eq!(w_backend.delta_facts.len(), 1);
        assert_eq!(w_backend.delta_facts[0].key, "schema_v2");

        // w_docs already saw active_seq, so zero delta facts.
        assert!(w_docs.delta_facts.is_empty());

        let _ = fs::remove_dir_all(&ws);
    }
}
