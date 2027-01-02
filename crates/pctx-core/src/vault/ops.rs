use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};
use serde::Serialize;

use crate::brain::tokens::build_fts_query;
use crate::core::ports::{ApproxTokenizer, Tokenizer};
use crate::types::{PctxError, Result};
use crate::vault::frontmatter::parse_markdown_doc;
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assets_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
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

pub fn validate_project(project: &str) -> Result<String> {
    let clean = project.trim().to_ascii_lowercase();
    if clean.is_empty()
        || !clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(PctxError::Config(format!(
            "invalid project name: {project}"
        )));
    }
    Ok(clean)
}

pub fn brief_for_role(
    conn: &Connection,
    project: &str,
    role: &str,
    budget_tokens: usize,
) -> Result<String> {
    brief_for_role_with_graphify(conn, project, role, budget_tokens, None)
}

pub fn brief_for_role_with_graphify(
    conn: &Connection,
    project: &str,
    role: &str,
    budget_tokens: usize,
    graphify: Option<&crate::vault::GraphifyProjectBinding>,
) -> Result<String> {
    let project = validate_project(project)?;
    let role = validate_role(role)?;
    let proj_scope = format!("project:{project}");
    let role_scope = format!("project:{project}:role:{role}");
    let budget = budget_tokens.max(120);
    let tokenizer = ApproxTokenizer;

    let mut lines = Vec::new();
    lines.push(format!(
        "[pctx brief | project={project} | role={role} | scope=global,{proj_scope},{role_scope}]"
    ));

    if let Some(g) = graphify {
        let name = g.full_name.as_deref().unwrap_or(&project);
        lines.push(format!(
            "Graphify: repo={} ({name}) | grafo/callers/impact -> Graphify; local/edicao -> agy-fast",
            g.repository_id
        ));
    }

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

    // 2. Latest handoff summary (isolated to project + role)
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

    // 3. Open tasks (isolated to project + role)
    let mut stmt = conn
        .prepare(
            "SELECT COALESCE(task_id, 'L' || line_num), priority, text
             FROM vault_tasks
             WHERE project = ?1 AND role = ?2 AND status = 'open'
             ORDER BY priority ASC, line_num ASC
             LIMIT 7",
        )
        .map_err(|e| PctxError::Config(format!("prepare brief tasks: {e}")))?;
    let task_rows = stmt
        .query_map(params![project, role], |r| {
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

    // 4. Project stack/decisions + Global rules digest
    let mut core_stmt = conn
        .prepare(
            "SELECT doc_id, summary FROM vault_docs
             WHERE scope IN ('global', ?1)
               AND doc_type IN ('global', 'project', 'core')
               AND COALESCE(status, 'active') = 'active'
               AND COALESCE(doc_id, '') != 'core-rules'
             ORDER BY CASE WHEN scope = ?1 THEN 0 ELSE 1 END, COALESCE(priority, 3) ASC, path ASC
             LIMIT 4",
        )
        .map_err(|e| PctxError::Config(format!("prepare core/project docs: {e}")))?;
    let core_rows = core_stmt
        .query_map(params![proj_scope], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| PctxError::Config(format!("query core/project docs: {e}")))?;
    let core_lines: Vec<String> = core_rows
        .flatten()
        .filter(|(_, s)| !s.trim().is_empty())
        .map(|(id, s)| format!("- [{id}] {}", single_line(&s, 110)))
        .collect();
    if !core_lines.is_empty() {
        lines.push("Contexto:".to_string());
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
    project: &str,
    role: Option<&str>,
    limit: usize,
) -> Result<Vec<VaultRecallHit>> {
    let fts_q = build_fts_query(query);
    if fts_q.is_empty() {
        return Ok(Vec::new());
    }
    let clean_proj = validate_project(project)?;
    let proj_scope = format!("project:{clean_proj}");
    let lim = limit.clamp(1, 20) as i64;

    let mut hits = Vec::new();
    if let Some(r) = role {
        let clean_role = validate_role(r)?;
        let role_scope = format!("project:{clean_proj}:role:{clean_role}");
        let mut stmt = conn
            .prepare(
                "SELECT doc_path, scope, title, summary, bm25(vault_docs_fts) AS rank
                 FROM vault_docs_fts
                 WHERE vault_docs_fts MATCH ?1 AND scope IN ('global', ?2, ?3)
                 ORDER BY rank ASC
                 LIMIT ?4",
            )
            .map_err(|e| PctxError::Config(format!("prepare recall_vault scoped: {e}")))?;
        let rows = stmt
            .query_map(params![fts_q, proj_scope, role_scope, lim], |row| {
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
                 WHERE vault_docs_fts MATCH ?1 AND scope IN ('global', ?2)
                 ORDER BY rank ASC
                 LIMIT ?3",
            )
            .map_err(|e| PctxError::Config(format!("prepare recall_vault project: {e}")))?;
        let rows = stmt
            .query_map(params![fts_q, proj_scope, lim], |row| {
                Ok(VaultRecallHit {
                    doc_path: row.get(0)?,
                    scope: row.get(1)?,
                    title: row.get(2)?,
                    summary: row.get(3)?,
                    score: -row.get::<_, f64>(4)?,
                })
            })
            .map_err(|e| PctxError::Config(format!("query recall_vault project: {e}")))?;
        hits.extend(rows.flatten());
    }

    Ok(hits)
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillListItem {
    pub id: String,
    pub description: String,
    pub triggers: String,
    pub doc_path: String,
    pub source: &'static str,
}

/// List skills indexed in the Obsidian Vault (`skills_fts`), sorted by `skill_id`.
pub fn skill_list(conn: &Connection) -> Result<Vec<SkillListItem>> {
    let mut stmt = conn
        .prepare(
            "SELECT skill_id, title, summary, triggers, doc_path
             FROM skills_fts
             ORDER BY LOWER(skill_id) ASC",
        )
        .map_err(|e| PctxError::Config(format!("prepare skill_list: {e}")))?;
    let rows = stmt
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let title: String = row.get(1)?;
            let summary: String = row.get(2)?;
            let triggers: String = row.get(3)?;
            let doc_path: String = row.get(4)?;
            let description = if summary.trim().is_empty() {
                title
            } else {
                summary
            };
            Ok(SkillListItem {
                id,
                description,
                triggers,
                doc_path,
                source: "vault",
            })
        })
        .map_err(|e| PctxError::Config(format!("query skill_list: {e}")))?;
    Ok(rows.flatten().collect())
}

pub fn skill_match(
    conn: &Connection,
    vault_dir: &Path,
    prompt: &str,
    k: usize,
    full: bool,
) -> Result<Vec<SkillMatchHit>> {
    skill_match_for_project(conn, vault_dir, prompt, None, k, full)
}

pub fn skill_match_for_project(
    conn: &Connection,
    vault_dir: &Path,
    prompt: &str,
    project: Option<&str>,
    k: usize,
    full: bool,
) -> Result<Vec<SkillMatchHit>> {
    let lim = k.clamp(1, 10);
    let mut hits: Vec<SkillMatchHit> = Vec::new();
    let mut seen_paths = std::collections::HashSet::new();

    // 1. Exact skill name/id resolution (guarantees Top-1 for explicit skill names)
    let raw_norm = prompt.trim().to_ascii_lowercase();
    let slug: String = raw_norm
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_string();
    let slug_prefixed = format!("skill-{slug}");

    if !slug.is_empty() {
        let mut exact_stmt = conn
            .prepare(
                "SELECT d.doc_id, d.summary, d.path, d.frontmatter_json
                 FROM vault_docs d
                 WHERE d.doc_type = 'skill'
                   AND (d.doc_id = ?1 OR d.doc_id = ?2
                        OR lower(COALESCE(json_extract(d.frontmatter_json, '$.name'), '')) = ?3)
                 LIMIT 10",
            )
            .map_err(|e| PctxError::Config(format!("prepare exact skill_match: {e}")))?;
        let exact_rows = exact_stmt
            .query_map(params![slug, slug_prefixed, raw_norm], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| PctxError::Config(format!("query exact skill_match: {e}")))?;
        for (doc_id, summary, doc_path, fm_json) in exact_rows.flatten() {
            if !skill_allowed_for_project(&fm_json, project) {
                continue;
            }
            if seen_paths.insert(doc_path.clone()) {
                let (title, triggers, assets_dir) = extract_skill_meta(&fm_json, &doc_id);
                let body = if full {
                    read_skill_body(vault_dir, &doc_path)
                } else {
                    None
                };
                hits.push(SkillMatchHit {
                    skill_id: doc_id,
                    title,
                    summary,
                    triggers,
                    doc_path,
                    assets_dir,
                    body,
                    score: 100.0,
                });
            }
        }
    }

    if hits.len() >= lim {
        hits.truncate(lim);
        return Ok(hits);
    }

    // 2. FTS5 match on triggers/tags/title/summary
    let fts_q = build_fts_query(prompt);
    if !fts_q.is_empty() {
        let mut stmt = conn
            .prepare(
                "SELECT s.skill_id, s.title, s.summary, s.triggers, s.doc_path,
                        bm25(skills_fts, 4.0, 6.0, 3.0, 2.0, 1.0) AS rank,
                        COALESCE(d.frontmatter_json, '{}')
                 FROM skills_fts s
                 LEFT JOIN vault_docs d ON d.path = s.doc_path
                 WHERE skills_fts MATCH ?1
                 ORDER BY rank ASC
                 LIMIT ?2",
            )
            .map_err(|e| PctxError::Config(format!("prepare skill_match: {e}")))?;
        let sql_lim = ((lim * 8).max(24)) as i64;
        let rows = stmt
            .query_map(params![fts_q, sql_lim], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    -row.get::<_, f64>(5)?,
                    row.get::<_, String>(6)?,
                ))
            })
            .map_err(|e| PctxError::Config(format!("query skill_match: {e}")))?;

        for (skill_id, title, summary, triggers, doc_path, score, fm_json) in rows.flatten() {
            if hits.len() >= lim {
                break;
            }
            if !skill_allowed_for_project(&fm_json, project) {
                continue;
            }
            if seen_paths.insert(doc_path.clone()) {
                let (_, _, assets_dir) = extract_skill_meta(&fm_json, &skill_id);
                let body = if full {
                    read_skill_body(vault_dir, &doc_path)
                } else {
                    None
                };
                hits.push(SkillMatchHit {
                    skill_id,
                    title,
                    summary,
                    triggers,
                    doc_path,
                    assets_dir,
                    body,
                    score,
                });
            }
        }
    }

    Ok(hits)
}

