#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod charts;
mod theme;

use api::{AppSnapshot, BenchSnapshot};
use charts::{area_line_chart, compare_bars, glass_bar, health_ring};
use eframe::egui::{self, CornerRadius, Margin, RichText, Sense, Stroke, Vec2};
use std::collections::VecDeque;
use std::process::Child;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};
use theme::{
    brand_badge, glass_button, glass_card, glass_panel, install_theme, paint_ambient_backdrop,
    rgba, seg_tab, status_pill, Palette, ACCENT_AMBER, ACCENT_BLUE, ACCENT_CYAN, ACCENT_EMERALD,
    ACCENT_INDIGO, ACCENT_ROSE, ACCENT_RUST,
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
    Feedback(String, bool),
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
    dark_mode: bool,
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
        let dark_mode = true;
        let pal = Palette::dark();
        install_theme(&cc.egui_ctx, &pal);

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
                                let msg = api::set_preset(&p);
                                match msg {
                                    Ok(m) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(m, false));
                                    }
                                    Err(e) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(e, true));
                                    }
                                }
                                let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
                            }
                            WorkerCmd::SelectWorkspace(path) => {
                                match api::select_workspace(&path) {
                                    Ok(m) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(m, false));
                                    }
                                    Err(e) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(e, true));
                                    }
                                }
                                let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
                            }
                            WorkerCmd::KillSwitch(paused) => {
                                match api::toggle_kill_switch(paused) {
                                    Ok(m) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(m, false));
                                    }
                                    Err(e) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(e, true));
                                    }
                                }
                                let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
                            }
                            WorkerCmd::Handoff => match api::compile_handoff() {
                                Ok(m) => {
                                    let _ = evt_tx.send(WorkerEvent::Feedback(m, false));
                                }
                                Err(e) => {
                                    let _ = evt_tx.send(WorkerEvent::Feedback(e, true));
                                }
                            },
                            WorkerCmd::PullModel(id) => {
                                match api::pull_model(&id) {
                                    Ok(m) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(m, false));
                                    }
                                    Err(e) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(e, true));
                                    }
                                }
                                let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
                            }
                            WorkerCmd::UnloadModels => {
                                match api::unload_models() {
                                    Ok(m) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(m, false));
                                    }
                                    Err(e) => {
                                        let _ = evt_tx.send(WorkerEvent::Feedback(e, true));
                                    }
                                }
                                let _ = evt_tx.send(WorkerEvent::Snapshot(api::fetch_snapshot()));
                            }
                            WorkerCmd::RunBench => {
                                let _ = evt_tx.send(WorkerEvent::Bench(api::run_local_bench()));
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
            dark_mode,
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

    fn palette(&self) -> Palette {
        if self.dark_mode {
            Palette::dark()
        } else {
            Palette::light()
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
                                format!("Bench OK: {:.3} ms ({})", b.avg_embed_ms, b.model),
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

    fn render_topbar(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, pal: &Palette) {
        glass_panel(ui, pal, 18, Margin::symmetric(14, 9), |ui| {
            ui.horizontal(|ui| {
                // Brand badge matching Rust-orange Liquid Glass icon
                brand_badge(ui, 28.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(
                            RichText::new("pctx")
                                .size(14.5)
                                .strong()
                                .color(pal.text_primary),
                        );
                        ui.label(RichText::new("v4").size(10.5).strong().color(ACCENT_RUST));
                    });
                    ui.label(
                        RichText::new("Control Center")
                            .size(9.8)
                            .color(pal.text_muted),
                    );
                });

                ui.add_space(10.0);

                // Segmented navigation (LanAPP style)
                egui::Frame::new()
                    .fill(pal.glass_subtle)
                    .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                    .corner_radius(CornerRadius::same(13))
                    .inner_margin(Margin::same(3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            if seg_tab(ui, "Saúde", self.tab == Tab::Health, pal).clicked() {
                                self.tab = Tab::Health;
                            }
                            if seg_tab(ui, "Política", self.tab == Tab::Policy, pal).clicked() {
                                self.tab = Tab::Policy;
                            }
                            if seg_tab(ui, "Modelos", self.tab == Tab::Models, pal).clicked() {
                                self.tab = Tab::Models;
                            }
                            if seg_tab(ui, "Swarm", self.tab == Tab::Swarm, pal).clicked() {
                                self.tab = Tab::Swarm;
                            }
                        });
                    });

                // Right actions
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    if self.snap.online {
                        status_pill(ui, "Online", ACCENT_EMERALD, pal);
                    } else {
                        if glass_button(ui, "Iniciar", Some(ACCENT_AMBER), pal).clicked() {
                            let _ = self.cmd_tx.send(WorkerCmd::StartDaemon);
                        }
                        status_pill(ui, "Offline", ACCENT_AMBER, pal);
                    }

                    // Theme toggle (Dark / Light)
                    let theme_lbl = if self.dark_mode { "Claro" } else { "Escuro" };
                    if glass_button(ui, theme_lbl, None, pal).clicked() {
                        self.dark_mode = !self.dark_mode;
                        let new_pal = self.palette();
                        install_theme(ctx, &new_pal);
                    }

                    // Add workspace button
                    if glass_button(ui, "+", None, pal).clicked() {
                        self.show_add_ws = !self.show_add_ws;
                    }

                    // Workspace selector dropdown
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
                                short_folder_name(&self.snap.workspace)
                            }
                        });

                    egui::ComboBox::from_id_salt("ws_combo")
                        .selected_text(RichText::new(current_name).size(11.6).color(pal.text_primary))
                        .width(126.0)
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
        });

        if self.show_add_ws {
            ui.add_space(6.0);
            glass_card(ui, pal, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Pasta do projeto:")
                            .size(12.0)
                            .color(pal.text_secondary),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_ws_path)
                            .hint_text(r"C:\caminho\do\projeto")
                            .desired_width(440.0),
                    );
                    if glass_button(ui, "Usar", Some(ACCENT_EMERALD), pal).clicked()
                        && !self.new_ws_path.trim().is_empty()
                    {
                        let p = self.new_ws_path.trim().to_string();
                        self.new_ws_path.clear();
                        self.show_add_ws = false;
                        let _ = self.cmd_tx.send(WorkerCmd::SelectWorkspace(p));
                    }
                    if glass_button(ui, "Fechar", None, pal).clicked() {
                        self.show_add_ws = false;
                    }
                });
            });
        }
    }

    fn render_health_tab(&mut self, ui: &mut egui::Ui, pal: &Palette) {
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

        // Top row: Health ring + real-time 2D curve
        ui.columns(2, |cols| {
            glass_card(&mut cols[0], pal, |ui| {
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
                    health_ring(
                        ui,
                        136.0,
                        if s.online { s.health_score } else { 0.0 },
                        &center,
                        &sub,
                        ring_color,
                        pal,
                    );
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 5.0;
                        ui.label(
                            RichText::new("Saúde da Sessão")
                                .size(14.0)
                                .strong()
                                .color(pal.text_primary),
                        );
                        ui.label(
                            RichText::new(if s.online {
                                format!(
                                    "Turno {} · {} ótimos restantes",
                                    s.current_turn, s.remaining_turns
                                )
                            } else {
                                "Aguardando conexão com daemon".to_string()
                            })
                            .size(11.4)
                            .color(pal.text_secondary),
                        );
                        ui.add_space(4.0);
                        metric_row(
                            ui,
                            "Economia",
                            &format!("{:.1}%", s.tokens_saved_pct),
                            ACCENT_EMERALD,
                            pal,
                        );
                        metric_row(
                            ui,
                            "Execuções",
                            &format!("{}", s.runs_count),
                            pal.text_primary,
                            pal,
                        );
                        metric_row(
                            ui,
                            "Recomendação",
                            if s.online { &s.action_label } else { "—" },
                            ACCENT_CYAN,
                            pal,
                        );
                    });
                });
            });

            glass_card(&mut cols[1], pal, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Histórico N* (tempo real)")
                            .size(13.5)
                            .strong()
                            .color(pal.text_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new("3s / amostra")
                                .size(10.5)
                                .color(pal.text_muted),
                        );
                    });
                });
                let vals: Vec<f32> = self.health_history.iter().copied().collect();
                area_line_chart(ui, &vals, 108.0, ACCENT_BLUE, "%", pal);
            });
        });

        // Middle row: Policy preset selector + quick controls
        glass_card(ui, pal, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Preset de Política")
                        .size(13.5)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let kill_label = if s.paused {
                        "Retomar Guards"
                    } else {
                        "Pausar Guards"
                    };
                    let kill_col = if s.paused {
                        ACCENT_EMERALD
                    } else {
                        ACCENT_ROSE
                    };
                    if glass_button(ui, kill_label, Some(kill_col), pal).clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::KillSwitch(!s.paused));
                    }
                    if glass_button(ui, "Handoff", Some(ACCENT_RUST), pal).clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::Handoff);
                    }
                    if glass_button(ui, "Atualizar", None, pal).clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::Refresh);
                    }
                });
            });
            ui.add_space(2.0);
            ui.columns(4, |cols| {
                let presets = [
                    ("observe", "Observe", "Só telemetria, zero bloqueios"),
                    ("balanced", "Balanced", "Log fold + secrets"),
                    ("economy", "Economy", "AST outline + guards"),
                    ("fortress", "Fortress", "Máxima proteção"),
                ];
                for (i, (id, label, desc)) in presets.iter().enumerate() {
                    let active = s.preset.eq_ignore_ascii_case(id);
                    let fill = if active {
                        rgba(ACCENT_RUST.r(), ACCENT_RUST.g(), ACCENT_RUST.b(), if pal.dark { 38 } else { 24 })
                    } else {
                        pal.glass_subtle
                    };
                    let stroke = if active {
                        Stroke::new(1.2_f32, ACCENT_RUST)
                    } else {
                        Stroke::new(1.0_f32, pal.border_subtle)
                    };
                    let resp = egui::Frame::new()
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(13))
                        .inner_margin(Margin::symmetric(12, 10))
                        .show(&mut cols[i], |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(*label)
                                            .size(12.8)
                                            .strong()
                                            .color(pal.text_primary),
                                    );
                                    if active {
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new("●")
                                                        .size(9.0)
                                                        .color(ACCENT_RUST),
                                                );
                                            },
                                        );
                                    }
                                });
                                ui.label(
                                    RichText::new(*desc)
                                        .size(10.8)
                                        .color(pal.text_secondary),
                                );
                            });
                        })
                        .response
                        .interact(Sense::click());
                    if resp.clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::SetPreset((*id).to_string()));
                    }
                }
            });
        });

        // Bottom row: Degradation signals + traffic ratio
        ui.columns(2, |cols| {
            glass_card(&mut cols[0], pal, |ui| {
                ui.label(
                    RichText::new("Sinais de Degradação")
                        .size(13.0)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.add_space(2.0);
                glass_bar(
                    ui,
                    "Saturação (p_tok)",
                    &format!("{:.3}%", s.p_tok * 100.0),
                    s.p_tok,
                    ACCENT_CYAN,
                    pal,
                );
                glass_bar(
                    ui,
                    "Risco (risk_h)",
                    &format!("{:.4}%", s.risk_h * 100.0),
                    s.risk_h,
                    ACCENT_EMERALD,
                    pal,
                );
                glass_bar(
                    ui,
                    "Drift (d_drift)",
                    &format!("{:.3}", s.d_drift),
                    s.d_drift,
                    ACCENT_INDIGO,
                    pal,
                );
            });

            glass_card(&mut cols[1], pal, |ui| {
                ui.label(
                    RichText::new("Compressão & Contexto")
                        .size(13.0)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.add_space(2.0);
                let saved_bytes = s.total_repo_bytes.saturating_sub(s.total_sent_bytes);
                let saved_ratio = if s.total_repo_bytes > 0 {
                    saved_bytes as f32 / s.total_repo_bytes as f32
                } else {
                    0.0
                };
                glass_bar(
                    ui,
                    "Economizado",
                    &fmt_bytes(saved_bytes),
                    saved_ratio,
                    ACCENT_EMERALD,
                    pal,
                );
                let sent_ratio = if s.total_repo_bytes > 0 {
                    s.total_sent_bytes as f32 / s.total_repo_bytes as f32
                } else {
                    0.0
                };
                glass_bar(
                    ui,
                    "Enviado",
                    &fmt_bytes(s.total_sent_bytes),
                    sent_ratio,
                    ACCENT_RUST,
                    pal,
                );
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Total repo:").size(11.0).color(pal.text_muted));
                    ui.label(
                        RichText::new(fmt_bytes(s.total_repo_bytes))
                            .monospace()
                            .size(11.0)
                            .color(pal.text_secondary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(if s.paused {
                                "Guards pausados"
                            } else {
                                "Guards ativos"
                            })
                            .size(11.0)
                            .color(if s.paused { ACCENT_ROSE } else { ACCENT_EMERALD }),
                        );
                    });
                });
            });
        });
    }

    fn render_policy_tab(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let p = &self.snap.policy;
        glass_card(ui, pal, |ui| {
            ui.label(
                RichText::new("Política Ativa (.pctx/policy.toml)")
                    .size(14.0)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.label(
                RichText::new(format!("Workspace: {}", self.snap.workspace))
                    .monospace()
                    .size(11.2)
                    .color(pal.text_secondary),
            );
            ui.add_space(6.0);
            ui.columns(2, |cols| {
                cols[0].label(
                    RichText::new("Guards")
                        .size(12.5)
                        .strong()
                        .color(ACCENT_RUST),
                );
                if let Some(obj) = p["guards"].as_object() {
                    for (k, v) in obj {
                        let on = v.as_bool().unwrap_or(false);
                        cols[0].horizontal(|ui| {
                            let c = if on { ACCENT_EMERALD } else { pal.text_muted };
                            ui.label(RichText::new(if on { "●" } else { "○" }).color(c));
                            ui.label(
                                RichText::new(k)
                                    .monospace()
                                    .size(11.8)
                                    .color(pal.text_primary),
                            );
                        });
                    }
                } else {
                    cols[0].label(RichText::new("Sem dados").color(pal.text_muted));
                }

                cols[1].label(
                    RichText::new("Isolamento")
                        .size(12.5)
                        .strong()
                        .color(ACCENT_EMERALD),
                );
                if let Some(obj) = p["isolation"].as_object() {
                    for (k, v) in obj {
                        let on = v.as_bool().unwrap_or(false);
                        cols[1].horizontal(|ui| {
                            let c = if on { ACCENT_EMERALD } else { pal.text_muted };
                            ui.label(RichText::new(if on { "●" } else { "○" }).color(c));
                            ui.label(
                                RichText::new(k)
                                    .monospace()
                                    .size(11.8)
                                    .color(pal.text_primary),
                            );
                        });
                    }
                } else {
                    cols[1].label(RichText::new("Sem dados").color(pal.text_muted));
                }
            });
        });

        glass_card(ui, pal, |ui| {
            ui.label(
                RichText::new("JSON Canônico")
                    .size(13.0)
                    .strong()
                    .color(pal.text_primary),
            );
            let pretty = serde_json::to_string_pretty(p).unwrap_or_else(|_| "{}".to_string());
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(pretty)
                            .monospace()
                            .size(10.8)
                            .color(pal.text_secondary),
                    );
                });
        });
    }

    fn render_models_tab(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.columns(2, |cols| {
            glass_card(&mut cols[0], pal, |ui| {
                ui.label(
                    RichText::new("Hardware Nativo")
                        .size(14.0)
                        .strong()
                        .color(pal.text_primary),
                );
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
                        RichText::new(format!(
                            "Perfil: {} · {} cores · {}",
                            p.profile, p.cpu_cores, simd
                        ))
                        .size(11.8)
                        .color(ACCENT_RUST),
                    );
                    ui.label(
                        RichText::new(format!("GPU: {}", p.gpu_name))
                            .size(11.4)
                            .color(pal.text_secondary),
                    );
                    ui.add_space(4.0);
                    glass_bar(
                        ui,
                        "RAM em uso",
                        &format!(
                            "{:.1} / {:.1} GB",
                            used_mb as f32 / 1024.0,
                            p.total_ram_mb as f32 / 1024.0
                        ),
                        ram_ratio,
                        ACCENT_INDIGO,
                        pal,
                    );
                    if p.gpu_vram_total_mb > 0 {
                        glass_bar(
                            ui,
                            "VRAM dedicada",
                            &format!("{:.1} GB", p.gpu_vram_total_mb as f32 / 1024.0),
                            0.5,
                            ACCENT_CYAN,
                            pal,
                        );
                    }
                } else {
                    ui.label(RichText::new("Sem dados do probe.").color(pal.text_muted));
                }
            });

            glass_card(&mut cols[1], pal, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Bench 2D (Model2Vec)")
                            .size(14.0)
                            .strong()
                            .color(pal.text_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let lbl = if self.bench_running {
                            "Rodando..."
                        } else {
                            "Rodar Bench"
                        };
                        if glass_button(ui, lbl, Some(ACCENT_EMERALD), pal).clicked()
                            && !self.bench_running
                        {
                            self.bench_running = true;
                            let _ = self.cmd_tx.send(WorkerCmd::RunBench);
                        }
                    });
                });
                if let Some(b) = &self.bench {
                    ui.label(
                        RichText::new(format!(
                            "{} · {:.3} ms/embed · p95 {:.3} ms · {:.1} MB",
                            b.backend, b.avg_embed_ms, b.p95_embed_ms, b.estimated_ram_mb
                        ))
                        .monospace()
                        .size(10.8)
                        .color(ACCENT_CYAN),
                    );
                    ui.add_space(4.0);
                    compare_bars(
                        ui,
                        "Cosseno similar",
                        b.sample_cosine_similar_vs_unrelated.0,
                        "Cosseno diferente",
                        b.sample_cosine_similar_vs_unrelated.1,
                        pal,
                    );
                } else {
                    ui.label(
                        RichText::new(
                            "Clique em \"Rodar Bench\" para medir latência real e separação semântica em 2D.",
                        )
                        .size(11.4)
                        .color(pal.text_muted),
                    );
                }
            });
        });

        glass_card(ui, pal, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Modelos do Catálogo")
                        .size(13.5)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if glass_button(ui, "Unload RAM", Some(ACCENT_ROSE), pal).clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::UnloadModels);
                    }
                });
            });
            if self.snap.models.is_empty() {
                ui.label(RichText::new("Nenhum modelo retornado.").color(pal.text_muted));
            } else {
                for m in &self.snap.models {
                    ui.horizontal(|ui| {
                        let col = if m.state == "installed" {
                            ACCENT_EMERALD
                        } else {
                            pal.text_muted
                        };
                        ui.label(RichText::new("●").color(col));
                        ui.label(
                            RichText::new(&m.id)
                                .monospace()
                                .size(11.8)
                                .color(pal.text_primary),
                        );
                        let mb = if m.bytes > 0 {
                            format!("{:.1} MB", m.bytes as f64 / (1024.0 * 1024.0))
                        } else {
                            "—".to_string()
                        };
                        ui.label(
                            RichText::new(mb)
                                .monospace()
                                .size(10.8)
                                .color(pal.text_secondary),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if m.state == "installed" {
                                ui.label(
                                    RichText::new("SHA-256 OK")
                                        .size(10.8)
                                        .color(ACCENT_EMERALD),
                                );
                            } else if glass_button(ui, "Baixar", Some(ACCENT_BLUE), pal).clicked() {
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
                    .color(pal.text_muted),
                );
            }
        });
    }

    fn render_swarm_tab(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.columns(2, |cols| {
            glass_card(&mut cols[0], pal, |ui| {
                ui.label(
                    RichText::new("Sessões Swarm")
                        .size(14.0)
                        .strong()
                        .color(pal.text_primary),
                );
                if self.snap.swarm_sessions.is_empty() {
                    ui.label(
                        RichText::new("Nenhuma sessão Swarm ativa neste workspace.")
                            .size(11.8)
                            .color(pal.text_muted),
                    );
                } else {
                    for s in &self.snap.swarm_sessions {
                        ui.label(
                            RichText::new(s.to_string())
                                .monospace()
                                .size(10.8)
                                .color(pal.text_secondary),
                        );
                    }
                }
            });
            glass_card(&mut cols[1], pal, |ui| {
                ui.label(
                    RichText::new("Receitas de Browser")
                        .size(14.0)
                        .strong()
                        .color(pal.text_primary),
                );
                if self.snap.recipes.is_empty() {
                    ui.label(
                        RichText::new("Nenhuma receita salva neste workspace.")
                            .size(11.8)
                            .color(pal.text_muted),
                    );
                } else {
                    for r in &self.snap.recipes {
                        let name = r["name"].as_str().unwrap_or("receita");
                        ui.label(
                            RichText::new(format!("• {name}"))
                                .monospace()
                                .size(11.8)
                                .color(pal.text_primary),
                        );
                    }
                }
            });
        });
    }
}

