(() => {
  "use strict";

  const TAURI = window.__TAURI__ || null;
  const invoke = TAURI?.core?.invoke || null;
  const listen = TAURI?.event?.listen || null;

  const WS_URL = "ws://127.0.0.1:4200/ws/telemetry";

  const VIEW_META = {
    dashboard: {
      title: "Dashboard & Saúde",
      subtitle: "Telemetria em tempo real, presets e saúde da sessão.",
    },
    workspaces: {
      title: "Presets & ACL",
      subtitle: "Regras de acesso, guards, isolamento e escrita atômica em .pctx/policy.toml.",
    },
    swarm: {
      title: "Sessões Swarm",
      subtitle: "Sessões ativas e entradas compartilhadas no Blackboard (redb).",
    },
    browser: {
      title: "Receitas de Browser",
      subtitle: "Playbooks persistidos e taxa de sucesso real.",
    },
    models: {
      title: "Modelos Locais",
      subtitle: "Hardware probe nativo, catálogo SHA-256 e controle de RAM.",
    },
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
    activeView: "dashboard",
    ws: null,
    wsRetryMs: 2000,
    wsTimer: null,
    activeWorkspace: "",
    workspaces: [],
    telemetry: null,
    policy: null,
    swarmSessions: [],
    blackboard: [],
    recipes: [],
    probe: null,
    models: [],
    runtime: null,
  };

  /* ---------- Utilities ---------- */

  function toast(message, kind = "info") {
    const container = document.getElementById("toast-container");
    if (!container) return;
    while (container.children.length >= 2) {
      container.firstElementChild?.remove();
    }
    const el = document.createElement("div");
    el.className = `toast ${kind}`;
    const span = document.createElement("span");
    span.textContent = message;
    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.setAttribute("aria-label", "Fechar aviso");
    closeBtn.textContent = "×";
    closeBtn.addEventListener("click", () => el.remove());
    el.appendChild(span);
    el.appendChild(closeBtn);
    container.appendChild(el);
    setTimeout(() => {
      if (el.isConnected) el.remove();
    }, 3000);
  }

  function formatBytes(bytes) {
    if (!bytes || bytes <= 0) return "0 B";
    if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
    if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${bytes} B`;
  }

  function capitalize(str) {
    return str ? str.charAt(0).toUpperCase() + str.slice(1) : "";
  }

  function escapeHtml(str) {
    return String(str ?? "")
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;");
  }

  function healthInfo(pct) {
    if (typeof pct !== "number") return { label: "—", cls: "pill-muted" };
    if (pct >= 70) return { label: "Healthy", cls: "pill-ok" };
    if (pct >= 55) return { label: "Watch", cls: "pill-warn" };
    return { label: "Handoff", cls: "pill-danger" };
  }

  async function callIpc(cmd, args = {}) {
    if (!invoke) return { __error: "Tauri IPC indisponível" };
    try {
      return await invoke(cmd, args);
    } catch (err) {
      return { __error: String(err) };
    }
  }

  function isOk(res) {
    return res && !res.__error;
  }

  async function syncTray() {
    if (!invoke || !state.policy) return;
    const pct = state.telemetry?.session_health?.health_pct ?? state.telemetry?.session_health?.score ?? 100;
    const h = healthInfo(typeof pct === "number" ? pct : 100);
    try {
      await invoke("update_tray_status", {
        preset: state.policy.preset || "economy",
        healthPct: typeof pct === "number" ? pct : 100,
        healthLabel: h.label,
        paused: state.paused,
      });
    } catch {
      // noop
    }
  }

  /* ---------- Navigation ---------- */

  function setView(viewName) {
    state.activeView = viewName;
    document.querySelectorAll(".nav-item").forEach((btn) => {
      btn.classList.toggle("active", btn.dataset.view === viewName);
    });
    document.querySelectorAll(".view").forEach((sec) => {
      sec.classList.toggle("active", sec.id === `view-${viewName}`);
    });
    const meta = VIEW_META[viewName];
    if (meta) {
      document.getElementById("view-title").textContent = meta.title;
      document.getElementById("view-subtitle").textContent = meta.subtitle;
    }
  }

  /* ---------- Connection / WebSocket (silent status pill only) ---------- */

  function setOnline(isOnline) {
    state.online = isOnline;
    const dot = document.getElementById("conn-dot");
    const label = document.getElementById("conn-label");
    const banner = document.getElementById("offline-banner");
    dot.className = `dot ${isOnline ? "dot-green" : "dot-amber"}`;
    label.textContent = isOnline ? "Online" : "Reconectando...";
    banner.classList.toggle("hidden", isOnline);
  }

  function connectWebSocket() {
    if (state.wsTimer) {
      clearTimeout(state.wsTimer);
      state.wsTimer = null;
    }
    if (state.ws) {
      try {
        state.ws.close();
      } catch {
        // noop
      }
      state.ws = null;
    }

    let socket;
    try {
      socket = new WebSocket(WS_URL);
    } catch {
      setOnline(false);
      scheduleReconnect();
      return;
    }
    state.ws = socket;

    socket.addEventListener("open", () => {
      state.wsRetryMs = 2000;
      setOnline(true);
      hydrateAll();
    });

    socket.addEventListener("message", (event) => {
      try {
        const msg = JSON.parse(event.data);
        if (msg && typeof msg === "object") {
          state.telemetry = msg;
          if (typeof msg.paused === "boolean") state.paused = msg.paused;
          if (msg.policy && !state.policyDirty) {
            state.policy = msg.policy;
            renderPolicy();
          }
          renderDashboard();
          syncTray();
        }
      } catch {
        // Ignore malformed frame
      }
    });

    socket.addEventListener("error", () => {
      setOnline(false);
    });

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

  /* ---------- Hydration ---------- */

  async function hydrateAll() {
    const [wsRes, telRes, polRes, swRes, bbRes, recRes, prRes, modRes] = await Promise.all([
      callIpc("get_workspaces"),
      callIpc("get_telemetry"),
      callIpc("get_policy"),
      callIpc("get_swarm_sessions"),
      callIpc("get_swarm_blackboard"),
      callIpc("get_browser_recipes"),
      callIpc("probe_hardware"),
      callIpc("get_local_models"),
    ]);

    if (isOk(telRes)) {
      setOnline(true);
      state.telemetry = telRes;
      if (typeof telRes.paused === "boolean") state.paused = telRes.paused;
    }

    if (isOk(wsRes)) {
      const list = Array.isArray(wsRes.workspaces) ? wsRes.workspaces : [];
      state.workspaces = list;
      state.activeWorkspace = wsRes.active || (list[0]?.path ?? "");
      renderWorkspacesSelector();
    }

    if (isOk(polRes)) {
      state.policy = polRes.policy || polRes;
      state.policyDirty = false;
      renderPolicy();
    }

    if (isOk(swRes)) {
      state.swarmSessions = Array.isArray(swRes.sessions) ? swRes.sessions : (Array.isArray(swRes) ? swRes : []);
    }
    if (isOk(bbRes)) {
      state.blackboard = Array.isArray(bbRes.entries) ? bbRes.entries : (Array.isArray(bbRes) ? bbRes : []);
    }
    renderSwarm();

    if (isOk(recRes)) {
      state.recipes = Array.isArray(recRes.recipes) ? recRes.recipes : (Array.isArray(recRes) ? recRes : []);
    }
    renderRecipes();

    if (isOk(prRes)) {
      state.probe = prRes.probe || prRes;
    }
    if (isOk(modRes)) {
      state.models = Array.isArray(modRes.models) ? modRes.models : [];
      state.runtime = modRes.runtime || null;
    }
    renderModels();
    renderDashboard();
    syncTray();
  }

  /* ---------- Workspaces Selector ---------- */

  function renderWorkspacesSelector() {
    const sel = document.getElementById("workspace-select");
    if (!sel) return;
    if (!state.workspaces.length) {
      const fallback = state.activeWorkspace || ".";
      sel.innerHTML = `<option value="${escapeHtml(fallback)}">${escapeHtml(fallback)}</option>`;
      return;
    }
    sel.innerHTML = state.workspaces
      .map((w) => {
        const p = typeof w === "string" ? w : w.path;
        const name = typeof w === "string" ? p.split(/[\\/]/).filter(Boolean).pop() || p : (w.name || p);
        const selected = p === state.activeWorkspace ? "selected" : "";
        return `<option value="${escapeHtml(p)}" title="${escapeHtml(p)}" ${selected}>${escapeHtml(name)}</option>`;
      })
      .join("");
  }

  async function switchWorkspace(path) {
    if (!path) return;
    const res = await callIpc("select_workspace", { path });
    if (!isOk(res)) {
      toast(`Falha ao trocar workspace: ${res.__error}`, "err");
      return;
    }
    state.activeWorkspace = path;
    toast("Workspace ativo atualizado.", "ok");
    await hydrateAll();
  }

  /* ---------- View 1: Dashboard ---------- */

  function renderDashboard() {
    const t = state.telemetry;
    const p = state.policy;
    const killBtn = document.getElementById("btn-kill-switch");
    const killLabel = document.getElementById("kill-label");
    killBtn.classList.toggle("paused", state.paused);
    killLabel.textContent = state.paused ? "Retomar Guards" : "Pausar Guards";

    const presetName = p?.preset ? capitalize(p.preset) : "—";
    document.getElementById("active-preset-pill").textContent = `Preset: ${presetName}`;
    document.querySelectorAll(".preset-btn").forEach((btn) => {
      btn.classList.toggle("active", p?.preset === btn.dataset.preset);
    });

    if (!t) {
      document.getElementById("kpi-savings-pct").textContent = "—";
      document.getElementById("kpi-runs-count").textContent = "Daemon offline";
      document.getElementById("kpi-bytes-saved").textContent = "—";
      document.getElementById("kpi-bytes-detail").textContent = "—";
      document.getElementById("kpi-nstar").textContent = "—";
      document.getElementById("kpi-nstar-label").textContent = "—";
      document.getElementById("kpi-guards-active").textContent = "—";
      document.getElementById("kpi-guards-state").textContent = "—";
      return;
    }

    const savingsPct = typeof t.tokens_saved_pct === "number" ? t.tokens_saved_pct : 0;
    const repoBytes = Number(t.total_repo_bytes || 0);
    const sentBytes = Number(t.total_sent_bytes || 0);
    const savedBytes = Math.max(0, repoBytes - sentBytes);
    const runs = Number(t.runs_count || 0);

    document.getElementById("kpi-savings-pct").textContent = `${savingsPct.toFixed(1)}%`;
    document.getElementById("kpi-runs-count").textContent = `${runs} execução(ões) registrada(s)`;
    document.getElementById("kpi-bytes-saved").textContent = formatBytes(savedBytes);
    document.getElementById("kpi-bytes-detail").textContent = `${formatBytes(sentBytes)} enviados de ${formatBytes(repoBytes)}`;

    const healthObj = t.session_health || {};
    const healthPct = typeof healthObj.health_pct === "number"
      ? healthObj.health_pct
      : typeof healthObj.score === "number"
        ? healthObj.score
        : null;
    const h = healthInfo(healthPct);
    const healthPill = document.getElementById("health-pill");
    healthPill.textContent = healthPct !== null ? `N* ${Math.round(healthPct)}% · ${h.label}` : `N* ${h.label}`;
    healthPill.className = `pill ${h.cls}`;
    document.getElementById("kpi-nstar").textContent = healthPct !== null ? `${Math.round(healthPct)}%` : "OK";
    document.getElementById("kpi-nstar-label").textContent = healthObj.status || healthObj.recommendation || "Sessão monitorada";

    const guardVals = Object.values(p?.guards || {});
    const activeCount = guardVals.filter(Boolean).length;
    document.getElementById("kpi-guards-active").textContent = state.paused ? "PAUSADO" : `${activeCount} / ${guardVals.length || 5}`;
    document.getElementById("kpi-guards-state").textContent = state.paused ? "Kill-Switch ativo" : "Operacional";

    const detailsRoot = document.getElementById("telemetry-details");
    detailsRoot.innerHTML = `
      <div class="detail-item"><span class="k">Workspace</span><span class="v mono">${escapeHtml(t.workspace || state.activeWorkspace || ".")}</span></div>
      <div class="detail-item"><span class="k">Preset</span><span class="v">${escapeHtml(presetName)}</span></div>
      <div class="detail-item"><span class="k">Estado dos Guards</span><span class="v">${state.paused ? "Pausado (Kill-Switch)" : "Ativo"}</span></div>
      <div class="detail-item"><span class="k">Execuções</span><span class="v">${runs}</span></div>
    `;

    const summaryRoot = document.getElementById("policy-summary-list");
    const budgets = p?.budgets || {};
    summaryRoot.innerHTML = `
      <div class="kv-row"><span><code>context_slice_max_tokens</code></span><strong class="mono">${budgets.context_slice_max_tokens ?? "—"}</strong></div>
      <div class="kv-row"><span><code>handoff_max_tokens</code></span><strong class="mono">${budgets.handoff_max_tokens ?? "—"}</strong></div>
      <div class="kv-row"><span><code>browser_snapshot_max_tokens</code></span><strong class="mono">${budgets.browser_snapshot_max_tokens ?? "—"}</strong></div>
      <div class="kv-row"><span><code>max_expanded_lines</code></span><strong class="mono">${budgets.max_expanded_lines ?? "—"}</strong></div>
    `;
  }

  async function selectPreset(preset) {
    if (!state.online) {
      toast("Daemon offline — inicie o daemon para alterar presets.", "err");
      return;
    }
    const res = await callIpc("set_preset", { preset });
    if (!isOk(res)) {
      toast(`Erro ao aplicar preset: ${res.__error}`, "err");
      return;
    }
    state.policy = res.policy || state.policy;
    state.policyDirty = false;
    renderDashboard();
    renderPolicy();
    syncTray();
    toast(`Preset ${capitalize(preset)} salvo em .pctx/policy.toml.`, "ok");
  }

  /* ---------- View 2: Presets & ACL ---------- */

  function policyToToml(p) {
    if (!p) return "# Conecte-se ao daemon para carregar .pctx/policy.toml";
    const arr = (list) => `[${(list || []).map((x) => `"${x}"`).join(", ")}]`;
    return [
      `schema_version = ${p.schema_version ?? 1}`,
      `preset = "${p.preset}"`,
      `locale = "${p.locale || "en-US"}"`,
      "",
      "[budgets]",
      `context_slice_max_tokens = ${p.budgets?.context_slice_max_tokens ?? 3500}`,
      `handoff_max_tokens = ${p.budgets?.handoff_max_tokens ?? 1500}`,
      `browser_snapshot_max_tokens = ${p.budgets?.browser_snapshot_max_tokens ?? 800}`,
      `max_expanded_lines = ${p.budgets?.max_expanded_lines ?? 60}`,
      "",
      "[guards]",
      ...Object.entries(p.guards || {}).map(([k, v]) => `${k} = ${Boolean(v)}`),
      "",
      "[isolation]",
      ...Object.entries(p.isolation || {}).map(([k, v]) => `${k} = ${Boolean(v)}`),
      "",
      "[acl]",
      `allowed_roots = ${arr(p.acl?.allowed_roots)}`,
      `readonly_paths = ${arr(p.acl?.readonly_paths)}`,
      `denied_paths = ${arr(p.acl?.denied_paths)}`,
    ].join("\n");
  }

  function renderPolicy() {
    const p = state.policy;
    document.getElementById("policy-toml-preview").textContent = policyToToml(p);
    const dirtyPill = document.getElementById("policy-dirty-pill");
    dirtyPill.textContent = state.policyDirty ? "Alterações não salvas" : "Sincronizado";
    dirtyPill.className = `pill ${state.policyDirty ? "pill-warn" : "pill-info"}`;

    if (!p) return;

    ["allowed_roots", "readonly_paths", "denied_paths"].forEach((key) => {
      const root = document.getElementById(`acl-${key}`);
      const list = p.acl?.[key] || [];
      root.innerHTML = list.length
        ? list
            .map(
              (item, idx) => `
              <span class="chip">
                ${escapeHtml(item)}
                <button type="button" data-acl-del="${key}" data-idx="${idx}" aria-label="Remover">×</button>
              </span>`
            )
            .join("")
        : `<span class="muted">Nenhum padrão configurado.</span>`;
    });

    const toggleRoot = document.getElementById("policy-toggles");
    toggleRoot.innerHTML = TOGGLE_DEFS.map((t) => {
      const checked = Boolean(p[t.group]?.[t.key]);
      return `
        <div class="toggle-row">
          <div class="toggle-info">
            <strong>${escapeHtml(t.label)}</strong>
            <span>${escapeHtml(t.desc)}</span>
          </div>
          <label class="switch">
            <input type="checkbox" data-group="${t.group}" data-key="${t.key}" ${checked ? "checked" : ""} />
            <span class="slider"></span>
          </label>
        </div>`;
    }).join("");

    document.getElementById("budget-slice").value = p.budgets?.context_slice_max_tokens ?? 3500;
    document.getElementById("budget-handoff").value = p.budgets?.handoff_max_tokens ?? 1500;
    document.getElementById("budget-browser").value = p.budgets?.browser_snapshot_max_tokens ?? 800;
    document.getElementById("budget-lines").value = p.budgets?.max_expanded_lines ?? 60;
  }

  /* ---------- View 3: Swarm ---------- */

  function renderSwarm() {
    const pill = document.getElementById("swarm-count-pill");
    const sessions = state.swarmSessions || [];
    pill.textContent = `${sessions.length} sessão(ões)`;
    const wrap = document.getElementById("swarm-sessions-wrap");
    if (!sessions.length) {
      wrap.innerHTML = `<div class="empty-state">Nenhuma sessão Swarm ativa neste workspace.</div>`;
    } else {
      wrap.innerHTML = `
        <table>
          <thead><tr><th>Sessão</th><th>Status</th><th>Chaves</th></tr></thead>
          <tbody>
            ${sessions
              .map(
                (s) => `<tr><td class="mono">${escapeHtml(s.id || s.name || s.session_id || JSON.stringify(s))}</td><td><span class="pill pill-ok">${escapeHtml(s.status || "active")}</span></td><td>${escapeHtml(s.count ?? s.keys_count ?? "—")}</td></tr>`
              )
              .join("")}
          </tbody>
        </table>`;
    }

    const filter = (document.getElementById("blackboard-filter")?.value || "").trim().toLowerCase();
    const tbody = document.getElementById("blackboard-tbody");
    const rows = (state.blackboard || []).filter((e) => {
      if (!filter) return true;
      return `${e.key || ""} ${e.agent || ""} ${e.namespace || ""}`.toLowerCase().includes(filter);
    });
    if (!rows.length) {
      tbody.innerHTML = `<tr><td colspan="4" class="empty-cell">Nenhuma entrada no blackboard.</td></tr>`;
      return;
    }
    tbody.innerHTML = rows
      .map(
        (e) => `<tr>
          <td class="mono">${escapeHtml(e.key)}</td>
          <td>${escapeHtml(e.agent || e.owner || "—")}</td>
          <td><span class="pill pill-muted">${escapeHtml(e.namespace || e.ns || "shared")}</span></td>
          <td class="mono">${escapeHtml(typeof e.value === "string" ? e.value.slice(0, 80) : JSON.stringify(e.value ?? ""))}</td>
        </tr>`
      )
      .join("");
  }

  /* ---------- View 4: Browser Recipes ---------- */

  function renderRecipes() {
    const filter = (document.getElementById("recipe-filter")?.value || "").trim().toLowerCase();
    const tbody = document.getElementById("recipes-tbody");
    const rows = (state.recipes || []).filter((r) => {
      if (!filter) return true;
      return `${r.name || ""} ${r.url_pattern || ""}`.toLowerCase().includes(filter);
    });
    if (!rows.length) {
      tbody.innerHTML = `<tr><td colspan="5" class="empty-cell">Nenhuma receita salva neste workspace.</td></tr>`;
      return;
    }
    tbody.innerHTML = rows
      .map(
        (r) => `<tr>
          <td class="mono">${escapeHtml(r.name)}</td>
          <td class="mono muted">${escapeHtml(r.url_pattern || "—")}</td>
          <td>${escapeHtml(r.success_count ?? 0)}</td>
          <td>${escapeHtml(r.fail_count ?? 0)}</td>
          <td class="text-right">
            <button class="btn btn-secondary btn-sm" data-recipe-run="${escapeHtml(r.name)}" type="button">Executar</button>
            <button class="btn btn-danger-outline btn-sm" data-recipe-del="${escapeHtml(r.name)}" type="button">Remover</button>
          </td>
        </tr>`
      )
      .join("");
  }

  /* ---------- View 5: Local Models ---------- */

  function renderModels() {
    const p = state.probe;
    const hw = p?.hardware;
    document.getElementById("probe-summary").textContent = p?.summary || "Aguardando diagnóstico do daemon...";

    const metrics = document.getElementById("probe-metrics");
    if (!hw) {
      metrics.innerHTML = `<div class="empty-state">Sem dados do hardware probe.</div>`;
    } else {
      const simd = [hw.avx2 ? "AVX2" : null, hw.avx512 ? "AVX-512" : null, hw.neon ? "NEON" : null].filter(Boolean).join(", ") || "Nenhum";
      const ramGb = (Number(hw.total_ram_mb || 0) / 1024).toFixed(1);
      const freeGb = (Number(hw.free_ram_mb || 0) / 1024).toFixed(1);
      metrics.innerHTML = `
        <div class="detail-item"><span class="k">Perfil</span><span class="v accent-cyan">${escapeHtml(p.profile)}</span></div>
        <div class="detail-item"><span class="k">RAM (Livre / Total)</span><span class="v">${freeGb} / ${ramGb} GB</span></div>
        <div class="detail-item"><span class="k">CPU &amp; SIMD</span><span class="v">${hw.cpu_cores || "?"} cores · ${escapeHtml(simd)}</span></div>
        <div class="detail-item"><span class="k">GPU</span><span class="v">${escapeHtml(hw.gpu_name || "Não detectada")}</span></div>
      `;
    }

    const rt = state.runtime;
    document.getElementById("runtime-summary").textContent = rt
      ? `Runtime: ${rt.state} · backend=${rt.backend} · latência média=${Number(rt.avg_latency_ms || 0).toFixed(3)}ms · TTL=${rt.idle_ttl_secs}s`
      : "Verificação SHA-256 e estado real do runtime.";

    const tbody = document.getElementById("models-tbody");
    const list = state.models || [];
    if (!list.length) {
      tbody.innerHTML = `<tr><td colspan="5" class="empty-cell">Nenhum modelo retornado pelo daemon.</td></tr>`;
      return;
    }

    tbody.innerHTML = list
      .map((m) => {
        const st = m.state || "missing";
        const installed = st === "installed";
        const badgeCls = installed ? "pill-ok" : st === "corrupted" ? "pill-danger" : "pill-muted";
        const sizeStr = m.bytes ? formatBytes(m.bytes) : "—";
        const shaStr = m.sha256 ? `${String(m.sha256).slice(0, 10)}…` : "—";
        const actionBtn = installed
          ? `<span class="pill pill-ok">Verificado</span>`
          : `<button class="btn btn-primary btn-sm" data-model-pull="${escapeHtml(m.id)}" type="button">Baixar (Pull)</button>`;
        return `<tr>
          <td class="mono">${escapeHtml(m.id)}</td>
          <td><span class="pill ${badgeCls}">${escapeHtml(st)}</span></td>
          <td class="mono">${escapeHtml(sizeStr)}</td>
          <td class="mono muted">${escapeHtml(shaStr)}</td>
          <td class="text-right">${actionBtn}</td>
        </tr>`;
      })
      .join("");
  }

  /* ---------- Event Wiring ---------- */

  function bindEvents() {
    document.querySelectorAll(".nav-item").forEach((btn) => {
      btn.addEventListener("click", () => setView(btn.dataset.view));
    });

    document.getElementById("workspace-select").addEventListener("change", (ev) => {
      switchWorkspace(ev.target.value);
    });

    const modal = document.getElementById("ws-modal");
    const modalInput = document.getElementById("ws-modal-input");
    const closeModal = () => modal.classList.add("hidden");
    document.getElementById("btn-add-workspace").addEventListener("click", () => {
      modalInput.value = "";
      modal.classList.remove("hidden");
      modalInput.focus();
    });
    document.getElementById("ws-modal-close").addEventListener("click", closeModal);
    document.getElementById("ws-modal-cancel").addEventListener("click", closeModal);
    document.getElementById("ws-modal-confirm").addEventListener("click", async () => {
      const path = modalInput.value.trim();
      if (!path) return;
      closeModal();
      await switchWorkspace(path);
    });

    document.getElementById("btn-start-daemon").addEventListener("click", async () => {
      toast("Iniciando daemon pctx...", "info");
      const res = await callIpc("start_daemon");
      if (isOk(res) && res === true) {
        connectWebSocket();
        await hydrateAll();
      } else {
        toast("Não foi possível iniciar o daemon automaticamente.", "err");
      }
    });

    document.querySelectorAll(".preset-btn").forEach((btn) => {
      btn.addEventListener("click", () => selectPreset(btn.dataset.preset));
    });

    document.getElementById("btn-compile-handoff").addEventListener("click", async () => {
      const res = await callIpc("compile_handoff");
      if (isOk(res)) {
        toast("Handoff compilado com sucesso.", "ok");
      } else {
        toast(`Erro ao compilar handoff: ${res.__error}`, "err");
      }
    });

    document.getElementById("btn-kill-switch").addEventListener("click", async () => {
      const next = !state.paused;
      const res = await callIpc("toggle_kill_switch", { paused: next });
      if (isOk(res)) {
        state.paused = next;
        renderDashboard();
        syncTray();
        toast(next ? "Guards pausados (Kill-Switch ativo)." : "Guards retomados.", next ? "info" : "ok");
      } else {
        toast(`Erro no Kill-Switch: ${res.__error}`, "err");
      }
    });

    document.getElementById("btn-save-policy").addEventListener("click", async () => {
      if (!state.policy) return;
      const res = await callIpc("save_policy", { policy: state.policy });
      if (isOk(res)) {
        state.policyDirty = false;
        renderPolicy();
        toast("policy.toml salvo no workspace.", "ok");
      } else {
        toast(`Erro ao salvar policy.toml: ${res.__error}`, "err");
      }
    });

    document.getElementById("view-workspaces").addEventListener("click", (ev) => {
      const addKey = ev.target.dataset?.aclAdd;
      if (addKey && state.policy) {
        const input = document.querySelector(`[data-acl-input="${addKey}"]`);
        const val = input?.value.trim();
        if (!val) return;
        state.policy.acl[addKey] = state.policy.acl[addKey] || [];
        if (!state.policy.acl[addKey].includes(val)) {
          state.policy.acl[addKey].push(val);
          state.policyDirty = true;
          renderPolicy();
        }
        input.value = "";
        return;
      }
      const delKey = ev.target.dataset?.aclDel;
      if (delKey && state.policy) {
        const idx = Number(ev.target.dataset.idx);
        state.policy.acl[delKey].splice(idx, 1);
        state.policyDirty = true;
        renderPolicy();
      }
    });

    document.getElementById("policy-toggles").addEventListener("change", (ev) => {
      if (!state.policy || ev.target.type !== "checkbox") return;
      const { group, key } = ev.target.dataset;
      state.policy[group][key] = ev.target.checked;
      state.policyDirty = true;
      renderPolicy();
    });

    [
      ["budget-slice", "context_slice_max_tokens"],
      ["budget-handoff", "handoff_max_tokens"],
      ["budget-browser", "browser_snapshot_max_tokens"],
      ["budget-lines", "max_expanded_lines"],
    ].forEach(([id, field]) => {
      document.getElementById(id).addEventListener("change", (ev) => {
        if (!state.policy) return;
        state.policy.budgets[field] = Number(ev.target.value) || 0;
        state.policyDirty = true;
        renderPolicy();
      });
    });

    document.getElementById("blackboard-filter").addEventListener("input", renderSwarm);
    document.getElementById("recipe-filter").addEventListener("input", renderRecipes);

    document.getElementById("recipes-tbody").addEventListener("click", async (ev) => {
      const runName = ev.target.dataset?.recipeRun;
      if (runName) {
        const res = await callIpc("rerun_browser_recipe", { name: runName });
        toast(isOk(res) ? `Receita '${runName}' executada.` : `Erro: ${res.__error}`, isOk(res) ? "ok" : "err");
        return;
      }
      const delName = ev.target.dataset?.recipeDel;
      if (delName) {
        const res = await callIpc("delete_browser_recipe", { name: delName });
        if (isOk(res)) {
          toast(`Receita '${delName}' removida.`, "ok");
          hydrateAll();
        } else {
          toast(`Erro: ${res.__error}`, "err");
        }
      }
    });

    document.getElementById("btn-reprobe").addEventListener("click", hydrateAll);
    document.getElementById("btn-unload-all").addEventListener("click", async () => {
      const res = await callIpc("unload_local_model", { modelId: null });
      if (isOk(res)) {
        state.runtime = res.runtime || state.runtime;
        renderModels();
        toast(res.unloaded ? "Modelos descarregados da RAM." : "Nenhum modelo estava residente.", "info");
      } else {
        toast(`Erro no unload: ${res.__error}`, "err");
      }
    });

    document.getElementById("models-tbody").addEventListener("click", async (ev) => {
      const modelId = ev.target.dataset?.modelPull;
      if (!modelId) return;
      ev.target.disabled = true;
      ev.target.textContent = "Baixando...";
      const res = await callIpc("pull_local_model", { modelId });
      if (isOk(res)) {
        toast(`Modelo '${modelId}' baixado e verificado (SHA-256).`, "ok");
      } else {
        toast(`Erro ao baixar '${modelId}': ${res.__error}`, "err");
      }
      await hydrateAll();
    });

    if (listen) {
      listen("pctx://daemon-ready", (ev) => {
        if (ev?.payload?.ok) {
          connectWebSocket();
          hydrateAll();
        }
      });
      listen("pctx://daemon-restarted", (ev) => {
        if (ev?.payload?.ok) {
          toast("Daemon reiniciado.", "ok");
          connectWebSocket();
          hydrateAll();
        } else {
          toast("Falha ao reiniciar daemon.", "err");
        }
      });
      listen("pctx://kill-switch", (ev) => {
        if (typeof ev?.payload?.paused === "boolean") {
          state.paused = ev.payload.paused;
          renderDashboard();
        }
      });
    }
  }

  /* ---------- Init ---------- */

  document.addEventListener("DOMContentLoaded", () => {
    bindEvents();
    renderDashboard();
    renderPolicy();
    renderSwarm();
    renderRecipes();
    renderModels();
    connectWebSocket();
    hydrateAll();
  });
})();
