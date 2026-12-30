use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use regex::Regex;
use serde::Deserialize;

use crate::types::{Applied, Ctx, Intent, PctxError, Result, Stage, StageId};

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

        let mut protected: Vec<String> = Vec::new();
        let mut span_ids: HashMap<String, usize> = HashMap::new();
        let masked = span_re
            .replace_all(&intent.raw, |caps: &regex::Captures<'_>| {
                let val = &caps[0];
                let idx = if let Some(&existing) = span_ids.get(val) {
                    existing
                } else {
                    let id = protected.len();
                    protected.push(val.to_string());
                    span_ids.insert(val.to_string(), id);
                    id
                };
                format!("@@P{idx}@@")
            })
            .into_owned();

        let mut cleaned = if let Some(filler_re) = Self::compiled_filler(ctx) {
            filler_re.replace_all(&masked, "").into_owned()
        } else {
            masked
        };

        cleaned = ws_re.replace_all(&cleaned, " ").into_owned();

        let mut seen = HashSet::new();
        let mut lines = Vec::new();
        for line in cleaned.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if seen.insert(trimmed.to_string()) {
                lines.push(trimmed.to_string());
            }
        }

        let mut result = lines.join("\n");
        for (idx, val) in protected.into_iter().enumerate() {
            result = result.replace(&format!("@@P{idx}@@"), &val);
        }

        if result == intent.raw {
            return Ok(Applied::Skipped);
        }
        intent.raw = result;
        let _ = PctxError::Stage;
        Ok(Applied::Modified)
    }
}
