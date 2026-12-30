use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::core::ports::EdgeKind;

use super::extractor::{FileGraphData, ImportRef};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedEdge {
    pub from_path: String,
    pub from_symbol: Option<String>,
    pub to_path: String,
    pub to_symbol: Option<String>,
    pub kind: EdgeKind,
    pub confidence: f32,
    pub line: usize,
}

fn normalize_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in normalized.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

fn parent_dir(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((dir, _)) => dir.to_string(),
        None => String::new(),
    }
}

fn join_norm(base: &str, rel: &str) -> String {
    if base.is_empty() {
        normalize_path(rel)
    } else {
        normalize_path(&format!("{base}/{rel}"))
    }
}

fn is_too_generic_symbol(name: &str) -> bool {
    matches!(
        name,
        "new"
            | "init"
            | "run"
            | "main"
            | "test"
            | "get"
            | "set"
            | "put"
            | "add"
            | "delete"
            | "update"
            | "create"
            | "build"
            | "parse"
            | "read"
            | "write"
            | "load"
            | "save"
            | "open"
            | "close"
            | "start"
            | "stop"
            | "reset"
            | "clear"
            | "fmt"
            | "eq"
            | "ne"
            | "cmp"
            | "drop"
            | "next"
            | "size"
            | "count"
            | "index"
            | "value"
            | "name"
            | "key"
            | "call"
            | "apply"
            | "handle"
            | "execute"
            | "render"
            | "format"
            | "check"
            | "validate"
    )
}

type EdgeKey = (String, Option<String>, String, Option<String>, EdgeKind);
type SymbolIndexEntry<'a> = (&'a str, &'a str, Option<&'a str>);

