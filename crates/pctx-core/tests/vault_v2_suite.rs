use std::fs;
use std::path::PathBuf;

use pctx_core::brain::schema::init_schema;
use pctx_core::brain::store::BrainStore;
use pctx_core::vault::ops::{
    append_checkpoint_atomic, board_for_role, brief_for_role, brief_for_role_with_graphify,
    recall_vault, skill_get, skill_match, skill_match_for_project, update_task_atomic,
};
use pctx_core::vault::sync::sync_vault;
use pctx_core::vault::{resolve_project, resolve_project_graphify};
use rusqlite::Connection;

fn temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let d = std::env::temp_dir().join(format!("pctx_v3_{name}_{nanos}"));
    fs::create_dir_all(&d).unwrap();
    d
}

fn setup_test_vault(dir: &std::path::Path) {
    fs::create_dir_all(dir.join(".pctx")).unwrap();
    fs::create_dir_all(dir.join("00_global")).unwrap();
    fs::create_dir_all(dir.join("01_projects/tupilingo/roles/frontend")).unwrap();
    fs::create_dir_all(dir.join("01_projects/tupilingo/roles/backend")).unwrap();
    fs::create_dir_all(dir.join("01_projects/pctx/roles/frontend")).unwrap();
    fs::create_dir_all(dir.join("01_projects/pctx/roles/coder")).unwrap();
    fs::create_dir_all(dir.join("02_skills")).unwrap();

    fs::write(
        dir.join(".pctx/projects.json"),
        r#"{"default":"_default","mappings":[{"pattern":"*TupiLingo*","project":"tupilingo"},{"pattern":"*RustCore*","project":"pctx"}],"graphify":{"tupilingo":{"repositoryId":"repo-tupi-123","fullName":"felipe/TupiLingo","defaultBranch":"main"}}}"#,
    )
    .unwrap();

    fs::write(
        dir.join("00_global/rules.md"),
        "---\ntype: global\nid: global-rules\nscope: global\nstatus: active\npriority: 1\n---\n# Global\nGLOBAL_SHARED_RULE PowerShell.\n",
    )
    .unwrap();

    fs::write(
        dir.join("01_projects/tupilingo/stack.md"),
        "---\ntype: project\nid: tupi-stack\nscope: project:tupilingo\nproject: tupilingo\nstatus: active\npriority: 1\n---\n# TupiLingo\nTUPI_ONLY_STACK Flutter Django.\n",
    )
    .unwrap();
    fs::write(
        dir.join("01_projects/tupilingo/roles/frontend/brief.md"),
        "---\ntype: brief\nid: tupi-fe-brief\nscope: project:tupilingo:role:frontend\nproject: tupilingo\nrole: frontend\nstatus: active\npriority: 1\n---\n# Frontend\nFEA11ALPHA widget flutter.\n",
    )
    .unwrap();
    fs::write(
        dir.join("01_projects/tupilingo/roles/frontend/tasks.md"),
        "---\ntype: tasks\nid: tupi-fe-tasks\nscope: project:tupilingo:role:frontend\nproject: tupilingo\nrole: frontend\nstatus: active\npriority: 1\n---\n# Tasks\n- [ ] T-001 Ajustar FEA11ALPHA #prio1\n- [ ] T-002 Outro item #prio2\n",
    )
    .unwrap();

    fs::write(
        dir.join("01_projects/tupilingo/roles/backend/brief.md"),
        "---\ntype: brief\nid: tupi-be-brief\nscope: project:tupilingo:role:backend\nproject: tupilingo\nrole: backend\nstatus: active\npriority: 1\n---\n# Backend\nBEZ99OMEGA django migration.\n",
    )
    .unwrap();
    fs::write(
        dir.join("01_projects/tupilingo/roles/backend/tasks.md"),
        "---\ntype: tasks\nid: tupi-be-tasks\nscope: project:tupilingo:role:backend\nproject: tupilingo\nrole: backend\nstatus: active\npriority: 1\n---\n# Tasks\n- [ ] T-001 Corrigir BEZ99OMEGA #prio1\n",
    )
    .unwrap();

    fs::write(
        dir.join("01_projects/pctx/stack.md"),
        "---\ntype: project\nid: pctx-stack\nscope: project:pctx\nproject: pctx\nstatus: active\npriority: 1\n---\n# pctx\nRUSTCORE_X99_UNIQUE rusqlite blake3.\n",
    )
    .unwrap();
    fs::write(
        dir.join("01_projects/pctx/roles/frontend/brief.md"),
        "---\ntype: brief\nid: pctx-fe-brief\nscope: project:pctx:role:frontend\nproject: pctx\nrole: frontend\nstatus: active\npriority: 1\n---\n# Frontend pctx\nPCTX_FE_SECRET_777.\n",
    )
    .unwrap();
    fs::write(
        dir.join("01_projects/pctx/roles/coder/tasks.md"),
        "---\ntype: tasks\nid: pctx-coder-tasks\nscope: project:pctx:role:coder\nproject: pctx\nrole: coder\nstatus: active\npriority: 1\n---\n# Tasks pctx\n- [ ] T-001 Evoluir PCTX_ONLY_RUST #prio1\n",
    )
    .unwrap();

    fs::write(
        dir.join("02_skills/flutter-ui.md"),
        "---\ntype: skill\nid: skill-flutter-ui\nscope: skill\nprojects: [tupilingo]\nname: flutter-ui\ndescription: \"Build responsive Flutter widgets and Cupertino layouts\"\ntriggers: [flutter, widget, cupertino, dart]\nstatus: active\npriority: 2\n---\n# Flutter UI\nBody.\n",
    )
    .unwrap();
    fs::write(
        dir.join("02_skills/global-debug.md"),
        "---\ntype: skill\nid: skill-global-debug\nscope: skill\nname: global-debug\ndescription: \"Systematic debugging workflow\"\ntriggers: [debug, widget, error]\nstatus: active\npriority: 2\n---\n# Global Debug\nBody.\n",
    )
    .unwrap();
}

