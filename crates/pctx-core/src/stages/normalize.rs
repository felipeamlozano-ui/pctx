use std::collections::{HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use regex::Regex;
use serde::Deserialize;

use crate::types::{Applied, Ctx, Intent, Result, Stage, StageId};

#[derive(Deserialize)]
struct FillerRules {
    filler_phrases: Vec<String>,
}

static SPAN_RE: OnceLock<Regex> = OnceLock::new();
static WS_RE: OnceLock<Regex> = OnceLock::new();
type FillerCacheMap = HashMap<PathBuf, (u128, u64, Option<Regex>)>;
static FILLER_CACHE: OnceLock<Mutex<FillerCacheMap>> = OnceLock::new();

fn file_stamp(path: &Path) -> Option<(u128, u64)> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((mtime, meta.len()))
}

pub struct NormalizeStage;

impl NormalizeStage {
    fn compile_from_toml(raw: &str) -> Option<Regex> {
        let phrases = toml::from_str::<FillerRules>(raw)
            .map(|r| r.filler_phrases)
            .unwrap_or_default();
        if phrases.is_empty() {
            return None;
        }
        let mut alts: Vec<String> = phrases
            .into_iter()
            .filter(|p| !p.trim().is_empty())
            .map(|p| regex::escape(&p))
            .collect();
        // Sort longest first so multi-word phrases match before shorter sub-phrases.
        alts.sort_by_key(|a| std::cmp::Reverse(a.len()));
        if alts.is_empty() {
            None
        } else {
            let pat = format!(r"(?i)\b(?:{})\b", alts.join("|"));
            Regex::new(&pat).ok()
        }
    }

    fn compiled_filler(ctx: &Ctx) -> Option<Regex> {
        static DEFAULT_FILLER_RE: OnceLock<Option<Regex>> = OnceLock::new();
        let path = ctx.rules_dir.join("filler.toml");
        let Some((mtime, len)) = file_stamp(&path) else {
            return DEFAULT_FILLER_RE
                .get_or_init(|| Self::compile_from_toml(crate::rules::DEFAULT_FILLER_TOML))
                .clone();
        };
        let cache = FILLER_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock() {
            if let Some((c_mtime, c_len, c_re)) = guard.get(&path) {
                if *c_mtime == mtime && *c_len == len {
                    return c_re.clone();
                }
            }
        }
        let raw = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(_) => {
                return DEFAULT_FILLER_RE
                    .get_or_init(|| Self::compile_from_toml(crate::rules::DEFAULT_FILLER_TOML))
                    .clone();
            }
        };
        let re = Self::compile_from_toml(&raw);
        if let Ok(mut guard) = cache.lock() {
            guard.insert(path, (mtime, len, re.clone()));
        }
        re
    }
}

impl Stage for NormalizeStage {
    fn id(&self) -> StageId {
        StageId::Normalize
    }

    fn apply(&self, intent: &mut Intent, ctx: &Ctx) -> Result<Applied> {
        let span_re = SPAN_RE.get_or_init(|| {
            Regex::new(r"`[^`]+`|(?:[A-Za-z]:)?[\\/][\w.\-\\/]+|https?://\S+")
                .expect("valid span regex")
        });
        let ws_re = WS_RE.get_or_init(|| Regex::new(r"[ \t]+").expect("valid ws regex"));

        let mut segments = Vec::new();
        let mut cursor = 0usize;
        for m in span_re.find_iter(&intent.raw) {
            if m.start() > cursor {
                segments.push((cursor..m.start(), false));
            }
            segments.push((m.range(), true));
            cursor = m.end();
        }
        if cursor < intent.raw.len() {
            segments.push((cursor..intent.raw.len(), false));
        }

        let filler_re = Self::compiled_filler(ctx);
        // Group segments into logical lines without splitting inside protected spans.
        let mut logical_lines: Vec<Vec<(String, bool)>> = vec![Vec::new()];
        for (range, is_protected) in segments {
            if is_protected {
                logical_lines
                    .last_mut()
                    .expect("at least one line")
                    .push((intent.raw[range].to_string(), true));
            } else {
                let raw_text = &intent.raw[range];
                let defilled = if let Some(ref re) = filler_re {
                    re.replace_all(raw_text, "").into_owned()
                } else {
                    raw_text.to_string()
                };
                let mut first = true;
                for part in defilled.split('\n') {
                    if !first {
                        logical_lines.push(Vec::new());
                    }
                    first = false;
                    if !part.is_empty() {
                        logical_lines
                            .last_mut()
                            .expect("at least one line")
                            .push((part.to_string(), false));
                    }
                }
            }
        }

        let mut seen = HashSet::new();
        let mut lines = Vec::new();
        for parts in logical_lines {
            let mut rendered = String::new();
            let mut protected_spans: Vec<(Range<usize>, String)> = Vec::new();
            for (text, is_protected) in parts {
                if is_protected {
                    let start = rendered.len();
                    rendered.push_str(&text);
                    protected_spans.push((start..rendered.len(), text));
                } else {
                    rendered.push_str(&text);
                }
            }
            // Collapse horizontal whitespace strictly outside protected byte ranges.
            let mut collapsed = String::with_capacity(rendered.len());
            let mut pos = 0usize;
            for (span, original) in protected_spans {
                if span.start > pos {
                    collapsed.push_str(&ws_re.replace_all(&rendered[pos..span.start], " "));
                }
                collapsed.push_str(&original);
                pos = span.end;
            }
            if pos < rendered.len() {
                collapsed.push_str(&ws_re.replace_all(&rendered[pos..], " "));
            }
            let trimmed = collapsed.trim_matches([' ', '\t', '\r']);
            if trimmed.is_empty() {
                continue;
            }
            if seen.insert(trimmed.to_string()) {
                lines.push(trimmed.to_string());
            }
        }

        let result = lines.join("\n");
        if result == intent.raw {
            return Ok(Applied::Skipped);
        }
        intent.raw = result;
        Ok(Applied::Modified)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::load_profile;
    use crate::types::TaskKind;

    fn test_ctx() -> Ctx {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let rules_dir = root.join("rules");
        Ctx {
            workspace: root,
            profile: load_profile(&rules_dir),
            rules_dir,
            artifact_path: None,
        }
    }

    #[test]
    fn literal_placeholder_in_input_does_not_collide() {
        let prompt = "Check @@P0@@ and `src/main.rs` plus @@P0@@";
        let mut intent = Intent::new(prompt, TaskKind::Explain);
        let applied = NormalizeStage.apply(&mut intent, &test_ctx()).unwrap();
        assert_eq!(applied, Applied::Skipped);
        assert_eq!(intent.raw, prompt);
    }

    #[test]
    fn literal_placeholder_survives_dedup_and_whitespace_normalization() {
        let prompt = "hello   @@P0@@\nhello   `a.rs`\nhello   `a.rs`";
        let mut intent = Intent::new(prompt, TaskKind::Explain);
        let applied = NormalizeStage.apply(&mut intent, &test_ctx()).unwrap();
        assert_eq!(applied, Applied::Modified);
        assert_eq!(intent.raw, "hello @@P0@@\nhello `a.rs`");
    }
}
