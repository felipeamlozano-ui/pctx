use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pctx_core::core::memory::mem_advance_epoch;
use pctx_core::mcp::{dispatch_tool, tool_schemas, McpProfile};
use pctx_core::policy::{Policy, PolicyPreset};
use pctx_core::web::{daemon_token_path, serve_daemon};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;

/// Serializes tests that temporarily override `HOME` so `daemon.token` and
/// vault resolution never collide with each other or the host's real `~/.pctx`.
static ENV_LOCK: Mutex<()> = Mutex::const_new(());

struct TempWorkspace {
    dir: PathBuf,
}

impl TempWorkspace {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("{prefix}_{}_{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp workspace");
        Self { dir }
    }

    fn path(&self) -> &Path {
        &self.dir
    }

    fn write(&self, rel: &str, content: &str) {
        let full = self.dir.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(full, content).expect("write temp file");
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

struct HomeGuard {
    prev_home: Option<std::ffi::OsString>,
    prev_userprofile: Option<std::ffi::OsString>,
}

impl HomeGuard {
    fn set(path: &Path) -> Self {
        let prev_home = std::env::var_os("HOME");
        let prev_userprofile = std::env::var_os("USERPROFILE");
        std::env::set_var("HOME", path);
        std::env::set_var("USERPROFILE", path);
        Self {
            prev_home,
            prev_userprofile,
        }
    }
}

impl Drop for HomeGuard {
    fn drop(&mut self) {
        match &self.prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        match &self.prev_userprofile {
            Some(v) => std::env::set_var("USERPROFILE", v),
            None => std::env::remove_var("USERPROFILE"),
        }
    }
}

fn rules_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../rules")
}

fn extract_text(result: &Value) -> &str {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("expected MCP text content, got: {result}"))
}

fn parse_tool_json(result: &Value) -> Value {
    let text = extract_text(result);
    serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("expected JSON text from tool, got error {e}: {text}"))
}

fn seed_rust_workspace(ws: &TempWorkspace) {
    ws.write(
        "Cargo.toml",
        r#"[package]
name = "sample_app"
version = "0.1.0"
edition = "2021"
"#,
    );
    ws.write(
        "src/math.rs",
        r#"/// Computes a weighted risk score for a given input signal.
pub fn compute_score(input: i32, weight: i32) -> i32 {
    let clamped = input.clamp(-100, 100);
    let adjusted = clamped.saturating_mul(weight);
    adjusted + 7
}

pub fn normalize_score(raw: i32) -> i32 {
    if raw < 0 {
        0
    } else if raw > 1000 {
        1000
    } else {
        raw
    }
}
"#,
    );
    ws.write(
        "src/service.rs",
        r#"use crate::math::{compute_score, normalize_score};

pub fn evaluate_batch(items: &[i32]) -> Vec<i32> {
    items
        .iter()
        .map(|item| {
            let s = compute_score(*item, 3);
            normalize_score(s)
        })
        .collect()
}
"#,
    );
    ws.write(
        "src/main.rs",
        r#"mod math;
mod service;

fn main() {
    let out = service::evaluate_batch(&[1, 2, 3]);
    println!("{out:?}");
}
"#,
    );
}

