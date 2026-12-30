use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection};

use crate::core::ports::EdgeKind;
use crate::types::{PctxError, Result};

use super::extractor::{CallSite, FileGraphData, ImportRef, SymbolDef};
use super::resolver::ResolvedEdge;

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn edge_kind_to_str(kind: EdgeKind) -> &'static str {
    match kind {
        EdgeKind::Calls => "calls",
        EdgeKind::Imports => "imports",
        EdgeKind::Defines => "defines",
        EdgeKind::References => "references",
    }
}

fn edge_kind_from_str(s: &str) -> EdgeKind {
    match s {
        "calls" => EdgeKind::Calls,
        "imports" => EdgeKind::Imports,
        "defines" => EdgeKind::Defines,
        _ => EdgeKind::References,
    }
}

fn db_err(ctx: &str, e: rusqlite::Error) -> PctxError {
    PctxError::Config(format!("graph store {ctx}: {e}"))
}

pub fn save_file_graph(conn: &Connection, data: &FileGraphData) -> Result<()> {
    let now = now_unix_secs();
    conn.execute_batch("SAVEPOINT sp_save_file_graph;")
        .map_err(|e| db_err("savepoint", e))?;

    let res = (|| -> Result<()> {
        conn.execute(
            r#"
            INSERT INTO graph_files (path, lang, blake3_hash, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(path) DO UPDATE SET
                lang = excluded.lang,
                blake3_hash = excluded.blake3_hash,
                updated_at = excluded.updated_at
            "#,
            params![data.path, data.lang, data.blake3_hash.as_slice(), now],
        )
        .map_err(|e| db_err("upsert graph_files", e))?;

        conn.execute(
            "DELETE FROM graph_symbols WHERE file_path = ?1",
            params![data.path],
        )
        .map_err(|e| db_err("clear graph_symbols", e))?;
        conn.execute(
            "DELETE FROM graph_imports WHERE file_path = ?1",
            params![data.path],
        )
        .map_err(|e| db_err("clear graph_imports", e))?;
        conn.execute(
            "DELETE FROM graph_calls WHERE file_path = ?1",
            params![data.path],
        )
        .map_err(|e| db_err("clear graph_calls", e))?;

        {
            let mut stmt = conn
                .prepare_cached(
                    r#"
                    INSERT INTO graph_symbols
                        (file_path, name, qualified_name, kind, container, visibility, line, end_line)
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                    "#,
                )
                .map_err(|e| db_err("prepare insert graph_symbols", e))?;
            for sym in &data.definitions {
                stmt.execute(params![
                    data.path,
                    sym.name,
                    sym.qualified_name,
                    sym.kind,
                    sym.container,
                    sym.visibility,
                    sym.line as i64,
                    sym.end_line as i64,
                ])
                .map_err(|e| db_err("insert graph_symbols", e))?;
            }
        }

        {
            let mut stmt = conn
                .prepare_cached(
                    r#"
                    INSERT INTO graph_imports
                        (file_path, raw, module_path, imported_names_json, alias, line)
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                    "#,
                )
                .map_err(|e| db_err("prepare insert graph_imports", e))?;
            for imp in &data.imports {
                let names_json =
                    serde_json::to_string(&imp.imported_names).unwrap_or_else(|_| "[]".to_string());
                stmt.execute(params![
                    data.path,
                    imp.raw,
                    imp.module_path,
                    names_json,
                    imp.alias,
                    imp.line as i64,
                ])
                .map_err(|e| db_err("insert graph_imports", e))?;
            }
        }

        {
            let mut stmt = conn
                .prepare_cached(
                    r#"
                    INSERT INTO graph_calls
                        (file_path, callee, receiver, enclosing, line)
                    VALUES (?1, ?2, ?3, ?4, ?5)
                    "#,
                )
                .map_err(|e| db_err("prepare insert graph_calls", e))?;
            for call in &data.calls {
                stmt.execute(params![
                    data.path,
                    call.callee,
                    call.receiver,
                    call.enclosing,
                    call.line as i64,
                ])
                .map_err(|e| db_err("insert graph_calls", e))?;
            }
        }

        Ok(())
    })();

    match res {
        Ok(()) => {
            conn.execute_batch("RELEASE SAVEPOINT sp_save_file_graph;")
                .map_err(|e| db_err("release savepoint", e))?;
            Ok(())
        }
        Err(e) => {
            let _ = conn.execute_batch(
                "ROLLBACK TO SAVEPOINT sp_save_file_graph; RELEASE SAVEPOINT sp_save_file_graph;",
            );
            Err(e)
        }
    }
}

pub fn load_all_file_graphs(conn: &Connection) -> Result<HashMap<String, FileGraphData>> {
    let mut files: HashMap<String, FileGraphData> = HashMap::new();

    {
        let mut stmt = conn
            .prepare("SELECT path, lang, blake3_hash FROM graph_files")
            .map_err(|e| db_err("prepare load graph_files", e))?;
        let rows = stmt
            .query_map([], |row| {
                let path: String = row.get(0)?;
                let lang: String = row.get(1)?;
                let blob: Vec<u8> = row.get(2)?;
                Ok((path, lang, blob))
            })
            .map_err(|e| db_err("query graph_files", e))?;

        for row in rows.flatten() {
            let (path, lang, blob) = row;
            if blob.len() != 32 {
                continue;
            }
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&blob);
            files.insert(
                path.clone(),
                FileGraphData {
                    path,
                    lang,
                    blake3_hash: hash,
                    definitions: Vec::new(),
                    imports: Vec::new(),
                    calls: Vec::new(),
                    references: HashSet::new(),
                },
            );
        }
    }

    {
        let mut stmt = conn
            .prepare(
                "SELECT file_path, name, qualified_name, kind, container, visibility, line, end_line FROM graph_symbols",
            )
            .map_err(|e| db_err("prepare load graph_symbols", e))?;
        let rows = stmt
            .query_map([], |row| {
                let file_path: String = row.get(0)?;
                let sym = SymbolDef {
                    name: row.get(1)?,
                    qualified_name: row.get(2)?,
                    kind: row.get(3)?,
                    container: row.get(4)?,
                    visibility: row.get(5)?,
                    line: row.get::<_, i64>(6)?.max(0) as usize,
                    end_line: row.get::<_, i64>(7)?.max(0) as usize,
                };
                Ok((file_path, sym))
            })
            .map_err(|e| db_err("query graph_symbols", e))?;

        for (file_path, sym) in rows.flatten() {
            if let Some(fg) = files.get_mut(&file_path) {
                fg.definitions.push(sym);
            }
        }
    }

    {
        let mut stmt = conn
            .prepare(
                "SELECT file_path, raw, module_path, imported_names_json, alias, line FROM graph_imports",
            )
            .map_err(|e| db_err("prepare load graph_imports", e))?;
        let rows = stmt
            .query_map([], |row| {
                let file_path: String = row.get(0)?;
                let raw: String = row.get(1)?;
                let module_path: String = row.get(2)?;
                let names_json: String = row.get(3)?;
                let alias: Option<String> = row.get(4)?;
                let line = row.get::<_, i64>(5)?.max(0) as usize;
                let imported_names: Vec<String> =
                    serde_json::from_str(&names_json).unwrap_or_default();
                Ok((
                    file_path,
                    ImportRef {
                        raw,
                        module_path,
                        imported_names,
                        alias,
                        line,
                    },
                ))
            })
            .map_err(|e| db_err("query graph_imports", e))?;

        for (file_path, imp) in rows.flatten() {
            if let Some(fg) = files.get_mut(&file_path) {
                fg.imports.push(imp);
            }
        }
    }

    {
        let mut stmt = conn
            .prepare("SELECT file_path, callee, receiver, enclosing, line FROM graph_calls")
            .map_err(|e| db_err("prepare load graph_calls", e))?;
        let rows = stmt
            .query_map([], |row| {
                let file_path: String = row.get(0)?;
                let callee: String = row.get(1)?;
                let receiver: Option<String> = row.get(2)?;
                let enclosing: Option<String> = row.get(3)?;
                let line = row.get::<_, i64>(4)?.max(0) as usize;
                Ok((
                    file_path,
                    CallSite {
                        callee,
                        receiver,
                        enclosing,
                        line,
                    },
                ))
            })
            .map_err(|e| db_err("query graph_calls", e))?;

        for (file_path, call) in rows.flatten() {
            if let Some(fg) = files.get_mut(&file_path) {
                fg.references.insert(call.callee.clone());
                fg.calls.push(call);
            }
        }
    }

    Ok(files)
}

