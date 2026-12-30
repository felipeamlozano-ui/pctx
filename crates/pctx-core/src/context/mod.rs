use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ignore::{WalkBuilder, WalkState};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::compiler::Compiler;
use crate::core::ast::{AstCache, AstSkeletonizer, Blake3Hash};
use crate::core::handoff::{HandoffArtifact, HandoffCompiler, HandoffInput};
use crate::core::math::{
    ContextScorer, HealthBreakdown, OptimalHorizonSolver, ScorerConfig, SolverOutput, TurnTelemetry,
};
use crate::core::packer::{
    ContextCandidate, ContextPacker, DegradationLevel, KvPrefixPacker, PackerConfig, SelectedUnit,
    Tier,
};
use crate::core::ports::{
    ApproxTokenizer, AstParser, FileDiff, SkeletonOutput, SymbolNode, TiktokenTokenizer, Tokenizer,
};
use crate::stages::{
    artifactize::ArtifactizeStage, contract::ContractStage, deentity::DeentityStage,
    normalize::NormalizeStage, scope::ScopeStage,
};
use crate::types::{Ctx, Intent, ProfileConfig, Result, RunMetric, TaskKind};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub id: usize,
    pub path: String,
    pub bytes: usize,
    pub symbols: Vec<String>,
    pub score: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreparedPackage {
    pub refined_prompt: String,
    pub placeholders: BTreeMap<String, String>,
    pub facts: Vec<crate::types::Fact>,
    pub total_repo_files: usize,
    pub total_repo_bytes: usize,
    pub package_bytes: usize,
    pub saved_pct: f64,
    pub index: Vec<FileEntry>,
    pub context_summary: String,
    #[serde(default)]
    pub prefix_cache_hit_ratio: f64,
}

pub fn load_profile(rules_dir: &Path) -> ProfileConfig {
    let path = rules_dir.join("profiles.toml");
    let raw = fs::read_to_string(path)
        .unwrap_or_else(|_| crate::rules::DEFAULT_PROFILES_TOML.to_string());
    toml::from_str::<ProfileConfig>(&raw).unwrap_or_default()
}

pub fn build_economy_compiler(profile: &ProfileConfig) -> Compiler {
    let mut stages: Vec<Box<dyn crate::types::Stage>> = vec![
        Box::new(NormalizeStage),
        Box::new(DeentityStage),
        Box::new(ArtifactizeStage),
    ];
    if profile.active_profile == "strict" {
        stages.push(Box::new(ScopeStage));
        stages.push(Box::new(ContractStage));
    } else if profile.active_profile == "economy" {
        stages.push(Box::new(ContractStage));
    }
    Compiler::new(stages)
}

static RE_PY: OnceLock<Regex> = OnceLock::new();
static RE_RS: OnceLock<Regex> = OnceLock::new();
static RE_DART: OnceLock<Regex> = OnceLock::new();
static RE_JS: OnceLock<Regex> = OnceLock::new();
static RE_MD: OnceLock<Regex> = OnceLock::new();
static METRICS_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[derive(Clone)]
struct CachedFile {
    mtime_ns: u128,
    byte_len: u64,
    rel: String,
    symbols: Vec<String>,
    content: Arc<String>,
}

static WORKSPACE_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedFile>>> = OnceLock::new();
static AST_CACHE: OnceLock<AstCache> = OnceLock::new();
static PREFIX_HASH_CACHE: OnceLock<Mutex<HashMap<PathBuf, Vec<Blake3Hash>>>> = OnceLock::new();
static TOKENIZER: OnceLock<Option<TiktokenTokenizer>> = OnceLock::new();

fn active_tokenizer() -> &'static dyn Tokenizer {
    let maybe = TOKENIZER.get_or_init(|| TiktokenTokenizer::try_new().ok());
    match maybe.as_ref() {
        Some(tok) => tok,
        None => &ApproxTokenizer,
    }
}

struct CachedAstParser<'a> {
    inner: AstSkeletonizer,
    cache: &'a AstCache,
}

impl AstParser for CachedAstParser<'_> {
    fn parse_symbols(&self, language: &str, content: &str) -> Result<Vec<SymbolNode>> {
        let out = self
            .inner
            .skeletonize_cached(language, content, self.cache)?;
        Ok(out.symbols.clone())
    }

    fn skeletonize(&self, language: &str, content: &str) -> Result<SkeletonOutput> {
        let out = self
            .inner
            .skeletonize_cached(language, content, self.cache)?;
        Ok((*out).clone())
    }
}