#[test]
fn e2e_swarm_lifecycle_via_v4_mcp() {
    let _guard = ENV_LOCK.blocking_lock();
    let ws = TempWorkspace::new("pctx_v4_e2e_swarm");
    let fake_home = TempWorkspace::new("pctx_v4_e2e_swarm_home");
    let _home = HomeGuard::set(fake_home.path());
    seed_rust_workspace(&ws);

    // Ensure the V4 MCP profile advertises both pctx_swarm and pctx_code.
    let schemas = tool_schemas(McpProfile::V4);
    let names: Vec<&str> = schemas
        .as_array()
        .expect("tool_schemas returns array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        names.contains(&"pctx_swarm"),
        "V4 profile missing pctx_swarm: {names:?}"
    );
    assert!(
        names.contains(&"pctx_code"),
        "V4 profile missing pctx_code: {names:?}"
    );

    let rules = rules_dir();
    let session_id = "e2e-swarm-01";

    // 1. plan: create orchestrator.md DAG (T1 -> T2)
    let plan = parse_tool_json(&dispatch_tool(
        "pctx_swarm",
        &json!({
            "action": "plan",
            "workspace": ws.path(),
            "session_id": session_id,
            "tasks": [
                { "id": "T1", "role": "backend", "depends_on": [] },
                { "id": "T2", "role": "tests", "depends_on": ["T1"] }
            ]
        }),
        ws.path(),
        &rules,
    ));
    assert_eq!(plan["ok"], true, "plan failed: {plan}");
    assert_eq!(plan["tasks_count"], 2);
    let orch_path = PathBuf::from(
        plan["orchestrator_path"]
            .as_str()
            .expect("orchestrator_path"),
    );
    assert!(
        orch_path.exists(),
        "orchestrator.md should exist at {}",
        orch_path.display()
    );

    // 2. slice: compute budgeted context slice with deterministic KV-cache prefix hash
    let budget_tokens = 260usize;
    let slice_args = json!({
        "action": "slice",
        "workspace": ws.path(),
        "worker_id": "worker-t1",
        "role": "backend",
        "seeds": ["src/service.rs"],
        "shared_prefix_paths": ["src/math.rs"],
        "budget_tokens": budget_tokens,
        "since_seq": 0
    });
    let slice_a = parse_tool_json(&dispatch_tool("pctx_swarm", &slice_args, ws.path(), &rules));
    let slice_b = parse_tool_json(&dispatch_tool("pctx_swarm", &slice_args, ws.path(), &rules));

    let total_tokens = slice_a["total_tokens"]
        .as_u64()
        .expect("total_tokens numeric") as usize;
    assert!(
        total_tokens <= budget_tokens,
        "slice exceeded budget: {total_tokens} > {budget_tokens}"
    );
    let prefix_a = slice_a["immutable_prefix_hash"]
        .as_str()
        .expect("immutable_prefix_hash");
    let prefix_b = slice_b["immutable_prefix_hash"]
        .as_str()
        .expect("immutable_prefix_hash");
    assert!(!prefix_a.is_empty(), "immutable_prefix_hash must be set");
    assert_eq!(
        prefix_a, prefix_b,
        "canonical KV-cache prefix hash must be deterministic"
    );

    // 3. publish: write facts to redb + mark T1 done, unblocking T2 -> ready
    let publish = parse_tool_json(&dispatch_tool(
        "pctx_swarm",
        &json!({
            "action": "publish",
            "workspace": ws.path(),
            "session_id": session_id,
            "task_id": "T1",
            "role": "backend",
            "agent_id": "worker-t1",
            "namespace": "contracts",
            "summary": "Confirmed compute_score contract",
            "facts": [
                {
                    "key": "score_range",
                    "value": "normalize_score clamps output to [0, 1000]",
                    "ttl_turns": 1
                }
            ]
        }),
        ws.path(),
        &rules,
    ));
    assert_eq!(publish["ok"], true, "publish failed: {publish}");
    assert_eq!(publish["facts_count"], 1);
    let published_seq = publish["seq"].as_u64().expect("published seq");
    assert!(published_seq >= 1);

    let pub_tasks = publish["tasks"].as_array().expect("tasks array");
    let t1 = pub_tasks.iter().find(|t| t["id"] == "T1").expect("T1");
    let t2 = pub_tasks.iter().find(|t| t["id"] == "T2").expect("T2");
    assert_eq!(t1["status"], "done");
    assert_eq!(
        t2["status"], "ready",
        "publishing T1 must unblock T2 to ready"
    );

    // 4. sync: delta facts from redb with epoch TTL filtering
    let sync = parse_tool_json(&dispatch_tool(
        "pctx_swarm",
        &json!({
            "action": "sync",
            "workspace": ws.path(),
            "since_seq": 0,
            "namespace": "contracts"
        }),
        ws.path(),
        &rules,
    ));
    assert_eq!(sync["ok"], true, "sync failed: {sync}");
    let epoch = sync["epoch"].as_u64().expect("epoch");
    assert_eq!(epoch, 0, "initial epoch should be 0 before turn advance");
    let entries = sync["entries"].as_array().expect("entries array");
    assert_eq!(entries.len(), 1, "expected 1 delta fact, got: {entries:?}");
    assert_eq!(entries[0]["key"], "score_range");
    assert!(entries[0]["value"]
        .as_str()
        .unwrap_or("")
        .contains("[0, 1000]"));

    // Delta sync from latest seq returns empty list.
    let sync_delta = parse_tool_json(&dispatch_tool(
        "pctx_swarm",
        &json!({
            "action": "sync",
            "workspace": ws.path(),
            "since_seq": published_seq,
            "namespace": "contracts"
        }),
        ws.path(),
        &rules,
    ));
    assert_eq!(
        sync_delta["entries"]
            .as_array()
            .expect("delta entries")
            .len(),
        0
    );

    // Advance epoch from 0 -> 1 so the ttl_turns=1 fact is filtered out by epoch TTL.
    let next_epoch = mem_advance_epoch(ws.path()).expect("advance epoch");
    assert_eq!(next_epoch, 1);
    let sync_expired = parse_tool_json(&dispatch_tool(
        "pctx_swarm",
        &json!({
            "action": "sync",
            "workspace": ws.path(),
            "since_seq": 0,
            "namespace": "contracts"
        }),
        ws.path(),
        &rules,
    ));
    assert_eq!(sync_expired["epoch"].as_u64(), Some(next_epoch));
    assert!(
        sync_expired["entries"]
            .as_array()
            .expect("expired entries")
            .is_empty(),
        "ttl_turns=1 fact must be filtered out after epoch advances to 1"
    );

    // 5. status: reflects updated DAG + epoch
    let status = parse_tool_json(&dispatch_tool(
        "pctx_swarm",
        &json!({
            "action": "status",
            "workspace": ws.path(),
            "session_id": session_id
        }),
        ws.path(),
        &rules,
    ));
    assert_eq!(status["ok"], true, "status failed: {status}");
    assert_eq!(status["epoch"].as_u64(), Some(next_epoch));
    let status_tasks = status["tasks"].as_array().expect("status tasks");
    let st1 = status_tasks.iter().find(|t| t["id"] == "T1").expect("T1");
    let st2 = status_tasks.iter().find(|t| t["id"] == "T2").expect("T2");
    assert_eq!(st1["status"], "done");
    assert_eq!(st2["status"], "ready");
}

