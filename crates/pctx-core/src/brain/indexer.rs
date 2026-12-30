use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use ignore::WalkBuilder;
use rayon::prelude::*;
use rusqlite::{params, Connection};
use tree_sitter::{Language, Node, Parser};

use crate::brain::tokens::split_code_identifiers;
use crate::types::{PctxError, Result};

const IGNORED_DIRS: &[&str] = &[
    "target",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    "build",
    ".dart_tool",
    ".git",
    ".pctx",
    "dist",
    ".next",
];

#[derive(Debug, Clone, Default)]
pub struct IndexStats {
    pub total_files: usize,
    pub reindexed_files: usize,
    pub removed_files: usize,
    pub symbols_indexed: usize,
}

#[derive(Debug, Clone)]
pub struct ExtractedSymbol {
    pub symbol_name: String,
    pub symbol_kind: String,
    pub signature: String,
    pub start_line: usize,
    pub end_line: usize,
    pub doc_summary: String,
    pub lang: String,
}

#[derive(Debug, Clone)]
struct ParsedFile {
    rel_path: String,
    mtime_ns: i64,
    size: i64,
    hash: String,
    lang: String,
    symbols: Vec<ExtractedSymbol>,
}

pub fn lang_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Some("rust"),
        "py" => Some("python"),
        "js" | "jsx" => Some("javascript"),
        "ts" => Some("typescript"),
        "tsx" => Some("tsx"),
        "dart" => Some("dart"),
        "c" | "h" => Some("c"),
        "cpp" | "cc" | "cxx" | "hpp" => Some("cpp"),
        _ => None,
    }
}

fn ts_language(lang: &str) -> Option<Language> {
    match lang {
        "rust" => Some(tree_sitter_rust::LANGUAGE.into()),
        "python" => Some(tree_sitter_python::LANGUAGE.into()),
        "javascript" => Some(tree_sitter_javascript::LANGUAGE.into()),
        "typescript" => Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        "tsx" => Some(tree_sitter_typescript::LANGUAGE_TSX.into()),
        "dart" => Some(tree_sitter_dart::LANGUAGE.into()),
        "c" => Some(tree_sitter_c::LANGUAGE.into()),
        "cpp" => Some(tree_sitter_cpp::LANGUAGE.into()),
        _ => None,
    }
}

pub fn normalize_rel_path(workspace: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(workspace).unwrap_or(path);
    rel.to_string_lossy().replace('\\', "/")
}

fn is_ignored_entry(path: &Path) -> bool {
    for comp in path.components() {
        if let Some(s) = comp.as_os_str().to_str() {
            if IGNORED_DIRS.contains(&s) {
                return true;
            }
        }
    }
    false
}

fn file_mtime_ns_and_size(meta: &fs::Metadata) -> (i64, i64) {
    let size = meta.len().min(i64::MAX as u64) as i64;
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0);
    (mtime_ns, size)
}

