use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};

use crate::brain::indexer::{
    index_single_file, index_workspace, normalize_rel_path, now_unix, IndexStats,
};
use crate::brain::schema::{apply_readonly_pragmas, init_schema, SCHEMA_VERSION};
use crate::brain::tokens::{build_fts_query, split_code_identifiers};
use crate::core::ports::{ApproxTokenizer, Tokenizer};
use crate::types::{PctxError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecallKind {
    Memory,
    Symbol,
    Both,
}

impl RecallKind {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "memory" | "memories" => Self::Memory,
            "symbol" | "symbols" => Self::Symbol,
            _ => Self::Both,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileStamp {
    pub mtime_ns: i64,
    pub size: i64,
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RememberInput {
    pub workspace: String,
    pub session_id: String,
    pub category: String,
    pub title: String,
    pub summary: String,
    pub related_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryHit {
    pub id: i64,
    pub category: String,
    pub title: String,
    pub summary: String,
    pub related_files: Vec<String>,
    pub git_head: String,
    pub stale_reasons: Vec<String>,
    pub updated_at: i64,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SymbolHit {
    pub file_path: String,
    pub symbol_name: String,
    pub symbol_kind: String,
    pub signature: String,
    pub start_line: usize,
    pub end_line: usize,
    pub doc_summary: String,
    pub lang: String,
    pub score: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecallResult {
    pub memories: Vec<MemoryHit>,
    pub symbols: Vec<SymbolHit>,
}

pub struct BrainStore {
    workspace: PathBuf,
    conn: Connection,
}

impl BrainStore {
    pub fn open(workspace: &Path) -> Result<Self> {
        let pctx_dir = workspace.join(".pctx");
        fs::create_dir_all(&pctx_dir)?;
        let db_path = pctx_dir.join("brain.db");
        let conn = Connection::open(&db_path)
            .map_err(|e| PctxError::Config(format!("failed to open brain.db: {e}")))?;
        conn.busy_timeout(Duration::from_millis(3000))
            .map_err(|e| PctxError::Config(format!("sqlite busy_timeout: {e}")))?;
        init_schema(&conn)?;
        Ok(Self {
            workspace: workspace.to_path_buf(),
            conn,
        })
    }

    pub fn open_readonly(workspace: &Path) -> Result<Self> {
        let db_path = workspace.join(".pctx").join("brain.db");
        if !db_path.exists() {
            return Self::open(workspace);
        }
        let conn = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| PctxError::Config(format!("failed to open brain.db readonly: {e}")))?;
        apply_readonly_pragmas(&conn)?;
        let ver: i32 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap_or(0);
        if ver < SCHEMA_VERSION {
            drop(conn);
            return Self::open(workspace);
        }
        Ok(Self {
            workspace: workspace.to_path_buf(),
            conn,
        })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    pub fn db_path(&self) -> PathBuf {
        self.workspace.join(".pctx").join("brain.db")
    }

    pub fn is_index_empty(&self) -> bool {
        self.conn
            .query_row("SELECT EXISTS(SELECT 1 FROM indexed_files)", [], |r| {
                r.get::<_, i64>(0)
            })
            .map(|exists| exists == 0)
            .unwrap_or(true)
    }

    pub fn index_workspace(&mut self) -> Result<IndexStats> {
        index_workspace(&mut self.conn, &self.workspace)
    }

    pub fn index_file(&mut self, file: &Path) -> Result<bool> {
        index_single_file(&mut self.conn, &self.workspace, file)
    }

    pub fn remember(&mut self, input: RememberInput) -> Result<i64> {
        let now = now_unix();
        let category = normalize_category(&input.category);
        let git_head = read_git_head(&self.workspace);
        let rel_files: Vec<String> = input
            .related_files
            .iter()
            .map(|f| normalize_rel_path(&self.workspace, Path::new(f)))
            .filter(|f| !f.is_empty())
            .collect();

        let stamps = compute_file_stamps(&self.workspace, &rel_files);
        let file_hashes_json = serde_json::to_string(&stamps).unwrap_or_else(|_| "{}".to_string());
        let related_files_joined = rel_files.join(",");
        let search_tokens = split_code_identifiers(&format!(
            "{} {} {} {}",
            category, input.title, input.summary, related_files_joined
        ));

        self.conn
            .execute(
                "INSERT INTO memories_meta
                 (workspace, session_id, category, title, summary, related_files, git_head, file_hashes, created_at, updated_at, search_tokens)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    input.workspace,
                    input.session_id,
                    category,
                    input.title.trim(),
                    input.summary.trim(),
                    related_files_joined,
                    git_head,
                    file_hashes_json,
                    now,
                    now,
                    search_tokens,
                ],
            )
            .map_err(|e| PctxError::Config(format!("insert memory: {e}")))?;

        let id = self.conn.last_insert_rowid();

        for rel in &rel_files {
            let _ = self.conn.execute(
                "INSERT INTO file_activity (path, touch_count, last_touched)
                 VALUES (?1, 1, ?2)
                 ON CONFLICT(path) DO UPDATE SET
                   touch_count = touch_count + 1,
                   last_touched = excluded.last_touched",
                params![rel, now],
            );
        }

        Ok(id)
    }

    pub fn save_handoff_checkpoint(
        &mut self,
        session_id: &str,
        title: &str,
        summary: &str,
        related_files: &[String],
        keep_last_n: usize,
    ) -> Result<i64> {
        let now = now_unix();
        let rel_files: Vec<String> = related_files
            .iter()
            .map(|f| normalize_rel_path(&self.workspace, Path::new(f)))
            .filter(|f| !f.is_empty())
            .collect();
        let related_joined = rel_files.join(",");

        // Deduplicate if latest handoff has identical title + summary + related_files.
        let latest: Option<(i64, String, String, String)> = self
            .conn
            .query_row(
                "SELECT id, title, summary, related_files FROM memories_meta
                 WHERE category = 'handoff'
                 ORDER BY updated_at DESC, id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok();

        let id = if let Some((existing_id, old_title, old_summary, old_files)) = latest {
            if old_title == title.trim()
                && old_summary == summary.trim()
                && old_files == related_joined
            {
                let stamps = compute_file_stamps(&self.workspace, &rel_files);
                let file_hashes_json =
                    serde_json::to_string(&stamps).unwrap_or_else(|_| "{}".to_string());
                let git_head = read_git_head(&self.workspace);
                self.conn
                    .execute(
                        "UPDATE memories_meta SET updated_at = ?1, git_head = ?2, file_hashes = ?3 WHERE id = ?4",
                        params![now, git_head, file_hashes_json, existing_id],
                    )
                    .map_err(|e| PctxError::Config(format!("update handoff: {e}")))?;
                existing_id
            } else {
                self.remember(RememberInput {
                    workspace: self.workspace.to_string_lossy().to_string(),
                    session_id: session_id.to_string(),
                    category: "handoff".to_string(),
                    title: title.to_string(),
                    summary: summary.to_string(),
                    related_files: rel_files,
                })?
            }
        } else {
            self.remember(RememberInput {
                workspace: self.workspace.to_string_lossy().to_string(),
                session_id: session_id.to_string(),
                category: "handoff".to_string(),
                title: title.to_string(),
                summary: summary.to_string(),
                related_files: rel_files,
            })?
        };

        // Prune older handoffs beyond keep_last_n, preserving explicit memories.
        let keep = keep_last_n.max(1) as i64;
        self.conn
            .execute(
                "DELETE FROM memories_meta
                 WHERE category = 'handoff'
                   AND id NOT IN (
                     SELECT id FROM memories_meta
                     WHERE category = 'handoff'
                     ORDER BY updated_at DESC, id DESC
                     LIMIT ?1
                   )",
                params![keep],
            )
            .map_err(|e| PctxError::Config(format!("prune handoffs: {e}")))?;

        Ok(id)
    }

    pub fn recall(
        &self,
        query: &str,
        kind: RecallKind,
        limit: usize,
        include_stale: bool,
    ) -> Result<RecallResult> {
        let mut res = RecallResult::default();
        let fts_q = build_fts_query(query);
        if fts_q.is_empty() {
            return Ok(res);
        }

        let (mem_limit, sym_limit) = match kind {
            RecallKind::Memory => (limit, 0),
            RecallKind::Symbol => (0, limit),
            RecallKind::Both => (limit.min(3), limit.max(1)),
        };

        if mem_limit > 0 {
            res.memories = self.query_memories_fts(&fts_q, mem_limit, include_stale)?;
            if !res.memories.is_empty() {
                self.rerank_memories_hybrid(query, &mut res.memories);
            }
        }
        if sym_limit > 0 {
            res.symbols = self.query_symbols_fts(&fts_q, sym_limit)?;
            if !res.symbols.is_empty() {
                self.rerank_symbols_hybrid(query, &mut res.symbols);
            }
        }

        Ok(res)
    }

    /// Compute and cache an `i8`-quantized embedding in `semantic_embeddings` (schema v5).
    fn get_or_cache_embedding(
        &self,
        entity_type: &str,
        entity_id: &str,
        text: &str,
    ) -> Option<Vec<f32>> {
        let rt = pctx_sidecar::global_runtime();
        let model_id = if rt.status().model2vec_installed {
            "model2vec"
        } else {
            "rust-hash-baseline"
        };
        let content_hash = blake3::hash(text.as_bytes()).to_hex().to_string();

        let cached: Option<(Vec<u8>, String)> = self
            .conn
            .query_row(
                "SELECT vector_blob, content_hash FROM semantic_embeddings
                 WHERE entity_type = ?1 AND entity_id = ?2 AND model_id = ?3",
                params![entity_type, entity_id, model_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();

        if let Some((blob, hash)) = cached {
            if hash == content_hash {
                let decoded = pctx_sidecar::hybrid::decode_i8(&blob);
                if !decoded.is_empty() {
                    return Some(decoded);
                }
            }
        }

        let (vec, _backend) = rt.embed(text).ok()?;
        let blob = pctx_sidecar::hybrid::encode_i8(&vec);
        let _ = self.conn.execute(
            "INSERT INTO semantic_embeddings (entity_type, entity_id, model_id, vector_blob, content_hash)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(entity_type, entity_id, model_id)
             DO UPDATE SET vector_blob = excluded.vector_blob, content_hash = excluded.content_hash",
            params![entity_type, entity_id, model_id, blob, content_hash],
        );
        Some(vec)
    }

    fn rerank_memories_hybrid(&self, query: &str, hits: &mut [MemoryHit]) {
        use pctx_sidecar::hybrid::{
            cosine_similarity, reciprocal_rank_fusion, RankedHit, DEFAULT_RRF_K,
        };
        let Ok((q_vec, _)) = pctx_sidecar::global_runtime().embed(query) else {
            return;
        };

        let bm25_hits: Vec<RankedHit> = hits
            .iter()
            .enumerate()
            .map(|(i, h)| RankedHit::new(h.id.to_string(), i + 1, h.score))
            .collect();

        let mut vec_scored: Vec<(usize, String, f64)> = hits
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let doc_text = format!("{} {}", h.title, h.summary);
                let d_vec = self.get_or_cache_embedding("memory", &h.id.to_string(), &doc_text)?;
                let sim = cosine_similarity(&q_vec, &d_vec) as f64;
                Some((i, h.id.to_string(), sim))
            })
            .collect();
        vec_scored.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
        let vec_hits: Vec<RankedHit> = vec_scored
            .iter()
            .enumerate()
            .map(|(r, (_, id, sim))| RankedHit::new(id.clone(), r + 1, *sim))
            .collect();

        let fused = reciprocal_rank_fusion(&bm25_hits, &vec_hits, DEFAULT_RRF_K);
        let score_map: std::collections::HashMap<String, f64> =
            fused.into_iter().map(|f| (f.id, f.rrf_score)).collect();
        for h in hits.iter_mut() {
            if let Some(&s) = score_map.get(&h.id.to_string()) {
                h.score = s;
            }
        }
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }

    fn rerank_symbols_hybrid(&self, query: &str, hits: &mut [SymbolHit]) {
        use pctx_sidecar::hybrid::{
            cosine_similarity, reciprocal_rank_fusion, RankedHit, DEFAULT_RRF_K,
        };
        let Ok((q_vec, _)) = pctx_sidecar::global_runtime().embed(query) else {
            return;
        };

        let bm25_hits: Vec<RankedHit> = hits
            .iter()
            .enumerate()
            .map(|(i, h)| {
                RankedHit::new(
                    format!("{}:{}:{}", h.file_path, h.start_line, h.symbol_name),
                    i + 1,
                    h.score,
                )
            })
            .collect();

        let mut vec_scored: Vec<(String, f64)> = hits
            .iter()
            .filter_map(|h| {
                let entity_id = format!("{}:{}:{}", h.file_path, h.start_line, h.symbol_name);
                let doc_text = format!("{} {} {}", h.symbol_name, h.signature, h.file_path);
                let d_vec = self.get_or_cache_embedding("symbol", &entity_id, &doc_text)?;
                let sim = cosine_similarity(&q_vec, &d_vec) as f64;
                Some((entity_id, sim))
            })
            .collect();
        vec_scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let vec_hits: Vec<RankedHit> = vec_scored
            .iter()
            .enumerate()
            .map(|(r, (id, sim))| RankedHit::new(id.clone(), r + 1, *sim))
            .collect();

        let fused = reciprocal_rank_fusion(&bm25_hits, &vec_hits, DEFAULT_RRF_K);
        let score_map: std::collections::HashMap<String, f64> =
            fused.into_iter().map(|f| (f.id, f.rrf_score)).collect();
        for h in hits.iter_mut() {
            let entity_id = format!("{}:{}:{}", h.file_path, h.start_line, h.symbol_name);
            if let Some(&s) = score_map.get(&entity_id) {
                h.score = s;
            }
        }
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }

    fn query_memories_fts(
        &self,
        fts_q: &str,
        limit: usize,
        include_stale: bool,
    ) -> Result<Vec<MemoryHit>> {
        let fetch_limit = if include_stale { limit } else { limit * 3 };
        let mut stmt = self
            .conn
            .prepare(
                "SELECT m.id, m.category, m.title, m.summary, m.related_files, m.git_head,
                        m.file_hashes, m.updated_at, bm25(memories_fts) AS rank
                 FROM memories_fts
                 JOIN memories_meta m ON memories_fts.rowid = m.id
                 WHERE memories_fts MATCH ?1
                 ORDER BY rank ASC, m.updated_at DESC
                 LIMIT ?2",
            )
            .map_err(|e| PctxError::Config(format!("prepare memories_fts: {e}")))?;

        let rows = stmt
            .query_map(params![fts_q, fetch_limit as i64], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, f64>(8)?,
                ))
            })
            .map_err(|e| PctxError::Config(format!("query memories_fts: {e}")))?;

        let mut hits = Vec::new();
        for row in rows.flatten() {
            let stale_reasons = check_staleness(&self.workspace, &row.6);
            if !include_stale && !stale_reasons.is_empty() {
                continue;
            }
            let related_files: Vec<String> = row
                .4
                .split(',')
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect();
            hits.push(MemoryHit {
                id: row.0,
                category: row.1,
                title: row.2,
                summary: row.3,
                related_files,
                git_head: row.5,
                stale_reasons,
                updated_at: row.7,
                score: -row.8,
            });
            if hits.len() >= limit {
                break;
            }
        }
        Ok(hits)
    }

    fn query_symbols_fts(&self, fts_q: &str, limit: usize) -> Result<Vec<SymbolHit>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT s.file_path, s.symbol_name, s.symbol_kind, s.signature,
                        s.start_line, s.end_line, s.doc_summary, s.lang, bm25(symbols_fts) AS rank
                 FROM symbols_fts
                 JOIN symbols_meta s ON symbols_fts.rowid = s.id
                 WHERE symbols_fts MATCH ?1
                 ORDER BY rank ASC
                 LIMIT ?2",
            )
            .map_err(|e| PctxError::Config(format!("prepare symbols_fts: {e}")))?;

        let rows = stmt
            .query_map(params![fts_q, limit as i64], |r| {
                Ok(SymbolHit {
                    file_path: r.get(0)?,
                    symbol_name: r.get(1)?,
                    symbol_kind: r.get(2)?,
                    signature: r.get(3)?,
                    start_line: r.get::<_, i64>(4)? as usize,
                    end_line: r.get::<_, i64>(5)? as usize,
                    doc_summary: r.get(6)?,
                    lang: r.get(7)?,
                    score: -r.get::<_, f64>(8)?,
                })
            })
            .map_err(|e| PctxError::Config(format!("query symbols_fts: {e}")))?;

        Ok(rows.flatten().collect())
    }

    pub fn session_briefing(&mut self, budget_tokens: usize) -> Result<String> {
        let _ = self.index_workspace()?;
        self.session_briefing_readonly(budget_tokens)
    }

    pub fn session_briefing_readonly(&self, budget_tokens: usize) -> Result<String> {
        let tokenizer = ApproxTokenizer;
        let budget = budget_tokens.max(120);

        let mut lines: Vec<String> = Vec::new();
        lines.push(format!(
            "[pctx brain | workspace={}]",
            self.workspace.display()
        ));

        // 1. Latest handoff
        if let Ok((title, summary, files, hashes_json)) = self.conn.query_row(
            "SELECT title, summary, related_files, file_hashes
             FROM memories_meta
             WHERE category = 'handoff'
             ORDER BY updated_at DESC, id DESC LIMIT 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        ) {
            let stale = check_staleness(&self.workspace, &hashes_json);
            let stale_tag = if stale.is_empty() {
                String::new()
            } else {
                format!(" [stale: {}]", stale.join(", "))
            };
            let files_part = if files.is_empty() {
                String::new()
            } else {
                format!(" ({})", files)
            };
            lines.push(format!(
                "Handoff: {} — {}{}{}",
                title,
                single_line(&summary, 140),
                files_part,
                stale_tag
            ));
        }

        // 2. Top 5 recent decisions/bugfixes/architecture/conventions
        let mut mem_stmt = self
            .conn
            .prepare(
                "SELECT category, title, summary, file_hashes
                 FROM memories_meta
                 WHERE category != 'handoff'
                 ORDER BY updated_at DESC, id DESC
                 LIMIT 5",
            )
            .map_err(|e| PctxError::Config(format!("prepare recent memories: {e}")))?;

        let mem_rows = mem_stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| PctxError::Config(format!("query recent memories: {e}")))?;

        let mut mem_lines = Vec::new();
        for (cat, title, summary, hashes_json) in mem_rows.flatten() {
            let stale = check_staleness(&self.workspace, &hashes_json);
            let stale_tag = if stale.is_empty() {
                String::new()
            } else {
                format!(" [stale: {}]", stale.join(", "))
            };
            mem_lines.push(format!(
                "- [{}] {}: {}{}",
                cat,
                title,
                single_line(&summary, 100),
                stale_tag
            ));
        }
        if !mem_lines.is_empty() {
            lines.push("Memories:".to_string());
            lines.extend(mem_lines);
        }

        // 3. Hot files with main symbol ranges
        let hot_files = self.top_hot_files(5)?;
        if !hot_files.is_empty() {
            lines.push("Hot files:".to_string());
            for path in hot_files {
                let syms = self.top_symbols_for_file(&path, 3)?;
                if syms.is_empty() {
                    lines.push(format!("- {path}"));
                } else {
                    lines.push(format!("- {path} ({})", syms.join(", ")));
                }
            }
        }

        // Enforce token budget strictly
        let mut out = String::new();
        for line in lines {
            let candidate = if out.is_empty() {
                line.clone()
            } else {
                format!("{out}\n{line}")
            };
            if tokenizer.count_tokens(&candidate) <= budget {
                out = candidate;
            } else {
                break;
            }
        }

        Ok(out)
    }

    fn top_hot_files(&self, limit: usize) -> Result<Vec<String>> {
        let fetch_limit = (limit.saturating_mul(10)).max(50) as i64;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT fa.path FROM file_activity fa
                 JOIN indexed_files f ON f.path = fa.path
                 ORDER BY fa.last_touched DESC, fa.touch_count DESC
                 LIMIT ?1",
            )
            .map_err(|e| PctxError::Config(format!("prepare hot files: {e}")))?;
        let mut paths: Vec<String> = stmt
            .query_map(params![fetch_limit], |r| r.get::<_, String>(0))
            .map_err(|e| PctxError::Config(format!("query hot files: {e}")))?
            .flatten()
            .filter(|p| is_path_within_workspace(&self.workspace, p))
            .take(limit)
            .collect();

        if paths.is_empty() {
            let mut fallback = self
                .conn
                .prepare(
                    "SELECT file_path, COUNT(*) AS cnt FROM symbols_meta
                     GROUP BY file_path ORDER BY cnt DESC LIMIT ?1",
                )
                .map_err(|e| PctxError::Config(format!("prepare fallback hot files: {e}")))?;
            paths = fallback
                .query_map(params![fetch_limit], |r| r.get::<_, String>(0))
                .map_err(|e| PctxError::Config(format!("query fallback hot files: {e}")))?
                .flatten()
                .filter(|p| is_path_within_workspace(&self.workspace, p))
                .take(limit)
                .collect();
        }

        Ok(paths)
    }

    fn top_symbols_for_file(&self, file_path: &str, limit: usize) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT symbol_name, start_line, end_line FROM symbols_meta
                 WHERE file_path = ?1
                 ORDER BY (end_line - start_line) DESC, start_line ASC
                 LIMIT ?2",
            )
            .map_err(|e| PctxError::Config(format!("prepare top_symbols_for_file: {e}")))?;
        let rows = stmt
            .query_map(params![file_path, limit as i64], |r| {
                Ok(format!(
                    "{} L{}-{}",
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?
                ))
            })
            .map_err(|e| PctxError::Config(format!("query top_symbols_for_file: {e}")))?;
        Ok(rows.flatten().collect())
    }
}

