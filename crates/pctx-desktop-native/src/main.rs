#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod charts;
mod theme;

use api::{AppSnapshot, BenchSnapshot};
use charts::{area_line_chart, compare_bars, glass_bar, health_ring};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Vec2};
use std::collections::VecDeque;
use std::process::Child;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};
use theme::{
    glass_button, glass_card, install_theme, paint_aurora_backdrop, pill_tab, status_pill,
    ACCENT_AMBER, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_INDIGO, ACCENT_ROSE, GLASS_BORDER_SOFT,
    GLASS_FILL, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Health,
    Policy,
    Models,
    Swarm,
}

enum WorkerEvent {
    Snapshot(AppSnapshot),
    Feedback(String, bool), // (message, is_error)
    Bench(Result<BenchSnapshot, String>),
}

enum WorkerCmd {
    Refresh,
    SetPreset(String),
    SelectWorkspace(String),
    KillSwitch(bool),
    Handoff,
    PullModel(String),
    UnloadModels,
    RunBench,
    StartDaemon,
}

struct PctxApp {
    tab: Tab,
    snap: AppSnapshot,
    health_history: VecDeque<f32>,
    bench: Option<BenchSnapshot>,
    bench_running: bool,
    new_ws_path: String,
    show_add_ws: bool,
    feedback: Option<(String, bool, Instant)>,
    cmd_tx: Sender<WorkerCmd>,
    evt_rx: Receiver<WorkerEvent>,
    daemon_child: Option<Child>,
}

