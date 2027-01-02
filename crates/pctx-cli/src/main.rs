use std::fs;
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use serde_json::{json, Value};

use pctx_core::brain::hook::{
    evaluate_browser_guard, evaluate_cmd_guard, evaluate_read_guard, read_stdin_json_if_piped,
    resolve_workspace, run_checkpoint, run_index, run_post_edit, run_session_start_hook_with_vault,
};
use pctx_core::brain::store::{format_recall_compact, BrainStore, RecallKind};
use pctx_core::context::{
    compile_workspace_handoff, expand_file, load_profile, prepare, record_session_turn,
    skeletonize_workspace_file,
};
use pctx_core::core::graph::{
    query_workspace_callees, query_workspace_callers, query_workspace_impact,
    query_workspace_tests_for,
};
use pctx_core::core::math::TurnTelemetry;
use pctx_core::core::packer::log_fold::LogEntropyFolder;
use pctx_core::mcp::{run_stdio_server_with_profile, McpProfile};
use pctx_core::policy::{Policy, PolicyPreset};
use pctx_core::types::Ctx;
use pctx_core::vault::ops::{append_checkpoint_atomic, brief_for_role_with_graphify, recall_vault};
use pctx_core::vault::sync::sync_vault;
use pctx_core::vault::{resolve_project, resolve_project_graphify, resolve_vault_dir};
use pctx_core::web::{serve_daemon, serve_panel};
use std::io::Read;

const EMBEDDED_SKILL: &str = include_str!("../../../skills/pctx/SKILL.md");

#[derive(Parser)]
#[command(name = "pctx", about = "Context & token optimization core")]
struct Cli {
    #[arg(long, default_value = ".")]
    workspace: PathBuf,
    #[arg(long)]
    rules: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Command,
}

#[derive(Subcommand)]
enum Command {
    Prepare {
        prompt: String,
        #[arg(long)]
        artifact: Option<String>,
    },
    Expand {
        path: String,
        #[arg(long, default_value_t = 1)]
        start: usize,
        #[arg(long, default_value_t = 45)]
        lines: usize,
    },
    ServeMcp {
        #[arg(long, default_value = "v4")]
        profile: String,
    },
    Hook {
        #[command(subcommand)]
        sub: HookCommand,
    },
    Panel {
        #[arg(long, default_value_t = 7878)]
        port: u16,
    },
    Setup {
        #[arg(long)]
        auto_rule: bool,
        #[arg(long, default_value = "auto")]
        host: String,
    },
    SessionTick {
        #[arg(long)]
        t_used: usize,
        #[arg(long, default_value_t = 0)]
        t_stale: usize,
        #[arg(long)]
        file: Vec<String>,
        #[arg(long)]
        diag: Vec<String>,
    },
    Handoff {
        #[arg(long, default_value = "Continue next task")]
        next_step: String,
        #[arg(long, default_value_t = 1500)]
        max_tokens: usize,
    },
    Sync {
        #[arg(long)]
        vault: Option<PathBuf>,
    },
    Brief {
        #[arg(long)]
        role: String,
        #[arg(long)]
        project: Option<String>,
        #[arg(long, default_value_t = 350)]
        budget: usize,
        #[arg(long)]
        vault: Option<PathBuf>,
    },
    Checkpoint {
        #[arg(long)]
        role: String,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        summary: Option<String>,
        #[arg(long)]
        next_step: Option<String>,
        #[arg(long)]
        vault: Option<PathBuf>,
    },
    Recall {
        query: String,
        #[arg(long)]
        role: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long, default_value_t = 5)]
        limit: usize,
        #[arg(long)]
        vault: Option<PathBuf>,
    },
    FoldLog {
        #[arg(long, default_value_t = 40)]
        max_lines: usize,
        #[arg(long)]
        passed: bool,
    },
    Report {
        #[arg(long)]
        vault: Option<PathBuf>,
    },
    Quota {
        #[arg(long, default_value_t = 21)]
        last: usize,
        #[arg(long)]
        json: bool,
    },
    Probe {
        #[arg(long)]
        json: bool,
    },
    Graph {
        #[command(subcommand)]
        sub: GraphCommand,
    },
    Skeleton {
        file: String,
    },
    Policy {
        #[command(subcommand)]
        sub: PolicyCommand,
    },
    Daemon {
        #[arg(long, default_value_t = 4200)]
        port: u16,
    },
    Browser {
        #[command(subcommand)]
        sub: BrowserCommand,
    },
    Sidecar {
        #[command(subcommand)]
        sub: SidecarCommand,
    },
    Skill {
        #[command(subcommand)]
        sub: SkillCommand,
    },
    Studio {
        #[command(subcommand)]
        sub: StudioCommand,
    },
}

#[derive(Subcommand)]
enum StudioCommand {
    Doctor {
        #[arg(long)]
        json: bool,
    },
    Setup {
        #[arg(long, default_value = "auto")]
        tier: String,
    },
    Init {
        dir: PathBuf,
        #[arg(long, default_value = "flagship")]
        preset: String,
    },
    Cutout {
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value_t = 10.0)]
        padding: f32,
    },
    Depth {
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    SliceVideo {
        input: PathBuf,
        #[arg(long = "out-dir")]
        out_dir: PathBuf,
        #[arg(long, default_value_t = 90)]
        frames: usize,
        #[arg(long, default_value_t = 82)]
        quality: u8,
    },
    Optimize {
        input: PathBuf,
        #[arg(long = "out-dir")]
        out_dir: PathBuf,
    },
}

