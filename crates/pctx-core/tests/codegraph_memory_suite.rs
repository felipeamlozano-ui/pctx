use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use pctx_core::core::graph::{query_workspace_graph, CodeGraphEngine};
use pctx_core::core::memory::{mem_put, mem_search, mem_sync};
use pctx_core::core::ports::CodeGraphStore;

struct TempWs {
    dir: PathBuf,
}

impl TempWs {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "pctx_cg_mem_{}_{}_{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn cg_01_extracts_edges_and_detects_cycles() {
    let ws = TempWs::new("cg01");
    ws.write(
        "src/alpha.rs",
        "use crate::beta;\npub fn run_alpha() { run_beta(); }\n",
    );
    ws.write(
        "src/beta.rs",
        "use crate::alpha;\npub fn run_beta() { run_alpha(); }\n",
    );
    ws.write("src/leaf.rs", "pub fn helper() {}\n");

    let res = query_workspace_graph(&ws.dir, &["alpha".to_string()], 2, 2560).expect("graph");
    assert_eq!(res.files_indexed, 3);
    assert!(!res.edges.is_empty());
    assert!(
        !res.cycles.is_empty(),
        "expected cycle between alpha and beta"
    );
}

#[test]
fn cg_02_incremental_blake3_skips_unchanged() {
    let ws = TempWs::new("cg02");
    for i in 0..10 {
        ws.write(&format!("src/m_{i}.rs"), &format!("pub fn f_{i}() {{}}\n"));
    }

    let engine = CodeGraphEngine::for_workspace(&ws.dir);
    let first = engine.query_subgraph(&[], 1, 2560).expect("first");
    assert_eq!(first.files_indexed, 10);
    assert_eq!(first.reparsed_files, 10);

    let second = engine.query_subgraph(&[], 1, 2560).expect("second");
    assert_eq!(
        second.reparsed_files, 0,
        "unchanged files should not reparse"
    );

    ws.write("src/m_3.rs", "pub fn f_3_updated() {}\n");
    let third = engine.query_subgraph(&[], 1, 2560).expect("third");
    assert_eq!(third.reparsed_files, 1, "only modified file should reparse");
}

#[test]
fn cg_03_budget_cap_never_exceeded() {
    let ws = TempWs::new("cg03");
    for i in 0..30 {
        ws.write(
            &format!("src/mod_{i}.rs"),
            &format!("pub fn fn_a_{i}() {{}}\npub fn fn_b_{i}() {{}}\n"),
        );
    }

    let res = query_workspace_graph(&ws.dir, &[], 2, 1024).expect("budgeted");
    let encoded = serde_json::to_string(&res).unwrap();
    assert!(
        encoded.len() <= 1600,
        "graph output exceeded budget envelope: {} bytes",
        encoded.len()
    );
}

#[test]
fn mem_01_concurrent_put_and_delta_sync() {
    let ws = TempWs::new("mem01");
    let dir = Arc::new(ws.dir.clone());

    let mut handles = Vec::new();
    for tid in 0..8 {
        let d = dir.clone();
        handles.push(thread::spawn(move || {
            for j in 0..4 {
                let seq = mem_put(
                    &d,
                    &format!("worker-{tid}"),
                    "findings",
                    &format!("k_{tid}_{j}"),
                    &format!("val_{tid}_{j}"),
                    None,
                )
                .expect("put");
                assert!(seq >= 1);
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let (latest, all) = mem_sync(&ws.dir, 0, Some("findings"), 8192).expect("sync all");
    assert_eq!(latest, 32);
    assert_eq!(all.len(), 32);

    let (_, delta) = mem_sync(&ws.dir, 28, Some("findings"), 4096).expect("sync delta");
    assert_eq!(delta.len(), 4);
    assert_eq!(delta[0].seq, 29);
}

#[test]
fn mem_02_bm25_search_and_ttl() {
    let ws = TempWs::new("mem02");
    let _ = mem_put(
        &ws.dir,
        "w1",
        "shared",
        "auth_bug",
        "JWT expired in middleware",
        Some(1),
    )
    .unwrap();
    let _ = mem_put(
        &ws.dir,
        "w2",
        "shared",
        "db_pool",
        "Postgres pool max 20",
        None,
    )
    .unwrap();
    let _ = mem_put(
        &ws.dir,
        "w3",
        "shared",
        "ui_fix",
        "Updated button padding",
        None,
    )
    .unwrap();

    // auth_bug had ttl=1 and latest_seq=3 (3 - 1 = 2 > 1), so it should be expired.
    let expired = mem_search(&ws.dir, "JWT", Some("shared"), 5, 2048).unwrap();
    assert!(
        expired.is_empty(),
        "expired TTL entry should be filtered out"
    );

    let active = mem_search(&ws.dir, "Postgres", Some("shared"), 5, 2048).unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].key, "db_pool");
}

#[test]
fn cg_04_sqlite_v4_persists_and_queries_callers_impact() {
    let ws = TempWs::new("cg04");
    ws.write("src/lib_a.rs", "pub fn core_helper() -> i32 { 42 }\n");
    ws.write(
        "src/caller_b.rs",
        "use crate::lib_a::core_helper;\npub fn run_b() -> i32 { core_helper() }\n",
    );
    ws.write(
        "src/caller_b_test.rs",
        "use crate::caller_b::run_b;\npub fn test_run_b() { let _ = run_b(); }\n",
    );

    let res = query_workspace_graph(&ws.dir, &["core_helper".to_string()], 2, 4096).expect("graph");
    assert_eq!(res.files_indexed, 3);

    let db_path = ws.dir.join(".pctx").join("brain.db");
    assert!(
        db_path.exists(),
        "expected persistent brain.db to be created"
    );

    let conn = rusqlite::Connection::open(&db_path).expect("open brain.db");
    let loaded = pctx_core::core::graph::store::load_all_file_graphs(&conn).expect("load graphs");
    assert_eq!(loaded.len(), 3);

    let callers =
        pctx_core::core::graph::store::query_callers(&conn, "core_helper", 10).expect("callers");
    assert!(
        !callers.is_empty(),
        "expected persisted caller edge for core_helper"
    );

    let impact =
        pctx_core::core::graph::store::query_impact(&conn, &["src/lib_a.rs".to_string()], 2, 10)
            .expect("impact");
    assert!(
        impact.iter().any(|e| e.from_path.contains("caller_b.rs")),
        "expected caller_b.rs in impact of lib_a.rs, got {impact:?}"
    );
}
