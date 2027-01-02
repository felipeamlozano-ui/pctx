use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use axum::{
    extract::{
        ws::{Message, WebSocket},
        Path as AxumPath, Query, Request, State, WebSocketUpgrade,
    },
    http::{header, Method, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use serde::Deserialize;

use crate::brain::store::BrainStore;
use crate::context::{compile_workspace_handoff, load_profile, load_session_history, prepare};
use crate::core::graph::query_workspace_graph;
use crate::core::math::{ContextScorer, OptimalHorizonSolver, ScorerConfig};
use crate::core::memory::{mem_put, mem_search, mem_sync};
use crate::policy::{Policy, PolicyPreset};
use crate::types::{Ctx, Result, RunMetric};
use crate::vault::sessions::read_orchestrator;
use crate::vault::{resolve_project, resolve_vault_dir};

#[derive(Debug, Clone, Default)]
struct TranscriptTailState {
    offset: u64,
    user_msgs: usize,
    planner_turns: usize,
    pctx_calls: usize,
    swarm_calls: usize,
    subagents: usize,
    last_model: String,
    last_prompt: String,
}

type TranscriptTailCache = Arc<Mutex<HashMap<PathBuf, TranscriptTailState>>>;

#[derive(Clone)]
struct AppState {
    workspace: Arc<RwLock<PathBuf>>,
    rules_dir: PathBuf,
    session_token: String,
    paused: Arc<AtomicBool>,
    transcript_tail_cache: TranscriptTailCache,
    studio_jobs: pctx_studio::jobs::StudioJobQueue,
    studio_preview_root: Arc<RwLock<Option<PathBuf>>>,
}

fn new_app_state(workspace: PathBuf, rules_dir: PathBuf, session_token: String) -> Arc<AppState> {
    let (studio_tx, _rx) = tokio::sync::broadcast::channel(128);
    Arc::new(AppState {
        workspace: Arc::new(RwLock::new(workspace)),
        rules_dir,
        session_token,
        paused: Arc::new(AtomicBool::new(false)),
        transcript_tail_cache: Arc::new(Mutex::new(HashMap::new())),
        studio_jobs: pctx_studio::jobs::StudioJobQueue::new(studio_tx),
        studio_preview_root: Arc::new(RwLock::new(None)),
    })
}

fn generate_session_token() -> String {
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 32];
    #[cfg(unix)]
    {
        if let Ok(mut f) = fs::File::open("/dev/urandom") {
            use std::io::Read;
            let _ = f.read_exact(&mut buf);
        }
    }
    hasher.update(&buf);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    hasher.update(&nanos.to_le_bytes());
    hasher.update(&std::process::id().to_le_bytes());
    let rs = RandomState::new();
    let mut h = rs.build_hasher();
    h.write_u64(nanos as u64);
    hasher.update(&h.finish().to_le_bytes());
    hasher.finalize().to_hex().to_string()
}

fn is_allowed_origin(origin: &str) -> bool {
    if origin == "tauri://localhost" || origin == "http://127.0.0.1" || origin == "http://localhost"
    {
        return true;
    }
    if let Some(rest) = origin.strip_prefix("http://127.0.0.1:") {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    }
    if let Some(rest) = origin.strip_prefix("http://localhost:") {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn csrf_guard(State(st): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    if matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::DELETE | Method::PATCH
    ) {
        if let Some(origin) = req.headers().get(header::ORIGIN) {
            let allowed = origin.to_str().map(is_allowed_origin).unwrap_or(false);
            if !allowed {
                return (
                    StatusCode::FORBIDDEN,
                    Json(serde_json::json!({ "ok": false, "error": "forbidden origin" })),
                )
                    .into_response();
            }
        }
        let provided = req
            .headers()
            .get("x-pctx-token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if provided.is_empty()
            || !constant_time_eq(provided.as_bytes(), st.session_token.as_bytes())
        {
            return (
                StatusCode::FORBIDDEN,
                Json(
                    serde_json::json!({ "ok": false, "error": "invalid or missing X-Pctx-Token" }),
                ),
            )
                .into_response();
        }
    }
    next.run(req).await
}

fn atomic_write_file(path: &Path, content: &str) -> std::io::Result<()> {
    atomic_write_file_inner(path, content, None)
}

fn atomic_write_file_inner(
    path: &Path,
    content: &str,
    unix_mode: Option<u32>,
) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".{fname}.{pid}.{nanos}.tmp"));
    let mut file = fs::File::create(&tmp)?;
    #[cfg(unix)]
    if let Some(mode) = unix_mode {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = unix_mode;
    file.write_all(content.as_bytes())?;
    file.sync_all()?;
    drop(file);
    #[cfg(windows)]
    {
        if path.exists() {
            let _ = fs::remove_file(path);
        }
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Returns the canonical path where the daemon stores its session token.
pub fn daemon_token_path() -> PathBuf {
    crate::paths::home_dir().join(".pctx").join("daemon.token")
}

fn write_daemon_token(path: &Path, token: &str) -> std::io::Result<()> {
    atomic_write_file_inner(path, token, Some(0o600))
}

fn resolve_ws(st: &AppState, q_ws: Option<&Path>) -> PathBuf {
    if let Some(p) = q_ws {
        return p.to_path_buf();
    }
    st.workspace
        .read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| PathBuf::from("."))
}

#[derive(Deserialize)]
struct UpdateRules {
    profiles: String,
    filler: String,
    #[serde(default)]
    entities: String,
}

#[derive(Deserialize)]
struct RunRequest {
    prompt: String,
    #[serde(default)]
    artifact: Option<String>,
}

fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(index_html))
        .route("/api/workspaces", get(get_workspaces))
        .route("/api/workspaces/select", post(post_select_workspace))
        .route("/api/metrics", get(get_metrics))
        .route("/api/dashboard", get(get_dashboard))
        .route("/api/session", get(get_session))
        .route("/api/graph", get(get_graph))
        .route("/api/memory", get(get_memory).post(post_memory))
        .route("/api/swarm", get(get_swarm))
        .route("/api/swarm/sessions", get(get_swarm_sessions))
        .route("/api/swarm/blackboard", get(get_swarm_blackboard))
        .route(
            "/api/policy",
            get(get_policy).put(put_policy).post(put_policy),
        )
        .route("/api/policy/preset", post(post_policy_preset))
        .route("/api/browser/recipes", get(get_browser_recipes))
        .route("/api/browser/recipes/{name}", delete(delete_browser_recipe))
        .route(
            "/api/browser/recipes/{name}/run",
            post(post_run_browser_recipe),
        )
        .route("/api/health", get(get_health))
        .route("/api/telemetry", get(get_telemetry))
        .route("/api/control/kill-switch", post(post_kill_switch))
        .route("/api/sidecar/models", get(get_sidecar_models))
        .route("/api/sidecar/probe", get(get_sidecar_probe))
        .route("/api/sidecar/unload", post(post_sidecar_unload))
        .route("/api/studio/doctor", get(get_studio_doctor))
        .route(
            "/api/studio/jobs",
            get(get_studio_jobs).post(post_studio_job),
        )
        .route("/api/studio/jobs/{id}", get(get_studio_job_by_id))
        .route("/api/studio/project/open", post(post_studio_project_open))
        .route(
            "/api/studio/project/config",
            axum::routing::put(put_studio_project_config),
        )
        .route(
            "/api/studio/project/shotlist",
            axum::routing::put(put_studio_project_shotlist),
        )
        .route("/api/studio/audit-visual", post(post_studio_audit_visual))
        .route("/studio-preview/{*path}", get(get_studio_preview))
        .route("/ws/telemetry", get(ws_telemetry))
        .route("/api/handoff", post(post_handoff))
        .route("/api/run", post(post_run))
        .route("/api/rules", get(get_rules).post(post_rules))
        .layer(middleware::from_fn_with_state(state.clone(), csrf_guard))
        .with_state(state)
}

pub async fn serve_panel(workspace: PathBuf, rules_dir: PathBuf, port: u16) -> Result<()> {
    record_recent_workspace(&workspace);
    let state = new_app_state(workspace, rules_dir, generate_session_token());
    let app = build_router(state);

    let addr = format!("127.0.0.1:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("pctx panel listening on http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

/// Starts the pctx v4 daemon serving both the control panel and the v4 REST API.
/// Writes the session token atomically to `~/.pctx/daemon.token` (mode `0600` on Unix).
pub async fn serve_daemon(workspace: PathBuf, rules_dir: PathBuf, port: u16) -> Result<()> {
    record_recent_workspace(&workspace);
    let token = generate_session_token();
    let token_path = daemon_token_path();
    write_daemon_token(&token_path, &token)?;
    let state = new_app_state(workspace, rules_dir, token);
    let app = build_router(state);

    let addr = format!("127.0.0.1:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(
        "pctx daemon listening on http://{addr} (token: {})",
        token_path.display()
    );
    axum::serve(listener, app).await?;
    Ok(())
}

async fn index_html(State(st): State<Arc<AppState>>) -> Html<String> {
    Html(PANEL_HTML.replace("__PCTX_TOKEN__", &st.session_token))
}

fn read_runs(workspace: &std::path::Path) -> Vec<RunMetric> {
    let path = workspace.join("runs").join("metrics.jsonl");
    let raw = fs::read_to_string(path).unwrap_or_default();
    raw.lines()
        .filter_map(|l| serde_json::from_str::<RunMetric>(l).ok())
        .collect()
}

#[derive(Deserialize, Default)]
struct WsQuery {
    workspace: Option<PathBuf>,
    seeds: Option<String>,
    depth: Option<usize>,
    since_seq: Option<u64>,
    q: Option<String>,
}

fn recent_workspaces_path() -> Option<PathBuf> {
    crate::paths::try_home_dir().map(|h| h.join(".pctx").join("recent_workspaces.json"))
}

fn load_recent_workspaces() -> Vec<String> {
    let Some(p) = recent_workspaces_path() else {
        return Vec::new();
    };
    fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
}

fn record_recent_workspace(ws: &Path) {
    let Some(p) = recent_workspaces_path() else {
        return;
    };
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let canon = ws.to_string_lossy().to_string();
    let canon_key = norm_ws_key(ws);
    let mut list = load_recent_workspaces();
    list.retain(|x| norm_ws_key(Path::new(x)) != canon_key);
    list.insert(0, canon);
    list.truncate(20);
    if let Ok(json) = serde_json::to_string_pretty(&list) {
        let _ = fs::write(p, json);
    }
}

fn detect_project_marker(dir: &Path) -> Option<&'static str> {
    if dir.join("Cargo.toml").is_file() {
        return Some("Rust");
    }
    if dir.join("pubspec.yaml").is_file() {
        return Some("Flutter/Dart");
    }
    if dir.join("package.json").is_file() {
        return Some("Node/TS");
    }
    if dir.join("pyproject.toml").is_file() || dir.join("manage.py").is_file() {
        return Some("Python");
    }
    if dir.join("go.mod").is_file() {
        return Some("Go");
    }
    if dir.join("CMakeLists.txt").is_file() || dir.join("Makefile").is_file() {
        return Some("C/C++");
    }
    if dir.join(".git").exists()
        || dir.join(".pctx").exists()
        || dir.join("runs").exists()
        || dir.join("src").is_dir()
        || dir.join("AGENTS.md").is_file()
        || dir.join(".serena").is_dir()
        || dir.join("graphify-out").is_dir()
    {
        return Some("Repo");
    }
    None
}

fn norm_ws_key(p: &Path) -> String {
    let s = p
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    #[cfg(windows)]
    {
        s.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        s
    }
}

async fn get_workspaces(State(st): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let active = resolve_ws(&st, None);
    let mut found: BTreeMap<String, serde_json::Value> = BTreeMap::new();

    let mut add_candidate = |p: &Path| {
        if !p.is_dir() {
            return;
        }
        let clean = p
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_string();
        let key = norm_ws_key(p);
        if found.contains_key(&key) {
            return;
        }
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace");
        let lang = detect_project_marker(p).unwrap_or("Folder");
        let has_pctx = p.join(".pctx").exists() || p.join("runs").exists();
        let has_git = p.join(".git").exists();
        found.insert(
            key,
            serde_json::json!({
                "name": name,
                "path": clean,
                "lang": lang,
                "has_pctx": has_pctx,
                "has_git": has_git,
            }),
        );
    };

    add_candidate(&active);
    for recent in load_recent_workspaces() {
        add_candidate(Path::new(&recent));
    }

    if let Some(h) = crate::paths::try_home_dir() {
        for root in [
            h.join("Desktop"),
            h.join("Downloads"),
            h.join("Documents"),
            h.join("Projects"),
            h.join("source").join("repos"),
            h.join("OneDrive").join("Desktop"),
            h.join("OneDrive").join("Documents"),
        ] {
            if let Ok(entries) = fs::read_dir(&root) {
                for ent in entries.flatten().take(250) {
                    let p = ent.path();
                    if p.is_dir() && detect_project_marker(&p).is_some() {
                        add_candidate(&p);
                    }
                }
            }
        }
    }

    let mut list: Vec<serde_json::Value> = found.into_values().collect();
    let active_str = active.to_string_lossy().to_string();
    let active_key = norm_ws_key(&active);
    list.sort_by(|a, b| {
        let ap = a.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let bp = b.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let a_act = norm_ws_key(Path::new(ap)) == active_key;
        let b_act = norm_ws_key(Path::new(bp)) == active_key;
        b_act
            .cmp(&a_act)
            .then_with(|| {
                let a_p = a.get("has_pctx").and_then(|v| v.as_bool()).unwrap_or(false);
                let b_p = b.get("has_pctx").and_then(|v| v.as_bool()).unwrap_or(false);
                b_p.cmp(&a_p)
            })
            .then_with(|| ap.cmp(bp))
    });

    Json(serde_json::json!({
        "active": active_str,
        "workspaces": list,
    }))
}

#[derive(Deserialize)]
struct SelectWsReq {
    path: String,
}

async fn post_select_workspace(
    State(st): State<Arc<AppState>>,
    Json(body): Json<SelectWsReq>,
) -> impl IntoResponse {
    let p = PathBuf::from(body.path.trim());
    if !p.is_dir() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "Diretório não encontrado" })),
        );
    }
    if let Ok(mut g) = st.workspace.write() {
        *g = p.clone();
    }
    record_recent_workspace(&p);
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "workspace": p.to_string_lossy() })),
    )
}