fn extract_symbols(path: &Path, content: &str) -> Vec<String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let re = match ext {
        "py" => RE_PY.get_or_init(|| {
            Regex::new(r"^\s*(?:async\s+)?(?:def|class)\s+([A-Za-z0-9_]+)").expect("py regex")
        }),
        "rs" => RE_RS.get_or_init(|| {
            Regex::new(r"^\s*(?:pub\s+)?(?:async\s+)?(?:fn|struct|enum|trait)\s+([A-Za-z0-9_]+)")
                .expect("rs regex")
        }),
        "dart" => RE_DART.get_or_init(|| {
            Regex::new(r"^\s*(?:class|abstract\s+class|enum|Future<[^>]+>|void)\s+([A-Za-z0-9_]+)")
                .expect("dart regex")
        }),
        "ts" | "tsx" | "js" | "jsx" => RE_JS.get_or_init(|| {
            Regex::new(
                r"^\s*(?:export\s+)?(?:async\s+)?(?:function|class|const|interface)\s+([A-Za-z0-9_]+)",
            )
            .expect("js regex")
        }),
        "md" => RE_MD.get_or_init(|| Regex::new(r"^#{1,3}\s+(.+)$").expect("md regex")),
        _ => return Vec::new(),
    };
    let mut syms = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        if let Some(caps) = re.captures(line) {
            if let Some(m) = caps.get(1) {
                syms.push(format!("{}@L{}", m.as_str().trim(), idx + 1));
                if syms.len() >= 12 {
                    break;
                }
            }
        }
    }
    syms
}

#[inline]
fn contains_ascii_icase(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    let first = needle[0].to_ascii_lowercase();
    let end = haystack.len() - needle.len();
    for i in 0..=end {
        if haystack[i].to_ascii_lowercase() == first
            && haystack[i..i + needle.len()].eq_ignore_ascii_case(needle)
        {
            return true;
        }
    }
    false
}

#[inline]
fn contains_term_icase(haystack: &str, term: &str) -> bool {
    if term.is_ascii() {
        contains_ascii_icase(haystack.as_bytes(), term.as_bytes())
    } else {
        haystack.to_lowercase().contains(term)
    }
}

fn is_text_ext(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).unwrap_or(""),
        "rs" | "py"
            | "dart"
            | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "md"
            | "toml"
            | "json"
            | "yaml"
            | "yml"
    )
}