#[derive(Subcommand)]
enum SkillCommand {
    List,
    Get {
        id: String,
        #[arg(long = "ref")]
        reference: Option<String>,
    },
}

#[derive(Subcommand)]
enum SidecarCommand {
    Status,
    Pull {
        #[arg(long)]
        model: Option<String>,
    },
}

#[derive(Subcommand)]
enum BrowserCommand {
    Prune {
        json_file: PathBuf,
        #[arg(long, default_value_t = pctx_browser::pruner::DEFAULT_MAX_TOKENS)]
        max_tokens: usize,
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        title: Option<String>,
    },
    AuditVisual {
        url: String,
        #[arg(long = "out-dir")]
        out_dir: PathBuf,
        #[arg(long = "cdp-url")]
        cdp_url: Option<String>,
    },
}

#[derive(Subcommand)]
enum GraphCommand {
    Callers {
        target: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    Callees {
        target: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    Impact {
        target: String,
        #[arg(long, default_value_t = 3)]
        depth: usize,
    },
    Tests {
        target: String,
    },
}

#[derive(Subcommand)]
enum PolicyCommand {
    Status,
    Explain,
    SetPreset { preset: String },
}

#[derive(Subcommand)]
enum HookCommand {
    SessionStart {
        #[arg(long)]
        workspace: Option<PathBuf>,
        #[arg(long, default_value_t = 400)]
        budget: usize,
        #[arg(long)]
        sync_vault: bool,
        #[arg(long)]
        role: Option<String>,
    },
    Index {
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    PostEdit {
        #[arg(long)]
        workspace: Option<PathBuf>,
        #[arg(long)]
        file: Option<PathBuf>,
    },
    Checkpoint {
        #[arg(long)]
        workspace: Option<PathBuf>,
        #[arg(long, default_value_t = 5)]
        keep: usize,
    },
    Stop {
        #[arg(long)]
        workspace: Option<PathBuf>,
        #[arg(long, default_value_t = 5)]
        keep: usize,
    },
    ReadGuard {
        #[arg(long, default_value_t = 400)]
        cap: usize,
    },
    BrowserGuard {
        #[arg(long, default_value_t = 4096)]
        max_script_bytes: usize,
    },
    PostBrowser,
    CwdGuard,
    CmdGuard,
}

fn main() {
    let cli = Cli::parse();
    let rules_dir = cli
        .rules
        .unwrap_or_else(pctx_core::paths::default_rules_dir);

    if let Command::Hook { sub } = cli.cmd {
        run_hook_command(sub);
        return;
    }

    tracing_subscriber::fmt::init();

    match cli.cmd {
        Command::Prepare { prompt, artifact } => {
            let ctx = Ctx {
                workspace: cli.workspace,
                profile: load_profile(&rules_dir),
                rules_dir,
                artifact_path: artifact,
            };
            let pkg = prepare(&prompt, &ctx).expect("prepare failed");
            println!("{}", serde_json::to_string_pretty(&pkg).expect("json"));
        }
        Command::Expand { path, start, lines } => {
            match expand_file(&cli.workspace, &path, start, lines) {
                Ok(slice) => println!("{slice}"),
                Err(err) => {
                    eprintln!("expand error: {err}");
                    std::process::exit(1);
                }
            }
        }
        Command::ServeMcp { profile } => {
            let mcp_profile = McpProfile::parse(&profile);
            run_stdio_server_with_profile(cli.workspace, rules_dir, mcp_profile)
                .expect("mcp server failed");
        }
        Command::Hook { .. } => unreachable!("handled before tokio"),
        Command::Panel { port } => {
            let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
            rt.block_on(serve_panel(cli.workspace, rules_dir, port))
                .expect("panel failed");
        }
        Command::Setup { auto_rule, host } => {
            run_setup(&rules_dir, auto_rule, &host);
        }
        Command::SessionTick {
            t_used,
            t_stale,
            file,
            diag,
        } => {
            let turn = TurnTelemetry {
                turn: 0,
                t_used,
                t_stale,
                active_blocks: Vec::new(),
                active_files: file,
                ast_symbols: Vec::new(),
                lexical_terms: Vec::new(),
                diagnostics: diag,
                edited_ranges: Vec::new(),
                is_short_corrective: false,
                handoff_fidelity: 0.9,
            };
            let eval = record_session_turn(&cli.workspace, turn).expect("session tick failed");
            println!("{}", serde_json::to_string_pretty(&eval).expect("json"));
        }
        Command::Handoff {
            next_step,
            max_tokens,
        } => {
            let art = compile_workspace_handoff(&cli.workspace, &next_step, max_tokens)
                .expect("handoff failed");
            println!("{}", art.markdown);
        }
        Command::Sync { vault } => {
            let vdir = resolve_vault_dir(vault.as_deref());
            let mut store = BrainStore::open(&cli.workspace).expect("open brain.db");
            let stats = sync_vault(store.conn_mut(), &vdir).expect("vault sync failed");
            println!("{}", serde_json::to_string(&stats).expect("json"));
        }
        Command::Brief {
            role,
            project,
            budget,
            vault,
        } => {
            let vdir = resolve_vault_dir(vault.as_deref());
            let proj = resolve_project(&vdir, &cli.workspace, project.as_deref());
            let graphify = resolve_project_graphify(&vdir, &proj);
            let store = BrainStore::open_readonly(&cli.workspace).expect("open brain.db");
            let out =
                brief_for_role_with_graphify(store.conn(), &proj, &role, budget, graphify.as_ref())
                    .unwrap_or_else(|_| {
                        let mut rw = BrainStore::open(&cli.workspace).expect("open brain.db");
                        let _ = sync_vault(rw.conn_mut(), &vdir);
                        brief_for_role_with_graphify(
                            rw.conn(),
                            &proj,
                            &role,
                            budget,
                            graphify.as_ref(),
                        )
                        .expect("brief failed")
                    });
            println!("{out}");
        }
        Command::Checkpoint {
            role,
            project,
            summary,
            next_step,
            vault,
        } => {
            let vdir = resolve_vault_dir(vault.as_deref());
            let proj = resolve_project(&vdir, &cli.workspace, project.as_deref());
            let sum = summary.unwrap_or_else(|| "Checkpoint registrado via CLI".to_string());
            let mut store = BrainStore::open(&cli.workspace).expect("open brain.db");
            let path = append_checkpoint_atomic(
                store.conn_mut(),
                &vdir,
                &proj,
                &role,
                &sum,
                next_step.as_deref(),
            )
            .expect("checkpoint failed");
            println!("{}", path.display());
        }
        Command::Recall {
            query,
            role,
            project,
            limit,
            vault,
        } => {
            let vdir = resolve_vault_dir(vault.as_deref());
            let proj = resolve_project(&vdir, &cli.workspace, project.as_deref());
            let store = BrainStore::open_readonly(&cli.workspace).expect("open brain.db");
            let vhits = recall_vault(store.conn(), &query, &proj, role.as_deref(), limit)
                .expect("vault recall failed");
            for h in &vhits {
                println!("[{}] {} — {}", h.scope, h.doc_path, h.summary);
            }
            if vhits.is_empty() {
                let res = store
                    .recall(&query, RecallKind::Both, limit, true)
                    .expect("brain recall failed");
                println!("{}", format_recall_compact(&res));
            }
        }
        Command::FoldLog { max_lines, passed } => {
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input).unwrap_or(0);
            let folded = if passed {
                LogEntropyFolder::fold_build_log(0, &input, true)
            } else {
                LogEntropyFolder::fold_repetitive_lines(&input)
            };
            let lines: Vec<&str> = folded.lines().collect();
            if lines.len() > max_lines {
                let head = max_lines / 2;
                let tail = max_lines - head;
                println!("{}", lines[..head].join("\n"));
                println!("[... omitted {} lines ...]", lines.len() - max_lines);
                println!("{}", lines[lines.len() - tail..].join("\n"));
            } else {
                println!("{folded}");
            }
        }
        Command::Report { vault } => {
            let vdir = resolve_vault_dir(vault.as_deref());
            let path = vdir.join(".pctx").join("telemetry.jsonl");
            let Ok(raw) = fs::read_to_string(&path) else {
                println!("No telemetry recorded yet at {}", path.display());
                return;
            };
            let mut records: Vec<Value> = raw
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .collect();
            let count = records.len();
            if count == 0 {
                println!("No telemetry records in {}", path.display());
                return;
            }
            let sum_in: u64 = records
                .iter()
                .map(|r| r["input_tokens"].as_u64().unwrap_or(0))
                .sum();
            let sum_ca: u64 = records
                .iter()
                .map(|r| r["cache_read_tokens"].as_u64().unwrap_or(0))
                .sum();
            let sum_out: u64 = records
                .iter()
                .map(|r| r["output_tokens"].as_u64().unwrap_or(0))
                .sum();
            let sum_peak: u64 = records
                .iter()
                .map(|r| r["peak_ctx"].as_u64().unwrap_or(0))
                .sum();
            let hit = if sum_in + sum_ca > 0 {
                (sum_ca as f64 / (sum_in + sum_ca) as f64) * 100.0
            } else {
                0.0
            };
            println!(
                "pctx report | sessions={count} | avg_peak_ctx={} | cache_hit={hit:.1}% | out_total={sum_out}",
                sum_peak / count as u64
            );
            records.sort_by_key(|r| std::cmp::Reverse(r["peak_ctx"].as_u64().unwrap_or(0)));
            for r in records.iter().take(3) {
                println!(
                    "  - {} | {} | peak={} | out={} | errs={} | wait_to={}",
                    r["session_id"]
                        .as_str()
                        .unwrap_or("?")
                        .chars()
                        .take(8)
                        .collect::<String>(),
                    r["model"].as_str().unwrap_or("?"),
                    r["peak_ctx"].as_u64().unwrap_or(0),
                    r["output_tokens"].as_u64().unwrap_or(0),
                    r["errors"].as_u64().unwrap_or(0),
                    r["wait_timeouts"].as_u64().unwrap_or(0),
                );
            }
        }
        Command::Quota { last, json } => {
            if let Err(e) = pctx_core::brain::quota::run_quota_audit(last, json) {
                eprintln!("pctx quota error: {e}");
                std::process::exit(1);
            }
        }
        Command::Probe { json } => {
            let rec = pctx_sidecar::probe::probe_system();
            if json {
                println!("{}", rec.to_json().expect("json"));
            } else {
                println!("profile        : {}", rec.profile);
                println!("layer1_enabled : {}", rec.layer1_enabled);
                println!("embedding      : {}", rec.embedding_model);
                println!("reranker       : {}", rec.reranker_model);
                println!(
                    "slm            : {}",
                    rec.slm_model.as_deref().unwrap_or("none")
                );
                println!("gpu_offload    : {}", rec.gpu_offload);
                println!("est_ram_mb     : {}", rec.estimated_ram_mb);
                println!("summary        : {}", rec.summary);
            }
        }
        Command::Graph { sub } => match sub {
            GraphCommand::Callers { target, limit } => {
                match query_workspace_callers(&cli.workspace, &target, limit) {
                    Ok(edges) => {
                        println!("{}", serde_json::to_string_pretty(&edges).expect("json"))
                    }
                    Err(e) => {
                        eprintln!("pctx graph callers error: {e}");
                        std::process::exit(1);
                    }
                }
            }
            GraphCommand::Callees { target, limit } => {
                match query_workspace_callees(&cli.workspace, &target, limit) {
                    Ok(edges) => {
                        println!("{}", serde_json::to_string_pretty(&edges).expect("json"))
                    }
                    Err(e) => {
                        eprintln!("pctx graph callees error: {e}");
                        std::process::exit(1);
                    }
                }
            }
            GraphCommand::Impact { target, depth } => {
                match query_workspace_impact(&cli.workspace, &target, depth) {
                    Ok(edges) => {
                        println!("{}", serde_json::to_string_pretty(&edges).expect("json"))
                    }
                    Err(e) => {
                        eprintln!("pctx graph impact error: {e}");
                        std::process::exit(1);
                    }
                }
            }
            GraphCommand::Tests { target } => {
                match query_workspace_tests_for(&cli.workspace, &target) {
                    Ok(tests) => {
                        println!("{}", serde_json::to_string_pretty(&tests).expect("json"))
                    }
                    Err(e) => {
                        eprintln!("pctx graph tests error: {e}");
                        std::process::exit(1);
                    }
                }
            }
        },
        Command::Skeleton { file } => match skeletonize_workspace_file(&cli.workspace, &file) {
            Ok(skel) => println!("{skel}"),
            Err(e) => {
                eprintln!("pctx skeleton error: {e}");
                std::process::exit(1);
            }
        },
        Command::Policy { sub } => match sub {
            PolicyCommand::Status => {
                let policy = Policy::load_for_workspace(&cli.workspace);
                println!("{}", serde_json::to_string_pretty(&policy).expect("json"));
            }
            PolicyCommand::Explain => {
                let policy = Policy::load_for_workspace(&cli.workspace);
                println!("{}", policy.explain());
            }
            PolicyCommand::SetPreset { preset } => {
                let parsed = match preset.trim().to_ascii_lowercase().as_str() {
                    "observe" => PolicyPreset::Observe,
                    "balanced" => PolicyPreset::Balanced,
                    "economy" => PolicyPreset::Economy,
                    "fortress" => PolicyPreset::Fortress,
                    other => {
                        eprintln!(
                            "pctx policy error: unknown preset '{other}' (expected observe|balanced|economy|fortress)"
                        );
                        std::process::exit(1);
                    }
                };
                let policy = Policy::for_preset(parsed);
                match Policy::save_atomic(&cli.workspace, &policy) {
                    Ok(path) => {
                        println!(
                            "policy preset '{}' saved to {}",
                            parsed.as_str(),
                            path.display()
                        );
                    }
                    Err(e) => {
                        eprintln!("pctx policy save error: {e}");
                        std::process::exit(1);
                    }
                }
            }
        },
        Command::Daemon { port } => {
            let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
            rt.block_on(serve_daemon(cli.workspace, rules_dir, port))
                .expect("daemon failed");
        }
        Command::Browser { sub } => match sub {
            BrowserCommand::Prune {
                json_file,
                max_tokens,
                url,
                title,
            } => {
                let raw = match fs::read_to_string(&json_file) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!(
                            "pctx browser prune error reading {}: {e}",
                            json_file.display()
                        );
                        std::process::exit(1);
                    }
                };
                let nodes: Vec<pctx_browser::pruner::AxNode> = match serde_json::from_str(&raw) {
                    Ok(n) => n,
                    Err(e) => {
                        eprintln!("pctx browser prune error parsing JSON: {e}");
                        std::process::exit(1);
                    }
                };
                let snap = pctx_browser::pruner::prune_ax_tree(
                    &nodes,
                    url.as_deref(),
                    title.as_deref(),
                    max_tokens,
                );
                println!("{}", serde_json::to_string_pretty(&snap).expect("json"));
            }
            BrowserCommand::AuditVisual {
                url,
                out_dir,
                cdp_url,
            } => {
                let endpoint =
                    cdp_url.unwrap_or_else(|| pctx_browser::CdpConfig::from_env().cdp_url);
                let viewports = pctx_browser::AuditViewport::defaults();
                match pctx_browser::run_visual_audit(&endpoint, &url, &out_dir, &viewports) {
                    Ok(report) => {
                        println!("{}", serde_json::to_string_pretty(&report).expect("json"));
                        if !report.passed {
                            std::process::exit(1);
                        }
                    }
                    Err(e) => {
                        eprintln!("pctx browser audit-visual error: {e}");
                        std::process::exit(1);
                    }
                }
            }
        },
        Command::Sidecar { sub } => {
            let rec = pctx_sidecar::probe::probe_system();
            let dir = pctx_sidecar::models::models_dir();
            match sub {
                SidecarCommand::Status => {
                    println!("profile    : {}", rec.profile);
                    println!("models_dir : {}", dir.display());
                    println!(
                        "{:<24} {:<10} {:>10}  SHA-256",
                        "MODEL", "STATE", "SIZE(MB)"
                    );
                    for st in pctx_sidecar::models::list_model_status(&rec) {
                        match st {
                            pctx_sidecar::models::ModelStatus::Installed {
                                id,
                                bytes,
                                sha256_ok,
                                ..
                            } => {
                                let mb = bytes as f64 / (1024.0 * 1024.0);
                                let sha = if sha256_ok { "ok" } else { "mismatch" };
                                println!("{id:<24} {:<10} {mb:>10.2}  {sha}", "Installed");
                            }
                            pctx_sidecar::models::ModelStatus::Corrupted { id, bytes, .. } => {
                                let mb = bytes as f64 / (1024.0 * 1024.0);
                                println!("{id:<24} {:<10} {mb:>10.2}  corrupted", "Corrupted");
                            }
                            pctx_sidecar::models::ModelStatus::Missing { id, .. } => {
                                println!("{id:<24} {:<10} {:>10}  -", "Missing", "-");
                            }
                        }
                    }
                    println!(
                        "note       : model download/cache/SHA-256 is active; native onnx/slm inference (ort / llama-cpp-2) arrives in v4.1"
                    );
                }
                SidecarCommand::Pull { model } => {
                    if let Some(id) = model {
                        let Some(spec) = pctx_sidecar::models::find_model_spec(&id) else {
                            eprintln!("pctx sidecar error: unknown model '{id}'");
                            std::process::exit(1);
                        };
                        match pctx_sidecar::models::pull_model(&spec, &dir) {
                            Ok(st) => {
                                println!("{}", serde_json::to_string_pretty(&st).expect("json"));
                            }
                            Err(e) => {
                                eprintln!("pctx sidecar pull error: {e}");
                                std::process::exit(1);
                            }
                        }
                    } else {
                        let results = pctx_sidecar::models::pull_recommended(&rec, &dir);
                        let mut failed = false;
                        for res in results {
                            match res {
                                Ok(pctx_sidecar::models::ModelStatus::Installed {
                                    id,
                                    path,
                                    bytes,
                                    ..
                                }) => {
                                    let mb = bytes as f64 / (1024.0 * 1024.0);
                                    println!(
                                        "pulled {id} -> {} ({mb:.2} MB, sha256 ok)",
                                        path.display()
                                    );
                                }
                                Ok(other) => {
                                    println!("{other:?}");
                                }
                                Err(e) => {
                                    eprintln!("pctx sidecar pull error: {e}");
                                    failed = true;
                                }
                            }
                        }
                        if failed {
                            std::process::exit(1);
                        }
                    }
                }
            }
        }
        Command::Studio { sub } => match sub {
            StudioCommand::Doctor { json } => {
                let report = pctx_studio::doctor::probe_studio();
                if json {
                    println!("{}", serde_json::to_string_pretty(&report).expect("json"));
                } else {
                    println!("tier         : {:?}", report.tier);
                    println!("sidecar      : {}", report.sidecar_profile);
                    println!(
                        "python       : {} ({})",
                        if report.python.available {
                            "ok"
                        } else {
                            "missing"
                        },
                        report.python.version.as_deref().unwrap_or("-")
                    );
                    println!(
                        "venv         : {} ({})",
                        if report.venv_ready {
                            "ready"
                        } else {
                            "not created"
                        },
                        report.venv_dir
                    );
                    println!(
                        "ffmpeg       : {}",
                        if report.ffmpeg.available {
                            report.ffmpeg.version.as_deref().unwrap_or("ok")
                        } else {
                            "missing"
                        }
                    );
                    println!(
                        "blender      : {}",
                        if report.blender.available {
                            "ok"
                        } else {
                            "missing"
                        }
                    );
                    println!(
                        "comfyui      : {} ({})",
                        if report.comfyui_online {
                            "online"
                        } else {
                            "offline"
                        },
                        report.comfyui_url
                    );
                    println!("capabilities : {}", report.capabilities.join(", "));
                    for rec in &report.recommendations {
                        println!("tip          : {rec}");
                    }
                }
            }
            StudioCommand::Setup { tier } => {
                match pctx_studio::worker::setup_studio_venv(&tier, |pct, stage| {
                    eprintln!("[studio setup {pct:>3}%] {stage}");
                }) {
                    Ok(outs) => println!("{}", serde_json::to_string_pretty(&outs).expect("json")),
                    Err(e) => {
                        eprintln!("pctx studio setup error: {e}");
                        std::process::exit(1);
                    }
                }
            }
            StudioCommand::Init { dir, preset } => {
                match pctx_studio::rigs::scaffold_project(&dir, &preset) {
                    Ok(files) => {
                        println!(
                            "initialized pctx studio project ({preset}) in {}:",
                            dir.display()
                        );
                        for f in files {
                            println!("  + {f}");
                        }
                    }
                    Err(e) => {
                        eprintln!("pctx studio init error: {e}");
                        std::process::exit(1);
                    }
                }
            }
            StudioCommand::Cutout {
                input,
                out,
                padding,
            } => {
                match pctx_studio::pipeline::cutout(&input, &out, padding, |pct, stage| {
                    eprintln!("[studio cutout {pct:>3}%] {stage}");
                }) {
                    Ok(outs) => println!("{}", serde_json::to_string_pretty(&outs).expect("json")),
                    Err(e) => {
                        eprintln!("pctx studio cutout error: {e}");
                        std::process::exit(1);
                    }
                }
            }
            StudioCommand::Depth { input, out } => {
                match pctx_studio::pipeline::depth(&input, &out, |pct, stage| {
                    eprintln!("[studio depth {pct:>3}%] {stage}");
                }) {
                    Ok(outs) => println!("{}", serde_json::to_string_pretty(&outs).expect("json")),
                    Err(e) => {
                        eprintln!("pctx studio depth error: {e}");
                        std::process::exit(1);
                    }
                }
            }
            StudioCommand::SliceVideo {
                input,
                out_dir,
                frames,
                quality,
            } => {
                match pctx_studio::pipeline::slice_video(
                    &input,
                    &out_dir,
                    frames,
                    quality,
                    |pct, stage| {
                        eprintln!("[studio slice-video {pct:>3}%] {stage}");
                    },
                ) {
                    Ok(outs) => println!("{}", serde_json::to_string_pretty(&outs).expect("json")),
                    Err(e) => {
                        eprintln!("pctx studio slice-video error: {e}");
                        std::process::exit(1);
                    }
                }
            }
            StudioCommand::Optimize { input, out_dir } => {
                match pctx_studio::pipeline::optimize(&input, &out_dir, |pct, stage| {
                    eprintln!("[studio optimize {pct:>3}%] {stage}");
                }) {
                    Ok(outs) => println!("{}", serde_json::to_string_pretty(&outs).expect("json")),
                    Err(e) => {
                        eprintln!("pctx studio optimize error: {e}");
                        std::process::exit(1);
                    }
                }
            }
        },
        Command::Skill { sub } => match sub {
            SkillCommand::List => {
                println!("{}", pctx_core::skills::format_builtin_skill_index());
            }
            SkillCommand::Get { id, reference } => {
                if let Some(ref_name) = reference {
                    match pctx_core::skills::find_builtin_reference(&id, &ref_name) {
                        Some(r) => print!("{}", r.content),
                        None => {
                            eprintln!(
                                "pctx skill error: reference '{ref_name}' not found in skill '{id}'"
                            );
                            std::process::exit(1);
                        }
                    }
                } else {
                    match pctx_core::skills::find_builtin_skill(&id) {
                        Some(s) => print!("{}", s.skill_md),
                        None => {
                            eprintln!("pctx skill error: unknown built-in skill '{id}'");
                            std::process::exit(1);
                        }
                    }
                }
            }
        },
    }
}

