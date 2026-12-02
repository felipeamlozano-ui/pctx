use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{Html, IntoResponse},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;

use crate::context::{compile_workspace_handoff, load_profile, load_session_history, prepare};
use crate::core::math::{ContextScorer, OptimalHorizonSolver, ScorerConfig};
use crate::types::{Ctx, Result, RunMetric};

#[derive(Clone)]
struct AppState {
    workspace: PathBuf,
    rules_dir: PathBuf,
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

pub async fn serve_panel(workspace: PathBuf, rules_dir: PathBuf, port: u16) -> Result<()> {
    let state = Arc::new(AppState { workspace, rules_dir });
    let app = Router::new()
        .route("/", get(index_html))
        .route("/api/metrics", get(get_metrics))
        .route("/api/dashboard", get(get_dashboard))
        .route("/api/session", get(get_session))
        .route("/api/handoff", post(post_handoff))
        .route("/api/run", post(post_run))
        .route("/api/rules", get(get_rules).post(post_rules))
        .with_state(state);

    let addr = format!("127.0.0.1:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("pctx panel listening on http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn index_html() -> Html<&'static str> {
    Html(PANEL_HTML)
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
}

async fn get_metrics(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<Vec<RunMetric>> {
    let ws = q.workspace.as_deref().unwrap_or(&st.workspace);
    Json(read_runs(ws))
}

async fn get_dashboard(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<serde_json::Value> {
    let ws = q.workspace.as_deref().unwrap_or(&st.workspace);
    let runs = read_runs(ws);
    let profile = load_profile(&st.rules_dir);
    let session_health = compute_session_health(ws);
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
    let history = load_session_history(workspace);
    if history.is_empty() {
        return serde_json::json!(null);
    }
    let cfg = ScorerConfig::default();
    let scorer = ContextScorer::new(cfg.clone());
    let solver = OptimalHorizonSolver::new(cfg);
    let breakdowns = scorer.evaluate_series(&history);
    let out = solver.solve(&history, &breakdowns);
    serde_json::json!({
        "breakdown": breakdowns.last(),
        "solver": out,
    })
}

async fn get_session(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WsQuery>,
) -> Json<serde_json::Value> {
    let ws = q.workspace.as_deref().unwrap_or(&st.workspace);
    Json(compute_session_health(ws))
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
    match compile_workspace_handoff(&st.workspace, &body.next_step, body.max_tokens) {
        Ok(art) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "handoff": art }))),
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
    let ctx = Ctx {
        workspace: st.workspace.clone(),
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
    let profiles = fs::read_to_string(st.rules_dir.join("profiles.toml")).unwrap_or_default();
    let filler = fs::read_to_string(st.rules_dir.join("filler.toml")).unwrap_or_default();
    let entities = fs::read_to_string(st.rules_dir.join("entities.toml")).unwrap_or_default();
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
    if let Err(e) = fs::write(st.rules_dir.join("profiles.toml"), &body.profiles) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        );
    }
    if let Err(e) = fs::write(st.rules_dir.join("filler.toml"), &body.filler) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        );
    }
    if !body.entities.trim().is_empty() {
        if let Err(e) = fs::write(st.rules_dir.join("entities.toml"), &body.entities) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
            );
        }
    }
    (StatusCode::OK, Json(serde_json::json!({ "ok": true })))
}

const PANEL_HTML: &str = r##"<!doctype html>
<html lang="pt-BR">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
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
.topbar{background:var(--card);border-bottom:1px solid var(--border);padding:12px 24px;display:flex;align-items:center;justify-content:space-between;position:sticky;top:0;z-index:20}
.brand{display:flex;align-items:center;gap:12px}
.brand h1{margin:0;font-size:17px;font-weight:700;letter-spacing:-.01em}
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
@media(max-width:1024px){.kpi-grid{grid-template-columns:repeat(2,1fr)}.charts-grid{grid-template-columns:1fr}}
@media(max-width:640px){.kpi-grid{grid-template-columns:1fr}}
</style>
</head>
<body>
<header class="topbar">
  <div class="brand">
    <h1>Dashboard</h1>
    <span class="pill-ws"><span id="liveDot" class="dot-live"></span><span id="wsLabel">Carregando...</span></span>
  </div>
  <div class="actions">
    <button class="btn btn-teal" id="liveBtn" onclick="toggleLive()">Live: 3s</button>
    <button class="btn btn-primary" onclick="openModal('runModal')">+ Executar no Núcleo</button>
    <button class="btn" onclick="openRules()">Regras TOML</button>
    <button class="btn" onclick="refresh()">Atualizar</button>
  </div>
</header>

<main class="wrap">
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
</main>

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

async function refresh() {
  const res = await fetch('/api/dashboard');
  DATA = await res.json();
  renderAll();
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
    headers: { 'Content-Type': 'application/json' },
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
    refresh();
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
    headers: { 'Content-Type': 'application/json' },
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
    await refresh();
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
  timer = setInterval(() => { if (liveOn) refresh(); }, 3000);
}

window.addEventListener('resize', renderLineChart);
refresh();
startTimer();
</script>
</body>
</html>
"##;
