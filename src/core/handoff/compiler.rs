use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::core::packer::LogEntropyFolder;
use crate::core::ports::{AstParser, FileDiff, SymbolNode, Tokenizer};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandoffInput {
    pub session_id: String,
    pub turn: usize,
    pub user_turns: Vec<String>,
    pub net_diffs: Vec<FileDiff>,
    /// `(path, language, content)` for active/modified and 1-hop neighbor files.
    pub workspace_files: Vec<(String, String, String)>,
    pub active_files: Vec<String>,
    pub active_symbols: Vec<String>,
    pub last_build_passed: Option<bool>,
    pub last_build_log: Option<String>,
    pub next_step: String,
    pub target_max_tokens: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionFrontier {
    pub last_build_passed: Option<bool>,
    pub folded_error_or_status: String,
    pub next_step: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandoffSnapshot {
    pub session_id: String,
    pub turn: usize,
    pub rho_fidelity: f64,
    pub estimated_tokens: usize,
    pub invariants: Vec<String>,
    pub net_diffs: Vec<FileDiff>,
    pub ast_neighborhood: BTreeMap<String, Vec<SymbolNode>>,
    pub execution_frontier: ExecutionFrontier,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandoffArtifact {
    pub snapshot: HandoffSnapshot,
    pub markdown: String,
}

#[derive(Debug, Clone, Default)]
pub struct HandoffCompiler;

impl HandoffCompiler {
    pub fn compile(
        &self,
        input: &HandoffInput,
        ast_parser: &dyn AstParser,
        tokenizer: &dyn Tokenizer,
    ) -> HandoffArtifact {
        let invariants = extract_invariants(&input.user_turns);

        // Parse symbols for active files and find 1-hop neighbors that reference active symbols.
        let mut ast_neighborhood: BTreeMap<String, Vec<SymbolNode>> = BTreeMap::new();
        let active_file_set: BTreeSet<&str> =
            input.active_files.iter().map(String::as_str).collect();
        let active_sym_set: BTreeSet<&str> =
            input.active_symbols.iter().map(String::as_str).collect();

        for (path, lang, content) in &input.workspace_files {
            let is_active_file = active_file_set.contains(path.as_str());
            let refs_active_sym = active_sym_set
                .iter()
                .any(|sym| !sym.is_empty() && content.contains(sym));

            if is_active_file || refs_active_sym {
                if let Ok(syms) = ast_parser.parse_symbols(lang, content) {
                    if !syms.is_empty() {
                        ast_neighborhood.insert(path.clone(), syms);
                    }
                }
            }
        }

        let folded_status = match (input.last_build_passed, input.last_build_log.as_deref()) {
            (Some(true), log) => {
                LogEntropyFolder::fold_build_log(input.turn, log.unwrap_or(""), true)
            }
            (Some(false), Some(log)) => LogEntropyFolder::fold_build_log(input.turn, log, false),
            (Some(false), None) => format!("[BUILD_FAIL @ turn {}]", input.turn),
            (None, Some(log)) => LogEntropyFolder::fold_repetitive_lines(log),
            (None, None) => "no build recorded".to_string(),
        };

        let frontier = ExecutionFrontier {
            last_build_passed: input.last_build_passed,
            folded_error_or_status: folded_status,
            next_step: input.next_step.clone(),
        };

        // Consolidate net diffs deterministically by path, dropping empty diffs.
        let mut diff_map: BTreeMap<String, FileDiff> = BTreeMap::new();
        for d in &input.net_diffs {
            if d.hunks.is_empty() && d.added_lines == 0 && d.removed_lines == 0 {
                continue;
            }
            diff_map.insert(d.path.clone(), d.clone());
        }
        let mut net_diffs: Vec<FileDiff> = diff_map.into_values().collect();

        // Enforce target_max_tokens (default ~1500) by trimming lower-priority diff hunks if needed.
        let max_tokens = if input.target_max_tokens == 0 {
            1500
        } else {
            input.target_max_tokens
        };

        let mut snapshot = HandoffSnapshot {
            session_id: input.session_id.clone(),
            turn: input.turn,
            rho_fidelity: 0.0,
            estimated_tokens: 0,
            invariants,
            net_diffs: net_diffs.clone(),
            ast_neighborhood,
            execution_frontier: frontier,
        };

        let mut md = render_markdown(&snapshot);
        let mut est = tokenizer.count_tokens(&md);
        while est > max_tokens && !net_diffs.is_empty() {
            // Trim hunks from the largest diff first, or drop trailing diff
            if let Some(last) = net_diffs.last_mut() {
                if last.hunks.len() > 1 {
                    last.hunks.pop();
                } else {
                    net_diffs.pop();
                }
            }
            snapshot.net_diffs = net_diffs.clone();
            md = render_markdown(&snapshot);
            est = tokenizer.count_tokens(&md);
        }

        snapshot.rho_fidelity = compute_fidelity(
            &input.active_files,
            &input.active_symbols,
            &snapshot.net_diffs,
            &snapshot.ast_neighborhood,
        );
        snapshot.estimated_tokens = est;
        let final_md = render_markdown(&snapshot);

        HandoffArtifact {
            snapshot,
            markdown: final_md,
        }
    }
}

fn extract_invariants(user_turns: &[String]) -> Vec<String> {
    const MARKERS: &[&str] = &[
        "must ",
        "never ",
        "always ",
        "do not ",
        "don't ",
        "invariant",
        "constraint",
        "nunca ",
        "sempre ",
        "deve ",
        "proibido",
        "obrigatório",
        "regra:",
    ];
    let mut seen = BTreeSet::new();
    for turn in user_turns {
        for line in turn.lines() {
            let trimmed = line.trim();
            if trimmed.len() < 8 {
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();
            if MARKERS.iter().any(|m| lower.contains(m)) {
                seen.insert(trimmed.chars().take(180).collect::<String>());
            }
        }
    }
    seen.into_iter().take(16).collect()
}

fn compute_fidelity(
    active_files: &[String],
    active_symbols: &[String],
    net_diffs: &[FileDiff],
    ast_neighborhood: &BTreeMap<String, Vec<SymbolNode>>,
) -> f64 {
    let total = active_files.len() + active_symbols.len();
    if total == 0 {
        return 1.0;
    }

    let mut covered = 0usize;
    for f in active_files {
        if ast_neighborhood.contains_key(f) || net_diffs.iter().any(|d| &d.path == f) {
            covered += 1;
        }
    }
    for sym in active_symbols {
        if ast_neighborhood
            .values()
            .any(|nodes| nodes.iter().any(|n| n.name == *sym))
        {
            covered += 1;
        }
    }
    (covered as f64 / (total as f64 + 1e-9)).clamp(0.0, 1.0)
}

fn render_markdown(s: &HandoffSnapshot) -> String {
    let mut out = String::with_capacity(2048);
    out.push_str(&format!(
        "# State Snapshot ({} @ turn {}, fidelity={:.2})\n\n",
        s.session_id, s.turn, s.rho_fidelity
    ));

    out.push_str("## Invariants & Decisions\n");
    if s.invariants.is_empty() {
        out.push_str("- none\n");
    } else {
        for inv in &s.invariants {
            out.push_str(&format!("- {inv}\n"));
        }
    }

    out.push_str("\n## Net Diff\n");
    if s.net_diffs.is_empty() {
        out.push_str("- clean\n");
    } else {
        for d in &s.net_diffs {
            out.push_str(&format!(
                "- `{}` (+{}/-{})\n",
                d.path, d.added_lines, d.removed_lines
            ));
            for h in &d.hunks {
                out.push_str(&format!("  ```\n  {h}\n  ```\n"));
            }
        }
    }

    out.push_str("\n## Active AST Neighborhood (1-hop)\n");
    if s.ast_neighborhood.is_empty() {
        out.push_str("- none\n");
    } else {
        for (path, syms) in &s.ast_neighborhood {
            let sigs: Vec<String> = syms
                .iter()
                .take(8)
                .map(|n| format!("{}@L{}", n.name, n.start_line))
                .collect();
            out.push_str(&format!("- `{path}`: {}\n", sigs.join(", ")));
        }
    }

    out.push_str("\n## Execution Frontier\n");
    out.push_str(&format!(
        "- Build: {:?}\n- Status: {}\n- Next: {}\n",
        s.execution_frontier.last_build_passed,
        s.execution_frontier.folded_error_or_status,
        s.execution_frontier.next_step
    ));
    out
}
