use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::types::{PctxError, Result};

pub const SCHEMA_VERSION: i32 = 5;

pub fn apply_readonly_pragmas(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        PRAGMA busy_timeout = 3000;
        PRAGMA temp_store = MEMORY;
        PRAGMA foreign_keys = ON;
        "#,
    )
    .map_err(|e| PctxError::Config(format!("sqlite readonly pragmas failed: {e}")))
}

fn backup_v4_path(db_path: &Path) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(".v4.bak");
    PathBuf::from(os)
}

fn backup_v4_file_atomic(db_path: &Path) -> Result<PathBuf> {
    let bak_path = backup_v4_path(db_path);
    if bak_path.exists() {
        return Ok(bak_path);
    }
    let mut tmp_os = bak_path.as_os_str().to_os_string();
    tmp_os.push(".tmp");
    let tmp_path = PathBuf::from(tmp_os);
    fs::copy(db_path, &tmp_path).map_err(|e| {
        PctxError::Config(format!(
            "failed to copy v4 backup {} -> {}: {e}",
            db_path.display(),
            tmp_path.display()
        ))
    })?;
    fs::rename(&tmp_path, &bak_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        PctxError::Config(format!(
            "failed to atomically rename v4 backup {} -> {}: {e}",
            tmp_path.display(),
            bak_path.display()
        ))
    })?;
    Ok(bak_path)
}

/// If `db_path` exists and has `PRAGMA user_version == 4`, atomically copies it
/// to `<db_path>.v4.bak` (after checkpointing WAL) before migrating to v5.
/// Returns `Ok(Some(backup_path))` if a v4 backup was created/present, `Ok(None)` otherwise.
pub fn migrate_v4_to_v5_with_backup(db_path: &Path) -> Result<Option<PathBuf>> {
    if !db_path.exists() {
        return Ok(None);
    }
    let conn = Connection::open(db_path)
        .map_err(|e| PctxError::Config(format!("failed to open {}: {e}", db_path.display())))?;
    let ver: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap_or(0);
    if ver == 4 {
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        let bak_path = backup_v4_file_atomic(db_path)?;
        init_schema(&conn)?;
        return Ok(Some(bak_path));
    }
    if ver < SCHEMA_VERSION {
        init_schema(&conn)?;
    }
    Ok(None)
}