pub fn delete_stale_files(conn: &Connection, keep_paths: &HashSet<String>) -> Result<usize> {
    let mut existing: Vec<String> = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT path FROM graph_files")
            .map_err(|e| db_err("prepare select graph_files", e))?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| db_err("query select graph_files", e))?;
        for p in rows.flatten() {
            existing.push(p);
        }
    }

    let mut deleted = 0usize;
    let mut del_stmt = conn
        .prepare_cached("DELETE FROM graph_files WHERE path = ?1")
        .map_err(|e| db_err("prepare delete graph_files", e))?;
    for path in existing {
        if !keep_paths.contains(&path) {
            deleted += del_stmt
                .execute(params![path])
                .map_err(|e| db_err("delete stale graph_file", e))?;
        }
    }
    Ok(deleted)
}

pub fn replace_resolved_edges(conn: &Connection, edges: &[ResolvedEdge]) -> Result<()> {
    conn.execute_batch("SAVEPOINT sp_replace_edges;")
        .map_err(|e| db_err("savepoint replace_edges", e))?;

    let res = (|| -> Result<()> {
        conn.execute("DELETE FROM graph_edges", [])
            .map_err(|e| db_err("clear graph_edges", e))?;
        let mut stmt = conn
            .prepare_cached(
                r#"
                INSERT INTO graph_edges
                    (from_path, from_symbol, to_path, to_symbol, kind, confidence, line)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                "#,
            )
            .map_err(|e| db_err("prepare insert graph_edges", e))?;
        for edge in edges {
            stmt.execute(params![
                edge.from_path,
                edge.from_symbol,
                edge.to_path,
                edge.to_symbol,
                edge_kind_to_str(edge.kind),
                edge.confidence as f64,
                edge.line as i64,
            ])
            .map_err(|e| db_err("insert graph_edges", e))?;
        }
        Ok(())
    })();

    match res {
        Ok(()) => {
            conn.execute_batch("RELEASE SAVEPOINT sp_replace_edges;")
                .map_err(|e| db_err("release sp_replace_edges", e))?;
            Ok(())
        }
        Err(e) => {
            let _ = conn.execute_batch(
                "ROLLBACK TO SAVEPOINT sp_replace_edges; RELEASE SAVEPOINT sp_replace_edges;",
            );
            Err(e)
        }
    }
}