pub fn prepare(prompt: &str, ctx: &Ctx) -> Result<PreparedPackage> {
    let started = Instant::now();
    let compiler = build_economy_compiler(&ctx.profile);
    let intent = Intent::new(prompt, TaskKind::Pipeline);
    let compiled = compiler.compile(intent, ctx)?;

    let query_terms: Vec<String> = compiled
        .intent
        .raw
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| w.len() >= 3)
        .map(|w| w.to_lowercase())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    let total_repo_files = AtomicUsize::new(0);
    let total_repo_bytes = AtomicUsize::new(0);
    let entries_mutex: Mutex<Vec<FileEntry>> = Mutex::new(Vec::new());
    let cache = WORKSPACE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let query_terms_ref = &query_terms;
    let workspace_ref = &ctx.workspace;

    WalkBuilder::new(&ctx.workspace)
        .hidden(true)
        .git_ignore(true)
        .build_parallel()
        .run(|| {
            Box::new(|entry_res| {
                let Ok(entry) = entry_res else {
                    return WalkState::Continue;
                };
                let path = entry.path();
                if !path.is_file() || !is_text_ext(path) {
                    return WalkState::Continue;
                }
                let Ok(meta) = fs::metadata(path) else {
                    return WalkState::Continue;
                };
                let byte_len = meta.len();
                let mtime_ns = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);

                let path_buf = path.to_path_buf();
                let cached = cache.lock().ok().and_then(|g| {
                    g.get(&path_buf).and_then(|c| {
                        if c.mtime_ns == mtime_ns && c.byte_len == byte_len {
                            Some(c.clone())
                        } else {
                            None
                        }
                    })
                });

                let (rel, bytes, symbols, content_arc) = if let Some(c) = cached {
                    (c.rel, c.content.len(), c.symbols, c.content)
                } else {
                    let Ok(content) = fs::read_to_string(path) else {
                        return WalkState::Continue;
                    };
                    let bytes = content.len();
                    let rel = path
                        .strip_prefix(workspace_ref)
                        .unwrap_or(path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    let symbols = extract_symbols(path, &content);
                    let content_arc = Arc::new(content);
                    if bytes <= 512 * 1024 {
                        if let Ok(mut g) = cache.lock() {
                            if g.len() < 4000 {
                                g.insert(
                                    path_buf,
                                    CachedFile {
                                        mtime_ns,
                                        byte_len,
                                        rel: rel.clone(),
                                        symbols: symbols.clone(),
                                        content: Arc::clone(&content_arc),
                                    },
                                );
                            }
                        }
                    }
                    (rel, bytes, symbols, content_arc)
                };

                total_repo_files.fetch_add(1, Ordering::Relaxed);
                total_repo_bytes.fetch_add(bytes, Ordering::Relaxed);

                let mut score = 0usize;
                for term in query_terms_ref {
                    if contains_term_icase(&rel, term) {
                        score += 10;
                    }
                    if contains_term_icase(&content_arc, term) {
                        score += 2;
                    }
                }
                if !symbols.is_empty() || score > 0 {
                    if let Ok(mut guard) = entries_mutex.lock() {
                        guard.push(FileEntry {
                            id: 0,
                            path: rel,
                            bytes,
                            symbols,
                            score,
                        });
                    }
                }
                WalkState::Continue
            })
        });

    let total_repo_files = total_repo_files.load(Ordering::Relaxed);
    let total_repo_bytes = total_repo_bytes.load(Ordering::Relaxed);
    let mut entries = entries_mutex.into_inner().unwrap_or_default();

    entries.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
    for (idx, e) in entries.iter_mut().enumerate() {
        e.id = idx;
    }

    let budget = ctx.profile.budget_bytes;
    let tok = active_tokenizer();
    let remaining_bytes = budget.saturating_sub(compiled.intent.raw.len());
    let (summary_lines, kept) = pack_entries_with_knapsack(entries, remaining_bytes, tok);

    let context_summary = summary_lines.join("\n");
    let package_bytes = compiled.intent.raw.len() + context_summary.len();
    let baseline = total_repo_bytes + prompt.len();
    let saved_pct = if baseline > 0 {
        (1.0 - (package_bytes as f64 / baseline as f64)) * 100.0
    } else {
        0.0
    };

    // Compute canonical KV prefix cache hit ratio across prepare() calls.
    let mut units: Vec<SelectedUnit> = Vec::with_capacity(kept.len() + 1);
    units.push(SelectedUnit {
        id: "__prompt__".to_string(),
        path: "__prompt__".to_string(),
        tier: Tier::Immutable,
        level: DegradationLevel::FullFile,
        tokens: tok.count_tokens(&compiled.intent.raw),
        density: f64::INFINITY,
        content: compiled.intent.raw.clone(),
    });
    for (e, line) in kept.iter().zip(summary_lines.iter()) {
        units.push(SelectedUnit {
            id: e.path.clone(),
            path: e.path.clone(),
            tier: Tier::SemiStable,
            level: DegradationLevel::SymbolSummary,
            tokens: tok.count_tokens(line),
            density: e.score as f64,
            content: line.clone(),
        });
    }
    let prefix_store = PREFIX_HASH_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let prev_hashes = prefix_store
        .lock()
        .ok()
        .and_then(|g| g.get(&ctx.workspace).cloned())
        .unwrap_or_default();
    let kv_packed = KvPrefixPacker::pack_canonical(&units, &prev_hashes);
    let prefix_cache_hit_ratio = (kv_packed.prefix_cache_hit_ratio * 100.0).round() / 100.0;
    let new_hashes: Vec<Blake3Hash> = kv_packed.blocks.iter().map(|b| b.prefix_hash).collect();
    if let Ok(mut g) = prefix_store.lock() {
        g.insert(ctx.workspace.clone(), new_hashes);
    }

    let selected_paths: Vec<String> = kept
        .iter()
        .take(8)
        .map(|e| format!("{} ({}B)", e.path, e.bytes))
        .collect();

    log_metric(
        &ctx.workspace,
        &RunMetric {
            timestamp_ms: now_ms(),
            op: "prepare".to_string(),
            profile: ctx.profile.active_profile.clone(),
            raw_bytes: prompt.len(),
            refined_bytes: compiled.intent.raw.len(),
            context_bytes: context_summary.len(),
            total_repo_bytes,
            saved_pct,
            manifest: compiled.intent.manifest.clone(),
            duration_ms: started.elapsed().as_millis(),
            prompt_preview: preview_str(prompt, 160),
            refined_preview: preview_str(&compiled.intent.raw, 240),
            total_repo_files,
            selected_files: kept.len(),
            selected_paths,
            redactions: compiled.intent.placeholders.len(),
            facts_count: compiled.intent.facts.len(),
            budget_bytes: ctx.profile.budget_bytes,
            health_score: None,
            n_star: None,
            remaining_turns: None,
            dominant_factor: None,
            prefix_cache_hit_ratio: Some(prefix_cache_hit_ratio),
        },
    );

    Ok(PreparedPackage {
        refined_prompt: compiled.intent.raw,
        placeholders: compiled.intent.placeholders,
        facts: compiled.intent.facts,
        total_repo_files,
        total_repo_bytes,
        package_bytes,
        saved_pct,
        index: kept,
        context_summary,
        prefix_cache_hit_ratio,
    })
}

