use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};
use serde::Serialize;

use crate::brain::tokens::build_fts_query;
use crate::core::ports::{ApproxTokenizer, Tokenizer};
use crate::types::{PctxError, Result};
use crate::vault::sync::sync_vault;

#[derive(Debug, Clone, Serialize)]
pub struct VaultRecallHit {
    pub doc_path: String,
    pub scope: String,
    pub title: String,
    pub summary: String,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillMatchHit {
    pub skill_id: String,
    pub title: String,
    pub summary: String,
    pub triggers: String,
    pub doc_path: String,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BoardTask {
    pub id: i64,
    pub doc_path: String,
    pub line_num: usize,
    pub task_id: Option<String>,
    pub role: String,
    pub status: String,
    pub priority: i64,
    pub text: String,
}

pub fn validate_role(role: &str) -> Result<String> {
    let clean = role.trim().to_ascii_lowercase();
    if clean.is_empty()
        || !clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(PctxError::Config(format!("invalid role name: {role}")));
    }
    Ok(clean)
}

pub fn brief_for_role(conn: &Connection, role: &str, budget_tokens: usize) -> Result<String> {
    let role = validate_role(role)?;
    let role_scope = format!("role:{role}");
    let budget = budget_tokens.max(120);
    let tokenizer = ApproxTokenizer;

    let mut lines = Vec::new();
    lines.push(format!("[pctx brief | role={role} | scope=core,{role_scope}]"));

    // 1. Role identity (brief.md)
    if let Ok(summary) = conn.query_row(
        "SELECT summary FROM vault_docs
         WHERE scope = ?1 AND doc_type = 'brief'
         LIMIT 1",
        params![role_scope],
        |r| r.get::<_, String>(0),
    ) {
        if !summary.trim().is_empty() {
            lines.push(format!("Papel: {}", single_line(&summary, 180)));
        }
    }

    // 2. Latest handoff summary (isolated to role_scope)
    if let Ok((summary, updated)) = conn.query_row(
        "SELECT summary, COALESCE(updated_at, '') FROM vault_docs
         WHERE scope = ?1 AND doc_type = 'handoff'
         LIMIT 1",
        params![role_scope],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    ) {
        if !summary.trim().is_empty() && !summary.contains("Blocos gerados") {
            lines.push(format!(
                "Ultimo handoff ({}): {}",
                updated,
                single_line(&summary, 160)
            ));
        }
    }

    // 3. Open tasks (isolated to role)
    let mut stmt = conn
        .prepare(
            "SELECT COALESCE(task_id, 'L' || line_num), priority, text
             FROM vault_tasks
             WHERE role = ?1 AND status = 'open'
             ORDER BY priority ASC, line_num ASC
             LIMIT 7",
        )
        .map_err(|e| PctxError::Config(format!("prepare brief tasks: {e}")))?;
    let task_rows = stmt
        .query_map(params![role], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| PctxError::Config(format!("query brief tasks: {e}")))?;

    let open_tasks: Vec<String> = task_rows
        .flatten()
        .map(|(tid, prio, txt)| format!("- [ ] {tid} (P{prio}): {}", single_line(&txt, 110)))
        .collect();
    if !open_tasks.is_empty() {
        lines.push("Tarefas abertas:".to_string());
        lines.extend(open_tasks);
    }

    // 4. Core rules / stack digest
    let mut core_stmt = conn
        .prepare(
            "SELECT doc_id, summary FROM vault_docs
             WHERE scope = 'core' AND doc_type = 'core'
             ORDER BY COALESCE(priority, 3) ASC, path ASC
             LIMIT 3",
        )
        .map_err(|e| PctxError::Config(format!("prepare core docs: {e}")))?;
    let core_rows = core_stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| PctxError::Config(format!("query core docs: {e}")))?;
    let core_lines: Vec<String> = core_rows
        .flatten()
        .filter(|(_, s)| !s.trim().is_empty())
        .map(|(id, s)| format!("- [{id}] {}", single_line(&s, 110)))
        .collect();
    if !core_lines.is_empty() {
        lines.push("Core:".to_string());
        lines.extend(core_lines);
    }

    let mut out = String::new();
    for line in lines {
        let cand = if out.is_empty() {
            line.clone()
        } else {
            format!("{out}\n{line}")
        };
        if tokenizer.count_tokens(&cand) <= budget {
            out = cand;
        } else {
            break;
        }
    }
    Ok(out)
}

