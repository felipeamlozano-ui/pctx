(() => {
  "use strict";

  const TAURI = window.__TAURI__ || null;
  const invoke = TAURI?.core?.invoke || null;
  const listen = TAURI?.event?.listen || null;

  const WS_URL = "ws://127.0.0.1:4200/ws/telemetry";
  const HANDOFF_THRESHOLD = 55;

  const VIEW_META = {
    dashboard: {
      title: "Dashboard & Saúde N*",
      subtitle: "Telemetria em tempo real, previsão Holt-Winters N* e controle de presets.",
    },
    workspaces: {
      title: "Workspaces & ACL",
      subtitle: "Regras de acesso, guards, isolamento e escrita atômica em .pctx/policy.toml.",
    },
    swarm: {
      title: "Sessões Swarm",
      subtitle: "DAG de orquestração (orchestrator.md), slice token inspector e blackboard redb.",
    },
    browser: {
      title: "Receitas de Browser",
      subtitle: "Playbooks persistidos (browser_recipes), taxa de sucesso e economia de tokens.",
    },
    models: {
      title: "Modelos Locais",
      subtitle: "Diagnóstico pctx probe, integridade SHA-256 e gerenciamento de RAM/VRAM.",
    },
    studio: {
      title: "Studio — Director Mode",
      subtitle: "Preview isolado, timeline scrubber ao vivo, Asset Board e Visual Critic CDP.",
    },
  };

  const PRESET_DEFAULTS = {
    observe: {
      guards: {
        read_guard: false,
        cmd_guard: false,
        browser_guard: false,
        ast_outline_first: false,
        log_fold_auto: false,
      },
      isolation: {
        block_secrets: false,
        isolate_skills: false,
        deentity_reversible: false,
        enforce_light_subagents: false,
      },
      denied_paths: [],
    },
    balanced: {
      guards: {
        read_guard: false,
        cmd_guard: false,
        browser_guard: false,
        ast_outline_first: false,
        log_fold_auto: true,
      },
      isolation: {
        block_secrets: true,
        isolate_skills: false,
        deentity_reversible: false,
        enforce_light_subagents: false,
      },
      denied_paths: [".env", ".env.*", "*.pem", "*.key"],
    },
    economy: {
      guards: {
        read_guard: true,
        cmd_guard: true,
        browser_guard: true,
        ast_outline_first: true,
        log_fold_auto: true,
      },
      isolation: {
        block_secrets: true,
        isolate_skills: true,
        deentity_reversible: false,
        enforce_light_subagents: true,
      },
      denied_paths: [".env", ".env.*", "*.pem", "*.key"],
    },
    fortress: {
      guards: {
        read_guard: true,
        cmd_guard: true,
        browser_guard: true,
        ast_outline_first: true,
        log_fold_auto: true,
      },
      isolation: {
        block_secrets: true,
        isolate_skills: true,
        deentity_reversible: true,
        enforce_light_subagents: true,
      },
      denied_paths: [".env", ".env.*", "*.pem", "*.key", "secrets/**", ".ssh/**"],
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

  // Demo / offline baseline state mirroring real pctx v4 structs
  const state = {
    online: false,
    paused: false,
    policyDirty: false,
    selectedNodeId: "f4-desktop-ui",
    activeView: "dashboard",
    ws: null,
    wsRetryMs: 1500,
    wsTimer: null,
    chartPoints: [],

    telemetry: {
      cacheHitPct: 84.2,
      cacheDelta: "+6.4% vs. última sessão",
      tokensSaved: 142800,
      savingsPct: 61,
      nstarPct: 78,
      nstarEtaMin: 18,
      nstarHistory: [94, 92, 91, 89, 87, 86, 84, 83, 81, 80, 79, 78],
      nstarForecast: [76, 73, 70, 67, 63, 59, 55, 52],
      layers: [
        { name: "pctx-core (AST / Mini-LSP)", saved: 64200, pct: 45 },
        { name: "pctx-browser (DOM Pruner)", saved: 38900, pct: 27 },
        { name: "pctx_log (Entropy Fold)", saved: 24300, pct: 17 },
        { name: "pctx-sidecar (Reranker)", saved: 15400, pct: 11 },
      ],
    },

    policy: {
      schema_version: 1,
      preset: "economy",
      locale: "pt-BR",
      budgets: {
        context_slice_max_tokens: 3500,
        handoff_max_tokens: 1500,
        browser_snapshot_max_tokens: 800,
        max_expanded_lines: 60,
      },
      guards: { ...PRESET_DEFAULTS.economy.guards },
      isolation: { ...PRESET_DEFAULTS.economy.isolation },
      acl: {
        allowed_roots: ["crates/**", "skills/**", "scripts/**"],
        readonly_paths: ["Cargo.lock", "LICENSE", "SECURITY.md"],
        denied_paths: [...PRESET_DEFAULTS.economy.denied_paths],
      },
    },

    swarm: {
      nodes: [
        {
          id: "orchestrator",
          label: "orchestrator.md",
          role: "Coordinator",
          status: "done",
          x: 380,
          y: 44,
          usedTokens: 1120,
          budgetTokens: 1500,
          files: ["orchestrator.md", "plan/v4-roadmap.md"],
          summary: "Particionou o roadmap v4 em 4 slices paralelos sem sobreposição de arquivos.",
        },
        {
          id: "f1-mcp-cli",
          label: "f1-mcp-cli",
          role: "MCP + CLI",
          status: "active",
          x: 115,
          y: 145,
          usedTokens: 2840,
          budgetTokens: 3500,
          files: ["Cargo.toml", "crates/pctx-core/src/mcp.rs", "crates/pctx-cli/src/main.rs"],
          summary: "Registra pctx-browser/pctx-sidecar e expõe 8 ferramentas polimórficas v4.",
        },
        {
          id: "f2-browser",
          label: "f2-browser",
          role: "Browser Engine",
          status: "done",
          x: 295,
          y: 145,
          usedTokens: 2410,
          budgetTokens: 3500,
          files: ["crates/pctx-browser/src/pruner.rs", "crates/pctx-browser/src/recipes.rs"],
          summary: "Pruner DOM com cache de receitas e auto-healing de seletores.",
        },
        {
          id: "f3-sidecar",
          label: "f3-sidecar",
          role: "Local Models",
          status: "active",
          x: 475,
          y: 145,
          usedTokens: 1960,
          budgetTokens: 3500,
          files: ["crates/pctx-sidecar/src/probe.rs", "crates/pctx-sidecar/src/tiers.rs"],
          summary: "Diagnóstico de hardware e gerenciamento lazy de embeddings/SLM.",
        },
        {
          id: "f4-desktop-ui",
          label: "f4-desktop-ui",
          role: "Tauri v2 UI",
          status: "active",
          x: 650,
          y: 145,
          usedTokens: 2290,
          budgetTokens: 3500,
          files: ["crates/pctx-desktop/src-tauri/src/main.rs", "crates/pctx-desktop/ui/*"],
          summary: "Scaffold standalone Tauri v2 com System Tray e 5 views conectadas ao daemon.",
        },
        {
          id: "verify-v4",
          label: "verify-v4",
          role: "QA Gate",
          status: "pending",
          x: 380,
          y: 238,
          usedTokens: 480,
          budgetTokens: 2000,
          files: ["crates/pctx-core/tests/*", "crates/pctx-desktop/README.md"],
          summary: "Valida testes unitários, sintaxe JSON/JS e orçamento de tokens MCP.",
        },
      ],
      edges: [
        ["orchestrator", "f1-mcp-cli"],
        ["orchestrator", "f2-browser"],
        ["orchestrator", "f3-sidecar"],
        ["orchestrator", "f4-desktop-ui"],
        ["f1-mcp-cli", "verify-v4"],
        ["f2-browser", "verify-v4"],
        ["f3-sidecar", "verify-v4"],
        ["f4-desktop-ui", "verify-v4"],
      ],
      blackboard: [
        { key: "mcp/profile/v4_tools", agent: "f1-mcp-cli", ns: "contract", tokens: 412, updated: "há 18s", ttl: "sessão" },
        { key: "browser/recipe/schema_v1", agent: "f2-browser", ns: "schema", tokens: 295, updated: "há 2m", ttl: "persistente" },
        { key: "sidecar/probe/profile", agent: "f3-sidecar", ns: "telemetry", tokens: 184, updated: "há 41s", ttl: "10m" },
        { key: "desktop/ipc/endpoints", agent: "f4-desktop-ui", ns: "contract", tokens: 328, updated: "há 12s", ttl: "sessão" },
        { key: "policy/active_preset", agent: "orchestrator", ns: "state", tokens: 96, updated: "há 5s", ttl: "persistente" },
        { key: "handoff/last_nstar", agent: "orchestrator", ns: "metrics", tokens: 148, updated: "há 32s", ttl: "1h" },
      ],
    },

    recipes: [
      {
        name: "github-pr-checks",
        url_pattern: "https://github.com/*/*/pull/*/checks",
        success_count: 42,
        fail_count: 2,
        tokens_saved: 58400,
        last_used_at: "2026-12-30 11:58",
      },
      {
        name: "crates-io-version",
        url_pattern: "https://crates.io/crates/*",
        success_count: 29,
        fail_count: 0,
        tokens_saved: 24100,
        last_used_at: "2026-12-30 11:20",
      },
      {
        name: "docs-rs-trait-sig",
        url_pattern: "https://docs.rs/*/*/latest/*",
        success_count: 18,
        fail_count: 3,
        tokens_saved: 31700,
        last_used_at: "2026-12-29 22:14",
      },
      {
        name: "ci-artifact-summary",
        url_pattern: "https://github.com/*/*/actions/runs/*",
        success_count: 11,
        fail_count: 1,
        tokens_saved: 19200,
        last_used_at: "2026-12-29 19:05",
      },
    ],

    probe: {
      profile: "mid_range",
      summary: "MidRange: Layer 1 + e5-small + MiniLM Reranker + SmolLM2 360M Q4 lazy (CPU AVX2)",
      hardware: {
        total_ram_mb: 16384,
        free_ram_mb: 9820,
        cpu_cores: 8,
        avx2: true,
        avx512: false,
        neon: false,
        gpu_name: null,
        gpu_vram_total_mb: 0,
        gpu_vram_free_mb: 0,
      },
    },

    models: [
      {
        id: "multilingual-e5-small",
        layer: "Layer 1 · Embedding",
        sha256: "verified",
        hashShort: "7a4f…c91b",
        memoryMb: 118,
        device: "RAM",
        status: "loaded",
      },
      {
        id: "minilm-reranker",
        layer: "Layer 1 · Reranker",
        sha256: "verified",
        hashShort: "3d82…e04f",
        memoryMb: 92,
        device: "RAM",
        status: "idle",
      },
      {
        id: "smollm2-360m-q4",
        layer: "Layer 2 · Micro-SLM (lazy)",
        sha256: "verified",
        hashShort: "b10c…88a2",
        memoryMb: 265,
        device: "RAM",
        status: "unloaded",
      },
      {
        id: "gemma-3-1b-q4",
        layer: "Layer 3 · GPU SLM (opcional)",
        sha256: "pending",
        hashShort: "não baixado",
        memoryMb: 850,
        device: "VRAM",
        status: "unloaded",
      },
    ],
  };

  /* ---------- Utilities ---------- */

  function toast(message, kind = "info") {
    const container = document.getElementById("toast-container");
    const el = document.createElement("div");
    el.className = `toast ${kind}`;
    el.textContent = message;
    container.appendChild(el);
    setTimeout(() => {
      el.style.opacity = "0";
      el.style.transition = "opacity 0.25s ease";
      setTimeout(() => el.remove(), 260);
    }, 3200);
  }

  function formatTokens(num) {
    if (num >= 1_000_000) return `${(num / 1_000_000).toFixed(2)}M`;
    if (num >= 1_000) return `${(num / 1_000).toFixed(1)}k`;
    return String(num);
  }

  function capitalize(str) {
    return str ? str.charAt(0).toUpperCase() + str.slice(1) : "";
  }

  function escapeHtml(str) {
    return String(str)
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;");
  }

  function healthInfo(pct) {
    if (pct >= 70) return { label: "Healthy", cls: "pill-ok" };
    if (pct >= 55) return { label: "Watch", cls: "pill-warn" };
    return { label: "Handoff", cls: "pill-danger" };
  }

  async function syncTray() {
    if (!invoke) return;
    const h = healthInfo(state.telemetry.nstarPct);
    try {
      await invoke("update_tray_status", {
        preset: state.policy.preset,
        healthPct: state.telemetry.nstarPct,
        healthLabel: h.label,
        paused: state.paused,
      });
    } catch {
      // Ignore outside Tauri runtime
    }
  }

  async function callIpc(cmd, args = {}) {
    if (!invoke) return null;
    try {
      return await invoke(cmd, args);
    } catch (err) {
      console.debug(`[pctx-desktop] IPC ${cmd} fallback:`, err);
      return null;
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
    if (viewName === "dashboard") {
      requestAnimationFrame(drawNstarChart);
    }
  }

  /* ---------- Connection / WebSocket ---------- */

  function setOnline(isOnline, note) {
    state.online = isOnline;
    const dot = document.getElementById("conn-dot");
    const label = document.getElementById("conn-label");
    dot.className = `dot ${isOnline ? "dot-green" : "dot-amber"}`;
    label.textContent = isOnline ? "Online (WS)" : (note || "Offline · Demo Mode");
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
      return;
    }
    state.ws = socket;

    socket.addEventListener("open", () => {
      state.wsRetryMs = 1500;
      setOnline(true);
      toast("Conectado ao daemon pctx (WebSocket /ws/telemetry).", "ok");
      hydrateFromDaemon();
    });

    socket.addEventListener("message", (event) => {
      try {
        const msg = JSON.parse(event.data);
        if (msg && msg.type === "studio_job") {
          handleStudioJobEvent(msg);
          return;
        }
        applyTelemetryPayload(msg);
      } catch {
        // Ignore malformed frames
      }
    });

    socket.addEventListener("error", () => {
      setOnline(false);
    });

    socket.addEventListener("close", () => {
      if (state.ws === socket) {
        state.ws = null;
      }
      setOnline(false);
      state.wsTimer = setTimeout(connectWebSocket, state.wsRetryMs);
      state.wsRetryMs = Math.min(state.wsRetryMs * 1.8, 15000);
    });
  }

  function applyTelemetryPayload(data) {
    if (!data || typeof data !== "object") return;
    if (typeof data.cache_hit_pct === "number") state.telemetry.cacheHitPct = data.cache_hit_pct;
    if (typeof data.tokens_saved === "number") state.telemetry.tokensSaved = data.tokens_saved;
    if (typeof data.savings_pct === "number") state.telemetry.savingsPct = data.savings_pct;
    if (typeof data.nstar_pct === "number") state.telemetry.nstarPct = data.nstar_pct;
    if (typeof data.nstar_eta_min === "number") state.telemetry.nstarEtaMin = data.nstar_eta_min;
    if (Array.isArray(data.nstar_history) && data.nstar_history.length > 1) {
      state.telemetry.nstarHistory = data.nstar_history;
    }
    if (Array.isArray(data.nstar_forecast)) {
      state.telemetry.nstarForecast = data.nstar_forecast;
    }
    if (Array.isArray(data.layers)) {
      state.telemetry.layers = data.layers;
    }
    if (typeof data.preset === "string" && PRESET_DEFAULTS[data.preset]) {
      state.policy.preset = data.preset;
    }
    renderDashboard();
    syncTray();
  }

  async function hydrateFromDaemon() {
    if (!invoke) return;
    const [tel, pol, swarm, recipes, probe, models] = await Promise.all([
      callIpc("get_telemetry"),
      callIpc("get_policy"),
      callIpc("get_swarm_sessions"),
      callIpc("get_browser_recipes"),
      callIpc("probe_hardware"),
      callIpc("get_local_models"),
    ]);

    if (tel) applyTelemetryPayload(tel);
    if (pol && pol.preset) {
      state.policy = pol;
      state.policyDirty = false;
      renderPolicy();
    }
    if (swarm && Array.isArray(swarm.nodes)) {
      state.swarm = swarm;
      renderSwarm();
    }
    if (Array.isArray(recipes)) {
      state.recipes = recipes;
      renderRecipes();
    }
    if (probe && probe.hardware) {
      state.probe = probe;
      renderModels();
    }
    if (Array.isArray(models)) {
      state.models = models;
      renderModels();
    }
  }

  /* ---------- View 1: Dashboard & N* ---------- */

  function renderDashboard() {
    const t = state.telemetry;
    const h = healthInfo(t.nstarPct);

    document.getElementById("kpi-cache-hit").textContent = `${t.cacheHitPct.toFixed(1)}%`;
    document.getElementById("kpi-cache-delta").textContent = t.cacheDelta;
    document.getElementById("kpi-tokens-saved").textContent = formatTokens(t.tokensSaved);
    document.getElementById("kpi-savings-pct").textContent = `${t.savingsPct}% redução líquida`;
    document.getElementById("kpi-nstar").textContent = `${Math.round(t.nstarPct)}%`;
    document.getElementById("kpi-nstar-eta").textContent =
      t.nstarPct <= HANDOFF_THRESHOLD
        ? "Handoff recomendado agora"
        : `Projeção ${HANDOFF_THRESHOLD}% em ~${t.nstarEtaMin} min`;

    const guardValues = Object.values(state.policy.guards);
    const activeCount = guardValues.filter(Boolean).length;
    document.getElementById("kpi-guards-active").textContent = state.paused
      ? "PAUSADO"
      : `${activeCount} / ${guardValues.length}`;
    document.getElementById("kpi-guards-state").textContent = state.paused
      ? "Kill-Switch ativo"
      : activeCount === 0
        ? "Modo observação"
        : "Todos operacionais";

    const presetName = capitalize(state.policy.preset);
    document.getElementById("active-preset-pill").textContent = `Preset: ${presetName}`;
    const healthPill = document.getElementById("health-pill");
    healthPill.textContent = `N* ${Math.round(t.nstarPct)}% · ${h.label}`;
    healthPill.className = `pill ${h.cls}`;

    document.querySelectorAll(".preset-btn").forEach((btn) => {
      btn.classList.toggle("active", btn.dataset.preset === state.policy.preset);
    });

    const layerRoot = document.getElementById("layer-breakdown");
    layerRoot.innerHTML = t.layers
      .map(
        (l) => `
        <div class="layer-row">
          <div class="layer-row-top">
            <span>${escapeHtml(l.name)}</span>
            <span class="mono">${formatTokens(l.saved)} (${l.pct}%)</span>
          </div>
          <div class="bar-track">
            <div class="bar-fill" style="width:${Math.max(4, Math.min(100, l.pct))}%"></div>
          </div>
        </div>`
      )
      .join("");

    if (state.activeView === "dashboard") {
      drawNstarChart();
    }
  }

  function drawNstarChart() {
    const canvas = document.getElementById("nstar-canvas");
    if (!canvas) return;
    const rect = canvas.parentElement.getBoundingClientRect();
    const width = Math.max(300, Math.floor(rect.width));
    const height = Math.max(220, Math.floor(rect.height));
    const dpr = window.devicePixelRatio || 1;

    canvas.width = width * dpr;
    canvas.height = height * dpr;
    canvas.style.width = `${width}px`;
    canvas.style.height = `${height}px`;

    const ctx = canvas.getContext("2d");
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);

    const pad = { top: 20, right: 20, bottom: 30, left: 42 };
    const plotW = width - pad.left - pad.right;
    const plotH = height - pad.top - pad.bottom;

    const hist = state.telemetry.nstarHistory;
    const fcst = state.telemetry.nstarForecast;
    const total = hist.length + fcst.length;
    const xAt = (i) => pad.left + (i / Math.max(1, total - 1)) * plotW;
    const yAt = (v) => pad.top + ((100 - Math.max(35, Math.min(100, v))) / 65) * plotH;

    // Horizontal grid + Y labels
    ctx.font = "11px ui-monospace, monospace";
    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    [100, 85, 70, 55, 40].forEach((val) => {
      const y = yAt(val);
      ctx.strokeStyle = val === HANDOFF_THRESHOLD ? "rgba(245,158,11,0.55)" : "rgba(148,163,184,0.12)";
      ctx.lineWidth = val === HANDOFF_THRESHOLD ? 1.2 : 1;
      ctx.setLineDash(val === HANDOFF_THRESHOLD ? [5, 5] : []);
      ctx.beginPath();
      ctx.moveTo(pad.left, y);
      ctx.lineTo(width - pad.right, y);
      ctx.stroke();

      ctx.fillStyle = val === HANDOFF_THRESHOLD ? "#fbbf24" : "#64748b";
      ctx.fillText(`${val}%`, pad.left - 8, y);
    });
    ctx.setLineDash([]);

    // Forecast confidence band
    const lastIdx = hist.length - 1;
    const lastVal = hist[lastIdx];
    ctx.beginPath();
    ctx.moveTo(xAt(lastIdx), yAt(lastVal));
    fcst.forEach((v, j) => {
      const spread = 2 + j * 0.9;
      ctx.lineTo(xAt(lastIdx + 1 + j), yAt(v + spread));
    });
    for (let j = fcst.length - 1; j >= 0; j--) {
      const spread = 2 + j * 0.9;
      ctx.lineTo(xAt(lastIdx + 1 + j), yAt(fcst[j] - spread));
    }
    ctx.closePath();
    ctx.fillStyle = "rgba(99, 102, 241, 0.16)";
    ctx.fill();

    // Area under history
    const grad = ctx.createLinearGradient(0, pad.top, 0, height - pad.bottom);
    grad.addColorStop(0, "rgba(34, 211, 238, 0.24)");
    grad.addColorStop(1, "rgba(34, 211, 238, 0.0)");
    ctx.beginPath();
    ctx.moveTo(xAt(0), yAt(hist[0]));
    hist.forEach((v, i) => ctx.lineTo(xAt(i), yAt(v)));
    ctx.lineTo(xAt(lastIdx), height - pad.bottom);
    ctx.lineTo(xAt(0), height - pad.bottom);
    ctx.closePath();
    ctx.fillStyle = grad;
    ctx.fill();

    // Historical line
    ctx.beginPath();
    ctx.strokeStyle = "#22d3ee";
    ctx.lineWidth = 2.4;
    hist.forEach((v, i) => {
      if (i === 0) ctx.moveTo(xAt(i), yAt(v));
      else ctx.lineTo(xAt(i), yAt(v));
    });
    ctx.stroke();

    // Forecast line
    ctx.beginPath();
    ctx.strokeStyle = "#818cf8";
    ctx.lineWidth = 2.1;
    ctx.setLineDash([6, 4]);
    ctx.moveTo(xAt(lastIdx), yAt(lastVal));
    fcst.forEach((v, j) => ctx.lineTo(xAt(lastIdx + 1 + j), yAt(v)));
    ctx.stroke();
    ctx.setLineDash([]);

    // Points cache for hover tooltip
    state.chartPoints = [];
    hist.forEach((v, i) => {
      const px = xAt(i);
      const py = yAt(v);
      state.chartPoints.push({ x: px, y: py, val: v, kind: "Observado", step: `t-${hist.length - 1 - i}` });
      ctx.beginPath();
      ctx.arc(px, py, i === lastIdx ? 4.2 : 2.6, 0, Math.PI * 2);
      ctx.fillStyle = "#22d3ee";
      ctx.fill();
    });
    fcst.forEach((v, j) => {
      const px = xAt(lastIdx + 1 + j);
      const py = yAt(v);
      state.chartPoints.push({ x: px, y: py, val: v, kind: "Forecast", step: `t+${j + 1}` });
      ctx.beginPath();
      ctx.arc(px, py, 2.5, 0, Math.PI * 2);
      ctx.fillStyle = "#818cf8";
      ctx.fill();
    });

    // X-axis labels
    ctx.fillStyle = "#64748b";
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    ctx.fillText(`t-${hist.length - 1}`, xAt(0), height - pad.bottom + 8);
    ctx.fillText("agora", xAt(lastIdx), height - pad.bottom + 8);
    ctx.fillText(`t+${fcst.length}`, xAt(total - 1), height - pad.bottom + 8);
  }

  function setupChartTooltip() {
    const canvas = document.getElementById("nstar-canvas");
    const tip = document.getElementById("nstar-tooltip");
    if (!canvas || !tip) return;

    canvas.addEventListener("mousemove", (ev) => {
      const rect = canvas.getBoundingClientRect();
      const mx = ev.clientX - rect.left;
      let best = null;
      let bestDist = Infinity;
      for (const p of state.chartPoints) {
        const d = Math.abs(p.x - mx);
        if (d < bestDist) {
          bestDist = d;
          best = p;
        }
      }
      if (!best || bestDist > 36) {
        tip.classList.add("hidden");
        return;
      }
      tip.textContent = `${best.kind} (${best.step}): N* ${best.val}%`;
      tip.style.left = `${Math.min(rect.width - 150, Math.max(8, best.x - 60))}px`;
      tip.style.top = `${Math.max(6, best.y - 34)}px`;
      tip.classList.remove("hidden");
    });

    canvas.addEventListener("mouseleave", () => tip.classList.add("hidden"));
  }

  async function selectPreset(preset) {
    const def = PRESET_DEFAULTS[preset];
    if (!def) return;
    state.policy.preset = preset;
    state.policy.guards = { ...def.guards };
    state.policy.isolation = { ...def.isolation };
    state.policy.acl.denied_paths = [...def.denied_paths];
    state.policyDirty = false;

    renderDashboard();
    renderPolicy();
    syncTray();

    const res = await callIpc("set_preset", { preset });
    if (res) {
      toast(`Preset atualizado para ${capitalize(preset)} no daemon.`, "ok");
    } else {
      toast(`Preset ${capitalize(preset)} aplicado (Demo Mode).`, "info");
    }
  }

  /* ---------- View 2: Workspaces & ACL ---------- */

  function renderPolicy() {
    ["allowed_roots", "readonly_paths", "denied_paths"].forEach((key) => {
      const root = document.getElementById(`acl-${key}`);
      const list = state.policy.acl[key] || [];
      root.innerHTML = list.length
        ? list
            .map(
              (item, idx) => `
              <span class="chip">
                ${escapeHtml(item)}
                <button type="button" data-acl-del="${key}" data-idx="${idx}" aria-label="Remover ${escapeHtml(item)}">&times;</button>
              </span>`
            )
            .join("")
        : `<span class="muted">Nenhum padrão configurado.</span>`;
    });

    const toggleRoot = document.getElementById("policy-toggles");
    toggleRoot.innerHTML = TOGGLE_DEFS.map((t) => {
      const checked = Boolean(state.policy[t.group]?.[t.key]);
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

    document.getElementById("budget-slice").value = state.policy.budgets.context_slice_max_tokens;
    document.getElementById("budget-handoff").value = state.policy.budgets.handoff_max_tokens;
    document.getElementById("budget-browser").value = state.policy.budgets.browser_snapshot_max_tokens;
    document.getElementById("budget-lines").value = state.policy.budgets.max_expanded_lines;

    document.getElementById("policy-toml-preview").textContent = policyToToml(state.policy);
    const pill = document.getElementById("policy-dirty-pill");
    pill.textContent = state.policyDirty ? "Alterações não salvas" : "Sincronizado";
    pill.className = `pill ${state.policyDirty ? "pill-warn" : "pill-info"}`;
  }

  function formatTomlList(arr) {
    if (!arr || !arr.length) return "[]";
    return `[${arr.map((s) => JSON.stringify(s)).join(", ")}]`;
  }

  function policyToToml(p) {
    return [
      `schema_version = ${p.schema_version}`,
      `preset = ${JSON.stringify(p.preset)}`,
      `locale = ${JSON.stringify(p.locale)}`,
      "",
      "[budgets]",
      `context_slice_max_tokens = ${p.budgets.context_slice_max_tokens}`,
      `handoff_max_tokens = ${p.budgets.handoff_max_tokens}`,
      `browser_snapshot_max_tokens = ${p.budgets.browser_snapshot_max_tokens}`,
      `max_expanded_lines = ${p.budgets.max_expanded_lines}`,
      "",
      "[guards]",
      `read_guard = ${p.guards.read_guard}`,
      `cmd_guard = ${p.guards.cmd_guard}`,
      `browser_guard = ${p.guards.browser_guard}`,
      `ast_outline_first = ${p.guards.ast_outline_first}`,
      `log_fold_auto = ${p.guards.log_fold_auto}`,
      "",
      "[isolation]",
      `block_secrets = ${p.isolation.block_secrets}`,
      `isolate_skills = ${p.isolation.isolate_skills}`,
      `deentity_reversible = ${p.isolation.deentity_reversible}`,
      `enforce_light_subagents = ${p.isolation.enforce_light_subagents}`,
      "",
      "[acl]",
      `allowed_roots = ${formatTomlList(p.acl.allowed_roots)}`,
      `readonly_paths = ${formatTomlList(p.acl.readonly_paths)}`,
      `denied_paths = ${formatTomlList(p.acl.denied_paths)}`,
    ].join("\n");
  }

  /* ---------- View 3: Sessões Swarm ---------- */

  function renderSwarm() {
    const svg = document.getElementById("swarm-dag");
    const nodeMap = new Map(state.swarm.nodes.map((n) => [n.id, n]));

    const active = state.swarm.nodes.filter((n) => n.status === "active").length;
    const done = state.swarm.nodes.filter((n) => n.status === "done").length;
    document.getElementById("swarm-status-pill").textContent = `${active} ativos · ${done} concluídos`;

    const edgesMarkup = state.swarm.edges
      .map(([from, to]) => {
        const a = nodeMap.get(from);
        const b = nodeMap.get(to);
        if (!a || !b) return "";
        const stroke = b.status === "done" ? "#10b981" : b.status === "active" ? "#22d3ee" : "#475569";
        return `<line x1="${a.x}" y1="${a.y + 22}" x2="${b.x}" y2="${b.y - 22}" stroke="${stroke}" stroke-opacity="0.55" stroke-width="1.8" />`;
      })
      .join("");

    const nodesMarkup = state.swarm.nodes
      .map((n) => {
        const selected = n.id === state.selectedNodeId;
        const border = selected
          ? "#22d3ee"
          : n.status === "done"
            ? "#10b981"
            : n.status === "active"
              ? "#6366f1"
              : "#475569";
        const fill = selected ? "#142438" : "#0f172a";
        const pct = Math.min(100, Math.round((n.usedTokens / Math.max(1, n.budgetTokens)) * 100));
        return `
          <g class="dag-node" data-node="${escapeHtml(n.id)}" transform="translate(${n.x - 74}, ${n.y - 24})">
            <rect width="148" height="48" rx="9" fill="${fill}" stroke="${border}" stroke-width="${selected ? 2.2 : 1.4}" />
            <text x="12" y="19" fill="#f1f5f9" font-size="11.5" font-weight="600" font-family="ui-monospace, monospace">${escapeHtml(n.label)}</text>
            <text x="12" y="36" fill="#94a3b8" font-size="10.5">${escapeHtml(n.role)} · ${pct}%</text>
          </g>`;
      })
      .join("");

    svg.innerHTML = edgesMarkup + nodesMarkup;
    svg.querySelectorAll(".dag-node").forEach((el) => {
      el.addEventListener("click", () => {
        state.selectedNodeId = el.dataset.node;
        renderSwarm();
      });
    });

    const current = nodeMap.get(state.selectedNodeId) || state.swarm.nodes[0];
    if (current) {
      const pct = Math.min(100, Math.round((current.usedTokens / Math.max(1, current.budgetTokens)) * 100));
      const statusCls = current.status === "done" ? "pill-ok" : current.status === "active" ? "pill-info" : "pill-muted";
      document.getElementById("inspector-subtitle").textContent = current.label;
      document.getElementById("slice-inspector").innerHTML = `
        <div class="inspector-box">
          <div class="inspector-kv">
            <span class="muted">Status</span>
            <span><span class="pill ${statusCls}">${escapeHtml(current.status)}</span></span>
            <span class="muted">Papel</span>
            <span>${escapeHtml(current.role)}</span>
            <span class="muted">Tokens</span>
            <span class="mono">${current.usedTokens} / ${current.budgetTokens} (${pct}%)</span>
          </div>
          <div class="bar-track">
            <div class="bar-fill ${pct > 85 ? "warn" : "ok"}" style="width:${pct}%"></div>
          </div>
          <p class="muted">${escapeHtml(current.summary)}</p>
          <div class="inspector-files">
            ${current.files.map((f) => `<span>${escapeHtml(f)}</span>`).join("")}
          </div>
        </div>`;
    }

    renderBlackboard();
  }

  function renderBlackboard() {
    const q = (document.getElementById("blackboard-filter")?.value || "").trim().toLowerCase();
    const rows = state.swarm.blackboard.filter(
      (r) =>
        !q ||
        r.key.toLowerCase().includes(q) ||
        r.agent.toLowerCase().includes(q) ||
        r.ns.toLowerCase().includes(q)
    );

    const tbody = document.getElementById("blackboard-tbody");
    tbody.innerHTML = rows.length
      ? rows
          .map(
            (r) => `
          <tr>
            <td class="mono">${escapeHtml(r.key)}</td>
            <td class="mono">${escapeHtml(r.agent)}</td>
            <td><span class="pill pill-muted">${escapeHtml(r.ns)}</span></td>
            <td class="mono">${r.tokens}</td>
            <td class="muted">${escapeHtml(r.updated)}</td>
            <td class="muted">${escapeHtml(r.ttl)}</td>
          </tr>`
          )
          .join("")
      : `<tr><td colspan="6" class="muted">Nenhuma entrada encontrada no blackboard.</td></tr>`;
  }

  /* ---------- View 4: Receitas de Browser ---------- */

  function renderRecipes() {
    const q = (document.getElementById("recipe-filter")?.value || "").trim().toLowerCase();
    const rows = state.recipes.filter(
      (r) =>
        !q ||
        r.name.toLowerCase().includes(q) ||
        r.url_pattern.toLowerCase().includes(q)
    );

    const tbody = document.getElementById("recipes-tbody");
    tbody.innerHTML = rows.length
      ? rows
          .map((r) => {
            const total = r.success_count + r.fail_count;
            const rate = total > 0 ? Math.round((r.success_count / total) * 100) : 0;
            const fillCls = rate >= 90 ? "ok" : rate >= 70 ? "" : "warn";
            return `
            <tr>
              <td><strong class="mono">${escapeHtml(r.name)}</strong></td>
              <td class="mono muted">${escapeHtml(r.url_pattern)}</td>
              <td>
                <div class="rate-cell">
                  <div class="bar-track"><div class="bar-fill ${fillCls}" style="width:${rate}%"></div></div>
                  <span class="mono">${rate}%</span>
                </div>
              </td>
              <td class="mono">${r.success_count} ok / ${r.fail_count} fail</td>
              <td class="mono accent-cyan">${formatTokens(r.tokens_saved || 0)}</td>
              <td class="muted">${escapeHtml(r.last_used_at || "—")}</td>
              <td class="text-right">
                <div class="btn-group" style="justify-content:flex-end;">
                  <button class="btn btn-secondary btn-sm" data-recipe-run="${escapeHtml(r.name)}" type="button">Re-run</button>
                  <button class="btn btn-danger-outline btn-sm" data-recipe-del="${escapeHtml(r.name)}" type="button">Delete</button>
                </div>
              </td>
            </tr>`;
          })
          .join("")
      : `<tr><td colspan="7" class="muted">Nenhuma receita encontrada.</td></tr>`;
  }

  /* ---------- View 5: Modelos Locais ---------- */

  function renderModels() {
    const p = state.probe;
    const hw = p.hardware;
    document.getElementById("probe-summary").textContent = p.summary;

    const simd = [
      hw.avx512 ? "AVX-512" : null,
      hw.avx2 ? "AVX2" : null,
      hw.neon ? "NEON" : null,
    ].filter(Boolean).join(", ") || "Scalar";

    const profileLabel =
      p.profile === "dedicated_gpu"
        ? "DedicatedGpu"
        : p.profile === "mid_range"
          ? "MidRange"
          : "Modest";

    document.getElementById("probe-metrics").innerHTML = `
      <div class="probe-tile"><span>Perfil</span><strong class="accent-cyan">${profileLabel}</strong></div>
      <div class="probe-tile"><span>RAM Livre / Total</span><strong class="mono">${(hw.free_ram_mb / 1024).toFixed(1)} / ${(hw.total_ram_mb / 1024).toFixed(0)} GB</strong></div>
      <div class="probe-tile"><span>CPU / SIMD</span><strong>${hw.cpu_cores} cores · ${simd}</strong></div>
      <div class="probe-tile"><span>GPU / VRAM</span><strong>${hw.gpu_name ? `${escapeHtml(hw.gpu_name)} (${(hw.gpu_vram_free_mb / 1024).toFixed(1)} GB)` : "Nenhuma dedicada"}</strong></div>
    `;

    const tbody = document.getElementById("models-tbody");
    tbody.innerHTML = state.models
      .map((m) => {
        const shaPill =
          m.sha256 === "verified"
            ? `<span class="pill pill-ok">SHA-256 OK · ${escapeHtml(m.hashShort)}</span>`
            : m.sha256 === "mismatch"
              ? `<span class="pill pill-danger">Mismatch</span>`
              : `<span class="pill pill-muted">Pendente</span>`;

        const statePill =
          m.status === "loaded"
            ? `<span class="pill pill-ok">Loaded</span>`
            : m.status === "idle"
              ? `<span class="pill pill-warn">Idle</span>`
              : `<span class="pill pill-muted">Unloaded</span>`;

        const canUnload = m.status !== "unloaded";
        return `
        <tr>
          <td><strong class="mono">${escapeHtml(m.id)}</strong></td>
          <td class="muted">${escapeHtml(m.layer)}</td>
          <td>${shaPill}</td>
          <td class="mono">${m.memoryMb} MB ${escapeHtml(m.device)}</td>
          <td>${statePill}</td>
          <td class="text-right">
            <button class="btn btn-danger-outline btn-sm" data-model-unload="${escapeHtml(m.id)}" ${canUnload ? "" : "disabled style=\"opacity:0.45;cursor:not-allowed;\""} type="button">Unload RAM</button>
          </td>
        </tr>`;
      })
      .join("");
  }

  /* ---------- Event Wiring ---------- */

  function bindEvents() {
    // Sidebar nav
    document.querySelectorAll(".nav-item").forEach((btn) => {
      btn.addEventListener("click", () => setView(btn.dataset.view));
    });

    // Reconnect button
    document.getElementById("btn-reconnect").addEventListener("click", () => {
      toast("Tentando reconectar ao daemon em 127.0.0.1:4200...", "info");
      connectWebSocket();
    });

    // Kill-switch button
    const killBtn = document.getElementById("btn-kill-switch");
    killBtn.addEventListener("click", async () => {
      state.paused = !state.paused;
      updateKillUi();
      renderDashboard();
      syncTray();
      const res = await callIpc("toggle_kill_switch", { paused: state.paused });
      if (res) {
        toast(state.paused ? "Kill-Switch ativado no daemon." : "Guards reativados.", state.paused ? "warn" : "ok");
      } else {
        toast(state.paused ? "Kill-Switch ativado (Demo Mode)." : "Guards reativados (Demo Mode).", state.paused ? "warn" : "ok");
      }
    });

    // Preset selector
    document.querySelectorAll(".preset-btn").forEach((btn) => {
      btn.addEventListener("click", () => selectPreset(btn.dataset.preset));
    });

    // Compile Handoff
    document.getElementById("btn-compile-handoff").addEventListener("click", async () => {
      const res = await callIpc("compile_handoff");
      if (res) {
        toast("Handoff compilado com sucesso pelo daemon.", "ok");
      } else {
        state.telemetry.nstarPct = 92;
        state.telemetry.nstarEtaMin = 42;
        state.telemetry.nstarHistory = [...state.telemetry.nstarHistory.slice(-11), 92];
        renderDashboard();
        syncTray();
        toast("Handoff compilado (Demo Mode) — N* restaurado para 92%.", "ok");
      }
    });

    // ACL add/remove
    document.getElementById("view-workspaces").addEventListener("click", (ev) => {
      const addBtn = ev.target.closest("[data-acl-add]");
      if (addBtn) {
        const key = addBtn.dataset.aclAdd;
        const input = document.querySelector(`[data-acl-input="${key}"]`);
        const val = (input?.value || "").trim();
        if (!val) return;
        if (!state.policy.acl[key].includes(val)) {
          state.policy.acl[key].push(val);
          state.policyDirty = true;
          input.value = "";
          renderPolicy();
        }
        return;
      }

      const delBtn = ev.target.closest("[data-acl-del]");
      if (delBtn) {
        const key = delBtn.dataset.aclDel;
        const idx = Number(delBtn.dataset.idx);
        state.policy.acl[key].splice(idx, 1);
        state.policyDirty = true;
        renderPolicy();
      }
    });

    // Policy toggles
    document.getElementById("policy-toggles").addEventListener("change", (ev) => {
      const input = ev.target;
      if (!input.matches("input[type='checkbox']")) return;
      state.policy[input.dataset.group][input.dataset.key] = input.checked;
      state.policyDirty = true;
      renderPolicy();
      renderDashboard();
    });

    // Budget inputs
    const budgetMap = [
      ["budget-slice", "context_slice_max_tokens"],
      ["budget-handoff", "handoff_max_tokens"],
      ["budget-browser", "browser_snapshot_max_tokens"],
      ["budget-lines", "max_expanded_lines"],
    ];
    budgetMap.forEach(([id, key]) => {
      document.getElementById(id).addEventListener("input", (ev) => {
        const v = Number(ev.target.value);
        if (Number.isFinite(v) && v > 0) {
          state.policy.budgets[key] = Math.round(v);
          state.policyDirty = true;
          renderPolicy();
        }
      });
    });

    // Atomic save policy.toml
    document.getElementById("btn-save-policy").addEventListener("click", async () => {
      const res = await callIpc("save_policy", { policy: state.policy });
      state.policyDirty = false;
      renderPolicy();
      if (res) {
        toast(".pctx/policy.toml salvo atomicamente.", "ok");
      } else {
        toast("Política validada e pronta para salvar atomicamente (Demo Mode).", "ok");
      }
    });

    // Filters
    document.getElementById("blackboard-filter").addEventListener("input", renderBlackboard);
    document.getElementById("recipe-filter").addEventListener("input", renderRecipes);

    // Recipe actions
    document.getElementById("recipes-tbody").addEventListener("click", async (ev) => {
      const runBtn = ev.target.closest("[data-recipe-run]");
      if (runBtn) {
        const name = runBtn.dataset.recipeRun;
        const recipe = state.recipes.find((r) => r.name === name);
        await callIpc("rerun_browser_recipe", { name });
        if (recipe) {
          recipe.success_count += 1;
          recipe.tokens_saved += 1450;
          recipe.last_used_at = "agora";
          renderRecipes();
        }
        toast(`Receita "${name}" re-executada.`, "ok");
        return;
      }

      const delBtn = ev.target.closest("[data-recipe-del]");
      if (delBtn) {
        const name = delBtn.dataset.recipeDel;
        await callIpc("delete_browser_recipe", { name });
        state.recipes = state.recipes.filter((r) => r.name !== name);
        renderRecipes();
        toast(`Receita "${name}" removida.`, "warn");
      }
    });

    // Models actions
    document.getElementById("btn-reprobe").addEventListener("click", async () => {
      const res = await callIpc("probe_hardware");
      if (res && res.hardware) {
        state.probe = res;
        renderModels();
      }
      toast("Diagnóstico pctx probe concluído.", "ok");
    });

    document.getElementById("btn-unload-all").addEventListener("click", async () => {
      await callIpc("unload_local_model", { modelId: null });
      let freed = 0;
      state.models.forEach((m) => {
        if (m.status === "idle") {
          m.status = "unloaded";
          freed += m.memoryMb;
        }
      });
      renderModels();
      toast(freed > 0 ? `RAM liberada: ${freed} MB (modelos Idle).` : "Nenhum modelo Idle para descarregar.", "info");
    });

    document.getElementById("models-tbody").addEventListener("click", async (ev) => {
      const btn = ev.target.closest("[data-model-unload]");
      if (!btn || btn.disabled) return;
      const id = btn.dataset.modelUnload;
      const model = state.models.find((m) => m.id === id);
      if (!model) return;
      await callIpc("unload_local_model", { modelId: id });
      model.status = "unloaded";
      renderModels();
      toast(`Modelo "${id}" descarregado (${model.memoryMb} MB liberados).`, "ok");
    });

    // Resize chart cleanly
    window.addEventListener("resize", () => {
      if (state.activeView === "dashboard") {
        drawNstarChart();
      }
    });

    // Listen to tray kill-switch event emitted from Rust
    if (listen) {
      listen("pctx://kill-switch", (event) => {
        state.paused = Boolean(event.payload?.paused);
        updateKillUi();
        renderDashboard();
        toast(state.paused ? "Kill-Switch ativado pela Bandeja." : "Guards reativados pela Bandeja.", state.paused ? "warn" : "ok");
      }).catch(() => {});
    }
  }

  function updateKillUi() {
    const btn = document.getElementById("btn-kill-switch");
    const label = document.getElementById("kill-label");
    btn.classList.toggle("paused", state.paused);
    label.textContent = state.paused ? "Resume Guards (ON)" : "Pause / Kill-Switch";
  }

  /* ---------- Studio — Director Mode ---------- */

  const studioState = {
    projectDir: "/tmp/pctx-studio-v4-e2e",
    previewUrl: "",
    tier: "RustFallback",
    playing: false,
    playTimer: null,
    shotlist: {
      project: "VoltGrid Demo",
      tier: "hybrid",
      archetype: "Dark-First Precision + Editorial",
      chapters: [
        { id: "hero", title: "Hero Stage", rig: "LayeredStageRig", approved: true },
        { id: "engineering", title: "Engineering Depth", rig: "DepthParallaxRig", approved: false },
        { id: "telemetry", title: "Telemetria ao Vivo", rig: "SceneTransitionRig", approved: false },
      ],
      assets: [
        { id: "hero-keyframe", name: "hero-keyframe.png", path: "assets/hero-keyframe.png", url: "" },
        { id: "vault-cutaway", name: "vault-cutaway.png", path: "assets/vault-cutaway.png", url: "" },
      ],
    },
    config: {
      smoothScroll: { lerp: 0.1, duration: 1.1 },
      filmGrainOpacity: 0.03,
      chapters: [
        { id: "hero", start: 0, end: 0.34, paletteOverride: null, parallax: { bg: -0.18, midground: 0.08, foreground: 0.18, hud: 0 } },
        { id: "engineering", start: 0.34, end: 0.68, paletteOverride: null, parallax: { bg: -0.18, midground: 0.08, foreground: 0.18, hud: 0 } },
        { id: "telemetry", start: 0.68, end: 1.0, paletteOverride: null, parallax: { bg: -0.18, midground: 0.08, foreground: 0.18, hud: 0 } },
      ],
      reducedMotionFallback: true,
    },
    jobs: [],
  };

  function postToDirector(payload) {
    const iframe = document.getElementById("studio-iframe");
    if (!iframe || !iframe.contentWindow) return;
    try {
      iframe.contentWindow.postMessage({ channel: "pctx-studio-director", ...payload }, "*");
    } catch {
      // ignore cross-origin restrictions in offline mode
    }
  }

  function handleStudioJobEvent(ev) {
    const idx = studioState.jobs.findIndex((j) => j.job_id === ev.job_id);
    if (idx >= 0) {
      studioState.jobs[idx] = { ...studioState.jobs[idx], ...ev };
    } else {
      studioState.jobs.unshift(ev);
    }
    studioState.jobs = studioState.jobs.slice(0, 8);
    renderStudioJobs();
  }

  function renderStudioJobs() {
    const badge = document.getElementById("studio-jobs-badge");
    const list = document.getElementById("studio-job-list");
    if (!badge || !list) return;
    const active = studioState.jobs.filter((j) => j.status === "queued" || j.status === "running").length;
    badge.textContent = `${active} job${active === 1 ? "" : "s"} ativo${active === 1 ? "" : "s"}`;
    if (studioState.jobs.length === 0) {
      list.innerHTML = "";
      return;
    }
    list.innerHTML = studioState.jobs
      .map(
        (j) => `
      <div class="studio-chapter-item">
        <div class="studio-chapter-head">
          <span class="mono">${j.kind || "job"} · ${j.job_id}</span>
          <span class="muted">${j.status} (${j.pct ?? 0}% · ${j.stage || ""})</span>
        </div>
        <div class="studio-job-bar"><div class="studio-job-fill" style="width:${Math.max(0, Math.min(100, j.pct || 0))}%"></div></div>
      </div>`
      )
      .join("");
  }

  function renderStudioStoryboard() {
    const chEl = document.getElementById("studio-chapter-list");
    const markersEl = document.getElementById("studio-markers");
    if (chEl) {
      const chapters = studioState.shotlist?.chapters || [];
      chEl.innerHTML = chapters
        .map(
          (ch, idx) => `
        <div class="studio-chapter-item">
          <div class="studio-chapter-head">
            <strong>${ch.title || ch.id}</strong>
            <label style="display:flex;align-items:center;gap:6px;font-size:12px;">
              <input type="checkbox" data-studio-approve="${idx}" ${ch.approved ? "checked" : ""} />
              Aprovado
            </label>
          </div>
          <div class="muted mono" style="font-size:11px;margin-top:4px;">${ch.rig || ""}</div>
        </div>`
        )
        .join("");
    }
    if (markersEl) {
      const cfgChapters = studioState.config?.chapters || [];
      markersEl.innerHTML = cfgChapters
        .map((c) => {
          const left = Math.round((Number(c.start) || 0) * 100);
          return `<span class="studio-marker" style="left:${Math.max(4, Math.min(96, left))}%">${c.id}</span>`;
        })
        .join("");
    }
  }

  function renderStudioAssets() {
    const el = document.getElementById("studio-asset-list");
    if (!el) return;
    const assets = studioState.assets || studioState.shotlist?.assets || [];
    el.innerHTML = assets
      .map((a) => {
        const path = a.path || a.source_path || "";
        const name = a.name || a.id || path;
        const thumb = a.url ? `<img class="studio-thumb" src="http://127.0.0.1:4200${a.url}" alt="${name}" />` : `<div class="studio-thumb"></div>`;
        return `
      <div class="studio-asset-item">
        <div class="studio-asset-row">
          ${thumb}
          <div>
            <div style="font-size:12.5px;font-weight:600;">${name}</div>
            <div class="muted mono" style="font-size:11px;">${path}</div>
          </div>
        </div>
        <div class="studio-asset-actions">
          <button class="btn btn-secondary btn-sm" data-studio-job="cutout" data-studio-input="${path}" type="button">Cutout</button>
          <button class="btn btn-secondary btn-sm" data-studio-job="depth" data-studio-input="${path}" type="button">Depth</button>
          <button class="btn btn-secondary btn-sm" data-studio-job="optimize" data-studio-input="${path}" type="button">Optimize</button>
          <button class="btn btn-secondary btn-sm" data-studio-job="slice-video" data-studio-input="${path}" type="button">Slice Video</button>
        </div>
      </div>`;
      })
      .join("");
  }

  function syncStudioConfigInputs() {
    const g = studioState.config?.filmGrainOpacity ?? 0.03;
    const l = studioState.config?.smoothScroll?.lerp ?? 0.1;
    const p = studioState.config?.chapters?.[0]?.parallax?.foreground ?? 0.18;
    const grainEl = document.getElementById("studio-grain");
    const lerpEl = document.getElementById("studio-lerp");
    const parEl = document.getElementById("studio-parallax");
    if (grainEl) grainEl.value = String(g);
    if (lerpEl) lerpEl.value = String(l);
    if (parEl) parEl.value = String(p);
    document.getElementById("studio-grain-val").textContent = Number(g).toFixed(3);
    document.getElementById("studio-lerp-val").textContent = Number(l).toFixed(2);
    document.getElementById("studio-parallax-val").textContent = Number(p).toFixed(2);
  }

  async function refreshStudioDoctor() {
    const res = await callIpc("studio_doctor");
    const badge = document.getElementById("studio-tier-badge");
    if (!badge) return;
    if (res && res.tier) {
      studioState.tier = res.tier;
      badge.textContent = `Tier: ${res.tier}`;
    } else {
      badge.textContent = "Tier: Demo Mode";
    }
  }

  function initStudio() {
    const dirInput = document.getElementById("studio-project-dir");
    if (!dirInput) return;
    dirInput.value = studioState.projectDir;
    renderStudioStoryboard();
    renderStudioAssets();
    renderStudioJobs();
    syncStudioConfigInputs();
    refreshStudioDoctor();

    document.getElementById("btn-studio-open").addEventListener("click", async () => {
      const dir = dirInput.value.trim();
      if (!dir) return;
      studioState.projectDir = dir;
      const res = await callIpc("studio_open_project", { projectDir: dir });
      if (res && res.ok) {
        if (res.shotlist) studioState.shotlist = res.shotlist;
        if (res.config) studioState.config = res.config;
        studioState.assets = res.assets || [];
        studioState.previewUrl = `http://127.0.0.1:4200${res.preview_url || "/studio-preview/index.html"}`;
        document.getElementById("studio-iframe").src = studioState.previewUrl;
        document.getElementById("studio-preview-meta").textContent = res.project_dir;
        renderStudioStoryboard();
        renderStudioAssets();
        syncStudioConfigInputs();
        toast("Projeto Studio aberto no Director Mode.", "ok");
      } else {
        toast("Daemon offline ou diretório inválido (Demo Mode ativo).", "warn");
      }
    });

    document.getElementById("btn-studio-setup").addEventListener("click", async () => {
      const res = await callIpc("studio_enqueue_job", { job: { kind: "setup", tier: "auto" } });
      if (res && res.job_id) {
        handleStudioJobEvent({ ...res, pct: 0, stage: "queued" });
        toast(`Setup venv enfileirado: ${res.job_id}`, "info");
      } else {
        toast("Modo Demo: setup venv requer daemon online.", "warn");
      }
    });

    document.getElementById("btn-studio-reload").addEventListener("click", () => {
      const iframe = document.getElementById("studio-iframe");
      if (iframe && studioState.previewUrl) iframe.src = `${studioState.previewUrl}?t=${Date.now()}`;
    });

    document.querySelectorAll("[data-studio-vp]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const iframe = document.getElementById("studio-iframe");
        const vp = btn.dataset.studioVp;
        iframe.classList.remove("vp-desktop", "vp-mobile");
        if (vp === "mobile") iframe.classList.add("vp-mobile");
        else iframe.classList.add("vp-desktop");
      });
    });

    const scrubber = document.getElementById("studio-scrubber");
    const pctLabel = document.getElementById("studio-scrubber-pct");
    scrubber.addEventListener("input", () => {
      const pct = Number(scrubber.value) || 0;
      pctLabel.textContent = `${pct.toFixed(0)}%`;
      postToDirector({ type: "set_scroll", progress: pct / 100 });
    });

    const playBtn = document.getElementById("btn-studio-play");
    playBtn.addEventListener("click", () => {
      studioState.playing = !studioState.playing;
      playBtn.textContent = studioState.playing ? "Pause" : "Play";
      postToDirector({ type: "set_paused", paused: !studioState.playing });
      if (studioState.playTimer) {
        clearInterval(studioState.playTimer);
        studioState.playTimer = null;
      }
      if (studioState.playing) {
        studioState.playTimer = setInterval(() => {
          const next = (Number(scrubber.value) + 1) % 101;
          scrubber.value = String(next);
          pctLabel.textContent = `${next}%`;
          postToDirector({ type: "set_scroll", progress: next / 100 });
        }, 120);
      }
    });

    const applyLiveCfg = () => {
      const grain = Number(document.getElementById("studio-grain").value);
      const lerp = Number(document.getElementById("studio-lerp").value);
      const fg = Number(document.getElementById("studio-parallax").value);
      studioState.config.filmGrainOpacity = grain;
      studioState.config.smoothScroll.lerp = lerp;
      (studioState.config.chapters || []).forEach((ch) => {
        if (ch.parallax) ch.parallax.foreground = fg;
      });
      syncStudioConfigInputs();
      postToDirector({ type: "apply_config", config: studioState.config });
    };
    ["studio-grain", "studio-lerp", "studio-parallax"].forEach((id) => {
      document.getElementById(id).addEventListener("input", applyLiveCfg);
    });

    document.getElementById("btn-studio-save-config").addEventListener("click", async () => {
      const res = await callIpc("studio_save_config", {
        projectDir: studioState.projectDir,
        config: studioState.config,
      });
      toast(res && res.ok ? "studio.config.json salvo atomicamente." : "Config atualizada em memória (Demo Mode).", res && res.ok ? "ok" : "warn");
    });

    document.getElementById("studio-chapter-list").addEventListener("change", async (ev) => {
      const idx = ev.target.dataset?.studioApprove;
      if (idx === undefined) return;
      const ch = studioState.shotlist.chapters[Number(idx)];
      if (!ch) return;
      ch.approved = Boolean(ev.target.checked);
      const res = await callIpc("studio_save_shotlist", {
        projectDir: studioState.projectDir,
        shotlist: studioState.shotlist,
      });
      toast(res && res.ok ? `Capítulo "${ch.title}" atualizado em shotlist.json.` : "Aprovação atualizada em Demo Mode.", res && res.ok ? "ok" : "info");
    });

    document.getElementById("studio-asset-list").addEventListener("click", async (ev) => {
      const btn = ev.target.closest("[data-studio-job]");
      if (!btn) return;
      const kind = btn.dataset.studioJob;
      const rel = btn.dataset.studioInput || "";
      const fullInput = rel.startsWith("/") ? rel : `${studioState.projectDir}/${rel}`;
      const job = { kind, input: fullInput };
      if (kind === "cutout") job.output = fullInput.replace(/\.[^.]+$/, "-cutout.png");
      if (kind === "depth") job.output = fullInput.replace(/\.[^.]+$/, "-depth.png");
      if (kind === "optimize") job.out_dir = `${studioState.projectDir}/assets/optimized`;
      if (kind === "slice-video") job.out_dir = `${studioState.projectDir}/assets/sequence`;
      const res = await callIpc("studio_enqueue_job", { job });
      if (res && res.job_id) {
        handleStudioJobEvent({ ...res, pct: 0, stage: "queued" });
        toast(`Job ${kind} iniciado (${res.job_id}).`, "ok");
      } else {
        toast(`Demo Mode: job ${kind} requer daemon online.`, "warn");
      }
    });

    document.getElementById("btn-studio-audit").addEventListener("click", async () => {
      const box = document.getElementById("studio-audit-box");
      box.innerHTML = `<span class="muted">Executando Visual Critic (CDP)...</span>`;
      const targetUrl = studioState.previewUrl || "http://127.0.0.1:4200/studio-preview/index.html";
      const res = await callIpc("studio_run_visual_audit", {
        url: targetUrl,
        outDir: `${studioState.projectDir}/captures`,
      });
      if (res && typeof res.passed === "boolean") {
        box.innerHTML = `<strong>${res.passed ? "PASS" : "ISSUES"}</strong> · ${(res.issues || []).length} issue(s) · ${(res.captures || []).length} captura(s)`;
      } else {
        box.innerHTML = `<span class="muted">Visual Critic requer Chromium CDP ativo ou CLI <code>pctx browser audit-visual</code>.</span>`;
      }
    });
  }

  /* ---------- Bootstrap ---------- */

  function init() {
    bindEvents();
    setupChartTooltip();
    renderDashboard();
    renderPolicy();
    renderSwarm();
    renderRecipes();
    renderModels();
    initStudio();
    updateKillUi();
    syncTray();
    connectWebSocket();
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
})();
