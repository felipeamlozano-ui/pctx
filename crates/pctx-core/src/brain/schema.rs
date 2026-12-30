use rusqlite::Connection;

use crate::types::{PctxError, Result};

pub const SCHEMA_VERSION: i32 = 4;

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