pub fn recall_vault(
    conn: &Connection,
    query: &str,
    role: Option<&str>,
    limit: usize,
) -> Result<Vec<VaultRecallHit>> {
    let fts_q = build_fts_query(query);
    if fts_q.is_empty() {
        return Ok(Vec::new());
    }
    let lim = limit.clamp(1, 20) as i64;

    let mut hits = Vec::new();
    if let Some(r) = role {
        let clean_role = validate_role(r)?;
        let role_scope = format!("role:{clean_role}");
        let mut stmt = conn
            .prepare(
                "SELECT doc_path, scope, title, summary, bm25(vault_docs_fts) AS rank
                 FROM vault_docs_fts
                 WHERE vault_docs_fts MATCH ?1 AND scope IN ('core', ?2)
                 ORDER BY rank ASC
                 LIMIT ?3",
            )
            .map_err(|e| PctxError::Config(format!("prepare recall_vault scoped: {e}")))?;
        let rows = stmt
            .query_map(params![fts_q, role_scope, lim], |row| {
                Ok(VaultRecallHit {
                    doc_path: row.get(0)?,
                    scope: row.get(1)?,
                    title: row.get(2)?,
                    summary: row.get(3)?,
                    score: -row.get::<_, f64>(4)?,
                })
            })
            .map_err(|e| PctxError::Config(format!("query recall_vault scoped: {e}")))?;
        hits.extend(rows.flatten());
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT doc_path, scope, title, summary, bm25(vault_docs_fts) AS rank
                 FROM vault_docs_fts
                 WHERE vault_docs_fts MATCH ?1
                 ORDER BY rank ASC
                 LIMIT ?2",
            )
            .map_err(|e| PctxError::Config(format!("prepare recall_vault all: {e}")))?;
        let rows = stmt
            .query_map(params![fts_q, lim], |row| {
                Ok(VaultRecallHit {
                    doc_path: row.get(0)?,
                    scope: row.get(1)?,
                    title: row.get(2)?,
                    summary: row.get(3)?,
                    score: -row.get::<_, f64>(4)?,
                })
            })
            .map_err(|e| PctxError::Config(format!("query recall_vault all: {e}")))?;
        hits.extend(rows.flatten());
    }

    Ok(hits)
}

pub fn skill_match(conn: &Connection, prompt: &str, k: usize) -> Result<Vec<SkillMatchHit>> {
    let fts_q = build_fts_query(prompt);
    if fts_q.is_empty() {
        return Ok(Vec::new());
    }
    let lim = k.clamp(1, 10) as i64;
    let mut stmt = conn
        .prepare(
            "SELECT skill_id, title, summary, triggers, doc_path,
                    bm25(skills_fts, 4.0, 6.0, 3.0, 2.0, 1.0) AS rank
             FROM skills_fts
             WHERE skills_fts MATCH ?1
             ORDER BY rank ASC
             LIMIT ?2",
        )
        .map_err(|e| PctxError::Config(format!("prepare skill_match: {e}")))?;
    let rows = stmt
        .query_map(params![fts_q, lim], |row| {
            Ok(SkillMatchHit {
                skill_id: row.get(0)?,
                title: row.get(1)?,
                summary: row.get(2)?,
                triggers: row.get(3)?,
                doc_path: row.get(4)?,
                score: -row.get::<_, f64>(5)?,
            })
        })
        .map_err(|e| PctxError::Config(format!("query skill_match: {e}")))?;

    Ok(rows.flatten().collect())
}

pub fn board_for_role(
    conn: &Connection,
    role: Option<&str>,
    include_done: bool,
) -> Result<Vec<BoardTask>> {
    let status_filter = if include_done {
        ""
    } else {
        "AND status = 'open'"
    };
    let mut tasks = Vec::new();
    if let Some(r) = role {
        let clean_role = validate_role(r)?;
        let sql = format!(
            "SELECT id, doc_path, line_num, task_id, role, status, priority, text
             FROM vault_tasks
             WHERE role = ?1 {status_filter}
             ORDER BY priority ASC, line_num ASC
             LIMIT 50"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| PctxError::Config(format!("prepare board scoped: {e}")))?;
        let rows = stmt
            .query_map(params![clean_role], |row| {
                Ok(BoardTask {
                    id: row.get(0)?,
                    doc_path: row.get(1)?,
                    line_num: row.get::<_, i64>(2)? as usize,
                    task_id: row.get(3)?,
                    role: row.get(4)?,
                    status: row.get(5)?,
                    priority: row.get(6)?,
                    text: row.get(7)?,
                })
            })
            .map_err(|e| PctxError::Config(format!("query board scoped: {e}")))?;
        tasks.extend(rows.flatten());
    } else {
        let sql = format!(
            "SELECT id, doc_path, line_num, task_id, role, status, priority, text
             FROM vault_tasks
             WHERE 1=1 {status_filter}
             ORDER BY role ASC, priority ASC, line_num ASC
             LIMIT 100"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| PctxError::Config(format!("prepare board all: {e}")))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(BoardTask {
                    id: row.get(0)?,
                    doc_path: row.get(1)?,
                    line_num: row.get::<_, i64>(2)? as usize,
                    task_id: row.get(3)?,
                    role: row.get(4)?,
                    status: row.get(5)?,
                    priority: row.get(6)?,
                    text: row.get(7)?,
                })
            })
            .map_err(|e| PctxError::Config(format!("query board all: {e}")))?;
        tasks.extend(rows.flatten());
    }
    Ok(tasks)
}

