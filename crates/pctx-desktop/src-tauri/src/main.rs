#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::Duration;

use reqwest::{Client, Method, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

const DAEMON_BASE_URL: &str = "http://127.0.0.1:4200";
const DAEMON_WS_URL: &str = "ws://127.0.0.1:4200/ws/telemetry";
const DAEMON_PORT: &str = "4200";
const TOKEN_HEADER: &str = "X-Pctx-Token";
const APP_ORIGIN: &str = "tauri://localhost";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

struct AppState {
    http: Client,
    tray: Mutex<Option<TrayHandles>>,
    paused: Mutex<bool>,
    daemon_child: Mutex<Option<Child>>,
}

struct TrayHandles {
    preset_item: MenuItem<tauri::Wry>,
    health_item: MenuItem<tauri::Wry>,
    pause_item: MenuItem<tauri::Wry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DaemonConfig {
    base_url: String,
    ws_url: String,
    token_path: String,
    token_present: bool,
    paused: bool,
}

fn home_dir() -> PathBuf {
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

fn daemon_token_path() -> PathBuf {
    home_dir().join(".pctx").join("daemon.token")
}

fn read_daemon_token() -> Option<String> {
    let raw = fs::read_to_string(daemon_token_path()).ok()?;
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn locate_pctx_binary() -> Option<PathBuf> {
    let bin_name = if cfg!(windows) { "pctx.exe" } else { "pctx" };

    // 1. %USERPROFILE%\.gemini\bin\pctx.exe
    let installed = home_dir().join(".gemini").join("bin").join(bin_name);
    if installed.is_file() {
        return Some(installed);
    }

    // 2. Sibling binary next to pctx-desktop.exe
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(bin_name);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }

    // 3. Fallback to PATH
    Some(PathBuf::from(bin_name))
}

fn spawn_daemon_process() -> Option<Child> {
    let bin = locate_pctx_binary()?;
    let mut cmd = Command::new(bin);
    cmd.args(["daemon", "--port", DAEMON_PORT]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()
}

async fn is_daemon_healthy(client: &Client) -> bool {
    client
        .get(format!("{DAEMON_BASE_URL}/api/health"))
        .timeout(Duration::from_millis(800))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

async fn ensure_daemon_running(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();
    if is_daemon_healthy(&state.http).await {
        return true;
    }

    if let Some(child) = spawn_daemon_process() {
        if let Ok(mut guard) = state.daemon_child.lock() {
            *guard = Some(child);
        }
    }

    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if is_daemon_healthy(&state.http).await {
            return true;
        }
    }
    false
}

fn kill_managed_daemon(state: &AppState) {
    if let Ok(mut guard) = state.daemon_child.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn build_request(client: &Client, method: Method, path: &str) -> RequestBuilder {
    let url = format!("{DAEMON_BASE_URL}{path}");
    let mut req = client.request(method, url).header("Origin", APP_ORIGIN);
    if let Some(token) = read_daemon_token() {
        req = req.header(TOKEN_HEADER, token);
    }
    req
}

async fn daemon_json(
    client: &Client,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let mut req = build_request(client, method, path);
    if let Some(payload) = body {
        req = req.json(&payload);
    }

    let resp = req
        .send()
        .await
        .map_err(|err| format!("daemon unavailable ({path}): {err}"))?;

    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|err| format!("failed to read daemon response: {err}"))?;

    if !status.is_success() {
        return Err(format!("daemon returned HTTP {status}: {text}"));
    }

    if text.trim().is_empty() {
        return Ok(json!({ "ok": true }));
    }

    serde_json::from_str::<Value>(&text)
        .map_err(|err| format!("invalid JSON from daemon ({path}): {err}"))
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn apply_pause_label(state: &State<AppState>, paused: bool) {
    if let Ok(mut guard) = state.paused.lock() {
        *guard = paused;
    }
    if let Ok(tray_guard) = state.tray.lock() {
        if let Some(handles) = tray_guard.as_ref() {
            let label = if paused {
                "Retomar Guards (Kill-Switch ON)"
            } else {
                "Pausar / Kill-Switch"
            };
            let _ = handles.pause_item.set_text(label);
        }
    }
}

#[tauri::command]
fn get_daemon_config(state: State<'_, AppState>) -> DaemonConfig {
    let token_path = daemon_token_path();
    let token_present = read_daemon_token().is_some();
    let paused = state.paused.lock().map(|g| *g).unwrap_or(false);

    DaemonConfig {
        base_url: DAEMON_BASE_URL.to_string(),
        ws_url: DAEMON_WS_URL.to_string(),
        token_path: token_path.display().to_string(),
        token_present,
        paused,
    }
}

#[tauri::command]
async fn start_daemon(app: AppHandle) -> Result<bool, String> {
    Ok(ensure_daemon_running(&app).await)
}

#[tauri::command]
async fn restart_daemon(app: AppHandle) -> Result<bool, String> {
    {
        let state = app.state::<AppState>();
        kill_managed_daemon(&state);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(ensure_daemon_running(&app).await)
}

#[tauri::command]
async fn daemon_health(state: State<'_, AppState>) -> Result<Value, String> {
    daemon_json(&state.http, Method::GET, "/api/health", None).await
}

#[tauri::command]
async fn get_workspaces(state: State<'_, AppState>) -> Result<Value, String> {
    daemon_json(&state.http, Method::GET, "/api/workspaces", None).await
}

#[tauri::command]
async fn select_workspace(state: State<'_, AppState>, path: String) -> Result<Value, String> {
    daemon_json(
        &state.http,
        Method::POST,
        "/api/workspaces/select",
        Some(json!({ "path": path })),
    )
    .await
}

#[tauri::command]
async fn get_telemetry(state: State<'_, AppState>) -> Result<Value, String> {
    daemon_json(&state.http, Method::GET, "/api/telemetry", None).await
}

#[tauri::command]
async fn get_policy(state: State<'_, AppState>) -> Result<Value, String> {
    daemon_json(&state.http, Method::GET, "/api/policy", None).await
}

#[tauri::command]
async fn save_policy(state: State<'_, AppState>, policy: Value) -> Result<Value, String> {
    daemon_json(&state.http, Method::POST, "/api/policy", Some(policy)).await
}

#[tauri::command]
async fn set_preset(state: State<'_, AppState>, preset: String) -> Result<Value, String> {
    let result = daemon_json(
        &state.http,
        Method::POST,
        "/api/policy/preset",
        Some(json!({ "preset": preset })),
    )
    .await;

    if result.is_ok() {
        if let Ok(tray_guard) = state.tray.lock() {
            if let Some(handles) = tray_guard.as_ref() {
                let _ = handles.preset_item.set_text(format_preset_label(&preset));
            }
        }
    }

    result
}

#[tauri::command]
async fn compile_handoff(state: State<'_, AppState>) -> Result<Value, String> {
    daemon_json(&state.http, Method::POST, "/api/handoff", Some(json!({}))).await
}

#[tauri::command]
async fn toggle_kill_switch(state: State<'_, AppState>, paused: bool) -> Result<Value, String> {
    apply_pause_label(&state, paused);
    daemon_json(
        &state.http,
        Method::POST,
        "/api/control/kill-switch",
        Some(json!({ "paused": paused })),
    )
    .await
}

#[tauri::command]
async fn get_swarm_sessions(state: State<'_, AppState>) -> Result<Value, String> {
    daemon_json(&state.http, Method::GET, "/api/swarm/sessions", None).await
}

#[tauri::command]
async fn get_swarm_blackboard(state: State<'_, AppState>) -> Result<Value, String> {
    daemon_json(&state.http, Method::GET, "/api/swarm/blackboard", None).await
}

#[tauri::command]
async fn get_browser_recipes(state: State<'_, AppState>) -> Result<Value, String> {
    daemon_json(&state.http, Method::GET, "/api/browser/recipes", None).await
}

#[tauri::command]
async fn rerun_browser_recipe(state: State<'_, AppState>, name: String) -> Result<Value, String> {
    let path = format!("/api/browser/recipes/{}/run", encode_segment(&name));
    daemon_json(&state.http, Method::POST, &path, Some(json!({}))).await
}

#[tauri::command]
async fn delete_browser_recipe(state: State<'_, AppState>, name: String) -> Result<Value, String> {
    let path = format!("/api/browser/recipes/{}", encode_segment(&name));
    daemon_json(&state.http, Method::DELETE, &path, None).await
}

#[tauri::command]
async fn get_local_models(state: State<'_, AppState>) -> Result<Value, String> {
    daemon_json(&state.http, Method::GET, "/api/sidecar/models", None).await
}

#[tauri::command]
async fn probe_hardware(state: State<'_, AppState>) -> Result<Value, String> {
    daemon_json(&state.http, Method::GET, "/api/sidecar/probe", None).await
}

#[tauri::command]
async fn pull_local_model(state: State<'_, AppState>, model_id: String) -> Result<Value, String> {
    daemon_json(
        &state.http,
        Method::POST,
        "/api/sidecar/pull",
        Some(json!({ "model_id": model_id })),
    )
    .await
}

#[tauri::command]
async fn unload_local_model(
    state: State<'_, AppState>,
    model_id: Option<String>,
) -> Result<Value, String> {
    let payload = match model_id {
        Some(id) => json!({ "model_id": id }),
        None => json!({ "all_idle": true }),
    };
    daemon_json(
        &state.http,
        Method::POST,
        "/api/sidecar/unload",
        Some(payload),
    )
    .await
}

#[tauri::command]
fn update_tray_status(
    state: State<'_, AppState>,
    preset: String,
    health_pct: f64,
    health_label: String,
    paused: Option<bool>,
) {
    if let Ok(tray_guard) = state.tray.lock() {
        if let Some(handles) = tray_guard.as_ref() {
            let _ = handles.preset_item.set_text(format_preset_label(&preset));
            let health_text = format!(
                "N* Saúde: {:.0}% ({health_label})",
                health_pct.clamp(0.0, 100.0)
            );
            let _ = handles.health_item.set_text(health_text);
        }
    }
    if let Some(p) = paused {
        apply_pause_label(&state, p);
    }
}

fn format_preset_label(preset: &str) -> String {
    let lower = preset.to_ascii_lowercase();
    let display = match lower.as_str() {
        "observe" => "Observe",
        "balanced" => "Balanced",
        "economy" => "Economy",
        "fortress" => "Fortress",
        other => other,
    };
    format!("Preset: {display}")
}

fn encode_segment(input: &str) -> String {
    input
        .bytes()
        .flat_map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                vec![b as char]
            }
            _ => format!("%{b:02X}").chars().collect(),
        })
        .collect()
}

fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let preset_item = MenuItem::with_id(app, "preset_status", "Preset: —", false, None::<&str>)?;
    let health_item = MenuItem::with_id(app, "health_status", "N* Saúde: —", false, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let open_item = MenuItem::with_id(
        app,
        "open_panel",
        "Abrir Control Center",
        true,
        None::<&str>,
    )?;
    let restart_item = MenuItem::with_id(
        app,
        "restart_daemon",
        "Reiniciar Daemon",
        true,
        None::<&str>,
    )?;
    let pause_item = MenuItem::with_id(
        app,
        "pause_toggle",
        "Pausar / Kill-Switch",
        true,
        None::<&str>,
    )?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(
        app,
        "quit",
        "Sair (encerrar app e daemon)",
        true,
        None::<&str>,
    )?;

    let menu = Menu::with_items(
        app,
        &[
            &preset_item,
            &health_item,
            &sep1,
            &open_item,
            &restart_item,
            &pause_item,
            &sep2,
            &quit_item,
        ],
    )?;

    let state = app.state::<AppState>();
    if let Ok(mut tray_guard) = state.tray.lock() {
        *tray_guard = Some(TrayHandles {
            preset_item: preset_item.clone(),
            health_item: health_item.clone(),
            pause_item: pause_item.clone(),
        });
    }

    let icon = app
        .default_window_icon()
        .cloned()
        .expect("default window icon must be configured in tauri.conf.json");

    TrayIconBuilder::with_id("pctx-tray")
        .icon(icon)
        .tooltip("pctx v4 Control Center")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open_panel" => show_main_window(app),
            "restart_daemon" => {
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    {
                        let st = handle.state::<AppState>();
                        kill_managed_daemon(&st);
                    }
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    let ok = ensure_daemon_running(&handle).await;
                    let _ = handle.emit("pctx://daemon-restarted", json!({ "ok": ok }));
                });
            }
            "pause_toggle" => {
                let state = app.state::<AppState>();
                let next_paused = !state.paused.lock().map(|g| *g).unwrap_or(false);
                apply_pause_label(&state, next_paused);

                let _ = app.emit("pctx://kill-switch", json!({ "paused": next_paused }));
                let client = state.http.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = daemon_json(
                        &client,
                        Method::POST,
                        "/api/control/kill-switch",
                        Some(json!({ "paused": next_paused })),
                    )
                    .await;
                });
            }
            "quit" => {
                let state = app.state::<AppState>();
                kill_managed_daemon(&state);
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;

    Ok(())
}

fn main() {
    let http = Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .expect("failed to initialize HTTP client");

    let state = AppState {
        http,
        tray: Mutex::new(None),
        paused: Mutex::new(false),
        daemon_child: Mutex::new(None),
    };

    tauri::Builder::default()
        .manage(state)
        .setup(|app| {
            setup_tray(app.handle())?;
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let ok = ensure_daemon_running(&handle).await;
                let _ = handle.emit("pctx://daemon-ready", json!({ "ok": ok }));
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_daemon_config,
            start_daemon,
            restart_daemon,
            daemon_health,
            get_workspaces,
            select_workspace,
            get_telemetry,
            get_policy,
            save_policy,
            set_preset,
            compile_handoff,
            toggle_kill_switch,
            get_swarm_sessions,
            get_swarm_blackboard,
            get_browser_recipes,
            rerun_browser_recipe,
            delete_browser_recipe,
            get_local_models,
            probe_hardware,
            pull_local_model,
            unload_local_model,
            update_tray_status,
        ])
        .run(tauri::generate_context!())
        .expect("error while running pctx v4 Control Center");
}