#[cfg(test)]
fn merge_mcp_config(existing_raw: &str, bin_path: &Path, _rules_path: &Path) -> String {
    let mut root: Value = if existing_raw.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(existing_raw).unwrap_or_else(|_| json!({}))
    };
    if !root.is_object() {
        root = json!({});
    }
    let obj = root.as_object_mut().expect("object");
    let servers = obj.entry("mcpServers").or_insert_with(|| json!({}));
    if !servers.is_object() {
        *servers = json!({});
    }
    servers.as_object_mut().expect("servers object").insert(
        "pctx".to_string(),
        json!({
            "command": bin_path.display().to_string(),
            "args": [
                "serve-mcp",
                "--profile",
                "v4"
            ]
        }),
    );
    serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn merge_hooks_config(existing_raw: &str, bin_path: &Path) -> String {
    let mut root: Value = if existing_raw.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(existing_raw).unwrap_or_else(|_| json!({}))
    };
    if !root.is_object() {
        root = json!({});
    }
    let bin = bin_path.display().to_string();
    root.as_object_mut().expect("object").insert(
        "pctx-brain".to_string(),
        json!({
            "SessionStart": [{
                "type": "command",
                "command": format!("{bin} hook session-start --budget 400 --sync-vault"),
                "timeout": 5
            }],
            "PreToolUse": [
                {
                    "matcher": "read_file|view_file",
                    "hooks": [{
                        "type": "command",
                        "command": format!("{bin} hook read-guard --cap 250"),
                        "timeout": 5
                    }]
                },
                {
                    "matcher": "mcp_chrome_devtools_.*|webview_browser|invoke_subagent",
                    "hooks": [{
                        "type": "command",
                        "command": format!("{bin} hook browser-guard --max-script-bytes 4096"),
                        "timeout": 5
                    }]
                },
                {
                    "matcher": "mcp_agy-fast_fast_batch_search|mcp_agy-fast_fast_apply_edits|mcp_agy-fast_fast_run_checks",
                    "hooks": [{
                        "type": "command",
                        "command": format!("{bin} hook cwd-guard"),
                        "timeout": 5
                    }]
                },
                {
                    "matcher": "run_command",
                    "hooks": [{
                        "type": "command",
                        "command": format!("{bin} hook cmd-guard"),
                        "timeout": 5
                    }]
                }
            ],
            "PostToolUse": [
                {
                    "matcher": "edit_file|write_file|apply_edits|replace_file_content|multi_replace_file_content|write_to_file",
                    "hooks": [{
                        "type": "command",
                        "command": format!("{bin} hook post-edit"),
                        "timeout": 5
                    }]
                },
                {
                    "matcher": "mcp_chrome_devtools_.*|webview_browser",
                    "hooks": [{
                        "type": "command",
                        "command": format!("{bin} hook post-browser"),
                        "timeout": 5
                    }]
                }
            ],
            "Stop": [{
                "type": "command",
                "command": format!("{bin} hook stop"),
                "timeout": 5
            }]
        }),
    );
    serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn run_setup(rules_dir: &Path, auto_rule: bool, host: &str) {
    let home = pctx_core::paths::home_dir();
    let adapter = match pctx_core::adapters::resolve_adapter(host, &home) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("pctx setup error: {e}");
            std::process::exit(1);
        }
    };
    let bin_dir = pctx_core::paths::bin_dir();
    let rules_dst = pctx_core::paths::default_rules_dir();
    fs::create_dir_all(&bin_dir).expect("create bin dir");
    fs::create_dir_all(&rules_dst).expect("create rules dir");

    let exe_name = if cfg!(windows) { "pctx.exe" } else { "pctx" };
    let bin_dst = bin_dir.join(exe_name);
    if let Ok(cur_exe) = std::env::current_exe() {
        if cur_exe != bin_dst && fs::copy(&cur_exe, &bin_dst).is_err() && cfg!(windows) {
            let bak = bin_dir.join(format!("{exe_name}.old"));
            let _ = fs::remove_file(&bak);
            if fs::rename(&bin_dst, &bak).is_ok() {
                let _ = fs::copy(&cur_exe, &bin_dst);
            }
        }
    }

    if rules_dir != rules_dst {
        if let Ok(entries) = fs::read_dir(rules_dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_file() {
                    if let Some(name) = p.file_name() {
                        let _ = fs::copy(&p, rules_dst.join(name));
                    }
                }
            }
        }
    }
    for (name, content) in [
        ("profiles.toml", pctx_core::rules::DEFAULT_PROFILES_TOML),
        ("filler.toml", pctx_core::rules::DEFAULT_FILLER_TOML),
        ("entities.toml", pctx_core::rules::DEFAULT_ENTITIES_TOML),
    ] {
        let dst = rules_dst.join(name);
        if !dst.is_file() {
            let _ = fs::write(&dst, content);
        }
    }

    let skill_dir = adapter.skill_dir(&home);
    fs::create_dir_all(&skill_dir).expect("create skill dir");
    fs::write(skill_dir.join("SKILL.md"), EMBEDDED_SKILL).expect("write SKILL.md");

    let mcp_path = adapter.mcp_config_path(&home);
    if let Some(parent) = mcp_path.parent() {
        fs::create_dir_all(parent).expect("create mcp config parent dir");
    }
    let existing_mcp = fs::read_to_string(&mcp_path).unwrap_or_default();
    let merged_mcp = adapter.render_mcp_entry(&existing_mcp, &bin_dst, &rules_dst);
    fs::write(&mcp_path, merged_mcp).expect("write mcp config");

    let hooks_path = adapter.hooks_config_path(&home);
    if let Some(ref hp) = hooks_path {
        if let Some(parent) = hp.parent() {
            fs::create_dir_all(parent).expect("create hooks config parent dir");
        }
        let existing_hooks = fs::read_to_string(hp).unwrap_or_default();
        let merged_hooks = merge_hooks_config(&existing_hooks, &bin_dst);
        fs::write(hp, merged_hooks).expect("write hooks config");
    }

    let rule_doc = if auto_rule {
        adapter.rules_doc_path(&home)
    } else {
        None
    };
    if let Some(ref doc_path) = rule_doc {
        if let Some(parent) = doc_path.parent() {
            fs::create_dir_all(parent).expect("create rules doc parent dir");
        }
        let existing = fs::read_to_string(doc_path).unwrap_or_default();
        let block = "<!-- pctx:auto-start -->\nUse `pctx` v4 (`pctx_code` / `pctx_swarm` / `pctx_browser` / `pctx_vault` / `pctx_skill` / `pctx_handoff` / `pctx_log` / `pctx_policy`), pass `Model=\"Gemini Helium (Low)\"` to browser/light workers, and respect active policy guardrails (`pctx policy status`).\n<!-- pctx:auto-end -->\n";
        if !existing.contains("<!-- pctx:auto-start -->") {
            let updated = if existing.is_empty() {
                block.to_string()
            } else {
                format!("{existing}\n{block}")
            };
            fs::write(doc_path, updated).expect("write rules doc");
        }
    }

    println!("pctx v3 setup complete:");
    println!("  host   : {}", adapter.id());
    println!("  binary : {}", bin_dst.display());
    println!("  rules  : {}", rules_dst.display());
    println!("  skill  : {}", skill_dir.join("SKILL.md").display());
    println!("  mcp    : {}", mcp_path.display());
    if let Some(hp) = hooks_path {
        println!("  hooks  : {}", hp.display());
    }
    if let Some(doc_path) = rule_doc {
        println!("  rule   : {}", doc_path.display());
    }
    let rec = pctx_sidecar::probe::probe_system();
    println!(
        "  probe  : profile={} layer1={} embedding={} reranker={} slm={} est_ram={}MB",
        rec.profile,
        rec.layer1_enabled,
        rec.embedding_model,
        rec.reranker_model,
        rec.slm_model.as_deref().unwrap_or("none"),
        rec.estimated_ram_mb
    );
    println!("           {}", rec.summary);
}