#[test]
fn migration_v1_to_v3_is_idempotent_and_fixes_symbols_au() {
    let ws = temp_dir("mig");
    let pctx = ws.join(".pctx");
    fs::create_dir_all(&pctx).unwrap();
    let db = pctx.join("brain.db");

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

    init_schema(&conn).unwrap();
    init_schema(&conn).unwrap();

    let ver: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ver, 5);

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
fn vault_sync_project_role_isolation_and_atomic_cas() {
    let ws = temp_dir("ws");
    let vault = temp_dir("vault");
    setup_test_vault(&vault);

    // Project resolution from workspace path
    assert_eq!(
        resolve_project(
            &vault,
            std::path::Path::new(r"C:\Users\Felipe\Desktop\TupiLingo"),
            None
        ),
        "tupilingo"
    );
    assert_eq!(
        resolve_project(
            &vault,
            std::path::Path::new(r"C:\Users\Felipe\Downloads\RustCore"),
            None
        ),
        "pctx"
    );
    assert_eq!(
        resolve_project(&vault, std::path::Path::new(r"C:\Temp\UnknownRepo"), None),
        "_default"
    );

    let mut store = BrainStore::open(&ws).unwrap();
    let s1 = sync_vault(store.conn_mut(), &vault).unwrap();
    assert_eq!(s1.scanned, 11);
    assert_eq!(s1.updated, 11);

    let s2 = sync_vault(store.conn_mut(), &vault).unwrap();
    assert_eq!(s2.skipped_fast_path, 11);
    assert_eq!(s2.updated, 0);

    // Role isolation inside tupilingo
    let fe_brief = brief_for_role(store.conn(), "tupilingo", "frontend", 400).unwrap();
    assert!(fe_brief.contains("FEA11ALPHA"));
    assert!(fe_brief.contains("TUPI_ONLY_STACK"));
    assert!(!fe_brief.contains("BEZ99OMEGA"));
    assert!(!fe_brief.contains("RUSTCORE_X99_UNIQUE"));
    assert!(!fe_brief.contains("PCTX_FE_SECRET_777"));

    // Cross-project isolation (pctx vs tupilingo) even for the SAME role 'frontend'
    let pctx_fe_brief = brief_for_role(store.conn(), "pctx", "frontend", 400).unwrap();
    assert!(pctx_fe_brief.contains("PCTX_FE_SECRET_777"));
    assert!(pctx_fe_brief.contains("RUSTCORE_X99_UNIQUE"));
    assert!(!pctx_fe_brief.contains("FEA11ALPHA"));
    assert!(!pctx_fe_brief.contains("TUPI_ONLY_STACK"));

    let cross_recall = recall_vault(
        store.conn(),
        "RUSTCORE_X99_UNIQUE",
        "tupilingo",
        Some("frontend"),
        5,
    )
    .unwrap();
    assert!(
        cross_recall.is_empty(),
        "tupilingo leaked pctx docs: {:?}",
        cross_recall
    );

    let tupi_board = board_for_role(store.conn(), "tupilingo", Some("frontend"), false).unwrap();
    assert_eq!(tupi_board.len(), 2);
    assert!(tupi_board.iter().all(|t| t.role == "frontend"));

    // Global docs remain accessible from any project
    let global_recall = recall_vault(
        store.conn(),
        "GLOBAL_SHARED_RULE",
        "tupilingo",
        Some("frontend"),
        5,
    )
    .unwrap();
    assert_eq!(global_recall.len(), 1);

    // Graphify project binding (exclusive to configured projects)
    let tupi_g = resolve_project_graphify(&vault, "tupilingo");
    assert_eq!(
        tupi_g.as_ref().map(|g| g.repository_id.as_str()),
        Some("repo-tupi-123")
    );
    assert!(resolve_project_graphify(&vault, "pctx").is_none());
    assert!(resolve_project_graphify(&vault, "_default").is_none());

    let fe_brief_g =
        brief_for_role_with_graphify(store.conn(), "tupilingo", "frontend", 400, tupi_g.as_ref())
            .unwrap();
    assert!(fe_brief_g.contains("Graphify: repo=repo-tupi-123 (felipe/TupiLingo)"));
    assert!(!fe_brief.contains("Graphify:"));

    // Skill matching (unscoped vs project-scoped)
    let skills = skill_match(
        store.conn(),
        &vault,
        "need a flutter widget layout",
        3,
        false,
    )
    .unwrap();
    assert_eq!(skills[0].skill_id, "skill-flutter-ui");
    let tupi_skills = skill_match_for_project(
        store.conn(),
        &vault,
        "need a flutter widget layout",
        Some("tupilingo"),
        3,
        false,
    )
    .unwrap();
    assert!(tupi_skills.iter().any(|s| s.skill_id == "skill-flutter-ui"));
    let rr_skills = skill_match_for_project(
        store.conn(),
        &vault,
        "need a flutter widget layout",
        Some("ruin_runner"),
        3,
        false,
    )
    .unwrap();
    assert!(!rr_skills.iter().any(|s| s.skill_id == "skill-flutter-ui"));
    assert!(rr_skills.iter().any(|s| s.skill_id == "skill-global-debug"));
    let default_skills = skill_match_for_project(
        store.conn(),
        &vault,
        "flutter-ui",
        Some("_default"),
        3,
        false,
    )
    .unwrap();
    assert!(!default_skills
        .iter()
        .any(|s| s.skill_id == "skill-flutter-ui"));
    // skill_get remains unrestricted by project
    let exact = skill_get(store.conn(), &vault, "flutter-ui").unwrap();
    assert!(exact.body.as_deref().unwrap_or("").contains("Flutter UI"));

    // Atomic checkbox update scoped to tupilingo/frontend
    let line = update_task_atomic(
        store.conn_mut(),
        &vault,
        "tupilingo",
        "frontend",
        "T-001",
        true,
    )
    .unwrap();
    assert!(line.starts_with("- [x] T-001"));
    let tasks_raw =
        fs::read_to_string(vault.join("01_projects/tupilingo/roles/frontend/tasks.md")).unwrap();
    assert!(tasks_raw.contains("- [x] T-001 Ajustar FEA11ALPHA"));
    assert!(tasks_raw.contains("- [ ] T-002 Outro item"));

    // CAS conflict detection
    let modified = tasks_raw.replace("- [ ] T-002 Outro item", "- [ ] T-002 Editado no Obsidian");
    fs::write(
        vault.join("01_projects/tupilingo/roles/frontend/tasks.md"),
        modified,
    )
    .unwrap();
    let conflict = update_task_atomic(
        store.conn_mut(),
        &vault,
        "tupilingo",
        "frontend",
        "T-002",
        true,
    );
    assert!(conflict.is_err());

    // Atomic checkpoint append scoped to tupilingo/frontend
    let handoff = append_checkpoint_atomic(
        store.conn_mut(),
        &vault,
        "tupilingo",
        "frontend",
        "Tela de login ajustada",
        Some("Rodar flutter analyze"),
    )
    .unwrap();
    assert!(handoff
        .to_string_lossy()
        .replace('\\', "/")
        .contains("01_projects/tupilingo/roles/frontend/handoff.md"));

    let _ = fs::remove_dir_all(&ws);
    let _ = fs::remove_dir_all(&vault);
}