pub fn skill_get(conn: &Connection, vault_dir: &Path, id_or_name: &str) -> Result<SkillMatchHit> {
    let hits = skill_match_for_project(conn, vault_dir, id_or_name, None, 1, true)?;
    hits.into_iter()
        .next()
        .ok_or_else(|| PctxError::Config(format!("skill '{id_or_name}' not found in PctxVault")))
}

fn skill_allowed_for_project(fm_json: &str, project: Option<&str>) -> bool {
    let Some(proj) = project
        .map(|p| p.trim().to_ascii_lowercase())
        .filter(|p| !p.is_empty())
    else {
        return true;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(fm_json) else {
        return true;
    };
    let Some(arr) = v.get("projects").and_then(|x| x.as_array()) else {
        return true;
    };
    if arr.is_empty() {
        return true;
    }
    arr.iter().filter_map(|t| t.as_str()).any(|p| {
        let low = p.trim().to_ascii_lowercase();
        low == "global" || low == "*" || low == proj
    })
}

fn extract_skill_meta(fm_json: &str, fallback_id: &str) -> (String, String, Option<String>) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(fm_json) else {
        return (fallback_id.to_string(), String::new(), None);
    };
    let title = v
        .get("name")
        .and_then(|x| x.as_str())
        .unwrap_or(fallback_id)
        .to_string();
    let triggers = v
        .get("triggers")
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    let assets_dir = v
        .get("assets_dir")
        .and_then(|x| x.as_str())
        .map(ToString::to_string);
    (title, triggers, assets_dir)
}

