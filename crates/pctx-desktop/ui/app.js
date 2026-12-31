(() => {
  "use strict";

  const TAURI = window.__TAURI__ || null;
  const invoke = TAURI?.core?.invoke || null;
  const listen = TAURI?.event?.listen || null;
  const appWindow = TAURI?.window?.getCurrentWindow ? TAURI.window.getCurrentWindow() : null;

  const WS_URL = "ws://127.0.0.1:4200/ws/telemetry";
  const RING_LEN = 2 * Math.PI * 64; // r = 64
  const PRESET_DESC = {
    observe: "Somente telemetria, zero bloqueios.",
    balanced: "Log fold automático + proteção de segredos.",
    economy: "AST outline, guards e isolamento ativos.",
    fortress: "Máxima restrição + de-entity reversível.",
  };

  const TOGGLE_DEFS = [
    { group: "isolation", key: "block_secrets", label: "Bloquear .env e segredos", desc: "Impede leitura de .env, *.pem, *.key e tokens." },
    { group: "isolation", key: "isolate_skills", label: "Isolamento de Skills", desc: "Carrega skills sob demanda com namespace isolado." },
    { group: "guards", key: "cmd_guard", label: "cmd-guard", desc: "Filtra e compacta saídas ruidosas de shell." },
    { group: "guards", key: "browser_guard", label: "browser-guard", desc: "Pruner semântico + receitas antes de snapshots." },
    { group: "guards", key: "read_guard", label: "read-guard", desc: "Bloqueia leituras integrais acima do budget." },
    { group: "guards", key: "ast_outline_first", label: "AST Outline First", desc: "Envia skeleton estrutural antes de expandir linhas." },
    { group: "guards", key: "log_fold_auto", label: "Auto Log Fold", desc: "Colapsa repetições e stack traces longos." },
    { group: "isolation", key: "deentity_reversible", label: "De-entity Reversível", desc: "Anonimiza identificadores sensíveis no prompt." },
    { group: "isolation", key: "enforce_light_subagents", label: "Forçar Subagentes Leves", desc: "Roteia slices simples para modelos compactos." },
  ];

  const state = {
    online: false,
    paused: false,
    policyDirty: false,
    view: "health",
    ws: null,
    wsRetryMs: 2000,
    wsTimer: null,
    telemetry: null,
    policy: null,
    swarmSessions: [],
    blackboard: [],
    recipes: [],
    probe: null,
    models: [],
    runtime: null,
    history: [],
  };

  const $ = (id) => document.getElementById(id);

  /* ---------- Utilities ---------- */

  function toast(message, kind = "info") {
    const box = $("toast-container");
    if (!box) return;
    while (box.children.length >= 2) box.firstElementChild?.remove();
    const el = document.createElement("div");
    el.className = `toast ${kind}`;
    const span = document.createElement("span");
    span.textContent = message;
    const x = document.createElement("button");
    x.type = "button";
    x.setAttribute("aria-label", "Fechar");
    x.textContent = "×";
    x.addEventListener("click", () => el.remove());
    el.append(span, x);
    box.appendChild(el);
    setTimeout(() => el.isConnected && el.remove(), 3000);
  }

  const esc = (s) =>
    String(s ?? "").replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");
  const cap = (s) => (s ? s.charAt(0).toUpperCase() + s.slice(1) : "");
  const clamp01 = (n) => Math.max(0, Math.min(1, Number(n) || 0));

  function fmtBytes(b) {
    if (!b || b <= 0) return "0 B";
    if (b >= 1048576) return `${(b / 1048576).toFixed(1)} MB`;
    if (b >= 1024) return `${(b / 1024).toFixed(1)} KB`;
    return `${b} B`;
  }

  async function ipc(cmd, args = {}) {
    if (!invoke) return { __error: "Tauri IPC indisponível" };
    try {
      return await invoke(cmd, args);
    } catch (err) {
      return { __error: String(err) };
    }
  }
  const ok = (r) => r && !r.__error;

  /* ---------- Theme ---------- */

  function applyTheme(name) {
    if (!["light", "dark", "night"].includes(name)) name = "dark";
    document.documentElement.dataset.theme = name;
    try { localStorage.setItem("pctx-theme", name); } catch { /* noop */ }
    document.querySelectorAll("[data-theme-set]").forEach((b) => b.classList.toggle("active", b.dataset.themeSet === name));
    placeSlider($("theme-seg"), $("theme-slider"));
  }

  /* ---------- Sliding indicators ---------- */

  function placeSlider(container, slider) {
    if (!container || !slider) return;
    const active = container.querySelector(".active");
    if (!active || !active.offsetWidth) { slider.style.width = "0"; return; }
    slider.style.width = `${active.offsetWidth}px`;
    slider.style.transform = `translateX(${active.offsetLeft}px)`;
  }
  const placeAll = () => {
    placeSlider($("nav"), $("nav-slider"));
    placeSlider($("theme-seg"), $("theme-slider"));
    placeSlider($("preset-seg"), $("preset-slider"));
  };

  /* ---------- Navigation ---------- */

  function setView(name) {
    state.view = name;
    document.querySelectorAll(".nav-btn").forEach((b) => b.classList.toggle("active", b.dataset.view === name));
    document.querySelectorAll(".view").forEach((v) => v.classList.toggle("active", v.id === `view-${name}`));
    placeAll();
    if (name === "health") renderHistory();
  }

  /* ---------- Connection ---------- */

  function setOnline(on) {
    state.online = on;
    $("conn-dot").className = `dot ${on ? "on" : ""}`;
    $("conn-label").textContent = on ? "Online" : "Reconectando";
    $("offline-banner").classList.toggle("hidden", on);
  }

  function connectWebSocket() {
    if (state.wsTimer) { clearTimeout(state.wsTimer); state.wsTimer = null; }
    if (state.ws) { try { state.ws.close(); } catch { /* noop */ } state.ws = null; }
    let socket;
    try { socket = new WebSocket(WS_URL); } catch { setOnline(false); scheduleReconnect(); return; }
    state.ws = socket;

    socket.addEventListener("open", () => { state.wsRetryMs = 2000; setOnline(true); hydrateAll(); });
    socket.addEventListener("message", (ev) => {
      try {
        const msg = JSON.parse(ev.data);
        if (msg && typeof msg === "object") {
          state.telemetry = msg;
          if (typeof msg.paused === "boolean") state.paused = msg.paused;
          if (msg.policy && !state.policyDirty) { state.policy = msg.policy; renderPolicy(); }
          pushHistory();
          renderHealth();
          syncTray();
        }
      } catch { /* ignore malformed frame */ }
    });
    socket.addEventListener("error", () => setOnline(false));
    socket.addEventListener("close", () => {
      if (state.ws === socket) state.ws = null;
      setOnline(false);
      scheduleReconnect();
    });
  }

  function scheduleReconnect() {
    if (state.wsTimer) clearTimeout(state.wsTimer);
    state.wsTimer = setTimeout(connectWebSocket, state.wsRetryMs);
    state.wsRetryMs = Math.min(state.wsRetryMs * 1.8, 20000);
  }

  /* ---------- Telemetry helpers ---------- */

  function metrics() {
    const t = state.telemetry;
    if (!t) return null;
    const sh = t.session_health || {};
    const bd = sh.breakdown || {};
    const solver = sh.solver || {};
    const rec = solver.recommendation || {};
    const repo = Number(t.total_repo_bytes || 0);
    const sent = Number(t.total_sent_bytes || 0);
    return {
      healthPct: typeof bd.health_score === "number" ? bd.health_score * 100 : null,
      pTok: Number(bd.p_tok || 0),
      risk: Number(bd.risk_h || 0),
      drift: Number(bd.d_drift || 0),
      nStar: solver.n_star ?? null,
      turn: solver.current_turn ?? null,
      remaining: rec.remaining_optimal_turns ?? null,
      action: rec.action || "continue",
      savedPct: typeof t.tokens_saved_pct === "number" ? t.tokens_saved_pct : 0,
      repo, sent, saved: Math.max(0, repo - sent),
      runs: Number(t.runs_count || 0),
    };
  }

  function pushHistory() {
    const m = metrics();
    if (!m || m.healthPct === null) return;
    state.history.push(m.healthPct);
    if (state.history.length > 40) state.history.shift();
  }

  async function syncTray() {
    const m = metrics();
    if (!invoke || !m || !state.policy) return;
    const pct = m.healthPct ?? 100;
    const label = pct >= 70 ? "Healthy" : pct >= 55 ? "Watch" : "Handoff";
    try {
      await invoke("update_tray_status", { preset: state.policy.preset || "economy", healthPct: pct, healthLabel: label, paused: state.paused });
    } catch { /* noop */ }
  }

  /* ---------- Hydration ---------- */

  async function hydrateAll() {
    const [telRes, polRes, swRes, bbRes, recRes, prRes, modRes] = await Promise.all([
      ipc("get_telemetry"), ipc("get_policy"), ipc("get_swarm_sessions"), ipc("get_swarm_blackboard"),
      ipc("get_browser_recipes"), ipc("probe_hardware"), ipc("get_local_models"),
    ]);
    if (ok(telRes)) {
      setOnline(true);
      state.telemetry = telRes;
      if (typeof telRes.paused === "boolean") state.paused = telRes.paused;
      if (!state.history.length) pushHistory();
    }
    if (ok(polRes)) { state.policy = polRes.policy || polRes; state.policyDirty = false; }
    if (ok(swRes)) state.swarmSessions = Array.isArray(swRes.sessions) ? swRes.sessions : (Array.isArray(swRes) ? swRes : []);
    if (ok(bbRes)) state.blackboard = Array.isArray(bbRes.entries) ? bbRes.entries : (Array.isArray(bbRes) ? bbRes : []);
    if (ok(recRes)) state.recipes = Array.isArray(recRes.recipes) ? recRes.recipes : (Array.isArray(recRes) ? recRes : []);
    if (ok(prRes)) state.probe = prRes.probe || prRes;
    if (ok(modRes)) { state.models = Array.isArray(modRes.models) ? modRes.models : []; state.runtime = modRes.runtime || null; }
    renderAll();
    syncTray();
  }

  function renderAll() {
    renderHealth(); renderPolicy(); renderModels(); renderSwarm();
  }

  /* ---------- Saúde ---------- */

  function setText(id, v) { const el = $(id); if (el) el.textContent = v; }
  function setBar(id, ratio) { const el = $(id); if (el) el.style.width = `${(clamp01(ratio) * 100).toFixed(1)}%`; }

  function renderHealth() {
    const m = metrics();
    const sw = $("sw-guards");
    if (sw) sw.checked = !state.paused;
    setText("dock-sub", state.paused
      ? "Kill-Switch ativo — guards pausados."
      : "Fechar a janela mantém o pctx ativo na bandeja do sistema.");

    const preset = state.policy?.preset || state.telemetry?.preset || null;
    document.querySelectorAll("#preset-seg button").forEach((b) => b.classList.toggle("active", b.dataset.preset === preset));
    setText("preset-desc", preset ? (PRESET_DESC[preset] || "") : "—");
    placeSlider($("preset-seg"), $("preset-slider"));

    if (!m) {
      setText("ring-value", "—"); setText("ring-sub", "N* —");
      ["ring-arc", "ring-glow"].forEach((id) => $(id)?.style.setProperty("stroke-dashoffset", RING_LEN));
      ["mp-turn", "mp-eco", "mp-runs"].forEach((id) => { $(id).lastElementChild.textContent = "—"; });
      setText("reco-badge", "—");
      ["m-ptok", "m-risk", "m-drift", "m-eco"].forEach((id) => setText(id, "—"));
      ["b-ptok", "b-risk", "b-drift", "b-eco"].forEach((id) => setBar(id, 0));
      setText("m-eco-sub", "Aguardando daemon");
      renderHistory();
      return;
    }

    const pct = m.healthPct ?? 0;
    setText("ring-value", m.healthPct === null ? "—" : `${Math.round(pct)}%`);
    setText("ring-sub", `N* ${m.nStar ?? "—"}`);
    const off = RING_LEN * (1 - clamp01(pct / 100));
    $("ring-arc").style.strokeDashoffset = off;
    $("ring-glow").style.strokeDashoffset = off;

    $("mp-turn").lastElementChild.textContent = m.turn !== null ? `${m.turn} · ${m.remaining ?? "—"} rest.` : "—";
    $("mp-eco").lastElementChild.textContent = `${m.savedPct.toFixed(1)}%`;
    $("mp-runs").lastElementChild.textContent = String(m.runs);
    const reco = $("reco-badge");
    reco.textContent = m.action.replaceAll("_", " ");
    reco.className = `reco ${/handoff|stop|compile/i.test(m.action) ? "bad" : /warn|watch/i.test(m.action) ? "warn" : ""}`;

    setText("m-ptok", `${(m.pTok * 100).toFixed(2)}%`);
    setText("m-risk", `${(m.risk * 100).toFixed(1)}%`);
    setText("m-drift", m.drift.toFixed(3));
    setText("m-eco", `${m.savedPct.toFixed(1)}%`);
    setBar("b-ptok", m.pTok); setBar("b-risk", m.risk); setBar("b-drift", m.drift); setBar("b-eco", m.savedPct / 100);
    setText("m-eco-sub", `${fmtBytes(m.saved)} poupados · ${fmtBytes(m.sent)} enviados`);
    renderHistory();
  }

  /* smooth spline history chart */
  function renderHistory() {
    const host = $("history-chart");
    if (!host || !host.clientWidth) return;
    const vals = state.history;
    if (vals.length < 2) {
      host.innerHTML = `<div class="empty">Coletando amostras em tempo real...</div>`;
      return;
    }
    const W = host.clientWidth, H = host.clientHeight || 170;
    const padL = 34, padR = 10, padT = 12, padB = 10;
    let lo = Math.min(...vals), hi = Math.max(...vals);
    if (hi - lo < 6) { const mid = (hi + lo) / 2; lo = mid - 3; hi = mid + 3; }
    lo = Math.max(0, lo - 2); hi = Math.min(100, hi + 2);
    const x = (i) => padL + (i / (vals.length - 1)) * (W - padL - padR);
    const y = (v) => padT + (1 - (v - lo) / (hi - lo)) * (H - padT - padB);
    const pts = vals.map((v, i) => [x(i), y(v)]);
    let d = `M${pts[0][0]},${pts[0][1]}`;
    for (let i = 0; i < pts.length - 1; i++) {
      const p0 = pts[i - 1] || pts[i], p1 = pts[i], p2 = pts[i + 1], p3 = pts[i + 2] || p2;
      const c1x = p1[0] + (p2[0] - p0[0]) / 6, c1y = p1[1] + (p2[1] - p0[1]) / 6;
      const c2x = p2[0] - (p3[0] - p1[0]) / 6, c2y = p2[1] - (p3[1] - p1[1]) / 6;
      d += ` C${c1x.toFixed(1)},${c1y.toFixed(1)} ${c2x.toFixed(1)},${c2y.toFixed(1)} ${p2[0].toFixed(1)},${p2[1].toFixed(1)}`;
    }
    const last = pts[pts.length - 1];
    const area = `${d} L${last[0]},${H - padB} L${pts[0][0]},${H - padB} Z`;
    const grid = [0, 1, 2, 3].map((i) => {
      const gy = padT + (i / 3) * (H - padT - padB);
      const val = hi - (i / 3) * (hi - lo);
      return `<line x1="${padL}" x2="${W - padR}" y1="${gy}" y2="${gy}" stroke="currentColor" stroke-opacity="0.07"/>
              <text x="${padL - 8}" y="${gy + 3.5}" text-anchor="end" font-size="10" fill="currentColor" fill-opacity="0.45" font-family="Cascadia Code, Consolas, monospace">${val.toFixed(0)}</text>`;
    }).join("");
    host.innerHTML = `<svg viewBox="0 0 ${W} ${H}" width="${W}" height="${H}">
      <defs>
        <linearGradient id="hArea" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#38bdf8" stop-opacity="0.38"/><stop offset="1" stop-color="#38bdf8" stop-opacity="0"/></linearGradient>
        <linearGradient id="hLine" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#34d399"/><stop offset="1" stop-color="#38bdf8"/></linearGradient>
      </defs>
      ${grid}
      <path d="${area}" fill="url(#hArea)"/>
      <path d="${d}" fill="none" stroke="url(#hLine)" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/>
      <circle class="pulse-ring" cx="${last[0]}" cy="${last[1]}" r="4" fill="#38bdf8"/>
      <circle cx="${last[0]}" cy="${last[1]}" r="4.2" fill="#fff" stroke="#38bdf8" stroke-width="2.2"/>
    </svg>`;
  }

  async function selectPreset(preset) {
    if (!state.online) { toast("Daemon offline — inicie o daemon para alterar presets.", "err"); return; }
    const res = await ipc("set_preset", { preset });
    if (!ok(res)) { toast(`Erro ao aplicar preset: ${res.__error}`, "err"); return; }
    state.policy = res.policy || state.policy;
    if (state.policy) state.policy.preset = preset;
    state.policyDirty = false;
    renderHealth(); renderPolicy(); syncTray();
    toast(`Preset ${cap(preset)} aplicado.`, "ok");
  }

  /* ---------- Política ---------- */

  function policyToToml(p) {
    if (!p) return "# Conecte-se ao daemon para carregar a política";
    const arr = (l) => `[${(l || []).map((x) => `"${x}"`).join(", ")}]`;
    return [
      `schema_version = ${p.schema_version ?? 1}`,
      `preset = "${p.preset}"`,
      `locale = "${p.locale || "en-US"}"`,
      "", "[budgets]",
      `context_slice_max_tokens = ${p.budgets?.context_slice_max_tokens ?? 3500}`,
      `handoff_max_tokens = ${p.budgets?.handoff_max_tokens ?? 1500}`,
      `browser_snapshot_max_tokens = ${p.budgets?.browser_snapshot_max_tokens ?? 800}`,
      `max_expanded_lines = ${p.budgets?.max_expanded_lines ?? 60}`,
      "", "[guards]",
      ...Object.entries(p.guards || {}).map(([k, v]) => `${k} = ${Boolean(v)}`),
      "", "[isolation]",
      ...Object.entries(p.isolation || {}).map(([k, v]) => `${k} = ${Boolean(v)}`),
      "", "[acl]",
      `allowed_roots = ${arr(p.acl?.allowed_roots)}`,
      `readonly_paths = ${arr(p.acl?.readonly_paths)}`,
      `denied_paths = ${arr(p.acl?.denied_paths)}`,
    ].join("\n");
  }

  function renderPolicy() {
    const p = state.policy;
    $("policy-toml-preview").textContent = policyToToml(p);
    const pill = $("policy-dirty-pill");
    pill.textContent = state.policyDirty ? "Não salvo" : "Sincronizado";
    pill.style.color = state.policyDirty ? "var(--amber)" : "";
    if (!p) return;

    ["allowed_roots", "readonly_paths", "denied_paths"].forEach((key) => {
      const list = p.acl?.[key] || [];
      $(`acl-${key}`).innerHTML = list
        .map((item, idx) => `<span class="chip">${esc(item)}<button type="button" data-acl-del="${key}" data-idx="${idx}" aria-label="Remover">×</button></span>`)
        .join("");
    });

    $("policy-toggles").innerHTML = TOGGLE_DEFS.map((t) => {
      const checked = Boolean(p[t.group]?.[t.key]);
      return `<div class="toggle-row">
        <div class="toggle-info"><strong>${esc(t.label)}</strong><span>${esc(t.desc)}</span></div>
        <label class="ios-switch"><input type="checkbox" data-group="${t.group}" data-key="${t.key}" ${checked ? "checked" : ""}/><span class="track"><span class="knob"></span></span></label>
      </div>`;
    }).join("");

    $("budget-slice").value = p.budgets?.context_slice_max_tokens ?? 3500;
    $("budget-handoff").value = p.budgets?.handoff_max_tokens ?? 1500;
    $("budget-browser").value = p.budgets?.browser_snapshot_max_tokens ?? 800;
    $("budget-lines").value = p.budgets?.max_expanded_lines ?? 60;
  }

  /* ---------- Modelos ---------- */

  function renderModels() {
    const p = state.probe;
    const hw = p?.hardware;
    setText("probe-summary", p?.summary || "Aguardando diagnóstico do daemon...");
    const host = $("probe-metrics");
    if (!hw) {
      host.innerHTML = `<div class="empty">Sem dados do hardware probe.</div>`;
    } else {
      const simd = [hw.avx2 && "AVX2", hw.avx512 && "AVX-512", hw.neon && "NEON"].filter(Boolean).join(", ") || "—";
      const total = Number(hw.total_ram_mb || 0) / 1024, free = Number(hw.free_ram_mb || 0) / 1024;
      const used = Math.max(0, total - free);
      host.innerHTML = `
        <div class="metric"><span class="k">Perfil</span><span class="v" style="color:var(--accent)">${esc(p.profile)}</span></div>
        <div class="metric"><span class="k">RAM em uso</span><span class="v">${used.toFixed(1)} / ${total.toFixed(1)} GB</span><span class="bar"><i style="width:${total ? (used / total) * 100 : 0}%"></i></span></div>
        <div class="metric"><span class="k">CPU · SIMD</span><span class="v">${hw.cpu_cores || "?"} cores · ${esc(simd)}</span></div>
        <div class="metric"><span class="k">GPU</span><span class="v">${esc(hw.gpu_name || "Não detectada")}</span></div>`;
    }
    const rt = state.runtime;
    setText("runtime-summary", rt
      ? `Runtime: ${rt.state} · ${rt.backend} · ${Number(rt.avg_latency_ms || 0).toFixed(3)} ms · TTL ${rt.idle_ttl_secs}s`
      : "Estado do runtime e verificação SHA-256.");

    const list = state.models || [];
    $("models-list").innerHTML = list.length ? list.map((m) => {
      const installed = m.state === "installed";
      const tag = installed ? `<span class="tag ok">Verificado</span>` : `<button class="btn btn-tint" data-model-pull="${esc(m.id)}" type="button">Baixar</button>`;
      return `<div class="row">
        <div class="l"><span class="t mono">${esc(m.id)}</span>
        <span class="s">${m.bytes ? fmtBytes(m.bytes) : "não instalado"}${m.sha256 ? ` · sha256 ${esc(String(m.sha256).slice(0, 10))}…` : ""}</span></div>
        <div class="r">${tag}</div></div>`;
    }).join("") : `<div class="empty">Nenhum modelo retornado pelo daemon.</div>`;
  }

  /* ---------- Swarm ---------- */

  function renderSwarm() {
    const sessions = state.swarmSessions || [];
    setText("swarm-count-pill", String(sessions.length));
    $("swarm-sessions-wrap").innerHTML = sessions.length ? sessions.map((s) => {
      const id = s.session_id || s.id || s.name || "sessão";
      const tasks = Array.isArray(s.tasks) ? s.tasks : [];
      const lines = tasks.map((t) => {
        const st = t.status || "pending";
        const cls = /done|complete/.test(st) ? "ok" : /ready|run/.test(st) ? "info" : "";
        return `<div class="task-line"><span class="tag ${cls}">${esc(st)}</span><span class="mono">${esc(t.id || "task")}</span><span>${esc(t.role || "")}</span></div>`;
      }).join("");
      return `<div class="row" style="flex-direction:column;align-items:stretch;gap:6px"><div class="t">${esc(id)}</div>${lines || `<span class="s">${esc(s.status || "ativa")}</span>`}</div>`;
    }).join("") : `<div class="empty">Nenhuma sessão Swarm ativa.</div>`;

    const rf = ($("recipe-filter").value || "").trim().toLowerCase();
    const recipes = (state.recipes || []).filter((r) => !rf || `${r.name} ${r.url_pattern}`.toLowerCase().includes(rf));
    $("recipes-list").innerHTML = recipes.length ? recipes.map((r) => `
      <div class="row"><div class="l"><span class="t">${esc(r.name)}</span><span class="s mono">${esc(r.url_pattern || "—")} · ${esc(r.success_count ?? 0)} ok / ${esc(r.fail_count ?? 0)} falhas</span></div>
      <div class="r"><button class="btn btn-glass" data-recipe-run="${esc(r.name)}" type="button">Executar</button><button class="btn btn-danger" data-recipe-del="${esc(r.name)}" type="button">×</button></div></div>`).join("")
      : `<div class="empty">Nenhuma receita salva.</div>`;

    const bf = ($("blackboard-filter").value || "").trim().toLowerCase();
    const rows = (state.blackboard || []).filter((e) => !bf || `${e.key} ${e.agent} ${e.namespace}`.toLowerCase().includes(bf));
    $("blackboard-list").innerHTML = rows.length ? rows.slice(-30).reverse().map((e) => `
      <div class="row"><div class="l"><span class="t mono">${esc(e.key)}</span><span class="s">${esc(typeof e.value === "string" ? e.value.slice(0, 120) : JSON.stringify(e.value ?? ""))}</span></div>
      <div class="r"><span class="tag">${esc(e.namespace || e.ns || "shared")}</span></div></div>`).join("")
      : `<div class="empty">Nenhuma entrada no blackboard.</div>`;
  }

  /* ---------- Events ---------- */

  function bindEvents() {
    document.querySelectorAll(".nav-btn").forEach((b) => b.addEventListener("click", () => setView(b.dataset.view)));
    document.querySelectorAll("[data-theme-set]").forEach((b) => b.addEventListener("click", () => applyTheme(b.dataset.themeSet)));
    document.querySelectorAll("#preset-seg button").forEach((b) => b.addEventListener("click", () => selectPreset(b.dataset.preset)));

    // Window controls (frameless)
    $("win-min").addEventListener("click", () => appWindow?.minimize());
    $("win-max").addEventListener("click", () => appWindow?.toggleMaximize());
    $("win-close").addEventListener("click", () => (appWindow ? appWindow.close() : window.close()));

    // Cursor-reactive specular highlight
    document.addEventListener("pointermove", (ev) => {
      const el = ev.target.closest?.(".glass, .glass-pill");
      if (!el) return;
      const r = el.getBoundingClientRect();
      el.style.setProperty("--mx", `${ev.clientX - r.left}px`);
      el.style.setProperty("--my", `${ev.clientY - r.top}px`);
    }, { passive: true });

    window.addEventListener("resize", () => { placeAll(); renderHistory(); });

    $("btn-start-daemon").addEventListener("click", async () => {
      toast("Iniciando daemon pctx...", "info");
      const res = await ipc("start_daemon");
      if (ok(res) && res === true) { connectWebSocket(); await hydrateAll(); }
      else toast("Não foi possível iniciar o daemon.", "err");
    });
    $("btn-refresh").addEventListener("click", hydrateAll);
    $("btn-reprobe").addEventListener("click", hydrateAll);

    $("btn-compile-handoff").addEventListener("click", async () => {
      const res = await ipc("compile_handoff");
      toast(ok(res) ? "Handoff compilado." : `Erro ao compilar handoff: ${res.__error}`, ok(res) ? "ok" : "err");
    });

    $("sw-guards").addEventListener("change", async (ev) => {
      const paused = !ev.target.checked;
      const res = await ipc("toggle_kill_switch", { paused });
      if (ok(res)) {
        state.paused = paused; renderHealth(); syncTray();
        toast(paused ? "Guards pausados (Kill-Switch)." : "Guards retomados.", paused ? "info" : "ok");
      } else {
        ev.target.checked = !paused;
        toast(`Erro no Kill-Switch: ${res.__error}`, "err");
      }
    });

    $("btn-save-policy").addEventListener("click", async () => {
      if (!state.policy) return;
      const res = await ipc("save_policy", { policy: state.policy });
      if (ok(res)) { state.policyDirty = false; renderPolicy(); toast("policy.toml salvo.", "ok"); }
      else toast(`Erro ao salvar: ${res.__error}`, "err");
    });

    $("view-policy").addEventListener("click", (ev) => {
      const addKey = ev.target.dataset?.aclAdd;
      if (addKey && state.policy) {
        const input = document.querySelector(`[data-acl-input="${addKey}"]`);
        const val = input?.value.trim();
        if (!val) return;
        state.policy.acl = state.policy.acl || {};
        state.policy.acl[addKey] = state.policy.acl[addKey] || [];
        if (!state.policy.acl[addKey].includes(val)) { state.policy.acl[addKey].push(val); state.policyDirty = true; renderPolicy(); }
        input.value = "";
        return;
      }
      const delKey = ev.target.dataset?.aclDel;
      if (delKey && state.policy) {
        state.policy.acl[delKey].splice(Number(ev.target.dataset.idx), 1);
        state.policyDirty = true; renderPolicy();
      }
    });

    $("policy-toggles").addEventListener("change", (ev) => {
      if (!state.policy || ev.target.type !== "checkbox") return;
      const { group, key } = ev.target.dataset;
      state.policy[group] = state.policy[group] || {};
      state.policy[group][key] = ev.target.checked;
      state.policyDirty = true;
      $("policy-toml-preview").textContent = policyToToml(state.policy);
      const pill = $("policy-dirty-pill"); pill.textContent = "Não salvo"; pill.style.color = "var(--amber)";
    });

    [["budget-slice", "context_slice_max_tokens"], ["budget-handoff", "handoff_max_tokens"],
     ["budget-browser", "browser_snapshot_max_tokens"], ["budget-lines", "max_expanded_lines"]].forEach(([id, field]) => {
      $(id).addEventListener("change", (ev) => {
        if (!state.policy) return;
        state.policy.budgets = state.policy.budgets || {};
        state.policy.budgets[field] = Number(ev.target.value) || 0;
        state.policyDirty = true; renderPolicy();
      });
    });

    $("blackboard-filter").addEventListener("input", renderSwarm);
    $("recipe-filter").addEventListener("input", renderSwarm);

    $("recipes-list").addEventListener("click", async (ev) => {
      const run = ev.target.dataset?.recipeRun;
      if (run) {
        const res = await ipc("rerun_browser_recipe", { name: run });
        toast(ok(res) ? `Receita '${run}' executada.` : `Erro: ${res.__error}`, ok(res) ? "ok" : "err");
        return;
      }
      const del = ev.target.dataset?.recipeDel;
      if (del) {
        const res = await ipc("delete_browser_recipe", { name: del });
        if (ok(res)) { toast(`Receita '${del}' removida.`, "ok"); hydrateAll(); } else toast(`Erro: ${res.__error}`, "err");
      }
    });

    $("btn-unload-all").addEventListener("click", async () => {
      const res = await ipc("unload_local_model", { modelId: null });
      if (ok(res)) { state.runtime = res.runtime || state.runtime; renderModels(); toast(res.unloaded ? "Modelos descarregados da RAM." : "Nenhum modelo residente.", "info"); }
      else toast(`Erro no unload: ${res.__error}`, "err");
    });

    $("models-list").addEventListener("click", async (ev) => {
      const id = ev.target.dataset?.modelPull;
      if (!id) return;
      ev.target.disabled = true; ev.target.textContent = "Baixando...";
      const res = await ipc("pull_local_model", { modelId: id });
      toast(ok(res) ? `Modelo '${id}' verificado (SHA-256).` : `Erro ao baixar '${id}': ${res.__error}`, ok(res) ? "ok" : "err");
      await hydrateAll();
    });

    if (listen) {
      listen("pctx://daemon-ready", (ev) => { if (ev?.payload?.ok) { connectWebSocket(); hydrateAll(); } });
      listen("pctx://daemon-restarted", (ev) => {
        if (ev?.payload?.ok) { toast("Daemon reiniciado.", "ok"); connectWebSocket(); hydrateAll(); }
        else toast("Falha ao reiniciar daemon.", "err");
      });
      listen("pctx://kill-switch", (ev) => {
        if (typeof ev?.payload?.paused === "boolean") { state.paused = ev.payload.paused; renderHealth(); }
      });
    }
  }

  /* ---------- Init ---------- */

  document.addEventListener("DOMContentLoaded", () => {
    let saved = "dark";
    try { saved = localStorage.getItem("pctx-theme") || "dark"; } catch { /* noop */ }
    bindEvents();
    applyTheme(saved);
    renderAll();
    placeAll();
    requestAnimationFrame(placeAll);
    setTimeout(placeAll, 300);
    connectWebSocket();
    hydrateAll();
  });
})();
