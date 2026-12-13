use std::fs;
use std::path::PathBuf;

use pctx::brain::schema::init_schema;
use pctx::brain::store::BrainStore;
use pctx::vault::ops::{
    append_checkpoint_atomic, board_for_role, brief_for_role, recall_vault, skill_get, skill_match,
    update_task_atomic,
};
use pctx::vault::sync::sync_vault;
use rusqlite::Connection;

fn temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let d = std::env::temp_dir().join(format!("pctx_v2_{name}_{nanos}"));
    fs::create_dir_all(&d).unwrap();
    d
}

fn setup_test_vault(dir: &std::path::Path) {
    fs::create_dir_all(dir.join("00_core")).unwrap();
    fs::create_dir_all(dir.join("01_roles/frontend")).unwrap();
    fs::create_dir_all(dir.join("01_roles/backend")).unwrap();
    fs::create_dir_all(dir.join("02_skills")).unwrap();

    fs::write(
        dir.join("00_core/stack.md"),
        "---\ntype: core\nid: core-stack\nscope: core\nstatus: active\npriority: 1\n---\n# Stack\nFlutter e Django compartilhados.\n",
    )
    .unwrap();

    fs::write(
        dir.join("01_roles/frontend/brief.md"),
        "---\ntype: brief\nid: fe-brief\nscope: role:frontend\nrole: frontend\nstatus: active\npriority: 1\n---\n# Frontend\nFEA11ALPHA widget flutter.\n",
    )
    .unwrap();
    fs::write(
        dir.join("01_roles/frontend/tasks.md"),
        "---\ntype: tasks\nid: fe-tasks\nscope: role:frontend\nrole: frontend\nstatus: active\npriority: 1\n---\n# Tasks\n- [ ] T-001 Ajustar FEA11ALPHA #prio1\n- [ ] T-002 Outro item #prio2\n",
    )
    .unwrap();

    fs::write(
        dir.join("01_roles/backend/brief.md"),
        "---\ntype: brief\nid: be-brief\nscope: role:backend\nrole: backend\nstatus: active\npriority: 1\n---\n# Backend\nBEZ99OMEGA django migration.\n",
    )
    .unwrap();
    fs::write(
        dir.join("01_roles/backend/tasks.md"),
        "---\ntype: tasks\nid: be-tasks\nscope: role:backend\nrole: backend\nstatus: active\npriority: 1\n---\n# Tasks\n- [ ] T-001 Corrigir BEZ99OMEGA #prio1\n",
    )
    .unwrap();

    fs::write(
        dir.join("02_skills/flutter-ui.md"),
        "---\ntype: skill\nid: skill-flutter-ui\nscope: skill\nname: flutter-ui\ndescription: \"Build responsive Flutter widgets and Cupertino layouts\"\ntriggers: [flutter, widget, cupertino, dart]\nstatus: active\npriority: 2\n---\n# Flutter UI\nBody.\n",
    )
    .unwrap();
}