async fn get_metrics(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<Vec<RunMetric>> {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    Json(read_runs(&ws))
}

async fn get_graph(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<serde_json::Value> {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    let seeds: Vec<String> = q
        .seeds
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let depth = q.depth.unwrap_or(2);
    match query_workspace_graph(&ws, &seeds, depth, 8192) {
        Ok(res) => Json(serde_json::to_value(res).unwrap_or_default()),
        Err(e) => Json(serde_json::json!({ "error": e.to_string() })),
    }
}

async fn get_memory(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<serde_json::Value> {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    if let Some(query_str) = q.q.as_deref().filter(|s| !s.trim().is_empty()) {
        match mem_search(&ws, query_str, None, 30, 16384) {
            Ok(entries) => Json(
                serde_json::json!({ "latest_seq": entries.first().map(|e| e.seq).unwrap_or(0), "entries": entries }),
            ),
            Err(e) => Json(serde_json::json!({ "error": e.to_string() })),
        }
    } else {
        match mem_sync(&ws, q.since_seq.unwrap_or(0), None, 16384) {
            Ok((latest_seq, entries)) => {
                Json(serde_json::json!({ "latest_seq": latest_seq, "entries": entries }))
            }
            Err(e) => Json(serde_json::json!({ "error": e.to_string() })),
        }
    }
}

#[derive(Deserialize)]
struct MemPutReq {
    #[serde(default = "default_agent")]
    agent_id: String,
    #[serde(default = "default_ns")]
    namespace: String,
    key: String,
    value: String,
}
fn default_agent() -> String {
    "user-panel".to_string()
}
fn default_ns() -> String {
    "shared".to_string()
}

async fn post_memory(
    State(st): State<Arc<AppState>>,
    Json(body): Json<MemPutReq>,
) -> impl IntoResponse {
    let ws = resolve_ws(&st, None);
    if body.key.trim().is_empty() || body.value.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "key e value obrigatórios" })),
        );
    }
    match mem_put(
        &ws,
        &body.agent_id,
        &body.namespace,
        &body.key,
        &body.value,
        None,
    ) {
        Ok(seq) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "seq": seq })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

fn update_transcript_stats_from_line(state: &mut TranscriptTailState, line: &str) {
    if line.contains("\"USER_INPUT\"") {
        state.user_msgs += 1;
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            if let Some(c) = v.get("content").and_then(|x| x.as_str()) {
                let clean = c
                    .replace("<USER_REQUEST>", "")
                    .replace("</USER_REQUEST>", "");
                let trimmed = clean.trim();
                if !trimmed.is_empty() {
                    state.last_prompt = trimmed.chars().take(120).collect();
                }
            }
        }
    } else if line.contains("\"PLANNER_RESPONSE\"") {
        state.planner_turns += 1;
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            if let Some(m) = v.get("model").and_then(|x| x.as_str()) {
                state.last_model = m.to_string();
            }
        }
    }
    if line.contains("pctx_") {
        state.pctx_calls += 1;
    }
    if line.contains("\"swarm\"") || line.contains("swarm_") {
        state.swarm_calls += 1;
    }
    if line.contains("invoke_subagent") {
        state.subagents += 1;
    }
}

/// Incrementally tails a `transcript.jsonl` file using a cached byte offset.
/// Resets automatically if the file shrinks or rotates.
/// Returns `(bytes_read_this_call, accumulated_stats)`.
fn read_transcript_incremental(
    cache: &TranscriptTailCache,
    path: &Path,
) -> (u64, TranscriptTailState) {
    let file_len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.entry(path.to_path_buf()).or_default();

    // Reset if file shrank or rotated.
    if file_len < entry.offset {
        *entry = TranscriptTailState::default();
    }

    let mut bytes_read = 0u64;
    if file_len > entry.offset {
        if let Ok(file) = fs::File::open(path) {
            let mut reader = BufReader::new(file);
            if reader.seek(SeekFrom::Start(entry.offset)).is_ok() {
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(n) => {
                            let n_u64 = n as u64;
                            bytes_read += n_u64;
                            entry.offset += n_u64;
                            update_transcript_stats_from_line(entry, &line);
                        }
                        Err(_) => break,
                    }
                }
            }
        }
    }

    (bytes_read, entry.clone())
}

async fn get_swarm(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<serde_json::Value> {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    let (latest_seq, entries) = mem_sync(&ws, 0, None, 16384).unwrap_or((0, Vec::new()));

    let mut sessions = Vec::new();
    if let Some(home) = crate::paths::try_home_dir() {
        let brain_dir = home.join(".gemini").join("antigravity").join("brain");
        if let Ok(rd) = fs::read_dir(&brain_dir) {
            let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = rd
                .flatten()
                .filter_map(|e| {
                    let p = e.path();
                    if !p.is_dir() {
                        return None;
                    }
                    let log = p
                        .join(".system_generated")
                        .join("logs")
                        .join("transcript.jsonl");
                    if !log.is_file() {
                        return None;
                    }
                    let mtime = fs::metadata(&log).and_then(|m| m.modified()).ok()?;
                    Some((mtime, p))
                })
                .collect();
            dirs.sort_by_key(|d| std::cmp::Reverse(d.0));

            for (_, p) in dirs.into_iter().take(12) {
                let cid = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
                let log = p
                    .join(".system_generated")
                    .join("logs")
                    .join("transcript.jsonl");
                let (_, stats) = read_transcript_incremental(&st.transcript_tail_cache, &log);

                sessions.push(serde_json::json!({
                    "id": cid,
                    "short_id": cid.chars().take(8).collect::<String>(),
                    "user_msgs": stats.user_msgs,
                    "planner_turns": stats.planner_turns,
                    "pctx_calls": stats.pctx_calls,
                    "swarm_calls": stats.swarm_calls,
                    "subagents": stats.subagents,
                    "model": stats.last_model,
                    "last_prompt": stats.last_prompt,
                }));
            }
        }
    }

    Json(serde_json::json!({
        "workspace": ws.to_string_lossy(),
        "latest_seq": latest_seq,
        "blackboard": entries,
        "sessions": sessions,
    }))
}

async fn get_policy(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<serde_json::Value> {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    let policy = Policy::load_for_workspace(&ws);
    Json(serde_json::to_value(policy).unwrap_or_default())
}

async fn put_policy(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
    Json(policy): Json<Policy>,
) -> impl IntoResponse {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    match Policy::save_atomic(&ws, &policy) {
        Ok(path) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "path": path.to_string_lossy(),
                "policy": policy,
            })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct PolicyPresetReq {
    preset: String,
}

async fn post_policy_preset(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
    Json(body): Json<PolicyPresetReq>,
) -> impl IntoResponse {
    let preset = match body.preset.trim().to_ascii_lowercase().as_str() {
        "observe" => PolicyPreset::Observe,
        "balanced" => PolicyPreset::Balanced,
        "economy" => PolicyPreset::Economy,
        "fortress" => PolicyPreset::Fortress,
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "ok": false,
                    "error": format!("unknown preset '{other}' (expected observe|balanced|economy|fortress)")
                })),
            );
        }
    };
    let ws = resolve_ws(&st, q.workspace.as_deref());
    let policy = Policy::for_preset(preset);
    match Policy::save_atomic(&ws, &policy) {
        Ok(path) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "preset": preset.as_str(),
                "path": path.to_string_lossy(),
                "policy": policy,
            })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

fn collect_session_dirs(root: &Path, source: &str, out: &mut Vec<serde_json::Value>) {
    let Ok(rd) = fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let session_id = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown")
            .to_string();
        if let Ok((fm, _)) = read_orchestrator(&dir) {
            out.push(serde_json::json!({
                "session_id": fm.session_id,
                "project": fm.project,
                "source": source,
                "path": dir.to_string_lossy(),
                "tasks": fm.tasks,
            }));
        } else {
            out.push(serde_json::json!({
                "session_id": session_id,
                "source": source,
                "path": dir.to_string_lossy(),
                "tasks": [],
            }));
        }
    }
}

async fn get_swarm_sessions(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<serde_json::Value> {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    let mut sessions = Vec::new();

    if let Ok(store) = BrainStore::open_readonly(&ws) {
        if let Ok(mut stmt) = store.conn().prepare(
            "SELECT session_id, workspace_slug, dag_json, current_epoch, status, created_at, updated_at
             FROM swarm_sessions ORDER BY updated_at DESC LIMIT 50",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| {
                let dag_raw: String = row.get(2)?;
                let dag: serde_json::Value =
                    serde_json::from_str(&dag_raw).unwrap_or(serde_json::json!([]));
                Ok(serde_json::json!({
                    "session_id": row.get::<_, String>(0)?,
                    "workspace_slug": row.get::<_, String>(1)?,
                    "dag": dag,
                    "current_epoch": row.get::<_, i64>(3)?,
                    "status": row.get::<_, String>(4)?,
                    "created_at": row.get::<_, i64>(5)?,
                    "updated_at": row.get::<_, i64>(6)?,
                    "source": "sqlite",
                }))
            }) {
                for r in rows.flatten() {
                    sessions.push(r);
                }
            }
        }
    }

    collect_session_dirs(
        &ws.join(".pctx").join("sessions"),
        "workspace",
        &mut sessions,
    );
    let vdir = resolve_vault_dir(None);
    if vdir.is_dir() {
        let slug = resolve_project(&vdir, &ws, None);
        collect_session_dirs(
            &vdir.join("01_projects").join(slug).join("sessions"),
            "vault",
            &mut sessions,
        );
    }

    Json(serde_json::json!({
        "workspace": ws.to_string_lossy(),
        "sessions": sessions,
    }))
}

async fn get_swarm_blackboard(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<serde_json::Value> {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    match mem_sync(&ws, q.since_seq.unwrap_or(0), None, 32768) {
        Ok((latest_seq, entries)) => Json(serde_json::json!({
            "workspace": ws.to_string_lossy(),
            "latest_seq": latest_seq,
            "entries": entries,
        })),
        Err(e) => Json(serde_json::json!({
            "workspace": ws.to_string_lossy(),
            "latest_seq": 0,
            "entries": [],
            "error": e.to_string(),
        })),
    }
}

async fn get_browser_recipes(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<serde_json::Value> {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    let mut recipes = Vec::new();
    if let Ok(store) = BrainStore::open_readonly(&ws) {
        if let Ok(mut stmt) = store.conn().prepare(
            "SELECT id, name, url_pattern, steps_json, fallbacks_json, success_count, fail_count, last_used_at
             FROM browser_recipes ORDER BY name ASC",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| {
                let steps_raw: String = row.get(3)?;
                let fallbacks_raw: String = row.get(4)?;
                Ok(serde_json::json!({
                    "id": row.get::<_, i64>(0)?,
                    "name": row.get::<_, String>(1)?,
                    "url_pattern": row.get::<_, String>(2)?,
                    "steps": serde_json::from_str::<serde_json::Value>(&steps_raw).unwrap_or(serde_json::json!([])),
                    "fallbacks": serde_json::from_str::<serde_json::Value>(&fallbacks_raw).unwrap_or(serde_json::json!([])),
                    "success_count": row.get::<_, i64>(5)?,
                    "fail_count": row.get::<_, i64>(6)?,
                    "last_used_at": row.get::<_, Option<i64>>(7)?,
                }))
            }) {
                for r in rows.flatten() {
                    recipes.push(r);
                }
            }
        }
    }
    Json(serde_json::json!({
        "workspace": ws.to_string_lossy(),
        "recipes": recipes,
    }))
}

async fn delete_browser_recipe(
    State(st): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
    Query(q): Query<WsQuery>,
) -> impl IntoResponse {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    match BrainStore::open(&ws) {
        Ok(store) => match store
            .conn()
            .execute("DELETE FROM browser_recipes WHERE name = ?1", [&name])
        {
            Ok(0) => (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "ok": false, "error": "recipe not found", "name": name })),
            ),
            Ok(deleted) => (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "deleted": deleted, "name": name })),
            ),
            Err(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
            ),
        },
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

fn build_telemetry_payload(st: &AppState, ws: &Path) -> serde_json::Value {
    let policy = Policy::load_for_workspace(ws);
    let session_health = compute_session_health(ws);
    let runs = read_runs(ws);
    let paused = st.paused.load(Ordering::Relaxed);
    let total_repo_bytes: usize = runs.iter().map(|r| r.total_repo_bytes).sum();
    let total_sent_bytes: usize = runs.iter().map(|r| r.refined_bytes + r.context_bytes).sum();
    let saved_pct = if total_repo_bytes > 0 {
        ((total_repo_bytes.saturating_sub(total_sent_bytes)) as f64 / total_repo_bytes as f64)
            * 100.0
    } else {
        0.0
    };
    serde_json::json!({
        "ok": true,
        "workspace": ws.display().to_string(),
        "preset": policy.preset,
        "paused": paused,
        "runs_count": runs.len(),
        "tokens_saved_pct": (saved_pct * 10.0).round() / 10.0,
        "total_repo_bytes": total_repo_bytes,
        "total_sent_bytes": total_sent_bytes,
        "session_health": session_health,
        "policy": policy,
    })
}

async fn get_health(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<serde_json::Value> {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    let paused = st.paused.load(Ordering::Relaxed);
    let token_path = daemon_token_path();
    Json(serde_json::json!({
        "ok": true,
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "paused": paused,
        "workspace": ws.display().to_string(),
        "token_path": token_path.display().to_string(),
    }))
}

async fn get_telemetry(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<serde_json::Value> {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    Json(build_telemetry_payload(&st, &ws))
}

#[derive(Deserialize)]
struct KillSwitchRequest {
    paused: bool,
}

async fn post_kill_switch(
    State(st): State<Arc<AppState>>,
    Json(req): Json<KillSwitchRequest>,
) -> Json<serde_json::Value> {
    st.paused.store(req.paused, Ordering::Relaxed);
    Json(serde_json::json!({
        "ok": true,
        "paused": req.paused,
    }))
}

async fn post_run_browser_recipe(
    State(st): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
    Query(q): Query<WsQuery>,
) -> impl IntoResponse {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    let policy = Policy::load_for_workspace(&ws);
    let max_tokens = policy.budgets.browser_snapshot_max_tokens;
    let store = match BrainStore::open(&ws) {
        Ok(s) => s,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
            );
        }
    };
    let row: std::result::Result<(String, String), rusqlite::Error> = store.conn().query_row(
        "SELECT url_pattern, steps_json FROM browser_recipes WHERE name = ?1",
        [&name],
        |r| Ok((r.get(0)?, r.get(1)?)),
    );
    let (url_pattern, steps_json) = match row {
        Ok(r) => r,
        Err(rusqlite::Error::QueryReturnedNoRows) => {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({
                    "ok": false,
                    "error": "recipe not found",
                    "name": name,
                })),
            );
        }
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
            );
        }
    };

    let steps: Vec<pctx_browser::playbook::PlaybookStep> = match serde_json::from_str(&steps_json) {
        Ok(s) => s,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "ok": false,
                    "error": format!("invalid recipe steps_json: {e}"),
                    "name": name,
                })),
            );
        }
    };
    let playbook = pctx_browser::playbook::Playbook {
        name: name.clone(),
        description: None,
        url_pattern: Some(url_pattern),
        steps,
        max_retries_per_step: None,
    };

    let cfg = pctx_browser::cdp::CdpConfig::from_env();
    let cdp_url = cfg.cdp_url.clone();
    let exec_res = tokio::task::spawn_blocking(move || {
        match pctx_browser::WsCdpTransport::from_config(&cfg) {
            Ok(mut transport) => {
                let runner = pctx_browser::runner::PlaybookRunner::default();
                let res = runner.execute(&mut transport, &playbook, max_tokens);
                Ok(res)
            }
            Err(e) => Err(e.to_string()),
        }
    })
    .await;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    match exec_res {
        Ok(Ok(result)) => {
            if result.ok {
                let _ = store.conn().execute(
                    "UPDATE browser_recipes SET success_count = success_count + 1, last_used_at = ?2 WHERE name = ?1",
                    rusqlite::params![name, now],
                );
            } else {
                let _ = store.conn().execute(
                    "UPDATE browser_recipes SET fail_count = fail_count + 1, last_used_at = ?2 WHERE name = ?1",
                    rusqlite::params![name, now],
                );
            }
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": result.ok,
                    "name": name,
                    "result": result,
                })),
            )
        }
        Ok(Err(err)) => {
            let _ = store.conn().execute(
                "UPDATE browser_recipes SET last_used_at = ?2 WHERE name = ?1",
                rusqlite::params![name, now],
            );
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": false,
                    "status": "cdp_unavailable",
                    "name": name,
                    "cdp_url": cdp_url,
                    "error": err,
                })),
            )
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn get_sidecar_probe() -> Json<serde_json::Value> {
    let rec = pctx_sidecar::probe::probe_system();
    Json(serde_json::json!({
        "ok": true,
        "probe": rec,
        "inference_runtime": "planned_v4.1",
        "note": "Model cache & SHA-256 verification are active; native onnx/slm inference (ort / llama-cpp-2) arrives in v4.1.",
    }))
}