#[test]
fn e2e_pctx_code_skeleton_and_impact() {
    let _guard = ENV_LOCK.blocking_lock();
    let ws = TempWorkspace::new("pctx_v4_e2e_code");
    let rules = rules_dir();
    seed_rust_workspace(&ws);

    // skeleton: compact AST outline for src/math.rs
    let skel_res = dispatch_tool(
        "pctx_code",
        &json!({
            "action": "skeleton",
            "workspace": ws.path(),
            "path": "src/math.rs"
        }),
        ws.path(),
        &rules,
    );
    let skel = extract_text(&skel_res);
    assert!(
        skel.contains("compute_score"),
        "skeleton missing compute_score: {skel}"
    );
    assert!(
        skel.contains("normalize_score"),
        "skeleton missing normalize_score: {skel}"
    );
    assert!(
        !skel.contains("saturating_mul"),
        "skeleton should elide function body details: {skel}"
    );

    // impact: caller/callee graph around compute_score
    let impact_res = dispatch_tool(
        "pctx_code",
        &json!({
            "action": "impact",
            "workspace": ws.path(),
            "target": "compute_score",
            "depth": 3
        }),
        ws.path(),
        &rules,
    );
    let impact_text = extract_text(&impact_res);
    assert!(
        !impact_text.starts_with("error:"),
        "impact returned error: {impact_text}"
    );
    let impact_json: Value = serde_json::from_str(impact_text)
        .unwrap_or_else(|e| panic!("impact output not valid JSON ({e}): {impact_text}"));
    let rendered = impact_json.to_string();
    assert!(
        rendered.contains("service") || rendered.contains("evaluate_batch"),
        "impact graph should include caller service/evaluate_batch: {rendered}"
    );
}