fn metric_row(ui: &mut egui::Ui, label: &str, value: &str, value_col: egui::Color32, pal: &Palette) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{label}:")).size(11.4).color(pal.text_muted));
        ui.label(RichText::new(value).size(12.2).strong().color(value_col));
    });
}

fn fmt_bytes(b: u64) -> String {
    if b >= 1024 * 1024 {
        format!("{:.1} MB", b as f64 / (1024.0 * 1024.0))
    } else if b >= 1024 {
        format!("{:.1} KB", b as f64 / 1024.0)
    } else {
        format!("{b} B")
    }
}

fn short_folder_name(path: &str) -> String {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_string()
}

impl eframe::App for PctxApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();
        let pal = self.palette();

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let full_rect = ui.max_rect();
                paint_ambient_backdrop(ui, full_rect, &pal);

                ui.allocate_new_ui(
                    egui::UiBuilder::new().max_rect(full_rect.shrink(14.0)),
                    |ui| {
                        self.render_topbar(ctx, ui, &pal);
                        ui.add_space(10.0);

                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| match self.tab {
                                Tab::Health => self.render_health_tab(ui, &pal),
                                Tab::Policy => self.render_policy_tab(ui, &pal),
                                Tab::Models => self.render_models_tab(ui, &pal),
                                Tab::Swarm => self.render_swarm_tab(ui, &pal),
                            });
                    },
                );

                // Discrete floating feedback pill pinned bottom-left (never shifts layout)
                if let Some((msg, is_err, _)) = &self.feedback {
                    let col = if *is_err { ACCENT_ROSE } else { ACCENT_EMERALD };
                    let toast_rect = egui::Rect::from_min_size(
                        egui::Pos2::new(full_rect.left() + 18.0, full_rect.bottom() - 40.0),
                        Vec2::new(420.0, 28.0),
                    );
                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(toast_rect), |ui| {
                        status_pill(ui, msg, col, &pal);
                    });
                }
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
            .with_inner_size(Vec2::new(960.0, 610.0))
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