fn run_hook_command(sub: HookCommand) {
    match sub {
        HookCommand::SessionStart {
            workspace,
            budget,
            sync_vault,
            role,
        } => {
            let stdin_json = if workspace.is_none() {
                read_stdin_json_if_piped()
            } else {
                None
            };
            let ws = resolve_workspace(workspace.as_deref(), stdin_json.as_ref());
            match run_session_start_hook_with_vault(&ws, budget, sync_vault, role.as_deref()) {
                Ok(val) => println!(
                    "{}",
                    serde_json::to_string(&val).unwrap_or_else(|_| "{}".into())
                ),
                Err(_) => println!("{{}}"),
            }
        }
        HookCommand::Index { workspace } => {
            let ws = resolve_workspace(workspace.as_deref(), None);
            let _ = run_index(&ws);
        }
        HookCommand::PostEdit { workspace, file } => {
            let stdin_json = if file.is_none() || workspace.is_none() {
                read_stdin_json_if_piped()
            } else {
                None
            };
            let ws = resolve_workspace(workspace.as_deref(), stdin_json.as_ref());
            let _ = run_post_edit(&ws, file.as_deref(), stdin_json.as_ref());
            if let Some(ref val) = stdin_json {
                let err = pctx_core::brain::hook::extract_hook_error_message(val);
                let fp = file
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string())
                    .or_else(|| {
                        val.get("toolCall")
                            .and_then(|tc| tc.get("args"))
                            .and_then(|a| a.get("Path").or_else(|| a.get("path")))
                            .and_then(|s| s.as_str())
                            .map(|s| s.to_string())
                    });
                if let Some(hint) = pctx_core::brain::hook::record_edit_file_outcome(
                    val,
                    fp.as_deref(),
                    err.as_deref(),
                ) {
                    println!(
                        "{}",
                        serde_json::to_string(&hint).unwrap_or_else(|_| "{}".into())
                    );
                    return;
                }
            }
            println!("{{}}");
        }
        HookCommand::Checkpoint { workspace, keep } => {
            let stdin_json = read_stdin_json_if_piped();
            let ws = resolve_workspace(workspace.as_deref(), stdin_json.as_ref());
            let _ = run_checkpoint(&ws, "checkpoint", stdin_json.as_ref(), keep);
            println!("{{}}");
        }
        HookCommand::Stop { workspace, keep } => {
            let stdin_json = read_stdin_json_if_piped();
            let ws = resolve_workspace(workspace.as_deref(), stdin_json.as_ref());
            let _ = run_checkpoint(&ws, "stop", stdin_json.as_ref(), keep);
            println!("{{}}");
        }
        HookCommand::ReadGuard { cap } => {
            if let Some(val) = read_stdin_json_if_piped() {
                if let Some(deny) = evaluate_read_guard(&val, cap) {
                    println!(
                        "{}",
                        serde_json::to_string(&deny)
                            .unwrap_or_else(|_| "{\"decision\":\"allow\"}".into())
                    );
                    return;
                }
            }
            println!("{{\"decision\":\"allow\"}}");
        }
        HookCommand::BrowserGuard { max_script_bytes } => {
            if let Some(val) = read_stdin_json_if_piped() {
                if let Some(deny) = evaluate_browser_guard(&val, max_script_bytes) {
                    println!(
                        "{}",
                        serde_json::to_string(&deny)
                            .unwrap_or_else(|_| "{\"decision\":\"allow\"}".into())
                    );
                    return;
                }
            }
            println!("{{\"decision\":\"allow\"}}");
        }
        HookCommand::PostBrowser => {
            if let Some(val) = read_stdin_json_if_piped() {
                let err = pctx_core::brain::hook::extract_hook_error_message(&val);
                pctx_core::brain::hook::record_browser_tool_outcome(&val, err.as_deref());
            }
            println!("{{}}");
        }
        HookCommand::CwdGuard => {
            if let Some(val) = read_stdin_json_if_piped() {
                if let Some(deny) = pctx_core::brain::hook::evaluate_agy_fast_cwd_guard(&val) {
                    println!(
                        "{}",
                        serde_json::to_string(&deny)
                            .unwrap_or_else(|_| "{\"decision\":\"allow\"}".into())
                    );
                    return;
                }
            }
            println!("{{\"decision\":\"allow\"}}");
        }
        HookCommand::CmdGuard => {
            if let Some(val) = read_stdin_json_if_piped() {
                if let Some(deny) = evaluate_cmd_guard(&val) {
                    println!(
                        "{}",
                        serde_json::to_string(&deny)
                            .unwrap_or_else(|_| "{\"decision\":\"allow\"}".into())
                    );
                    return;
                }
            }
            println!("{{\"decision\":\"allow\"}}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_mcp_config_preserves_existing_servers() {
        let existing = r#"{
  "mcpServers": {
    "context7": { "command": "npx", "args": ["-y", "context7"] }
  }
}"#;
        let out = merge_mcp_config(
            existing,
            Path::new("/home/u/.pctx/bin/pctx"),
            Path::new("/home/u/.pctx/rules"),
        );
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(v["mcpServers"]["context7"].is_object());
        assert_eq!(v["mcpServers"]["pctx"]["args"][0], "serve-mcp");
        assert_eq!(v["mcpServers"]["pctx"]["args"][2], "v4");
    }

    #[test]
    fn merge_hooks_config_registers_v3_guards() {
        let out = merge_hooks_config("{}", Path::new("C:\\bin\\pctx.exe"));
        let v: Value = serde_json::from_str(&out).unwrap();
        let pre = v["pctx-brain"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 4);
        let post = v["pctx-brain"]["PostToolUse"].as_array().unwrap();
        assert_eq!(post.len(), 2);
        assert!(v["pctx-brain"]["SessionStart"].is_array());
        assert!(v["pctx-brain"]["Stop"].is_array());
    }
}
