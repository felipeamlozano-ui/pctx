use std::fs;
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use serde_json::{json, Value};

use pctx::brain::hook::{
    evaluate_read_guard, read_stdin_json_if_piped, resolve_workspace, run_checkpoint, run_index,
    run_post_edit, run_session_start_hook_with_vault,
};
use pctx::brain::store::{format_recall_compact, BrainStore, RecallKind};
use pctx::context::{
    compile_workspace_handoff, expand_file, load_profile, prepare, record_session_turn,
};
use pctx::core::math::TurnTelemetry;
use pctx::mcp::{run_stdio_server_with_profile, McpProfile};
use pctx::types::Ctx;
use pctx::vault::ops::{append_checkpoint_atomic, brief_for_role, recall_vault};
use pctx::vault::{resolve_project, resolve_vault_dir};
use pctx::vault::sync::sync_vault;
use pctx::web::serve_panel;

const EMBEDDED_SKILL: &str = include_str!("../skills/pctx/SKILL.md");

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
        #[arg(long, default_value = "minimal")]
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
}

fn main() {
    let cli = Cli::parse();
    let rules_dir = cli
        .rules
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("rules"));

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
        Command::Setup { auto_rule } => {
            run_setup(&rules_dir, auto_rule);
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
            let store = BrainStore::open_readonly(&cli.workspace).expect("open brain.db");
            let out = brief_for_role(store.conn(), &proj, &role, budget).unwrap_or_else(|_| {
                let mut rw = BrainStore::open(&cli.workspace).expect("open brain.db");
                let _ = sync_vault(rw.conn_mut(), &vdir);
                brief_for_role(rw.conn(), &proj, &role, budget).expect("brief failed")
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
    }
}

fn user_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn merge_mcp_config(existing_raw: &str, bin_path: &Path, rules_path: &Path) -> String {
    let mut root: Value = if existing_raw.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(existing_raw).unwrap_or_else(|_| json!({}))
    };
    if !root.is_object() {
        root = json!({});
    }
    let obj = root.as_object_mut().expect("object");
    let servers = obj
        .entry("mcpServers")
        .or_insert_with(|| json!({}));
    if !servers.is_object() {
        *servers = json!({});
    }
    servers.as_object_mut().expect("servers object").insert(
        "pctx".to_string(),
        json!({
            "command": bin_path.display().to_string(),
            "args": [
                "--rules",
                rules_path.display().to_string(),
                "serve-mcp"
            ]
        }),
    );
    serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn run_setup(rules_dir: &Path, auto_rule: bool) {
    let home = user_home();
    let pctx_root = home.join(".pctx");
    let bin_dir = pctx_root.join("bin");
    let rules_dst = pctx_root.join("rules");
    fs::create_dir_all(&bin_dir).expect("create ~/.pctx/bin");
    fs::create_dir_all(&rules_dst).expect("create ~/.pctx/rules");

    let exe_name = if cfg!(windows) { "pctx.exe" } else { "pctx" };
    let bin_dst = bin_dir.join(exe_name);
    if let Ok(cur_exe) = std::env::current_exe() {
        if cur_exe != bin_dst {
            let _ = fs::copy(&cur_exe, &bin_dst);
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

    let agy_cfg = home.join(".gemini").join("config");
    let skill_dir = agy_cfg.join("skills").join("pctx");
    fs::create_dir_all(&skill_dir).expect("create skill dir");
    fs::write(skill_dir.join("SKILL.md"), EMBEDDED_SKILL).expect("write SKILL.md");

    let mcp_path = agy_cfg.join("mcp_config.json");
    let existing_mcp = fs::read_to_string(&mcp_path).unwrap_or_default();
    let merged_mcp = merge_mcp_config(&existing_mcp, &bin_dst, &rules_dst);
    fs::write(&mcp_path, merged_mcp).expect("write mcp_config.json");

    if auto_rule {
        let gemini_md = agy_cfg.join("GEMINI.md");
        let existing = fs::read_to_string(&gemini_md).unwrap_or_default();
        let block = "<!-- pctx:auto-start -->\nWhen exploring or modifying any repository on this machine, invoke the `pctx` workflow (`pctx_prepare` -> `pctx_expand` -> `pctx_restore`) before reading full files.\n<!-- pctx:auto-end -->\n";
        if !existing.contains("<!-- pctx:auto-start -->") {
            let updated = if existing.is_empty() {
                block.to_string()
            } else {
                format!("{existing}\n{block}")
            };
            fs::write(&gemini_md, updated).expect("write GEMINI.md");
        }
    }

    println!("pctx setup complete:");
    println!("  binary : {}", bin_dst.display());
    println!("  rules  : {}", rules_dst.display());
    println!("  skill  : {}", skill_dir.join("SKILL.md").display());
    println!("  mcp    : {}", mcp_path.display());
    if auto_rule {
        println!("  rule   : {}", agy_cfg.join("GEMINI.md").display());
    }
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
                Ok(val) => println!("{}", serde_json::to_string(&val).unwrap_or_else(|_| "{}".into())),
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
                    println!("{}", serde_json::to_string(&deny).unwrap_or_else(|_| "{\"decision\":\"allow\"}".into()));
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
        assert_eq!(v["mcpServers"]["pctx"]["args"][2], "serve-mcp");
    }
}
