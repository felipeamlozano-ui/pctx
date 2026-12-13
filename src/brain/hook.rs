use std::fs;
use std::io::{self, IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

use crate::brain::store::BrainStore;
use crate::types::Result;
use crate::vault::ops::{append_checkpoint_atomic, brief_for_role};
use crate::vault::{resolve_project, resolve_vault_dir};
use crate::vault::sync::sync_vault;

const PROJECT_MARKERS: &[&str] = &[
    ".git",
    "AGENTS.md",
    "Cargo.toml",
    "pyproject.toml",
    "pubspec.yaml",
    "package.json",
    "requirements.txt",
    "go.mod",
];

pub fn is_valid_project_root(dir: &Path) -> bool {
    PROJECT_MARKERS.iter().any(|m| dir.join(m).exists())
}

pub fn resolve_workspace(explicit: Option<&Path>, stdin_json: Option<&Value>) -> PathBuf {
    if let Some(ws) = explicit {
        return ws.to_path_buf();
    }
    if let Some(v) = stdin_json {
        if let Some(s) = v
            .get("cwd")
            .or_else(|| v.get("workspace"))
            .and_then(Value::as_str)
        {
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
        if let Some(arr) = v.get("workspacePaths").and_then(Value::as_array) {
            if let Some(s) = arr.first().and_then(Value::as_str) {
                if !s.is_empty() {
                    return PathBuf::from(s);
                }
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn read_stdin_json_if_piped() -> Option<Value> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return None;
    }
    let mut buf = String::new();
    if stdin.lock().read_to_string(&mut buf).is_err() || buf.trim().is_empty() {
        return None;
    }
    serde_json::from_str::<Value>(&buf).ok()
}

pub fn spawn_background_index(workspace: &Path) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut cmd = Command::new(exe);
    cmd.arg("hook")
        .arg("index")
        .arg("--workspace")
        .arg(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }

    let _ = cmd.spawn();
}

pub fn run_index(workspace: &Path) -> Result<()> {
    if !is_valid_project_root(workspace) {
        return Ok(());
    }
    let mut store = BrainStore::open(workspace)?;
    let _ = store.index_workspace()?;
    Ok(())
}

/// Non-blocking SessionStart handler:
/// - Returns `{}` immediately if `workspace` has no project marker.
/// - On cold start (no `brain.db`), spawns detached `pctx hook index` and returns `{}`.
/// - On warm start, reads briefing from existing `brain.db` (<15ms) and refreshes index in background.
pub fn run_session_start_hook(workspace: &Path, budget: usize) -> Result<Value> {
    run_session_start_hook_with_vault(workspace, budget, false, None)
}

pub fn run_session_start_hook_with_vault(
    workspace: &Path,
    budget: usize,
    sync_vault_flag: bool,
    role_opt: Option<&str>,
) -> Result<Value> {
    if !is_valid_project_root(workspace) {
        return Ok(json!({}));
    }

    let db_path = workspace.join(".pctx").join("brain.db");
    let Ok(meta) = fs::metadata(&db_path) else {
        spawn_background_index(workspace);
        return Ok(json!({}));
    };

    let role = role_opt
        .map(ToString::to_string)
        .or_else(|| std::env::var("PCTX_ROLE").ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "orchestrator".to_string());

    let vdir = resolve_vault_dir(None);
    let has_vault = vdir.exists();
    let project = resolve_project(&vdir, workspace, None);

    let briefing = if sync_vault_flag && has_vault {
        let mut store = BrainStore::open(workspace)?;
        let _ = sync_vault(store.conn_mut(), &vdir);
        let role_brief =
            brief_for_role(store.conn(), &project, &role, budget.min(350)).unwrap_or_default();
        let brain_brief = store.session_briefing_readonly(budget)?;
        combine_briefs(&brain_brief, &role_brief)
    } else {
        let store = BrainStore::open_readonly(workspace)?;
        let brain_brief = store.session_briefing_readonly(budget)?;
        if has_vault {
            let role_brief =
                brief_for_role(store.conn(), &project, &role, budget.min(350)).unwrap_or_default();
            combine_briefs(&brain_brief, &role_brief)
        } else {
            brain_brief
        }
    };

    let should_reindex = meta
        .modified()
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|d| d.as_secs() >= 30)
        .unwrap_or(true);
    if should_reindex {
        spawn_background_index(workspace);
    }

    if briefing.trim().is_empty() || !briefing.contains('\n') {
        return Ok(json!({}));
    }

    Ok(json!({
        "injectSteps": [
            {
                "systemMessage": {
                    "systemMessage": briefing
                }
            }
        ]
    }))
}

fn combine_briefs(brain_brief: &str, role_brief: &str) -> String {
    if role_brief.trim().is_empty() {
        return brain_brief.to_string();
    }
    if brain_brief.trim().is_empty() {
        return role_brief.to_string();
    }
    format!("{role_brief}\n{brain_brief}")
}

pub fn run_session_start(workspace: &Path, budget: usize) -> Result<String> {
    if !is_valid_project_root(workspace) {
        return Ok(String::new());
    }
    let mut store = BrainStore::open(workspace)?;
    store.session_briefing(budget)
}

pub fn run_post_edit(
    workspace: &Path,
    explicit_file: Option<&Path>,
    stdin_json: Option<&Value>,
) -> Result<usize> {
    let ws = resolve_workspace(Some(workspace), stdin_json);
    if !is_valid_project_root(&ws) {
        return Ok(0);
    }

    let mut files: Vec<PathBuf> = Vec::new();
    if let Some(f) = explicit_file {
        files.push(f.to_path_buf());
    } else if let Some(val) = stdin_json {
        extract_files_from_hook_json(val, &mut files);
    }

    if files.is_empty() {
        return Ok(0);
    }

    let mut store = BrainStore::open(&ws)?;
    let mut updated = 0usize;
    for f in files {
        if store.index_file(&f)? {
            updated += 1;
        }
    }
    Ok(updated)
}

pub fn run_checkpoint(
    workspace: &Path,
    kind_label: &str,
    stdin_json: Option<&Value>,
    keep_last_n: usize,
) -> Result<i64> {
    let ws = resolve_workspace(Some(workspace), stdin_json);
    if !is_valid_project_root(&ws) {
        return Ok(0);
    }

    let session_id = stdin_json
        .and_then(|v| {
            v.get("session_id")
                .or_else(|| v.get("conversationId"))
                .and_then(Value::as_str)
        })
        .unwrap_or("default")
        .to_string();

    let mut files: Vec<String> = Vec::new();
    if let Some(v) = stdin_json {
        let mut pbufs = Vec::new();
        extract_files_from_hook_json(v, &mut pbufs);
        for p in pbufs {
            files.push(p.to_string_lossy().to_string());
        }
    }

    let summary_from_hook = stdin_json.and_then(|v| {
        v.get("summary")
            .or_else(|| v.get("last_assistant_message"))
            .or_else(|| v.get("next_step"))
            .or_else(|| v.get("reason"))
            .or_else(|| v.get("lastUserInput"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
    });

    let title = format!("Session {kind_label}");
    let summary = summary_from_hook.unwrap_or_else(|| {
        if files.is_empty() {
            format!("Auto-{kind_label} checkpoint")
        } else {
            format!("Touched: {}", files.join(", "))
        }
    });

    let mut store = BrainStore::open(&ws)?;
    let id = store.save_handoff_checkpoint(&session_id, &title, &summary, &files, keep_last_n)?;

    let vdir = resolve_vault_dir(None);
    if vdir.exists() {
        let role = stdin_json
            .and_then(|v| v.get("role").and_then(Value::as_str))
            .map(ToString::to_string)
            .or_else(|| std::env::var("PCTX_ROLE").ok().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| "orchestrator".to_string());
        let project = resolve_project(
            &vdir,
            &ws,
            stdin_json.and_then(|v| v.get("project").and_then(Value::as_str)),
        );
        let _ = append_checkpoint_atomic(store.conn_mut(), &vdir, &project, &role, &summary, None);
    }
    Ok(id)
}

/// Evaluates a PreToolUse `read_file` / `view_file` payload and returns Antigravity
/// `{"decision": "deny", "reason": "..."}` if a blind dump exceeds `cap` lines,
/// or `{"decision": "allow"}` otherwise.
pub fn evaluate_read_guard(stdin_json: &Value, cap: usize) -> Option<Value> {
    let input = extract_tool_args(stdin_json);

    let has_start = input
        .get("StartLine")
        .or_else(|| input.get("start_line"))
        .and_then(Value::as_u64)
        .is_some();
    let has_end = input
        .get("EndLine")
        .or_else(|| input.get("end_line"))
        .and_then(Value::as_u64)
        .is_some();

    if has_start || has_end {
        return None;
    }

    let path_str = input
        .get("Path")
        .or_else(|| input.get("AbsolutePath"))
        .or_else(|| input.get("path"))
        .or_else(|| input.get("file_path"))
        .and_then(Value::as_str)?;

    let path = Path::new(path_str);
    let Ok(bytes) = fs::read(path) else {
        return None;
    };
    let line_count = bytes.iter().filter(|&&b| b == b'\n').count() + 1;
    if line_count <= cap {
        return None;
    }

    let reason = format!(
        "Blocked blind read of {} ({} lines > {} cap). Pass StartLine/EndLine (<=200 lines) or use pctx_recall / quick_outline first.",
        path_str, line_count, cap
    );
    Some(json!({
        "decision": "deny",
        "reason": reason
    }))
}

fn extract_tool_args<'a>(val: &'a Value) -> &'a Value {
    val.get("toolCall")
        .and_then(|tc| tc.get("args"))
        .or_else(|| val.get("tool_input"))
        .unwrap_or(val)
}

fn extract_files_from_hook_json(val: &Value, out: &mut Vec<PathBuf>) {
    let input = extract_tool_args(val);
    for key in [
        "Path",
        "AbsolutePath",
        "TargetFile",
        "path",
        "file_path",
        "file",
    ] {
        if let Some(s) = input.get(key).and_then(Value::as_str) {
            if !s.is_empty() {
                out.push(PathBuf::from(s));
            }
        }
    }
    if let Some(arr) = input.get("edits").and_then(Value::as_array) {
        for item in arr {
            if let Some(s) = item.get("path").and_then(Value::as_str) {
                if !s.is_empty() {
                    out.push(PathBuf::from(s));
                }
            }
        }
    }
    if let Some(arr) = val.get("files").and_then(Value::as_array) {
        for item in arr {
            if let Some(s) = item.as_str() {
                if !s.is_empty() {
                    out.push(PathBuf::from(s));
                }
            }
        }
    }
}
