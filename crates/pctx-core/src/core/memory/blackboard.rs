use std::fs;
use std::path::Path;
use std::sync::Mutex;

use dashmap::DashMap;
use redb::{Database, ReadableTable, TableDefinition};

use crate::core::ports::{MemoryEntry, SharedMemoryStore};
use crate::types::{PctxError, Result};

const ENTRIES_TABLE: TableDefinition<&str, &str> = TableDefinition::new("kv_entries");
const DELTA_LOG_TABLE: TableDefinition<u64, &str> = TableDefinition::new("delta_log");

pub struct BlackboardStore {
    db: Database,
    seq_lock: Mutex<u64>,
    hot_entries: DashMap<String, MemoryEntry>,
}

impl BlackboardStore {
    pub fn open(workspace: &Path) -> Result<Self> {
        let pctx_dir = workspace.join(".pctx");
        fs::create_dir_all(&pctx_dir)?;
        let db_path = pctx_dir.join("memory.redb");
        let db = Database::create(&db_path)
            .map_err(|e| PctxError::Config(format!("failed to open redb: {e}")))?;

        let hot_entries = DashMap::new();
        let mut max_seq = 0u64;

        // Initialize tables and hydrate hot cache.
        {
            let wtx = db
                .begin_write()
                .map_err(|e| PctxError::Config(format!("redb begin_write: {e}")))?;
            {
                let _ = wtx
                    .open_table(ENTRIES_TABLE)
                    .map_err(|e| PctxError::Config(format!("redb open entries: {e}")))?;
                let _ = wtx
                    .open_table(DELTA_LOG_TABLE)
                    .map_err(|e| PctxError::Config(format!("redb open delta: {e}")))?;
            }
            wtx.commit()
                .map_err(|e| PctxError::Config(format!("redb init commit: {e}")))?;
        }

        {
            let rtx = db
                .begin_read()
                .map_err(|e| PctxError::Config(format!("redb begin_read: {e}")))?;
            if let Ok(tbl) = rtx.open_table(ENTRIES_TABLE) {
                if let Ok(iter) = tbl.iter() {
                    for item in iter.flatten() {
                        if let Ok(entry) = serde_json::from_str::<MemoryEntry>(item.1.value()) {
                            hot_entries.insert(item.0.value().to_string(), entry);
                        }
                    }
                }
            }
            if let Ok(dtbl) = rtx.open_table(DELTA_LOG_TABLE) {
                if let Ok(Some((k, _))) = dtbl.last() {
                    max_seq = k.value();
                }
            }
        }

        Ok(Self {
            db,
            seq_lock: Mutex::new(max_seq),
            hot_entries,
        })
    }

    pub fn latest_seq(&self) -> u64 {
        self.seq_lock.lock().map(|g| *g).unwrap_or(0)
    }
}

impl SharedMemoryStore for BlackboardStore {
    fn put(
        &self,
        agent_id: &str,
        namespace: &str,
        key: &str,
        value: &str,
        ttl_turns: Option<u64>,
    ) -> Result<u64> {
        let mut seq_guard = self
            .seq_lock
            .lock()
            .map_err(|_| PctxError::Config("seq mutex poisoned".to_string()))?;
        let next_seq = *seq_guard + 1;

        let hash = blake3::hash(value.as_bytes()).to_hex().to_string();
        let entry = MemoryEntry {
            seq: next_seq,
            agent_id: agent_id.to_string(),
            namespace: namespace.to_string(),
            key: key.to_string(),
            value: value.to_string(),
            blake3_hash: hash[..16.min(hash.len())].to_string(),
            ttl_turns,
            score: 0,
        };

        let composite = format!("{namespace}\0{key}");
        let json_val = serde_json::to_string(&entry)
            .map_err(|e| PctxError::Config(format!("serialize MemoryEntry: {e}")))?;

        let wtx = self
            .db
            .begin_write()
            .map_err(|e| PctxError::Config(format!("redb begin_write: {e}")))?;
        {
            let mut entries_tbl = wtx
                .open_table(ENTRIES_TABLE)
                .map_err(|e| PctxError::Config(format!("redb open entries: {e}")))?;
            entries_tbl
                .insert(composite.as_str(), json_val.as_str())
                .map_err(|e| PctxError::Config(format!("redb insert entry: {e}")))?;

            let mut delta_tbl = wtx
                .open_table(DELTA_LOG_TABLE)
                .map_err(|e| PctxError::Config(format!("redb open delta: {e}")))?;
            delta_tbl
                .insert(next_seq, json_val.as_str())
                .map_err(|e| PctxError::Config(format!("redb insert delta: {e}")))?;
        }
        wtx.commit()
            .map_err(|e| PctxError::Config(format!("redb commit: {e}")))?;

        self.hot_entries.insert(composite, entry);
        *seq_guard = next_seq;
        Ok(next_seq)
    }