impl PctxApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_theme(&cc.egui_ctx);

        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let (evt_tx, evt_rx) = mpsc::channel::<WorkerEvent>();

        // Auto-start daemon silently if not already listening
        let daemon_child = if api::daemon_is_online() {
            None
        } else {
            api::spawn_daemon()
        };

        let ctx_clone = cc.egui_ctx.clone();
        thread::spawn(move || {
            // Brief initial wait if daemon was just spawned
            if !api::daemon_is_online() {
                for _ in 0..16 {
                    thread::sleep(Duration::from_millis(200));
                    if api::daemon_is_online() {
                        break;
                    }
                }
            }
            let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
            ctx_clone.request_repaint();

            let mut last_poll = Instant::now();
            loop {
                match cmd_rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(cmd) => {
                        match cmd {
                            WorkerCmd::Refresh => {
                                let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
                            }
                            WorkerCmd::SetPreset(p) => {
                                match api::set_preset(&p) {
                                    Ok(msg) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(msg, false));
                                    }
                                    Err(e) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(e, true));
                                    }
                                }
                                let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
                            }
                            WorkerCmd::SelectWorkspace(path) => {
                                match api::select_workspace(&path) {
                                    Ok(msg) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(msg, false));
                                    }
                                    Err(e) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(e, true));
                                    }
                                }
                                let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
                            }
                            WorkerCmd::KillSwitch(paused) => {
                                match api::toggle_kill_switch(paused) {
                                    Ok(msg) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(msg, false));
                                    }
                                    Err(e) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(e, true));
                                    }
                                }
                                let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
                            }
                            WorkerCmd::Handoff => match api::compile_handoff() {
                                Ok(msg) => {
                                    let _ = evt_tx.send(WorkerEvent::Feedback(msg, false));
                                }
                                Err(e) => {
                                    let _ = evt_tx.send(WorkerEvent::Feedback(e, true));
                                }
                            },
                            WorkerCmd::PullModel(id) => {
                                match api::pull_model(&id) {
                                    Ok(msg) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(msg, false));
                                    }
                                    Err(e) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(e, true));
                                    }
                                }
                                let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
                            }
                            WorkerCmd::UnloadModels => {
                                match api::unload_models() {
                                    Ok(msg) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(msg, false));
                                    }
                                    Err(e) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(e, true));
                                    }
                                }
                                let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
                            }
                            WorkerCmd::RunBench => {
                                let res = api::run_local_bench();
                                let _ = evt_tx.send(WorkerEvent::Bench(res));
                            }
                            WorkerCmd::StartDaemon => {
                                let _ = api::spawn_daemon();
                                for _ in 0..16 {
                                    thread::sleep(Duration::from_millis(200));
                                    if api::daemon_is_online() {
                                        break;
                                    }
                                }
                                let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
                            }
                        }
                        last_poll = Instant::now();
                        ctx_clone.request_repaint();
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if last_poll.elapsed() >= Duration::from_secs(3) {
                            let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
                            last_poll = Instant::now();
                            ctx_clone.request_repaint();
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });

        Self {
            tab: Tab::Health,
            snap: AppSnapshot::default(),
            health_history: VecDeque::with_capacity(32),
            bench: None,
            bench_running: false,
            new_ws_path: String::new(),
            show_add_ws: false,
            feedback: None,
            cmd_tx,
            evt_rx,
            daemon_child,
        }
    }

    fn drain_events(&mut self) {
        while let Ok(evt) = self.evt_rx.try_recv() {
            match evt {
                WorkerEvent::Snapshot(s) => {
                    if s.online {
                        let pct = s.health_score * 100.0;
                        if self.health_history.len() >= 28 {
                            self.health_history.pop_front();
                        }
                        self.health_history.push_back(pct);
                    }
                    self.snap = s;
                }
                WorkerEvent::Feedback(msg, is_err) => {
                    self.feedback = Some((msg, is_err, Instant::now()));
                }
                WorkerEvent::Bench(res) => {
                    self.bench_running = false;
                    match res {
                        Ok(b) => {
                            self.feedback = Some((
                                format!(
                                    "Bench OK: {:.3} ms ({})",
                                    b.avg_embed_ms, b.model
                                ),
                                false,
                                Instant::now(),
                            ));
                            self.bench = Some(b);
                        }
                        Err(e) => {
                            self.feedback = Some((format!("Bench erro: {e}"), true, Instant::now()));
                        }
                    }
                }
            }
        }
        if let Some((_, _, ts)) = &self.feedback {
            if ts.elapsed() >= Duration::from_secs(3) {
                self.feedback = None;
            }
        }
    }

    fn render_topbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // Compact brand
            ui.label(
                RichText::new("◆ pctx")
                    .size(16.0)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.label(RichText::new("v4").size(11.0).strong().color(ACCENT_CYAN));
            ui.add_space(12.0);

            // Liquid Glass segmented tab bar (iOS style)
            egui::Frame::new()
                .fill(GLASS_FILL)
                .stroke(egui::Stroke::new(1.0, GLASS_BORDER_SOFT))
                .corner_radius(CornerRadius::same(16))
                .inner_margin(Margin::same(3))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if pill_tab(ui, "Saúde", self.tab == Tab::Health).clicked() {
                            self.tab = Tab::Health;
                        }
                        if pill_tab(ui, "Política", self.tab == Tab::Policy).clicked() {
                            self.tab = Tab::Policy;
                        }
                        if pill_tab(ui, "Modelos", self.tab == Tab::Models).clicked() {
                            self.tab = Tab::Models;
                        }
                        if pill_tab(ui, "Swarm", self.tab == Tab::Swarm).clicked() {
                            self.tab = Tab::Swarm;
                        }
                    });
                });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.snap.online {
                    status_pill(ui, "Online", ACCENT_EMERALD);
                } else {
                    if glass_button(ui, "Iniciar", Some(ACCENT_AMBER)).clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::StartDaemon);
                    }
                    status_pill(ui, "Offline", ACCENT_AMBER);
                }

                // Workspace selector
                let current_name = self
                    .snap
                    .workspaces
                    .iter()
                    .find(|w| w.path == self.snap.workspace)
                    .map(|w| w.name.clone())
                    .unwrap_or_else(|| {
                        if self.snap.workspace.is_empty() {
                            "workspace".to_string()
                        } else {
                            self.snap.workspace.clone()
                        }
                    });

                if glass_button(ui, "+", None).clicked() {
                    self.show_add_ws = !self.show_add_ws;
                }
                egui::ComboBox::from_id_salt("ws_combo")
                    .selected_text(RichText::new(current_name).size(12.0))
                    .width(135.0)
                    .show_ui(ui, |ui| {
                        for w in &self.snap.workspaces {
                            let selected = w.path == self.snap.workspace;
                            if ui.selectable_label(selected, &w.name).clicked() {
                                let _ = self
                                    .cmd_tx
                                    .send(WorkerCmd::SelectWorkspace(w.path.clone()));
                            }
                        }
                    });
            });
        });

        if self.show_add_ws {
            ui.add_space(6.0);
            glass_card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Pasta:").size(12.0).color(TEXT_SECONDARY));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_ws_path)
                            .hint_text(r"C:\caminho\do\projeto")
                            .desired_width(420.0),
                    );
                    if glass_button(ui, "Usar", Some(ACCENT_EMERALD)).clicked()
                        && !self.new_ws_path.trim().is_empty()
                    {
                        let p = self.new_ws_path.trim().to_string();
                        self.new_ws_path.clear();
                        self.show_add_ws = false;
                        let _ = self.cmd_tx.send(WorkerCmd::SelectWorkspace(p));
                    }
                    if glass_button(ui, "Fechar", None).clicked() {
                        self.show_add_ws = false;
                    }
                });
            });
        }
    }

    fn render_health_tab(&mut self, ui: &mut egui::Ui) {
        let s = &self.snap;
        let health_pct = (s.health_score * 100.0).round() as u32;
        let ring_color = if !s.online {
            ACCENT_AMBER
        } else if health_pct >= 70 {
            ACCENT_EMERALD
        } else if health_pct >= 55 {
            ACCENT_AMBER
        } else {
            ACCENT_ROSE
        };

        // Top row: Apple Health Ring + Real-time 2D curve
        ui.columns(2, |cols| {
            glass_card(&mut cols[0], |ui| {
                ui.horizontal(|ui| {
                    let center = if s.online {
                        format!("{health_pct}%")
                    } else {
                        "—".to_string()
                    };
                    let sub = if s.online {
                        format!("N* {}", s.n_star)
                    } else {
                        "offline".to_string()
                    };
                    health_ring(ui, 138.0, if s.online { s.health_score } else { 0.0 }, &center, &sub, ring_color);
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Saúde da Sessão").size(14.0).strong());
                        ui.label(
                            RichText::new(if s.online {
                                format!("Turno {} · {} ótimos restantes", s.current_turn, s.remaining_turns)
                            } else {
                                "Aguardando conexão com daemon".to_string()
                            })
                            .size(11.5)
                            .color(TEXT_SECONDARY),
                        );
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Economia:").size(11.5).color(TEXT_MUTED));
                            ui.label(
                                RichText::new(format!("{:.1}%", s.tokens_saved_pct))
                                    .size(13.0)
                                    .strong()
                                    .color(ACCENT_EMERALD),
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Execuções:").size(11.5).color(TEXT_MUTED));
                            ui.label(RichText::new(format!("{}", s.runs_count)).size(12.5).strong());
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Ação:").size(11.5).color(TEXT_MUTED));
                            ui.label(
                                RichText::new(if s.online { &s.action_label } else { "—" })
                                    .size(12.0)
                                    .color(ACCENT_CYAN),
                            );
                        });
                    });
                });
            });

            glass_card(&mut cols[1], |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Histórico N* (tempo real)").size(13.5).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new("3s/amostra").size(10.5).color(TEXT_MUTED));
                    });
                });
                let vals: Vec<f32> = self.health_history.iter().copied().collect();
                area_line_chart(ui, &vals, 112.0, ACCENT_CYAN, "%");
            });
        });

        ui.add_space(4.0);

        // Middle row: Segmented Presets + Quick Actions
        glass_card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Preset de Política").size(13.5).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let kill_label = if s.paused { "Retomar Guards" } else { "Pausar Guards" };
                    let kill_col = if s.paused { ACCENT_EMERALD } else { ACCENT_ROSE };
                    if glass_button(ui, kill_label, Some(kill_col)).clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::KillSwitch(!s.paused));
                    }
                    if glass_button(ui, "Handoff", Some(ACCENT_CYAN)).clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::Handoff);
                    }
                    if glass_button(ui, "Atualizar", None).clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::Refresh);
                    }
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for (id, label, desc) in [
                    ("observe", "Observe", "Só telemetria"),
                    ("balanced", "Balanced", "Log fold + secrets"),
                    ("economy", "Economy", "AST + guards"),
                    ("fortress", "Fortress", "Máxima proteção"),
                ] {
                    let active = s.preset.eq_ignore_ascii_case(id);
                    let fill = if active {
                        Color32::from_rgba_premultiplied(56, 210, 245, 42)
                    } else {
                        GLASS_FILL
                    };
                    let stroke = if active {
                        egui::Stroke::new(1.2, ACCENT_CYAN)
                    } else {
                        egui::Stroke::new(1.0, GLASS_BORDER_SOFT)
                    };
                    let resp = egui::Frame::new()
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_min_width(175.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(label).size(13.0).strong());
                                ui.label(RichText::new(desc).size(11.0).color(TEXT_SECONDARY));
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if resp.clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::SetPreset(id.to_string()));
                    }
                }
            });
        });

        ui.add_space(4.0);

        // Bottom row: Compact 2D risk gauges
        glass_card(ui, |ui| {
            ui.label(RichText::new("Sinais de Degradação").size(13.0).strong());
            ui.columns(3, |cols| {
                glass_bar(
                    &mut cols[0],
                    "Saturação (p_tok)",
                    &format!("{:.3}%", s.p_tok * 100.0),
                    s.p_tok.max(0.01),
                    ACCENT_CYAN,
                );
                glass_bar(
                    &mut cols[1],
                    "Risco (risk_h)",
                    &format!("{:.4}%", s.risk_h * 100.0),
                    s.risk_h.max(0.01),
                    ACCENT_EMERALD,
                );
                glass_bar(
                    &mut cols[2],
                    "Drift (d_drift)",
                    &format!("{:.3}", s.d_drift),
                    s.d_drift.max(0.01),
                    ACCENT_INDIGO,
                );
            });
        });
    }

    fn render_policy_tab(&mut self, ui: &mut egui::Ui) {
        let p = &self.snap.policy;
        glass_card(ui, |ui| {
            ui.label(RichText::new("Política Ativa (.pctx/policy.toml)").size(14.0).strong());
            ui.label(
                RichText::new(format!("Workspace: {}", self.snap.workspace))
                    .monospace()
                    .size(11.5)
                    .color(TEXT_SECONDARY),
            );
            ui.add_space(6.0);
            ui.columns(2, |cols| {
                cols[0].label(RichText::new("Guards").size(12.5).strong().color(ACCENT_CYAN));
                if let Some(obj) = p["guards"].as_object() {
                    for (k, v) in obj {
                        let on = v.as_bool().unwrap_or(false);
                        cols[0].horizontal(|ui| {
                            let c = if on { ACCENT_EMERALD } else { TEXT_MUTED };
                            ui.label(RichText::new(if on { "●" } else { "○" }).color(c));
                            ui.label(RichText::new(k).monospace().size(12.0));
                        });
                    }
                }
                cols[1].label(RichText::new("Isolamento").size(12.5).strong().color(ACCENT_EMERALD));
                if let Some(obj) = p["isolation"].as_object() {
                    for (k, v) in obj {
                        let on = v.as_bool().unwrap_or(false);
                        cols[1].horizontal(|ui| {
                            let c = if on { ACCENT_EMERALD } else { TEXT_MUTED };
                            ui.label(RichText::new(if on { "●" } else { "○" }).color(c));
                            ui.label(RichText::new(k).monospace().size(12.0));
                        });
                    }
                }
            });
        });

        glass_card(ui, |ui| {
            ui.label(RichText::new("JSON Canônico").size(13.0).strong());
            let pretty = serde_json::to_string_pretty(p).unwrap_or_else(|_| "{}".to_string());
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                ui.label(RichText::new(pretty).monospace().size(11.0).color(TEXT_SECONDARY));
            });
        });
    }

    fn render_models_tab(&mut self, ui: &mut egui::Ui) {
        ui.columns(2, |cols| {
            glass_card(&mut cols[0], |ui| {
                ui.label(RichText::new("Hardware Nativo").size(14.0).strong());
                if let Some(p) = &self.snap.probe {
                    let used_mb = p.total_ram_mb.saturating_sub(p.free_ram_mb);
                    let ram_ratio = if p.total_ram_mb > 0 {
                        used_mb as f32 / p.total_ram_mb as f32
                    } else {
                        0.0
                    };
                    let simd = [
                        p.avx2.then_some("AVX2"),
                        p.avx512.then_some("AVX-512"),
                        p.neon.then_some("NEON"),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(", ");

                    ui.label(
                        RichText::new(format!("Perfil: {} · {} cores · {}", p.profile, p.cpu_cores, simd))
                            .size(12.0)
                            .color(ACCENT_CYAN),
                    );
                    ui.label(RichText::new(format!("GPU: {}", p.gpu_name)).size(11.5).color(TEXT_SECONDARY));
                    ui.add_space(6.0);
                    glass_bar(
                        ui,
                        "RAM em uso",
                        &format!("{:.1} / {:.1} GB", used_mb as f32 / 1024.0, p.total_ram_mb as f32 / 1024.0),
                        ram_ratio,
                        ACCENT_INDIGO,
                    );
                    if p.gpu_vram_total_mb > 0 {
                        ui.add_space(4.0);
                        glass_bar(
                            ui,
                            "VRAM reportada",
                            &format!("{:.1} GB", p.gpu_vram_total_mb as f32 / 1024.0),
                            0.45,
                            ACCENT_CYAN,
                        );
                    }
                } else {
                    ui.label(RichText::new("Sem dados do probe.").color(TEXT_MUTED));
                }
            });

            glass_card(&mut cols[1], |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Bench 2D (Model2Vec)").size(14.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let lbl = if self.bench_running { "Rodando..." } else { "Rodar Bench" };
                        if glass_button(ui, lbl, Some(ACCENT_EMERALD)).clicked() && !self.bench_running {
                            self.bench_running = true;
                            let _ = self.cmd_tx.send(WorkerCmd::RunBench);
                        }
                    });
                });
                if let Some(b) = &self.bench {
                    ui.label(
                        RichText::new(format!(
                            "{} · {:.3} ms/embed · p95 {:.3} ms · {:.1} MB RAM",
                            b.backend, b.avg_embed_ms, b.p95_embed_ms, b.estimated_ram_mb
                        ))
                        .monospace()
                        .size(11.0)
                        .color(ACCENT_CYAN),
                    );
                    ui.add_space(6.0);
                    compare_bars(
                        ui,
                        "Cosseno similar",
                        b.sample_cosine_similar_vs_unrelated.0,
                        "Cosseno diferente",
                        b.sample_cosine_similar_vs_unrelated.1,
                    );
                } else {
                    ui.label(
                        RichText::new("Clique em \"Rodar Bench\" para medir latência real e separação semântica em 2D.")
                            .size(11.5)
                            .color(TEXT_MUTED),
                    );
                }
            });
        });

        ui.add_space(4.0);

        glass_card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Modelos do Catálogo").size(13.5).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if glass_button(ui, "Unload RAM", Some(ACCENT_ROSE)).clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::UnloadModels);
                    }
                });
            });
            if self.snap.models.is_empty() {
                ui.label(RichText::new("Nenhum modelo retornado.").color(TEXT_MUTED));
            } else {
                for m in &self.snap.models {
                    ui.horizontal(|ui| {
                        let col = if m.state == "installed" { ACCENT_EMERALD } else { TEXT_MUTED };
                        ui.label(RichText::new("●").color(col));
                        ui.label(RichText::new(&m.id).monospace().size(12.0));
                        let mb = if m.bytes > 0 {
                            format!("{:.1} MB", m.bytes as f64 / (1024.0 * 1024.0))
                        } else {
                            "—".to_string()
                        };
                        ui.label(RichText::new(mb).monospace().size(11.0).color(TEXT_SECONDARY));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if m.state == "installed" {
                                ui.label(RichText::new("SHA-256 OK").size(11.0).color(ACCENT_EMERALD));
                            } else if glass_button(ui, "Baixar", Some(ACCENT_CYAN)).clicked() {
                                let _ = self.cmd_tx.send(WorkerCmd::PullModel(m.id.clone()));
                            }
                        });
                    });
                }
            }
            if let Some(rt) = &self.snap.runtime {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "Runtime: {} · backend={} · calls={} · TTL={}s",
                        rt.state, rt.backend, rt.calls, rt.idle_ttl_secs
                    ))
                    .monospace()
                    .size(10.5)
                    .color(TEXT_MUTED),
                );
            }
        });
    }

    fn render_swarm_tab(&mut self, ui: &mut egui::Ui) {
        ui.columns(2, |cols| {
            glass_card(&mut cols[0], |ui| {
                ui.label(RichText::new("Sessões Swarm").size(14.0).strong());
                if self.snap.swarm_sessions.is_empty() {
                    ui.label(
                        RichText::new("Nenhuma sessão Swarm ativa neste workspace.")
                            .size(12.0)
                            .color(TEXT_MUTED),
                    );
                } else {
                    for s in &self.snap.swarm_sessions {
                        ui.label(RichText::new(s.to_string()).monospace().size(11.0));
                    }
                }
            });
            glass_card(&mut cols[1], |ui| {
                ui.label(RichText::new("Receitas de Browser").size(14.0).strong());
                if self.snap.recipes.is_empty() {
                    ui.label(
                        RichText::new("Nenhuma receita salva neste workspace.")
                            .size(12.0)
                            .color(TEXT_MUTED),
                    );
                } else {
                    for r in &self.snap.recipes {
                        let name = r["name"].as_str().unwrap_or("receita");
                        ui.label(RichText::new(format!("• {name}")).monospace().size(12.0));
                    }
                }
            });
        });
    }
}

