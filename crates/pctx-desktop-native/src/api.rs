use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

pub const DAEMON_BASE_URL: &str = "http://127.0.0.1:4200";
const APP_ORIGIN: &str = "tauri://localhost";
const TOKEN_HEADER: &str = "X-Pctx-Token";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct AppSnapshot {
    pub online: bool,
    pub workspace: String,
    pub workspaces: Vec<WorkspaceEntry>,
    pub preset: String,
    pub paused: bool,
    pub runs_count: u64,
    pub tokens_saved_pct: f64,
    pub total_repo_bytes: u64,
    pub total_sent_bytes: u64,
    pub health_score: f32, // 0.0..=1.0
    pub n_star: u32,
    pub current_turn: u32,
    pub remaining_turns: u32,
    pub action_label: String,
    pub p_tok: f32,
    pub risk_h: f32,
    pub d_drift: f32,
    pub policy: Value,
    pub probe: Option<ProbeSnapshot>,
    pub models: Vec<ModelEntry>,
    pub runtime: Option<RuntimeSnapshot>,
    pub swarm_sessions: Vec<Value>,
    pub blackboard: Vec<Value>,
    pub recipes: Vec<Value>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct WorkspaceEntry {
    pub name: String,
    pub path: String,
    pub has_pctx: bool,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct ProbeSnapshot {
    pub profile: String,
    pub total_ram_mb: u64,
    pub free_ram_mb: u64,
    pub cpu_cores: usize,
    pub avx2: bool,
    pub avx512: bool,
    pub neon: bool,
    pub gpu_name: String,
    pub gpu_vram_total_mb: u64,
    pub summary: String,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct ModelEntry {
    pub id: String,
    pub state: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct RuntimeSnapshot {
    pub state: String,
    pub backend: String,
    pub calls: u64,
    pub avg_latency_ms: f64,
    pub estimated_ram_mb: f64,
    pub idle_ttl_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BenchSnapshot {
    pub backend: String,
    pub model: String,
    pub dimensions: usize,
    pub iterations: usize,
    pub load_ms: f64,
    pub avg_embed_ms: f64,
    pub p95_embed_ms: f64,
    pub estimated_ram_mb: f64,
    pub sample_cosine_similar_vs_unrelated: (f32, f32),
}

pub fn home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        env::var_os("USERPROFILE")
            .or_else(|| env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }
    #[cfg(not(windows))]
    {
        env::var_os("HOME")
            .or_else(|| env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

pub fn read_daemon_token() -> Option<String> {
    let raw = fs::read_to_string(home_dir().join(".pctx").join("daemon.token")).ok()?;
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

pub fn locate_pctx_binary() -> PathBuf {
    let bin_name = if cfg!(windows) { "pctx.exe" } else { "pctx" };
    let installed = home_dir().join(".gemini").join("bin").join(bin_name);
    if installed.is_file() {
        return installed;
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(bin_name);
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    PathBuf::from(bin_name)
}

pub fn spawn_daemon() -> Option<Child> {
    let bin = locate_pctx_binary();
    let mut cmd = Command::new(bin);
    cmd.args(["daemon", "--port", "4200"]);
    // Pick a real workspace if available so the dashboard starts with context
    let default_ws = home_dir()
        .join(".gemini")
        .join("antigravity")
        .join("scratch")
        .join("pctx");
    if default_ws.is_dir() {
        cmd.current_dir(default_ws);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_millis(800))
        .timeout_read(Duration::from_secs(60))
        .timeout_write(Duration::from_secs(5))
        .build()
}

fn get_json(path: &str) -> Result<Value, String> {
    let url = format!("{DAEMON_BASE_URL}{path}");
    let mut req = agent().get(&url).set("Origin", APP_ORIGIN);
    if let Some(tok) = read_daemon_token() {
        req = req.set(TOKEN_HEADER, &tok);
    }
    req.call()
        .map_err(|e| e.to_string())?
        .into_json::<Value>()
        .map_err(|e| e.to_string())
}

fn post_json(path: &str, body: Value) -> Result<Value, String> {
    let url = format!("{DAEMON_BASE_URL}{path}");
    let mut req = agent()
        .post(&url)
        .set("Origin", APP_ORIGIN)
        .set("Content-Type", "application/json");
    if let Some(tok) = read_daemon_token() {
        req = req.set(TOKEN_HEADER, &tok);
    }
    req.send_json(body)
        .map_err(|e| e.to_string())?
        .into_json::<Value>()
        .map_err(|e| e.to_string())
}

pub fn daemon_is_online() -> bool {
    get_json("/api/health").is_ok()
}

pub fn fetch_snapshot() -> AppSnapshot {
    let Ok(tel) = get_json("/api/telemetry") else {
        return AppSnapshot {
            online: false,
            last_error: Some("Daemon offline (127.0.0.1:4200)".to_string()),
            ..Default::default()
        };
    };

    let mut snap = AppSnapshot {
        online: true,
        workspace: tel["workspace"].as_str().unwrap_or(".").to_string(),
        preset: tel["preset"].as_str().unwrap_or("economy").to_string(),
        paused: tel["paused"].as_bool().unwrap_or(false),
        runs_count: tel["runs_count"].as_u64().unwrap_or(0),
        tokens_saved_pct: tel["tokens_saved_pct"].as_f64().unwrap_or(0.0),
        total_repo_bytes: tel["total_repo_bytes"].as_u64().unwrap_or(0),
        total_sent_bytes: tel["total_sent_bytes"].as_u64().unwrap_or(0),
        policy: tel["policy"].clone(),
        ..Default::default()
    };

    // Real schema from pctx daemon: session_health.breakdown.health_score & solver.n_star
    let bd = &tel["session_health"]["breakdown"];
    let solver = &tel["session_health"]["solver"];
    snap.health_score = bd["health_score"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) as f32;
    snap.p_tok = bd["p_tok"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32;
    snap.risk_h = bd["risk_h"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32;
    snap.d_drift = bd["d_drift"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32;
    snap.n_star = solver["n_star"].as_u64().unwrap_or(0) as u32;
    snap.current_turn = solver["current_turn"].as_u64().unwrap_or(1) as u32;
    snap.remaining_turns = solver["recommendation"]["remaining_optimal_turns"]
        .as_u64()
        .unwrap_or(0) as u32;
    snap.action_label = solver["recommendation"]["action"]
        .as_str()
        .unwrap_or("continue")
        .to_string();

    if let Ok(ws_val) = get_json("/api/workspaces") {
        if let Some(arr) = ws_val["workspaces"].as_array() {
            snap.workspaces = arr
                .iter()
                .map(|w| WorkspaceEntry {
                    name: w["name"].as_str().unwrap_or("workspace").to_string(),
                    path: w["path"].as_str().unwrap_or(".").to_string(),
                    has_pctx: w["has_pctx"].as_bool().unwrap_or(false),
                })
                .collect();
        }
    }

    if let Ok(pr) = get_json("/api/sidecar/probe") {
        let p = &pr["probe"];
        let hw = &p["hardware"];
        snap.probe = Some(ProbeSnapshot {
            profile: p["profile"].as_str().unwrap_or("modest").to_string(),
            total_ram_mb: hw["total_ram_mb"].as_u64().unwrap_or(0),
            free_ram_mb: hw["free_ram_mb"].as_u64().unwrap_or(0),
            cpu_cores: hw["cpu_cores"].as_u64().unwrap_or(1) as usize,
            avx2: hw["avx2"].as_bool().unwrap_or(false),
            avx512: hw["avx512"].as_bool().unwrap_or(false),
            neon: hw["neon"].as_bool().unwrap_or(false),
            gpu_name: hw["gpu_name"].as_str().unwrap_or("—").to_string(),
            gpu_vram_total_mb: hw["gpu_vram_total_mb"].as_u64().unwrap_or(0),
            summary: p["summary"].as_str().unwrap_or("").to_string(),
        });
    }

    if let Ok(md) = get_json("/api/sidecar/models") {
        if let Some(arr) = md["models"].as_array() {
            snap.models = arr
                .iter()
                .map(|m| ModelEntry {
                    id: m["id"].as_str().unwrap_or("").to_string(),
                    state: m["state"].as_str().unwrap_or("missing").to_string(),
                    bytes: m["bytes"].as_u64().unwrap_or(0),
                    sha256: m["sha256"].as_str().unwrap_or("").to_string(),
                })
                .collect();
        }
        let rt = &md["runtime"];
        if rt.is_object() {
            snap.runtime = Some(RuntimeSnapshot {
                state: rt["state"].as_str().unwrap_or("idle_unloaded").to_string(),
                backend: rt["backend"].as_str().unwrap_or("unknown").to_string(),
                calls: rt["calls"].as_u64().unwrap_or(0),
                avg_latency_ms: rt["avg_latency_ms"].as_f64().unwrap_or(0.0),
                estimated_ram_mb: rt["estimated_ram_mb"].as_f64().unwrap_or(0.0),
                idle_ttl_secs: rt["idle_ttl_secs"].as_u64().unwrap_or(120),
            });
        }
    }

    if let Ok(sw) = get_json("/api/swarm/sessions") {
        if let Some(arr) = sw["sessions"].as_array() {
            snap.swarm_sessions = arr.clone();
        }
    }

    if let Ok(bb) = get_json("/api/swarm/blackboard") {
        if let Some(arr) = bb["entries"].as_array() {
            snap.blackboard = arr.clone();
        }
    }

    if let Ok(rc) = get_json("/api/browser/recipes") {
        if let Some(arr) = rc["recipes"].as_array() {
            snap.recipes = arr.clone();
        }
    }

    snap
}

pub fn set_preset(preset: &str) -> Result<String, String> {
    post_json("/api/policy/preset", json!({ "preset": preset }))?;
    Ok(format!("Preset '{preset}' salvo em .pctx/policy.toml"))
}

pub fn select_workspace(path: &str) -> Result<String, String> {
    post_json("/api/workspaces/select", json!({ "path": path }))?;
    Ok(format!("Workspace alterado: {path}"))
}

pub fn toggle_kill_switch(paused: bool) -> Result<String, String> {
    post_json("/api/control/kill-switch", json!({ "paused": paused }))?;
    Ok(if paused {
        "Guards pausados"
    } else {
        "Guards ativos"
    }
    .to_string())
}

pub fn compile_handoff() -> Result<String, String> {
    post_json("/api/handoff", json!({}))?;
    Ok("Handoff compilado".to_string())
}

pub fn pull_model(model_id: &str) -> Result<String, String> {
    post_json("/api/sidecar/pull", json!({ "model_id": model_id }))?;
    Ok(format!("Modelo '{model_id}' verificado"))
}

pub fn unload_models() -> Result<String, String> {
    let v = post_json("/api/sidecar/unload", json!({ "all_idle": true }))?;
    let unloaded = v["unloaded"].as_bool().unwrap_or(false);
    Ok(if unloaded {
        "Modelos descarregados da RAM"
    } else {
        "Nenhum modelo residente"
    }
    .to_string())
}

pub fn run_local_bench() -> Result<BenchSnapshot, String> {
    let bin = locate_pctx_binary();
    let mut cmd = Command::new(bin);
    cmd.args(["sidecar", "bench", "--iterations", "30", "--json"]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    serde_json::from_slice::<BenchSnapshot>(&out.stdout).map_err(|e| e.to_string())
}
