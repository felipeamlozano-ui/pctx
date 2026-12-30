use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{json, Value};

use crate::brain::hook::is_valid_project_root;
use crate::brain::store::{format_recall_compact, BrainStore, RecallKind, RememberInput};
use crate::context::{
    compile_workspace_handoff, expand_file, load_profile, log_restore_metric, prepare,
    record_session_turn, PreparedPackage,
};
use crate::core::graph::query_workspace_graph;
use crate::core::math::TurnTelemetry;
use crate::core::memory::{mem_put, mem_search, mem_sync};
use crate::stages::restore::RestoreStage;
use crate::types::{Ctx, Intent, Result, RunMetric, TaskKind};
use crate::vault::ops::{
    append_checkpoint_atomic, board_for_role, recall_vault, skill_get, skill_match_for_project,
    update_task_atomic,
};
use crate::vault::{resolve_project, resolve_vault_dir};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpProfile {
    Minimal,
    Full,
}

impl McpProfile {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "full" => Self::Full,
            _ => Self::Minimal,
        }
    }
}

pub fn run_stdio_server(default_workspace: PathBuf, rules_dir: PathBuf) -> Result<()> {
    run_stdio_server_with_profile(default_workspace, rules_dir, McpProfile::Minimal)
}

pub fn run_stdio_server_with_profile(
    default_workspace: PathBuf,
    rules_dir: PathBuf,
    profile: McpProfile,
) -> Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");

        let resp = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "pctx", "version": "0.1.0" }
                }
            }),
            "notifications/initialized" => continue,
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tool_schemas(profile) }
            }),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or(Value::Null);
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(Value::Null);
                let out = dispatch_tool(name, &args, &default_workspace, &rules_dir);
                json!({ "jsonrpc": "2.0", "id": id, "result": out })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "method not found" }
            }),
        };

        writeln!(stdout, "{}", serde_json::to_string(&resp)?)?;
        stdout.flush()?;
    }
    Ok(())
}

