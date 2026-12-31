use std::fs;
use std::path::Path;
use std::sync::Mutex;

use dashmap::DashMap;
use redb::{Database, ReadableTable, TableDefinition};

use serde::{Deserialize, Serialize};

use crate::core::ports::{MemoryEntry, SharedMemoryStore};
use crate::types::{PctxError, Result};

const ENTRIES_TABLE: TableDefinition<&str, &str> = TableDefinition::new("kv_entries");
const DELTA_LOG_TABLE: TableDefinition<u64, &str> = TableDefinition::new("delta_log");
const EPOCH_TABLE: TableDefinition<&str, u64> = TableDefinition::new("session_epoch");
const EPOCH_KEY: &str = "current";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredEntry {
    #[serde(flatten)]
    entry: MemoryEntry,
    #[serde(default)]
    created_epoch: Option<u64>,
    #[serde(default)]
    expires_epoch: Option<u64>,
    #[serde(default)]
    author_worker: Option<String>,
}

impl StoredEntry {
    fn is_active_at(&self, current_epoch: u64) -> bool {
        match self.expires_epoch {
            Some(exp) => exp > current_epoch,
            None => true,
        }
    }
}

fn namespace_matches(entry_ns: &str, filter: &str) -> bool {
    if let Some(prefix) = filter.strip_suffix("/*") {
        entry_ns == prefix
            || (entry_ns.len() > prefix.len()
                && entry_ns.starts_with(prefix)
                && entry_ns.as_bytes()[prefix.len()] == b'/')
    } else if let Some(prefix) = filter.strip_suffix('*') {
        entry_ns.starts_with(prefix)
    } else {
        entry_ns == filter
    }
}

