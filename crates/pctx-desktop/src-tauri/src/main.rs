#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::env;
use std::fs;
use std::path::PathBuf;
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
const TOKEN_HEADER: &str = "X-Pctx-Token";

struct AppState {
    http: Client,
    tray: Mutex<Option<TrayHandles>>,
    paused: Mutex<bool>,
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

fn daemon_token_path() -> PathBuf {
    #[cfg(windows)]
    let home = env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(not(windows))]
    let home = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".pctx").join("daemon.token")
}

fn read_daemon_token() -> Option<String> {
    let path = daemon_token_path();
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn build_request(client: &Client, method: Method, path: &str) -> RequestBuilder {
    let url = format!("{}{}", DAEMON_BASE_URL, path);
    let mut req = client.request(method, url);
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
        .map_err(|err| format!("daemon unavailable ({}): {}", path, err))?;

    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|err| format!("failed to read daemon response: {}", err))?;

    if !status.is_success() {
        return Err(format!("daemon returned HTTP {}: {}", status, text));
    }

    if text.trim().is_empty() {
        return Ok(json!({ "ok": true }));
    }

    serde_json::from_str::<Value>(&text)
        .map_err(|err| format!("invalid JSON from daemon ({}): {}", path, err))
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
                "Resume Guards (Kill-Switch ON)"
            } else {
                "Pause / Kill-Switch"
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
async fn daemon_health(state: State<'_, AppState>) -> Result<Value, String> {
    daemon_json(&state.http, Method::GET, "/api/health", None).await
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

    if let Ok(tray_guard) = state.tray.lock() {
        if let Some(handles) = tray_guard.as_ref() {
            let formatted = format_preset_label(&preset);
            let _ = handles.preset_item.set_text(formatted);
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
async fn unload_local_model(
    state: State<'_, AppState>,
    model_id: Option<String>,
) -> Result<Value, String> {
    let payload = match model_id {
        Some(id) => json!({ "model_id": id }),
        None => json!({ "all_idle": true }),
    };
    daemon_json(&state.http, Method::POST, "/api/sidecar/unload", Some(payload)).await
}

#[tauri::command]
async fn studio_doctor(state: State<'_, AppState>) -> Result<Value, String> {
    daemon_json(&state.http, Method::GET, "/api/studio/doctor", None).await
}

#[tauri::command]
async fn studio_open_project(
    state: State<'_, AppState>,
    project_dir: String,
) -> Result<Value, String> {
    daemon_json(
        &state.http,
        Method::POST,
        "/api/studio/project/open",
        Some(json!({ "project_dir": project_dir })),
    )
    .await
}

#[tauri::command]
async fn studio_save_config(
    state: State<'_, AppState>,
    project_dir: Option<String>,
    config: Value,
) -> Result<Value, String> {
    daemon_json(
        &state.http,
        Method::PUT,
        "/api/studio/project/config",
        Some(json!({ "project_dir": project_dir, "config": config })),
    )
    .await
}

#[tauri::command]
async fn studio_save_shotlist(
    state: State<'_, AppState>,
    project_dir: Option<String>,
    shotlist: Value,
) -> Result<Value, String> {
    daemon_json(
        &state.http,
        Method::PUT,
        "/api/studio/project/shotlist",
        Some(json!({ "project_dir": project_dir, "shotlist": shotlist })),
    )
    .await
}

#[tauri::command]
async fn studio_enqueue_job(state: State<'_, AppState>, job: Value) -> Result<Value, String> {
    daemon_json(&state.http, Method::POST, "/api/studio/jobs", Some(job)).await
}

#[tauri::command]
async fn studio_list_jobs(state: State<'_, AppState>) -> Result<Value, String> {
    daemon_json(&state.http, Method::GET, "/api/studio/jobs", None).await
}

#[tauri::command]
async fn studio_run_visual_audit(
    state: State<'_, AppState>,
    url: String,
    out_dir: String,
    cdp_url: Option<String>,
) -> Result<Value, String> {
    daemon_json(
        &state.http,
        Method::POST,
        "/api/studio/audit-visual",
        Some(json!({ "url": url, "out_dir": out_dir, "cdp_url": cdp_url })),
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
                "N* Saúde: {:.0}% ({})",
                health_pct.clamp(0.0, 100.0),
                health_label
            );
            let _ = handles.health_item.set_text(health_text);
        }
    }
    if let Some(p) = paused {
        apply_pause_label(&state, p);
    }
}

fn format_preset_label(preset: &str) -> String {
    let display = match preset.to_ascii_lowercase().as_str() {
        "observe" => "Observe",
        "balanced" => "Balanced",
        "economy" => "Economy",
        "fortress" => "Fortress",
        other => other,
    };
    format!("Preset: {}", display)
}

fn encode_segment(input: &str) -> String {
    input
        .bytes()
        .flat_map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                vec![b as char]
            }
            _ => format!("%{:02X}", b).chars().collect(),
        })
        .collect()
}

fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let preset_item = MenuItem::with_id(app, "preset_status", "Preset: Economy", false, None::<&str>)?;
    let health_item = MenuItem::with_id(
        app,
        "health_status",
        "N* Saúde: 78% (Healthy)",
        false,
        None::<&str>,
    )?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let pause_item =
        MenuItem::with_id(app, "pause_toggle", "Pause / Kill-Switch", true, None::<&str>)?;
    let open_item = MenuItem::with_id(app, "open_panel", "Open Panel", true, None::<&str>)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &preset_item,
            &health_item,
            &sep1,
            &pause_item,
            &open_item,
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
        .timeout(Duration::from_secs(4))
        .build()
        .expect("failed to initialize HTTP client");

    let state = AppState {
        http,
        tray: Mutex::new(None),
        paused: Mutex::new(false),
    };

    tauri::Builder::default()
        .manage(state)
        .setup(|app| {
            setup_tray(app.handle())?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                // Keep the System Tray alive when the user closes the panel.
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_daemon_config,
            daemon_health,
            get_telemetry,
            get_policy,
            save_policy,
            set_preset,
            compile_handoff,
            toggle_kill_switch,
            get_swarm_sessions,
            get_browser_recipes,
            rerun_browser_recipe,
            delete_browser_recipe,
            get_local_models,
            probe_hardware,
            unload_local_model,
            studio_doctor,
            studio_open_project,
            studio_save_config,
            studio_save_shotlist,
            studio_enqueue_job,
            studio_list_jobs,
            studio_run_visual_audit,
            update_tray_status,
        ])
        .run(tauri::generate_context!())
        .expect("error while running pctx v4 Control Center");
}