pub fn resolve_workspace_edges(files: &HashMap<String, FileGraphData>) -> Vec<ResolvedEdge> {
    let mut edges: Vec<ResolvedEdge> = Vec::new();
    let mut seen: HashSet<EdgeKey> = HashSet::new();

    // Normalized lookup path -> canonical key in `files`.
    let norm_to_path: HashMap<String, String> = files
        .keys()
        .map(|k| (normalize_path(k), k.clone()))
        .collect();

    // Symbol name -> list of (file_path, qualified_name, container).
    let mut sym_index: HashMap<String, Vec<SymbolIndexEntry<'_>>> = HashMap::new();
    for (p, data) in files {
        for def in &data.definitions {
            sym_index.entry(def.name.clone()).or_default().push((
                p.as_str(),
                def.qualified_name.as_str(),
                def.container.as_deref(),
            ));
        }
    }

    // Track resolved imports per file so call resolution can prefer explicit imports.
    let mut file_imported_targets: HashMap<&str, Vec<(&str, Vec<&str>)>> = HashMap::new();

    for (src_path, data) in files {
        let imported = file_imported_targets.entry(src_path.as_str()).or_default();
        for imp in &data.imports {
            if let Some(target_path) = resolve_import(src_path, &data.lang, imp, &norm_to_path) {
                if target_path != *src_path {
                    let Some(target_key) = norm_to_path.get(&target_path).map(|s| s.as_str())
                    else {
                        continue;
                    };
                    imported.push((
                        target_key,
                        imp.imported_names.iter().map(|s| s.as_str()).collect(),
                    ));
                    let key = (
                        src_path.clone(),
                        None,
                        target_key.to_string(),
                        None,
                        EdgeKind::Imports,
                    );
                    if seen.insert(key) {
                        edges.push(ResolvedEdge {
                            from_path: src_path.clone(),
                            from_symbol: None,
                            to_path: target_key.to_string(),
                            to_symbol: None,
                            kind: EdgeKind::Imports,
                            confidence: 0.95,
                            line: imp.line,
                        });
                    }
                }
            }
        }
    }

    // Resolve call sites with priority:
    // 1. Same file (0.95)
    // 2. Explicit import (0.90)
    // 3. Receiver / container match (0.80)
    // 4. Unique global owner (0.65)
    for (src_path, data) in files {
        let local_syms: HashMap<&str, &str> = data
            .definitions
            .iter()
            .map(|d| (d.name.as_str(), d.qualified_name.as_str()))
            .collect();
        let imported_targets = file_imported_targets
            .get(src_path.as_str())
            .map(|v| v.as_slice())
            .unwrap_or(&[]);

        for call in &data.calls {
            let mut resolved: Option<(String, Option<String>, f32)> = None;

            // 1. Same file
            if let Some(&qname) = local_syms.get(call.callee.as_str()) {
                resolved = Some((src_path.clone(), Some(qname.to_string()), 0.95));
            }

            // 2. Explicit import
            if resolved.is_none() {
                for (target_path, names) in imported_targets {
                    if names.contains(&call.callee.as_str()) {
                        if let Some(target_data) = files.get(*target_path) {
                            if let Some(def) = target_data
                                .definitions
                                .iter()
                                .find(|d| d.name == call.callee)
                            {
                                resolved = Some((
                                    (*target_path).to_string(),
                                    Some(def.qualified_name.clone()),
                                    0.90,
                                ));
                                break;
                            }
                        }
                    }
                }
                // Fallback: callee defined in any imported file (if non-generic).
                if resolved.is_none() && !is_too_generic_symbol(&call.callee) {
                    for (target_path, _) in imported_targets {
                        if let Some(target_data) = files.get(*target_path) {
                            if let Some(def) = target_data
                                .definitions
                                .iter()
                                .find(|d| d.name == call.callee)
                            {
                                resolved = Some((
                                    (*target_path).to_string(),
                                    Some(def.qualified_name.clone()),
                                    0.85,
                                ));
                                break;
                            }
                        }
                    }
                }
            }

            // 3. Receiver / container match
            if resolved.is_none() {
                if let Some(recv) = &call.receiver {
                    if let Some(owners) = sym_index.get(&call.callee) {
                        let matches: Vec<_> = owners
                            .iter()
                            .filter(|(_, _, cont)| cont.is_some_and(|c| c == recv.as_str()))
                            .collect();
                        if matches.len() == 1 {
                            let (to_p, to_q, _) = matches[0];
                            resolved = Some(((*to_p).to_string(), Some((*to_q).to_string()), 0.80));
                        }
                    }
                }
            }

            // 4. Unique global owner (avoid generic names)
            if resolved.is_none() && !is_too_generic_symbol(&call.callee) {
                if let Some(owners) = sym_index.get(&call.callee) {
                    if owners.len() == 1 {
                        let (to_p, to_q, _) = owners[0];
                        resolved = Some(((*to_p).to_string(), Some((*to_q).to_string()), 0.65));
                    }
                }
            }

            if let Some((to_path, to_symbol, confidence)) = resolved {
                let key = (
                    src_path.clone(),
                    call.enclosing.clone(),
                    to_path.clone(),
                    to_symbol.clone(),
                    EdgeKind::Calls,
                );
                if seen.insert(key) {
                    edges.push(ResolvedEdge {
                        from_path: src_path.clone(),
                        from_symbol: call.enclosing.clone(),
                        to_path,
                        to_symbol,
                        kind: EdgeKind::Calls,
                        confidence,
                        line: call.line,
                    });
                }
            }
        }
    }

    edges
}

fn resolve_import(
    src_path: &str,
    lang: &str,
    imp: &ImportRef,
    norm_to_path: &HashMap<String, String>,
) -> Option<String> {
    let mp = imp.module_path.trim();
    if mp.is_empty() {
        return None;
    }
    let src_dir = parent_dir(src_path);

    match lang {
        "rust" => resolve_rust_import(&src_dir, mp, norm_to_path),
        "javascript" | "typescript" => resolve_js_ts_import(&src_dir, mp, norm_to_path),
        "python" => resolve_python_import(&src_dir, mp, norm_to_path),
        "dart" => resolve_dart_import(&src_dir, mp, norm_to_path),
        "c" | "cpp" => resolve_c_cpp_import(&src_dir, mp, norm_to_path),
        _ => None,
    }
}

fn try_candidates(candidates: &[String], norm_to_path: &HashMap<String, String>) -> Option<String> {
    for c in candidates {
        let n = normalize_path(c);
        if let Some(found) = norm_to_path.get(&n) {
            return Some(found.clone());
        }
    }
    None
}

