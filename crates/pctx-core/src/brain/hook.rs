use std::fs;
use std::io::{self, IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

use crate::brain::store::BrainStore;
use crate::core::ast::skeletonizer::AstSkeletonizer;
use crate::core::ports::AstParser;
use crate::types::Result;
use crate::vault::ops::{append_checkpoint_atomic, brief_for_role_with_graphify};
use crate::vault::sync::sync_vault;
use crate::vault::{resolve_project, resolve_project_graphify, resolve_vault_dir};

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
        .or_else(|| {
            std::env::var("PCTX_ROLE")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "orchestrator".to_string());

    let vdir = resolve_vault_dir(None);
    let has_vault = vdir.exists();
    let project = resolve_project(&vdir, workspace, None);
    let graphify = resolve_project_graphify(&vdir, &project);

    let briefing = if sync_vault_flag && has_vault {
        let mut store = BrainStore::open(workspace)?;
        let _ = sync_vault(store.conn_mut(), &vdir);
        let role_brief = brief_for_role_with_graphify(
            store.conn(),
            &project,
            &role,
            budget.min(350),
            graphify.as_ref(),
        )
        .unwrap_or_default();
        let brain_brief = store.session_briefing_readonly(budget)?;
        combine_briefs(&brain_brief, &role_brief)
    } else {
        let store = BrainStore::open_readonly(workspace)?;
        let brain_brief = store.session_briefing_readonly(budget)?;
        if has_vault {
            let role_brief = brief_for_role_with_graphify(
                store.conn(),
                &project,
                &role,
                budget.min(350),
                graphify.as_ref(),
            )
            .unwrap_or_default();
            combine_briefs(&brain_brief, &role_brief)
        } else {
            brain_brief
        }
    };

    let briefing = combine_briefs(&briefing, &compact_git_snapshot(workspace));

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
            .or_else(|| {
                std::env::var("PCTX_ROLE")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or_else(|| "orchestrator".to_string());
        let project = resolve_project(
            &vdir,
            &ws,
            stdin_json.and_then(|v| v.get("project").and_then(Value::as_str)),
        );
        let _ = append_checkpoint_atomic(store.conn_mut(), &vdir, &project, &role, &summary, None);
        if kind_label == "stop" {
            let _ = record_session_telemetry(&vdir, &ws, &project, stdin_json);
        }
    }
    Ok(id)
}

fn is_sensitive_basename(raw_base: &str) -> bool {
    // Strip Windows Alternate Data Stream suffix (e.g. "server.key::$DATA")
    let no_ads = raw_base.split(':').next().unwrap_or(raw_base);
    let trimmed = no_ads.trim_end_matches(['.', ' ']);
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        ".env.example" | ".env.sample" | ".env.template"
    ) {
        return false;
    }
    lower == ".env"
        || lower.starts_with(".env.")
        || lower == ".npmrc"
        || lower == ".netrc"
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
        || lower.ends_with(".jks")
        || lower.ends_with(".keystore")
        || matches!(
            lower.as_str(),
            "id_rsa" | "id_ed25519" | "id_dsa" | "id_ecdsa"
        )
}

fn is_sensitive_path(path: &Path) -> bool {
    if let Some(base) = path.file_name().and_then(|n| n.to_str()) {
        if is_sensitive_basename(base) {
            return true;
        }
    }
    // Check raw string tail as well in case Windows ADS suffix wasn't separated cleanly.
    if let Some(raw) = path.to_str() {
        if let Some(tail) = raw.rsplit(['\\', '/']).next() {
            if is_sensitive_basename(tail) {
                return true;
            }
        }
    }
    if let Ok(canon) = fs::canonicalize(path) {
        if let Some(base) = canon.file_name().and_then(|n| n.to_str()) {
            if is_sensitive_basename(base) {
                return true;
            }
        }
    }
    false
}

/// Splits a shell command line on `;` and `\n` outside single/double quotes.
fn split_shell_segments(cmd: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;
    for ch in cmd.chars() {
        if escape {
            cur.push(ch);
            escape = false;
            continue;
        }
        if ch == '`' && in_double {
            cur.push(ch);
            escape = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            cur.push(ch);
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            cur.push(ch);
            continue;
        }
        if !in_single && !in_double && (ch == ';' || ch == '\n' || ch == '\r') {
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                segments.push(trimmed.to_string());
            }
            cur.clear();
            continue;
        }
        cur.push(ch);
    }
    let trimmed = cur.trim();
    if !trimmed.is_empty() {
        segments.push(trimmed.to_string());
    }
    segments
}

