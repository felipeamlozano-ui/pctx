pub mod extractor;
pub mod pagerank;
pub mod resolver;
pub mod store;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use dashmap::DashMap;
use ignore::WalkBuilder;

use rusqlite::Connection;

use crate::brain::schema::init_schema;
use crate::core::ports::{CodeGraphStore, GraphQueryResult};
use crate::types::Result;

use self::extractor::{extract_file_graph, is_supported_code_file, FileGraphData};
use self::pagerank::build_and_rank;
use self::resolver::resolve_workspace_edges;
use self::store::{delete_stale_files, load_all_file_graphs, replace_resolved_edges, save_file_graph};

static GRAPH_INDEX_CACHE: OnceLock<DashMap<PathBuf, Arc<WorkspaceGraphIndex>>> = OnceLock::new();

#[derive(Debug, Default)]
pub struct WorkspaceGraphIndex {
    pub files: DashMap<String, FileGraphData>,
}

fn open_graph_db(workspace: &Path) -> Option<Connection> {
    let db_path = workspace.join(".pctx").join("brain.db");
    if !db_path.parent()?.exists() {
        std::fs::create_dir_all(db_path.parent()?).ok()?;
    }
    let conn = Connection::open(&db_path).ok()?;
    conn.busy_timeout(std::time::Duration::from_millis(3000))
        .ok()?;
    init_schema(&conn).ok()?;
    Some(conn)
}

impl WorkspaceGraphIndex {
    pub fn refresh(&self, workspace: &Path) -> (usize, usize) {
        let conn = open_graph_db(workspace);

        // Warm in-memory cache from SQLite on first run (cold start persistence).
        if self.files.is_empty() {
            if let Some(ref c) = conn {
                if let Ok(loaded) = load_all_file_graphs(c) {
                    for (k, v) in loaded {
                        self.files.insert(k, v);
                    }
                }
            }
        }

        let mut seen = HashSet::new();
        let mut reparsed = 0usize;
        let mut dirty_files: Vec<FileGraphData> = Vec::new();

        for dent in WalkBuilder::new(workspace)
            .hidden(true)
            .git_ignore(true)
            .build()
            .flatten()
        {
            let path = dent.path();
            if !path.is_file() || !is_supported_code_file(path) {
                continue;
            }
            let Ok(rel) = path.strip_prefix(workspace) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            let hash = *blake3::hash(&bytes).as_bytes();
            seen.insert(rel_str.clone());

            let unchanged = self
                .files
                .get(&rel_str)
                .is_some_and(|existing| existing.blake3_hash == hash);
            if unchanged {
                continue;
            }

            let content = String::from_utf8_lossy(&bytes);
            let parsed = extract_file_graph(&rel_str, hash, &content);
            dirty_files.push(parsed.clone());
            self.files.insert(rel_str, parsed);
            reparsed += 1;
        }

        // Remove deleted files so orphan nodes/edges never linger.
        let stale: Vec<String> = self
            .files
            .iter()
            .filter(|e| !seen.contains(e.key()))
            .map(|e| e.key().clone())
            .collect();
        let had_stale = !stale.is_empty();
        for k in stale {
            self.files.remove(&k);
        }

        if let Some(ref c) = conn {
            if !dirty_files.is_empty() || had_stale {
                for fg in &dirty_files {
                    let _ = save_file_graph(c, fg);
                }
                if had_stale {
                    let _ = delete_stale_files(c, &seen);
                }
                let snap = self.snapshot();
                let edges = resolve_workspace_edges(&snap);
                let _ = replace_resolved_edges(c, &edges);
            }
        }

        (self.files.len(), reparsed)
    }

    pub fn snapshot(&self) -> HashMap<String, FileGraphData> {
        self.files
            .iter()
            .map(|e| (e.key().clone(), e.value().clone()))
            .collect()
    }
}

pub struct CodeGraphEngine {
    workspace: PathBuf,
    index: Arc<WorkspaceGraphIndex>,
}

impl CodeGraphEngine {
    pub fn for_workspace(workspace: &Path) -> Self {
        let cache = GRAPH_INDEX_CACHE.get_or_init(DashMap::new);
        let canon = workspace.to_path_buf();
        let index = cache
            .entry(canon.clone())
            .or_insert_with(|| Arc::new(WorkspaceGraphIndex::default()))
            .clone();
        Self {
            workspace: canon,
            index,
        }
    }
}

impl CodeGraphStore for CodeGraphEngine {
    fn query_subgraph(
        &self,
        seeds: &[String],
        depth: usize,
        max_bytes: usize,
    ) -> Result<GraphQueryResult> {
        let (files_indexed, reparsed_files) = self.index.refresh(&self.workspace);
        let snap = self.index.snapshot();
        Ok(build_and_rank(
            &snap,
            seeds,
            depth.clamp(1, 3),
            max_bytes.max(512),
            files_indexed,
            reparsed_files,
        ))
    }
}

pub fn query_workspace_graph(
    workspace: &Path,
    seeds: &[String],
    depth: usize,
    max_bytes: usize,
) -> Result<GraphQueryResult> {
    CodeGraphEngine::for_workspace(workspace).query_subgraph(seeds, depth, max_bytes)
}