async fn get_sidecar_models() -> Json<serde_json::Value> {
    let rec = pctx_sidecar::probe::probe_system();
    let dir = pctx_sidecar::models::models_dir();
    let models = pctx_sidecar::models::list_model_status(&rec);
    Json(serde_json::json!({
        "ok": true,
        "profile": rec.profile,
        "models_dir": dir.display().to_string(),
        "models": models,
        "inference_runtime": "planned_v4.1",
        "note": "Model download/cache/SHA-256 is active; native onnx/slm inference (ort / llama-cpp-2) arrives in v4.1.",
    }))
}

#[derive(Deserialize, Default)]
struct UnloadSidecarRequest {
    #[serde(default)]
    model_id: Option<String>,
    #[serde(default)]
    all_idle: bool,
}

async fn post_sidecar_unload(Json(req): Json<UnloadSidecarRequest>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "ok": true,
        "unloaded": true,
        "model_id": req.model_id,
        "all_idle": req.all_idle,
        "inference_runtime": "planned_v4.1",
        "note": "Native onnx/slm inference runtime (ort / llama-cpp-2) arrives in v4.1; nothing is resident in RAM.",
    }))
}

async fn get_studio_doctor() -> Json<serde_json::Value> {
    let report = tokio::task::spawn_blocking(pctx_studio::doctor::probe_studio)
        .await
        .unwrap_or_else(|_| pctx_studio::doctor::probe_studio());
    Json(serde_json::to_value(report).unwrap_or_else(|_| serde_json::json!({ "ok": false })))
}

async fn get_studio_jobs(State(st): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let jobs = st.studio_jobs.list();
    Json(serde_json::json!({ "jobs": jobs }))
}

async fn get_studio_job_by_id(
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match st.studio_jobs.get(&id) {
        Some(job) => (StatusCode::OK, Json(serde_json::to_value(job).unwrap())).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": format!("job not found: {id}") })),
        )
            .into_response(),
    }
}

async fn post_studio_job(
    State(st): State<Arc<AppState>>,
    Json(req): Json<pctx_studio::jobs::StudioJobRequest>,
) -> Response {
    match st.studio_jobs.enqueue(req) {
        Ok(rec) => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({
                "job_id": rec.job_id,
                "status": rec.status,
                "kind": rec.kind,
            })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct StudioOpenRequest {
    project_dir: String,
}

#[derive(Debug, Deserialize)]
struct StudioConfigSaveRequest {
    #[serde(default)]
    project_dir: Option<String>,
    config: pctx_studio::schema::StudioConfig,
}

#[derive(Debug, Deserialize)]
struct StudioShotlistSaveRequest {
    #[serde(default)]
    project_dir: Option<String>,
    shotlist: pctx_studio::schema::Shotlist,
}

fn studio_mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("glb") => "model/gltf-binary",
        Some("gltf") => "model/gltf+json",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        _ => "application/octet-stream",
    }
}

fn is_allowed_studio_root(st: &AppState, candidate: &Path) -> bool {
    let Ok(canon) = fs::canonicalize(candidate) else {
        return false;
    };
    if let Some(name) = canon.file_name().and_then(|n| n.to_str()) {
        if canon.starts_with(std::env::temp_dir()) && name.starts_with("pctx-") {
            return true;
        }
    }
    if canon.starts_with("/tmp/pctx-") {
        return true;
    }
    let ws = st.workspace.read().map(|g| g.clone()).unwrap_or_default();
    if let Ok(ws_canon) = fs::canonicalize(&ws) {
        if canon.starts_with(&ws_canon) {
            return true;
        }
        let policy = Policy::load_for_workspace(&ws);
        for root in policy.acl.allowed_roots {
            let p = PathBuf::from(root);
            let full = if p.is_absolute() { p } else { ws_canon.join(p) };
            if let Ok(r_canon) = fs::canonicalize(full) {
                if canon.starts_with(&r_canon) {
                    return true;
                }
            }
        }
    }
    false
}

fn resolve_studio_project_dir(
    st: &AppState,
    explicit: Option<&str>,
) -> std::result::Result<PathBuf, (StatusCode, String)> {
    if let Some(raw) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(raw);
        let canon = fs::canonicalize(&p).map_err(|_| {
            (
                StatusCode::BAD_REQUEST,
                format!("project_dir not found: {raw}"),
            )
        })?;
        if !canon.is_dir() {
            return Err((
                StatusCode::BAD_REQUEST,
                "project_dir must be a directory".into(),
            ));
        }
        if !is_allowed_studio_root(st, &canon) {
            return Err((
                StatusCode::FORBIDDEN,
                "project_dir is outside allowed_roots and /tmp/pctx-*".into(),
            ));
        }
        return Ok(canon);
    }
    st.studio_preview_root
        .read()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "no active studio project open".into(),
            )
        })
}

fn list_studio_assets(dir: &Path) -> Vec<serde_json::Value> {
    let assets_dir = dir.join("assets");
    let Ok(rd) = fs::read_dir(assets_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                let bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                out.push(serde_json::json!({
                    "name": name,
                    "path": format!("assets/{name}"),
                    "bytes": bytes,
                    "url": format!("/studio-preview/assets/{name}"),
                }));
            }
        }
    }
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    out
}

async fn post_studio_project_open(
    State(st): State<Arc<AppState>>,
    Json(req): Json<StudioOpenRequest>,
) -> Response {
    let canon = match resolve_studio_project_dir(&st, Some(&req.project_dir)) {
        Ok(p) => p,
        Err((code, msg)) => {
            return (code, Json(serde_json::json!({ "ok": false, "error": msg }))).into_response();
        }
    };
    if let Ok(mut guard) = st.studio_preview_root.write() {
        *guard = Some(canon.clone());
    }
    let shotlist = pctx_studio::schema::Shotlist::load(&canon.join("shotlist.json")).ok();
    let config = pctx_studio::schema::StudioConfig::load(&canon.join("studio.config.json")).ok();
    let assets = list_studio_assets(&canon);
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "project_dir": canon.display().to_string(),
            "preview_url": "/studio-preview/index.html",
            "shotlist": shotlist,
            "config": config,
            "assets": assets,
        })),
    )
        .into_response()
}

async fn put_studio_project_config(
    State(st): State<Arc<AppState>>,
    Json(req): Json<StudioConfigSaveRequest>,
) -> Response {
    let canon = match resolve_studio_project_dir(&st, req.project_dir.as_deref()) {
        Ok(p) => p,
        Err((code, msg)) => {
            return (code, Json(serde_json::json!({ "ok": false, "error": msg }))).into_response();
        }
    };
    if let Err(err) = req.config.validate() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response();
    }
    let target = canon.join("studio.config.json");
    let json_text = match serde_json::to_string_pretty(&req.config) {
        Ok(s) => s,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
            )
                .into_response();
        }
    };
    if let Err(err) = atomic_write_file(&target, &json_text) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response();
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "path": target.display().to_string(), "config": req.config })),
    )
        .into_response()
}

async fn put_studio_project_shotlist(
    State(st): State<Arc<AppState>>,
    Json(req): Json<StudioShotlistSaveRequest>,
) -> Response {
    let canon = match resolve_studio_project_dir(&st, req.project_dir.as_deref()) {
        Ok(p) => p,
        Err((code, msg)) => {
            return (code, Json(serde_json::json!({ "ok": false, "error": msg }))).into_response();
        }
    };
    if let Err(err) = req.shotlist.validate() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response();
    }
    let target = canon.join("shotlist.json");
    let json_text = match serde_json::to_string_pretty(&req.shotlist) {
        Ok(s) => s,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
            )
                .into_response();
        }
    };
    if let Err(err) = atomic_write_file(&target, &json_text) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response();
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "path": target.display().to_string(), "shotlist": req.shotlist })),
    )
        .into_response()
}

async fn get_studio_preview(
    State(st): State<Arc<AppState>>,
    AxumPath(rel): AxumPath<String>,
) -> Response {
    let Some(root) = st.studio_preview_root.read().ok().and_then(|g| g.clone()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "no studio preview project open" })),
        )
            .into_response();
    };
    // Reject obvious traversal tokens upfront.
    if rel.contains("..") || rel.contains('\\') || rel.starts_with('/') {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "ok": false, "error": "path traversal blocked" })),
        )
            .into_response();
    }
    let candidate = if rel.is_empty() {
        root.join("index.html")
    } else {
        root.join(&rel)
    };
    let Ok(root_canon) = fs::canonicalize(&root) else {
        return (StatusCode::NOT_FOUND, "preview root unavailable").into_response();
    };
    let Ok(file_canon) = fs::canonicalize(&candidate) else {
        return (StatusCode::NOT_FOUND, "file not found").into_response();
    };
    if !file_canon.starts_with(&root_canon) || !file_canon.is_file() {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "ok": false, "error": "forbidden path" })),
        )
            .into_response();
    }
    let Ok(bytes) = fs::read(&file_canon) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "failed to read file").into_response();
    };
    let mime = studio_mime_for(&file_canon);
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
struct StudioAuditRequest {
    url: String,
    out_dir: String,
    #[serde(default)]
    cdp_url: Option<String>,
}