pub fn format_recall_compact(res: &RecallResult) -> String {
    if res.memories.is_empty() && res.symbols.is_empty() {
        return "No matches found.".to_string();
    }

    let mut lines: Vec<String> = Vec::new();

    if !res.memories.is_empty() {
        lines.push("## Memories".to_string());
        for m in &res.memories {
            let status = if m.stale_reasons.is_empty() {
                "fresh".to_string()
            } else {
                format!("stale: {}", m.stale_reasons.join(", "))
            };
            lines.push(format!(
                "{} | {}: {} | [{}]",
                m.category,
                m.title,
                single_line(&m.summary, 110),
                status
            ));
            if lines.len() >= 15 {
                break;
            }
        }
    }

    if !res.symbols.is_empty() && lines.len() < 15 {
        lines.push("## Symbols".to_string());
        for s in &res.symbols {
            lines.push(format!(
                "{}:{}-{} | {}",
                s.file_path, s.start_line, s.end_line, s.signature
            ));
            if lines.len() >= 15 {
                break;
            }
        }
    }

    lines.join("\n")
}

pub fn check_staleness(workspace: &Path, file_hashes_json: &str) -> Vec<String> {
    let Ok(stamps) = serde_json::from_str::<BTreeMap<String, FileStamp>>(file_hashes_json) else {
        return Vec::new();
    };
    let mut stale = Vec::new();
    for (rel, stamp) in stamps {
        let abs = workspace.join(&rel);
        let Ok(meta) = fs::metadata(&abs) else {
            stale.push(format!("{rel} removido"));
            continue;
        };
        let size = meta.len().min(i64::MAX as u64) as i64;
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
            .unwrap_or(0);
        if mtime_ns == stamp.mtime_ns && size == stamp.size {
            continue;
        }
        if let Ok(bytes) = fs::read(&abs) {
            let cur_hash = blake3::hash(&bytes).to_hex().to_string();
            if cur_hash != stamp.hash {
                stale.push(format!("{rel} alterado"));
            }
        } else {
            stale.push(format!("{rel} alterado"));
        }
    }
    stale
}