pub fn update_task_atomic(
    conn: &mut Connection,
    vault_dir: &Path,
    role: &str,
    task_id_or_line: &str,
    done: bool,
) -> Result<String> {
    let clean_role = validate_role(role)?;
    let (doc_path, line_num, expected_hash): (String, usize, String) =
        if let Ok(line_n) = task_id_or_line.trim().parse::<i64>() {
            conn.query_row(
                "SELECT doc_path, line_num, line_hash FROM vault_tasks
                 WHERE role = ?1 AND line_num = ?2 LIMIT 1",
                params![clean_role, line_n],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize, r.get(2)?)),
            )
        } else {
            conn.query_row(
                "SELECT doc_path, line_num, line_hash FROM vault_tasks
                 WHERE role = ?1 AND task_id = ?2 LIMIT 1",
                params![clean_role, task_id_or_line.trim()],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize, r.get(2)?)),
            )
        }
        .map_err(|e| {
            PctxError::Config(format!(
                "task '{task_id_or_line}' not found for role '{clean_role}': {e}"
            ))
        })?;

    let abs_path = resolve_role_path(vault_dir, &clean_role, &doc_path)?;
    let raw = fs::read_to_string(&abs_path)?;
    let line_ending = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let had_trailing_nl = raw.ends_with('\n');
    let mut lines: Vec<String> = raw.lines().map(ToString::to_string).collect();

    if line_num == 0 || line_num > lines.len() {
        return Err(PctxError::Config(format!(
            "line_num {line_num} out of bounds in {doc_path}"
        )));
    }

    let target_line = &lines[line_num - 1];
    let current_hash = blake3::hash(target_line.as_bytes()).to_hex().to_string();
    if current_hash != expected_hash {
        return Err(PctxError::Config(format!(
            "conflict: line {line_num} in {doc_path} was modified externally; run pctx sync first"
        )));
    }

    let updated_line = if done {
        target_line
            .replacen("- [ ]", "- [x]", 1)
            .replacen("* [ ]", "* [x]", 1)
    } else {
        target_line
            .replacen("- [x]", "- [ ]", 1)
            .replacen("- [X]", "- [ ]", 1)
            .replacen("* [x]", "* [ ]", 1)
            .replacen("* [X]", "* [ ]", 1)
    };
    lines[line_num - 1] = updated_line.clone();

    let mut new_content = lines.join(line_ending);
    if had_trailing_nl {
        new_content.push_str(line_ending);
    }

    atomic_write(&abs_path, new_content.as_bytes())?;
    let _ = sync_vault(conn, vault_dir)?;
    Ok(updated_line)
}

pub fn append_checkpoint_atomic(
    conn: &mut Connection,
    vault_dir: &Path,
    role: &str,
    summary: &str,
    next_step: Option<&str>,
) -> Result<PathBuf> {
    let clean_role = validate_role(role)?;
    let rel = format!("01_roles/{clean_role}/handoff.md");
    let abs = resolve_role_path(vault_dir, &clean_role, &rel)?;

    let existing = fs::read_to_string(&abs).unwrap_or_else(|_| {
        format!(
            "---\ntype: handoff\nid: role-{clean_role}-handoff\nscope: role:{clean_role}\nrole: {clean_role}\nstatus: active\npriority: 2\n---\n# Handoff — {clean_role}\n"
        )
    });

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut block = format!("\n<!-- pctx:begin {ts} -->\n### Checkpoint ({ts})\n- **Resumo:** {}\n", summary.trim());
    if let Some(ns) = next_step.filter(|s| !s.trim().is_empty()) {
        block.push_str(&format!("- **Próximo passo:** {}\n", ns.trim()));
    }
    block.push_str("<!-- pctx:end -->\n");

    let mut updated = existing;
    if !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(&block);

    atomic_write(&abs, updated.as_bytes())?;
    let _ = sync_vault(conn, vault_dir)?;
    Ok(abs)
}

fn resolve_role_path(vault_dir: &Path, role: &str, rel_doc_path: &str) -> Result<PathBuf> {
    let expected_prefix = format!("01_roles/{role}/");
    let norm = rel_doc_path.replace('\\', "/");
    if !norm.starts_with(&expected_prefix) || norm.contains("..") {
        return Err(PctxError::Config(format!(
            "scope violation: '{rel_doc_path}' is outside '{expected_prefix}'"
        )));
    }
    let role_root = fs::canonicalize(vault_dir.join("01_roles").join(role))
        .map_err(|e| PctxError::Config(format!("role dir missing: {e}")))?;
    let target = vault_dir.join(&norm);
    if target.exists() {
        let canon = fs::canonicalize(&target)?;
        if !canon.starts_with(&role_root) {
            return Err(PctxError::Config(format!(
                "symlink/path escape blocked: {}",
                target.display()
            )));
        }
    }
    Ok(target)
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| PctxError::Config("invalid target path".into()))?;
    fs::create_dir_all(parent)?;
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file.md");
    let tmp = parent.join(format!(".{fname}.pctx.{}.tmp", std::process::id()));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn single_line(s: &str, max_chars: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        flat
    } else {
        let mut out: String = flat.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
