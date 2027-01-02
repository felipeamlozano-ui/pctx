use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use pctx_browser::{CdpConfig, CdpTransport, Playbook, PlaybookRunner, WsCdpTransport};
use rusqlite::params;
use serde_json::{json, Value};

use crate::brain::hook::is_valid_project_root;
use crate::brain::store::{format_recall_compact, BrainStore, RecallKind, RememberInput};
use crate::context::{
    compile_workspace_handoff, expand_file, load_profile, log_restore_metric, prepare,
    record_session_turn, skeletonize_workspace_file, PreparedPackage,
};
use crate::core::graph::{
    query_workspace_callees, query_workspace_callers, query_workspace_graph,
    query_workspace_impact, query_workspace_tests_for,
};
use crate::core::math::TurnTelemetry;
use crate::core::memory::{mem_current_epoch, mem_put, mem_search, mem_sync};
use crate::core::packer::log_fold::LogEntropyFolder;
use crate::policy::Policy;
use crate::stages::restore::RestoreStage;
use crate::swarm::slicer::{slice_context, SliceRequest, WorkerRole};
use crate::types::{Ctx, Intent, Result, RunMetric, TaskKind};
use crate::vault::ops::{
    append_checkpoint_atomic, board_for_role, brief_for_role_with_graphify, recall_vault,
    skill_get, skill_match_for_project, update_task_atomic,
};
use crate::vault::sessions::{
    init_session, publish_worker_result, read_orchestrator, resolve_session_dir, DagTask,
    SessionFact, TaskStatus, WorkerResult,
};
use crate::vault::{resolve_project, resolve_project_graphify, resolve_vault_dir};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpProfile {
    Minimal,
    Full,
    V4,
}

impl McpProfile {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "full" => Self::Full,
            "v4" => Self::V4,
            _ => Self::Minimal,
        }
    }
}