fn compute_file_stamps(workspace: &Path, rel_files: &[String]) -> BTreeMap<String, FileStamp> {
    let mut map = BTreeMap::new();
    for rel in rel_files {
        let abs = workspace.join(rel);
        if let (Ok(meta), Ok(bytes)) = (fs::metadata(&abs), fs::read(&abs)) {
            let size = meta.len().min(i64::MAX as u64) as i64;
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
                .unwrap_or(0);
            let hash = blake3::hash(&bytes).to_hex().to_string();
            map.insert(
                rel.clone(),
                FileStamp {
                    mtime_ns,
                    size,
                    hash,
                },
            );
        }
    }
    map
}

fn read_git_head(workspace: &Path) -> String {
    let head_path = workspace.join(".git").join("HEAD");
    let Ok(raw) = fs::read_to_string(&head_path) else {
        return String::new();
    };
    let trimmed = raw.trim();
    if let Some(ref_path) = trimmed.strip_prefix("ref: ") {
        let full_ref = workspace.join(".git").join(ref_path.trim());
        if let Ok(sha) = fs::read_to_string(full_ref) {
            return sha.trim().chars().take(12).collect();
        }
        return ref_path.trim().to_string();
    }
    trimmed.chars().take(12).collect()
}

fn normalize_category(cat: &str) -> String {
    match cat.trim().to_ascii_lowercase().as_str() {
        "decision" | "bugfix" | "architecture" | "convention" | "handoff" => {
            cat.trim().to_ascii_lowercase()
        }
        _ => "decision".to_string(),
    }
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

pub(crate) fn is_path_within_workspace(workspace: &Path, stored_path: &str) -> bool {
    let trimmed = stored_path.trim();
    if trimmed.is_empty() {
        return false;
    }

    let p = Path::new(trimmed);
    if p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }

    let is_abs_like = p.is_absolute()
        || trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || (trimmed.as_bytes().get(1) == Some(&b':')
            && trimmed
                .as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_alphabetic()));

    if !is_abs_like {
        return true;
    }

    let ws_norm = workspace
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    let path_norm = trimmed.replace('\\', "/");

    #[cfg(windows)]
    let (ws_cmp, path_cmp) = (ws_norm.to_ascii_lowercase(), path_norm.to_ascii_lowercase());
    #[cfg(not(windows))]
    let (ws_cmp, path_cmp) = (ws_norm, path_norm);

    if ws_cmp.is_empty() {
        return false;
    }

    path_cmp == ws_cmp
        || path_cmp
            .strip_prefix(&ws_cmp)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_hot_files_filters_out_external_paths() {
        let nanos = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pctx_hot_files_test_{nanos}"));
        let ws = dir.join("TupiLingo");
        fs::create_dir_all(&ws).expect("mkdir ws");
        let store = BrainStore::open(&ws).expect("open store");

        store
            .conn()
            .execute(
                "INSERT INTO indexed_files (path, mtime_ns, size, hash, lang) VALUES (?1, 1, 10, 'h1', 'rust')",
                params!["C:/Users/Felipe/Downloads/RustCore/src/main.rs"],
            )
            .unwrap();
        store
            .conn()
            .execute(
                "INSERT INTO file_activity (path, touch_count, last_touched) VALUES (?1, 99, 9999999999)",
                params!["C:/Users/Felipe/Downloads/RustCore/src/main.rs"],
            )
            .unwrap();

        store
            .conn()
            .execute(
                "INSERT INTO indexed_files (path, mtime_ns, size, hash, lang) VALUES (?1, 1, 10, 'h2', 'python')",
                params!["C:/Users/Felipe/.gemini/antigravity/brain/abc/scratch/check.py"],
            )
            .unwrap();
        store
            .conn()
            .execute(
                "INSERT INTO file_activity (path, touch_count, last_touched) VALUES (?1, 88, 9999999998)",
                params!["C:/Users/Felipe/.gemini/antigravity/brain/abc/scratch/check.py"],
            )
            .unwrap();

        store
            .conn()
            .execute(
                "INSERT INTO indexed_files (path, mtime_ns, size, hash, lang) VALUES (?1, 1, 10, 'h3', 'dart')",
                params!["frontend/tupi_lingo/lib/main.dart"],
            )
            .unwrap();
        store
            .conn()
            .execute(
                "INSERT INTO file_activity (path, touch_count, last_touched) VALUES (?1, 5, 1000)",
                params!["frontend/tupi_lingo/lib/main.dart"],
            )
            .unwrap();

        let hot = store.top_hot_files(5).expect("top_hot_files");
        assert_eq!(hot, vec!["frontend/tupi_lingo/lib/main.dart".to_string()]);
        drop(store);
        let _ = fs::remove_dir_all(&dir);
    }
}