pub fn tool_schemas(profile: McpProfile) -> Value {
    let minimal = vec![
        json!({
            "name": "pctx_recall",
            "description": "Search cross-session episodic memories and incremental AST symbols separately via SQLite FTS5.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "workspace": {
                        "type": "string",
                        "description": "Absolute path to the current project workspace root"
                    },
                    "kind": { "type": "string", "enum": ["memory", "symbol", "both", "vault"] },
                    "project": { "type": "string", "description": "Optional project slug override (auto-resolved from workspace)" },
                    "role": { "type": "string", "description": "Optional role scope filter (global + project:<slug> + role:<cargo>)" },
                    "limit": { "type": "integer" },
                    "include_stale": { "type": "boolean" }
                },
                "required": ["query", "workspace"]
            }
        }),
        json!({
            "name": "pctx_skill_match",
            "description": "Route a prompt to the top-k matching skills from the Obsidian Vault via exact name or FTS5 triggers. Pass full=true to load complete Markdown bodies.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": { "type": "string" },
                    "workspace": { "type": "string" },
                    "project": { "type": "string", "description": "Optional project slug override (auto-resolved from workspace)" },
                    "k": { "type": "integer" },
                    "full": { "type": "boolean" }
                },
                "required": ["prompt", "workspace"]
            }
        }),
        json!({
            "name": "pctx_skill_get",
            "description": "Load the complete Markdown workflow and assets_dir of a specific skill by exact name or id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "workspace": { "type": "string" }
                },
                "required": ["id", "workspace"]
            }
        }),
        json!({
            "name": "pctx_board",
            "description": "Read open/done tasks from the Obsidian Vault board, strictly isolated by role.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace": { "type": "string" },
                    "role": { "type": "string" },
                    "include_done": { "type": "boolean" }
                },
                "required": ["workspace"]
            }
        }),
        json!({
            "name": "pctx_task_update",
            "description": "Atomically toggle a task checkbox (- [ ] / - [x]) in the role's Obsidian tasks.md.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace": { "type": "string" },
                    "role": { "type": "string" },
                    "task_id": { "type": "string" },
                    "done": { "type": "boolean" }
                },
                "required": ["workspace", "role", "task_id", "done"]
            }
        }),
        json!({
            "name": "pctx_handoff",
            "description": "Persist a role checkpoint in Obsidian handoff.md or compile workspace handoff snapshot.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace": { "type": "string" },
                    "role": { "type": "string" },
                    "summary": { "type": "string" },
                    "next_step": { "type": "string" },
                    "max_tokens": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "pctx_remember",
            "description": "Persist a compact cross-session decision, bugfix, architecture note, or convention with file staleness tracking.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "category": { "type": "string", "enum": ["decision", "bugfix", "architecture", "convention"] },
                    "title": { "type": "string" },
                    "summary": { "type": "string" },
                    "related_files": { "type": "array", "items": { "type": "string" } },
                    "workspace": {
                        "type": "string",
                        "description": "Absolute path to the current project workspace root"
                    }
                },
                "required": ["category", "title", "summary", "workspace"]
            }
        }),
    ];

    if profile == McpProfile::Minimal {
        return Value::Array(minimal);
    }

    let mut all = minimal;
    let legacy = json!([
        {
            "name": "pctx_prepare",
            "description": "Refine prompt, redact secrets, and pack budget-capped workspace symbol index.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": { "type": "string" },
                    "workspace": { "type": "string" }
                },
                "required": ["prompt"]
            }
        },
        {
            "name": "pctx_expand",
            "description": "Read a specific line slice from a workspace file on demand.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "start_line": { "type": "integer" },
                    "max_lines": { "type": "integer" },
                    "workspace": { "type": "string" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "pctx_restore",
            "description": "Restore @E1@ placeholders in final output using placeholder map.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string" },
                    "placeholders": { "type": "object" },
                    "workspace": { "type": "string" }
                },
                "required": ["text", "placeholders"]
            }
        },
        {
            "name": "pctx_stats",
            "description": "Return aggregated token/byte savings and latency stats from runs/metrics.jsonl.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace": { "type": "string" }
                }
            }
        },
        {
            "name": "pctx_session_tick",
            "description": "Record turn telemetry, compute context health H(t) and optimal renewal horizon N*.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace": { "type": "string" },
                    "t_used": { "type": "integer" },
                    "t_stale": { "type": "integer" },
                    "active_files": { "type": "array", "items": { "type": "string" } },
                    "ast_symbols": { "type": "array", "items": { "type": "string" } },
                    "lexical_terms": { "type": "array", "items": { "type": "string" } },
                    "diagnostics": { "type": "array", "items": { "type": "string" } },
                    "is_short_corrective": { "type": "boolean" }
                },
                "required": ["t_used"]
            }
        },
        {
            "name": "pctx_graph_query",
            "description": "Query the incremental Tree-sitter + PageRank CodeGraph for relevant files, dependencies, and cycles within a byte budget.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace": { "type": "string" },
                    "seeds": { "type": "array", "items": { "type": "string" } },
                    "depth": { "type": "integer" },
                    "max_bytes": { "type": "integer" }
                }
            }
        },
        {
            "name": "pctx_mem_put",
            "description": "Write a compact finding, decision, or file claim to the shared swarm blackboard (redb) and return its monotonic seq.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace": { "type": "string" },
                    "agent_id": { "type": "string" },
                    "namespace": { "type": "string" },
                    "key": { "type": "string" },
                    "value": { "type": "string" },
                    "ttl_turns": { "type": "integer" }
                },
                "required": ["key", "value"]
            }
        },
        {
            "name": "pctx_mem_sync",
            "description": "Sync delta entries from the shared swarm blackboard since since_seq, or search entries by query.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace": { "type": "string" },
                    "since_seq": { "type": "integer" },
                    "namespace": { "type": "string" },
                    "query": { "type": "string" },
                    "max_bytes": { "type": "integer" }
                }
            }
        }
    ]);
    if let Some(arr) = legacy.as_array() {
        all.extend(arr.iter().cloned());
    }
    Value::Array(all)
}

fn require_valid_workspace(args: &Value) -> std::result::Result<PathBuf, String> {
    let raw = args
        .get("workspace")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            "error: 'workspace' is required. Pass the absolute path to the current project workspace root (e.g. from [pctx brain | workspace=...]).".to_string()
        })?;
    let path = PathBuf::from(raw);
    if !path.is_dir() || !is_valid_project_root(&path) {
        return Err(format!(
            "error: invalid 'workspace' '{}'. Pass an absolute path to a valid project root (containing .git, Cargo.toml, pyproject.toml, pubspec.yaml, package.json, AGENTS.md, etc.).",
            raw
        ));
    }
    Ok(path)
}