pub fn expand_file(
    workspace: &Path,
    rel_path: &str,
    start_line: usize,
    max_lines: usize,
) -> Result<String> {
    let started = Instant::now();
    let rel = Path::new(rel_path);
    if rel.is_absolute()
        || rel
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(crate::types::PctxError::PathEscape(rel_path.to_string()));
    }
    let full = crate::types::ensure_contained(workspace, &workspace.join(rel))?;
    let content = fs::read_to_string(full)?;
    let start = start_line.saturating_sub(1);
    let slice: Vec<String> = content
        .lines()
        .skip(start)
        .take(max_lines)
        .enumerate()
        .map(|(i, l)| format!("{}: {}", start + i + 1, l))
        .collect();
    let out = slice.join("\n");
    let total = content.len();
    let saved_pct = if total > 0 {
        ((1.0 - (out.len() as f64 / total as f64)) * 100.0).max(0.0)
    } else {
        0.0
    };
    log_metric(
        workspace,
        &RunMetric {
            timestamp_ms: now_ms(),
            op: "expand".to_string(),
            profile: "on-demand".to_string(),
            raw_bytes: rel_path.len(),
            refined_bytes: 0,
            context_bytes: out.len(),
            total_repo_bytes: total,
            saved_pct,
            manifest: Default::default(),
            duration_ms: started.elapsed().as_millis(),
            prompt_preview: format!("{rel_path}:L{start_line}+{max_lines}"),
            refined_preview: preview_str(&out, 200),
            total_repo_files: 1,
            selected_files: 1,
            selected_paths: vec![format!("{rel_path} ({total}B)")],
            redactions: 0,
            facts_count: 0,
            budget_bytes: 0,
            health_score: None,
            n_star: None,
            remaining_turns: None,
            dominant_factor: None,
            prefix_cache_hit_ratio: None,
        },
    );
    Ok(out)
}

fn format_entry_line(e: &FileEntry) -> String {
    if e.symbols.is_empty() {
        format!("[#{}] {} ({}B)", e.id, e.path, e.bytes)
    } else {
        format!(
            "[#{}] {} ({}B): {}",
            e.id,
            e.path,
            e.bytes,
            e.symbols.join(", ")
        )
    }
}

fn pack_entries_with_knapsack(
    entries: Vec<FileEntry>,
    remaining_bytes: usize,
    tokenizer: &dyn Tokenizer,
) -> (Vec<String>, Vec<FileEntry>) {
    if entries.is_empty() || remaining_bytes == 0 {
        return (Vec::new(), Vec::new());
    }

    let mut by_path: HashMap<String, FileEntry> = HashMap::with_capacity(entries.len());
    let mut candidates: Vec<ContextCandidate> = Vec::with_capacity(entries.len());
    for e in entries {
        let line = format_entry_line(&e);
        candidates.push(ContextCandidate {
            id: e.path.clone(),
            path: e.path.clone(),
            tier: if e.score >= 10 {
                Tier::Active
            } else {
                Tier::SemiStable
            },
            relevance: (e.score.max(1)) as f64,
            age_turns: 0,
            is_active: false,
            dependencies: Vec::new(),
            full_content: line.clone(),
            skeleton_content: None,
            symbol_summary: line,
        });
        by_path.insert(e.path.clone(), e);
    }

    let budget_tokens = remaining_bytes.div_ceil(4);
    let packer = ContextPacker::new(PackerConfig::default());
    let selected = packer.pack(&candidates, budget_tokens, tokenizer);

    let mut summary_lines = Vec::new();
    let mut kept = Vec::new();
    let mut used_bytes = 0usize;
    for unit in selected {
        if used_bytes + unit.content.len() + 1 > remaining_bytes {
            continue;
        }
        if let Some(entry) = by_path.remove(&unit.path) {
            used_bytes += unit.content.len() + 1;
            summary_lines.push(unit.content);
            kept.push(entry);
        }
    }

    (summary_lines, kept)
}

