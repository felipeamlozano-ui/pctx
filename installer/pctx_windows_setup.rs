//! Self-contained Windows installer for pctx v4 (Polymorphic MCP + Policy Presets + Mini-LSP).
//! Embeds workspace-root `target/release/pctx.exe` (built via `cargo build --release -p pctx-cli`),
//! isolates the Obsidian vault structure, checks environment prerequisites, installs the binary
//! atomically, and runs `pctx setup` (which emits `--profile v4` MCP entries) + initial vault sync.
//!
//! Cross-platform notes (`pctx_core::paths`):
//! - Home dir resolves `USERPROFILE` (fallback `HOME`) on Windows and `HOME` (fallback `USERPROFILE`) on Unix.
//! - Daemon session token is written atomically to `%USERPROFILE%\.pctx\daemon.token` on Windows
//!   (`~/.pctx/daemon.token` on Unix, mode `0600`).
//! - Runtime rules live under `%USERPROFILE%\.pctx\rules` (`~/.pctx/rules` on Unix).
//! - Platform config/data dirs use `%APPDATA%\pctx` / `%LOCALAPPDATA%\pctx` on Windows and
//!   XDG dirs (or `~/Library/Application Support/pctx` on macOS) elsewhere.

use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

// Cargo workspace root binary emitted by `cargo build --release -p pctx-cli`.
const PAYLOAD_PCTX_EXE: &[u8] = include_bytes!("../target/release/pctx.exe");

const DEFAULT_RULES_MD: &str = r#"---
type: global
id: core-rules
scope: global
status: active
priority: 1
---
# Regras Globais Consolidadas (`pctx` v4)

1. **Comunicação & Shell:** respostas concisas. No Windows, usar PowerShell 5.1 (`;`, nunca `&&`/`||`).
2. **Leitura econômica:** localizar antes de ler (`pctx_code` com `action="recall"` / `"skeleton"` / `"callers"` / `"callees"` / `"impact"` / `"tests"`); expandir fatias com `action="expand"` (<= 200 linhas).
3. **Browser:** preferir `pctx_browser(action="run_playbook" | "run_recipe")` com snapshots podados em vez de chamadas manuais em sequência.
4. **Grafo & Memória:** usar o grafo Mini-LSP local persistente do `pctx` junto com `pctx_vault` (`board`, `task_update`, `brief`, `checkpoint`, `remember`) e `pctx_swarm`.
5. **Política & Compactação:** checar o preset ativo via `pctx_policy(action="status" | "explain")` (`observe`/`balanced`/`economy`/`fortress`) e usar `pctx_handoff` / `/compact` ao fechar marcos longos.
6. **Logs & Diffs:** compactar saídas extensas com `pctx_log(action="fold" | "diff_summary")`.
"#;

const DEFAULT_BROWSER_PROTOCOL_MD: &str = r#"---
type: global
id: browser-protocol
scope: global
status: active
priority: 2
---
# Protocolo Browser

- Usar `Model="Gemini Helium (Low)"` (ou `medium` / `flash_lite`). `high`/`xhigh`/`flash` são bloqueados pelo `browser-guard` salvo `[allow-heavy-model]`.
- Consolidar fluxos multi-etapa em `pctx_browser(action="run_playbook" | "run_recipe")`.
- Máx. 8 chamadas `wait_for` (`timeout <= 15000ms`). 2 erros consecutivos de Chrome/timeout abrem o circuit-breaker.
"#;

const DEFAULT_BRIEF_MD: &str = r#"---
type: brief
id: default-orchestrator-brief
scope: project:_default:role:orchestrator
project: _default
role: orchestrator
status: active
priority: 2
---
# Brief — Orchestrator (`_default`)

Workspace inicial isolado para projetos gerenciados pelo `pctx` v4 + Obsidian Vault.
"#;

fn user_home() -> PathBuf {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn daemon_token_path(home: &Path) -> PathBuf {
    home.join(".pctx").join("daemon.token")
}

fn check_command_exists(cmd: &str) -> bool {
    Command::new("where")
        .arg(cmd)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn write_if_missing(path: &Path, content: &str) -> io::Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)?;
    Ok(true)
}

fn install_binary_atomic(dest: &Path) -> io::Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::write(dest, PAYLOAD_PCTX_EXE) {
        Ok(()) => Ok(()),
        Err(_) => {
            // Binary is likely locked by a running MCP server; rename out of the way.
            let bak = dest.with_extension("exe.old");
            let _ = fs::remove_file(&bak);
            fs::rename(dest, &bak)?;
            fs::write(dest, PAYLOAD_PCTX_EXE)
        }
    }
}

