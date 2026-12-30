pub mod frontmatter;
pub mod ops;
pub mod sync;
pub mod tasks;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct GraphifyProjectBinding {
    #[serde(alias = "repositoryId")]
    pub repository_id: String,
    #[serde(alias = "fullName")]
    pub full_name: Option<String>,
    #[serde(alias = "defaultBranch")]
    pub default_branch: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProjectsConfig {
    #[serde(default = "default_proj")]
    default: String,
    #[serde(default)]
    mappings: Vec<ProjectMapping>,
    #[serde(default)]
    graphify: HashMap<String, GraphifyProjectBinding>,
}

#[derive(Debug, Deserialize)]
struct ProjectMapping {
    pattern: String,
    project: String,
}

fn default_proj() -> String {
    "_default".to_string()
}

pub fn resolve_vault_dir(explicit: Option<&Path>) -> PathBuf {
    if let Some(p) = explicit {
        return p.to_path_buf();
    }
    if let Ok(env_p) = std::env::var("PCTX_VAULT") {
        if !env_p.trim().is_empty() {
            return PathBuf::from(env_p);
        }
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("PctxVault")
}

pub fn resolve_project(vault_dir: &Path, workspace: &Path, explicit: Option<&str>) -> String {
    if let Some(p) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return p.to_ascii_lowercase();
    }
    if let Ok(env_p) = std::env::var("PCTX_PROJECT") {
        if !env_p.trim().is_empty() {
            return env_p.trim().to_ascii_lowercase();
        }
    }

    let cfg_path = vault_dir.join(".pctx").join("projects.json");
    let Ok(raw) = fs::read_to_string(&cfg_path) else {
        return "_default".to_string();
    };
    let Ok(cfg) = serde_json::from_str::<ProjectsConfig>(&raw) else {
        return "_default".to_string();
    };

    let ws_str = workspace.to_string_lossy().to_ascii_lowercase();
    for m in cfg.mappings {
        if simple_glob_ci(&m.pattern.to_ascii_lowercase(), &ws_str) {
            return m.project.to_ascii_lowercase();
        }
    }
    cfg.default.to_ascii_lowercase()
}

pub fn resolve_project_graphify(vault_dir: &Path, project: &str) -> Option<GraphifyProjectBinding> {
    let cfg_path = vault_dir.join(".pctx").join("projects.json");
    let raw = fs::read_to_string(&cfg_path).ok()?;
    let cfg = serde_json::from_str::<ProjectsConfig>(&raw).ok()?;
    cfg.graphify.get(&project.trim().to_ascii_lowercase()).cloned()
}

fn simple_glob_ci(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return true;
    }
    let mut pos = 0usize;
    for part in parts {
        if let Some(found) = text[pos..].find(part) {
            pos += found + part.len();
        } else {
            return false;
        }
    }
    true
}