    fn sync(
        &self,
        since_seq: u64,
        namespace: Option<&str>,
        max_bytes: usize,
    ) -> Result<(u64, Vec<MemoryEntry>)> {
        let latest = self.latest_seq();
        if since_seq >= latest {
            return Ok((latest, Vec::new()));
        }

        let rtx = self
            .db
            .begin_read()
            .map_err(|e| PctxError::Config(format!("redb begin_read: {e}")))?;
        let delta_tbl = rtx
            .open_table(DELTA_LOG_TABLE)
            .map_err(|e| PctxError::Config(format!("redb open delta: {e}")))?;

        let start = since_seq + 1;
        let mut out = Vec::new();
        let mut used = 64usize;
        let cap = max_bytes.max(256);

        let iter = delta_tbl
            .range(start..)
            .map_err(|e| PctxError::Config(format!("redb range: {e}")))?;
        for item in iter.flatten() {
            if let Ok(entry) = serde_json::from_str::<MemoryEntry>(item.1.value()) {
                if let Some(ns) = namespace {
                    if entry.namespace != ns {
                        continue;
                    }
                }
                let approx = entry.key.len() + entry.value.len() + entry.agent_id.len() + 48;
                if used + approx > cap && !out.is_empty() {
                    break;
                }
                used += approx;
                out.push(entry);
            }
        }

        Ok((latest, out))
    }

    fn search(
        &self,
        query: &str,
        namespace: Option<&str>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<Vec<MemoryEntry>> {
        let terms: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| t.len() >= 2)
            .collect();

        let latest = self.latest_seq();
        let mut scored: Vec<MemoryEntry> = self
            .hot_entries
            .iter()
            .filter_map(|e| {
                let mut item = e.value().clone();
                if let Some(ns) = namespace {
                    if item.namespace != ns {
                        return None;
                    }
                }
                if let Some(ttl) = item.ttl_turns {
                    if latest.saturating_sub(item.seq) > ttl {
                        return None;
                    }
                }
                let key_low = item.key.to_ascii_lowercase();
                let val_low = item.value.to_ascii_lowercase();
                let mut score = 0u64;
                if terms.is_empty() {
                    score = item.seq;
                } else {
                    for t in &terms {
                        if key_low.contains(t) {
                            score += 10;
                        }
                        if val_low.contains(t) {
                            score += 4;
                        }
                    }
                }
                if score == 0 {
                    return None;
                }
                item.score = score * 100 + item.seq.min(99);
                Some(item)
            })
            .collect();

        scored.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| b.seq.cmp(&a.seq)));

        let mut out = Vec::new();
        let mut used = 64usize;
        let cap = max_bytes.max(256);
        for item in scored.into_iter().take(limit.max(1)) {
            let approx = item.key.len() + item.value.len() + 48;
            if used + approx > cap && !out.is_empty() {
                break;
            }
            used += approx;
            out.push(item);
        }
        Ok(out)
    }
}