pub fn dispatch_tool(name: &str, args: &Value, default_ws: &Path, rules_dir: &Path) -> Value {
    let ws = args
        .get("workspace")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(|| default_ws.to_path_buf());

    match name {
        "pctx_recall" => {
            let ws = match require_valid_workspace(args) {
                Ok(p) => p,
                Err(msg) => return text_result(&msg),
            };
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            let kind_str = args.get("kind").and_then(Value::as_str).unwrap_or("both");
            let role = args.get("role").and_then(Value::as_str);
            let vdir = resolve_vault_dir(None);
            let project = resolve_project(&vdir, &ws, args.get("project").and_then(Value::as_str));
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(5) as usize;
            let include_stale = args
                .get("include_stale")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            if kind_str.eq_ignore_ascii_case("vault") {
                match BrainStore::open_readonly(&ws)
                    .and_then(|s| recall_vault(s.conn(), query, &project, role, limit))
                {
                    Ok(hits) => text_result(&serde_json::to_string_pretty(&hits).unwrap_or_default()),
                    Err(e) => text_result(&format!("error: {e}")),
                }
            } else {
                let kind = RecallKind::parse(kind_str);
                match BrainStore::open(&ws).and_then(|mut s| {
                    if s.is_index_empty() {
                        let _ = s.index_workspace()?;
                    }
                    let res = s.recall(query, kind, limit, include_stale)?;
                    let vhits =
                        recall_vault(s.conn(), query, &project, role, limit).unwrap_or_default();
                    Ok((res, vhits))
                }) {
                    Ok((res, vhits)) => {
                        let mut out = format_recall_compact(&res);
                        if !vhits.is_empty() {
                            out.push_str("\n## Vault\n");
                            for h in vhits {
                                out.push_str(&format!("[{}] {} — {}\n", h.scope, h.doc_path, h.summary));
                            }
                        }
                        text_result(&out)
                    }
                    Err(e) => text_result(&format!("error: {e}")),
                }
            }
        }
        "pctx_skill_match" => {
            let ws = match require_valid_workspace(args) {
                Ok(p) => p,
                Err(msg) => return text_result(&msg),
            };
            let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("");
            let k = args.get("k").and_then(Value::as_u64).unwrap_or(3) as usize;
            let full = args.get("full").and_then(Value::as_bool).unwrap_or(false);
            let vdir = resolve_vault_dir(None);
            let project = resolve_project(&vdir, &ws, args.get("project").and_then(Value::as_str));
            match BrainStore::open_readonly(&ws)
                .and_then(|s| skill_match_for_project(s.conn(), &vdir, prompt, Some(&project), k, full))
            {
                Ok(hits) => text_result(&serde_json::to_string_pretty(&hits).unwrap_or_default()),
                Err(e) => text_result(&format!("error: {e}")),
            }
        }
        "pctx_skill_get" => {
            let ws = match require_valid_workspace(args) {
                Ok(p) => p,
                Err(msg) => return text_result(&msg),
            };
            let id = args.get("id").and_then(Value::as_str).unwrap_or("");
            let vdir = resolve_vault_dir(None);
            match BrainStore::open_readonly(&ws).and_then(|s| skill_get(s.conn(), &vdir, id)) {
                Ok(hit) => text_result(&serde_json::to_string_pretty(&hit).unwrap_or_default()),
                Err(e) => text_result(&format!("error: {e}")),
            }
        }
        "pctx_board" => {
            let ws = match require_valid_workspace(args) {
                Ok(p) => p,
                Err(msg) => return text_result(&msg),
            };
            let role = args.get("role").and_then(Value::as_str);
            let vdir = resolve_vault_dir(None);
            let project = resolve_project(&vdir, &ws, args.get("project").and_then(Value::as_str));
            let include_done = args
                .get("include_done")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match BrainStore::open_readonly(&ws)
                .and_then(|s| board_for_role(s.conn(), &project, role, include_done))
            {
                Ok(tasks) => text_result(&serde_json::to_string_pretty(&tasks).unwrap_or_default()),
                Err(e) => text_result(&format!("error: {e}")),
            }
        }
        "pctx_task_update" => {
            let ws = match require_valid_workspace(args) {
                Ok(p) => p,
                Err(msg) => return text_result(&msg),
            };
            let role = args.get("role").and_then(Value::as_str).unwrap_or("");
            let task_id = args.get("task_id").and_then(Value::as_str).unwrap_or("");
            let done = args.get("done").and_then(Value::as_bool).unwrap_or(true);
            let vdir = resolve_vault_dir(None);
            let project = resolve_project(&vdir, &ws, args.get("project").and_then(Value::as_str));
            match BrainStore::open(&ws).and_then(|mut s| {
                update_task_atomic(s.conn_mut(), &vdir, &project, role, task_id, done)
            }) {
                Ok(line) => text_result(&json!({ "ok": true, "line": line }).to_string()),
                Err(e) => text_result(&format!("error: {e}")),
            }
        }
        "pctx_remember" => {
            let ws = match require_valid_workspace(args) {
                Ok(p) => p,
                Err(msg) => return text_result(&msg),
            };
            let category = args
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or("decision")
                .to_string();
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let summary = args
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let related_files: Vec<String> = args
                .get("related_files")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();
            match BrainStore::open(&ws).and_then(|mut s| {
                s.remember(RememberInput {
                    workspace: ws.to_string_lossy().to_string(),
                    session_id: "mcp".to_string(),
                    category,
                    title,
                    summary,
                    related_files,
                })
            }) {
                Ok(id) => text_result(&json!({ "ok": true, "id": id }).to_string()),
                Err(e) => text_result(&format!("error: {e}")),
            }
        }
        "pctx_prepare" => {
            let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("");
            let ctx = Ctx {
                workspace: ws,
                rules_dir: rules_dir.to_path_buf(),
                artifact_path: None,
                profile: load_profile(rules_dir),
            };
            match prepare(prompt, &ctx) {
                Ok(pkg) => text_result(&format_prepare_compact(&pkg)),
                Err(e) => text_result(&format!("error: {e}")),
            }
        }
        "pctx_expand" => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or("");
            let start = args.get("start_line").and_then(Value::as_u64).unwrap_or(1) as usize;
            let max_l = args.get("max_lines").and_then(Value::as_u64).unwrap_or(45) as usize;
            match expand_file(&ws, path, start, max_l) {
                Ok(slice) => text_result(&slice),
                Err(e) => text_result(&format!("error: {e}")),
            }
        }
        "pctx_restore" => {
            let started = Instant::now();
            let text = args.get("text").and_then(Value::as_str).unwrap_or("");
            let mut intent = Intent::new("", TaskKind::Explain);
            if let Some(obj) = args.get("placeholders").and_then(Value::as_object) {
                for (k, v) in obj {
                    if let Some(s) = v.as_str() {
                        intent.placeholders.insert(k.clone(), s.to_string());
                    }
                }
            }
            let restored = RestoreStage::restore_text(text, &intent);
            let prof = load_profile(rules_dir);
            log_restore_metric(
                &ws,
                &prof.active_profile,
                text.len(),
                restored.len(),
                intent.placeholders.len(),
                started.elapsed().as_millis(),
            );
            text_result(&restored)
        }
        "pctx_stats" => text_result(&compute_stats_json(&ws)),
        "pctx_session_tick" => {
            let str_vec = |key: &str| -> Vec<String> {
                args.get(key)
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(ToString::to_string)
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let turn = TurnTelemetry {
                turn: 0,
                t_used: args.get("t_used").and_then(Value::as_u64).unwrap_or(0) as usize,
                t_stale: args.get("t_stale").and_then(Value::as_u64).unwrap_or(0) as usize,
                active_blocks: Vec::new(),
                active_files: str_vec("active_files"),
                ast_symbols: str_vec("ast_symbols"),
                lexical_terms: str_vec("lexical_terms"),
                diagnostics: str_vec("diagnostics"),
                edited_ranges: Vec::new(),
                is_short_corrective: args
                    .get("is_short_corrective")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                handoff_fidelity: 0.9,
            };
            match record_session_turn(&ws, turn) {
                Ok(eval) => text_result(&serde_json::to_string_pretty(&eval).unwrap_or_default()),
                Err(e) => text_result(&format!("error: {e}")),
            }
        }
        "pctx_handoff" => {
            let next_step = args
                .get("next_step")
                .and_then(Value::as_str)
                .unwrap_or("Continue next task");
            if let Some(role) = args.get("role").and_then(Value::as_str) {
                let ws = match require_valid_workspace(args) {
                    Ok(p) => p,
                    Err(msg) => return text_result(&msg),
                };
                let summary = args
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or(next_step);
                let vdir = resolve_vault_dir(None);
                let project =
                    resolve_project(&vdir, &ws, args.get("project").and_then(Value::as_str));
                match BrainStore::open(&ws).and_then(|mut s| {
                    append_checkpoint_atomic(
                        s.conn_mut(),
                        &vdir,
                        &project,
                        role,
                        summary,
                        Some(next_step),
                    )
                }) {
                    Ok(path) => text_result(
                        &json!({ "ok": true, "handoff_path": path.to_string_lossy() }).to_string(),
                    ),
                    Err(e) => text_result(&format!("error: {e}")),
                }
            } else {
                let max_tokens = args
                    .get("max_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(1500) as usize;
                match compile_workspace_handoff(&ws, next_step, max_tokens) {
                    Ok(art) => text_result(&serde_json::to_string_pretty(&art).unwrap_or_default()),
                    Err(e) => text_result(&format!("error: {e}")),
                }
            }
        }
        "pctx_graph_query" => {
            let seeds: Vec<String> = args
                .get("seeds")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let depth = args.get("depth").and_then(Value::as_u64).unwrap_or(2) as usize;
            let max_bytes = args
                .get("max_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(2560)
                .min(3200) as usize;
            match query_workspace_graph(&ws, &seeds, depth, max_bytes) {
                Ok(res) => text_result(&serde_json::to_string(&res).unwrap_or_default()),
                Err(e) => text_result(&format!("error: {e}")),
            }
        }
        "pctx_mem_put" => {
            let agent_id = args
                .get("agent_id")
                .and_then(Value::as_str)
                .unwrap_or("coordinator");
            let namespace = args
                .get("namespace")
                .and_then(Value::as_str)
                .unwrap_or("shared");
            let key = args.get("key").and_then(Value::as_str).unwrap_or("");
            let value = args.get("value").and_then(Value::as_str).unwrap_or("");
            let ttl = args.get("ttl_turns").and_then(Value::as_u64);
            match mem_put(&ws, agent_id, namespace, key, value, ttl) {
                Ok(seq) => text_result(&json!({ "ok": true, "seq": seq }).to_string()),
                Err(e) => text_result(&format!("error: {e}")),
            }
        }
        "pctx_mem_sync" => {
            let ns = args.get("namespace").and_then(Value::as_str);
            let max_bytes = args
                .get("max_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(2048)
                .min(3200) as usize;
            if let Some(q) = args.get("query").and_then(Value::as_str) {
                match mem_search(&ws, q, ns, 10, max_bytes) {
                    Ok(entries) => text_result(&json!({ "entries": entries }).to_string()),
                    Err(e) => text_result(&format!("error: {e}")),
                }
            } else {
                let since_seq = args.get("since_seq").and_then(Value::as_u64).unwrap_or(0);
                match mem_sync(&ws, since_seq, ns, max_bytes) {
                    Ok((latest_seq, entries)) => text_result(
                        &json!({ "latest_seq": latest_seq, "entries": entries }).to_string(),
                    ),
                    Err(e) => text_result(&format!("error: {e}")),
                }
            }
        }
        _ => text_result("unknown tool"),
    }
}

pub fn compute_stats_json(ws: &Path) -> String {
    let path = ws.join("runs").join("metrics.jsonl");
    let Ok(raw) = fs::read_to_string(&path) else {
        return json!({
            "workspace": ws.display().to_string(),
            "total_runs": 0,
            "avg_saved_pct": 0.0,
            "total_bytes_saved": 0u64,
            "est_tokens_saved": 0u64,
            "avg_duration_ms": 0.0
        })
        .to_string();
    };
    let mut total_runs = 0u64;
    let mut sum_saved_pct = 0.0f64;
    let mut total_bytes_saved = 0u64;
    let mut sum_duration_ms = 0u128;
    for line in raw.lines() {
        if let Ok(m) = serde_json::from_str::<RunMetric>(line) {
            total_runs += 1;
            sum_saved_pct += m.saved_pct;
            sum_duration_ms += m.duration_ms;
            let baseline = (m.total_repo_bytes + m.raw_bytes) as u64;
            let sent = (m.refined_bytes + m.context_bytes) as u64;
            total_bytes_saved += baseline.saturating_sub(sent);
        }
    }
    let avg_saved_pct = if total_runs > 0 {
        sum_saved_pct / total_runs as f64
    } else {
        0.0
    };
    let avg_duration_ms = if total_runs > 0 {
        sum_duration_ms as f64 / total_runs as f64
    } else {
        0.0
    };
    json!({
        "workspace": ws.display().to_string(),
        "total_runs": total_runs,
        "avg_saved_pct": (avg_saved_pct * 100.0).round() / 100.0,
        "total_bytes_saved": total_bytes_saved,
        "est_tokens_saved": total_bytes_saved / 4,
        "avg_duration_ms": (avg_duration_ms * 100.0).round() / 100.0
    })
    .to_string()
}

pub fn format_prepare_compact(pkg: &PreparedPackage) -> String {
    let compact_index: Vec<Value> = pkg
        .index
        .iter()
        .take(8)
        .map(|e| {
            let syms: Vec<&str> = e.symbols.iter().take(5).map(String::as_str).collect();
            json!({
                "path": e.path,
                "bytes": e.bytes,
                "symbols": syms
            })
        })
        .collect();

    let mut payload = json!({
        "refined_prompt": pkg.refined_prompt,
        "placeholders": pkg.placeholders,
        "facts": pkg.facts,
        "total_repo_files": pkg.total_repo_files,
        "total_repo_bytes": pkg.total_repo_bytes,
        "saved_pct": (pkg.saved_pct * 100.0).round() / 100.0,
        "prefix_cache_hit_ratio": pkg.prefix_cache_hit_ratio,
        "index": compact_index
    });

    let mut out = serde_json::to_string(&payload).unwrap_or_default();
    if out.len() > 3400 {
        let minimal_index: Vec<Value> = pkg
            .index
            .iter()
            .take(5)
            .map(|e| {
                let syms: Vec<&str> = e.symbols.iter().take(2).map(String::as_str).collect();
                json!({ "path": e.path, "symbols": syms })
            })
            .collect();
        payload["index"] = Value::Array(minimal_index);
        out = serde_json::to_string(&payload).unwrap_or_default();
    }
    out
}

fn text_result(s: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": s }] })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn mcp_restore_logs_to_target_workspace_and_stats_reads_it() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let ws = std::env::temp_dir().join(format!("pctx_mcp_test_{nanos}"));
        let rules = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../rules");
        fs::create_dir_all(&ws).unwrap();

        let args = json!({
            "text": "token=@E1@",
            "placeholders": { "@E1@": "sk-1234567890" },
            "workspace": ws.display().to_string()
        });
        let res = dispatch_tool("pctx_restore", &args, &PathBuf::from("."), &rules);
        let txt = res["content"][0]["text"].as_str().unwrap();
        assert_eq!(txt, "token=sk-1234567890");
        assert!(ws.join("runs").join("metrics.jsonl").exists());

        let stats_res = dispatch_tool(
            "pctx_stats",
            &json!({ "workspace": ws.display().to_string() }),
            &PathBuf::from("."),
            &rules,
        );
        let stats: Value =
            serde_json::from_str(stats_res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(stats["total_runs"], 1);

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn tool_schemas_have_unique_names_for_both_profiles() {
        for profile in [McpProfile::Minimal, McpProfile::Full] {
            let tools = tool_schemas(profile);
            let arr = tools.as_array().expect("tool_schemas should return array");
            let mut seen = std::collections::HashSet::new();
            for tool in arr {
                let name = tool["name"].as_str().expect("tool must have name");
                assert!(
                    seen.insert(name.to_string()),
                    "duplicate tool '{name}' in {profile:?}"
                );
            }
            assert!(
                seen.contains("pctx_handoff"),
                "pctx_handoff must be present in {profile:?}"
            );
        }
    }
}