async fn send_http(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect to daemon");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write HTTP request");
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.expect("read response");
    String::from_utf8_lossy(&buf).into_owned()
}

fn http_status(raw: &str) -> u16 {
    raw.lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0)
}

fn reserve_ephemeral_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("local_addr").port()
}

#[tokio::test]
async fn e2e_daemon_token_handshake_and_policy_persistence() {
    let _guard = ENV_LOCK.lock().await;
    let ws = TempWorkspace::new("pctx_v4_e2e_daemon_ws");
    let fake_home = TempWorkspace::new("pctx_v4_e2e_daemon_home");
    let _home = HomeGuard::set(fake_home.path());
    let rules = rules_dir();
    let port = reserve_ephemeral_port();

    let server_ws = ws.path().to_path_buf();
    let server = tokio::spawn(async move {
        let _ = serve_daemon(server_ws, rules, port).await;
    });

    // Wait until the daemon writes daemon.token and starts accepting connections.
    let tok_path = daemon_token_path();
    assert_eq!(
        tok_path,
        fake_home.path().join(".pctx").join("daemon.token")
    );

    let mut ready = false;
    for _ in 0..40 {
        if tok_path.exists() && TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(ready, "daemon did not become ready on 127.0.0.1:{port}");

    // Verify Unix file permissions are strictly 0600.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&tok_path)
            .expect("token metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "daemon.token must be mode 0600, got {:o}",
            mode
        );
    }

    let token = fs::read_to_string(&tok_path)
        .expect("read daemon.token")
        .trim()
        .to_string();
    assert!(!token.is_empty(), "daemon.token must not be empty");

    let body = r#"{"preset":"fortress"}"#;

    // 1. Missing X-Pctx-Token -> 403
    let req_missing = format!(
        "POST /api/policy/preset HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let resp_missing = send_http(port, &req_missing).await;
    assert_eq!(
        http_status(&resp_missing),
        403,
        "expected 403 without token, got:\n{resp_missing}"
    );

    // 2. Wrong X-Pctx-Token -> 403
    let req_wrong = format!(
        "POST /api/policy/preset HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nX-Pctx-Token: wrong-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let resp_wrong = send_http(port, &req_wrong).await;
    assert_eq!(
        http_status(&resp_wrong),
        403,
        "expected 403 with wrong token, got:\n{resp_wrong}"
    );

    // 3. Valid X-Pctx-Token -> 200 and persists .pctx/policy.toml
    let req_valid = format!(
        "POST /api/policy/preset HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nX-Pctx-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let resp_valid = send_http(port, &req_valid).await;
    assert_eq!(
        http_status(&resp_valid),
        200,
        "expected 200 with valid token, got:\n{resp_valid}"
    );

    let policy_path = ws.path().join(".pctx").join("policy.toml");
    assert!(
        policy_path.exists(),
        "expected .pctx/policy.toml to be persisted at {}",
        policy_path.display()
    );
    assert_eq!(
        Policy::load_for_workspace(ws.path()).preset,
        PolicyPreset::Fortress
    );

    // 4. GET /api/health
    let health = send_http(
        port,
        &format!("GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(http_status(&health), 200, "health:\n{health}");
    assert!(health.contains("\"status\":\"ok\""));

    // 5. GET /api/telemetry
    let telem = send_http(
        port,
        &format!(
            "GET /api/telemetry HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(http_status(&telem), 200, "telemetry:\n{telem}");
    assert!(telem.contains("\"preset\":\"fortress\""));

    // 6. POST /api/control/kill-switch (403 without token, 200 with token, reflected in /api/health)
    let ks_body = r#"{"paused":true}"#;
    let ks_no_tok = format!(
        "POST /api/control/kill-switch HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ks_body}",
        ks_body.len()
    );
    assert_eq!(http_status(&send_http(port, &ks_no_tok).await), 403);
    let ks_ok = format!(
        "POST /api/control/kill-switch HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nX-Pctx-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ks_body}",
        ks_body.len()
    );
    let ks_resp = send_http(port, &ks_ok).await;
    assert_eq!(http_status(&ks_resp), 200, "kill-switch:\n{ks_resp}");
    assert!(ks_resp.contains("\"paused\":true"));
    let health_paused = send_http(
        port,
        &format!("GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(health_paused.contains("\"paused\":true"));

    // 7. POST /api/browser/recipes/{name}/run (403 without token, 404 missing recipe)
    let run_no_tok = format!(
        "POST /api/browser/recipes/missing/run HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    assert_eq!(http_status(&send_http(port, &run_no_tok).await), 403);
    let run_missing = format!(
        "POST /api/browser/recipes/missing/run HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nX-Pctx-Token: {token}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    let run_missing_resp = send_http(port, &run_missing).await;
    assert_eq!(
        http_status(&run_missing_resp),
        404,
        "missing recipe:\n{run_missing_resp}"
    );

    // 8. GET /api/sidecar/probe & GET /api/sidecar/models & POST /api/sidecar/unload
    let probe = send_http(
        port,
        &format!(
            "GET /api/sidecar/probe HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(http_status(&probe), 200, "probe:\n{probe}");
    assert!(probe.contains("\"runtime\":"), "probe:\n{probe}");
    assert!(!probe.contains("planned_v4.1"), "probe:\n{probe}");

    let models = send_http(
        port,
        &format!(
            "GET /api/sidecar/models HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(http_status(&models), 200, "models:\n{models}");
    assert!(models.contains("\"models\":["));
    assert!(models.contains("\"runtime\":"), "models:\n{models}");
    assert!(!models.contains("planned_v4.1"), "models:\n{models}");

    let unload_body = r#"{"all_idle":true}"#;
    let unload_no_tok = format!(
        "POST /api/sidecar/unload HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{unload_body}",
        unload_body.len()
    );
    assert_eq!(http_status(&send_http(port, &unload_no_tok).await), 403);
    let unload_ok = format!(
        "POST /api/sidecar/unload HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nX-Pctx-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{unload_body}",
        unload_body.len()
    );
    let unload_resp = send_http(port, &unload_ok).await;
    assert_eq!(http_status(&unload_resp), 200, "unload:\n{unload_resp}");
    assert!(
        unload_resp.contains("\"unloaded\":"),
        "unload:\n{unload_resp}"
    );
    assert!(
        unload_resp.contains("\"runtime\":"),
        "unload:\n{unload_resp}"
    );

    // 9. GET /ws/telemetry WebSocket handshake (101 Switching Protocols + initial JSON frame)
    let mut ws_stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect ws");
    let ws_req = format!(
        "GET /ws/telemetry HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    ws_stream
        .write_all(ws_req.as_bytes())
        .await
        .expect("write ws upgrade");
    let mut ws_buf = vec![0u8; 4096];
    let n = ws_stream.read(&mut ws_buf).await.expect("read ws response");
    let ws_head = String::from_utf8_lossy(&ws_buf[..n]);
    assert!(
        ws_head.contains("101 Switching Protocols"),
        "expected 101 Switching Protocols, got:\n{ws_head}"
    );
    drop(ws_stream);

    server.abort();
}