pub fn skeletonize_workspace_file(workspace: &Path, rel_path: &str) -> Result<String> {
    let rel = Path::new(rel_path);
    if rel.is_absolute()
        || rel
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(crate::types::PctxError::PathEscape(rel_path.to_string()));
    }
    let full = crate::types::ensure_contained(workspace, &workspace.join(rel))?;
    let content = fs::read_to_string(&full)?;
    let ext = full.extension().and_then(|e| e.to_str()).unwrap_or("");
    let lang = AstSkeletonizer::language_for_ext(ext);
    let cache = AST_CACHE.get_or_init(AstCache::new);
    let skel = AstSkeletonizer::new().skeletonize_cached(lang, &content, cache)?;
    Ok(skel.skeleton.clone())
}

pub fn log_restore_metric(
    workspace: &Path,
    profile: &str,
    input_bytes: usize,
    output_bytes: usize,
    placeholders: usize,
    duration_ms: u128,
) {
    log_metric(
        workspace,
        &RunMetric {
            timestamp_ms: now_ms(),
            op: "restore".to_string(),
            profile: profile.to_string(),
            raw_bytes: input_bytes,
            refined_bytes: output_bytes,
            context_bytes: output_bytes,
            total_repo_bytes: input_bytes,
            saved_pct: 0.0,
            manifest: Default::default(),
            duration_ms,
            prompt_preview: format!("restore {placeholders} placeholder(s)"),
            refined_preview: format!("{input_bytes}B -> {output_bytes}B"),
            total_repo_files: 0,
            selected_files: 0,
            selected_paths: Vec::new(),
            redactions: placeholders,
            facts_count: 0,
            budget_bytes: 0,
            health_score: None,
            n_star: None,
            remaining_turns: None,
            dominant_factor: None,
            prefix_cache_hit_ratio: None,
        },
    );
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionEvaluation {
    pub breakdown: HealthBreakdown,
    pub solver: SolverOutput,
}

pub fn load_session_history(workspace: &Path) -> Vec<TurnTelemetry> {
    let path = workspace.join("runs").join("session.jsonl");
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .filter_map(|l| serde_json::from_str::<TurnTelemetry>(l).ok())
        .collect()
}

pub fn record_session_turn(workspace: &Path, mut turn: TurnTelemetry) -> Result<SessionEvaluation> {
    let started = Instant::now();
    let mut history = load_session_history(workspace);
    if turn.turn == 0 {
        turn.turn = history.len() + 1;
    }

    let runs_dir = workspace.join("runs");
    fs::create_dir_all(&runs_dir)?;
    let session_path = runs_dir.join("session.jsonl");
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(session_path)
    {
        if let Ok(mut line) = serde_json::to_string(&turn) {
            line.push('\n');
            let _ = f.write_all(line.as_bytes());
        }
    }

    history.push(turn.clone());
    let cfg = ScorerConfig::default();
    let scorer = ContextScorer::new(cfg.clone());
    let solver = OptimalHorizonSolver::new(cfg);

    let breakdowns = scorer.evaluate_series(&history);
    let breakdown = breakdowns
        .last()
        .cloned()
        .ok_or_else(|| crate::types::PctxError::Stage("empty session history".into()))?;
    let solver_out = solver
        .solve(&history, &breakdowns)
        .ok_or_else(|| crate::types::PctxError::Stage("solver returned None".into()))?;

    let remaining = solver_out.n_star.saturating_sub(solver_out.current_turn);
    let dom = format!("{:?}", breakdown.dominant_factor);
    log_metric(
        workspace,
        &RunMetric {
            timestamp_ms: now_ms(),
            op: "session_tick".to_string(),
            profile: "n_star".to_string(),
            raw_bytes: turn.t_used,
            refined_bytes: turn.t_used.saturating_sub(turn.t_stale),
            context_bytes: turn.t_used,
            total_repo_bytes: turn.t_used,
            saved_pct: 0.0,
            manifest: Default::default(),
            duration_ms: started.elapsed().as_millis(),
            prompt_preview: format!(
                "turn {} | H={:.2} | N*={}",
                breakdown.turn, breakdown.health_score, solver_out.n_star
            ),
            refined_preview: format!("dom={dom} remaining={remaining}"),
            total_repo_files: turn.active_files.len(),
            selected_files: turn.active_files.len(),
            selected_paths: turn.active_files.clone(),
            redactions: 0,
            facts_count: turn.ast_symbols.len(),
            budget_bytes: 0,
            health_score: Some(breakdown.health_score),
            n_star: Some(solver_out.n_star),
            remaining_turns: Some(remaining),
            dominant_factor: Some(dom),
            prefix_cache_hit_ratio: None,
        },
    );

    Ok(SessionEvaluation {
        breakdown,
        solver: solver_out,
    })
}

pub fn compile_workspace_handoff(
    workspace: &Path,
    next_step: &str,
    max_tokens: usize,
) -> Result<HandoffArtifact> {
    let history = load_session_history(workspace);
    let turn = history.len();
    let mut active_files: Vec<String> = Vec::new();
    let mut active_symbols: Vec<String> = Vec::new();
    let mut diagnostics: Vec<String> = Vec::new();

    for h in history.iter().rev().take(4) {
        for f in &h.active_files {
            if !active_files.contains(f) {
                active_files.push(f.clone());
            }
        }
        for s in &h.ast_symbols {
            if !active_symbols.contains(s) {
                active_symbols.push(s.clone());
            }
        }
        if diagnostics.is_empty() && !h.diagnostics.is_empty() {
            diagnostics = h.diagnostics.clone();
        }
    }

    let mut workspace_files = Vec::new();
    for rel in &active_files {
        let full = workspace.join(rel);
        if let Ok(content) = fs::read_to_string(&full) {
            let ext = full.extension().and_then(|e| e.to_str()).unwrap_or("");
            let lang = AstSkeletonizer::language_for_ext(ext).to_string();
            workspace_files.push((rel.clone(), lang, content));
        }
    }

    let cache = AST_CACHE.get_or_init(AstCache::new);
    let ast = CachedAstParser {
        inner: AstSkeletonizer::new(),
        cache,
    };
    let tok = active_tokenizer();
    let input = HandoffInput {
        session_id: workspace
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("pctx")
            .to_string(),
        turn,
        user_turns: Vec::new(),
        net_diffs: Vec::<FileDiff>::new(),
        workspace_files,
        active_files,
        active_symbols,
        last_build_passed: if diagnostics.is_empty() {
            Some(true)
        } else {
            Some(false)
        },
        last_build_log: if diagnostics.is_empty() {
            None
        } else {
            Some(diagnostics.join("\n"))
        },
        next_step: next_step.to_string(),
        target_max_tokens: max_tokens,
    };

    Ok(HandoffCompiler.compile(&input, &ast, tok))
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn preview_str(s: &str, max_chars: usize) -> String {
    let clean = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = clean.chars().take(max_chars).collect();
    if clean.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

fn log_metric(workspace: &Path, metric: &RunMetric) {
    let lock = METRICS_LOCK.get_or_init(|| Mutex::new(()));
    let _guard = lock.lock().ok();
    let runs_dir = workspace.join("runs");
    if fs::create_dir_all(&runs_dir).is_err() {
        return;
    }
    let path = runs_dir.join("metrics.jsonl");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        if let Ok(mut line) = serde_json::to_string(metric) {
            line.push('\n');
            let _ = f.write_all(line.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::PctxError;

    #[test]
    fn expand_file_rejects_parent_dir_escape() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("pctx_expand_dotdot_{nanos}"));
        let ws = base.join("ws");
        fs::create_dir_all(&ws).unwrap();
        fs::write(base.join("secret.txt"), "top secret\n").unwrap();

        let err = expand_file(&ws, "../secret.txt", 1, 10).unwrap_err();
        assert!(
            matches!(err, PctxError::PathEscape(_)),
            "unexpected err: {err}"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn expand_file_rejects_symlink_escape() {
        use std::os::unix::fs::symlink;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("pctx_expand_sym_{nanos}"));
        let ws = base.join("ws");
        fs::create_dir_all(&ws).unwrap();
        let secret = base.join("secret.txt");
        fs::write(&secret, "top secret\n").unwrap();
        symlink(&secret, ws.join("escape.txt")).unwrap();

        let err = expand_file(&ws, "escape.txt", 1, 10).unwrap_err();
        assert!(
            matches!(err, PctxError::PathEscape(_)),
            "unexpected err: {err}"
        );

        let _ = fs::remove_dir_all(&base);
    }
}