pub fn run_stdio_server(default_workspace: PathBuf, rules_dir: PathBuf) -> Result<()> {
    run_stdio_server_with_profile(default_workspace, rules_dir, McpProfile::V4)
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
    if profile == McpProfile::V4 {
        let s = json!({"type":"string"});
        let i = json!({"type":"integer"});
        let b = json!({"type":"boolean"});
        return json!([
            {"name":"pctx_code","description":"Recall,skeleton,expand,graph.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["recall","skeleton","expand","callers","callees","impact","tests"]},"workspace":s,"query":s,"target":s,"path":s,"start_line":i,"max_lines":i},"required":["action"]}},
            {"name":"pctx_swarm","description":"Swarm & blackboard.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["plan","slice","publish","sync","merge","status"]},"workspace":s,"key":s,"value":s,"since_seq":i,"namespace":s},"required":["action"]}},
            {"name":"pctx_browser","description":"DOM inspect,playbook,recipe,audit.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["inspect","run_playbook","run_recipe","save_recipe","audit_visual"]},"workspace":s,"url":s,"cdp_url":s,"out_dir":s,"playbook":{"type":"object"},"recipe":s,"max_tokens":i},"required":["action"]}},
            {"name":"pctx_vault","description":"Board,tasks,brief,checkpoint,remember.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["board","task_update","brief","checkpoint","remember"]},"workspace":s,"role":s,"task_id":s,"done":b,"summary":s},"required":["action","workspace"]}},
            {"name":"pctx_skill","description":"List/match/get skill (lazy).","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["list","match","get"]},"workspace":s,"prompt":s,"id":s,"ref":s,"full":b},"required":["action"]}},
            {"name":"pctx_handoff","description":"Health(N*) & handoff.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["health","compile"]},"workspace":s,"next_step":s,"max_tokens":i,"t_used":i}}},
            {"name":"pctx_log","description":"Fold log / diff summary.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["fold","diff_summary"]},"text":s,"passed":b},"required":["action","text"]}},
            {"name":"pctx_policy","description":"Policy status/explain.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["status","explain"]},"workspace":s},"required":["action"]}}
        ]);
    }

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
                    Ok(hits) => {
                        text_result(&serde_json::to_string_pretty(&hits).unwrap_or_default())
                    }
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
                                out.push_str(&format!(
                                    "[{}] {} — {}\n",
                                    h.scope, h.doc_path, h.summary
                                ));
                            }
                        }
                        text_result(&out)
                    }
                    Err(e) => text_result(&format!("error: {e}")),
                }
            }
        }
        "pctx_skill_match" => {
            let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("");
            let k = args.get("k").and_then(Value::as_u64).unwrap_or(3) as usize;
            let full = args.get("full").and_then(Value::as_bool).unwrap_or(false);
            let builtin_hits = crate::skills::match_builtin_skills(prompt);
            let ws_res = require_valid_workspace(args);
            let builtin_ids: std::collections::HashSet<String> = builtin_hits
                .iter()
                .map(|b| b.id.to_ascii_lowercase())
                .collect();
            let vault_hits = match ws_res {
                Ok(ref ws) => {
                    let vdir = resolve_vault_dir(None);
                    let project =
                        resolve_project(&vdir, ws, args.get("project").and_then(Value::as_str));
                    BrainStore::open_readonly(ws)
                        .and_then(|s| {
                            skill_match_for_project(
                                s.conn(),
                                &vdir,
                                prompt,
                                Some(&project),
                                k,
                                full,
                            )
                        })
                        .ok()
                        .map(|hits| {
                            hits.into_iter()
                                .filter(|h| !builtin_ids.contains(&h.skill_id.to_ascii_lowercase()))
                                .collect::<Vec<_>>()
                        })
                }
                Err(_) => None,
            };
            if !builtin_hits.is_empty() && vault_hits.as_ref().is_none_or(|v| v.is_empty()) {
                return text_result(
                    &serde_json::to_string_pretty(&json!({
                        "builtin": builtin_hits,
                        "vault": []
                    }))
                    .unwrap_or_default(),
                );
            }
            match (ws_res, vault_hits) {
                (_, Some(hits)) if builtin_hits.is_empty() => {
                    text_result(&serde_json::to_string_pretty(&hits).unwrap_or_default())
                }
                (_, Some(hits)) => text_result(
                    &serde_json::to_string_pretty(&json!({
                        "builtin": builtin_hits,
                        "vault": hits
                    }))
                    .unwrap_or_default(),
                ),
                (Err(msg), None) => text_result(&msg),
                (Ok(_), None) => text_result(
                    &serde_json::to_string_pretty(&json!({
                        "builtin": builtin_hits,
                        "vault": []
                    }))
                    .unwrap_or_default(),
                ),
            }
        }
        "pctx_skill_get" => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("");
            let ref_name = args.get("ref").and_then(Value::as_str);
            if let Some(skill) = crate::skills::find_builtin_skill(id) {
                if let Some(rname) = ref_name.filter(|s| !s.trim().is_empty()) {
                    return match crate::skills::find_builtin_reference(skill.id, rname) {
                        Some(r) => text_result(r.content),
                        None => text_result(&format!(
                            "error: reference '{rname}' not found in skill '{}'",
                            skill.id
                        )),
                    };
                }
                return text_result(skill.skill_md);
            }
            let ws = match require_valid_workspace(args) {
                Ok(p) => p,
                Err(msg) => return text_result(&msg),
            };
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
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            if action.eq_ignore_ascii_case("health") {
                if args.get("t_used").is_some() {
                    return dispatch_tool("pctx_session_tick", args, default_ws, rules_dir);
                }
                return text_result(&compute_stats_json(&ws));
            }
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
        "pctx_code" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "recall" => dispatch_tool("pctx_recall", args, default_ws, rules_dir),
                "expand" => dispatch_tool("pctx_expand", args, default_ws, rules_dir),
                "skeleton" => {
                    let path = args
                        .get("path")
                        .or_else(|| args.get("target"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    match skeletonize_workspace_file(&ws, path) {
                        Ok(skel) => text_result(&skel),
                        Err(e) => text_result(&format!("error: {e}")),
                    }
                }
                "callers" => {
                    let target = args
                        .get("target")
                        .or_else(|| args.get("query"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
                    match query_workspace_callers(&ws, target, limit) {
                        Ok(edges) => {
                            text_result(&serde_json::to_string_pretty(&edges).unwrap_or_default())
                        }
                        Err(e) => text_result(&format!("error: {e}")),
                    }
                }
                "callees" => {
                    let target = args
                        .get("target")
                        .or_else(|| args.get("query"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
                    match query_workspace_callees(&ws, target, limit) {
                        Ok(edges) => {
                            text_result(&serde_json::to_string_pretty(&edges).unwrap_or_default())
                        }
                        Err(e) => text_result(&format!("error: {e}")),
                    }
                }
                "impact" => {
                    let target = args
                        .get("target")
                        .or_else(|| args.get("query"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let depth = args.get("depth").and_then(Value::as_u64).unwrap_or(3) as usize;
                    match query_workspace_impact(&ws, target, depth) {
                        Ok(edges) => {
                            text_result(&serde_json::to_string_pretty(&edges).unwrap_or_default())
                        }
                        Err(e) => text_result(&format!("error: {e}")),
                    }
                }
                "tests" => {
                    let target = args
                        .get("target")
                        .or_else(|| args.get("query"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    match query_workspace_tests_for(&ws, target) {
                        Ok(tests) => {
                            text_result(&serde_json::to_string_pretty(&tests).unwrap_or_default())
                        }
                        Err(e) => text_result(&format!("error: {e}")),
                    }
                }
                _ => text_result(&format!("error: unknown pctx_code action '{action}'")),
            }
        }
        "pctx_swarm" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "plan" => {
                    let Some(session_id) = args
                        .get("session_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        return text_result("error: pctx_swarm plan requires 'session_id'");
                    };
                    let Some(raw_tasks) = args.get("tasks").and_then(Value::as_array) else {
                        return text_result("error: pctx_swarm plan requires 'tasks' array");
                    };
                    let mut tasks = Vec::with_capacity(raw_tasks.len());
                    for item in raw_tasks {
                        if let Ok(t) = serde_json::from_value::<DagTask>(item.clone()) {
                            tasks.push(t);
                            continue;
                        }
                        let Some(id) = item
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        else {
                            return text_result("error: each task in 'tasks' requires an 'id'");
                        };
                        let role = item
                            .get("role")
                            .and_then(Value::as_str)
                            .unwrap_or("generic")
                            .to_string();
                        let depends_on = json_str_vec(item.get("depends_on"));
                        let status = item
                            .get("status")
                            .and_then(|v| serde_json::from_value::<TaskStatus>(v.clone()).ok())
                            .unwrap_or(if depends_on.is_empty() {
                                TaskStatus::Ready
                            } else {
                                TaskStatus::Pending
                            });
                        let owner = item
                            .get("owner")
                            .and_then(Value::as_str)
                            .map(ToString::to_string);
                        tasks.push(DagTask {
                            id: id.to_string(),
                            role,
                            depends_on,
                            status,
                            owner,
                        });
                    }
                    let vdir = resolve_vault_dir(None);
                    let vault_opt = vdir.exists().then_some(vdir.as_path());
                    let project =
                        resolve_project(&vdir, &ws, args.get("project").and_then(Value::as_str));
                    let tasks_count = tasks.len();
                    match init_session(vault_opt, &project, &ws, session_id, tasks) {
                        Ok(layout) => text_result(
                            &json!({
                                "ok": true,
                                "action": "plan",
                                "workspace": ws.display().to_string(),
                                "session_id": session_id,
                                "project": project,
                                "session_dir": layout.session_dir.display().to_string(),
                                "orchestrator_path": layout.orchestrator_path.display().to_string(),
                                "shared_facts_path": layout.shared_facts_path.display().to_string(),
                                "tasks_count": tasks_count
                            })
                            .to_string(),
                        ),
                        Err(e) => text_result(&format!("error: {e}")),
                    }
                }
                "slice" => {
                    let policy_budget = Policy::load_for_workspace(&ws)
                        .budgets
                        .context_slice_max_tokens;
                    let budget_tokens = args
                        .get("budget_tokens")
                        .and_then(Value::as_u64)
                        .map(|v| v as usize)
                        .filter(|&v| v > 0)
                        .unwrap_or(policy_budget);
                    let req = SliceRequest {
                        worker_id: args
                            .get("worker_id")
                            .and_then(Value::as_str)
                            .unwrap_or("worker")
                            .to_string(),
                        role: args
                            .get("role")
                            .and_then(Value::as_str)
                            .map(WorkerRole::from_str_lossy)
                            .unwrap_or_default(),
                        seeds: json_str_vec(args.get("seeds")),
                        shared_prefix_paths: json_str_vec(args.get("shared_prefix_paths")),
                        depth: args.get("depth").and_then(Value::as_u64).unwrap_or(1) as usize,
                        budget_tokens,
                        worker_last_seq: args
                            .get("worker_last_seq")
                            .or_else(|| args.get("since_seq"))
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                        fact_namespace: args
                            .get("fact_namespace")
                            .or_else(|| args.get("namespace"))
                            .and_then(Value::as_str)
                            .map(ToString::to_string),
                    };
                    match slice_context(&ws, &req) {
                        Ok(resp) => text_result(&serde_json::to_string(&resp).unwrap_or_default()),
                        Err(e) => text_result(&format!("error: {e}")),
                    }
                }
                "publish" => {
                    let default_agent = args
                        .get("agent_id")
                        .or_else(|| args.get("owner"))
                        .and_then(Value::as_str)
                        .unwrap_or("worker");
                    let default_ns = args
                        .get("namespace")
                        .and_then(Value::as_str)
                        .unwrap_or("shared");
                    let default_ttl = args.get("ttl_turns").and_then(Value::as_u64);

                    let mut published_facts: Vec<SessionFact> = Vec::new();
                    let mut seqs: Vec<u64> = Vec::new();

                    if let Some(arr) = args.get("facts").and_then(Value::as_array) {
                        for item in arr {
                            let ns = item
                                .get("namespace")
                                .and_then(Value::as_str)
                                .unwrap_or(default_ns);
                            let key = item.get("key").and_then(Value::as_str).unwrap_or("");
                            let value = item.get("value").and_then(Value::as_str).unwrap_or("");
                            let author = item
                                .get("author")
                                .or_else(|| item.get("agent_id"))
                                .and_then(Value::as_str)
                                .unwrap_or(default_agent);
                            let ttl = item
                                .get("ttl_turns")
                                .and_then(Value::as_u64)
                                .or(default_ttl);
                            match mem_put(&ws, author, ns, key, value, ttl) {
                                Ok(seq) => {
                                    seqs.push(seq);
                                    published_facts.push(SessionFact {
                                        seq,
                                        namespace: ns.to_string(),
                                        key: key.to_string(),
                                        value: value.to_string(),
                                        author: author.to_string(),
                                    });
                                }
                                Err(e) => return text_result(&format!("error: {e}")),
                            }
                        }
                    }

                    if let (Some(key), Some(value)) = (
                        args.get("key")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty()),
                        args.get("value").and_then(Value::as_str),
                    ) {
                        match mem_put(&ws, default_agent, default_ns, key, value, default_ttl) {
                            Ok(seq) => {
                                seqs.push(seq);
                                published_facts.push(SessionFact {
                                    seq,
                                    namespace: default_ns.to_string(),
                                    key: key.to_string(),
                                    value: value.to_string(),
                                    author: default_agent.to_string(),
                                });
                            }
                            Err(e) => return text_result(&format!("error: {e}")),
                        }
                    }

                    let session_id = args
                        .get("session_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let task_id = args
                        .get("task_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());

                    if let (Some(session_id), Some(task_id)) = (session_id, task_id) {
                        let vdir = resolve_vault_dir(None);
                        let vault_opt = vdir.exists().then_some(vdir.as_path());
                        let project = resolve_project(
                            &vdir,
                            &ws,
                            args.get("project").and_then(Value::as_str),
                        );
                        let session_dir = resolve_session_dir(vault_opt, &project, &ws, session_id);
                        let result = WorkerResult {
                            task_id: task_id.to_string(),
                            role: args
                                .get("role")
                                .and_then(Value::as_str)
                                .unwrap_or("generic")
                                .to_string(),
                            owner: default_agent.to_string(),
                            assigned_slice: args
                                .get("assigned_slice")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            summary: args
                                .get("summary")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            facts: published_facts.clone(),
                        };
                        match publish_worker_result(&session_dir, &result) {
                            Ok(fm) => text_result(
                                &json!({
                                    "ok": true,
                                    "action": "publish",
                                    "session_id": session_id,
                                    "task_id": task_id,
                                    "seq": seqs.last().copied(),
                                    "seqs": seqs,
                                    "facts_count": published_facts.len(),
                                    "tasks": fm.tasks
                                })
                                .to_string(),
                            ),
                            Err(e) => text_result(&format!("error: {e}")),
                        }
                    } else {
                        text_result(
                            &json!({
                                "ok": true,
                                "action": "publish",
                                "seq": seqs.last().copied(),
                                "seqs": seqs,
                                "facts_count": published_facts.len()
                            })
                            .to_string(),
                        )
                    }
                }
                "sync" => {
                    let ns = args.get("namespace").and_then(Value::as_str);
                    let max_bytes = args
                        .get("max_bytes")
                        .and_then(Value::as_u64)
                        .unwrap_or(2048)
                        .min(3200) as usize;
                    let epoch = mem_current_epoch(&ws).unwrap_or(0);
                    if let Some(q) = args.get("query").and_then(Value::as_str) {
                        match mem_search(&ws, q, ns, 10, max_bytes) {
                            Ok(entries) => text_result(
                                &json!({
                                    "ok": true,
                                    "action": "sync",
                                    "epoch": epoch,
                                    "entries": entries
                                })
                                .to_string(),
                            ),
                            Err(e) => text_result(&format!("error: {e}")),
                        }
                    } else {
                        let since_seq = args.get("since_seq").and_then(Value::as_u64).unwrap_or(0);
                        match mem_sync(&ws, since_seq, ns, max_bytes) {
                            Ok((latest_seq, entries)) => text_result(
                                &json!({
                                    "ok": true,
                                    "action": "sync",
                                    "epoch": epoch,
                                    "latest_seq": latest_seq,
                                    "entries": entries
                                })
                                .to_string(),
                            ),
                            Err(e) => text_result(&format!("error: {e}")),
                        }
                    }
                }
                "status" => {
                    let epoch = mem_current_epoch(&ws).unwrap_or(0);
                    if let Some(session_id) = args
                        .get("session_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let vdir = resolve_vault_dir(None);
                        let vault_opt = vdir.exists().then_some(vdir.as_path());
                        let project = resolve_project(
                            &vdir,
                            &ws,
                            args.get("project").and_then(Value::as_str),
                        );
                        let session_dir = resolve_session_dir(vault_opt, &project, &ws, session_id);
                        match read_orchestrator(&session_dir) {
                            Ok((fm, body)) => text_result(
                                &json!({
                                    "ok": true,
                                    "action": "status",
                                    "workspace": ws.display().to_string(),
                                    "session_id": fm.session_id,
                                    "project": fm.project,
                                    "epoch": epoch,
                                    "tasks": fm.tasks,
                                    "body": body
                                })
                                .to_string(),
                            ),
                            Err(e) => text_result(&format!("error: {e}")),
                        }
                    } else {
                        text_result(
                            &json!({
                                "ok": true,
                                "action": "status",
                                "workspace": ws.display().to_string(),
                                "epoch": epoch,
                                "status": "ready"
                            })
                            .to_string(),
                        )
                    }
                }
                "merge" => {
                    let epoch = mem_current_epoch(&ws).unwrap_or(0);
                    text_result(
                        &json!({
                            "ok": true,
                            "action": "merge",
                            "workspace": ws.display().to_string(),
                            "epoch": epoch,
                            "status": "ready",
                            "note": "Use pctx_swarm plan/slice/publish/sync/status for session DAG and redb coordination; daemon swarm runner binds merge."
                        })
                        .to_string(),
                    )
                }
                _ => text_result(&format!("error: unknown pctx_swarm action '{action}'")),
            }
        }
        "pctx_browser" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "audit_visual" => {
                    let Some(url) = args
                        .get("url")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        return text_result("error: pctx_browser audit_visual requires 'url'");
                    };
                    let out_dir = args
                        .get("out_dir")
                        .and_then(Value::as_str)
                        .map(PathBuf::from)
                        .unwrap_or_else(|| ws.join(".pctx").join("captures"));
                    let cdp_url = args
                        .get("cdp_url")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| CdpConfig::from_env().cdp_url);
                    let viewports = pctx_browser::AuditViewport::defaults();
                    match pctx_browser::run_visual_audit(&cdp_url, url, &out_dir, &viewports) {
                        Ok(report) => {
                            text_result(&serde_json::to_string_pretty(&report).unwrap_or_default())
                        }
                        Err(e) => {
                            text_result(&format!("error: pctx_browser audit_visual failed: {e}"))
                        }
                    }
                }
                "save_recipe" => {
                    let Some(name) = args
                        .get("recipe")
                        .or_else(|| args.get("name"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        return text_result(
                            "error: pctx_browser save_recipe requires 'recipe' (or 'name')",
                        );
                    };
                    let url_pattern = args
                        .get("url_pattern")
                        .or_else(|| args.get("url"))
                        .and_then(Value::as_str)
                        .unwrap_or("*");
                    let steps_json = if let Some(steps) = args.get("steps") {
                        serde_json::to_string(steps).unwrap_or_else(|_| "[]".to_string())
                    } else if let Some(s) = args.get("steps_json").and_then(Value::as_str) {
                        s.to_string()
                    } else {
                        "[]".to_string()
                    };
                    let fallbacks_json = if let Some(fb) = args.get("fallbacks") {
                        serde_json::to_string(fb).unwrap_or_else(|_| "[]".to_string())
                    } else if let Some(s) = args.get("fallbacks_json").and_then(Value::as_str) {
                        s.to_string()
                    } else {
                        "[]".to_string()
                    };
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs() as i64;
                    match BrainStore::open(&ws).and_then(|s| {
                        s.conn()
                            .execute(
                                "INSERT INTO browser_recipes (name, url_pattern, steps_json, fallbacks_json, last_used_at)
                                 VALUES (?1, ?2, ?3, ?4, ?5)
                                 ON CONFLICT(name) DO UPDATE SET
                                     url_pattern = excluded.url_pattern,
                                     steps_json = excluded.steps_json,
                                     fallbacks_json = excluded.fallbacks_json,
                                     last_used_at = excluded.last_used_at",
                                params![name, url_pattern, steps_json, fallbacks_json, now],
                            )
                            .map_err(|e| crate::types::PctxError::Config(format!("save_recipe failed: {e}")))?;
                        Ok(())
                    }) {
                        Ok(()) => {
                            let steps_val: Value =
                                serde_json::from_str(&steps_json).unwrap_or_else(|_| json!([]));
                            let fallbacks_val: Value =
                                serde_json::from_str(&fallbacks_json).unwrap_or_else(|_| json!([]));
                            text_result(
                                &json!({
                                    "ok": true,
                                    "action": "save_recipe",
                                    "workspace": ws.display().to_string(),
                                    "name": name,
                                    "url_pattern": url_pattern,
                                    "steps": steps_val,
                                    "fallbacks": fallbacks_val,
                                    "last_used_at": now,
                                    "db_path": ws.join(".pctx").join("brain.db").display().to_string()
                                })
                                .to_string(),
                            )
                        }
                        Err(e) => text_result(&format!("error: {e}")),
                    }
                }
                "run_recipe" => {
                    let Some(name) = args
                        .get("recipe")
                        .or_else(|| args.get("name"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        return text_result(
                            "error: pctx_browser run_recipe requires 'recipe' (or 'name')",
                        );
                    };
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs() as i64;
                    match BrainStore::open(&ws).and_then(|s| {
                        type BrowserRecipeRow =
                            (String, String, String, String, i64, i64, Option<i64>);
                        let row: std::result::Result<BrowserRecipeRow, rusqlite::Error> = s
                            .conn()
                            .query_row(
                            "SELECT name, url_pattern, steps_json, fallbacks_json, success_count, fail_count, last_used_at
                             FROM browser_recipes
                             WHERE name = ?1",
                            params![name],
                            |r| {
                                Ok((
                                    r.get(0)?,
                                    r.get(1)?,
                                    r.get(2)?,
                                    r.get(3)?,
                                    r.get(4)?,
                                    r.get(5)?,
                                    r.get(6)?,
                                ))
                            },
                        );
                        match row {
                            Ok(rec) => {
                                let _ = s.conn().execute(
                                    "UPDATE browser_recipes SET last_used_at = ?2 WHERE name = ?1",
                                    params![name, now],
                                );
                                Ok(Some(rec))
                            }
                            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                            Err(e) => Err(crate::types::PctxError::Config(format!(
                                "run_recipe query failed: {e}"
                            ))),
                        }
                    }) {
                        Ok(Some((
                            rname,
                            url_pattern,
                            steps_json,
                            fallbacks_json,
                            success_count,
                            fail_count,
                            _prev_used,
                        ))) => {
                            let steps_val: Value =
                                serde_json::from_str(&steps_json).unwrap_or_else(|_| json!([]));
                            let fallbacks_val: Value =
                                serde_json::from_str(&fallbacks_json).unwrap_or_else(|_| json!([]));
                            text_result(
                                &json!({
                                    "ok": true,
                                    "action": "run_recipe",
                                    "workspace": ws.display().to_string(),
                                    "name": rname,
                                    "url_pattern": url_pattern,
                                    "steps": steps_val,
                                    "fallbacks": fallbacks_val,
                                    "success_count": success_count,
                                    "fail_count": fail_count,
                                    "last_used_at": now,
                                    "status": "no_cdp_endpoint",
                                    "note": "Recipe loaded from SQLite browser_recipes; attach a live CDP endpoint to execute steps."
                                })
                                .to_string(),
                            )
                        }
                        Ok(None) => {
                            text_result(&format!("error: browser recipe '{name}' not found"))
                        }
                        Err(e) => text_result(&format!("error: {e}")),
                    }
                }
                "inspect" => {
                    let mut cfg = CdpConfig::from_env();
                    if let Some(cdp_url) = args
                        .get("cdp_url")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        cfg.cdp_url = cdp_url.to_string();
                    }
                    let max_tokens = args
                        .get("max_tokens")
                        .and_then(Value::as_u64)
                        .map(|n| n as usize)
                        .unwrap_or_else(|| {
                            Policy::load_for_workspace(&ws)
                                .budgets
                                .browser_snapshot_max_tokens
                        });
                    let mut transport = match WsCdpTransport::from_config(&cfg) {
                        Ok(t) => t,
                        Err(err) => {
                            return text_result(
                                &json!({
                                    "ok": false,
                                    "status": "cdp_unavailable",
                                    "cdp_url": cfg.cdp_url,
                                    "error": err.to_string()
                                })
                                .to_string(),
                            );
                        }
                    };
                    if let Some(url) = args
                        .get("url")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if let Err(err) = transport.navigate(url) {
                            return text_result(
                                &json!({
                                    "ok": false,
                                    "status": "cdp_error",
                                    "cdp_url": cfg.cdp_url,
                                    "error": err.to_string()
                                })
                                .to_string(),
                            );
                        }
                    }
                    let nodes = match transport.get_ax_tree() {
                        Ok(n) => n,
                        Err(err) => {
                            return text_result(
                                &json!({
                                    "ok": false,
                                    "status": "cdp_error",
                                    "cdp_url": cfg.cdp_url,
                                    "error": err.to_string()
                                })
                                .to_string(),
                            );
                        }
                    };
                    let url = transport.current_url();
                    let title = transport.current_title();
                    let snapshot = pctx_browser::pruner::prune_ax_tree(
                        &nodes,
                        url.as_deref(),
                        title.as_deref(),
                        max_tokens,
                    );
                    text_result(
                        &json!({
                            "ok": true,
                            "action": "inspect",
                            "cdp_url": cfg.cdp_url,
                            "snapshot": snapshot
                        })
                        .to_string(),
                    )
                }
                "run_playbook" => {
                    let playbook_val = if let Some(pb) = args.get("playbook") {
                        pb.clone()
                    } else if args.get("steps").is_some() {
                        args.clone()
                    } else {
                        return text_result(
                            &json!({
                                "ok": false,
                                "status": "invalid_playbook",
                                "error": "pctx_browser run_playbook requires a 'playbook' object with 'name' and 'steps'"
                            })
                            .to_string(),
                        );
                    };
                    let playbook: Playbook = match serde_json::from_value(playbook_val) {
                        Ok(pb) => pb,
                        Err(err) => {
                            return text_result(
                                &json!({
                                    "ok": false,
                                    "status": "invalid_playbook",
                                    "error": err.to_string()
                                })
                                .to_string(),
                            );
                        }
                    };
                    let mut cfg = CdpConfig::from_env();
                    if let Some(cdp_url) = args
                        .get("cdp_url")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        cfg.cdp_url = cdp_url.to_string();
                    }
                    let max_tokens = args
                        .get("max_tokens")
                        .and_then(Value::as_u64)
                        .map(|n| n as usize)
                        .unwrap_or_else(|| {
                            Policy::load_for_workspace(&ws)
                                .budgets
                                .browser_snapshot_max_tokens
                        });
                    let mut transport = match WsCdpTransport::from_config(&cfg) {
                        Ok(t) => t,
                        Err(err) => {
                            return text_result(
                                &json!({
                                    "ok": false,
                                    "status": "cdp_unavailable",
                                    "cdp_url": cfg.cdp_url,
                                    "error": err.to_string()
                                })
                                .to_string(),
                            );
                        }
                    };
                    let runner = PlaybookRunner::default();
                    let result = runner.execute(&mut transport, &playbook, max_tokens);
                    text_result(&serde_json::to_string(&result).unwrap_or_else(|e| {
                        json!({
                            "ok": false,
                            "status": "serialization_error",
                            "error": e.to_string()
                        })
                        .to_string()
                    }))
                }
                _ => text_result(&format!("error: unknown pctx_browser action '{action}'")),
            }
        }
        "pctx_vault" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "board" => dispatch_tool("pctx_board", args, default_ws, rules_dir),
                "task_update" => dispatch_tool("pctx_task_update", args, default_ws, rules_dir),
                "remember" => dispatch_tool("pctx_remember", args, default_ws, rules_dir),
                "brief" => {
                    let ws = match require_valid_workspace(args) {
                        Ok(p) => p,
                        Err(msg) => return text_result(&msg),
                    };
                    let role = args
                        .get("role")
                        .and_then(Value::as_str)
                        .unwrap_or("default");
                    let budget = args.get("budget").and_then(Value::as_u64).unwrap_or(350) as usize;
                    let vdir = resolve_vault_dir(None);
                    let project =
                        resolve_project(&vdir, &ws, args.get("project").and_then(Value::as_str));
                    let graphify = resolve_project_graphify(&vdir, &project);
                    match BrainStore::open_readonly(&ws).and_then(|s| {
                        brief_for_role_with_graphify(
                            s.conn(),
                            &project,
                            role,
                            budget,
                            graphify.as_ref(),
                        )
                    }) {
                        Ok(out) => text_result(&out),
                        Err(e) => text_result(&format!("error: {e}")),
                    }
                }
                "checkpoint" => {
                    let ws = match require_valid_workspace(args) {
                        Ok(p) => p,
                        Err(msg) => return text_result(&msg),
                    };
                    let role = args
                        .get("role")
                        .and_then(Value::as_str)
                        .unwrap_or("default");
                    let summary = args
                        .get("summary")
                        .and_then(Value::as_str)
                        .unwrap_or("Checkpoint via MCP");
                    let next_step = args.get("next_step").and_then(Value::as_str);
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
                            next_step,
                        )
                    }) {
                        Ok(path) => text_result(
                            &json!({ "ok": true, "handoff_path": path.to_string_lossy() })
                                .to_string(),
                        ),
                        Err(e) => text_result(&format!("error: {e}")),
                    }
                }
                _ => text_result(&format!("error: unknown pctx_vault action '{action}'")),
            }
        }
        "pctx_skill" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "list" => {
                    let builtins = crate::skills::builtin_skill_metadata();
                    let builtin_ids: std::collections::HashSet<String> =
                        builtins.iter().map(|b| b.id.to_ascii_lowercase()).collect();
                    let mut items: Vec<Value> = builtins
                        .into_iter()
                        .map(|b| {
                            json!({
                                "id": b.id,
                                "description": b.description,
                                "triggers": b.triggers,
                                "references": b.references,
                                "source": "builtin",
                                "load_cli": b.load_cli,
                                "load_mcp": b.load_mcp
                            })
                        })
                        .collect();
                    if let Ok(ws) = require_valid_workspace(args) {
                        if let Ok(store) = BrainStore::open_readonly(&ws) {
                            if let Ok(vskills) = crate::vault::ops::skill_list(store.conn()) {
                                let mut seen = builtin_ids;
                                for vs in vskills {
                                    let key = vs.id.to_ascii_lowercase();
                                    if seen.insert(key) {
                                        items.push(json!({
                                            "id": vs.id,
                                            "description": vs.description,
                                            "triggers": vs.triggers,
                                            "doc_path": vs.doc_path,
                                            "source": vs.source,
                                            "load_mcp": format!(r#"pctx_skill(action="get", id="{}", workspace="...")"#, vs.id)
                                        }));
                                    }
                                }
                            }
                        }
                    }
                    text_result(&serde_json::to_string_pretty(&items).unwrap_or_default())
                }
                "match" => dispatch_tool("pctx_skill_match", args, default_ws, rules_dir),
                "get" => dispatch_tool("pctx_skill_get", args, default_ws, rules_dir),
                _ => text_result(&format!("error: unknown pctx_skill action '{action}'")),
            }
        }
        "pctx_log" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            let text = args.get("text").and_then(Value::as_str).unwrap_or("");
            match action {
                "fold" => {
                    let passed = args.get("passed").and_then(Value::as_bool).unwrap_or(false);
                    let max_lines =
                        args.get("max_lines").and_then(Value::as_u64).unwrap_or(40) as usize;
                    let folded = if passed {
                        LogEntropyFolder::fold_build_log(0, text, true)
                    } else {
                        LogEntropyFolder::fold_repetitive_lines(text)
                    };
                    let lines: Vec<&str> = folded.lines().collect();
                    if lines.len() > max_lines && max_lines >= 2 {
                        let head = max_lines / 2;
                        let tail = max_lines - head;
                        let mut out = lines[..head].join("\n");
                        out.push_str(&format!(
                            "\n[... omitted {} lines ...]\n",
                            lines.len() - max_lines
                        ));
                        out.push_str(&lines[lines.len() - tail..].join("\n"));
                        text_result(&out)
                    } else {
                        text_result(&folded)
                    }
                }
                "diff_summary" => {
                    let mut files: Vec<String> = Vec::new();
                    let mut added = 0usize;
                    let mut removed = 0usize;
                    for line in text.lines() {
                        if let Some(rest) = line.strip_prefix("+++ b/") {
                            files.push(rest.to_string());
                        } else if line.starts_with('+') && !line.starts_with("+++") {
                            added += 1;
                        } else if line.starts_with('-') && !line.starts_with("---") {
                            removed += 1;
                        }
                    }
                    text_result(
                        &json!({
                            "files_changed": files.len(),
                            "files": files,
                            "lines_added": added,
                            "lines_removed": removed
                        })
                        .to_string(),
                    )
                }
                _ => text_result(&format!("error: unknown pctx_log action '{action}'")),
            }
        }
        "pctx_policy" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("status");
            let policy = Policy::load_for_workspace(&ws);
            match action {
                "status" => text_result(&serde_json::to_string_pretty(&policy).unwrap_or_default()),
                "explain" => text_result(&policy.explain()),
                _ => text_result(&format!("error: unknown pctx_policy action '{action}'")),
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

fn json_str_vec(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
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

    #[test]
    fn v4_profile_has_exactly_8_unique_tools_and_shrinks_schema_at_least_50_pct() {
        assert_eq!(McpProfile::parse("v4"), McpProfile::V4);
        let v4 = tool_schemas(McpProfile::V4);
        let full = tool_schemas(McpProfile::Full);
        let arr = v4.as_array().expect("v4 tool_schemas should be array");
        assert_eq!(
            arr.len(),
            8,
            "V4 profile must expose exactly 8 polymorphic tools"
        );

        let expected: std::collections::HashSet<&str> = [
            "pctx_code",
            "pctx_swarm",
            "pctx_browser",
            "pctx_vault",
            "pctx_skill",
            "pctx_handoff",
            "pctx_log",
            "pctx_policy",
        ]
        .into_iter()
        .collect();
        let mut seen = std::collections::HashSet::new();
        for tool in arr {
            let name = tool["name"].as_str().expect("tool must have name");
            assert!(seen.insert(name), "duplicate tool '{name}' in V4");
            assert!(expected.contains(name), "unexpected tool '{name}' in V4");
        }
        assert_eq!(seen.len(), 8);

        let v4_bytes = serde_json::to_string(&v4).unwrap().len();
        let full_bytes = serde_json::to_string(&full).unwrap().len();
        let saved_pct = (1.0 - (v4_bytes as f64 / full_bytes as f64)) * 100.0;
        println!(
            "MCP schema bytes: V4={v4_bytes} B vs Full={full_bytes} B ({saved_pct:.1}% smaller)"
        );
        assert!(
            v4_bytes * 2 <= full_bytes,
            "expected V4 schema ({v4_bytes} B) to be >=50% smaller than Full ({full_bytes} B)"
        );
    }

    #[test]
    fn v4_dispatch_smoke_policy_log_browser_swarm_and_skeleton() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let ws = std::env::temp_dir().join(format!("pctx_v4_mcp_{nanos}"));
        let rules = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../rules");
        fs::create_dir_all(ws.join("src")).unwrap();
        fs::write(
            ws.join("src/lib.rs"),
            "pub fn hello() -> i32 {\n    42\n}\n",
        )
        .unwrap();

        let pol = dispatch_tool(
            "pctx_policy",
            &json!({ "action": "status", "workspace": ws.display().to_string() }),
            &ws,
            &rules,
        );
        let pol_json: Value =
            serde_json::from_str(pol["content"][0]["text"].as_str().unwrap()).unwrap();
        assert!(pol_json.get("preset").is_some());

        let pol_ex = dispatch_tool(
            "pctx_policy",
            &json!({ "action": "explain", "workspace": ws.display().to_string() }),
            &ws,
            &rules,
        );
        assert!(pol_ex["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("preset"));

        let diff = dispatch_tool(
            "pctx_log",
            &json!({
                "action": "diff_summary",
                "text": "+++ b/src/lib.rs\n+pub fn a() {}\n-pub fn b() {}\n"
            }),
            &ws,
            &rules,
        );
        let diff_json: Value =
            serde_json::from_str(diff["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(diff_json["files_changed"], 1);
        assert_eq!(diff_json["lines_added"], 1);
        assert_eq!(diff_json["lines_removed"], 1);

        let br = dispatch_tool(
            "pctx_browser",
            &json!({
                "action": "inspect",
                "url": "https://example.com",
                "cdp_url": "http://127.0.0.1:1"
            }),
            &ws,
            &rules,
        );
        let br_json: Value =
            serde_json::from_str(br["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(br_json["ok"], false);
        assert_eq!(br_json["status"], "cdp_unavailable");
        assert_eq!(br_json["cdp_url"], "http://127.0.0.1:1");

        let sw = dispatch_tool(
            "pctx_swarm",
            &json!({ "action": "status", "workspace": ws.display().to_string() }),
            &ws,
            &rules,
        );
        let sw_json: Value =
            serde_json::from_str(sw["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(sw_json["ok"], true);

        let sk = dispatch_tool(
            "pctx_code",
            &json!({ "action": "skeleton", "path": "src/lib.rs", "workspace": ws.display().to_string() }),
            &ws,
            &rules,
        );
        assert!(sk["content"][0]["text"].as_str().unwrap().contains("hello"));

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn v4_swarm_lifecycle_and_browser_recipes_persist() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let ws = std::env::temp_dir().join(format!("pctx_v4_wired_{nanos}"));
        let rules = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../rules");
        fs::create_dir_all(ws.join("src")).unwrap();
        fs::write(
            ws.join("src/service.rs"),
            "pub fn handle_request(x: i32) -> i32 {\n    x + 1\n}\n",
        )
        .unwrap();
        let ws_str = ws.display().to_string();

        // 1. pctx_swarm plan
        let plan_res = dispatch_tool(
            "pctx_swarm",
            &json!({
                "action": "plan",
                "workspace": ws_str,
                "session_id": "sess-mcp-1",
                "tasks": [
                    { "id": "t1", "role": "backend", "depends_on": [] },
                    { "id": "t2", "role": "tests", "depends_on": ["t1"] }
                ]
            }),
            &ws,
            &rules,
        );
        let plan_json: Value =
            serde_json::from_str(plan_res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(plan_json["ok"], true);
        assert_eq!(plan_json["tasks_count"], 2);
        let orch_path = PathBuf::from(plan_json["orchestrator_path"].as_str().unwrap());
        assert!(orch_path.exists());

        // 2. pctx_swarm slice
        let slice_res = dispatch_tool(
            "pctx_swarm",
            &json!({
                "action": "slice",
                "workspace": ws_str,
                "worker_id": "w-backend",
                "role": "backend",
                "seeds": ["src/service.rs"],
                "budget_tokens": 1200
            }),
            &ws,
            &rules,
        );
        let slice_json: Value =
            serde_json::from_str(slice_res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(slice_json["worker_id"], "w-backend");
        assert_eq!(slice_json["budget_tokens"], 1200);
        assert!(slice_json["serialized"]
            .as_str()
            .unwrap()
            .contains("handle_request"));

        // 3. pctx_swarm publish (facts + worker result)
        let pub_res = dispatch_tool(
            "pctx_swarm",
            &json!({
                "action": "publish",
                "workspace": ws_str,
                "session_id": "sess-mcp-1",
                "task_id": "t1",
                "role": "backend",
                "agent_id": "w-backend",
                "assigned_slice": "src/service.rs",
                "summary": "Implemented handle_request",
                "facts": [
                    {
                        "namespace": "contracts",
                        "key": "service_sig",
                        "value": "handle_request(i32)->i32"
                    }
                ]
            }),
            &ws,
            &rules,
        );
        let pub_json: Value =
            serde_json::from_str(pub_res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(pub_json["ok"], true);
        assert_eq!(pub_json["facts_count"], 1);
        assert_eq!(pub_json["tasks"][0]["status"], "done");
        assert_eq!(pub_json["tasks"][1]["status"], "ready");

        // 4. pctx_swarm sync
        let sync_res = dispatch_tool(
            "pctx_swarm",
            &json!({
                "action": "sync",
                "workspace": ws_str,
                "since_seq": 0,
                "namespace": "contracts"
            }),
            &ws,
            &rules,
        );
        let sync_json: Value =
            serde_json::from_str(sync_res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(sync_json["ok"], true);
        assert_eq!(sync_json["epoch"], 0);
        let entries = sync_json["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["key"], "service_sig");

        // 5. pctx_swarm status (with session_id reads orchestrator.md + epoch)
        let status_res = dispatch_tool(
            "pctx_swarm",
            &json!({
                "action": "status",
                "workspace": ws_str,
                "session_id": "sess-mcp-1"
            }),
            &ws,
            &rules,
        );
        let status_json: Value =
            serde_json::from_str(status_res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(status_json["ok"], true);
        assert_eq!(status_json["session_id"], "sess-mcp-1");
        assert_eq!(status_json["epoch"], 0);
        assert_eq!(status_json["tasks"][0]["status"], "done");
        assert_eq!(status_json["tasks"][1]["status"], "ready");

        // 6. pctx_browser save_recipe -> run_recipe via SQLite brain.db
        let save_res = dispatch_tool(
            "pctx_browser",
            &json!({
                "action": "save_recipe",
                "workspace": ws_str,
                "recipe": "login-flow",
                "url": "https://example.com/login",
                "steps": [
                    { "op": "fill", "selector": "#user", "value": "alice" },
                    { "op": "click", "selector": "#submit" }
                ],
                "fallbacks": [
                    { "op": "click", "selector": "button[type=submit]" }
                ]
            }),
            &ws,
            &rules,
        );
        let save_json: Value =
            serde_json::from_str(save_res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(save_json["ok"], true);
        assert_eq!(save_json["name"], "login-flow");
        assert!(ws.join(".pctx/brain.db").exists());

        let run_res = dispatch_tool(
            "pctx_browser",
            &json!({
                "action": "run_recipe",
                "workspace": ws_str,
                "recipe": "login-flow"
            }),
            &ws,
            &rules,
        );
        let run_json: Value =
            serde_json::from_str(run_res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(run_json["ok"], true);
        assert_eq!(run_json["name"], "login-flow");
        assert_eq!(run_json["url_pattern"], "https://example.com/login");
        assert_eq!(run_json["steps"].as_array().unwrap().len(), 2);
        assert_eq!(run_json["fallbacks"].as_array().unwrap().len(), 1);
        assert_eq!(run_json["status"], "no_cdp_endpoint");

        // Missing recipe returns error
        let missing_res = dispatch_tool(
            "pctx_browser",
            &json!({
                "action": "run_recipe",
                "workspace": ws_str,
                "recipe": "does-not-exist"
            }),
            &ws,
            &rules,
        );
        assert!(missing_res["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("not found"));

        let _ = fs::remove_dir_all(&ws);
    }
}