fn row_to_edge(row: &rusqlite::Row<'_>) -> rusqlite::Result<ResolvedEdge> {
    let kind_s: String = row.get(4)?;
    Ok(ResolvedEdge {
        from_path: row.get(0)?,
        from_symbol: row.get(1)?,
        to_path: row.get(2)?,
        to_symbol: row.get(3)?,
        kind: edge_kind_from_str(&kind_s),
        confidence: row.get::<_, f64>(5)? as f32,
        line: row.get::<_, i64>(6)?.max(0) as usize,
    })
}

pub fn query_callers(conn: &Connection, symbol: &str, limit: usize) -> Result<Vec<ResolvedEdge>> {
    let lim = limit.max(1) as i64;
    let suffix_pattern = format!("%::{symbol}");
    let dot_pattern = format!("%.{}", symbol);
    let mut stmt = conn
        .prepare(
            r#"
            SELECT from_path, from_symbol, to_path, to_symbol, kind, confidence, line
            FROM graph_edges
            WHERE kind = 'calls'
              AND (to_symbol = ?1 OR to_symbol LIKE ?2 OR to_symbol LIKE ?3 OR to_path = ?1)
            ORDER BY confidence DESC, from_path ASC, line ASC
            LIMIT ?4
            "#,
        )
        .map_err(|e| db_err("prepare query_callers", e))?;
    let rows = stmt
        .query_map(
            params![symbol, suffix_pattern, dot_pattern, lim],
            row_to_edge,
        )
        .map_err(|e| db_err("exec query_callers", e))?;
    Ok(rows.flatten().collect())
}