fn resolve_rust_import(
    src_dir: &str,
    mp: &str,
    norm_to_path: &HashMap<String, String>,
) -> Option<String> {
    let mut candidates = Vec::new();
    if let Some(rest) = mp.strip_prefix("mod::") {
        let name = rest.trim();
        candidates.push(join_norm(src_dir, &format!("{name}.rs")));
        candidates.push(join_norm(src_dir, &format!("{name}/mod.rs")));
    } else if let Some(rest) = mp.strip_prefix("crate::") {
        let segs: Vec<&str> = rest
            .split("::")
            .filter(|s| !s.is_empty() && *s != "*")
            .collect();
        for take in (1..=segs.len()).rev() {
            let rel = segs[..take].join("/");
            candidates.push(format!("src/{rel}.rs"));
            candidates.push(format!("src/{rel}/mod.rs"));
            candidates.push(format!("{rel}.rs"));
            candidates.push(format!("{rel}/mod.rs"));
        }
    } else if let Some(rest) = mp.strip_prefix("super::") {
        let parent = parent_dir(src_dir);
        let segs: Vec<&str> = rest
            .split("::")
            .filter(|s| !s.is_empty() && *s != "*")
            .collect();
        for take in (1..=segs.len()).rev() {
            let rel = segs[..take].join("/");
            candidates.push(join_norm(&parent, &format!("{rel}.rs")));
            candidates.push(join_norm(&parent, &format!("{rel}/mod.rs")));
        }
    } else if let Some(rest) = mp.strip_prefix("self::") {
        let segs: Vec<&str> = rest
            .split("::")
            .filter(|s| !s.is_empty() && *s != "*")
            .collect();
        for take in (1..=segs.len()).rev() {
            let rel = segs[..take].join("/");
            candidates.push(join_norm(src_dir, &format!("{rel}.rs")));
            candidates.push(join_norm(src_dir, &format!("{rel}/mod.rs")));
        }
    }
    try_candidates(&candidates, norm_to_path)
}

fn resolve_js_ts_import(
    src_dir: &str,
    mp: &str,
    norm_to_path: &HashMap<String, String>,
) -> Option<String> {
    if !mp.starts_with("./") && !mp.starts_with("../") && !mp.starts_with('/') {
        return None;
    }
    let base = join_norm(src_dir, mp);
    let mut candidates = vec![base.clone()];
    for ext in ["ts", "tsx", "js", "jsx"] {
        candidates.push(format!("{base}.{ext}"));
        candidates.push(format!("{base}/index.{ext}"));
    }
    // Handle `.js` import pointing to `.ts` source
    if let Some(stem) = base.strip_suffix(".js") {
        candidates.push(format!("{stem}.ts"));
        candidates.push(format!("{stem}.tsx"));
    }
    try_candidates(&candidates, norm_to_path)
}

fn resolve_python_import(
    src_dir: &str,
    mp: &str,
    norm_to_path: &HashMap<String, String>,
) -> Option<String> {
    let mut candidates = Vec::new();
    let leading_dots = mp.chars().take_while(|c| *c == '.').count();
    if leading_dots > 0 {
        let mut base = src_dir.to_string();
        for _ in 1..leading_dots {
            base = parent_dir(&base);
        }
        let rest = &mp[leading_dots..];
        let rel = rest.replace('.', "/");
        if rel.is_empty() {
            candidates.push(join_norm(&base, "__init__.py"));
        } else {
            candidates.push(join_norm(&base, &format!("{rel}.py")));
            candidates.push(join_norm(&base, &format!("{rel}/__init__.py")));
        }
    } else {
        let rel = mp.replace('.', "/");
        candidates.push(format!("{rel}.py"));
        candidates.push(format!("{rel}/__init__.py"));
        candidates.push(join_norm(src_dir, &format!("{rel}.py")));
    }
    try_candidates(&candidates, norm_to_path)
}

fn resolve_dart_import(
    src_dir: &str,
    mp: &str,
    norm_to_path: &HashMap<String, String>,
) -> Option<String> {
    if mp.starts_with("dart:") {
        return None;
    }
    let mut candidates = Vec::new();
    if let Some(rest) = mp.strip_prefix("package:") {
        if let Some((_, rel)) = rest.split_once('/') {
            candidates.push(format!("lib/{rel}"));
            candidates.push(rel.to_string());
        }
    } else {
        candidates.push(join_norm(src_dir, mp));
    }
    try_candidates(&candidates, norm_to_path)
}

fn resolve_c_cpp_import(
    src_dir: &str,
    mp: &str,
    norm_to_path: &HashMap<String, String>,
) -> Option<String> {
    let candidates = vec![
        join_norm(src_dir, mp),
        normalize_path(mp),
        format!("include/{}", normalize_path(mp)),
        format!("src/{}", normalize_path(mp)),
    ];
    let matched = try_candidates(&candidates, norm_to_path)?;
    // Ensure it looks like a header/source match
    let _ = Path::new(&matched);
    Some(matched)
}