#[test]
fn migration_v1_to_v2_is_idempotent_and_fixes_symbols_au() {
    let ws = temp_dir("mig");
    let pctx = ws.join(".pctx");
    fs::create_dir_all(&pctx).unwrap();
    let db = pctx.join("brain.db");

    // Simulate v1 schema (user_version = 0, no symbols_au, no scope column on memories_meta)
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        r#"
        CREATE TABLE symbols_meta (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            file_path TEXT NOT NULL,
            symbol_name TEXT NOT NULL,
            symbol_kind TEXT NOT NULL,
            signature TEXT NOT NULL,
            start_line INTEGER NOT NULL,
            end_line INTEGER NOT NULL,
            doc_summary TEXT NOT NULL,
            lang TEXT NOT NULL,
            search_tokens TEXT NOT NULL
        );
        CREATE VIRTUAL TABLE symbols_fts USING fts5(
            file_path, symbol_name, symbol_kind, signature, doc_summary, lang, search_tokens,
            content='symbols_meta', content_rowid='id', tokenize='unicode61'
        );
        CREATE TRIGGER symbols_ai AFTER INSERT ON symbols_meta BEGIN
            INSERT INTO symbols_fts(rowid, file_path, symbol_name, symbol_kind, signature, doc_summary, lang, search_tokens)
            VALUES (new.id, new.file_path, new.symbol_name, new.symbol_kind, new.signature, new.doc_summary, new.lang, new.search_tokens);
        END;
        CREATE TABLE memories_meta (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            workspace TEXT NOT NULL, session_id TEXT NOT NULL, category TEXT NOT NULL,
            title TEXT NOT NULL, summary TEXT NOT NULL, related_files TEXT NOT NULL,
            git_head TEXT NOT NULL, file_hashes TEXT NOT NULL, created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL, search_tokens TEXT NOT NULL
        );
        INSERT INTO symbols_meta (file_path, symbol_name, symbol_kind, signature, start_line, end_line, doc_summary, lang, search_tokens)
        VALUES ('a.rs', 'old_sym', 'fn', 'fn old_sym()', 1, 5, 'doc', 'rust', 'old_sym');
        INSERT INTO memories_meta (workspace, session_id, category, title, summary, related_files, git_head, file_hashes, created_at, updated_at, search_tokens)
        VALUES ('ws', 's1', 'decision', 'v1 mem', 'preserved', '', '', '{}', 1, 1, 'v1');
        "#,
    )
    .unwrap();

    // Run v2 migration twice (idempotency check)
    init_schema(&conn).unwrap();
    init_schema(&conn).unwrap();

    let ver: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(ver, 2);

    // Preserved v1 memory + default scope
    let (title, scope): (String, String) = conn
        .query_row("SELECT title, scope FROM memories_meta LIMIT 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(title, "v1 mem");
    assert_eq!(scope, "core");

    // Verify symbols_au trigger works on UPDATE
    conn.execute(
        "UPDATE symbols_meta SET symbol_name = 'new_renamed_sym', signature = 'fn new_renamed_sym()', search_tokens = 'new_renamed_sym' WHERE id = 1",
        [],
    )
    .unwrap();
    let new_hits: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM symbols_fts WHERE symbols_fts MATCH 'new_renamed_sym'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let old_hits: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM symbols_fts WHERE symbols_fts MATCH 'old_sym'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(new_hits, 1);
    assert_eq!(old_hits, 0);

    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn vault_sync_isolation_and_atomic_task_cas() {
    let ws = temp_dir("ws");
    let vault = temp_dir("vault");
    setup_test_vault(&vault);

    let mut store = BrainStore::open(&ws).unwrap();
    let s1 = sync_vault(store.conn_mut(), &vault).unwrap();
    assert_eq!(s1.scanned, 6);
    assert_eq!(s1.updated, 6);

    // Second sync with no changes must hit fast-path for all files
    let s2 = sync_vault(store.conn_mut(), &vault).unwrap();
    assert_eq!(s2.scanned, 6);
    assert_eq!(s2.skipped_fast_path, 6);
    assert_eq!(s2.updated, 0);

    // Strict isolation: frontend never sees backend canary, and vice-versa
    let fe_brief = brief_for_role(store.conn(), "frontend", 400).unwrap();
    assert!(fe_brief.contains("FEA11ALPHA"));
    assert!(!fe_brief.contains("BEZ99OMEGA"));

    let be_brief = brief_for_role(store.conn(), "backend", 400).unwrap();
    assert!(be_brief.contains("BEZ99OMEGA"));
    assert!(!be_brief.contains("FEA11ALPHA"));

    let fe_recall = recall_vault(store.conn(), "BEZ99OMEGA", Some("frontend"), 5).unwrap();
    assert!(fe_recall.is_empty(), "frontend leaked backend canary!");

    let fe_board = board_for_role(store.conn(), Some("frontend"), false).unwrap();
    assert_eq!(fe_board.len(), 2);
    assert!(fe_board.iter().all(|t| t.role == "frontend"));

    // Skill matching (lightweight + exact Top-1 + full body + assets_dir)
    let skills = skill_match(store.conn(), &vault, "need a flutter widget layout", 3, false).unwrap();
    assert!(!skills.is_empty());
    assert_eq!(skills[0].skill_id, "skill-flutter-ui");
    assert!(skills[0].body.is_none());

    let exact = skill_get(store.conn(), &vault, "flutter-ui").unwrap();
    assert_eq!(exact.skill_id, "skill-flutter-ui");
    assert!(exact.body.as_deref().unwrap_or("").contains("Flutter UI"));

    // Atomic checkbox update
    let line = update_task_atomic(store.conn_mut(), &vault, "frontend", "T-001", true).unwrap();
    assert!(line.starts_with("- [x] T-001"));
    let tasks_raw = fs::read_to_string(vault.join("01_roles/frontend/tasks.md")).unwrap();
    assert!(tasks_raw.contains("- [x] T-001 Ajustar FEA11ALPHA"));
    assert!(tasks_raw.contains("- [ ] T-002 Outro item"));

    // Simulate external Obsidian edit on T-002 without syncing -> CAS must reject
    let modified = tasks_raw.replace("- [ ] T-002 Outro item", "- [ ] T-002 Editado no Obsidian");
    fs::write(vault.join("01_roles/frontend/tasks.md"), modified).unwrap();
    let conflict = update_task_atomic(store.conn_mut(), &vault, "frontend", "T-002", true);
    assert!(conflict.is_err());

    // Atomic checkpoint append
    let handoff = append_checkpoint_atomic(
        store.conn_mut(),
        &vault,
        "frontend",
        "Tela de login ajustada",
        Some("Rodar flutter analyze"),
    )
    .unwrap();
    let h_raw = fs::read_to_string(handoff).unwrap();
    assert!(h_raw.contains("Tela de login ajustada"));

    let _ = fs::remove_dir_all(&ws);
    let _ = fs::remove_dir_all(&vault);
}
