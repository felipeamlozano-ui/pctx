use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::time::Instant;

use serde_json::{json, Value};

use crate::context::{expand_file, load_profile, log_restore_metric, prepare};
use crate::stages::restore::RestoreStage;
use crate::types::{Ctx, Intent, Result, TaskKind};

pub fn run_stdio_server(default_workspace: PathBuf, rules_dir: PathBuf) -> Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");

        let resp = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "pctx", "version": "0.1.0" }
                }
            }),
            "notifications/initialized" => continue,
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tool_schemas() }
            }),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or(Value::Null);
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(Value::Null);
                let out = dispatch_tool(name, &args, &default_workspace, &rules_dir);
                json!({ "jsonrpc": "2.0", "id": id, "result": out })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "method not found" }
            }),
        };

        writeln!(stdout, "{}", serde_json::to_string(&resp)?)?;
        stdout.flush()?;
    }
    Ok(())
}

fn tool_schemas() -> Value {
    json!([
        {
            "name": "pctx_prepare",
            "description": "Refine prompt, redact secrets, and pack budget-capped workspace symbol index.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": { "type": "string" },
                    "workspace": { "type": "string" }
                },
                "required": ["prompt"]
            }
        },
        {
            "name": "pctx_expand",
            "description": "Read a specific line slice from a workspace file on demand.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "start_line": { "type": "integer" },
                    "max_lines": { "type": "integer" },
                    "workspace": { "type": "string" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "pctx_restore",
            "description": "Restore @E1@ placeholders in final output using placeholder map.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string" },
                    "placeholders": { "type": "object" }
                },
                "required": ["text", "placeholders"]
            }
        }
    ])
}

fn dispatch_tool(name: &str, args: &Value, default_ws: &PathBuf, rules_dir: &PathBuf) -> Value {
    let ws = args
        .get("workspace")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(|| default_ws.clone());

    match name {
        "pctx_prepare" => {
            let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("");
            let ctx = Ctx {
                workspace: ws,
                rules_dir: rules_dir.clone(),
                artifact_path: None,
                profile: load_profile(rules_dir),
            };
            match prepare(prompt, &ctx) {
                Ok(pkg) => text_result(&serde_json::to_string_pretty(&pkg).unwrap_or_default()),
                Err(e) => text_result(&format!("error: {e}")),
            }
        }
        "pctx_expand" => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or("");
            let start = args.get("start_line").and_then(Value::as_u64).unwrap_or(1) as usize;
            let max_l = args.get("max_lines").and_then(Value::as_u64).unwrap_or(45) as usize;
            match expand_file(&ws, path, start, max_l) {
                Ok(slice) => text_result(&slice),
                Err(e) => text_result(&format!("error: {e}")),
            }
        }
        "pctx_restore" => {
            let started = Instant::now();
            let text = args.get("text").and_then(Value::as_str).unwrap_or("");
            let mut intent = Intent::new("", TaskKind::Explain);
            if let Some(obj) = args.get("placeholders").and_then(Value::as_object) {
                for (k, v) in obj {
                    if let Some(s) = v.as_str() {
                        intent.placeholders.insert(k.clone(), s.to_string());
                    }
                }
            }
            let restored = RestoreStage::restore_text(text, &intent);
            let prof = load_profile(rules_dir);
            log_restore_metric(
                &ws,
                &prof.active_profile,
                text.len(),
                restored.len(),
                intent.placeholders.len(),
                started.elapsed().as_millis(),
            );
            text_result(&restored)
        }
        _ => text_result("unknown tool"),
    }
}

fn text_result(s: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": s }] })
}