impl eframe::App for PctxApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let full_rect = ui.max_rect();
                paint_aurora_backdrop(ui, full_rect);

                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(full_rect.shrink(16.0)), |ui| {
                    self.render_topbar(ui);
                    ui.add_space(10.0);

                    egui::ScrollArea::vertical().show(ui, |ui| match self.tab {
                        Tab::Health => self.render_health_tab(ui),
                        Tab::Policy => self.render_policy_tab(ui),
                        Tab::Models => self.render_models_tab(ui),
                        Tab::Swarm => self.render_swarm_tab(ui),
                    });

                    // Discrete single-line footer feedback (never stacks/spams)
                    if let Some((msg, is_err, _)) = &self.feedback {
                        ui.add_space(6.0);
                        let col = if *is_err { ACCENT_ROSE } else { ACCENT_EMERALD };
                        status_pill(ui, msg, col);
                    }
                });
            });
    }
}

impl Drop for PctxApp {
    fn drop(&mut self) {
        if let Some(mut child) = self.daemon_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn load_window_icon() -> egui::IconData {
    let rgba = include_bytes!("../assets/icon_64.rgba").to_vec();
    egui::IconData {
        rgba,
        width: 64,
        height: 64,
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(Vec2::new(960.0, 620.0))
            .with_min_inner_size(Vec2::new(820.0, 520.0))
            .with_icon(load_window_icon())
            .with_title("pctx v4 Control Center"),
        ..Default::default()
    };
    eframe::run_native(
        "pctx v4 Control Center",
        options,
        Box::new(|cc| Ok(Box::new(PctxApp::new(cc)))),
    )
}
