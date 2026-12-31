use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use regex::Regex;
use serde::Deserialize;

use crate::types::{Applied, Ctx, Intent, Result, Stage, StageId};

#[derive(Deserialize)]
struct EntityPattern {
    regex: String,
}

#[derive(Deserialize)]
struct EntityRules {
    patterns: Vec<EntityPattern>,
}

type EntityCacheMap = HashMap<PathBuf, (u128, u64, Vec<Regex>)>;
static ENTITY_CACHE: OnceLock<Mutex<EntityCacheMap>> = OnceLock::new();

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

pub struct DeentityStage;

impl DeentityStage {
    fn compile_from_toml(raw: &str) -> Vec<Regex> {
        toml::from_str::<EntityRules>(raw)
            .map(|r| {
                r.patterns
                    .into_iter()
                    .filter_map(|p| Regex::new(&p.regex).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn compiled_patterns(ctx: &Ctx) -> Vec<Regex> {
        static DEFAULT_ENTITIES: OnceLock<Vec<Regex>> = OnceLock::new();
        let path = ctx.rules_dir.join("entities.toml");
        let Some((mtime, len)) = file_stamp(&path) else {
            return DEFAULT_ENTITIES
                .get_or_init(|| Self::compile_from_toml(crate::rules::DEFAULT_ENTITIES_TOML))
                .clone();
        };
        let cache = ENTITY_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock() {
            if let Some((c_mtime, c_len, c_res)) = guard.get(&path) {
                if *c_mtime == mtime && *c_len == len {
                    return c_res.clone();
                }
            }
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            return DEFAULT_ENTITIES
                .get_or_init(|| Self::compile_from_toml(crate::rules::DEFAULT_ENTITIES_TOML))
                .clone();
        };
        let compiled = Self::compile_from_toml(&raw);
        if let Ok(mut guard) = cache.lock() {
            guard.insert(path, (mtime, len, compiled.clone()));
        }
        compiled
    }
}

impl Stage for DeentityStage {
    fn id(&self) -> StageId {
        StageId::Deentity
    }

    fn apply(&self, intent: &mut Intent, ctx: &Ctx) -> Result<Applied> {
        let mut text = intent.raw.clone();
        let mut next_idx = intent.placeholders.len() + 1;
        let mut changed = false;

        for re in Self::compiled_patterns(ctx) {
            let matches: Vec<String> = re
                .find_iter(&text)
                .map(|m| m.as_str().to_string())
                .collect();
            for val in matches {
                let existing = intent
                    .placeholders
                    .iter()
                    .find(|(_, v)| *v == &val)
                    .map(|(k, _)| k.clone());
                let key = existing.unwrap_or_else(|| {
                    let k = format!("@E{next_idx}@");
                    next_idx += 1;
                    intent.placeholders.insert(k.clone(), val.clone());
                    k
                });
                if text.contains(&val) {
                    text = text.replace(&val, &key);
                    changed = true;
                }
            }
        }

        if !changed {
            return Ok(Applied::Skipped);
        }
        intent.raw = text;
        Ok(Applied::Modified)
    }
}