pub fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        PRAGMA busy_timeout = 3000;
        PRAGMA temp_store = MEMORY;
        PRAGMA foreign_keys = ON;
        "#,
    )
    .map_err(|e| PctxError::Config(format!("sqlite pragmas failed: {e}")))?;

    let ver: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap_or(0);
    if ver >= SCHEMA_VERSION {
        return Ok(());
    }

    if ver == 4 {
        if let Some(raw_path) = conn.path() {
            let db_path = Path::new(raw_path);
            if !raw_path.is_empty() && db_path.exists() {
                let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
                let _ = backup_v4_file_atomic(db_path)?;
            }
        }
    }

    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        "#,
    )
    .map_err(|e| PctxError::Config(format!("sqlite wal pragma failed: {e}")))?;

    conn.execute_batch(
        r#"
        BEGIN IMMEDIATE;

        CREATE TABLE IF NOT EXISTS indexed_files (
            path TEXT PRIMARY KEY,
            mtime_ns INTEGER NOT NULL,
            size INTEGER NOT NULL,
            hash TEXT NOT NULL,
            lang TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS file_activity (
            path TEXT PRIMARY KEY,
            touch_count INTEGER NOT NULL DEFAULT 1,
            last_touched INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS symbols_meta (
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

        CREATE INDEX IF NOT EXISTS idx_symbols_file_path ON symbols_meta(file_path);

        CREATE VIRTUAL TABLE IF NOT EXISTS symbols_fts USING fts5(
            file_path,
            symbol_name,
            symbol_kind,
            signature,
            doc_summary,
            lang,
            search_tokens,
            content='symbols_meta',
            content_rowid='id',
            tokenize='unicode61'
        );

        CREATE TRIGGER IF NOT EXISTS symbols_ai AFTER INSERT ON symbols_meta BEGIN
            INSERT INTO symbols_fts(rowid, file_path, symbol_name, symbol_kind, signature, doc_summary, lang, search_tokens)
            VALUES (new.id, new.file_path, new.symbol_name, new.symbol_kind, new.signature, new.doc_summary, new.lang, new.search_tokens);
        END;

        CREATE TRIGGER IF NOT EXISTS symbols_ad AFTER DELETE ON symbols_meta BEGIN
            INSERT INTO symbols_fts(symbols_fts, rowid, file_path, symbol_name, symbol_kind, signature, doc_summary, lang, search_tokens)
            VALUES ('delete', old.id, old.file_path, old.symbol_name, old.symbol_kind, old.signature, old.doc_summary, old.lang, old.search_tokens);
        END;

        CREATE TRIGGER IF NOT EXISTS symbols_au AFTER UPDATE ON symbols_meta BEGIN
            INSERT INTO symbols_fts(symbols_fts, rowid, file_path, symbol_name, symbol_kind, signature, doc_summary, lang, search_tokens)
            VALUES ('delete', old.id, old.file_path, old.symbol_name, old.symbol_kind, old.signature, old.doc_summary, old.lang, old.search_tokens);
            INSERT INTO symbols_fts(rowid, file_path, symbol_name, symbol_kind, signature, doc_summary, lang, search_tokens)
            VALUES (new.id, new.file_path, new.symbol_name, new.symbol_kind, new.signature, new.doc_summary, new.lang, new.search_tokens);
        END;

        CREATE TABLE IF NOT EXISTS memories_meta (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            workspace TEXT NOT NULL,
            session_id TEXT NOT NULL,
            category TEXT NOT NULL,
            title TEXT NOT NULL,
            summary TEXT NOT NULL,
            related_files TEXT NOT NULL,
            git_head TEXT NOT NULL,
            file_hashes TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            search_tokens TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_memories_category ON memories_meta(category, updated_at DESC);

        CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(
            workspace,
            category,
            title,
            summary,
            related_files,
            search_tokens,
            content='memories_meta',
            content_rowid='id',
            tokenize='unicode61'
        );

        CREATE TRIGGER IF NOT EXISTS memories_ai AFTER INSERT ON memories_meta BEGIN
            INSERT INTO memories_fts(rowid, workspace, category, title, summary, related_files, search_tokens)
            VALUES (new.id, new.workspace, new.category, new.title, new.summary, new.related_files, new.search_tokens);
        END;

        CREATE TRIGGER IF NOT EXISTS memories_ad AFTER DELETE ON memories_meta BEGIN
            INSERT INTO memories_fts(memories_fts, rowid, workspace, category, title, summary, related_files, search_tokens)
            VALUES ('delete', old.id, old.workspace, old.category, old.title, old.summary, old.related_files, old.search_tokens);
        END;

        CREATE TRIGGER IF NOT EXISTS memories_au AFTER UPDATE ON memories_meta BEGIN
            INSERT INTO memories_fts(memories_fts, rowid, workspace, category, title, summary, related_files, search_tokens)
            VALUES ('delete', old.id, old.workspace, old.category, old.title, old.summary, old.related_files, old.search_tokens);
            INSERT INTO memories_fts(rowid, workspace, category, title, summary, related_files, search_tokens)
            VALUES (new.id, new.workspace, new.category, new.title, new.summary, new.related_files, new.search_tokens);
        END;

        CREATE TABLE IF NOT EXISTS vault_docs (
            path TEXT PRIMARY KEY,
            doc_id TEXT NOT NULL,
            scope TEXT NOT NULL,
            doc_type TEXT NOT NULL,
            role TEXT,
            status TEXT,
            priority INTEGER,
            updated_at TEXT,
            mtime INTEGER NOT NULL,
            size INTEGER NOT NULL,
            blake3 TEXT NOT NULL,
            frontmatter_json TEXT NOT NULL,
            summary TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_vault_docs_scope ON vault_docs(scope, doc_type);

        CREATE TABLE IF NOT EXISTS vault_tasks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            doc_path TEXT NOT NULL REFERENCES vault_docs(path) ON DELETE CASCADE,
            line_num INTEGER NOT NULL,
            task_id TEXT,
            project TEXT NOT NULL DEFAULT '_default',
            role TEXT NOT NULL,
            status TEXT NOT NULL,
            priority INTEGER NOT NULL DEFAULT 3,
            text TEXT NOT NULL,
            line_hash TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_vault_tasks_role_status ON vault_tasks(role, status, priority, line_num);

        CREATE VIRTUAL TABLE IF NOT EXISTS skills_fts USING fts5(
            skill_id,
            triggers,
            tags,
            title,
            summary,
            doc_path UNINDEXED,
            tokenize='unicode61 remove_diacritics 2'
        );

        CREATE VIRTUAL TABLE IF NOT EXISTS vault_docs_fts USING fts5(
            doc_path UNINDEXED,
            scope UNINDEXED,
            title,
            summary,
            body,
            tokenize='unicode61 remove_diacritics 2'
        );

        CREATE TABLE IF NOT EXISTS graph_files (
            path TEXT PRIMARY KEY,
            lang TEXT NOT NULL,
            blake3_hash BLOB NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS graph_symbols (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            file_path TEXT NOT NULL REFERENCES graph_files(path) ON DELETE CASCADE,
            name TEXT NOT NULL,
            qualified_name TEXT NOT NULL,
            kind TEXT NOT NULL,
            container TEXT,
            visibility TEXT NOT NULL,
            line INTEGER NOT NULL,
            end_line INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_graph_symbols_file_path ON graph_symbols(file_path);
        CREATE INDEX IF NOT EXISTS idx_graph_symbols_name ON graph_symbols(name);
        CREATE INDEX IF NOT EXISTS idx_graph_symbols_qualified_name ON graph_symbols(qualified_name);

        CREATE TABLE IF NOT EXISTS graph_imports (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            file_path TEXT NOT NULL REFERENCES graph_files(path) ON DELETE CASCADE,
            raw TEXT NOT NULL,
            module_path TEXT NOT NULL,
            imported_names_json TEXT NOT NULL,
            alias TEXT,
            line INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_graph_imports_file_path ON graph_imports(file_path);

        CREATE TABLE IF NOT EXISTS graph_calls (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            file_path TEXT NOT NULL REFERENCES graph_files(path) ON DELETE CASCADE,
            callee TEXT NOT NULL,
            receiver TEXT,
            enclosing TEXT,
            line INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_graph_calls_file_path ON graph_calls(file_path);

        CREATE TABLE IF NOT EXISTS graph_edges (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            from_path TEXT NOT NULL REFERENCES graph_files(path) ON DELETE CASCADE,
            from_symbol TEXT,
            to_path TEXT NOT NULL,
            to_symbol TEXT,
            kind TEXT NOT NULL,
            confidence REAL NOT NULL,
            line INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_graph_edges_from_path ON graph_edges(from_path);
        CREATE INDEX IF NOT EXISTS idx_graph_edges_to_path ON graph_edges(to_path);
        CREATE INDEX IF NOT EXISTS idx_graph_edges_from_symbol ON graph_edges(from_symbol);
        CREATE INDEX IF NOT EXISTS idx_graph_edges_to_symbol ON graph_edges(to_symbol);
        CREATE INDEX IF NOT EXISTS idx_graph_edges_kind ON graph_edges(kind);

        CREATE TABLE IF NOT EXISTS browser_recipes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL UNIQUE,
            url_pattern TEXT NOT NULL,
            steps_json TEXT NOT NULL,
            fallbacks_json TEXT NOT NULL DEFAULT '[]',
            success_count INTEGER NOT NULL DEFAULT 0,
            fail_count INTEGER NOT NULL DEFAULT 0,
            last_used_at INTEGER
        );

        CREATE TABLE IF NOT EXISTS swarm_sessions (
            session_id TEXT PRIMARY KEY,
            workspace_slug TEXT NOT NULL,
            dag_json TEXT NOT NULL,
            current_epoch INTEGER NOT NULL DEFAULT 0,
            status TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS semantic_embeddings (
            entity_type TEXT NOT NULL,
            entity_id TEXT NOT NULL,
            model_id TEXT NOT NULL,
            vector_blob BLOB NOT NULL,
            content_hash TEXT NOT NULL,
            PRIMARY KEY (entity_type, entity_id, model_id)
        );

        COMMIT;
        "#,
    )
    .map_err(|e| PctxError::Config(format!("sqlite schema init failed: {e}")))?;

    // Idempotent ALTER TABLE for v1 databases upgrading to v2
    let has_scope: bool = conn
        .prepare("PRAGMA table_info(memories_meta)")
        .and_then(|mut st| {
            let rows = st.query_map([], |r| r.get::<_, String>(1))?;
            Ok(rows.flatten().any(|c| c == "scope"))
        })
        .unwrap_or(false);

    if !has_scope {
        conn.execute_batch(
            "BEGIN IMMEDIATE; ALTER TABLE memories_meta ADD COLUMN scope TEXT NOT NULL DEFAULT 'core'; COMMIT;",
        )
        .map_err(|e| PctxError::Config(format!("memories_meta scope migration failed: {e}")))?;
    }

    let has_proj: bool = conn
        .prepare("PRAGMA table_info(vault_tasks)")
        .and_then(|mut st| {
            let rows = st.query_map([], |r| r.get::<_, String>(1))?;
            Ok(rows.flatten().any(|c| c == "project"))
        })
        .unwrap_or(false);

    if !has_proj {
        conn.execute_batch(
            "BEGIN IMMEDIATE; ALTER TABLE vault_tasks ADD COLUMN project TEXT NOT NULL DEFAULT '_default'; COMMIT;",
        )
        .map_err(|e| PctxError::Config(format!("vault_tasks project migration failed: {e}")))?;
    }

    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_vault_tasks_proj_role_status ON vault_tasks(project, role, status, priority, line_num);",
    )
    .map_err(|e| PctxError::Config(format!("vault_tasks project index failed: {e}")))?;

    conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))
        .map_err(|e| PctxError::Config(format!("set user_version failed: {e}")))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table_exists(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
            > 0
    }

    fn create_v4_db(path: &Path) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE memories_meta (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                workspace TEXT NOT NULL,
                session_id TEXT NOT NULL,
                category TEXT NOT NULL,
                title TEXT NOT NULL,
                summary TEXT NOT NULL,
                related_files TEXT NOT NULL,
                git_head TEXT NOT NULL,
                file_hashes TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                search_tokens TEXT NOT NULL,
                scope TEXT NOT NULL DEFAULT 'core'
            );
            CREATE TABLE vault_docs (
                path TEXT PRIMARY KEY,
                doc_id TEXT NOT NULL,
                scope TEXT NOT NULL,
                doc_type TEXT NOT NULL,
                role TEXT,
                status TEXT,
                priority INTEGER,
                updated_at TEXT,
                mtime INTEGER NOT NULL,
                size INTEGER NOT NULL,
                blake3 TEXT NOT NULL,
                frontmatter_json TEXT NOT NULL,
                summary TEXT NOT NULL
            );
            CREATE TABLE vault_tasks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                doc_path TEXT NOT NULL REFERENCES vault_docs(path) ON DELETE CASCADE,
                line_num INTEGER NOT NULL,
                task_id TEXT,
                project TEXT NOT NULL DEFAULT '_default',
                role TEXT NOT NULL,
                status TEXT NOT NULL,
                priority INTEGER NOT NULL DEFAULT 3,
                text TEXT NOT NULL,
                line_hash TEXT NOT NULL
            );
            INSERT INTO memories_meta (
                workspace, session_id, category, title, summary, related_files,
                git_head, file_hashes, created_at, updated_at, search_tokens, scope
            ) VALUES (
                'ws', 's1', 'decision', 'Keep v4 data', 'Important decision', '[]',
                'abc123', '{}', 100, 200, 'keep v4 data', 'core'
            );
            INSERT INTO vault_docs (
                path, doc_id, scope, doc_type, role, status, priority, updated_at,
                mtime, size, blake3, frontmatter_json, summary
            ) VALUES (
                'tasks/todo.md', 'doc1', 'project', 'tasks', 'dev', 'open', 1, '2026-01-01',
                100, 42, 'deadbeef', '{}', 'Tasks doc'
            );
            INSERT INTO vault_tasks (
                doc_path, line_num, task_id, project, role, status, priority, text, line_hash
            ) VALUES (
                'tasks/todo.md', 10, 'T-1', 'pctx', 'dev', 'todo', 1, 'Migrate schema cleanly', 'h1'
            );
            PRAGMA user_version = 4;
            "#,
        )
        .unwrap();
    }

    #[test]
    fn migrates_v4_to_v5_with_backup_and_zero_data_loss() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "pctx_schema_v4_to_v5_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("brain.db");
        create_v4_db(&db_path);

        let bak_path = migrate_v4_to_v5_with_backup(&db_path)
            .unwrap()
            .expect("expected v4 backup path to be returned");
        assert_eq!(bak_path, dir.join("brain.db.v4.bak"));
        assert!(bak_path.exists());

        // Backup preserves original v4 user_version and rows
        let bak_conn = Connection::open(&bak_path).unwrap();
        let bak_ver: i32 = bak_conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(bak_ver, 4);
        assert!(!table_exists(&bak_conn, "browser_recipes"));
        drop(bak_conn);

        // Migrated DB is at v5 with all 3 new tables and all v4 rows intact
        let conn = Connection::open(&db_path).unwrap();
        let ver: i32 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver, SCHEMA_VERSION);
        assert_eq!(SCHEMA_VERSION, 5);

        assert!(table_exists(&conn, "browser_recipes"));
        assert!(table_exists(&conn, "swarm_sessions"));
        assert!(table_exists(&conn, "semantic_embeddings"));

        let mem_title: String = conn
            .query_row(
                "SELECT title FROM memories_meta WHERE session_id = 's1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(mem_title, "Keep v4 data");

        let task_text: String = conn
            .query_row(
                "SELECT text FROM vault_tasks WHERE task_id = 'T-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(task_text, "Migrate schema cleanly");
        drop(conn);

        // Re-running migration on v5 DB is a no-op
        assert!(migrate_v4_to_v5_with_backup(&db_path).unwrap().is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
