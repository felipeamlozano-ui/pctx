use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use rusqlite::{params, Connection};
use serde::Serialize;

use crate::types::{PctxError, Result};
use crate::vault::frontmatter::parse_markdown_doc;
use crate::vault::tasks::parse_tasks;

#[derive(Debug, Clone, Default, Serialize)]
pub struct VaultSyncStats {
    pub scanned: usize,
    pub skipped_fast_path: usize,
    pub updated: usize,
    pub removed: usize,
    pub elapsed_ms: f64,
}

struct ExistingDocMeta {
    mtime: i64,
    size: i64,
    blake3: String,
}

pub fn sync_vault(conn: &mut Connection, vault_dir: &Path) -> Result<VaultSyncStats> {
    let t0 = std::time::Instant::now();
    if !vault_dir.exists() {
        return Err(PctxError::Config(format!(
            "vault directory not found: {}",
            vault_dir.display()
        )));
    }

    let existing = load_existing_meta(conn)?;
    let mut files = Vec::new();
    collect_markdown_files(vault_dir, vault_dir, &mut files)?;

    let mut stats = VaultSyncStats {
        scanned: files.len(),
        ..Default::default()
    };
    let mut seen_paths = HashSet::with_capacity(files.len());
    let mut pending_updates = Vec::new();
    let mut mtime_only_updates = Vec::new();

    for (rel_path, abs_path) in files {
        seen_paths.insert(rel_path.clone());
        let Ok(meta) = fs::metadata(&abs_path) else {
            continue;
        };
        let size = meta.len().min(i64::MAX as u64) as i64;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
            .unwrap_or(0);

        if let Some(prev) = existing.get(&rel_path) {
            if prev.mtime == mtime && prev.size == size {
                stats.skipped_fast_path += 1;
                continue;
            }
        }

        let Ok(bytes) = fs::read(&abs_path) else {
            continue;
        };
        let hash = blake3::hash(&bytes).to_hex().to_string();

        if let Some(prev) = existing.get(&rel_path) {
            if prev.blake3 == hash {
                mtime_only_updates.push((rel_path, mtime, size));
                stats.skipped_fast_path += 1;
                continue;
            }
        }

        let raw = String::from_utf8_lossy(&bytes).to_string();
        let fallback_id = abs_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("doc");
        let parsed = parse_markdown_doc(&raw, fallback_id, &rel_path);
        let role = parsed.frontmatter.role.clone().or_else(|| {
            let sc = parsed.frontmatter.scope.as_str();
            if let Some(idx) = sc.find(":role:") {
                Some(sc[idx + 6..].to_string())
            } else {
                sc.strip_prefix("role:").map(ToString::to_string)
            }
        });
        let project = parsed.frontmatter.project.clone().unwrap_or_else(|| {
            let sc = parsed.frontmatter.scope.as_str();
            if let Some(rest) = sc.strip_prefix("project:") {
                rest.split(':').next().unwrap_or("_default").to_string()
            } else {
                "_default".to_string()
            }
        });
        let tasks = parse_tasks(&raw, &parsed.body, parsed.body_start_line);

        pending_updates.push((
            rel_path,
            mtime,
            size,
            hash,
            parsed,
            project,
            role,
            tasks,
        ));
    }

    let to_remove: Vec<String> = existing
        .keys()
        .filter(|p| !seen_paths.contains(*p))
        .cloned()
        .collect();
    stats.removed = to_remove.len();
    stats.updated = pending_updates.len();

    if !to_remove.is_empty() || !pending_updates.is_empty() || !mtime_only_updates.is_empty() {
        let tx = conn
            .transaction()
            .map_err(|e| PctxError::Config(format!("vault sync tx begin: {e}")))?;

        for path in &to_remove {
            tx.execute("DELETE FROM vault_docs WHERE path = ?1", params![path])?;
            tx.execute("DELETE FROM skills_fts WHERE doc_path = ?1", params![path])?;
            tx.execute("DELETE FROM vault_docs_fts WHERE doc_path = ?1", params![path])?;
        }

        for (path, mtime, size) in mtime_only_updates {
            tx.execute(
                "UPDATE vault_docs SET mtime = ?1, size = ?2 WHERE path = ?3",
                params![mtime, size, path],
            )?;
        }

        for (path, mtime, size, hash, parsed, project, role, tasks) in pending_updates {
            let fm = &parsed.frontmatter;
            let doc_id = fm
                .id
                .clone()
                .unwrap_or_else(|| path.replace(['/', '\\'], "-"));

            tx.execute(
                "INSERT INTO vault_docs
                 (path, doc_id, scope, doc_type, role, status, priority, updated_at, mtime, size, blake3, frontmatter_json, summary)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT(path) DO UPDATE SET
                    doc_id = excluded.doc_id,
                    scope = excluded.scope,
                    doc_type = excluded.doc_type,
                    role = excluded.role,
                    status = excluded.status,
                    priority = excluded.priority,
                    updated_at = excluded.updated_at,
                    mtime = excluded.mtime,
                    size = excluded.size,
                    blake3 = excluded.blake3,
                    frontmatter_json = excluded.frontmatter_json,
                    summary = excluded.summary",
                params![
                    path,
                    doc_id,
                    fm.scope,
                    fm.doc_type,
                    role,
                    fm.status,
                    fm.priority,
                    fm.updated_at,
                    mtime,
                    size,
                    hash,
                    parsed.frontmatter_json,
                    parsed.summary,
                ],
            )?;

            tx.execute("DELETE FROM vault_tasks WHERE doc_path = ?1", params![path])?;
            let task_role = role.clone().unwrap_or_else(|| "core".to_string());
            for t in tasks {
                tx.execute(
                    "INSERT INTO vault_tasks
                     (doc_path, line_num, task_id, project, role, status, priority, text, line_hash)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        path,
                        t.line_num as i64,
                        t.task_id,
                        project,
                        task_role,
                        t.status,
                        t.priority,
                        t.text,
                        t.line_hash,
                    ],
                )?;
            }

            tx.execute("DELETE FROM vault_docs_fts WHERE doc_path = ?1", params![path])?;
            tx.execute(
                "INSERT INTO vault_docs_fts (doc_path, scope, title, summary, body)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![path, fm.scope, parsed.title, parsed.summary, parsed.body],
            )?;

            tx.execute("DELETE FROM skills_fts WHERE doc_path = ?1", params![path])?;
            if fm.doc_type == "skill" || fm.scope == "skill" {
                let triggers_joined = fm.triggers.join(" ");
                let tags_joined = fm.tags.join(" ");
                tx.execute(
                    "INSERT INTO skills_fts (skill_id, triggers, tags, title, summary, doc_path)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        doc_id,
                        triggers_joined,
                        tags_joined,
                        parsed.title,
                        parsed.summary,
                        path,
                    ],
                )?;
            }
        }

        tx.commit()
            .map_err(|e| PctxError::Config(format!("vault sync tx commit: {e}")))?;
    }

    stats.elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(stats)
}

fn load_existing_meta(conn: &Connection) -> Result<HashMap<String, ExistingDocMeta>> {
    let mut stmt = conn
        .prepare("SELECT path, mtime, size, blake3 FROM vault_docs")
        .map_err(|e| PctxError::Config(format!("prepare vault_docs meta: {e}")))?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                ExistingDocMeta {
                    mtime: r.get(1)?,
                    size: r.get(2)?,
                    blake3: r.get(3)?,
                },
            ))
        })
        .map_err(|e| PctxError::Config(format!("query vault_docs meta: {e}")))?;

    let mut map = HashMap::new();
    for (p, m) in rows.flatten() {
        map.insert(p, m);
    }
    Ok(map)
}

fn collect_markdown_files(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<()> {
    let entries = fs::read_dir(dir)?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') || name_str == "_assets" {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            collect_markdown_files(root, &path, out)?;
        } else if ft.is_file() && name_str.ends_with(".md") {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, path));
        }
    }
    Ok(())
}