pub fn index_workspace(conn: &mut Connection, workspace: &Path) -> Result<IndexStats> {
    let mut existing: HashMap<String, (i64, i64, String)> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT path, mtime_ns, size, hash FROM indexed_files")
            .map_err(|e| PctxError::Config(format!("prepare indexed_files: {e}")))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| PctxError::Config(format!("query indexed_files: {e}")))?;
        for r in rows.flatten() {
            existing.insert(r.0, (r.1, r.2, r.3));
        }
    }

    let mut disk_files: Vec<(String, PathBuf, i64, i64, &'static str)> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();

    let walker = WalkBuilder::new(workspace)
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .filter_entry(|entry| !is_ignored_entry(entry.path()))
        .build();

    for entry in walker.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(lang) = lang_for_path(path) else {
            continue;
        };
        let Ok(meta) = fs::metadata(path) else {
            continue;
        };
        let (mtime_ns, size) = file_mtime_ns_and_size(&meta);
        if size > 1_500_000 {
            continue;
        }
        let rel = normalize_rel_path(workspace, path);
        seen_paths.insert(rel.clone());
        disk_files.push((rel, path.to_path_buf(), mtime_ns, size, lang));
    }

    let total_files = disk_files.len();
    let mut to_parse = Vec::new();
    for item in disk_files {
        if let Some((old_mtime, old_size, _)) = existing.get(&item.0) {
            if *old_mtime == item.2 && *old_size == item.3 {
                continue;
            }
        }
        to_parse.push(item);
    }

    let removed_paths: Vec<String> = existing
        .keys()
        .filter(|p| !seen_paths.contains(*p))
        .cloned()
        .collect();

    if to_parse.is_empty() && removed_paths.is_empty() {
        return Ok(IndexStats {
            total_files,
            reindexed_files: 0,
            removed_files: 0,
            symbols_indexed: 0,
        });
    }

    let parsed: Vec<ParsedFile> = to_parse
        .par_iter()
        .filter_map(|(rel, abs_path, mtime_ns, size, lang)| {
            let content = fs::read_to_string(abs_path).ok()?;
            let hash = blake3::hash(content.as_bytes()).to_hex().to_string();
            let symbols = extract_symbols(lang, &content);
            Some(ParsedFile {
                rel_path: rel.clone(),
                mtime_ns: *mtime_ns,
                size: *size,
                hash,
                lang: (*lang).to_string(),
                symbols,
            })
        })
        .collect();

    let mut stats = IndexStats {
        total_files,
        reindexed_files: parsed.len(),
        removed_files: removed_paths.len(),
        symbols_indexed: 0,
    };

    let tx = conn
        .transaction()
        .map_err(|e| PctxError::Config(format!("begin tx: {e}")))?;

    for rem in &removed_paths {
        tx.execute(
            "DELETE FROM symbols_meta WHERE file_path = ?1",
            params![rem],
        )
        .map_err(|e| PctxError::Config(format!("delete symbols: {e}")))?;
        tx.execute("DELETE FROM indexed_files WHERE path = ?1", params![rem])
            .map_err(|e| PctxError::Config(format!("delete indexed_files: {e}")))?;
    }

    for pf in parsed {
        tx.execute(
            "DELETE FROM symbols_meta WHERE file_path = ?1",
            params![pf.rel_path],
        )
        .map_err(|e| PctxError::Config(format!("delete old symbols: {e}")))?;

        {
            let mut ins_sym = tx
                .prepare_cached(
                    "INSERT INTO symbols_meta
                     (file_path, symbol_name, symbol_kind, signature, start_line, end_line, doc_summary, lang, search_tokens)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )
                .map_err(|e| PctxError::Config(format!("prepare insert symbol: {e}")))?;

            for sym in &pf.symbols {
                let search_tokens = split_code_identifiers(&format!(
                    "{} {} {} {}",
                    pf.rel_path, sym.symbol_name, sym.signature, sym.doc_summary
                ));
                ins_sym
                    .execute(params![
                        pf.rel_path,
                        sym.symbol_name,
                        sym.symbol_kind,
                        sym.signature,
                        sym.start_line as i64,
                        sym.end_line as i64,
                        sym.doc_summary,
                        sym.lang,
                        search_tokens,
                    ])
                    .map_err(|e| PctxError::Config(format!("insert symbol: {e}")))?;
                stats.symbols_indexed += 1;
            }
        }

        tx.execute(
            "INSERT INTO indexed_files (path, mtime_ns, size, hash, lang)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(path) DO UPDATE SET
               mtime_ns = excluded.mtime_ns,
               size = excluded.size,
               hash = excluded.hash,
               lang = excluded.lang",
            params![pf.rel_path, pf.mtime_ns, pf.size, pf.hash, pf.lang],
        )
        .map_err(|e| PctxError::Config(format!("upsert indexed_files: {e}")))?;
    }

    tx.commit()
        .map_err(|e| PctxError::Config(format!("commit index tx: {e}")))?;

    Ok(stats)
}