/// Returns the segment text with single/double quoted contents blanked out.
fn blank_quoted(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;
    for ch in seg.chars() {
        if escape {
            out.push(' ');
            escape = false;
            continue;
        }
        if ch == '`' && in_double {
            out.push(' ');
            escape = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            out.push(' ');
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            out.push(' ');
            continue;
        }
        if in_single || in_double {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Tokenizes a shell segment while preserving whether each token was quoted.
fn tokenize_segment(seg: &str) -> Vec<(String, bool)> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;
    let mut quoted = false;
    for ch in seg.chars() {
        if escape {
            cur.push(ch);
            escape = false;
            continue;
        }
        if ch == '`' && in_double {
            escape = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            quoted = true;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            quoted = true;
            continue;
        }
        if !in_single && !in_double && ch.is_whitespace() {
            if !cur.is_empty() || quoted {
                tokens.push((std::mem::take(&mut cur), quoted));
                quoted = false;
            }
            continue;
        }
        cur.push(ch);
    }
    if !cur.is_empty() || quoted {
        tokens.push((cur, quoted));
    }
    tokens
}

fn has_file_redirection(unquoted_seg: &str) -> bool {
    let bytes = unquoted_seg.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'>' {
            let prev = if i > 0 { bytes[i - 1] } else { b' ' };
            let next = if i + 1 < bytes.len() {
                bytes[i + 1]
            } else {
                b' '
            };
            // Skip stream merges (2>&1, 1>&2, *>&1) and arrows (->)
            if prev == b'-' || next == b'&' {
                continue;
            }
            return true;
        }
    }
    false
}

fn segment_has_limit(seg: &str) -> bool {
    let unquoted = blank_quoted(seg).to_ascii_lowercase();
    if has_file_redirection(&unquoted) {
        return true;
    }
    let words: Vec<&str> = unquoted
        .split(|c: char| c.is_whitespace() || c == '|')
        .filter(|w| !w.is_empty())
        .collect();
    let has_word = |target: &str| words.contains(&target);
    let has_prefix_flag = |flag: &str| {
        words
            .iter()
            .any(|&w| w == flag || w.starts_with(&format!("{flag}=")))
    };

    if has_word("-totalcount")
        || has_word("-tail")
        || has_word("measure-object")
        || has_prefix_flag("--stat")
        || has_prefix_flag("--name-only")
        || has_prefix_flag("--name-status")
        || has_prefix_flag("--format")
        || has_word("fold-log")
        || has_word("out-file")
        || has_word("set-content")
        || has_pipe_cmd(&unquoted, &["head", "tail", "wc"])
    {
        return true;
    }
    has_word("select-object") && (has_word("-first") || has_word("-last"))
}

fn has_pipe_cmd(unquoted_lower: &str, cmds: &[&str]) -> bool {
    unquoted_lower
        .split('|')
        .skip(1)
        .filter_map(|stage| stage.split_whitespace().next())
        .any(|first| {
            let base = first.rsplit(['\\', '/']).next().unwrap_or(first);
            cmds.contains(&base)
        })
}

fn is_git_exe(tok: &str) -> bool {
    let base = tok.rsplit(['\\', '/']).next().unwrap_or(tok);
    matches!(base.to_ascii_lowercase().as_str(), "git" | "git.exe")
}

/// Returns `(subcommand, args_slice)` for a git invocation at the start of a segment.
fn parse_git_subcommand(tokens: &[(String, bool)]) -> Option<(String, &[(String, bool)])> {
    let (first, first_quoted) = tokens.first()?;
    if *first_quoted || !is_git_exe(first) {
        return None;
    }
    let mut i = 1usize;
    while i < tokens.len() {
        let (tok, is_q) = &tokens[i];
        if !*is_q
            && matches!(
                tok.as_str(),
                "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace"
            )
        {
            i += 2;
            continue;
        }
        if !*is_q && tok.starts_with('-') {
            i += 1;
            continue;
        }
        return Some((tok.to_ascii_lowercase(), &tokens[i + 1..]));
    }
    None
}

fn is_rev_colon_path(tok: &str) -> bool {
    let bytes = tok.as_bytes();
    let is_win_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    let lower = tok.to_ascii_lowercase();
    tok.contains(':')
        && !is_win_drive
        && !lower.starts_with("http://")
        && !lower.starts_with("https://")
}

fn is_unbounded_git_show_segment(tokens: &[(String, bool)]) -> bool {
    let Some((subcmd, args)) = parse_git_subcommand(tokens) else {
        return false;
    };
    if subcmd != "show" {
        return false;
    }
    args.iter().any(|(tok, is_q)| {
        if !*is_q && tok.starts_with('-') {
            return false;
        }
        is_rev_colon_path(tok)
    })
}

fn is_unbounded_git_diff_segment(tokens: &[(String, bool)]) -> bool {
    let Some((subcmd, args)) = parse_git_subcommand(tokens) else {
        return false;
    };
    if subcmd != "diff" {
        return false;
    }
    // Any non-flag positional token (path or rev range) counts as bounded;
    // pure flags like `-U3`, `--no-color`, `--cached`, `--staged` do not.
    args.iter()
        .all(|(tok, is_q)| !*is_q && tok.starts_with('-'))
}

/// Evaluates a PreToolUse `read_file`/`view_file` payload.
/// Blocks sensitive files (.env/keys) regardless of line range, blind reads
/// over `cap` lines, oversized binary/large files, invalid ranges, and range
/// bypasses spanning more than `cap` lines.
pub fn evaluate_read_guard(stdin_json: &Value, cap: usize) -> Option<Value> {
    let input = extract_tool_args(stdin_json);

    let path_str = input
        .get("Path")
        .or_else(|| input.get("AbsolutePath"))
        .or_else(|| input.get("path"))
        .or_else(|| input.get("file_path"))
        .and_then(Value::as_str)?;

    let path = Path::new(path_str);
    if is_sensitive_path(path) {
        return Some(json!({
            "decision": "deny",
            "reason": "Arquivo sensível (.env/chave): leitura bloqueada."
        }));
    }

    let start_opt = input
        .get("StartLine")
        .or_else(|| input.get("start_line"))
        .and_then(Value::as_u64)
        .map(|s| s.max(1));
    let end_opt = input
        .get("EndLine")
        .or_else(|| input.get("end_line"))
        .and_then(Value::as_u64);

    if let (Some(start), Some(end)) = (start_opt, end_opt) {
        if end < start {
            return Some(json!({
                "decision": "deny",
                "reason": format!(
                    "Invalid read range on {} (EndLine {} < StartLine {}).",
                    path_str, end, start
                )
            }));
        }
        if (end - start + 1) <= cap as u64 {
            return None;
        }
    }

    const MAX_INSPECT_BYTES: u64 = 2 * 1024 * 1024;
    let Ok(meta) = fs::metadata(path) else {
        return None;
    };
    if meta.len() > MAX_INSPECT_BYTES {
        return Some(json!({
            "decision": "deny",
            "reason": format!(
                "Blocked read of oversized file {} ({} bytes > {} cap). Use read_file with StartLine/EndLine <= {} lines or agy-fast batch_search.",
                path_str, meta.len(), MAX_INSPECT_BYTES, cap
            )
        }));
    }

    let Ok(bytes) = fs::read(path) else {
        return None;
    };
    let line_count = if bytes.is_empty() {
        0
    } else {
        let newlines = bytes.iter().filter(|&&b| b == b'\n').count();
        if bytes.ends_with(b"\n") {
            newlines
        } else {
            newlines + 1
        }
    };

    let sample_len = bytes.len().min(8192);
    let looks_binary =
        bytes[..sample_len].contains(&0) || (bytes.len() > 256 * 1024 && line_count <= 2);
    if looks_binary && !(start_opt.is_some() && end_opt.is_some()) {
        return Some(json!({
            "decision": "deny",
            "reason": format!(
                "Blocked blind read of binary/single-line dump {} ({} bytes). Use targeted inspection instead.",
                path_str, bytes.len()
            )
        }));
    }

    let effective_span = match (start_opt, end_opt) {
        (Some(start), Some(end)) => {
            let clamped_end = end.min(line_count as u64);
            if start > line_count as u64 {
                0
            } else {
                (clamped_end.saturating_sub(start) + 1) as usize
            }
        }
        (Some(start), None) => line_count.saturating_sub(start.saturating_sub(1) as usize),
        (None, Some(end)) => (end as usize).min(line_count),
        (None, None) => line_count,
    };

    if effective_span <= cap {
        return None;
    }

    let skeleton_hint = build_compact_ast_hint(path, &bytes, 600);
    let reason = if start_opt.is_some() || end_opt.is_some() {
        if skeleton_hint.is_empty() {
            format!(
                "Blocked oversized read range on {} ({} lines requested > {} cap). Use read_file with StartLine/EndLine <= {} lines.",
                path_str, effective_span, cap, cap
            )
        } else {
            format!(
                "Blocked oversized read range on {} ({} lines requested > {} cap). Use read_file with StartLine/EndLine <= {} lines. Outline: {}",
                path_str, effective_span, cap, cap, skeleton_hint
            )
        }
    } else if skeleton_hint.is_empty() {
        format!(
            "Blocked blind read of {} ({} lines > {} cap). Use agy-fast batch_search, quick_outline ou read_file(StartLine,EndLine<={}).",
            path_str, line_count, cap, cap
        )
    } else {
        format!(
            "Blocked blind read of {} ({} lines > {} cap). Use agy-fast batch_search, quick_outline ou read_file(StartLine,EndLine<={}). Outline: {}",
            path_str, line_count, cap, cap, skeleton_hint
        )
    };
    Some(json!({
        "decision": "deny",
        "reason": reason
    }))
}

fn build_compact_ast_hint(path: &Path, bytes: &[u8], max_chars: usize) -> String {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let lang = AstSkeletonizer::language_for_ext(ext);
    if lang == "text" {
        return String::new();
    }
    let content = String::from_utf8_lossy(bytes);
    let Ok(symbols) = AstSkeletonizer::new().parse_symbols(lang, &content) else {
        return String::new();
    };
    let mut parts = Vec::new();
    let mut used = 0usize;
    for sym in symbols.iter().take(24) {
        let entry = format!("{} L{}-L{}", sym.name, sym.start_line, sym.end_line);
        let add = entry.len() + if parts.is_empty() { 0 } else { 2 };
        if used + add > max_chars {
            break;
        }
        used += add;
        parts.push(entry);
    }
    parts.join(", ")
}

/// Returns a tiny deterministic git status snapshot (<= ~80 tokens) for SessionStart.
/// Reads `.git/HEAD` directly to avoid an extra subprocess.
pub fn compact_git_snapshot(workspace: &Path) -> String {
    let git_dir = workspace.join(".git");
    if !git_dir.exists() {
        return String::new();
    }
    let branch = fs::read_to_string(git_dir.join("HEAD"))
        .ok()
        .map(|s| {
            let trimmed = s.trim();
            if let Some(r) = trimmed.strip_prefix("ref: refs/heads/") {
                r.to_string()
            } else {
                trimmed.chars().take(8).collect()
            }
        })
        .unwrap_or_default();
    let status_out = Command::new("git")
        .args(["status", "--short", "-uno"])
        .current_dir(workspace)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let changed: Vec<&str> = status_out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if branch.is_empty() && changed.is_empty() {
        return String::new();
    }
    let sample = changed
        .iter()
        .take(5)
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    if changed.len() > 5 {
        format!(
            "[git | branch={branch} | changed={}: {sample}, +{}]",
            changed.len(),
            changed.len() - 5
        )
    } else if !changed.is_empty() {
        format!(
            "[git | branch={branch} | changed={}: {sample}]",
            changed.len()
        )
    } else {
        format!("[git | branch={branch} | clean]")
    }
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct HookSessionState {
    wait_for_count: u64,
    consecutive_browser_errors: u64,
    consecutive_edit_not_found: u64,
    last_edit_file: Option<String>,
    #[serde(default)]
    manual_browser_calls: u64,
}

fn hook_state_path(stdin_json: &Value) -> Option<PathBuf> {
    let conv_id = stdin_json
        .get("conversationId")
        .or_else(|| stdin_json.get("conversation_id"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())?;
    let safe_id: String = conv_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if safe_id.is_empty() {
        return None;
    }
    Some(std::env::temp_dir().join(format!("pctx_hook_state_{safe_id}.json")))
}

fn load_hook_state(stdin_json: &Value) -> HookSessionState {
    hook_state_path(stdin_json)
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_hook_state(stdin_json: &Value, state: &HookSessionState) {
    if let Some(p) = hook_state_path(stdin_json) {
        if let Ok(json_s) = serde_json::to_string(state) {
            let _ = fs::write(p, json_s);
        }
    }
}

pub fn record_browser_tool_outcome(stdin_json: &Value, err_msg: Option<&str>) {
    let mut state = load_hook_state(stdin_json);
    if let Some(msg) = err_msg {
        let lower = msg.to_ascii_lowercase();
        let is_chrome_err = lower.contains("could not connect to chrome")
            || lower.contains("context deadline exceeded")
            || lower.contains("missing property 'pageid'");
        if is_chrome_err {
            state.consecutive_browser_errors = state.consecutive_browser_errors.saturating_add(1);
        } else {
            state.consecutive_browser_errors = 0;
        }
    } else {
        state.consecutive_browser_errors = 0;
    }
    save_hook_state(stdin_json, &state);
}

pub fn extract_hook_error_message(stdin_json: &Value) -> Option<String> {
    if let Some(e) = stdin_json.get("error").and_then(Value::as_str) {
        if !e.trim().is_empty() {
            return Some(e.to_string());
        }
    }
    for container_key in ["toolResponse", "tool_response", "response", "result"] {
        if let Some(container) = stdin_json.get(container_key) {
            if let Some(e) = container.get("error").and_then(Value::as_str) {
                if !e.trim().is_empty() {
                    return Some(e.to_string());
                }
            }
            if let Some(content) = container.get("content").and_then(Value::as_str) {
                let lower = content.to_ascii_lowercase();
                if lower.contains("could not connect to chrome")
                    || lower.contains("context deadline exceeded")
                    || lower.contains("missing property 'pageid'")
                    || lower.contains("target content not found")
                {
                    return Some(content.to_string());
                }
            }
        }
    }
    None
}

pub fn record_edit_file_outcome(
    stdin_json: &Value,
    file_path: Option<&str>,
    err_msg: Option<&str>,
) -> Option<Value> {
    let mut state = load_hook_state(stdin_json);
    let target_file = file_path.map(|s| s.to_string());
    let is_not_found = err_msg
        .map(|m| m.to_ascii_lowercase().contains("target content not found"))
        .unwrap_or(false);
    if is_not_found {
        if state.last_edit_file == target_file && target_file.is_some() {
            state.consecutive_edit_not_found = state.consecutive_edit_not_found.saturating_add(1);
        } else {
            state.last_edit_file = target_file;
            state.consecutive_edit_not_found = 1;
        }
        save_hook_state(stdin_json, &state);
        if state.consecutive_edit_not_found >= 2 {
            return Some(json!({
                "additionalContext": format!(
                    "edit_file failed {}x consecutively (target content not found). Re-read only the exact line window with read_file(StartLine, EndLine) or use apply_edits without line bounds.",
                    state.consecutive_edit_not_found
                )
            }));
        }
    } else if state.consecutive_edit_not_found > 0 {
        state.consecutive_edit_not_found = 0;
        state.last_edit_file = None;
        save_hook_state(stdin_json, &state);
    }
    None
}

pub fn evaluate_agy_fast_cwd_guard(stdin_json: &Value) -> Option<Value> {
    let tool_name = stdin_json
        .get("toolCall")
        .and_then(|tc| tc.get("name"))
        .or_else(|| stdin_json.get("tool_name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if !matches!(
        tool_name,
        "mcp_agy-fast_fast_batch_search"
            | "mcp_agy-fast_fast_apply_edits"
            | "mcp_agy-fast_fast_run_checks"
    ) {
        return None;
    }
    let input = extract_tool_args(stdin_json);
    let has_cwd = input
        .get("cwd")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if !has_cwd {
        return Some(json!({
            "decision": "deny",
            "reason": format!("Blocked {tool_name} without 'cwd'. Pass the absolute workspace path in 'cwd'.")
        }));
    }
    None
}

fn is_manual_browser_call(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "mcp_chrome_devtools_click"
            | "mcp_chrome_devtools_take_snapshot"
            | "mcp_chrome_devtools_fill"
            | "mcp_chrome_devtools_hover"
            | "mcp_chrome_devtools_press_key"
            | "mcp_chrome_devtools_select_option"
            | "mcp_chrome_devtools_type_text"
            | "mcp_chrome_devtools_navigate_page"
            | "mcp_chrome_devtools_take_screenshot"
    )
}

/// Evaluates a PreToolUse payload for `mcp_chrome_devtools_evaluate_script`,
/// `mcp_chrome_devtools_wait_for`, manual browser click/read loops, or
/// `invoke_subagent` (browser) to prevent double-emitted large scripts,
/// polling timeouts, error loops, and heavy models.
pub fn evaluate_browser_guard(stdin_json: &Value, max_script_bytes: usize) -> Option<Value> {
    let tool_name = stdin_json
        .get("toolCall")
        .and_then(|tc| tc.get("name"))
        .or_else(|| stdin_json.get("tool_name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let input = extract_tool_args(stdin_json);
    let is_browser_tool = tool_name.starts_with("mcp_chrome_devtools_");

    if tool_name.contains("pctx_browser") && hook_state_path(stdin_json).is_some() {
        let mut state = load_hook_state(stdin_json);
        if state.manual_browser_calls > 0 {
            state.manual_browser_calls = 0;
            save_hook_state(stdin_json, &state);
        }
        return None;
    }

    if is_browser_tool {
        let state = load_hook_state(stdin_json);
        if state.consecutive_browser_errors >= 2 {
            return Some(json!({
                "decision": "deny",
                "reason": format!(
                    "Browser circuit-breaker open ({} consecutive Chrome/timeout errors). Stop browser calls and recover/restart Chrome or start a new session.",
                    state.consecutive_browser_errors
                )
            }));
        }
    }

    if is_manual_browser_call(tool_name) && hook_state_path(stdin_json).is_some() {
        let mut state = load_hook_state(stdin_json);
        state.manual_browser_calls = state.manual_browser_calls.saturating_add(1);
        save_hook_state(stdin_json, &state);
        if state.manual_browser_calls > 2 {
            return Some(json!({
                "decision": "deny",
                "reason": format!(
                    "Detected {} sequential manual browser calls ({}). Consolidate multi-step click/read/fill workflows into `pctx_browser(action: \"run_playbook\")` to save turns and tokens.",
                    state.manual_browser_calls,
                    tool_name
                )
            }));
        }
        return None;
    }

    if tool_name == "mcp_chrome_devtools_evaluate_script" {
        if let Some(script) = input.get("function").and_then(Value::as_str) {
            if script.len() > max_script_bytes {
                return Some(json!({
                    "decision": "deny",
                    "reason": format!(
                        "Blocked oversized evaluate_script ({} bytes > {} cap). Save the script locally and run the script outside the browser instead of injecting code through the browser.",
                        script.len(),
                        max_script_bytes
                    )
                }));
            }
        }
        return None;
    }

    if tool_name == "mcp_chrome_devtools_wait_for" {
        let timeout_ms = input.get("timeout").and_then(Value::as_u64).unwrap_or(0);
        if timeout_ms > 15_000 {
            return Some(json!({
                "decision": "deny",
                "reason": format!(
                    "Blocked wait_for with timeout={}ms (>15000ms cap). Return status='running' and poll outside the browser via HTTP /exec or schedule.",
                    timeout_ms
                )
            }));
        }
        if hook_state_path(stdin_json).is_some() {
            let mut state = load_hook_state(stdin_json);
            state.wait_for_count = state.wait_for_count.saturating_add(1);
            save_hook_state(stdin_json, &state);
            if state.wait_for_count > 8 {
                return Some(json!({
                    "decision": "deny",
                    "reason": format!(
                        "Blocked wait_for call #{} (max 8 per session). Return status='running' and poll outside the browser.",
                        state.wait_for_count
                    )
                }));
            }
        }
        return None;
    }

    if tool_name == "invoke_subagent" {
        let type_name = input
            .get("TypeName")
            .or_else(|| input.get("type_name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if type_name.eq_ignore_ascii_case("browser") {
            let prompt = input
                .get("Prompt")
                .or_else(|| input.get("prompt"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if prompt.to_ascii_lowercase().contains("[allow-heavy-model]") {
                return None;
            }
            let model = input
                .get("Model")
                .or_else(|| input.get("model"))
                .and_then(Value::as_str)
                .unwrap_or("inherit");
            let allowed = matches!(
                model,
                "Gemini Helium (Low)" | "Gemini Helium (Medium)" | "flash_lite" | "low" | "medium"
            );
            if !allowed {
                return Some(json!({
                    "decision": "deny",
                    "reason": format!(
                        "Blocked invoke_subagent(browser) with Model='{model}'. Pass Model='Gemini Helium (Low)', 'Gemini Helium (Medium)', or 'flash_lite' — generic 'flash' resolves to tiered-high. Use [allow-heavy-model] in Prompt for explicit override."
                    )
                }));
            }
        }
    }

    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellFlavor {
    PowerShell,
    Posix,
}

fn detect_shell_flavor(stdin_json: &Value, input: &Value, cmd: &str) -> ShellFlavor {
    let shell_hint = input
        .get("shell")
        .or_else(|| input.get("Shell"))
        .or_else(|| stdin_json.get("shell"))
        .or_else(|| stdin_json.get("Shell"))
        .and_then(Value::as_str);
    if let Some(s) = shell_hint {
        let low = s.to_ascii_lowercase();
        if low.contains("pwsh") || low.contains("powershell") {
            return ShellFlavor::PowerShell;
        }
        if low.contains("bash") || low.contains("zsh") || low.contains("sh") {
            return ShellFlavor::Posix;
        }
    }

    let low_cmd = cmd.to_ascii_lowercase();
    let trimmed = low_cmd.trim_start();
    if trimmed.starts_with("get-content")
        || trimmed.starts_with("gc ")
        || low_cmd.contains("select-object")
        || low_cmd.contains("-totalcount")
    {
        return ShellFlavor::PowerShell;
    }

    if cfg!(windows) {
        ShellFlavor::PowerShell
    } else {
        ShellFlavor::Posix
    }
}

/// Evaluates a PreToolUse `run_command` payload per segment and blocks common unbounded stdout dumps.
pub fn evaluate_cmd_guard(stdin_json: &Value) -> Option<Value> {
    let input = extract_tool_args(stdin_json);
    let cmd = input
        .get("CommandLine")
        .or_else(|| input.get("command"))
        .and_then(Value::as_str)?;
    let flavor = detect_shell_flavor(stdin_json, input, cmd);

    for seg in split_shell_segments(cmd) {
        if segment_has_limit(&seg) {
            continue;
        }
        let tokens = tokenize_segment(&seg);
        if let Some((first, first_quoted)) = tokens.first() {
            if !*first_quoted {
                let first_low = first.to_ascii_lowercase();
                if matches!(first_low.as_str(), "get-content" | "gc" | "cat" | "type")
                    && tokens.len() >= 2
                {
                    let reason = match flavor {
                        ShellFlavor::PowerShell => {
                            "Blocked unbounded file dump. Add -TotalCount 80, -Tail 80, or pipe to Select-Object -First 50 (or use read_file with StartLine/EndLine)."
                        }
                        ShellFlavor::Posix => {
                            "Blocked unbounded file dump. Pipe to `head -n 80` or `tail -n 80` (or use read_file with StartLine/EndLine)."
                        }
                    };
                    return Some(json!({
                        "decision": "deny",
                        "reason": reason
                    }));
                }
            }
        }
        if is_unbounded_git_diff_segment(&tokens) {
            return Some(json!({
                "decision": "deny",
                "reason": "Blocked unbounded git diff. Use `git diff --stat` or pass a specific file path."
            }));
        }
        if is_unbounded_git_show_segment(&tokens) {
            let reason = match flavor {
                ShellFlavor::PowerShell => {
                    "Blocked unbounded git show <rev>:<path>. Pipe to `Select-Object -First 120`, redirect to a temp file and use read_file(StartLine,EndLine), or pass `--stat`."
                }
                ShellFlavor::Posix => {
                    "Blocked unbounded git show <rev>:<path>. Pipe to `head -n 120`, redirect to a temp file and use read_file(StartLine,EndLine), or pass `--stat`."
                }
            };
            return Some(json!({
                "decision": "deny",
                "reason": reason
            }));
        }
    }
    None
}

/// Appends one real-session telemetry JSONL record to `~/PctxVault/.pctx/telemetry.jsonl`.
pub fn record_session_telemetry(
    vault_dir: &Path,
    workspace: &Path,
    project: &str,
    stdin_json: Option<&Value>,
) -> Result<()> {
    let Some(conv_id) = stdin_json
        .and_then(|v| {
            v.get("conversationId")
                .or_else(|| v.get("conversation_id"))
                .and_then(Value::as_str)
        })
        .filter(|s| !s.trim().is_empty())
    else {
        return Ok(());
    };
    let Some(home) = crate::paths::try_home_dir() else {
        return Ok(());
    };
    let log_path = home
        .join(".gemini")
        .join("antigravity")
        .join("brain")
        .join(conv_id)
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");
    let Ok(raw) = fs::read_to_string(&log_path) else {
        return Ok(());
    };

    let mut turns = 0u64;
    let mut in_tok = 0u64;
    let mut cache_tok = 0u64;
    let mut out_tok = 0u64;
    let mut peak_ctx = 0u64;
    let mut errors = 0u64;
    let mut wait_timeouts = 0u64;
    let mut model = String::from("unknown");

    for line in raw.lines() {
        let Ok(rec) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if rec.get("type").and_then(Value::as_str) == Some("PLANNER_RESPONSE") {
            turns += 1;
            if let Some(m) = rec.get("model").and_then(Value::as_str) {
                model = m.to_string();
            }
            let it = rec.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
            let ct = rec
                .get("cache_read_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let ot = rec
                .get("output_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            in_tok += it;
            cache_tok += ct;
            out_tok += ot;
            peak_ctx = peak_ctx.max(it + ct);
        }
        if rec.get("status").and_then(Value::as_str) == Some("ERROR") {
            errors += 1;
            if rec
                .get("error")
                .and_then(Value::as_str)
                .is_some_and(|e| e.contains("Timed out after waiting"))
            {
                wait_timeouts += 1;
            }
        }
    }
    if turns == 0 {
        return Ok(());
    }

    let telemetry_dir = if vault_dir.exists() {
        vault_dir.join(".pctx")
    } else {
        workspace.join(".pctx")
    };
    fs::create_dir_all(&telemetry_dir)?;
    let entry = json!({
        "session_id": conv_id,
        "project": project,
        "model": model,
        "turns": turns,
        "input_tokens": in_tok,
        "cache_read_tokens": cache_tok,
        "output_tokens": out_tok,
        "peak_ctx": peak_ctx,
        "errors": errors,
        "wait_timeouts": wait_timeouts,
    });
    let mut line = serde_json::to_string(&entry).unwrap_or_default();
    line.push('\n');
    let out_path = telemetry_dir.join("telemetry.jsonl");
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out_path)?;
    file.write_all(line.as_bytes())?;
    Ok(())
}

fn extract_tool_args(val: &Value) -> &Value {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmd_guard_emits_shell_appropriate_hints() {
        let ps_dump = evaluate_cmd_guard(&json!({
            "shell": "pwsh",
            "toolCall": { "name": "run_command", "args": { "CommandLine": "cat foo.log" } }
        }))
        .unwrap();
        let ps_reason = ps_dump["reason"].as_str().unwrap();
        assert_eq!(ps_dump["decision"], "deny");
        assert!(ps_reason.contains("-TotalCount 80"));
        assert!(ps_reason.contains("Select-Object -First 50"));

        let posix_dump = evaluate_cmd_guard(&json!({
            "shell": "bash",
            "toolCall": { "name": "run_command", "args": { "CommandLine": "cat foo.log" } }
        }))
        .unwrap();
        let posix_reason = posix_dump["reason"].as_str().unwrap();
        assert_eq!(posix_dump["decision"], "deny");
        assert!(posix_reason.contains("head -n 80"));
        assert!(posix_reason.contains("tail -n 80"));

        let ps_show = evaluate_cmd_guard(&json!({
            "toolCall": {
                "name": "run_command",
                "args": { "shell": "powershell", "CommandLine": "git show HEAD:src/main.rs" }
            }
        }))
        .unwrap();
        assert!(ps_show["reason"]
            .as_str()
            .unwrap()
            .contains("Select-Object -First 120"));

        let posix_show = evaluate_cmd_guard(&json!({
            "toolCall": {
                "name": "run_command",
                "args": { "shell": "zsh", "CommandLine": "git show HEAD:src/main.rs" }
            }
        }))
        .unwrap();
        assert!(posix_show["reason"]
            .as_str()
            .unwrap()
            .contains("head -n 120"));

        // Implicit PowerShell cmdlet gets PowerShell hints even without shell field
        let implicit_ps = evaluate_cmd_guard(&json!({
            "toolCall": { "name": "run_command", "args": { "CommandLine": "Get-Content foo.log" } }
        }))
        .unwrap();
        assert!(implicit_ps["reason"]
            .as_str()
            .unwrap()
            .contains("-TotalCount 80"));

        // POSIX pipe limiters are accepted
        assert!(evaluate_cmd_guard(&json!({
            "toolCall": { "name": "run_command", "args": { "CommandLine": "cat foo.log | head -n 80" } }
        }))
        .is_none());
        assert!(evaluate_cmd_guard(&json!({
            "toolCall": { "name": "run_command", "args": { "CommandLine": "git show HEAD:src/main.rs | tail -n 40" } }
        }))
        .is_none());
    }

    #[test]
    fn browser_guard_reason_is_generic() {
        let big_script = "a".repeat(500);
        let deny = evaluate_browser_guard(
            &json!({
                "toolCall": {
                    "name": "mcp_chrome_devtools_evaluate_script",
                    "args": { "function": big_script }
                }
            }),
            100,
        )
        .unwrap();
        let reason = deny["reason"].as_str().unwrap();
        assert!(!reason.contains("colab_exec.py"));
        assert!(reason.contains("outside the browser"));
    }

    #[test]
    fn browser_guard_redirects_after_two_manual_browser_calls() {
        let conv_id = format!("test-manual-browser-{}", std::process::id());
        let call = |name: &str| {
            json!({
                "conversationId": conv_id,
                "toolCall": {
                    "name": name,
                    "args": {}
                }
            })
        };

        // Ensure clean starting state for this test conversation id
        if let Some(p) = hook_state_path(&call("mcp_chrome_devtools_click")) {
            let _ = fs::remove_file(p);
        }

        assert!(evaluate_browser_guard(&call("mcp_chrome_devtools_take_snapshot"), 1024).is_none());
        assert!(evaluate_browser_guard(&call("mcp_chrome_devtools_fill"), 1024).is_none());

        let deny = evaluate_browser_guard(&call("mcp_chrome_devtools_click"), 1024).unwrap();
        assert_eq!(deny["decision"], "deny");
        let reason = deny["reason"].as_str().unwrap();
        assert!(reason.contains("pctx_browser(action: \"run_playbook\")"));
        assert!(reason.contains("3 sequential manual browser calls"));

        // Invoking pctx_browser resets the counter
        assert!(evaluate_browser_guard(&call("pctx_browser"), 1024).is_none());
        assert!(evaluate_browser_guard(&call("mcp_chrome_devtools_click"), 1024).is_none());

        // Cleanup temp state file
        if let Some(p) = hook_state_path(&call("mcp_chrome_devtools_click")) {
            let _ = fs::remove_file(p);
        }
    }
}