pub struct BlackboardStore {
    db: Database,
    seq_lock: Mutex<u64>,
    hot_entries: DashMap<String, StoredEntry>,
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
                let mut epoch_tbl = wtx
                    .open_table(EPOCH_TABLE)
                    .map_err(|e| PctxError::Config(format!("redb open epoch: {e}")))?;
                if epoch_tbl
                    .get(EPOCH_KEY)
                    .map_err(|e| PctxError::Config(format!("redb get epoch: {e}")))?
                    .is_none()
                {
                    epoch_tbl
                        .insert(EPOCH_KEY, 0u64)
                        .map_err(|e| PctxError::Config(format!("redb init epoch: {e}")))?;
                }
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
                        if let Ok(stored) = serde_json::from_str::<StoredEntry>(item.1.value()) {
                            hot_entries.insert(item.0.value().to_string(), stored);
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

    pub fn current_epoch(&self) -> Result<u64> {
        let rtx = self
            .db
            .begin_read()
            .map_err(|e| PctxError::Config(format!("redb begin_read: {e}")))?;
        let epoch_tbl = rtx
            .open_table(EPOCH_TABLE)
            .map_err(|e| PctxError::Config(format!("redb open epoch: {e}")))?;
        let val = epoch_tbl
            .get(EPOCH_KEY)
            .map_err(|e| PctxError::Config(format!("redb get epoch: {e}")))?
            .map(|g| g.value())
            .unwrap_or(0);
        Ok(val)
    }

    /// Monotonically increments `session_epoch`. Call on `session-tick` or DAG task
    /// completion — never inside `put()`.
    pub fn advance_epoch(&self) -> Result<u64> {
        let wtx = self
            .db
            .begin_write()
            .map_err(|e| PctxError::Config(format!("redb begin_write: {e}")))?;
        let next_epoch = {
            let mut epoch_tbl = wtx
                .open_table(EPOCH_TABLE)
                .map_err(|e| PctxError::Config(format!("redb open epoch: {e}")))?;
            let current = epoch_tbl
                .get(EPOCH_KEY)
                .map_err(|e| PctxError::Config(format!("redb get epoch: {e}")))?
                .map(|g| g.value())
                .unwrap_or(0);
            let next = current.saturating_add(1);
            epoch_tbl
                .insert(EPOCH_KEY, next)
                .map_err(|e| PctxError::Config(format!("redb insert epoch: {e}")))?;
            next
        };
        wtx.commit()
            .map_err(|e| PctxError::Config(format!("redb commit epoch: {e}")))?;
        Ok(next_epoch)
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
        let epoch = self.current_epoch()?;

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
        let stored = StoredEntry {
            entry,
            created_epoch: Some(epoch),
            expires_epoch: ttl_turns.map(|ttl| epoch.saturating_add(ttl)),
            author_worker: Some(agent_id.to_string()),
        };

        let composite = format!("{namespace}\0{key}");
        let json_val = serde_json::to_string(&stored)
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

        self.hot_entries.insert(composite, stored);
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

        let current_epoch = self.current_epoch()?;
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
            if let Ok(stored) = serde_json::from_str::<StoredEntry>(item.1.value()) {
                if !stored.is_active_at(current_epoch) {
                    continue;
                }
                if let Some(ns) = namespace {
                    if !namespace_matches(&stored.entry.namespace, ns) {
                        continue;
                    }
                }
                let entry = stored.entry;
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
        let current_epoch = self.current_epoch().unwrap_or(0);
        let mut scored: Vec<MemoryEntry> = self
            .hot_entries
            .iter()
            .filter_map(|e| {
                let stored = e.value();
                if !stored.is_active_at(current_epoch) {
                    return None;
                }
                let mut item = stored.entry.clone();
                if let Some(ns) = namespace {
                    if !namespace_matches(&item.namespace, ns) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_ws(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("pctx_bb_{label}_{}_{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn epoch_only_advances_explicitly_and_filters_sync() {
        let ws = temp_ws("epoch_ttl");
        let store = BlackboardStore::open(&ws).unwrap();
        assert_eq!(store.current_epoch().unwrap(), 0);

        store
            .put("w1", "contracts/api", "short", "ephemeral", Some(1))
            .unwrap();
        store
            .put("w2", "contracts/api", "long", "persists_2_epochs", Some(2))
            .unwrap();
        store
            .put("w3", "blockers/db", "forever", "no_ttl", None)
            .unwrap();

        // Putting entries must not increment session_epoch.
        assert_eq!(store.current_epoch().unwrap(), 0);

        let (_, at_0) = store.sync(0, None, 8192).unwrap();
        assert_eq!(at_0.len(), 3);

        // Advance to epoch 1: short (expires_epoch=1) is filtered out.
        assert_eq!(store.advance_epoch().unwrap(), 1);
        let (_, at_1) = store.sync(0, None, 8192).unwrap();
        assert_eq!(at_1.len(), 2);
        assert!(at_1.iter().all(|e| e.key != "short"));

        // Namespace prefix filter.
        let (_, contracts_only) = store.sync(0, Some("contracts/*"), 8192).unwrap();
        assert_eq!(contracts_only.len(), 1);
        assert_eq!(contracts_only[0].key, "long");

        // Advance to epoch 2: long (expires_epoch=2) is filtered out; forever remains.
        assert_eq!(store.advance_epoch().unwrap(), 2);
        let (_, at_2) = store.sync(0, None, 8192).unwrap();
        assert_eq!(at_2.len(), 1);
        assert_eq!(at_2[0].key, "forever");

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn stored_entry_deserializes_legacy_json_without_epoch_fields() {
        let legacy = r#"{
            "seq": 1,
            "agent_id": "w1",
            "namespace": "findings",
            "key": "k1",
            "value": "v1",
            "blake3_hash": "0123456789abcdef",
            "ttl_turns": null,
            "score": 0
        }"#;
        let stored: StoredEntry = serde_json::from_str(legacy).unwrap();
        assert_eq!(stored.entry.key, "k1");
        assert!(stored.created_epoch.is_none());
        assert!(stored.expires_epoch.is_none());
        assert!(stored.author_worker.is_none());
        assert!(stored.is_active_at(99));
    }
}
