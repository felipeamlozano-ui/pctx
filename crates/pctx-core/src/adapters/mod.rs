use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// Abstraction over supported AI coding hosts (Antigravity, Claude Code, Cursor, Codex, Windsurf).
pub trait HostAdapter: Send + Sync {
    /// Stable identifier used by `--host <id>`.
    fn id(&self) -> &'static str;

    /// Returns true if this host appears to be installed under `home`.
    fn detect(&self, home: &Path) -> bool;

    /// Path to the host's MCP server configuration file.
    fn mcp_config_path(&self, home: &Path) -> PathBuf;

    /// Optional path to the host's hooks configuration file.
    fn hooks_config_path(&self, home: &Path) -> Option<PathBuf>;

    /// Directory where the `pctx` skill (`SKILL.md`) should be installed.
    fn skill_dir(&self, home: &Path) -> PathBuf;

    /// Optional path to the host's global instructions/rules markdown file.
    fn rules_doc_path(&self, _home: &Path) -> Option<PathBuf> {
        None
    }

    /// Merge the `pctx` MCP server entry into the existing config file content.
    fn render_mcp_entry(&self, existing_raw: &str, bin_path: &Path, rules_path: &Path) -> String;
}

/// Merge a standard JSON `mcpServers.pctx` entry while preserving existing servers.
pub fn merge_json_mcp_entry(existing_raw: &str, bin_path: &Path, _rules_path: &Path) -> String {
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

/// Merge a TOML `[mcp_servers.pctx]` entry (used by Codex) while preserving existing tables.
pub fn merge_toml_mcp_entry(existing_raw: &str, bin_path: &Path, _rules_path: &Path) -> String {
    let mut doc: toml::Value = if existing_raw.trim().is_empty() {
        toml::Value::Table(toml::map::Map::new())
    } else {
        toml::from_str(existing_raw).unwrap_or_else(|_| toml::Value::Table(toml::map::Map::new()))
    };
    if !doc.is_table() {
        doc = toml::Value::Table(toml::map::Map::new());
    }
    let root = doc.as_table_mut().expect("table");
    let servers = root
        .entry("mcp_servers".to_string())
        .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
    if !servers.is_table() {
        *servers = toml::Value::Table(toml::map::Map::new());
    }
    let mut entry = toml::map::Map::new();
    entry.insert(
        "command".to_string(),
        toml::Value::String(bin_path.display().to_string()),
    );
    entry.insert(
        "args".to_string(),
        toml::Value::Array(vec![
            toml::Value::String("serve-mcp".to_string()),
            toml::Value::String("--profile".to_string()),
            toml::Value::String("v4".to_string()),
        ]),
    );
    servers
        .as_table_mut()
        .expect("mcp_servers table")
        .insert("pctx".to_string(), toml::Value::Table(entry));
    toml::to_string_pretty(&doc).unwrap_or_default()
}

pub struct AntigravityAdapter;

impl HostAdapter for AntigravityAdapter {
    fn id(&self) -> &'static str {
        "antigravity"
    }

    fn detect(&self, home: &Path) -> bool {
        home.join(".gemini").join("config").is_dir()
            || home.join(".gemini").join("antigravity").is_dir()
    }

    fn mcp_config_path(&self, home: &Path) -> PathBuf {
        home.join(".gemini").join("config").join("mcp_config.json")
    }

    fn hooks_config_path(&self, home: &Path) -> Option<PathBuf> {
        Some(home.join(".gemini").join("config").join("hooks.json"))
    }

    fn skill_dir(&self, home: &Path) -> PathBuf {
        home.join(".gemini")
            .join("config")
            .join("skills")
            .join("pctx")
    }

    fn rules_doc_path(&self, home: &Path) -> Option<PathBuf> {
        Some(home.join(".gemini").join("config").join("GEMINI.md"))
    }

    fn render_mcp_entry(&self, existing_raw: &str, bin_path: &Path, rules_path: &Path) -> String {
        merge_json_mcp_entry(existing_raw, bin_path, rules_path)
    }
}

pub struct ClaudeCodeAdapter;

