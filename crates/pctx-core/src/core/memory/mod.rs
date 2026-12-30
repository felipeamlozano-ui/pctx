pub mod blackboard;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use dashmap::DashMap;

use crate::core::ports::{MemoryEntry, SharedMemoryStore};
use crate::types::Result;

pub use self::blackboard::BlackboardStore;

static BLACKBOARD_CACHE: OnceLock<DashMap<PathBuf, Arc<BlackboardStore>>> = OnceLock::new();
static OPEN_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

pub fn blackboard_for_workspace(workspace: &Path) -> Result<Arc<BlackboardStore>> {
    let cache = BLACKBOARD_CACHE.get_or_init(DashMap::new);
    let key = workspace.to_path_buf();
    if let Some(existing) = cache.get(&key) {
        return Ok(existing.clone());
    }
    let _guard = OPEN_LOCK.get_or_init(|| Mutex::new(())).lock().ok();
    if let Some(existing) = cache.get(&key) {
        return Ok(existing.clone());
    }
    let store = Arc::new(BlackboardStore::open(workspace)?);
    cache.insert(key, store.clone());
    Ok(store)
}

pub fn mem_put(
    workspace: &Path,
    agent_id: &str,
    namespace: &str,
    key: &str,
    value: &str,
    ttl_turns: Option<u64>,
) -> Result<u64> {
    blackboard_for_workspace(workspace)?.put(agent_id, namespace, key, value, ttl_turns)
}

pub fn mem_sync(
    workspace: &Path,
    since_seq: u64,
    namespace: Option<&str>,
    max_bytes: usize,
) -> Result<(u64, Vec<MemoryEntry>)> {
    blackboard_for_workspace(workspace)?.sync(since_seq, namespace, max_bytes)
}

pub fn mem_search(
    workspace: &Path,
    query: &str,
    namespace: Option<&str>,
    limit: usize,
    max_bytes: usize,
) -> Result<Vec<MemoryEntry>> {
    blackboard_for_workspace(workspace)?.search(query, namespace, limit, max_bytes)
}

pub fn mem_advance_epoch(workspace: &Path) -> Result<u64> {
    blackboard_for_workspace(workspace)?.advance_epoch()
}

pub fn mem_current_epoch(workspace: &Path) -> Result<u64> {
    blackboard_for_workspace(workspace)?.current_epoch()
}
