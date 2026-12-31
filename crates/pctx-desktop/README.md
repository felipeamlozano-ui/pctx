# `pctx-desktop` — pctx v4 Control Center (Tauri v2)

Standalone **Tauri v2** desktop companion app for **pctx v4**.
This crate is intentionally kept **outside** the root `Cargo.toml` workspace so headless CI builds without GUI/WebKit system libraries remain fast and green.

## Features

- **System Tray** resident menu:
  - Active preset indicator (`Observe` / `Balanced` / `Economy` / `Fortress`)
  - Live `N*` health status
  - One-click **Pause / Kill-Switch** toggle
  - **Open Panel** & **Quit**
- **Authenticated Local Daemon IPC**:
  - Talks to `http://127.0.0.1:4200` and WebSocket `ws://127.0.0.1:4200/ws/telemetry`
  - Automatically attaches `X-Pctx-Token` read from `~/.pctx/daemon.token`
  - Falls back gracefully to an interactive **Demo Mode** when the daemon is offline
- **5 Control Center Views** (`ui/`):
  1. **Dashboard & Saúde N\*** — 4-preset selector, cache hit %, token savings, Holt-Winters `N*` canvas chart with forecast band, and `Compile Handoff` action.
  2. **Workspaces & ACL** — `allowed_roots`, `readonly_paths`, `denied_paths`, policy guard/isolation toggles (`.env`, skill isolation, `cmd-guard`, `browser-guard`, etc.), budget controls, live preview, and atomic save to `.pctx/policy.toml`.
  3. **Sessões Swarm** — interactive `orchestrator.md` DAG viewer, slice token inspector, and filterable `redb` blackboard table.
  4. **Receitas de Browser** — `browser_recipes` registry with success rate, tokens saved, re-run, and delete actions.
  5. **Modelos Locais** — `pctx probe` hardware profile (`Modest` / `MidRange` / `DedicatedGpu`), recommended micro-models with SHA-256 verification badges, `Loaded` / `Idle` / `Unloaded` state badges, and `Unload RAM` controls.

## Project Layout

```text
crates/pctx-desktop/
├── README.md
├── src-tauri/
│   ├── Cargo.toml
│   ├── build.rs
│   ├── tauri.conf.json
│   ├── capabilities/default.json
│   ├── icons/icon.png
│   └── src/main.rs
└── ui/
    ├── index.html
    ├── styles.css
    └── app.js
```

## Prerequisites

Install the Tauri CLI once:

```bash
cargo install tauri-cli --version "^2" --locked
```

### System Dependencies

#### Linux (Debian / Ubuntu)

```bash
sudo apt-get update && sudo apt-get install -y \
  libwebkit2gtk-4.1-dev \
  build-essential \
  curl \
  wget \
  file \
  libxdo-dev \
  libssl-dev \
  libayatana-appindicator3-dev \
  librsvg2-dev
```

#### Windows

- Microsoft Edge WebView2 Runtime (preinstalled on Windows 11)
- Visual Studio C++ Build Tools (Desktop development with C++)

#### macOS

- Xcode Command Line Tools (`xcode-select --install`)

## Development & Build

Run from `crates/pctx-desktop`:

```bash
cd crates/pctx-desktop

# Development mode (hot UI reload, connects to localhost:4200 or Demo Mode)
cargo tauri dev

# Production binary & native installers (.deb / .AppImage / .msi / .dmg)
cargo tauri build
```

## Previewing the UI Without Tauri

Because `ui/` uses zero build step (vanilla ES6 + CSS + Canvas), you can open `ui/index.html` directly or serve it locally:

```bash
python3 -m http.server 4173 --directory crates/pctx-desktop/ui
```

When opened outside Tauri or while `pctx daemon` is stopped, the dashboard automatically enters **Offline · Demo Mode**.

## Expected Daemon Endpoints

| Method | Path | Purpose |
| --- | --- | --- |
| `GET` | `/api/health` | Daemon readiness probe |
| `GET` | `/api/telemetry` | KPI metrics, token savings, `N*` series |
| `WS` | `/ws/telemetry` | Real-time telemetry updates |
| `GET` / `POST` | `/api/policy` | Load / atomic save `.pctx/policy.toml` |
| `POST` | `/api/policy/preset` | Switch active preset |
| `POST` | `/api/handoff/compile` | Trigger handoff compilation |
| `POST` | `/api/control/kill-switch` | Toggle Pause / Kill-Switch |
| `GET` | `/api/swarm/sessions` | Active DAG, slice budgets, `redb` blackboard |
| `GET` | `/api/browser/recipes` | Stored `browser_recipes` list |
| `POST` | `/api/browser/recipes/:name/run` | Re-run a browser recipe |
| `DELETE` | `/api/browser/recipes/:name` | Delete a browser recipe |
| `GET` | `/api/sidecar/probe` | `pctx probe` hardware profile |
| `GET` | `/api/sidecar/models` | Local micro-model inventory & SHA-256 status |
| `POST` | `/api/sidecar/unload` | Unload one or all idle models from RAM |

All REST requests send `X-Pctx-Token` loaded from `~/.pctx/daemon.token`.