impl HostAdapter for ClaudeCodeAdapter {
    fn id(&self) -> &'static str {
        "claude-code"
    }

    fn detect(&self, home: &Path) -> bool {
        home.join(".claude").is_dir() || home.join(".claude.json").is_file()
    }

    fn mcp_config_path(&self, home: &Path) -> PathBuf {
        home.join(".claude.json")
    }

    fn hooks_config_path(&self, home: &Path) -> Option<PathBuf> {
        Some(home.join(".claude").join("settings.json"))
    }

    fn skill_dir(&self, home: &Path) -> PathBuf {
        home.join(".claude").join("skills").join("pctx")
    }

    fn rules_doc_path(&self, home: &Path) -> Option<PathBuf> {
        Some(home.join(".claude").join("CLAUDE.md"))
    }

    fn render_mcp_entry(&self, existing_raw: &str, bin_path: &Path, rules_path: &Path) -> String {
        merge_json_mcp_entry(existing_raw, bin_path, rules_path)
    }
}

pub struct CursorAdapter;

impl HostAdapter for CursorAdapter {
    fn id(&self) -> &'static str {
        "cursor"
    }

    fn detect(&self, home: &Path) -> bool {
        home.join(".cursor").is_dir()
    }

    fn mcp_config_path(&self, home: &Path) -> PathBuf {
        home.join(".cursor").join("mcp.json")
    }

    fn hooks_config_path(&self, _home: &Path) -> Option<PathBuf> {
        None
    }

    fn skill_dir(&self, home: &Path) -> PathBuf {
        home.join(".cursor").join("skills").join("pctx")
    }

    fn render_mcp_entry(&self, existing_raw: &str, bin_path: &Path, rules_path: &Path) -> String {
        merge_json_mcp_entry(existing_raw, bin_path, rules_path)
    }
}

pub struct CodexAdapter;

impl HostAdapter for CodexAdapter {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn detect(&self, home: &Path) -> bool {
        home.join(".codex").is_dir()
    }

    fn mcp_config_path(&self, home: &Path) -> PathBuf {
        home.join(".codex").join("config.toml")
    }

    fn hooks_config_path(&self, _home: &Path) -> Option<PathBuf> {
        None
    }

    fn skill_dir(&self, home: &Path) -> PathBuf {
        home.join(".codex").join("skills").join("pctx")
    }

    fn render_mcp_entry(&self, existing_raw: &str, bin_path: &Path, rules_path: &Path) -> String {
        merge_toml_mcp_entry(existing_raw, bin_path, rules_path)
    }
}

pub struct WindsurfAdapter;

impl HostAdapter for WindsurfAdapter {
    fn id(&self) -> &'static str {
        "windsurf"
    }

    fn detect(&self, home: &Path) -> bool {
        home.join(".codeium").join("windsurf").is_dir() || home.join(".codeium").is_dir()
    }

    fn mcp_config_path(&self, home: &Path) -> PathBuf {
        home.join(".codeium")
            .join("windsurf")
            .join("mcp_config.json")
    }

    fn hooks_config_path(&self, _home: &Path) -> Option<PathBuf> {
        None
    }

    fn skill_dir(&self, home: &Path) -> PathBuf {
        home.join(".codeium")
            .join("windsurf")
            .join("skills")
            .join("pctx")
    }

    fn render_mcp_entry(&self, existing_raw: &str, bin_path: &Path, rules_path: &Path) -> String {
        merge_json_mcp_entry(existing_raw, bin_path, rules_path)
    }
}

/// All registered host adapters in auto-detection priority order.
pub fn all_adapters() -> Vec<Box<dyn HostAdapter>> {
    vec![
        Box::new(AntigravityAdapter),
        Box::new(ClaudeCodeAdapter),
        Box::new(CursorAdapter),
        Box::new(CodexAdapter),
        Box::new(WindsurfAdapter),
    ]
}

/// Return all host adapters detected under `home`.
pub fn detect_adapters(home: &Path) -> Vec<Box<dyn HostAdapter>> {
    all_adapters()
        .into_iter()
        .filter(|a| a.detect(home))
        .collect()
}

