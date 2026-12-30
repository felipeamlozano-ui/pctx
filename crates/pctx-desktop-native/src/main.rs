#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod charts;
mod theme;

use api::{AppSnapshot, BenchSnapshot};
use charts::{area_line_chart, health_ring, metric_bar_row};
use eframe::egui::{self, CornerRadius, Margin, Rect, RichText, Stroke, TextureHandle, Vec2};
use std::collections::VecDeque;
use std::process::Child;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};
use theme::{
    card, install_theme, ios_toggle, load_brand_icon, paint_backdrop, pill_button, row_divider,
    seg_tab, segmented_bar, status_pill, Palette,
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
    brand_icon: TextureHandle,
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
        let dark_mode = false; // Light mode default matching LanAPP
        install_theme(&cc.egui_ctx, &Palette::light());
        let brand_icon = load_brand_icon(&cc.egui_ctx);

        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let (evt_tx, evt_rx) = mpsc::channel::<WorkerEvent>();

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
                                match api::set_preset(&p) {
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
            brand_icon,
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
        card(ui, pal, 18, Margin::symmetric(14, 9), |ui| {
            ui.horizontal(|ui| {
                // Brand (matches LanAPP left cluster)
                ui.add(
                    egui::Image::new(&self.brand_icon)
                        .fit_to_exact_size(Vec2::splat(32.0)),
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new("pctx v4").size(14.5).strong().color(pal.text));
                    ui.label(RichText::new("Control Center").size(10.5).color(pal.muted));
                });

                ui.add_space(18.0);

                // Segmented navigation (matches LanAPP center pill track)
                egui::Frame::new()
                    .fill(pal.seg_track)
                    .stroke(Stroke::new(1.0_f32, pal.border))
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

                // Right action pills (matches LanAPP right cluster)
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    let theme_lbl = if self.dark_mode { "Claro" } else { "Escuro" };
                    if pill_button(ui, theme_lbl, None, pal).clicked() {
                        self.dark_mode = !self.dark_mode;
                        let new_pal = self.palette();
                        install_theme(ctx, &new_pal);
                    }

                    if self.snap.online {
                        status_pill(ui, "Online", pal.accent_green, pal);
                    } else {
                        if pill_button(ui, "Iniciar", Some(pal.accent_amber), pal).clicked() {
                            let _ = self.cmd_tx.send(WorkerCmd::StartDaemon);
                        }
                        status_pill(ui, "Offline", pal.accent_amber, pal);
                    }

                    if pill_button(ui, "+", None, pal).clicked() {
                        self.show_add_ws = !self.show_add_ws;
                    }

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
                        .selected_text(RichText::new(current_name).size(12.0).color(pal.text))
                        .width(120.0)
                        .show_ui(ui, |ui| {
                            for w in &self.snap.workspaces {
                                let selected = w.path == self.snap.workspace;
                                if ui
                                    .selectable_label(
                                        selected,
                                        RichText::new(&w.name).color(pal.text),
                                    )
                                    .clicked()
                                {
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
            card(ui, pal, 16, Margin::symmetric(16, 12), |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Pasta do projeto:").size(12.5).color(pal.muted));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_ws_path)
                            .hint_text(r"C:\caminho\do\projeto")
                            .desired_width(480.0),
                    );
                    if pill_button(ui, "Usar", Some(pal.accent_green), pal).clicked()
                        && !self.new_ws_path.trim().is_empty()
                    {
                        let p = self.new_ws_path.trim().to_string();
                        self.new_ws_path.clear();
                        self.show_add_ws = false;
                        let _ = self.cmd_tx.send(WorkerCmd::SelectWorkspace(p));
                    }
                    if pill_button(ui, "Fechar", None, pal).clicked() {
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
            pal.accent_amber
        } else if health_pct >= 70 {
            pal.accent_green
        } else if health_pct >= 55 {
            pal.accent_amber
        } else {
            pal.accent_red
        };

        // Top row: 2 equal full-width cards (NO empty gap!)
        ui.columns(2, |cols| {
            card(&mut cols[0], pal, 18, Margin::same(18), |ui| {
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
                        130.0,
                        if s.online { s.health_score } else { 0.0 },
                        &center,
                        &sub,
                        ring_color,
                        pal,
                    );
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.label(
                            RichText::new("Saúde da Sessão")
                                .size(15.0)
                                .strong()
                                .color(pal.text),
                        );
                        ui.label(
                            RichText::new(if s.online {
                                format!(
                                    "Turno {} · {} ótimos restantes",
                                    s.current_turn, s.remaining_turns
                                )
                            } else {
                                "Aguardando daemon...".to_string()
                            })
                            .size(11.8)
                            .color(pal.muted),
                        );
                        ui.add_space(4.0);
                        metric_kv(ui, "Economia", &format!("{:.1}%", s.tokens_saved_pct), pal.accent_green, pal);
                        metric_kv(ui, "Execuções", &format!("{}", s.runs_count), pal.text, pal);
                        metric_kv(
                            ui,
                            "Recomendação",
                            if s.online { &s.action_label } else { "—" },
                            pal.accent_blue,
                            pal,
                        );
                    });
                });
            });

            card(&mut cols[1], pal, 18, Margin::same(18), |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Histórico N* (tempo real)")
                            .size(14.5)
                            .strong()
                            .color(pal.text),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new("3s / amostra").size(11.0).color(pal.muted));
                    });
                });
                let vals: Vec<f32> = self.health_history.iter().copied().collect();
                area_line_chart(ui, &vals, 102.0, pal.accent_blue, "%", pal);
            });
        });

        // Main LanAPP-style unified settings card
        card(ui, pal, 18, Margin::same(18), |ui| {
            // Preset segmented bar
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(
                        RichText::new("Preset de Política")
                            .size(13.5)
                            .strong()
                            .color(pal.text),
                    );
                    ui.label(
                        RichText::new("Comportamento automático aplicado em .pctx/policy.toml")
                            .size(11.2)
                            .color(pal.muted),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if pill_button(ui, "Handoff", Some(pal.accent_rust), pal).clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::Handoff);
                    }
                    if pill_button(ui, "Atualizar", None, pal).clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::Refresh);
                    }
                });
            });
            ui.add_space(4.0);
            let preset_opts = [
                ("Observe", "observe"),
                ("Balanced", "balanced"),
                ("Economy", "economy"),
                ("Fortress", "fortress"),
            ];
            let active_idx = preset_opts
                .iter()
                .position(|(_, id)| s.preset.eq_ignore_ascii_case(id));
            if let Some(idx) = segmented_bar(ui, preset_opts, active_idx, pal) {
                let _ = self
                    .cmd_tx
                    .send(WorkerCmd::SetPreset(preset_opts[idx].1.to_string()));
            }

            ui.add_space(6.0);
            row_divider(ui, pal);
            ui.add_space(4.0);

            metric_bar_row(
                ui,
                "Saturação de Contexto (p_tok)",
                "Percentual do orçamento de tokens ocupado na sessão atual",
                &format!("{:.2}%", s.p_tok * 100.0),
                s.p_tok,
                pal.accent_blue,
                pal,
            );
            row_divider(ui, pal);
            metric_bar_row(
                ui,
                "Risco de Degradação (risk_h)",
                "Probabilidade estimada de perda de qualidade por tamanho",
                &format!("{:.3}%", s.risk_h * 100.0),
                s.risk_h,
                pal.accent_green,
                pal,
            );
            row_divider(ui, pal);
            metric_bar_row(
                ui,
                "Drift Semântico (d_drift)",
                "Desvio de foco em relação ao objetivo original",
                &format!("{:.3}", s.d_drift),
                s.d_drift,
                pal.accent_indigo,
                pal,
            );
            row_divider(ui, pal);

            let saved_bytes = s.total_repo_bytes.saturating_sub(s.total_sent_bytes);
            let saved_ratio = if s.total_repo_bytes > 0 {
                saved_bytes as f32 / s.total_repo_bytes as f32
            } else {
                0.0
            };
            metric_bar_row(
                ui,
                "Economia de Contexto",
                &format!(
                    "{} economizados · {} enviados ao modelo",
                    fmt_bytes(saved_bytes),
                    fmt_bytes(s.total_sent_bytes)
                ),
                &format!("{:.1}%", s.tokens_saved_pct),
                saved_ratio,
                pal.accent_rust,
                pal,
            );
            row_divider(ui, pal);

            // Real Apple-style green toggle switch for Guards!
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(
                        RichText::new("Guards em tempo real")
                            .size(12.8)
                            .strong()
                            .color(pal.text),
                    );
                    ui.label(
                        RichText::new("Protege leituras, comandos e navegador contra excesso de tokens")
                            .size(11.0)
                            .color(pal.muted),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let enabled = !s.paused;
                    if ios_toggle(ui, enabled, pal).clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::KillSwitch(enabled));
                    }
                });
            });
        });
    }

    fn render_policy_tab(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let p = &self.snap.policy;
        card(ui, pal, 18, Margin::same(18), |ui| {
            ui.label(
                RichText::new("Política Ativa (.pctx/policy.toml)")
                    .size(14.5)
                    .strong()
                    .color(pal.text),
            );
            ui.label(
                RichText::new(format!("Workspace: {}", self.snap.workspace))
                    .monospace()
                    .size(11.2)
                    .color(pal.muted),
            );
            ui.add_space(6.0);
            row_divider(ui, pal);
            ui.columns(2, |cols| {
                cols[0].label(
                    RichText::new("Guards")
                        .size(13.0)
                        .strong()
                        .color(pal.accent_rust),
                );
                if let Some(obj) = p["guards"].as_object() {
                    for (k, v) in obj {
                        let on = v.as_bool().unwrap_or(false);
                        cols[0].horizontal(|ui| {
                            status_pill(
                                ui,
                                if on { "ON" } else { "OFF" },
                                if on { pal.accent_green } else { pal.muted },
                                pal,
                            );
                            ui.label(RichText::new(k).monospace().size(11.8).color(pal.text));
                        });
                    }
                }
                cols[1].label(
                    RichText::new("Isolamento")
                        .size(13.0)
                        .strong()
                        .color(pal.accent_green),
                );
                if let Some(obj) = p["isolation"].as_object() {
                    for (k, v) in obj {
                        let on = v.as_bool().unwrap_or(false);
                        cols[1].horizontal(|ui| {
                            status_pill(
                                ui,
                                if on { "ON" } else { "OFF" },
                                if on { pal.accent_green } else { pal.muted },
                                pal,
                            );
                            ui.label(RichText::new(k).monospace().size(11.8).color(pal.text));
                        });
                    }
                }
            });
        });

        card(ui, pal, 18, Margin::same(18), |ui| {
            ui.label(RichText::new("JSON Canônico").size(13.5).strong().color(pal.text));
            let pretty = serde_json::to_string_pretty(p).unwrap_or_else(|_| "{}".to_string());
            egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                ui.label(RichText::new(pretty).monospace().size(11.0).color(pal.muted));
            });
        });
    }

    fn render_models_tab(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.columns(2, |cols| {
            card(&mut cols[0], pal, 18, Margin::same(18), |ui| {
                ui.label(RichText::new("Hardware Nativo").size(14.0).strong().color(pal.text));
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
                            .size(11.8)
                            .color(pal.accent_rust),
                    );
                    ui.label(RichText::new(format!("GPU: {}", p.gpu_name)).size(11.4).color(pal.muted));
                    ui.add_space(4.0);
                    metric_bar_row(
                        ui,
                        "RAM em uso",
                        "Memória física do sistema",
                        &format!("{:.1}/{:.1} GB", used_mb as f32 / 1024.0, p.total_ram_mb as f32 / 1024.0),
                        ram_ratio,
                        pal.accent_indigo,
                        pal,
                    );
                } else {
                    ui.label(RichText::new("Sem dados do probe.").color(pal.muted));
                }
            });

            card(&mut cols[1], pal, 18, Margin::same(18), |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Bench 2D (Model2Vec)").size(14.0).strong().color(pal.text));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let lbl = if self.bench_running { "Rodando..." } else { "Rodar Bench" };
                        if pill_button(ui, lbl, Some(pal.accent_green), pal).clicked()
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
                            "{} · {:.3} ms · p95 {:.3} ms · {:.1} MB",
                            b.backend, b.avg_embed_ms, b.p95_embed_ms, b.estimated_ram_mb
                        ))
                        .monospace()
                        .size(11.0)
                        .color(pal.accent_blue),
                    );
                    let max_v = b
                        .sample_cosine_similar_vs_unrelated
                        .0
                        .max(b.sample_cosine_similar_vs_unrelated.1)
                        .max(0.01);
                    metric_bar_row(
                        ui,
                        "Similar",
                        "Cosseno entre frases parecidas",
                        &format!("{:.4}", b.sample_cosine_similar_vs_unrelated.0),
                        b.sample_cosine_similar_vs_unrelated.0 / max_v,
                        pal.accent_green,
                        pal,
                    );
                    metric_bar_row(
                        ui,
                        "Diferente",
                        "Cosseno entre frases distintas",
                        &format!("{:.4}", b.sample_cosine_similar_vs_unrelated.1),
                        b.sample_cosine_similar_vs_unrelated.1 / max_v,
                        pal.accent_indigo,
                        pal,
                    );
                } else {
                    ui.label(
                        RichText::new("Clique em \"Rodar Bench\" para medir latência real.")
                            .size(11.6)
                            .color(pal.muted),
                    );
                }
            });
        });

        card(ui, pal, 18, Margin::same(18), |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Modelos do Catálogo").size(14.0).strong().color(pal.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if pill_button(ui, "Unload RAM", Some(pal.accent_red), pal).clicked() {
                        let _ = self.cmd_tx.send(WorkerCmd::UnloadModels);
                    }
                });
            });
            for m in &self.snap.models {
                row_divider(ui, pal);
                ui.horizontal(|ui| {
                    let col = if m.state == "installed" {
                        pal.accent_green
                    } else {
                        pal.muted
                    };
                    let (dot_r, _) = ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot_r.center(), 3.6, col);
                    ui.label(RichText::new(&m.id).monospace().size(12.0).color(pal.text));
                    let mb = if m.bytes > 0 {
                        format!("{:.1} MB", m.bytes as f64 / (1024.0 * 1024.0))
                    } else {
                        "—".to_string()
                    };
                    ui.label(RichText::new(mb).monospace().size(11.2).color(pal.muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if m.state == "installed" {
                            status_pill(ui, "SHA-256 OK", pal.accent_green, pal);
                        } else if pill_button(ui, "Baixar", Some(pal.accent_blue), pal).clicked() {
                            let _ = self.cmd_tx.send(WorkerCmd::PullModel(m.id.clone()));
                        }
                    });
                });
            }
            if let Some(rt) = &self.snap.runtime {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "Runtime: {} · backend={} · calls={} · TTL={}s",
                        rt.state, rt.backend, rt.calls, rt.idle_ttl_secs
                    ))
                    .monospace()
                    .size(10.8)
                    .color(pal.muted),
                );
            }
        });
    }

    fn render_swarm_tab(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.columns(2, |cols| {
            card(&mut cols[0], pal, 18, Margin::same(18), |ui| {
                ui.label(RichText::new("Sessões Swarm").size(14.0).strong().color(pal.text));
                row_divider(ui, pal);
                if self.snap.swarm_sessions.is_empty() {
                    ui.label(
                        RichText::new("Nenhuma sessão Swarm ativa neste workspace.")
                            .size(12.0)
                            .color(pal.muted),
                    );
                } else {
                    for s in &self.snap.swarm_sessions {
                        ui.label(RichText::new(s.to_string()).monospace().size(11.0).color(pal.text));
                    }
                }
            });
            card(&mut cols[1], pal, 18, Margin::same(18), |ui| {
                ui.label(RichText::new("Receitas de Browser").size(14.0).strong().color(pal.text));
                row_divider(ui, pal);
                if self.snap.recipes.is_empty() {
                    ui.label(
                        RichText::new("Nenhuma receita salva neste workspace.")
                            .size(12.0)
                            .color(pal.muted),
                    );
                } else {
                    for r in &self.snap.recipes {
                        let name = r["name"].as_str().unwrap_or("receita");
                        ui.label(RichText::new(name).monospace().size(12.0).color(pal.text));
                    }
                }
            });
        });
    }
}

fn metric_kv(ui: &mut egui::Ui, label: &str, value: &str, col: egui::Color32, pal: &Palette) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{label}:")).size(11.8).color(pal.muted));
        ui.label(RichText::new(value).size(12.4).strong().color(col));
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
                paint_backdrop(ui, full_rect, &pal);

                ui.allocate_new_ui(
                    egui::UiBuilder::new().max_rect(full_rect.shrink(16.0)),
                    |ui| {
                        self.render_topbar(ctx, ui, &pal);
                        ui.add_space(12.0);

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

                if let Some((msg, is_err, _)) = &self.feedback {
                    let col = if *is_err { pal.accent_red } else { pal.accent_green };
                    let toast_rect = Rect::from_min_size(
                        egui::Pos2::new(full_rect.left() + 18.0, full_rect.bottom() - 42.0),
                        Vec2::new(420.0, 30.0),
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
            .with_inner_size(Vec2::new(1020.0, 650.0))
            .with_min_inner_size(Vec2::new(860.0, 560.0))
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
