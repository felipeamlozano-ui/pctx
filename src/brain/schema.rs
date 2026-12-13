use rusqlite::Connection;

use crate::types::{PctxError, Result};

pub fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA temp_store = MEMORY;
        PRAGMA foreign_keys = ON;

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
        "#,
    )
    .map_err(|e| PctxError::Config(format!("sqlite schema init failed: {e}")))?;

    Ok(())
}
