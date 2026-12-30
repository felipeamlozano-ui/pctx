pub mod blackboard;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use dashmap::DashMap;

use crate::core::ports::{MemoryEntry, SharedMemoryStore};
use crate::types::Result;

pub use self::blackboard::BlackboardStore;

static BLACKBOARD_CACHE: OnceLock<DashMap<PathBuf, Arc<BlackboardStore>>> = OnceLock::new();
static OPEN_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// Legacy cached accessor kept for callers needing a long-lived handle.
/// Prefer `with_blackboard` / `mem_*` so cross-process readers (daemon + MCP)
/// never block each other on redb's exclusive file lock.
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

/// Opens `memory.redb` for a single operation and immediately drops the handle
/// on return so sibling processes (e.g. `pctx serve-mcp` and `pctx daemon`)
/// never hold an exclusive lock against each other.
pub fn with_blackboard<T>(
    workspace: &Path,
    op: impl FnOnce(&BlackboardStore) -> Result<T>,
) -> Result<T> {
    let _guard = OPEN_LOCK.get_or_init(|| Mutex::new(())).lock().ok();
    let mut last_err = None;
    for attempt in 0..10 {
        match BlackboardStore::open(workspace) {
            Ok(store) => {
                let res = op(&store);
                drop(store);
                return res;
            }
            Err(e) => {
                let msg = e.to_string();
                let is_locked = msg.contains("already open")
                    || msg.contains("Cannot acquire lock")
                    || msg.contains("lock");
                last_err = Some(e);
                if !is_locked || attempt == 9 {
                    break;
                }
                thread::sleep(Duration::from_millis(25 * (attempt + 1)));
            }
        }
    }
    Err(last_err.expect("at least one open attempt"))
}

pub fn mem_put(
    workspace: &Path,
    agent_id: &str,
    namespace: &str,
    key: &str,
    value: &str,
    ttl_turns: Option<u64>,
) -> Result<u64> {
    with_blackboard(workspace, |bb| {
        bb.put(agent_id, namespace, key, value, ttl_turns)
    })
}

pub fn mem_sync(
    workspace: &Path,
    since_seq: u64,
    namespace: Option<&str>,
    max_bytes: usize,
) -> Result<(u64, Vec<MemoryEntry>)> {
    with_blackboard(workspace, |bb| bb.sync(since_seq, namespace, max_bytes))
}

pub fn mem_search(
    workspace: &Path,
    query: &str,
    namespace: Option<&str>,
    limit: usize,
    max_bytes: usize,
) -> Result<Vec<MemoryEntry>> {
    with_blackboard(workspace, |bb| {
        bb.search(query, namespace, limit, max_bytes)
    })
}

pub fn mem_advance_epoch(workspace: &Path) -> Result<u64> {
    with_blackboard(workspace, |bb| bb.advance_epoch())
}

pub fn mem_current_epoch(workspace: &Path) -> Result<u64> {
    with_blackboard(workspace, |bb| bb.current_epoch())
}
