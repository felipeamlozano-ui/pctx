use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const POLICY_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_LOCALE: &str = "en-US";
pub const DEFAULT_CONTEXT_SLICE_MAX_TOKENS: usize = 3500;
pub const DEFAULT_HANDOFF_MAX_TOKENS: usize = 1500;
pub const DEFAULT_BROWSER_SNAPSHOT_MAX_TOKENS: usize = 800;
pub const DEFAULT_MAX_EXPANDED_LINES: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PolicyPreset {
    Observe,
    Balanced,
    #[default]
    Economy,
    Fortress,
}

impl PolicyPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Observe => "observe",
            Self::Balanced => "balanced",
            Self::Economy => "economy",
            Self::Fortress => "fortress",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyBudgets {
    pub context_slice_max_tokens: usize,
    pub handoff_max_tokens: usize,
    pub browser_snapshot_max_tokens: usize,
    pub max_expanded_lines: usize,
}

impl Default for PolicyBudgets {
    fn default() -> Self {
        Self {
            context_slice_max_tokens: DEFAULT_CONTEXT_SLICE_MAX_TOKENS,
            handoff_max_tokens: DEFAULT_HANDOFF_MAX_TOKENS,
            browser_snapshot_max_tokens: DEFAULT_BROWSER_SNAPSHOT_MAX_TOKENS,
            max_expanded_lines: DEFAULT_MAX_EXPANDED_LINES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyGuards {
    pub read_guard: bool,
    pub cmd_guard: bool,
    pub browser_guard: bool,
    pub ast_outline_first: bool,
    pub log_fold_auto: bool,
}

impl Default for PolicyGuards {
    fn default() -> Self {
        Self::economy()
    }
}

impl PolicyGuards {
    fn observe() -> Self {
        Self {
            read_guard: false,
            cmd_guard: false,
            browser_guard: false,
            ast_outline_first: false,
            log_fold_auto: false,
        }
    }

    fn balanced() -> Self {
        Self {
            read_guard: false,
            cmd_guard: false,
            browser_guard: false,
            ast_outline_first: false,
            log_fold_auto: true,
        }
    }

    fn economy() -> Self {
        Self {
            read_guard: true,
            cmd_guard: true,
            browser_guard: true,
            ast_outline_first: true,
            log_fold_auto: true,
        }
    }

    fn fortress() -> Self {
        Self::economy()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyIsolation {
    pub block_secrets: bool,
    pub isolate_skills: bool,
    pub deentity_reversible: bool,
    pub enforce_light_subagents: bool,
}

impl Default for PolicyIsolation {
    fn default() -> Self {
        Self::economy()
    }
}

impl PolicyIsolation {
    fn observe() -> Self {
        Self {
            block_secrets: false,
            isolate_skills: false,
            deentity_reversible: false,
            enforce_light_subagents: false,
        }
    }

    fn balanced() -> Self {
        Self {
            block_secrets: true,
            isolate_skills: false,
            deentity_reversible: false,
            enforce_light_subagents: false,
        }
    }

    fn economy() -> Self {
        Self {
            block_secrets: true,
            isolate_skills: true,
            deentity_reversible: false,
            enforce_light_subagents: true,
        }
    }

    fn fortress() -> Self {
        Self {
            block_secrets: true,
            isolate_skills: true,
            deentity_reversible: true,
            enforce_light_subagents: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyAcl {
    pub allowed_roots: Vec<String>,
    pub readonly_paths: Vec<String>,
    pub denied_paths: Vec<String>,
}

impl PolicyAcl {
    fn default_denied_paths() -> Vec<String> {
        vec![
            ".env".to_string(),
            ".env.*".to_string(),
            "*.pem".to_string(),
            "*.key".to_string(),
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Policy {
    pub schema_version: u32,
    pub preset: PolicyPreset,
    pub locale: String,
    pub budgets: PolicyBudgets,
    pub guards: PolicyGuards,
    pub isolation: PolicyIsolation,
    pub acl: PolicyAcl,
}

impl Default for Policy {
    fn default() -> Self {
        Self::for_preset(PolicyPreset::Economy)
    }
}

impl Policy {
    /// Constructs a policy initialized with the canonical defaults for `preset`.
    pub fn for_preset(preset: PolicyPreset) -> Self {
        let (guards, isolation, acl) = match preset {
            PolicyPreset::Observe => (
                PolicyGuards::observe(),
                PolicyIsolation::observe(),
                PolicyAcl::default(),
            ),
            PolicyPreset::Balanced => (
                PolicyGuards::balanced(),
                PolicyIsolation::balanced(),
                PolicyAcl {
                    denied_paths: PolicyAcl::default_denied_paths(),
                    ..PolicyAcl::default()
                },
            ),
            PolicyPreset::Economy => (
                PolicyGuards::economy(),
                PolicyIsolation::economy(),
                PolicyAcl {
                    denied_paths: PolicyAcl::default_denied_paths(),
                    ..PolicyAcl::default()
                },
            ),
            PolicyPreset::Fortress => (
                PolicyGuards::fortress(),
                PolicyIsolation::fortress(),
                PolicyAcl {
                    denied_paths: {
                        let mut paths = PolicyAcl::default_denied_paths();
                        paths.push("secrets/**".to_string());
                        paths.push(".ssh/**".to_string());
                        paths
                    },
                    ..PolicyAcl::default()
                },
            ),
        };

        Self {
            schema_version: POLICY_SCHEMA_VERSION,
            preset,
            locale: DEFAULT_LOCALE.to_string(),
            budgets: PolicyBudgets::default(),
            guards,
            isolation,
            acl,
        }
    }

    /// Returns the workspace policy path (`<workspace>/.pctx/policy.toml`).
    pub fn workspace_path(workspace: &Path) -> PathBuf {
        workspace.join(".pctx").join("policy.toml")
    }

    /// Loads policy using precedence:
    /// `PolicyPreset::Economy` defaults < global `config_dir()/config.toml` < `<workspace>/.pctx/policy.toml`.
    pub fn load_for_workspace(workspace: &Path) -> Self {
        let global_path = crate::paths::config_dir().join("config.toml");
        let workspace_path = Self::workspace_path(workspace);
        Self::load_with_paths(global_path.as_path(), workspace_path.as_path())
    }

    /// Loads policy from explicit global and workspace TOML paths.
    pub fn load_with_paths(global_path: &Path, workspace_path: &Path) -> Self {
        let global_raw = fs::read_to_string(global_path).ok();
        let workspace_raw = fs::read_to_string(workspace_path).ok();

        let global_tbl = global_raw
            .as_deref()
            .and_then(|s| toml::from_str::<toml::Value>(s).ok());
        let workspace_tbl = workspace_raw
            .as_deref()
            .and_then(|s| toml::from_str::<toml::Value>(s).ok());

        let preset = workspace_tbl
            .as_ref()
            .and_then(extract_preset)
            .or_else(|| global_tbl.as_ref().and_then(extract_preset))
            .unwrap_or(PolicyPreset::Economy);

        let mut base = toml::Value::try_from(Self::for_preset(preset))
            .expect("Policy must serialize to TOML value");

        if let Some(ref g) = global_tbl {
            merge_toml(&mut base, g);
        }
        if let Some(ref w) = workspace_tbl {
            merge_toml(&mut base, w);
        }

        base.try_into::<Policy>()
            .unwrap_or_else(|_| Self::for_preset(preset))
    }

    /// Atomically persists `policy` to `<workspace>/.pctx/policy.toml` using a
    /// same-directory temporary file, `sync_all`, and rename.
    pub fn save_atomic(workspace: &Path, policy: &Policy) -> io::Result<PathBuf> {
        let target = Self::workspace_path(workspace);
        let dir = target
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid policy path"))?;
        fs::create_dir_all(dir)?;

        let serialized = toml::to_string_pretty(policy)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_name = format!(".policy.toml.tmp.{}.{}", std::process::id(), nanos);
        let tmp_path = dir.join(tmp_name);

        let write_result = (|| -> io::Result<()> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(serialized.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, &target)?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        Ok(target)
    }

    /// Renders a concise, localized explanation of the effective policy.
    pub fn explain(&self) -> String {
        if self.locale.to_ascii_lowercase().starts_with("pt") {
            format!(
                "Política pctx (schema v{schema})\n\
                 preset: {preset} | locale: {locale}\n\
                 budgets: slice={slice} tok, handoff={handoff} tok, browser={browser} tok, max_lines={lines}\n\
                 guards: read={read}, cmd={cmd}, browser={bguard}, ast_outline={ast}, log_fold={fold}\n\
                 isolation: block_secrets={sec}, isolate_skills={skills}, deentity_reversible={deent}, light_subagents={sub}\n\
                 acl: allowed_roots={allowed:?}, readonly={ro:?}, denied={denied:?}",
                schema = self.schema_version,
                preset = self.preset.as_str(),
                locale = self.locale,
                slice = self.budgets.context_slice_max_tokens,
                handoff = self.budgets.handoff_max_tokens,
                browser = self.budgets.browser_snapshot_max_tokens,
                lines = self.budgets.max_expanded_lines,
                read = self.guards.read_guard,
                cmd = self.guards.cmd_guard,
                bguard = self.guards.browser_guard,
                ast = self.guards.ast_outline_first,
                fold = self.guards.log_fold_auto,
                sec = self.isolation.block_secrets,
                skills = self.isolation.isolate_skills,
                deent = self.isolation.deentity_reversible,
                sub = self.isolation.enforce_light_subagents,
                allowed = self.acl.allowed_roots,
                ro = self.acl.readonly_paths,
                denied = self.acl.denied_paths,
            )
        } else {
            format!(
                "pctx policy (schema v{schema})\n\
                 preset: {preset} | locale: {locale}\n\
                 budgets: slice={slice} tok, handoff={handoff} tok, browser={browser} tok, max_lines={lines}\n\
                 guards: read={read}, cmd={cmd}, browser={bguard}, ast_outline={ast}, log_fold={fold}\n\
                 isolation: block_secrets={sec}, isolate_skills={skills}, deentity_reversible={deent}, light_subagents={sub}\n\
                 acl: allowed_roots={allowed:?}, readonly={ro:?}, denied={denied:?}",
                schema = self.schema_version,
                preset = self.preset.as_str(),
                locale = self.locale,
                slice = self.budgets.context_slice_max_tokens,
                handoff = self.budgets.handoff_max_tokens,
                browser = self.budgets.browser_snapshot_max_tokens,
                lines = self.budgets.max_expanded_lines,
                read = self.guards.read_guard,
                cmd = self.guards.cmd_guard,
                bguard = self.guards.browser_guard,
                ast = self.guards.ast_outline_first,
                fold = self.guards.log_fold_auto,
                sec = self.isolation.block_secrets,
                skills = self.isolation.isolate_skills,
                deent = self.isolation.deentity_reversible,
                sub = self.isolation.enforce_light_subagents,
                allowed = self.acl.allowed_roots,
                ro = self.acl.readonly_paths,
                denied = self.acl.denied_paths,
            )
        }
    }

    /// Returns `true` if `rel` matches any configured `denied_paths` pattern.
    pub fn is_path_denied(&self, rel: &str) -> bool {
        let norm = normalize_rel_path(rel);
        self.acl
            .denied_paths
            .iter()
            .any(|pattern| path_matches_pattern(&norm, pattern))
    }

    /// Returns `true` if `rel` matches any configured `readonly_paths` pattern.
    pub fn is_path_readonly(&self, rel: &str) -> bool {
        let norm = normalize_rel_path(rel);
        self.acl
            .readonly_paths
            .iter()
            .any(|pattern| path_matches_pattern(&norm, pattern))
    }
}

fn extract_preset(value: &toml::Value) -> Option<PolicyPreset> {
    let raw = value.get("preset")?.as_str()?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "observe" => Some(PolicyPreset::Observe),
        "balanced" => Some(PolicyPreset::Balanced),
        "economy" => Some(PolicyPreset::Economy),
        "fortress" => Some(PolicyPreset::Fortress),
        _ => None,
    }
}

fn merge_toml(base: &mut toml::Value, overlay: &toml::Value) {
    match (base, overlay) {
        (toml::Value::Table(base_map), toml::Value::Table(overlay_map)) => {
            for (k, v) in overlay_map {
                match base_map.get_mut(k) {
                    Some(existing) if existing.is_table() && v.is_table() => {
                        merge_toml(existing, v);
                    }
                    _ => {
                        base_map.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (base_slot, overlay_val) => {
            *base_slot = overlay_val.clone();
        }
    }
}

fn normalize_rel_path(path: &str) -> String {
    let mut s = path.replace('\\', "/");
    while let Some(stripped) = s.strip_prefix("./") {
        s = stripped.to_string();
    }
    while let Some(stripped) = s.strip_prefix('/') {
        s = stripped.to_string();
    }
    s
}

fn path_matches_pattern(norm_path: &str, raw_pattern: &str) -> bool {
    let pat = normalize_rel_path(raw_pattern.trim());
    if pat.is_empty() {
        return false;
    }

    // Trailing slash matches directory and everything beneath it.
    if let Some(dir) = pat.strip_suffix('/') {
        return norm_path == dir || norm_path.starts_with(&format!("{dir}/"));
    }

    // Trailing `/**` matches everything inside the prefix directory (and the dir itself).
    if let Some(prefix) = pat.strip_suffix("/**") {
        return norm_path == prefix || norm_path.starts_with(&format!("{prefix}/"));
    }

    // Direct wildcard/glob match against full relative path.
    if glob_match(&pat, norm_path) {
        return true;
    }

    // Patterns without `/` (like `.env`, `.env.*`, `*.pem`) also match basename anywhere.
    if !pat.contains('/') {
        if let Some(basename) = norm_path.rsplit('/').next() {
            if glob_match(&pat, basename) {
                return true;
            }
        }
    }

    false
}

/// Simple glob matcher supporting `*` (non-`/` chars), `**` (any chars), and `?`.
fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_match_chars(&p, &t)
}

fn glob_match_chars(p: &[char], t: &[char]) -> bool {
    match (p.first(), t.first()) {
        (None, None) => true,
        (Some('*'), _) => {
            if p.get(1) == Some(&'*') {
                // Consume consecutive `*` as `**` matching across `/`
                let mut idx = 2;
                while p.get(idx) == Some(&'*') {
                    idx += 1;
                }
                if p.get(idx) == Some(&'/') {
                    // `**/` matches zero or more path segments
                    if glob_match_chars(&p[idx + 1..], t) {
                        return true;
                    }
                    if !t.is_empty() {
                        return glob_match_chars(p, &t[1..]);
                    }
                    return false;
                }
                // Trailing or inline `**`
                glob_match_chars(&p[idx..], t)
                    || (!t.is_empty() && glob_match_chars(p, &t[1..]))
            } else {
                // Single `*` matches zero or more non-`/` characters
                glob_match_chars(&p[1..], t)
                    || (!t.is_empty() && t[0] != '/' && glob_match_chars(p, &t[1..]))
            }
        }
        (Some('?'), Some(tc)) if *tc != '/' => glob_match_chars(&p[1..], &t[1..]),
        (Some(pc), Some(tc)) if pc == tc => glob_match_chars(&p[1..], &t[1..]),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir {
        dir: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "pctx_policy_test_{label}_{}_{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self { dir }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn preset_defaults_match_contract() {
        let observe = Policy::for_preset(PolicyPreset::Observe);
        assert_eq!(observe.schema_version, 1);
        assert_eq!(observe.preset, PolicyPreset::Observe);
        assert!(!observe.guards.read_guard);
        assert!(!observe.guards.cmd_guard);
        assert!(!observe.guards.browser_guard);
        assert!(!observe.guards.ast_outline_first);
        assert!(!observe.guards.log_fold_auto);
        assert!(!observe.isolation.block_secrets);
        assert!(!observe.isolation.isolate_skills);
        assert!(!observe.isolation.deentity_reversible);
        assert!(!observe.isolation.enforce_light_subagents);

        let balanced = Policy::for_preset(PolicyPreset::Balanced);
        assert_eq!(balanced.preset, PolicyPreset::Balanced);
        assert!(!balanced.guards.read_guard);
        assert!(!balanced.guards.cmd_guard);
        assert!(!balanced.guards.browser_guard);
        assert!(!balanced.guards.ast_outline_first);
        assert!(balanced.guards.log_fold_auto);
        assert!(balanced.isolation.block_secrets);
        assert!(!balanced.isolation.isolate_skills);
        assert!(!balanced.isolation.deentity_reversible);
        assert!(!balanced.isolation.enforce_light_subagents);

        let economy = Policy::default();
        assert_eq!(economy.preset, PolicyPreset::Economy);
        assert!(economy.guards.read_guard);
        assert!(economy.guards.cmd_guard);
        assert!(economy.guards.browser_guard);
        assert!(economy.guards.ast_outline_first);
        assert!(economy.guards.log_fold_auto);
        assert!(economy.isolation.block_secrets);
        assert!(economy.isolation.isolate_skills);
        assert!(!economy.isolation.deentity_reversible);
        assert!(economy.isolation.enforce_light_subagents);
        assert_eq!(economy.budgets.context_slice_max_tokens, 3500);
        assert_eq!(economy.budgets.handoff_max_tokens, 1500);
        assert_eq!(economy.budgets.browser_snapshot_max_tokens, 800);
        assert_eq!(economy.budgets.max_expanded_lines, 60);

        let fortress = Policy::for_preset(PolicyPreset::Fortress);
        assert_eq!(fortress.preset, PolicyPreset::Fortress);
        assert!(fortress.guards.read_guard);
        assert!(fortress.guards.cmd_guard);
        assert!(fortress.guards.browser_guard);
        assert!(fortress.guards.ast_outline_first);
        assert!(fortress.guards.log_fold_auto);
        assert!(fortress.isolation.block_secrets);
        assert!(fortress.isolation.isolate_skills);
        assert!(fortress.isolation.deentity_reversible);
        assert!(fortress.isolation.enforce_light_subagents);
    }

    #[test]
    fn toml_roundtrip_preserves_all_fields() {
        let mut policy = Policy::for_preset(PolicyPreset::Fortress);
        policy.locale = "pt-BR".to_string();
        policy.budgets.context_slice_max_tokens = 2000;
        policy.acl.allowed_roots = vec!["src".to_string(), "crates".to_string()];
        policy.acl.readonly_paths = vec!["Cargo.lock".to_string()];
        policy.acl.denied_paths = vec![".env".to_string(), "keys/**".to_string()];

        let encoded = toml::to_string_pretty(&policy).expect("serialize policy");
        assert!(encoded.contains("preset = \"fortress\""));
        let decoded: Policy = toml::from_str(&encoded).expect("deserialize policy");
        assert_eq!(decoded, policy);
    }

    #[test]
    fn load_precedence_defaults_global_workspace() {
        let tmp = TempDir::new("precedence");
        let global = tmp.dir.join("config.toml");
        let ws = tmp.dir.join("workspace");
        let ws_policy = Policy::workspace_path(&ws);
        fs::create_dir_all(ws_policy.parent().unwrap()).unwrap();

        // Missing files -> Economy default
        let loaded = Policy::load_with_paths(&global, &ws_policy);
        assert_eq!(loaded.preset, PolicyPreset::Economy);

        // Global sets balanced + custom locale + budget
        fs::write(
            &global,
            r#"
preset = "balanced"
locale = "pt-BR"

[budgets]
context_slice_max_tokens = 4200
max_expanded_lines = 80
"#,
        )
        .unwrap();

        let from_global = Policy::load_with_paths(&global, &ws_policy);
        assert_eq!(from_global.preset, PolicyPreset::Balanced);
        assert_eq!(from_global.locale, "pt-BR");
        assert!(from_global.guards.log_fold_auto);
        assert!(!from_global.guards.read_guard);
        assert_eq!(from_global.budgets.context_slice_max_tokens, 4200);
        assert_eq!(from_global.budgets.max_expanded_lines, 80);

        // Workspace overrides preset to fortress and tweaks max_expanded_lines only
        fs::write(
            &ws_policy,
            r#"
preset = "fortress"

[budgets]
max_expanded_lines = 40
"#,
        )
        .unwrap();

        let from_ws = Policy::load_with_paths(&global, &ws_policy);
        assert_eq!(from_ws.preset, PolicyPreset::Fortress);
        assert_eq!(from_ws.locale, "pt-BR");
        assert_eq!(from_ws.budgets.context_slice_max_tokens, 4200);
        assert_eq!(from_ws.budgets.max_expanded_lines, 40);
        assert!(from_ws.isolation.deentity_reversible);
        assert!(from_ws.guards.read_guard);
    }

    #[test]
    fn save_atomic_writes_valid_toml_without_temp_leftovers() {
        let tmp = TempDir::new("save_atomic");
        let policy = Policy::for_preset(PolicyPreset::Balanced);
        let saved_path = Policy::save_atomic(&tmp.dir, &policy).expect("save_atomic");

        assert_eq!(saved_path, Policy::workspace_path(&tmp.dir));
        assert!(saved_path.exists());

        let raw = fs::read_to_string(&saved_path).expect("read saved policy");
        let decoded: Policy = toml::from_str(&raw).expect("parse saved policy");
        assert_eq!(decoded, policy);

        let entries: Vec<_> = fs::read_dir(saved_path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(entries, vec!["policy.toml".to_string()]);
    }

    #[test]
    fn acl_denied_and_readonly_matching() {
        let mut policy = Policy::for_preset(PolicyPreset::Fortress);
        policy.acl.readonly_paths = vec![
            "Cargo.lock".to_string(),
            "docs/".to_string(),
            "generated/**/*.rs".to_string(),
        ];

        assert!(policy.is_path_denied(".env"));
        assert!(policy.is_path_denied("./apps/web/.env.local"));
        assert!(policy.is_path_denied("certs\\prod.pem"));
        assert!(policy.is_path_denied("secrets/api/token.json"));
        assert!(!policy.is_path_denied("src/main.rs"));

        assert!(policy.is_path_readonly("Cargo.lock"));
        assert!(policy.is_path_readonly("docs/architecture.md"));
        assert!(policy.is_path_readonly("generated/v1/schema.rs"));
        assert!(!policy.is_path_readonly("src/policy.rs"));
    }

    #[test]
    fn explain_supports_en_and_pt() {
        let mut policy = Policy::for_preset(PolicyPreset::Economy);
        assert!(policy.explain().contains("pctx policy (schema v1)"));
        assert!(policy.explain().contains("preset: economy"));

        policy.locale = "pt-BR".to_string();
        assert!(policy.explain().contains("Política pctx (schema v1)"));
        assert!(policy.explain().contains("preset: economy"));
    }
}