async fn post_studio_audit_visual(Json(req): Json<StudioAuditRequest>) -> Response {
    let endpoint = req
        .cdp_url
        .unwrap_or_else(|| pctx_browser::CdpConfig::from_env().cdp_url);
    let url = req.url;
    let out_dir = PathBuf::from(req.out_dir);
    let viewports = pctx_browser::AuditViewport::defaults();
    let res = tokio::task::spawn_blocking(move || {
        pctx_browser::run_visual_audit(&endpoint, &url, &out_dir, &viewports)
    })
    .await;
    match res {
        Ok(Ok(report)) => {
            (StatusCode::OK, Json(serde_json::to_value(report).unwrap())).into_response()
        }
        Ok(Err(err)) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn ws_telemetry(
    ws_upgrade: WebSocketUpgrade,
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Response {
    let ws_path = resolve_ws(&st, q.workspace.as_deref());
    ws_upgrade.on_upgrade(move |socket| handle_ws_telemetry(socket, st, ws_path))
}

async fn handle_ws_telemetry(mut socket: WebSocket, st: Arc<AppState>, ws_path: PathBuf) {
    let initial = build_telemetry_payload(&st, &ws_path);
    if socket
        .send(Message::Text(initial.to_string().into()))
        .await
        .is_err()
    {
        return;
    }

    let mut studio_rx = st.studio_jobs.subscribe();

    loop {
        tokio::select! {
            ev = studio_rx.recv() => {
                match ev {
                    Ok(payload) => {
                        if socket.send(Message::Text(payload.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = socket.recv() => {
                let Some(Ok(msg)) = incoming else {
                    break;
                };
                match msg {
                    Message::Text(txt) => {
                        if txt.contains("refresh") {
                            let payload = build_telemetry_payload(&st, &ws_path);
                            if socket
                                .send(Message::Text(payload.to_string().into()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                    Message::Ping(bytes) => {
                        if socket.send(Message::Pong(bytes)).await.is_err() {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        }
    }
}

async fn get_dashboard(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<serde_json::Value> {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    let runs = read_runs(&ws);
    let profile = load_profile(&st.rules_dir);
    let session_health = compute_session_health(&ws);
    let ws_name = ws
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("workspace");
    Json(serde_json::json!({
        "workspace": ws.to_string_lossy(),
        "workspace_name": ws_name,
        "rules_dir": st.rules_dir.to_string_lossy(),
        "profile": profile,
        "runs": runs,
        "session_health": session_health,
    }))
}

fn compute_session_health(workspace: &std::path::Path) -> serde_json::Value {
    let mut history = load_session_history(workspace);
    let mut source = "session_tick";
    if history.is_empty() {
        let runs = read_runs(workspace);
        if runs.is_empty() {
            history.push(crate::core::math::TurnTelemetry {
                turn: 1,
                t_used: 1500,
                t_stale: 0,
                active_blocks: Vec::new(),
                active_files: Vec::new(),
                ast_symbols: Vec::new(),
                lexical_terms: Vec::new(),
                diagnostics: Vec::new(),
                edited_ranges: Vec::new(),
                is_short_corrective: false,
                handoff_fidelity: 0.95,
            });
            source = "baseline";
        } else {
            let mut cum_tokens = 0usize;
            for (idx, r) in runs
                .iter()
                .rev()
                .take(20)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .enumerate()
            {
                let turn_toks = (r.refined_bytes + r.context_bytes).div_ceil(4).max(120);
                cum_tokens += turn_toks;
                history.push(crate::core::math::TurnTelemetry {
                    turn: idx + 1,
                    t_used: cum_tokens,
                    t_stale: cum_tokens / 4,
                    active_blocks: Vec::new(),
                    active_files: r.selected_paths.clone(),
                    ast_symbols: Vec::new(),
                    lexical_terms: Vec::new(),
                    diagnostics: Vec::new(),
                    edited_ranges: Vec::new(),
                    is_short_corrective: false,
                    handoff_fidelity: 0.9,
                });
            }
            source = "estimated_from_runs";
        }
    }
    let cfg = ScorerConfig::default();
    let scorer = ContextScorer::new(cfg.clone());
    let solver = OptimalHorizonSolver::new(cfg);
    let breakdowns = scorer.evaluate_series(&history);
    let out = solver.solve(&history, &breakdowns);
    serde_json::json!({
        "source": source,
        "turns": history.len(),
        "breakdown": breakdowns.last(),
        "solver": out,
    })
}

async fn get_session(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<serde_json::Value> {
    let ws = resolve_ws(&st, q.workspace.as_deref());
    Json(compute_session_health(&ws))
}

#[derive(Deserialize)]
struct HandoffReq {
    #[serde(default = "default_next")]
    next_step: String,
    #[serde(default = "default_max_tokens")]
    max_tokens: usize,
}

fn default_next() -> String {
    "Continue next task".to_string()
}

fn default_max_tokens() -> usize {
    1500
}

async fn post_handoff(
    State(st): State<Arc<AppState>>,
    Json(body): Json<HandoffReq>,
) -> impl IntoResponse {
    let ws = resolve_ws(&st, None);
    match compile_workspace_handoff(&ws, &body.next_step, body.max_tokens) {
        Ok(art) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "handoff": art })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn post_run(
    State(st): State<Arc<AppState>>,
    Json(body): Json<RunRequest>,
) -> impl IntoResponse {
    if body.prompt.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "prompt cannot be empty" })),
        );
    }
    let ws = resolve_ws(&st, None);
    let ctx = Ctx {
        workspace: ws,
        rules_dir: st.rules_dir.clone(),
        artifact_path: body.artifact.filter(|s| !s.trim().is_empty()),
        profile: load_profile(&st.rules_dir),
    };
    match prepare(&body.prompt, &ctx) {
        Ok(pkg) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "package": pkg })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn get_rules(State(st): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let profiles = fs::read_to_string(st.rules_dir.join("profiles.toml"))
        .unwrap_or_else(|_| crate::rules::DEFAULT_PROFILES_TOML.to_string());
    let filler = fs::read_to_string(st.rules_dir.join("filler.toml"))
        .unwrap_or_else(|_| crate::rules::DEFAULT_FILLER_TOML.to_string());
    let entities = fs::read_to_string(st.rules_dir.join("entities.toml"))
        .unwrap_or_else(|_| crate::rules::DEFAULT_ENTITIES_TOML.to_string());
    Json(serde_json::json!({
        "profiles": profiles,
        "filler": filler,
        "entities": entities,
    }))
}

async fn post_rules(
    State(st): State<Arc<AppState>>,
    Json(body): Json<UpdateRules>,
) -> impl IntoResponse {
    for (name, content) in [
        ("profiles.toml", &body.profiles),
        ("filler.toml", &body.filler),
        ("entities.toml", &body.entities),
    ] {
        if !content.trim().is_empty() {
            if let Err(e) = toml::from_str::<toml::Value>(content) {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "ok": false, "error": format!("{name}: {e}") })),
                );
            }
        }
    }
    if let Err(e) = atomic_write_file(&st.rules_dir.join("profiles.toml"), &body.profiles) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        );
    }
    if let Err(e) = atomic_write_file(&st.rules_dir.join("filler.toml"), &body.filler) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        );
    }
    if let Err(e) = atomic_write_file(&st.rules_dir.join("entities.toml"), &body.entities) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        );
    }
    (StatusCode::OK, Json(serde_json::json!({ "ok": true })))
}

const PANEL_HTML: &str = r##"<!doctype html>
<html lang="pt-BR">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="pctx-token" content="__PCTX_TOKEN__">
<title>pctx — Painel de Inspeção</title>
<style>
:root{
  --bg:#f4f6f9;--card:#ffffff;--border:#e5e9f2;--text:#0f172a;--muted:#64748b;--soft:#94a3b8;
  --blue:#2563eb;--blue-bg:#eff6ff;--green:#15803d;--green-bg:#f0fdf4;--amber:#b45309;--amber-bg:#fffbeb;
  --rose:#be123c;--rose-bg:#fff1f2;--teal:#0f766e;--teal-bg:#f0fdfa;
  --radius:12px;--shadow:0 1px 2px rgba(15,23,42,.04);
}
*{box-sizing:border-box}
body{margin:0;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Inter,sans-serif;background:var(--bg);color:var(--text);font-size:13px;line-height:1.45}
.topbar{background:var(--card);border-bottom:1px solid var(--border);padding:10px 24px;display:flex;align-items:center;justify-content:space-between;position:sticky;top:0;z-index:20;gap:12px;flex-wrap:wrap}
.brand{display:flex;align-items:center;gap:10px;flex-wrap:wrap}
.brand h1{margin:0;font-size:17px;font-weight:700;letter-spacing:-.01em}
.ws-picker{display:inline-flex;align-items:center;gap:6px;background:#f8fafc;border:1px solid var(--border);border-radius:10px;padding:3px 8px}
.ws-select{border:0;background:transparent;font-size:12px;font-weight:600;color:#0f172a;outline:none;max-width:290px;cursor:pointer}
.nav-tabs{display:flex;gap:6px;background:var(--card);border-bottom:1px solid var(--border);padding:8px 24px;position:sticky;top:53px;z-index:19;overflow-x:auto}
.tab-btn{border:1px solid transparent;background:transparent;padding:6px 13px;border-radius:8px;font-size:12px;font-weight:600;color:var(--muted);cursor:pointer;display:inline-flex;align-items:center;gap:6px;white-space:nowrap}
.tab-btn:hover{background:#f1f5f9;color:var(--text)}
.tab-btn.active{background:var(--text);color:#fff}
.view-pane{display:none;flex-direction:column;gap:16px}
.view-pane.active{display:flex}
.split-2{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:14px}
.graph-wrap{border:1px solid var(--border);border-radius:10px;background:#fafcff;min-height:360px;position:relative;overflow:hidden}
.feed-list{display:flex;flex-direction:column;gap:8px;max-height:520px;overflow:auto}
.feed-item{border:1px solid var(--border);border-radius:10px;padding:10px 12px;background:#fff}
.feed-item.claim{border-left:3px solid var(--amber)}
.feed-item.decision{border-left:3px solid var(--blue)}
.feed-item.finding{border-left:3px solid var(--teal)}
.health-bar{height:10px;border-radius:999px;background:#e2e8f0;overflow:hidden;margin:8px 0}
.health-fill{height:100%;transition:width .25s}
.pill-ws{display:inline-flex;align-items:center;gap:6px;background:#f8fafc;border:1px solid var(--border);border-radius:999px;padding:4px 10px;font-size:12px;font-weight:500;color:#334155}
.dot-live{width:8px;height:8px;border-radius:50%;background:#16a34a;display:inline-block}
.dot-live.paused{background:#94a3b8}
.actions{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
.btn{display:inline-flex;align-items:center;gap:6px;border:1px solid var(--border);background:var(--card);color:#334155;border-radius:8px;padding:6px 12px;font-size:12px;font-weight:600;cursor:pointer;transition:.15s}
.btn:hover{background:#f8fafc;border-color:#cbd5e1}
.btn-primary{background:var(--text);color:#fff;border-color:var(--text)}
.btn-primary:hover{background:#1e293b}
.btn-teal{background:var(--teal-bg);color:var(--teal);border-color:#99f6e4}
.wrap{max-width:1380px;margin:0 auto;padding:20px 24px 40px;display:flex;flex-direction:column;gap:16px}
.kpi-grid{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:14px}
.card{background:var(--card);border:1px solid var(--border);border-radius:var(--radius);padding:16px 18px;box-shadow:var(--shadow)}
.kpi-head{display:flex;align-items:center;justify-content:space-between;margin-bottom:8px}
.kpi-label{font-size:11px;font-weight:700;letter-spacing:.05em;color:var(--muted);text-transform:uppercase}
.kpi-ico{width:26px;height:26px;border-radius:8px;display:flex;align-items:center;justify-content:center;font-size:13px;font-weight:700}
.kpi-val{font-size:28px;font-weight:700;letter-spacing:-.02em;color:var(--text);display:flex;align-items:baseline;gap:6px}
.kpi-unit{font-size:12px;font-weight:500;color:var(--muted)}
.kpi-sub{font-size:12px;color:var(--muted);margin-top:4px;min-height:18px}
.kpi-div{height:1px;background:#f1f5f9;margin:12px 0 10px}
.kpi-rows{display:flex;flex-direction:column;gap:5px}
.kpi-row{display:flex;justify-content:space-between;font-size:12px}
.kpi-row span:first-child{color:var(--muted)}
.kpi-row span:last-child{font-weight:600;color:#1e293b;font-variant-numeric:tabular-nums}
.charts-grid{display:grid;grid-template-columns:minmax(0,2fr) minmax(300px,1fr);gap:14px}
.card-head{display:flex;align-items:flex-start;justify-content:space-between;gap:12px;margin-bottom:12px}
.card-title{font-size:14px;font-weight:700;margin:0}
.card-sub{font-size:12px;color:var(--muted);margin-top:2px}
.seg{display:inline-flex;background:#f1f5f9;padding:3px;border-radius:8px;gap:2px}
.seg button{border:0;background:transparent;padding:4px 10px;border-radius:6px;font-size:11px;font-weight:600;color:var(--muted);cursor:pointer}
.seg button.active{background:var(--card);color:var(--text);box-shadow:0 1px 2px rgba(0,0,0,.06)}
.chart-box{position:relative;width:100%;height:240px}
.tooltip{position:absolute;pointer-events:none;background:#0f172a;color:#f8fafc;padding:8px 10px;border-radius:8px;font-size:11px;line-height:1.45;display:none;z-index:10;white-space:nowrap;box-shadow:0 6px 16px rgba(15,23,42,.2)}
.donut-wrap{display:flex;flex-direction:column;align-items:center;gap:12px}
.donut-legend{width:100%;display:flex;flex-direction:column;gap:8px;margin-top:4px}
.leg-item{display:flex;align-items:center;justify-content:space-between;font-size:12px}
.leg-left{display:flex;align-items:center;gap:8px;color:#334155;font-weight:500}
.leg-dot{width:9px;height:9px;border-radius:50%;display:inline-block}
.leg-val{font-weight:700;font-variant-numeric:tabular-nums}
.toolbar{display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap;margin-bottom:12px}
.search{border:1px solid var(--border);border-radius:8px;padding:6px 10px;font-size:12px;min-width:260px;outline:none}
.search:focus{border-color:var(--blue)}
table{width:100%;border-collapse:collapse;font-size:12px}
th{text-align:left;padding:9px 10px;color:var(--muted);font-weight:600;font-size:11px;text-transform:uppercase;letter-spacing:.04em;border-bottom:1px solid var(--border);background:#f8fafc}
td{padding:9px 10px;border-bottom:1px solid #f1f5f9;vertical-align:middle}
tr.run-row{cursor:pointer;transition:background .1s}
tr.run-row:hover{background:#f8fafc}
tr.run-row.selected{background:#eff6ff}
.badge{display:inline-flex;align-items:center;padding:2px 8px;border-radius:999px;font-size:11px;font-weight:600}
.b-prepare{background:var(--blue-bg);color:var(--blue)}
.b-expand{background:var(--amber-bg);color:var(--amber)}
.b-restore{background:var(--teal-bg);color:var(--teal)}
.b-stage{background:#f1f5f9;color:#334155;margin-right:4px;font-family:ui-monospace,Consolas,monospace;font-size:10px}
.mono{font-family:ui-monospace,SFMono-Regular,Consolas,monospace}
.trunc{max-width:300px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.drawer{margin-top:12px;border:1px solid var(--border);background:#f8fafc;border-radius:10px;padding:14px;display:none}
.drawer.open{display:block}
.drawer-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(260px,1fr));gap:12px;margin-top:10px}
.box{background:#fff;border:1px solid var(--border);border-radius:8px;padding:10px}
.box h4{margin:0 0 6px;font-size:11px;text-transform:uppercase;letter-spacing:.04em;color:var(--muted)}
pre{margin:0;white-space:pre-wrap;word-break:break-word;font-family:ui-monospace,Consolas,monospace;font-size:11.5px;color:#1e293b;max-height:180px;overflow:auto}
.modal-bg{position:fixed;inset:0;background:rgba(15,23,42,.45);display:none;align-items:center;justify-content:center;z-index:50;padding:16px}
.modal-bg.open{display:flex}
.modal{background:#fff;border-radius:14px;width:min(820px,100%);max-height:90vh;overflow:auto;padding:20px;box-shadow:0 20px 40px rgba(15,23,42,.2)}
.modal h3{margin:0 0 12px;font-size:16px}
textarea,input[type=text]{width:100%;border:1px solid var(--border);border-radius:8px;padding:8px 10px;font-family:ui-monospace,Consolas,monospace;font-size:12px;margin-top:4px}
textarea{min-height:120px}
.field{margin-bottom:12px}
.field label{font-size:12px;font-weight:600;color:#334155}
.msg{font-size:12px;margin-top:8px}
@media(max-width:1024px){.kpi-grid{grid-template-columns:repeat(2,1fr)}.charts-grid,.split-2{grid-template-columns:1fr}}
@media(max-width:640px){.kpi-grid{grid-template-columns:1fr}}
</style>
</head>
<body>
<header class="topbar">
  <div class="brand">
    <h1>pctx</h1>
    <div class="ws-picker" title="Trocar repositório / workspace ativo">
      <span id="liveDot" class="dot-live"></span>
      <select id="wsSelect" class="ws-select" onchange="switchWorkspace(this.value)"></select>
      <button class="btn" style="padding:2px 7px;font-size:11px" onclick="openModal('wsModal')" title="Abrir caminho personalizado">+</button>
    </div>
    <span class="pill-ws" id="wsLabel">Carregando...</span>
  </div>
  <div class="actions">
    <button class="btn btn-teal" id="liveBtn" onclick="toggleLive()">Live: 3s</button>
    <button class="btn btn-primary" onclick="openModal('runModal')">+ Prepare</button>
    <button class="btn" onclick="openRules()">Regras TOML</button>
    <button class="btn" onclick="refreshAll()">Atualizar</button>
  </div>
</header>

<nav class="nav-tabs">
  <button class="tab-btn active" onclick="setTab('overview',this)">Visão Geral</button>
  <button class="tab-btn" onclick="setTab('codegraph',this)">CodeGraph</button>
  <button class="tab-btn" onclick="setTab('context',this)">Contexto &amp; N*</button>
  <button class="tab-btn" onclick="setTab('swarm',this)">Swarm &amp; Agentes</button>
</nav>

<main class="wrap">
  <div id="tab-overview" class="view-pane active">
  <section class="kpi-grid">
    <div class="card">
      <div class="kpi-head"><span class="kpi-label">Execuções</span><span class="kpi-ico" style="background:var(--blue-bg);color:var(--blue)">⚡</span></div>
      <div class="kpi-val"><span id="kRuns">0</span><span class="kpi-unit">ops</span></div>
      <div class="kpi-sub" id="kRunsSub">Aguardando execuções</div>
      <div class="kpi-div"></div>
      <div class="kpi-rows">
        <div class="kpi-row"><span>Prepare</span><span id="kPrep">0</span></div>
        <div class="kpi-row"><span>Expand</span><span id="kExp">0</span></div>
        <div class="kpi-row"><span>Restore / Média ms</span><span id="kRestLat">0 / 0 ms</span></div>
      </div>
    </div>

    <div class="card">
      <div class="kpi-head"><span class="kpi-label">Volume do Repo</span><span class="kpi-ico" style="background:var(--amber-bg);color:var(--amber)">◫</span></div>
      <div class="kpi-val"><span id="kRepo">0</span><span class="kpi-unit" id="kRepoUnit">KB</span></div>
      <div class="kpi-sub" id="kRepoSub">0 arquivos indexáveis</div>
      <div class="kpi-div"></div>
      <div class="kpi-rows">
        <div class="kpi-row"><span>Baseline acumulado</span><span id="kBaseline">0 B</span></div>
        <div class="kpi-row"><span>Prompt bruto total</span><span id="kPromptRaw">0 B</span></div>
        <div class="kpi-row"><span>Orçamento ativo</span><span id="kBudget">6144 B</span></div>
      </div>
    </div>

    <div class="card">
      <div class="kpi-head"><span class="kpi-label">Contexto Enviado</span><span class="kpi-ico" style="background:#f1f5f9;color:#334155">▤</span></div>
      <div class="kpi-val"><span id="kSent">0</span><span class="kpi-unit" id="kSentUnit">KB</span></div>
      <div class="kpi-sub" id="kSentSub">0.00% do baseline</div>
      <div class="kpi-div"></div>
      <div class="kpi-rows">
        <div class="kpi-row"><span>Prompt refinado</span><span id="kRefined">0 B</span></div>
        <div class="kpi-row"><span>Índice / Slices</span><span id="kCtxBytes">0 B</span></div>
        <div class="kpi-row"><span>Redações (@E@)</span><span id="kRedactions">0</span></div>
      </div>
    </div>

    <div class="card">
      <div class="kpi-head"><span class="kpi-label">Economia Real</span><span class="kpi-ico" style="background:var(--green-bg);color:var(--green)">✓</span></div>
      <div class="kpi-val"><span id="kSavedPct">0.0</span><span class="kpi-unit">%</span></div>
      <div class="kpi-sub" id="kSavedSub">0 B poupados no total</div>
      <div class="kpi-div"></div>
      <div class="kpi-rows">
        <div class="kpi-row"><span>Tokens poupados (~B/4)</span><span id="kTokens">0</span></div>
        <div class="kpi-row"><span>Arquivos no pacote</span><span id="kSelFiles">0</span></div>
        <div class="kpi-row"><span>Perfil ativo</span><span id="kProfile">economy</span></div>
      </div>
    </div>
  </section>

  <section class="charts-grid">
    <div class="card">
      <div class="card-head">
        <div>
          <h2 class="card-title">Evolução temporal</h2>
          <div class="card-sub" id="lineSub">Últimas execuções do núcleo</div>
        </div>
        <div class="seg" id="lineMode">
          <button class="active" onclick="setLineMode('bytes',this)">Bytes</button>
          <button onclick="setLineMode('pct',this)">Economia (%)</button>
          <button onclick="setLineMode('ms',this)">Latência (ms)</button>
        </div>
      </div>
      <div class="chart-box" id="lineBox">
        <svg id="lineSvg" width="100%" height="240"></svg>
        <div id="lineTip" class="tooltip"></div>
      </div>
    </div>

    <div class="card">
      <div class="card-head">
        <div>
          <h2 class="card-title">Status atual</h2>
          <div class="card-sub">Distribuição real do núcleo</div>
        </div>
        <div class="seg" id="donutMode">
          <button class="active" onclick="setDonutMode('savings',this)">Economia</button>
          <button onclick="setDonutMode('ops',this)">Operações</button>
        </div>
      </div>
      <div class="donut-wrap">
        <svg id="donutSvg" width="170" height="170" viewBox="0 0 170 170"></svg>
        <div class="donut-legend" id="donutLegend"></div>
      </div>
    </div>
  </section>

  <section class="card">
    <div class="toolbar">
      <div>
        <h2 class="card-title">Inspeção de Execuções (runs/metrics.jsonl)</h2>
        <div class="card-sub">Clique em uma linha para inspecionar estágios, arquivos selecionados e payloads</div>
      </div>
      <div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap">
        <div class="seg" id="opFilter">
          <button class="active" onclick="setOpFilter('all',this)">Todas</button>
          <button onclick="setOpFilter('prepare',this)">Prepare</button>
          <button onclick="setOpFilter('expand',this)">Expand</button>
          <button onclick="setOpFilter('restore',this)">Restore</button>
        </div>
        <input class="search" id="searchBox" type="text" placeholder="Filtrar prompt, arquivo ou estágio..." oninput="renderTable()">
      </div>
    </div>

    <div style="overflow:auto">
      <table>
        <thead>
          <tr>
            <th>Hora</th>
            <th>Op</th>
            <th>Perfil</th>
            <th>Prompt / Alvo</th>
            <th>Estágios (Manifest)</th>
            <th>Bruto → Enviado</th>
            <th>Economia</th>
            <th>Latência</th>
          </tr>
        </thead>
        <tbody id="runsBody"></tbody>
      </table>
    </div>

    <div id="traceDrawer" class="drawer">
      <div style="display:flex;justify-content:space-between;align-items:center">
        <strong id="traceTitle">Detalhes da Execução</strong>
        <button class="btn" onclick="closeDrawer()">Fechar</button>
      </div>
      <div class="drawer-grid">
        <div class="box"><h4>Prompt / Entrada</h4><pre id="trPrompt"></pre></div>
        <div class="box"><h4>Saída Refinada / Slice</h4><pre id="trRefined"></pre></div>
        <div class="box"><h4>Arquivos no Orçamento</h4><pre id="trFiles"></pre></div>
        <div class="box"><h4>Telemetria &amp; Manifest</h4><pre id="trMeta"></pre></div>
      </div>
    </div>
  </section>
  </div>

  <!-- TAB: CODEGRAPH -->
  <div id="tab-codegraph" class="view-pane">
    <section class="card">
      <div class="toolbar">
        <div>
          <h2 class="card-title">CodeGraph (Tree-sitter + Personalized PageRank)</h2>
          <div class="card-sub" id="cgSub">Grafo incremental de dependências e símbolos por orçamento</div>
        </div>
        <div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap">
          <input class="search" id="cgSeeds" type="text" placeholder="Seeds (ex: mcp, pagerank, auth)..." onkeydown="if(event.key==='Enter')refreshGraph()">
          <select id="cgDepth" class="btn" onchange="refreshGraph()">
            <option value="1">Profundidade: 1</option>
            <option value="2" selected>Profundidade: 2</option>
            <option value="3">Profundidade: 3</option>
          </select>
          <button class="btn btn-primary" onclick="refreshGraph()">Consultar Grafo</button>
        </div>
      </div>
      <div id="cgCycles" class="msg" style="margin-bottom:10px"></div>
      <div class="split-2">
        <div class="graph-wrap">
          <svg id="cgSvg" width="100%" height="360" viewBox="0 0 680 360"></svg>
          <div id="cgTip" class="tooltip"></div>
        </div>
        <div style="overflow:auto;max-height:360px">
          <table>
            <thead>
              <tr><th>Arquivo</th><th>PageRank</th><th>Símbolos (@L)</th></tr>
            </thead>
            <tbody id="cgBody"></tbody>
          </table>
        </div>
      </div>
    </section>
  </div>

  <!-- TAB: CONTEXTO & N* -->
  <div id="tab-context" class="view-pane">
    <section class="split-2">
      <div class="card">
        <div class="card-head">
          <div>
            <h2 class="card-title">Saúde de Contexto H(t) &amp; Horizonte N*</h2>
            <div class="card-sub">Monitoramento matemático de saturação e ponto de renovação</div>
          </div>
          <span id="ctxBadge" class="badge b-prepare">Sem telemetria</span>
        </div>
        <div class="kpi-val"><span id="ctxH">—</span><span class="kpi-unit">H(t)</span></div>
        <div class="health-bar"><div id="ctxHBar" class="health-fill" style="width:0%;background:#16a34a"></div></div>
        <div class="kpi-rows" style="margin-top:10px">
          <div class="kpi-row"><span>Horizonte ótimo (N*)</span><span id="ctxNStar">—</span></div>
          <div class="kpi-row"><span>Turnos restantes</span><span id="ctxRem">—</span></div>
          <div class="kpi-row"><span>Fator dominante</span><span id="ctxFactor">—</span></div>
          <div class="kpi-row"><span>Ação recomendada</span><span id="ctxAction">—</span></div>
          <div class="kpi-row"><span>KV-Cache Prefix Hit</span><span id="ctxKv">—</span></div>
        </div>
      </div>

      <div class="card">
        <div class="card-head">
          <div>
            <h2 class="card-title">Handoff Zero-Loss &amp; Snapshot</h2>
            <div class="card-sub">Compile um resumo determinístico (~800–1500 tokens) para renovar a sessão</div>
          </div>
          <button class="btn btn-primary" onclick="compileHandoff()">Compilar Handoff</button>
        </div>
        <div class="field"><label>Próximo passo (next_step)</label><input id="handoffNext" type="text" value="Continuar implementação no workspace ativo"></div>
        <pre id="handoffOut" style="max-height:220px;background:#f8fafc;border:1px solid var(--border);border-radius:8px;padding:10px">Clique em "Compilar Handoff" para gerar o snapshot do workspace ativo.</pre>
      </div>
    </section>
  </div>

  <!-- TAB: SWARM & AGENTES -->
  <div id="tab-swarm" class="view-pane">
    <section class="split-2">
      <div class="card">
        <div class="card-head">
          <div>
            <h2 class="card-title">Requisições &amp; Sessões de Agentes</h2>
            <div class="card-sub">Conversas recentes do Antigravity (turns, modelos, pctx e swarm)</div>
          </div>
          <button class="btn" onclick="refreshSwarm()">Atualizar Feed</button>
        </div>
        <div id="swarmSessions" class="feed-list"></div>
      </div>

      <div class="card">
        <div class="card-head">
          <div>
            <h2 class="card-title">Blackboard Compartilhado (redb)</h2>
            <div class="card-sub" id="bbSub">Delta-sync em tempo real entre coordenador e workers</div>
          </div>
        </div>
        <div style="display:flex;gap:6px;margin-bottom:10px;flex-wrap:wrap">
          <input id="bbKey" type="text" placeholder="Chave (ex: auth_claim)" style="flex:1;min-width:120px;margin:0">
          <select id="bbNs" class="btn" style="padding:6px 8px">
            <option value="findings">findings</option>
            <option value="claims">claims</option>
            <option value="decisions">decisions</option>
            <option value="shared">shared</option>
          </select>
          <input id="bbVal" type="text" placeholder="Nota / descoberta / claim..." style="flex:2;min-width:180px;margin:0">
          <button class="btn btn-primary" onclick="postMemoryNote()">Gravar</button>
        </div>
        <div id="bbFeed" class="feed-list"></div>
      </div>
    </section>
  </div>
</main>

<div id="wsModal" class="modal-bg" onclick="if(event.target===this)closeModal('wsModal')">
  <div class="modal" style="width:min(540px,100%)">
    <h3>Abrir Workspace Personalizado</h3>
    <div class="field"><label>Caminho absoluto do repositório no computador</label><input id="customWsPath" type="text" placeholder="Ex: C:\Users\Felipe\Desktop\TupiLingo"></div>
    <div id="wsModalMsg" class="msg"></div>
    <div style="display:flex;gap:8px;justify-content:flex-end;margin-top:10px">
      <button class="btn" onclick="closeModal('wsModal')">Cancelar</button>
      <button class="btn btn-primary" onclick="applyCustomWs()">Trocar Workspace</button>
    </div>
  </div>
</div>

<div id="runModal" class="modal-bg" onclick="if(event.target===this)closeModal('runModal')">
  <div class="modal">
    <h3>Executar Inspeção no Núcleo (`prepare`)</h3>
    <div class="field"><label>Prompt</label><textarea id="testPrompt" placeholder="Ex: Explique como funciona o rag_service.py e onde os embeddings são salvos"></textarea></div>
    <div class="field"><label>Artifact opcional (--artifact)</label><input id="testArtifact" type="text" placeholder="Caminho relativo ou absoluto (opcional)"></div>
    <div style="display:flex;gap:8px;justify-content:flex-end">
      <button class="btn" onclick="closeModal('runModal')">Cancelar</button>
      <button class="btn btn-primary" onclick="runCore()">Executar Prepare</button>
    </div>
    <div id="runResult" class="msg"></div>
  </div>
</div>

<div id="rulesModal" class="modal-bg" onclick="if(event.target===this)closeModal('rulesModal')">
  <div class="modal">
    <h3>Regras do Núcleo (TOML)</h3>
    <div class="field"><label>profiles.toml</label><textarea id="rProfiles"></textarea></div>
    <div class="field"><label>filler.toml</label><textarea id="rFiller"></textarea></div>
    <div class="field"><label>entities.toml</label><textarea id="rEntities"></textarea></div>
    <div id="rulesMsg" class="msg"></div>
    <div style="display:flex;gap:8px;justify-content:flex-end;margin-top:10px">
      <button class="btn" onclick="closeModal('rulesModal')">Fechar</button>
      <button class="btn btn-primary" onclick="saveRules()">Salvar &amp; Validar TOML</button>
    </div>
  </div>
</div>

<script>
let DATA = { workspace_name: '', profile: {}, runs: [] };
let lineMode = 'bytes';
let donutMode = 'savings';
let opFilter = 'all';
let selectedIdx = null;
let liveOn = true;
let timer = null;
const PCTX_TOKEN = document.querySelector('meta[name="pctx-token"]')?.content || '';

function fmtBytes(b) {
  if (b >= 1048576) return [(b / 1048576).toFixed(2), 'MB'];
  if (b >= 1024) return [(b / 1024).toFixed(1), 'KB'];
  return [String(b), 'B'];
}
function fmtB(b) { const [v, u] = fmtBytes(b); return `${v} ${u}`; }
function fmtTime(ms) {
  if (!ms) return '—';
  const d = new Date(ms);
  return d.toLocaleTimeString('pt-BR', { hour12: false });
}
function esc(s) {
  return String(s ?? '').replace(/[&<>"]/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[c]));
}

let activeTab = 'overview';

function setTab(name, btn) {
  activeTab = name;
  document.querySelectorAll('.tab-btn').forEach(b => b.classList.remove('active'));
  if (btn) btn.classList.add('active');
  document.querySelectorAll('.view-pane').forEach(p => p.classList.remove('active'));
  const pane = document.getElementById('tab-' + name);
  if (pane) pane.classList.add('active');
  if (name === 'codegraph') refreshGraph();
  if (name === 'swarm') refreshSwarm();
  if (name === 'context') renderContextHealth();
}

async function loadWorkspaces() {
  try {
    const res = await fetch('/api/workspaces');
    const data = await res.json();
    const sel = document.getElementById('wsSelect');
    const list = data.workspaces || [];
    sel.innerHTML = list.map(w => {
      const tag = w.has_pctx ? '● ' : '';
      const selected = (w.path || '').toLowerCase() === (data.active || '').toLowerCase() ? 'selected' : '';
      return `<option value="${esc(w.path)}" ${selected}>${tag}${esc(w.name)} (${esc(w.lang)})</option>`;
    }).join('');
  } catch (e) {}
}

async function switchWorkspace(path) {
  if (!path) return;
  const res = await fetch('/api/workspaces/select', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Pctx-Token': PCTX_TOKEN },
    body: JSON.stringify({ path })
  });
  const d = await res.json();
  if (d.ok) {
    selectedIdx = null;
    await refreshAll();
  }
}

async function applyCustomWs() {
  const path = document.getElementById('customWsPath').value.trim();
  const msg = document.getElementById('wsModalMsg');
  const res = await fetch('/api/workspaces/select', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Pctx-Token': PCTX_TOKEN },
    body: JSON.stringify({ path })
  });
  const d = await res.json();
  if (d.ok) {
    msg.textContent = '';
    closeModal('wsModal');
    await loadWorkspaces();
    await refreshAll();
  } else {
    msg.style.color = '#be123c';
    msg.textContent = d.error || 'Erro ao trocar workspace';
  }
}

async function refresh() {
  const res = await fetch('/api/dashboard');
  DATA = await res.json();
  renderAll();
  renderContextHealth();
}

async function refreshAll() {
  await refresh();
  if (activeTab === 'codegraph') await refreshGraph();
  if (activeTab === 'swarm') await refreshSwarm();
}

function renderAll() {
  const runs = DATA.runs || [];
  const prof = DATA.profile || {};
  document.getElementById('wsLabel').textContent = `${DATA.workspace_name || 'workspace'} · ${prof.active_profile || 'economy'}`;

  const prep = runs.filter(r => (r.op || 'prepare') === 'prepare');
  const exp = runs.filter(r => r.op === 'expand');
  const rest = runs.filter(r => r.op === 'restore');

  const avgLat = runs.length ? (runs.reduce((a, r) => a + (r.duration_ms || 0), 0) / runs.length).toFixed(1) : '0';
  document.getElementById('kRuns').textContent = runs.length;
  document.getElementById('kRunsSub').textContent = runs.length ? `Última op às ${fmtTime(runs[runs.length - 1].timestamp_ms)}` : 'Nenhuma execução registrada';
  document.getElementById('kPrep').textContent = prep.length;
  document.getElementById('kExp').textContent = exp.length;
  document.getElementById('kRestLat').textContent = `${rest.length} / ${avgLat} ms`;

  const latestPrep = prep[prep.length - 1] || runs[runs.length - 1];
  const repoBytes = latestPrep ? latestPrep.total_repo_bytes : 0;
  const [rv, ru] = fmtBytes(repoBytes);
  const totalBaseline = runs.reduce((a, r) => a + (r.total_repo_bytes || 0) + (r.raw_bytes || 0), 0);
  const totalPromptRaw = runs.reduce((a, r) => a + (r.raw_bytes || 0), 0);
  document.getElementById('kRepo').textContent = rv;
  document.getElementById('kRepoUnit').textContent = ru;
  document.getElementById('kRepoSub').textContent = `${latestPrep ? (latestPrep.total_repo_files || 0) : 0} arquivos indexáveis`;
  document.getElementById('kBaseline').textContent = fmtB(totalBaseline);
  document.getElementById('kPromptRaw').textContent = fmtB(totalPromptRaw);
  document.getElementById('kBudget').textContent = `${prof.budget_bytes || 6144} B`;

  const totalRefined = runs.reduce((a, r) => a + (r.refined_bytes || 0), 0);
  const totalCtx = runs.reduce((a, r) => a + (r.context_bytes || 0), 0);
  const totalSent = runs.reduce((a, r) => a + (r.op === 'expand' ? (r.context_bytes || 0) : (r.refined_bytes || 0) + (r.context_bytes || 0)), 0);
  const totalRed = runs.reduce((a, r) => a + (r.redactions || 0), 0);
  const [sv, su] = fmtBytes(totalSent);
  const sentPct = totalBaseline > 0 ? ((totalSent / totalBaseline) * 100).toFixed(2) : '0.00';
  document.getElementById('kSent').textContent = sv;
  document.getElementById('kSentUnit').textContent = su;
  document.getElementById('kSentSub').textContent = `${sentPct}% do baseline acumulado`;
  document.getElementById('kRefined').textContent = fmtB(totalRefined);
  document.getElementById('kCtxBytes').textContent = fmtB(totalCtx);
  document.getElementById('kRedactions').textContent = totalRed;

  const savedBytes = Math.max(0, totalBaseline - totalSent);
  const avgSaved = runs.length ? (runs.reduce((a, r) => a + (r.saved_pct || 0), 0) / runs.length) : 0;
  const estTokens = Math.round(savedBytes / 4);
  const totalSelFiles = prep.reduce((a, r) => a + (r.selected_files || 0), 0);
  document.getElementById('kSavedPct').textContent = avgSaved.toFixed(2);
  document.getElementById('kSavedSub').textContent = `${fmtB(savedBytes)} poupados (~${estTokens.toLocaleString('pt-BR')} tokens)`;
  document.getElementById('kTokens').textContent = estTokens.toLocaleString('pt-BR');
  document.getElementById('kSelFiles').textContent = totalSelFiles;
  document.getElementById('kProfile').textContent = prof.active_profile || 'economy';

  renderLineChart();
  renderDonut();
  renderTable();
}

function setLineMode(m, btn) {
  lineMode = m;
  document.querySelectorAll('#lineMode button').forEach(b => b.classList.remove('active'));
  btn.classList.add('active');
  renderLineChart();
}
function setDonutMode(m, btn) {
  donutMode = m;
  document.querySelectorAll('#donutMode button').forEach(b => b.classList.remove('active'));
  btn.classList.add('active');
  renderDonut();
}
function setOpFilter(f, btn) {
  opFilter = f;
  document.querySelectorAll('#opFilter button').forEach(b => b.classList.remove('active'));
  btn.classList.add('active');
  renderTable();
}

function renderLineChart() {
  const svg = document.getElementById('lineSvg');
  const tip = document.getElementById('lineTip');
  const box = document.getElementById('lineBox');
  const slice = (DATA.runs || []).slice(-24);
  const w = box.clientWidth || 720, h = 240;
  svg.setAttribute('viewBox', `0 0 ${w} ${h}`);
  if (!slice.length) {
    svg.innerHTML = `<text x="${w/2}" y="${h/2}" text-anchor="middle" fill="#94a3b8" font-size="12">Sem execuções registradas ainda</text>`;
    return;
  }
  const pad = { t: 18, r: 18, b: 28, l: 54 };
  const pw = w - pad.l - pad.r, ph = h - pad.t - pad.b;

  const seriesA = slice.map(r => lineMode === 'bytes' ? ((r.total_repo_bytes || 0) + (r.raw_bytes || 0)) / 1024 : lineMode === 'pct' ? (r.saved_pct || 0) : (r.duration_ms || 0));
  const seriesB = slice.map(r => lineMode === 'bytes' ? ((r.refined_bytes || 0) + (r.context_bytes || 0)) / 1024 : null);
  const maxVal = Math.max(1, ...seriesA, ...seriesB.filter(v => v !== null));

  let grid = '';
  for (let i = 0; i <= 4; i++) {
    const y = pad.t + (ph * i / 4);
    const val = maxVal * (1 - i / 4);
    const lbl = lineMode === 'bytes' ? `${val.toFixed(0)}K` : lineMode === 'pct' ? `${val.toFixed(0)}%` : `${val.toFixed(0)}ms`;
    grid += `<line x1="${pad.l}" y1="${y}" x2="${w-pad.r}" y2="${y}" stroke="#f1f5f9"/>`;
    grid += `<text x="${pad.l-8}" y="${y+4}" text-anchor="end" fill="#94a3b8" font-size="10">${lbl}</text>`;
  }

  const pts = (arr) => arr.map((v, i) => {
    const x = pad.l + (slice.length === 1 ? pw / 2 : (pw * i / (slice.length - 1)));
    const y = pad.t + ph - (v / maxVal) * ph;
    return [x, y];
  });

  const pA = pts(seriesA);
  const pathA = pA.map((p, i) => `${i === 0 ? 'M' : 'L'}${p[0].toFixed(1)},${p[1].toFixed(1)}`).join(' ');
  const areaA = `${pathA} L${pA[pA.length-1][0].toFixed(1)},${pad.t+ph} L${pA[0][0].toFixed(1)},${pad.t+ph} Z`;
  const colorA = lineMode === 'pct' ? '#15803d' : lineMode === 'ms' ? '#b45309' : '#be123c';

  let extra = '';
  if (lineMode === 'bytes') {
    const pB = pts(seriesB);
    const pathB = pB.map((p, i) => `${i === 0 ? 'M' : 'L'}${p[0].toFixed(1)},${p[1].toFixed(1)}`).join(' ');
    const areaB = `${pathB} L${pB[pB.length-1][0].toFixed(1)},${pad.t+ph} L${pB[0][0].toFixed(1)},${pad.t+ph} Z`;
    extra = `<path d="${areaB}" fill="#15803d" fill-opacity=".14"/><path d="${pathB}" fill="none" stroke="#15803d" stroke-width="2"/>`;
    pB.forEach(p => { extra += `<circle cx="${p[0]}" cy="${p[1]}" r="3" fill="#15803d"/>`; });
  }

  let dots = '';
  pA.forEach((p, i) => {
    const lbl = fmtTime(slice[i].timestamp_ms).slice(0, 5);
    if (i === 0 || i === slice.length - 1 || slice.length <= 8 || i % Math.ceil(slice.length / 6) === 0) {
      dots += `<text x="${p[0]}" y="${h-8}" text-anchor="middle" fill="#94a3b8" font-size="10">${lbl}</text>`;
    }
    dots += `<circle cx="${p[0]}" cy="${p[1]}" r="3.5" fill="${colorA}" stroke="#fff" stroke-width="1.5"/>`;
    dots += `<rect x="${p[0]-10}" y="${pad.t}" width="20" height="${ph}" fill="transparent" onmousemove="showTip(event,${i})" onmouseleave="hideTip()"/>`;
  });

  svg.innerHTML = `${grid}<path d="${areaA}" fill="${colorA}" fill-opacity=".11"/><path d="${pathA}" fill="none" stroke="${colorA}" stroke-width="2"/>${extra}${dots}`;
  window._chartSlice = slice;
}

function showTip(ev, i) {
  const r = (window._chartSlice || [])[i];
  if (!r) return;
  const tip = document.getElementById('lineTip');
  const box = document.getElementById('lineBox').getBoundingClientRect();
  const sent = (r.op === 'expand' ? r.context_bytes : (r.refined_bytes || 0) + (r.context_bytes || 0));
  tip.innerHTML = `<strong>${esc(r.op || 'prepare')}</strong> · ${fmtTime(r.timestamp_ms)}<br>Bruto: ${fmtB((r.total_repo_bytes||0)+(r.raw_bytes||0))}<br>Enviado: ${fmtB(sent)}<br>Economia: ${(r.saved_pct||0).toFixed(2)}% · ${r.duration_ms||0}ms`;
  tip.style.display = 'block';
  tip.style.left = Math.min(box.width - 170, Math.max(8, ev.clientX - box.left + 10)) + 'px';
  tip.style.top = Math.max(8, ev.clientY - box.top - 55) + 'px';
}
function hideTip() { document.getElementById('lineTip').style.display = 'none'; }

function renderDonut() {
  const runs = DATA.runs || [];
  let segs = [];
  let centerBig = '0', centerSub = '';
  if (donutMode === 'savings') {
    const base = runs.reduce((a, r) => a + (r.total_repo_bytes || 0) + (r.raw_bytes || 0), 0);
    const sent = runs.reduce((a, r) => a + (r.op === 'expand' ? (r.context_bytes || 0) : (r.refined_bytes || 0) + (r.context_bytes || 0)), 0);
    const saved = Math.max(0, base - sent);
    segs = [
      { label: 'Poupado', val: saved, fmt: fmtB(saved), color: '#15803d' },
      { label: 'Contexto Enviado', val: sent, fmt: fmtB(sent), color: '#b45309' },
    ];
    centerBig = base > 0 ? `${((saved / base) * 100).toFixed(1)}%` : '0%';
    centerSub = 'economia';
  } else {
    const p = runs.filter(r => (r.op || 'prepare') === 'prepare').length;
    const e = runs.filter(r => r.op === 'expand').length;
    const rs = runs.filter(r => r.op === 'restore').length;
    segs = [
      { label: 'Prepare', val: p, fmt: `${p} ops`, color: '#2563eb' },
      { label: 'Expand', val: e, fmt: `${e} ops`, color: '#b45309' },
      { label: 'Restore', val: rs, fmt: `${rs} ops`, color: '#0f766e' },
    ];
    centerBig = String(runs.length);
    centerSub = 'execuções';
  }
  const total = segs.reduce((a, s) => a + s.val, 0) || 1;
  const r = 64, cx = 85, cy = 85, circ = 2 * Math.PI * r;
  let offset = 0, arcs = '';
  segs.forEach(s => {
    const len = (s.val / total) * circ;
    arcs += `<circle cx="${cx}" cy="${cy}" r="${r}" fill="none" stroke="${s.color}" stroke-width="20" stroke-dasharray="${len} ${circ}" stroke-dashoffset="${-offset}" transform="rotate(-90 ${cx} ${cy})"/>`;
    offset += len;
  });
  document.getElementById('donutSvg').innerHTML = `<circle cx="${cx}" cy="${cy}" r="${r}" fill="none" stroke="#f1f5f9" stroke-width="20"/>${arcs}<text x="${cx}" y="${cy-2}" text-anchor="middle" font-size="18" font-weight="700" fill="#0f172a">${centerBig}</text><text x="${cx}" y="${cy+14}" text-anchor="middle" font-size="11" fill="#64748b">${centerSub}</text>`;
  document.getElementById('donutLegend').innerHTML = segs.map(s => {
    const pct = total > 0 ? ((s.val / total) * 100).toFixed(1) : '0.0';
    return `<div class="leg-item"><span class="leg-left"><span class="leg-dot" style="background:${s.color}"></span>${s.label}</span><span class="leg-val">${s.fmt} (${pct}%)</span></div>`;
  }).join('');
}

function renderTable() {
  const q = (document.getElementById('searchBox').value || '').toLowerCase();
  const runs = (DATA.runs || []).map((r, idx) => ({ r, idx })).reverse().filter(({ r }) => {
    const op = r.op || 'prepare';
    if (opFilter !== 'all' && op !== opFilter) return false;
    if (!q) return true;
    const hay = `${op} ${r.profile} ${r.prompt_preview || ''} ${(r.manifest?.applied || []).join(' ')} ${(r.selected_paths || []).join(' ')}`.toLowerCase();
    return hay.includes(q);
  });

  document.getElementById('runsBody').innerHTML = runs.slice(0, 60).map(({ r, idx }) => {
    const op = r.op || 'prepare';
    const bCls = op === 'expand' ? 'b-expand' : op === 'restore' ? 'b-restore' : 'b-prepare';
    const sent = op === 'expand' ? (r.context_bytes || 0) : ((r.refined_bytes || 0) + (r.context_bytes || 0));
    const base = (r.total_repo_bytes || 0) + (r.raw_bytes || 0);
    const stages = (r.manifest?.applied || []).map(s => `<span class="badge b-stage">${esc(s)}</span>`).join('') || '<span style="color:#94a3b8">—</span>';
    return `<tr class="run-row ${selectedIdx === idx ? 'selected' : ''}" onclick="inspectRun(${idx})">
      <td class="mono">${fmtTime(r.timestamp_ms)}</td>
      <td><span class="badge ${bCls}">${esc(op)}</span></td>
      <td>${esc(r.profile)}</td>
      <td class="trunc" title="${esc(r.prompt_preview)}">${esc(r.prompt_preview || '—')}</td>
      <td>${stages}</td>
      <td class="mono">${fmtB(base)} → <strong>${fmtB(sent)}</strong></td>
      <td class="mono" style="color:var(--green);font-weight:700">${(r.saved_pct || 0).toFixed(2)}%</td>
      <td class="mono">${r.duration_ms || 0} ms</td>
    </tr>`;
  }).join('') || `<tr><td colspan="8" style="text-align:center;color:#94a3b8;padding:24px">Nenhuma execução correspondente</td></tr>`;
}

function inspectRun(idx) {
  selectedIdx = idx;
  renderTable();
  const r = (DATA.runs || [])[idx];
  if (!r) return;
  document.getElementById('traceDrawer').classList.add('open');
  document.getElementById('traceTitle').textContent = `Trace #${idx + 1} · ${(r.op || 'prepare').toUpperCase()} · ${fmtTime(r.timestamp_ms)}`;
  document.getElementById('trPrompt').textContent = r.prompt_preview || '(sem preview)';
  document.getElementById('trRefined').textContent = r.refined_preview || '(sem saída refinada)';
  document.getElementById('trFiles').textContent = (r.selected_paths && r.selected_paths.length) ? r.selected_paths.join('\n') : '(nenhum arquivo selecionado)';
  document.getElementById('trMeta').textContent = JSON.stringify({
    op: r.op || 'prepare',
    profile: r.profile,
    duration_ms: r.duration_ms,
    raw_bytes: r.raw_bytes,
    refined_bytes: r.refined_bytes,
    context_bytes: r.context_bytes,
    total_repo_bytes: r.total_repo_bytes,
    total_repo_files: r.total_repo_files,
    selected_files: r.selected_files,
    budget_bytes: r.budget_bytes,
    redactions: r.redactions,
    facts_count: r.facts_count,
    saved_pct: Number((r.saved_pct || 0).toFixed(4)),
    stages: r.manifest?.applied || []
  }, null, 2);
}
function closeDrawer() { selectedIdx = null; document.getElementById('traceDrawer').classList.remove('open'); renderTable(); }

function openModal(id) { document.getElementById(id).classList.add('open'); }
function closeModal(id) { document.getElementById(id).classList.remove('open'); }

async function openRules() {
  const r = await (await fetch('/api/rules')).json();
  document.getElementById('rProfiles').value = r.profiles || '';
  document.getElementById('rFiller').value = r.filler || '';
  document.getElementById('rEntities').value = r.entities || '';
  document.getElementById('rulesMsg').textContent = '';
  openModal('rulesModal');
}

async function saveRules() {
  const msg = document.getElementById('rulesMsg');
  const res = await fetch('/api/rules', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Pctx-Token': PCTX_TOKEN },
    body: JSON.stringify({
      profiles: document.getElementById('rProfiles').value,
      filler: document.getElementById('rFiller').value,
      entities: document.getElementById('rEntities').value
    })
  });
  const data = await res.json();
  if (data.ok) {
    msg.style.color = '#15803d';
    msg.textContent = 'Regras validadas e salvas com sucesso.';
    refreshAll();
  } else {
    msg.style.color = '#be123c';
    msg.textContent = `Erro: ${data.error}`;
  }
}

async function runCore() {
  const out = document.getElementById('runResult');
  out.style.color = '#334155';
  out.textContent = 'Executando prepare no workspace...';
  const res = await fetch('/api/run', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Pctx-Token': PCTX_TOKEN },
    body: JSON.stringify({
      prompt: document.getElementById('testPrompt').value,
      artifact: document.getElementById('testArtifact').value || null
    })
  });
  const data = await res.json();
  if (data.ok) {
    const p = data.package;
    out.style.color = '#15803d';
    out.innerHTML = `Concluído: <strong>${p.package_bytes} B</strong> enviados de ${p.total_repo_bytes} B (<strong>${p.saved_pct.toFixed(2)}%</strong> economia, ${p.index.length} arquivos no índice).`;
    await refreshAll();
  } else {
    out.style.color = '#be123c';
    out.textContent = `Erro: ${data.error}`;
  }
}

function toggleLive() {
  liveOn = !liveOn;
  document.getElementById('liveBtn').textContent = liveOn ? 'Live: 3s' : 'Live: Pausado';
  document.getElementById('liveDot').classList.toggle('paused', !liveOn);
  if (liveOn) startTimer(); else clearInterval(timer);
}
function startTimer() {
  clearInterval(timer);
  timer = setInterval(() => { if (liveOn) refreshAll(); }, 3000);
}

async function refreshGraph() {
  const seeds = encodeURIComponent(document.getElementById('cgSeeds').value.trim());
  const depth = document.getElementById('cgDepth').value || '2';
  const res = await fetch(`/api/graph?seeds=${seeds}&depth=${depth}`);
  const g = await res.json();
  if (g.error) {
    document.getElementById('cgSub').textContent = `Erro: ${g.error}`;
    return;
  }
  const nodes = g.nodes || [];
  const edges = g.edges || [];
  const cycles = g.cycles || [];
  document.getElementById('cgSub').textContent = `${g.files_indexed || 0} arquivos indexados (${g.reparsed_files || 0} re-parseados) · ${nodes.length} nós · ${edges.length} arestas`;
  const cycEl = document.getElementById('cgCycles');
  if (cycles.length) {
    cycEl.style.color = '#b45309';
    cycEl.textContent = `Ciclos detectados (Tarjan SCC): ${cycles.map(c => c.join(' ↔ ')).join(' | ')}`;
  } else {
    cycEl.style.color = '#15803d';
    cycEl.textContent = 'Nenhum ciclo de dependência detectado no subgrafo.';
  }
  document.getElementById('cgBody').innerHTML = nodes.map(n => `
    <tr>
      <td class="mono">${esc(n.path)}</td>
      <td class="mono"><strong>${Number(n.rank || 0).toFixed(4)}</strong></td>
      <td class="mono" style="font-size:11px;color:var(--muted)">${(n.symbols || []).map(esc).join(', ') || '—'}</td>
    </tr>
  `).join('') || '<tr><td colspan="3" style="text-align:center;color:var(--muted);padding:20px">Nenhum arquivo indexado</td></tr>';
  renderGraphSvg(nodes, edges);
}

function renderGraphSvg(nodes, edges) {
  const svg = document.getElementById('cgSvg');
  const top = nodes.slice(0, 20);
  if (!top.length) { svg.innerHTML = ''; return; }
  const W = 680, H = 360, cx = W / 2, cy = H / 2;
  const rx = 245, ry = 132;
  const pos = {};
  top.forEach((n, i) => {
    const a = (i / top.length) * Math.PI * 2 - Math.PI / 2;
    pos[n.path] = { x: cx + Math.cos(a) * rx, y: cy + Math.sin(a) * ry, n };
  });
  let html = '<defs><marker id="arr" viewBox="0 0 10 10" refX="14" refY="5" markerWidth="5" markerHeight="5" orient="auto-start-reverse"><path d="M 0 1 L 10 5 L 0 9 z" fill="#94a3b8"/></marker></defs>';
  edges.forEach(e => {
    const a = pos[e.from], b = pos[e.to];
    if (!a || !b) return;
    const col = e.kind === 'imports' ? '#2563eb' : '#94a3b8';
    html += `<line x1="${a.x.toFixed(1)}" y1="${a.y.toFixed(1)}" x2="${b.x.toFixed(1)}" y2="${b.y.toFixed(1)}" stroke="${col}" stroke-opacity="0.45" stroke-width="1.4" marker-end="url(#arr)"/>`;
  });
  top.forEach((n, i) => {
    const p = pos[n.path];
    const r = Math.max(7, Math.min(18, 7 + (n.rank || 0) * 65));
    const fill = i < 3 ? '#2563eb' : '#0f766e';
    const shortName = (n.path.split('/').pop() || n.path).slice(0, 18);
    html += `<g><circle cx="${p.x.toFixed(1)}" cy="${p.y.toFixed(1)}" r="${r.toFixed(1)}" fill="${fill}" fill-opacity="0.9" stroke="#fff" stroke-width="2"><title>${esc(n.path)} (rank=${n.rank})</title></circle><text x="${p.x.toFixed(1)}" y="${(p.y + r + 12).toFixed(1)}" text-anchor="middle" font-size="10" fill="#334155" font-family="ui-monospace,Consolas,monospace">${esc(shortName)}</text></g>`;
  });
  svg.innerHTML = html;
}

function renderContextHealth() {
  const sh = DATA.session_health;
  const runs = DATA.runs || [];
  const lastPrep = [...runs].reverse().find(r => r.op === 'prepare' && r.prefix_cache_hit_ratio != null);
  document.getElementById('ctxKv').textContent = lastPrep ? `${(lastPrep.prefix_cache_hit_ratio * 100).toFixed(0)}%` : 'N/A';
  if (!sh || !sh.breakdown) {
    document.getElementById('ctxH').textContent = '—';
    document.getElementById('ctxBadge').textContent = 'Sem telemetria';
    return;
  }
  const h = Number(sh.breakdown.health_score ?? sh.breakdown.h_total ?? 0);
  const pct = Math.max(0, Math.min(100, h * 100));
  document.getElementById('ctxH').textContent = h.toFixed(3);
  const bar = document.getElementById('ctxHBar');
  bar.style.width = `${pct.toFixed(1)}%`;
  bar.style.background = h >= 0.7 ? '#16a34a' : h >= 0.55 ? '#d97706' : '#dc2626';
  const sv = sh.solver || {};
  const rec = sv.recommendation || {};
  const action = rec.action || sv.action || 'continue';
  const rem = rec.remaining_turns ?? sv.remaining_turns ?? '—';
  document.getElementById('ctxNStar').textContent = sv.n_star ?? '—';
  document.getElementById('ctxRem').textContent = rem;
  document.getElementById('ctxFactor').textContent = sh.breakdown.dominant_factor || '—';
  document.getElementById('ctxAction').textContent = `${action} (${sh.source || 'session'})`;
  const badge = document.getElementById('ctxBadge');
  badge.textContent = action;
  badge.className = 'badge ' + (action === 'reset_now' ? 'b-expand' : 'b-prepare');
}

async function compileHandoff() {
  const out = document.getElementById('handoffOut');
  out.textContent = 'Compilando snapshot...';
  const res = await fetch('/api/handoff', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Pctx-Token': PCTX_TOKEN },
    body: JSON.stringify({ next_step: document.getElementById('handoffNext').value, max_tokens: 1500 })
  });
  const d = await res.json();
  out.textContent = d.ok ? (d.handoff.markdown || JSON.stringify(d.handoff, null, 2)) : `Erro: ${d.error}`;
}

async function refreshSwarm() {
  const res = await fetch('/api/swarm');
  const d = await res.json();
  const sess = d.sessions || [];
  document.getElementById('swarmSessions').innerHTML = sess.map(s => `
    <div class="feed-item">
      <div style="display:flex;justify-content:space-between;align-items:center;gap:8px">
        <strong class="mono">${esc(s.short_id)}</strong>
        <div>
          <span class="badge b-prepare">${esc(s.model || 'modelo')}</span>
          ${s.swarm_calls ? `<span class="badge b-expand">swarm:${s.swarm_calls}</span>` : ''}
          ${s.pctx_calls ? `<span class="badge b-restore">pctx:${s.pctx_calls}</span>` : ''}
        </div>
      </div>
      <div style="font-size:12px;color:#334155;margin-top:4px">${esc(s.last_prompt || 'Sessão worker / sem prompt explícito')}</div>
      <div style="font-size:11px;color:var(--muted);margin-top:4px">Msgs: <strong>${s.user_msgs}</strong> · Turns: <strong>${s.planner_turns}</strong> · Subagentes: <strong>${s.subagents}</strong></div>
    </div>
  `).join('') || '<div style="color:var(--muted)">Nenhuma sessão recente encontrada.</div>';

  const bb = [...(d.blackboard || [])].reverse();
  document.getElementById('bbSub').textContent = `seq atual: ${d.latest_seq || 0} · ${bb.length} entradas no workspace`;
  document.getElementById('bbFeed').innerHTML = bb.map(e => `
    <div class="feed-item ${esc(e.namespace)}">
      <div style="display:flex;justify-content:space-between;align-items:center">
        <span><span class="badge b-stage">#${e.seq}</span> <strong>${esc(e.key)}</strong></span>
        <span class="badge b-prepare">${esc(e.namespace)} · ${esc(e.agent_id)}</span>
      </div>
      <div style="margin-top:5px;font-size:12px;color:#1e293b">${esc(e.value)}</div>
    </div>
  `).join('') || '<div style="color:var(--muted)">Blackboard vazio neste workspace.</div>';
}

async function postMemoryNote() {
  const key = document.getElementById('bbKey').value.trim();
  const ns = document.getElementById('bbNs').value;
  const value = document.getElementById('bbVal').value.trim();
  if (!key || !value) return;
  const res = await fetch('/api/memory', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Pctx-Token': PCTX_TOKEN },
    body: JSON.stringify({ key, namespace: ns, value })
  });
  const d = await res.json();
  if (d.ok) {
    document.getElementById('bbKey').value = '';
    document.getElementById('bbVal').value = '';
    await refreshSwarm();
  }
}

window.addEventListener('resize', renderLineChart);
loadWorkspaces();
refresh();
startTimer();
</script>
</body>
</html>
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    async fn raw_http(addr: std::net::SocketAddr, req: &str) -> String {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(req.as_bytes()).await.unwrap();
        stream.shutdown().await.unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).await.unwrap();
        resp
    }

    fn status_code(resp: &str) -> u16 {
        resp.lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    }

    #[test]
    fn norm_ws_key_normalizes_separators_and_platform_case() {
        let p = Path::new("/home/User/Repo\\Sub/");
        let key = norm_ws_key(p);
        #[cfg(windows)]
        assert_eq!(key, "/home/user/repo/sub");
        #[cfg(not(windows))]
        assert_eq!(key, "/home/User/Repo/Sub");
    }

    #[test]
    fn is_allowed_origin_accepts_loopback_and_tauri_only() {
        assert!(is_allowed_origin("http://127.0.0.1:7878"));
        assert!(is_allowed_origin("http://localhost:3000"));
        assert!(is_allowed_origin("http://127.0.0.1"));
        assert!(is_allowed_origin("http://localhost"));
        assert!(is_allowed_origin("tauri://localhost"));
        assert!(!is_allowed_origin("https://evil.example"));
        assert!(!is_allowed_origin("http://127.0.0.1.evil.example:80"));
        assert!(!is_allowed_origin("http://localhost:notaport"));
    }

    #[tokio::test]
    async fn csrf_guard_and_atomic_rules_write() {
        let dir = std::env::temp_dir().join(format!(
            "pctx_web_csrf_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("entities.toml"), "secret = \"old\"\n").unwrap();

        let token = "test-session-token-123456";
        let state = new_app_state(dir.clone(), dir.clone(), token.to_string());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router(state);
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        // GET / injects session token into HTML.
        let index_resp = raw_http(
            addr,
            "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status_code(&index_resp), 200);
        assert!(index_resp.contains(token));
        assert!(!index_resp.contains("__PCTX_TOKEN__"));

        let body = serde_json::json!({
            "profiles": "active = \"economy\"\n",
            "filler": "words = []\n",
            "entities": ""
        })
        .to_string();

        // Missing token -> 403.
        let r_missing = raw_http(
            addr,
            &format!(
                "POST /api/rules HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert_eq!(status_code(&r_missing), 403);

        // Wrong token -> 403.
        let r_wrong = raw_http(
            addr,
            &format!(
                "POST /api/rules HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nX-Pctx-Token: nope\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert_eq!(status_code(&r_wrong), 403);

        // Valid token + bad Origin -> 403.
        let r_bad_origin = raw_http(
            addr,
            &format!(
                "POST /api/rules HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nX-Pctx-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert_eq!(status_code(&r_bad_origin), 403);

        // Valid token + valid Origin -> 200 and clears entities.toml atomically.
        let r_ok = raw_http(
            addr,
            &format!(
                "POST /api/rules HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: http://127.0.0.1:7878\r\nContent-Type: application/json\r\nX-Pctx-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert_eq!(status_code(&r_ok), 200);
        assert_eq!(
            fs::read_to_string(dir.join("profiles.toml")).unwrap(),
            "active = \"economy\"\n"
        );
        assert_eq!(fs::read_to_string(dir.join("entities.toml")).unwrap(), "");

        server.abort();
        let _ = fs::remove_dir_all(&dir);
    }

    fn http_body(resp: &str) -> &str {
        resp.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("")
    }

    #[test]
    fn incremental_transcript_tailer_reads_only_appended_bytes() {
        let dir = std::env::temp_dir().join(format!(
            "pctx_tailer_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("transcript.jsonl");
        let line1 =
            "{\"type\":\"USER_INPUT\",\"content\":\"<USER_REQUEST>hello world</USER_REQUEST>\"}\n";
        fs::write(&path, line1).unwrap();

        let cache: TranscriptTailCache = Arc::new(Mutex::new(HashMap::new()));

        let (read1, s1) = read_transcript_incremental(&cache, &path);
        assert_eq!(read1, line1.len() as u64);
        assert_eq!(s1.user_msgs, 1);
        assert_eq!(s1.last_prompt, "hello world");

        // No change -> 0 bytes read.
        let (read_noop, s_noop) = read_transcript_incremental(&cache, &path);
        assert_eq!(read_noop, 0);
        assert_eq!(s_noop.user_msgs, 1);

        // Append line2 -> only line2.len() bytes read.
        let line2 = "{\"type\":\"PLANNER_RESPONSE\",\"model\":\"gemini-test\",\"tool\":\"pctx_code\",\"swarm\":\"swarm_wait\"}\n";
        {
            use std::fs::OpenOptions;
            let mut f = OpenOptions::new().append(true).open(&path).unwrap();
            f.write_all(line2.as_bytes()).unwrap();
        }
        let (read2, s2) = read_transcript_incremental(&cache, &path);
        assert_eq!(read2, line2.len() as u64);
        assert_eq!(s2.user_msgs, 1);
        assert_eq!(s2.planner_turns, 1);
        assert_eq!(s2.pctx_calls, 1);
        assert_eq!(s2.swarm_calls, 1);
        assert_eq!(s2.last_model, "gemini-test");

        // Truncate/rotate file -> resets offset and re-reads from 0.
        let line3 = "{\"type\":\"USER_INPUT\",\"content\":\"rotated\"}\n";
        fs::write(&path, line3).unwrap();
        let (read3, s3) = read_transcript_incremental(&cache, &path);
        assert_eq!(read3, line3.len() as u64);
        assert_eq!(s3.user_msgs, 1);
        assert_eq!(s3.planner_turns, 0);
        assert_eq!(s3.last_prompt, "rotated");

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn daemon_policy_and_recipes_rest_endpoints() {
        let dir = std::env::temp_dir().join(format!(
            "pctx_web_v4_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();

        // Seed a browser recipe in brain.db.
        {
            let store = BrainStore::open(&dir).unwrap();
            store
                .conn()
                .execute(
                    "INSERT INTO browser_recipes (name, url_pattern, steps_json, fallbacks_json, success_count, fail_count)
                     VALUES (?1, ?2, ?3, ?4, 3, 1)",
                    [
                        "login_flow",
                        "https://example.com/login",
                        r#"[{"action":"click","target":"submit"}]"#,
                        "[]",
                    ],
                )
                .unwrap();
        }

        // Seed a swarm session in memory.redb.
        mem_put(&dir, "worker-1", "shared", "k1", "v1", None).unwrap();

        let token = "daemon-v4-test-token";
        let state = new_app_state(dir.clone(), dir.clone(), token.to_string());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router(state);
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        // GET /api/policy returns default policy.
        let r_pol = raw_http(
            addr,
            "GET /api/policy HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status_code(&r_pol), 200);
        let v_pol: serde_json::Value = serde_json::from_str(http_body(&r_pol)).unwrap();
        assert_eq!(v_pol["preset"], "economy");

        // PUT /api/policy without token -> 403.
        let fortress = serde_json::to_string(&Policy::for_preset(PolicyPreset::Fortress)).unwrap();
        let r_put_unauth = raw_http(
            addr,
            &format!(
                "PUT /api/policy HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{fortress}",
                fortress.len()
            ),
        )
        .await;
        assert_eq!(status_code(&r_put_unauth), 403);

        // PUT /api/policy with token -> 200 and saves policy.toml.
        let r_put_ok = raw_http(
            addr,
            &format!(
                "PUT /api/policy HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nX-Pctx-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{fortress}",
                fortress.len()
            ),
        )
        .await;
        assert_eq!(status_code(&r_put_ok), 200);
        assert_eq!(
            Policy::load_for_workspace(&dir).preset,
            PolicyPreset::Fortress
        );

        // POST /api/policy/preset -> balanced.
        let preset_body = r#"{"preset":"balanced"}"#;
        let r_preset = raw_http(
            addr,
            &format!(
                "POST /api/policy/preset HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nX-Pctx-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{preset_body}",
                preset_body.len()
            ),
        )
        .await;
        assert_eq!(status_code(&r_preset), 200);
        assert_eq!(
            Policy::load_for_workspace(&dir).preset,
            PolicyPreset::Balanced
        );

        // GET /api/swarm/blackboard returns redb entry.
        let r_bb = raw_http(
            addr,
            "GET /api/swarm/blackboard HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status_code(&r_bb), 200);
        let v_bb: serde_json::Value = serde_json::from_str(http_body(&r_bb)).unwrap();
        assert_eq!(v_bb["entries"][0]["key"], "k1");

        // GET /api/swarm/sessions responds 200.
        let r_sess = raw_http(
            addr,
            "GET /api/swarm/sessions HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status_code(&r_sess), 200);

        // GET /api/browser/recipes returns seeded recipe.
        let r_rec = raw_http(
            addr,
            "GET /api/browser/recipes HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status_code(&r_rec), 200);
        let v_rec: serde_json::Value = serde_json::from_str(http_body(&r_rec)).unwrap();
        assert_eq!(v_rec["recipes"].as_array().unwrap().len(), 1);
        assert_eq!(v_rec["recipes"][0]["name"], "login_flow");

        // DELETE /api/browser/recipes/login_flow without token -> 403.
        let r_del_unauth = raw_http(
            addr,
            "DELETE /api/browser/recipes/login_flow HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status_code(&r_del_unauth), 403);

        // DELETE /api/browser/recipes/login_flow with token -> 200.
        let r_del = raw_http(
            addr,
            &format!(
                "DELETE /api/browser/recipes/login_flow HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Pctx-Token: {token}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status_code(&r_del), 200);

        // Recipe is now gone -> GET returns empty, second DELETE returns 404.
        let r_rec_after = raw_http(
            addr,
            "GET /api/browser/recipes HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        let v_rec_after: serde_json::Value = serde_json::from_str(http_body(&r_rec_after)).unwrap();
        assert_eq!(v_rec_after["recipes"].as_array().unwrap().len(), 0);

        let r_del_404 = raw_http(
            addr,
            &format!(
                "DELETE /api/browser/recipes/login_flow HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Pctx-Token: {token}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status_code(&r_del_404), 404);

        // Token file write sets 0600 on Unix.
        let tok_path = dir.join("daemon.token");
        write_daemon_token(&tok_path, token).unwrap();
        assert_eq!(fs::read_to_string(&tok_path).unwrap(), token);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&tok_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        server.abort();
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn studio_routes_return_202_and_enforce_csrf() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pctx_studio_daemon_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let rules_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../rules");
        let token = "tok-studio-test";
        let state = new_app_state(dir.clone(), rules_dir, token.to_string());
        let mut ws_rx = state.studio_jobs.subscribe();
        let app = build_router(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        async fn send_http(addr: std::net::SocketAddr, req: &str) -> String {
            let mut stream = TcpStream::connect(addr).await.unwrap();
            stream.write_all(req.as_bytes()).await.unwrap();
            let mut resp = String::new();
            stream.read_to_string(&mut resp).await.unwrap();
            resp
        }

        // GET /api/studio/doctor
        let doc = send_http(
            addr,
            "GET /api/studio/doctor HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status_code(&doc), 200, "doc={doc:?}");
        assert!(http_body(&doc).contains("\"tier\""));

        // POST /api/studio/jobs without token -> 403
        let bad_body = r#"{"kind":"cutout","input":"a.png","output":"b.png"}"#;
        let r403 = raw_http(
            addr,
            &format!(
                "POST /api/studio/jobs HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_body}",
                bad_body.len()
            ),
        )
        .await;
        assert_eq!(status_code(&r403), 403);

        // POST /api/studio/jobs with token -> 202 Accepted
        let input_png = dir.join("in.png");
        let output_png = dir.join("out.png");
        let png_bytes = [137u8, 80, 78, 71, 13, 10, 26, 10];
        let _ = fs::write(&input_png, png_bytes);
        let body = serde_json::json!({
            "kind": "cutout",
            "input": input_png.to_string_lossy(),
            "output": output_png.to_string_lossy(),
        })
        .to_string();
        let r202 = raw_http(
            addr,
            &format!(
                "POST /api/studio/jobs HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Pctx-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert_eq!(status_code(&r202), 202);
        let parsed: serde_json::Value = serde_json::from_str(http_body(&r202)).unwrap();
        let job_id = parsed["job_id"].as_str().unwrap().to_string();

        // Broadcast channel receives studio_job event.
        let ev = tokio::time::timeout(std::time::Duration::from_secs(2), ws_rx.recv())
            .await
            .expect("broadcast timeout")
            .expect("broadcast event");
        assert_eq!(ev["type"], "studio_job");
        assert_eq!(ev["job_id"], job_id);

        // GET /api/studio/jobs and /api/studio/jobs/{id}
        let r_list = raw_http(
            addr,
            "GET /api/studio/jobs HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status_code(&r_list), 200);
        assert!(http_body(&r_list).contains(&job_id));

        let r_one = raw_http(
            addr,
            &format!(
                "GET /api/studio/jobs/{job_id} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status_code(&r_one), 200);

        server.abort();
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn studio_preview_blocks_traversal_and_config_persists() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pctx-studio-preview-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        pctx_studio::rigs::scaffold_project(&dir, "flagship").unwrap();
        fs::write(dir.join("index.html"), "<h1>Studio Preview</h1>").unwrap();

        let rules_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../rules");
        let token = "tok-preview-test";
        let state = new_app_state(dir.clone(), rules_dir, token.to_string());
        let app = build_router(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        async fn send_http(addr: std::net::SocketAddr, req: &str) -> String {
            let mut stream = TcpStream::connect(addr).await.unwrap();
            stream.write_all(req.as_bytes()).await.unwrap();
            let mut resp = String::new();
            stream.read_to_string(&mut resp).await.unwrap();
            resp
        }

        // Open project
        let open_body = serde_json::json!({ "project_dir": dir.to_string_lossy() }).to_string();
        let r_open = send_http(
            addr,
            &format!(
                "POST /api/studio/project/open HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Pctx-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{open_body}",
                open_body.len()
            ),
        )
        .await;
        assert_eq!(status_code(&r_open), 200);
        assert!(http_body(&r_open).contains("/studio-preview/index.html"));

        // Serve index.html with no-store
        let r_idx = send_http(
            addr,
            "GET /studio-preview/index.html HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status_code(&r_idx), 200);
        assert!(r_idx
            .to_ascii_lowercase()
            .contains("cache-control: no-store"));
        assert!(http_body(&r_idx).contains("Studio Preview"));

        // Serve ES module JS with application/javascript MIME type
        let r_js = send_http(
            addr,
            "GET /studio-preview/studio/rigs/director-bridge.js HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status_code(&r_js), 200);
        assert!(r_js.to_ascii_lowercase().contains("application/javascript"));

        // Traversal blocked -> 403 or 400
        let r_trav = send_http(
            addr,
            "GET /studio-preview/..%2F..%2Fetc%2Fpasswd HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        let trav_code = status_code(&r_trav);
        assert!(
            trav_code == 403 || trav_code == 400,
            "unexpected code {trav_code}: {r_trav}"
        );

        // PUT /api/studio/project/config without token -> 403
        let mut cfg =
            pctx_studio::schema::StudioConfig::load(&dir.join("studio.config.json")).unwrap();
        cfg.film_grain_opacity = 0.05;
        let cfg_body = serde_json::json!({
            "project_dir": dir.to_string_lossy(),
            "config": cfg,
        })
        .to_string();
        let r_unauth = send_http(
            addr,
            &format!(
                "PUT /api/studio/project/config HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{cfg_body}",
                cfg_body.len()
            ),
        )
        .await;
        assert_eq!(status_code(&r_unauth), 403);

        // PUT with token -> 200 and persisted
        let r_put = send_http(
            addr,
            &format!(
                "PUT /api/studio/project/config HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Pctx-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{cfg_body}",
                cfg_body.len()
            ),
        )
        .await;
        assert_eq!(status_code(&r_put), 200);
        let reloaded =
            pctx_studio::schema::StudioConfig::load(&dir.join("studio.config.json")).unwrap();
        assert!((reloaded.film_grain_opacity - 0.05).abs() < 1e-6);

        server.abort();
        let _ = fs::remove_dir_all(&dir);
    }
}