fn setup_vault_structure(vault_dir: &Path) -> io::Result<usize> {
    let dirs = [
        vault_dir.join("00_global"),
        vault_dir
            .join("01_projects")
            .join("_default")
            .join("roles")
            .join("orchestrator"),
        vault_dir.join("02_skills"),
        vault_dir.join(".pctx"),
    ];
    for d in &dirs {
        fs::create_dir_all(d)?;
    }
    let mut created = 0usize;
    if write_if_missing(
        &vault_dir.join("00_global").join("rules.md"),
        DEFAULT_RULES_MD,
    )? {
        created += 1;
    }
    if write_if_missing(
        &vault_dir.join("00_global").join("browser-protocol.md"),
        DEFAULT_BROWSER_PROTOCOL_MD,
    )? {
        created += 1;
    }
    if write_if_missing(
        &vault_dir
            .join("01_projects")
            .join("_default")
            .join("roles")
            .join("orchestrator")
            .join("brief.md"),
        DEFAULT_BRIEF_MD,
    )? {
        created += 1;
    }
    Ok(created)
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let home = user_home();
    let mut bin_dir = home.join(".gemini").join("bin");
    let mut vault_dir = home.join("PctxVault");
    let mut auto_rule = true;
    let mut quiet = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => {
                println!("pctx-windows-setup.exe — Instalador universal auto-contido do pctx v4");
                println!("Uso:");
                println!("  pctx-windows-setup.exe [--bin-dir <DIR>] [--vault-dir <DIR>] [--no-auto-rule] [--quiet]");
                println!("Notas:");
                println!("  Binario embutido: target/release/pctx.exe (workspace: cargo build --release -p pctx-cli)");
                println!(
                    "  Perfil MCP padrao: serve-mcp --profile v4 (8 ferramentas polimorficas)"
                );
                println!("  Token do daemon: {}", daemon_token_path(&home).display());
                return;
            }
            "--bin-dir" => {
                if let Some(v) = args.get(i + 1) {
                    bin_dir = PathBuf::from(v);
                    i += 1;
                }
            }
            "--vault-dir" => {
                if let Some(v) = args.get(i + 1) {
                    vault_dir = PathBuf::from(v);
                    i += 1;
                }
            }
            "--no-auto-rule" => auto_rule = false,
            "--quiet" | "-q" => quiet = true,
            _ => {}
        }
        i += 1;
    }

    let log = |msg: &str| {
        if !quiet {
            println!("{msg}");
        }
    };

    log("====================================================");
    log("  pctx v4 — Instalador Universal Windows            ");
    log("====================================================");

    // 1. Check prerequisites
    let has_git = check_command_exists("git");
    let has_ps = check_command_exists("powershell") || check_command_exists("pwsh");
    log(&format!(
        "[1/4] Pre-requisitos: git={} | powershell={}",
        has_git, has_ps
    ));

    // 2. Isolate Obsidian Vault structure (never overwrites existing files)
    let created_notes = match setup_vault_structure(&vault_dir) {
        Ok(n) => n,
        Err(e) => {
            eprintln!(
                "Erro ao criar estrutura do vault em {}: {e}",
                vault_dir.display()
            );
            std::process::exit(1);
        }
    };
    log(&format!(
        "[2/4] Vault isolado em {} ({} nota(s) inicial(is) criada(s))",
        vault_dir.display(),
        created_notes
    ));

    // 3. Extract & install pctx.exe atomically
    let bin_dst = bin_dir.join("pctx.exe");
    if let Err(e) = install_binary_atomic(&bin_dst) {
        eprintln!("Erro ao instalar binario em {}: {e}", bin_dst.display());
        std::process::exit(1);
    }
    log(&format!(
        "[3/4] Binario instalado em {} ({:.2} MB)",
        bin_dst.display(),
        PAYLOAD_PCTX_EXE.len() as f64 / (1024.0 * 1024.0)
    ));

    // 4. Configure MCP (--profile v4), hooks, skill & initial vault sync
    let mut setup_cmd = Command::new(&bin_dst);
    setup_cmd.arg("setup");
    if auto_rule {
        setup_cmd.arg("--auto-rule");
    }
    let status = setup_cmd.status();
    match status {
        Ok(s) if s.success() => log("[4/4] MCP (--profile v4) + hooks + skill configurados."),
        Ok(s) => {
            eprintln!("Aviso: `pctx setup` retornou status {s}");
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("Erro ao executar `pctx setup`: {e}");
            std::process::exit(1);
        }
    }

    let _ = Command::new(&bin_dst)
        .arg("--workspace")
        .arg(&vault_dir)
        .arg("sync")
        .status();

    log("");
    log("Instalacao concluida! Comandos rapidos:");
    log("  pctx probe");
    log("  pctx policy status");
    log("  pctx daemon");
    log(&format!(
        "  daemon.token: {} (pctx_core::paths)",
        daemon_token_path(&home).display()
    ));
    let _ = io::stdout().flush();
}
