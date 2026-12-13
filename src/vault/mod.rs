pub mod frontmatter;
pub mod ops;
pub mod sync;
pub mod tasks;

use std::path::{Path, PathBuf};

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