fn read_skill_body(vault_dir: &Path, doc_path: &str) -> Option<String> {
    let raw = fs::read_to_string(vault_dir.join(doc_path)).ok()?;
    let parsed = parse_markdown_doc(&raw, doc_path, doc_path);
    Some(parsed.body)
}

pub fn board_for_role(
    conn: &Connection,
    project: &str,
    role: Option<&str>,
    include_done: bool,
) -> Result<Vec<BoardTask>> {
    let clean_proj = validate_project(project)?;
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
             WHERE project = ?1 AND role = ?2 {status_filter}
             ORDER BY priority ASC, line_num ASC
             LIMIT 50"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| PctxError::Config(format!("prepare board scoped: {e}")))?;
        let rows = stmt
            .query_map(params![clean_proj, clean_role], |row| {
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
             WHERE project = ?1 {status_filter}
             ORDER BY role ASC, priority ASC, line_num ASC
             LIMIT 100"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| PctxError::Config(format!("prepare board project: {e}")))?;
        let rows = stmt
            .query_map(params![clean_proj], |row| {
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
            .map_err(|e| PctxError::Config(format!("query board project: {e}")))?;
        tasks.extend(rows.flatten());
    }
    Ok(tasks)
}

pub fn update_task_atomic(
    conn: &mut Connection,
    vault_dir: &Path,
    project: &str,
    role: &str,
    task_id_or_line: &str,
    done: bool,
) -> Result<String> {
    let clean_proj = validate_project(project)?;
    let clean_role = validate_role(role)?;
    let (doc_path, line_num, expected_hash): (String, usize, String) =
        if let Ok(line_n) = task_id_or_line.trim().parse::<i64>() {
            conn.query_row(
                "SELECT doc_path, line_num, line_hash FROM vault_tasks
                 WHERE project = ?1 AND role = ?2 AND line_num = ?3 LIMIT 1",
                params![clean_proj, clean_role, line_n],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize, r.get(2)?)),
            )
        } else {
            conn.query_row(
                "SELECT doc_path, line_num, line_hash FROM vault_tasks
                 WHERE project = ?1 AND role = ?2 AND task_id = ?3 LIMIT 1",
                params![clean_proj, clean_role, task_id_or_line.trim()],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize, r.get(2)?)),
            )
        }
        .map_err(|e| {
            PctxError::Config(format!(
                "task '{task_id_or_line}' not found for project '{clean_proj}' role '{clean_role}': {e}"
            ))
        })?;

    let abs_path = resolve_role_path(vault_dir, &clean_proj, &clean_role, &doc_path)?;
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
    project: &str,
    role: &str,
    summary: &str,
    next_step: Option<&str>,
) -> Result<PathBuf> {
    let clean_proj = validate_project(project)?;
    let clean_role = validate_role(role)?;
    let rel = format!("01_projects/{clean_proj}/roles/{clean_role}/handoff.md");
    let abs = resolve_role_path(vault_dir, &clean_proj, &clean_role, &rel)?;

    let existing = fs::read_to_string(&abs).unwrap_or_else(|_| {
        format!(
            "---\ntype: handoff\nid: {clean_proj}-role-{clean_role}-handoff\nscope: project:{clean_proj}:role:{clean_role}\nproject: {clean_proj}\nrole: {clean_role}\nstatus: active\npriority: 2\n---\n# Handoff — {clean_role} ({clean_proj})\n"
        )
    });

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut block = format!(
        "\n<!-- pctx:begin {ts} -->\n### Checkpoint ({ts})\n- **Resumo:** {}\n",
        summary.trim()
    );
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

fn resolve_role_path(
    vault_dir: &Path,
    project: &str,
    role: &str,
    rel_doc_path: &str,
) -> Result<PathBuf> {
    let expected_prefix = format!("01_projects/{project}/roles/{role}/");
    let norm = rel_doc_path.replace('\\', "/");
    if Path::new(&norm)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(PctxError::PathEscape(rel_doc_path.to_string()));
    }
    if !norm.starts_with(&expected_prefix) {
        return Err(PctxError::Config(format!(
            "scope violation: '{rel_doc_path}' is outside '{expected_prefix}'"
        )));
    }
    let role_root = fs::canonicalize(
        vault_dir
            .join("01_projects")
            .join(project)
            .join("roles")
            .join(role),
    )
    .map_err(|e| PctxError::Config(format!("role dir missing: {e}")))?;
    let target = vault_dir.join(&norm);
    crate::types::ensure_contained(&role_root, &target)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::schema::init_schema;
    use rusqlite::Connection;

    #[test]
    fn brief_excludes_core_rules_archived_and_reference_docs() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        let insert = |path: &str,
                      doc_id: &str,
                      scope: &str,
                      doc_type: &str,
                      status: &str,
                      prio: i64,
                      summary: &str| {
            conn.execute(
                "INSERT INTO vault_docs (path, doc_id, scope, doc_type, role, status, priority, updated_at, mtime, size, blake3, frontmatter_json, summary)
                 VALUES (?1, ?2, ?3, ?4, 'orchestrator', ?5, ?6, '2026-12-27', 0, 10, 'h', '{}', ?7)",
                params![path, doc_id, scope, doc_type, status, prio, summary],
            )
            .unwrap();
        };
        insert(
            "00_global/rules.md",
            "core-rules",
            "global",
            "global",
            "active",
            1,
            "dup global rules",
        );
        insert(
            "01_projects/demo/old.md",
            "demo-old",
            "project:demo",
            "project",
            "archived",
            1,
            "archived note",
        );
        insert(
            "01_projects/demo/ref.md",
            "demo-ref",
            "project:demo",
            "reference",
            "active",
            1,
            "reference note",
        );
        insert(
            "01_projects/demo/stack.md",
            "demo-stack",
            "project:demo",
            "project",
            "active",
            2,
            "active stack note",
        );

        let out = brief_for_role_with_graphify(&conn, "demo", "orchestrator", 400, None).unwrap();
        assert!(
            out.contains("demo-stack"),
            "expected active project doc in brief: {out}"
        );
        assert!(
            !out.contains("core-rules"),
            "core-rules must be excluded from boot brief: {out}"
        );
        assert!(
            !out.contains("demo-old"),
            "archived doc must be excluded: {out}"
        );
        assert!(
            !out.contains("demo-ref"),
            "reference doc must be excluded: {out}"
        );
    }

    #[test]
    fn resolve_role_path_rejects_parent_dir_escape() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let vault = std::env::temp_dir().join(format!("pctx_role_dotdot_{nanos}"));
        let role_dir = vault.join("01_projects/demo/roles/dev");
        fs::create_dir_all(&role_dir).unwrap();

        let err = resolve_role_path(
            &vault,
            "demo",
            "dev",
            "01_projects/demo/roles/dev/../../other.md",
        )
        .unwrap_err();
        assert!(
            matches!(err, PctxError::PathEscape(_)),
            "unexpected err: {err}"
        );

        let ok = resolve_role_path(
            &vault,
            "demo",
            "dev",
            "01_projects/demo/roles/dev/handoff.md",
        );
        assert!(ok.is_ok());

        let _ = fs::remove_dir_all(&vault);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_role_path_rejects_symlink_escape() {
        use std::os::unix::fs::symlink;

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let vault = std::env::temp_dir().join(format!("pctx_role_sym_{nanos}"));
        let role_dir = vault.join("01_projects/demo/roles/dev");
        fs::create_dir_all(&role_dir).unwrap();
        let outside = vault.join("01_projects/demo/secret.md");
        fs::write(&outside, "secret").unwrap();
        symlink(&outside, role_dir.join("escape.md")).unwrap();

        let err = resolve_role_path(
            &vault,
            "demo",
            "dev",
            "01_projects/demo/roles/dev/escape.md",
        )
        .unwrap_err();
        assert!(
            matches!(err, PctxError::PathEscape(_)),
            "unexpected err: {err}"
        );

        let _ = fs::remove_dir_all(&vault);
    }
}
