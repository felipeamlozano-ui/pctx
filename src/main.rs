use std::path::PathBuf;

use clap::{Parser, Subcommand};

use pctx::context::{expand_file, load_profile, prepare};
use pctx::mcp::run_stdio_server;
use pctx::types::Ctx;
use pctx::web::serve_panel;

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
    ServeMcp,
    Panel {
        #[arg(long, default_value_t = 7878)]
        port: u16,
    },
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    let cli = Cli::parse();
    let rules_dir = cli
        .rules
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("rules"));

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
            let slice = expand_file(&cli.workspace, &path, start, lines).expect("expand failed");
            println!("{slice}");
        }
        Command::ServeMcp => {
            run_stdio_server(cli.workspace, rules_dir).expect("mcp server failed");
        }
        Command::Panel { port } => {
            serve_panel(cli.workspace, rules_dir, port)
                .await
                .expect("panel failed");
        }
    }
}