/// Resolve a host adapter by CLI flag value (`auto|antigravity|claude-code|cursor|codex|windsurf`).
///
/// For `auto`, returns the first detected host adapter, falling back to `AntigravityAdapter`
/// if none are detected so `pctx setup` never fails.
pub fn resolve_adapter(
    spec: &str,
    home: &Path,
) -> std::result::Result<Box<dyn HostAdapter>, String> {
    let norm = spec.trim().to_ascii_lowercase();
    match norm.as_str() {
        "auto" | "" => Ok(detect_adapters(home)
            .into_iter()
            .next()
            .unwrap_or_else(|| Box::new(AntigravityAdapter))),
        "antigravity" | "agy" => Ok(Box::new(AntigravityAdapter)),
        "claude-code" | "claude" => Ok(Box::new(ClaudeCodeAdapter)),
        "cursor" => Ok(Box::new(CursorAdapter)),
        "codex" => Ok(Box::new(CodexAdapter)),
        "windsurf" => Ok(Box::new(WindsurfAdapter)),
        other => Err(format!(
            "unknown host '{other}' (expected one of: auto, antigravity, claude-code, cursor, codex, windsurf)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pctx_adapters_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolve_adapter_auto_falls_back_to_antigravity() {
        let home = temp_home("empty");
        let adapter = resolve_adapter("auto", &home).unwrap();
        assert_eq!(adapter.id(), "antigravity");
        assert!(adapter.mcp_config_path(&home).ends_with("mcp_config.json"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn resolve_adapter_auto_detects_claude_and_cursor() {
        let home = temp_home("claude");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        assert_eq!(resolve_adapter("auto", &home).unwrap().id(), "claude-code");
        let _ = std::fs::remove_dir_all(&home);

        let home2 = temp_home("cursor");
        std::fs::create_dir_all(home2.join(".cursor")).unwrap();
        assert_eq!(resolve_adapter("auto", &home2).unwrap().id(), "cursor");
        let _ = std::fs::remove_dir_all(&home2);
    }

    #[test]
    fn resolve_adapter_explicit_ids_and_unknown() {
        let home = temp_home("explicit");
        for id in ["antigravity", "claude-code", "cursor", "codex", "windsurf"] {
            assert_eq!(resolve_adapter(id, &home).unwrap().id(), id);
        }
        assert!(resolve_adapter("nonexistent", &home).is_err());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn render_mcp_entry_json_and_toml_preserve_existing() {
        let bin = Path::new("/usr/local/bin/pctx");
        let rules = Path::new("/home/u/.pctx/rules");

        let json_out = AntigravityAdapter.render_mcp_entry(
            r#"{"mcpServers":{"other":{"command":"echo"}}}"#,
            bin,
            rules,
        );
        let jv: Value = serde_json::from_str(&json_out).unwrap();
        assert!(jv["mcpServers"]["other"].is_object());
        assert_eq!(jv["mcpServers"]["pctx"]["command"], "/usr/local/bin/pctx");
        assert_eq!(
            jv["mcpServers"]["pctx"]["args"],
            json!(["serve-mcp", "--profile", "v4"])
        );

        let toml_out =
            CodexAdapter.render_mcp_entry("[mcp_servers.other]\ncommand = \"echo\"\n", bin, rules);
        let tv: toml::Value = toml::from_str(&toml_out).unwrap();
        assert!(tv["mcp_servers"]["other"].is_table());
        assert_eq!(
            tv["mcp_servers"]["pctx"]["command"].as_str(),
            Some("/usr/local/bin/pctx")
        );
        assert_eq!(
            tv["mcp_servers"]["pctx"]["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["serve-mcp", "--profile", "v4"]
        );

        for adapter in all_adapters() {
            let rendered = adapter.render_mcp_entry("", bin, rules);
            if adapter.id() == "codex" {
                let tv: toml::Value = toml::from_str(&rendered).unwrap();
                assert_eq!(
                    tv["mcp_servers"]["pctx"]["args"][1].as_str(),
                    Some("--profile"),
                    "adapter {} missing --profile",
                    adapter.id()
                );
                assert_eq!(
                    tv["mcp_servers"]["pctx"]["args"][2].as_str(),
                    Some("v4"),
                    "adapter {} must emit v4 profile",
                    adapter.id()
                );
            } else {
                let jv: Value = serde_json::from_str(&rendered).unwrap();
                assert_eq!(
                    jv["mcpServers"]["pctx"]["args"],
                    json!(["serve-mcp", "--profile", "v4"]),
                    "adapter {} must emit v4 profile",
                    adapter.id()
                );
            }
        }
    }
}