pub fn index_single_file(conn: &mut Connection, workspace: &Path, file: &Path) -> Result<bool> {
    let abs = if file.is_absolute() {
        file.to_path_buf()
    } else {
        workspace.join(file)
    };
    let rel = normalize_rel_path(workspace, &abs);

    if !abs.exists() || !abs.is_file() {
        let tx = conn
            .transaction()
            .map_err(|e| PctxError::Config(format!("begin tx: {e}")))?;
        tx.execute(
            "DELETE FROM symbols_meta WHERE file_path = ?1",
            params![rel],
        )
        .map_err(|e| PctxError::Config(format!("delete symbols: {e}")))?;
        tx.execute("DELETE FROM indexed_files WHERE path = ?1", params![rel])
            .map_err(|e| PctxError::Config(format!("delete indexed_files: {e}")))?;
        tx.commit()
            .map_err(|e| PctxError::Config(format!("commit delete tx: {e}")))?;
        return Ok(false);
    }

    let Some(lang) = lang_for_path(&abs) else {
        return Ok(false);
    };
    let meta = fs::metadata(&abs)?;
    let (mtime_ns, size) = file_mtime_ns_and_size(&meta);
    let content = fs::read_to_string(&abs)?;
    let hash = blake3::hash(content.as_bytes()).to_hex().to_string();
    let symbols = extract_symbols(lang, &content);
    let now = now_unix();

    let tx = conn
        .transaction()
        .map_err(|e| PctxError::Config(format!("begin tx: {e}")))?;

    tx.execute(
        "DELETE FROM symbols_meta WHERE file_path = ?1",
        params![rel],
    )
    .map_err(|e| PctxError::Config(format!("delete old symbols: {e}")))?;

    {
        let mut ins_sym = tx
            .prepare_cached(
                "INSERT INTO symbols_meta
                 (file_path, symbol_name, symbol_kind, signature, start_line, end_line, doc_summary, lang, search_tokens)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .map_err(|e| PctxError::Config(format!("prepare insert symbol: {e}")))?;

        for sym in &symbols {
            let search_tokens = split_code_identifiers(&format!(
                "{} {} {} {}",
                rel, sym.symbol_name, sym.signature, sym.doc_summary
            ));
            ins_sym
                .execute(params![
                    rel,
                    sym.symbol_name,
                    sym.symbol_kind,
                    sym.signature,
                    sym.start_line as i64,
                    sym.end_line as i64,
                    sym.doc_summary,
                    sym.lang,
                    search_tokens,
                ])
                .map_err(|e| PctxError::Config(format!("insert symbol: {e}")))?;
        }
    }

    tx.execute(
        "INSERT INTO indexed_files (path, mtime_ns, size, hash, lang)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(path) DO UPDATE SET
           mtime_ns = excluded.mtime_ns,
           size = excluded.size,
           hash = excluded.hash,
           lang = excluded.lang",
        params![rel, mtime_ns, size, hash, lang],
    )
    .map_err(|e| PctxError::Config(format!("upsert indexed_files: {e}")))?;

    tx.execute(
        "INSERT INTO file_activity (path, touch_count, last_touched)
         VALUES (?1, 1, ?2)
         ON CONFLICT(path) DO UPDATE SET
           touch_count = touch_count + 1,
           last_touched = excluded.last_touched",
        params![rel, now],
    )
    .map_err(|e| PctxError::Config(format!("upsert file_activity: {e}")))?;

    tx.commit()
        .map_err(|e| PctxError::Config(format!("commit single file tx: {e}")))?;

    Ok(true)
}

pub fn extract_symbols(lang: &str, content: &str) -> Vec<ExtractedSymbol> {
    let Some(ts_lang) = ts_language(lang) else {
        return Vec::new();
    };
    let mut parser = Parser::new();
    if parser.set_language(&ts_lang).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(content, None) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    walk_symbols(tree.root_node(), content.as_bytes(), lang, &mut out);
    out
}

fn is_symbol_node(kind: &str) -> bool {
    matches!(
        kind,
        "function_item"
            | "struct_item"
            | "enum_item"
            | "trait_item"
            | "impl_item"
            | "type_item"
            | "mod_item"
            | "function_definition"
            | "class_definition"
            | "function_declaration"
            | "method_definition"
            | "method_declaration"
            | "class_declaration"
            | "interface_declaration"
            | "type_alias_declaration"
            | "enum_declaration"
            | "mixin_declaration"
            | "extension_declaration"
            | "function_signature"
            | "method_signature"
            | "getter_signature"
            | "setter_signature"
            | "constructor_signature"
            | "struct_specifier"
            | "class_specifier"
            | "enum_specifier"
    )
}

fn walk_symbols(node: Node<'_>, src: &[u8], lang: &str, out: &mut Vec<ExtractedSymbol>) {
    let kind = node.kind();
    if is_symbol_node(kind) {
        let name = extract_node_name(node, src);
        if !name.is_empty() && name != "<anon>" {
            let text = node.utf8_text(src).unwrap_or("");
            let sig_raw = text.lines().next().unwrap_or("").trim();
            let signature = truncate_chars(sig_raw, 140);
            let doc_summary = extract_doc_summary(node, src);

            out.push(ExtractedSymbol {
                symbol_name: name,
                symbol_kind: simplify_kind(kind).to_string(),
                signature,
                start_line: node.start_position().row + 1,
                end_line: node.end_position().row + 1,
                doc_summary,
                lang: lang.to_string(),
            });
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_symbols(child, src, lang, out);
    }
}

fn extract_node_name(node: Node<'_>, src: &[u8]) -> String {
    if let Some(n) = node.child_by_field_name("name") {
        if let Ok(s) = n.utf8_text(src) {
            let t = s.trim();
            if !t.is_empty() {
                return truncate_chars(t, 80);
            }
        }
    }
    if node.kind() == "impl_item" {
        if let Some(n) = node.child_by_field_name("type") {
            if let Ok(s) = n.utf8_text(src) {
                return truncate_chars(s.trim(), 80);
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if matches!(
            child.kind(),
            "identifier" | "type_identifier" | "field_identifier"
        ) {
            if let Ok(s) = child.utf8_text(src) {
                let t = s.trim();
                if !t.is_empty() {
                    return truncate_chars(t, 80);
                }
            }
        }
    }
    "<anon>".to_string()
}

fn extract_doc_summary(node: Node<'_>, src: &[u8]) -> String {
    if let Some(prev) = node.prev_sibling() {
        if prev.kind().contains("comment") {
            if let Ok(txt) = prev.utf8_text(src) {
                let cleaned = txt
                    .lines()
                    .map(|l| {
                        l.trim()
                            .trim_start_matches("///")
                            .trim_start_matches("//!")
                            .trim_start_matches("//")
                            .trim_start_matches("/**")
                            .trim_start_matches("/*")
                            .trim_end_matches("*/")
                            .trim_start_matches('*')
                            .trim_start_matches('#')
                            .trim()
                    })
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                if !cleaned.is_empty() {
                    return truncate_chars(&cleaned, 120);
                }
            }
        }
    }
    String::new()
}

fn simplify_kind(kind: &str) -> &'static str {
    match kind {
        k if k.contains("function") => "fn",
        k if k.contains("method")
            || k.contains("getter")
            || k.contains("setter")
            || k.contains("constructor") =>
        {
            "method"
        }
        k if k.contains("class") => "class",
        k if k.contains("struct") => "struct",
        k if k.contains("enum") => "enum",
        k if k.contains("trait") => "trait",
        k if k.contains("interface") => "interface",
        k if k.contains("impl") => "impl",
        k if k.contains("mixin") => "mixin",
        k if k.contains("extension") => "extension",
        k if k.contains("type") => "type",
        k if k.contains("mod") => "mod",
        _ => "symbol",
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

pub(crate) fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