pub fn query_callees(conn: &Connection, symbol: &str, limit: usize) -> Result<Vec<ResolvedEdge>> {
    let lim = limit.max(1) as i64;
    let suffix_pattern = format!("%::{symbol}");
    let dot_pattern = format!("%.{}", symbol);
    let mut stmt = conn
        .prepare(
            r#"
            SELECT from_path, from_symbol, to_path, to_symbol, kind, confidence, line
            FROM graph_edges
            WHERE kind = 'calls'
              AND (from_symbol = ?1 OR from_symbol LIKE ?2 OR from_symbol LIKE ?3 OR from_path = ?1)
            ORDER BY confidence DESC, to_path ASC, line ASC
            LIMIT ?4
            "#,
        )
        .map_err(|e| db_err("prepare query_callees", e))?;
    let rows = stmt
        .query_map(
            params![symbol, suffix_pattern, dot_pattern, lim],
            row_to_edge,
        )
        .map_err(|e| db_err("exec query_callees", e))?;
    Ok(rows.flatten().collect())
}

type ImpactEdgeKey = (String, Option<String>, String, Option<String>, usize);

pub fn query_impact(
    conn: &Connection,
    seeds: &[String],
    max_depth: usize,
    limit: usize,
) -> Result<Vec<ResolvedEdge>> {
    let depth_limit = max_depth.clamp(1, 5);
    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    let mut out: Vec<ResolvedEdge> = Vec::new();
    let mut seen_edges: HashSet<ImpactEdgeKey> = HashSet::new();

    for seed in seeds {
        if !seed.is_empty() && visited.insert(seed.clone()) {
            queue.push_back((seed.clone(), 0));
        }
    }

    let mut stmt = conn
        .prepare(
            r#"
            SELECT from_path, from_symbol, to_path, to_symbol, kind, confidence, line
            FROM graph_edges
            WHERE to_path = ?1 OR to_symbol = ?1 OR to_symbol LIKE ?2
            ORDER BY confidence DESC, from_path ASC, line ASC
            LIMIT ?3
            "#,
        )
        .map_err(|e| db_err("prepare query_impact", e))?;

    while let Some((node, d)) = queue.pop_front() {
        if d >= depth_limit || out.len() >= limit.max(1) {
            continue;
        }
        let pattern = format!("%::{node}");
        let remaining = limit.max(1).saturating_sub(out.len()) as i64;
        let rows = stmt
            .query_map(params![node, pattern, remaining], row_to_edge)
            .map_err(|e| db_err("exec query_impact", e))?;
        for edge in rows.flatten() {
            let key = (
                edge.from_path.clone(),
                edge.from_symbol.clone(),
                edge.to_path.clone(),
                edge.to_symbol.clone(),
                edge.line,
            );
            if seen_edges.insert(key) {
                if visited.insert(edge.from_path.clone()) {
                    queue.push_back((edge.from_path.clone(), d + 1));
                }
                out.push(edge);
                if out.len() >= limit.max(1) {
                    break;
                }
            }
        }
    }

    Ok(out)
}

fn is_test_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.contains("_test.")
        || lower.contains(".test.")
        || lower.contains(".spec.")
        || lower.contains("test_")
}

pub fn query_tests_for(conn: &Connection, target: &str, limit: usize) -> Result<Vec<String>> {
    let mut tests: HashSet<String> = HashSet::new();
    let impact_edges = query_impact(
        conn,
        &[target.to_string()],
        3,
        limit.saturating_mul(4).max(32),
    )?;
    for edge in impact_edges {
        if is_test_path(&edge.from_path) {
            tests.insert(edge.from_path);
        }
        if tests.len() >= limit.max(1) {
            break;
        }
    }
    let mut list: Vec<String> = tests.into_iter().collect();
    list.sort();
    list.truncate(limit.max(1));
    Ok(list)
}
