//! Process-wide `SearchSidecar` registry, per-connection `main_db_path` cache,
//! cold-start write-op buffering, and conversation soft-delete hook wiring.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Once, OnceLock},
};

use sqlx::SqliteConnection;

use super::{DEFAULT_SEARCH_DEBOUNCE, SearchSidecar, SearchWriteOp};

const CONN_CACHE_GUARD_COLLATION: &str = "__dimo_search_conn_cache_guard__";

type SidecarSlot = Arc<tokio::sync::Mutex<Option<Arc<SearchSidecar>>>>;

struct ColdStartBuffer {
    opener_spawned: bool,
    ops: Vec<SearchWriteOp>,
}

struct ConnCacheEvictionGuard {
    handle_key: usize,
}

impl Drop for ConnCacheEvictionGuard {
    fn drop(&mut self) {
        if let Some(cache) = CONN_MAIN_DB_CACHE.get() {
            let mut guard = cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.remove(&self.handle_key);
        }
    }
}

static SIDECAR_REGISTRY: OnceLock<Mutex<HashMap<PathBuf, SidecarSlot>>> = OnceLock::new();
static ACTIVE_SIDECARS: OnceLock<Mutex<HashMap<PathBuf, Arc<SearchSidecar>>>> = OnceLock::new();
static RAW_PATH_SIDECARS: OnceLock<Mutex<HashMap<PathBuf, Arc<SearchSidecar>>>> = OnceLock::new();
static COLD_START_OPS: OnceLock<Mutex<HashMap<PathBuf, ColdStartBuffer>>> = OnceLock::new();
static CONN_MAIN_DB_CACHE: OnceLock<Mutex<HashMap<usize, Option<PathBuf>>>> = OnceLock::new();
static SOFT_DELETE_HOOK_INIT: Once = Once::new();

fn sidecar_registry() -> &'static Mutex<HashMap<PathBuf, SidecarSlot>> {
    SIDECAR_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn active_sidecars() -> &'static Mutex<HashMap<PathBuf, Arc<SearchSidecar>>> {
    ACTIVE_SIDECARS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn raw_path_sidecars() -> &'static Mutex<HashMap<PathBuf, Arc<SearchSidecar>>> {
    RAW_PATH_SIDECARS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cold_start_ops() -> &'static Mutex<HashMap<PathBuf, ColdStartBuffer>> {
    COLD_START_OPS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn conn_main_db_cache() -> &'static Mutex<HashMap<usize, Option<PathBuf>>> {
    CONN_MAIN_DB_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn ensure_soft_delete_hook_registered() {
    SOFT_DELETE_HOOK_INIT.call_once(|| {
        db::register_conversation_soft_delete_hook(Arc::new(|conversation_id| {
            let sidecars: Vec<Arc<SearchSidecar>> = active_sidecars()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .values()
                .cloned()
                .collect();
            for sidecar in sidecars {
                sidecar.enqueue_delete_conversation(conversation_id);
            }
        }));
    });
}

fn canonicalize_dir(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

fn try_cached_sidecar_for_main_db(main_db_path: &Path) -> Option<Arc<SearchSidecar>> {
    if let Some(hit) = raw_path_sidecars()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(main_db_path)
        .cloned()
    {
        return Some(hit);
    }
    let parent = main_db_path.parent()?;
    let active_hit = {
        let active = active_sidecars()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if active.is_empty() {
            None
        } else {
            active
                .get(parent)
                .cloned()
                .or_else(|| active.get(&canonicalize_dir(parent)).cloned())
        }
    };
    if let Some(hit) = active_hit {
        raw_path_sidecars()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(main_db_path.to_path_buf(), Arc::clone(&hit));
        return Some(hit);
    }
    None
}

fn publish_and_drain_cold_start_ops(
    sidecar: &Arc<SearchSidecar>,
    canonical_key: &Path,
    main_db_path: &Path,
) {
    let pending_cold: Vec<SearchWriteOp> = {
        let mut cold_guard = cold_start_ops()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        raw_path_sidecars()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(main_db_path.to_path_buf(), Arc::clone(sidecar));

        let matching_paths: Vec<PathBuf> = cold_guard
            .keys()
            .filter(|p| {
                p.parent()
                    .is_some_and(|dir| canonicalize_dir(dir) == canonical_key)
            })
            .cloned()
            .collect();
        let mut drained = Vec::new();
        for p in matching_paths {
            if let Some(buf) = cold_guard.remove(&p) {
                drained.extend(buf.ops);
            }
        }
        drained
    };
    for op in pending_cold {
        sidecar.enqueue(op);
    }
}

/// Resolve the file path of the `main` SQLite database attached to `conn`, cached per live
/// `sqlite3*` connection handle (auto-evicted on connection close).
/// Returns `None` for `:memory:` or shared-memory test databases.
pub(crate) async fn resolve_main_db_file(conn: &mut SqliteConnection) -> Option<PathBuf> {
    let handle_key = if let Ok(mut handle) = conn.lock_handle().await {
        Some(handle.as_raw_handle().as_ptr() as usize)
    } else {
        None
    };
    if let Some(key) = handle_key {
        let guard = conn_main_db_cache()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = guard.get(&key) {
            return cached.clone();
        }
    }

    let file: Option<String> =
        sqlx::query_scalar("SELECT file FROM pragma_database_list WHERE name = 'main' LIMIT 1")
            .fetch_optional(&mut *conn)
            .await
            .ok()
            .flatten();
    let resolved = file
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.starts_with("file:dimo_mem_"))
        .map(PathBuf::from)
        .filter(|p| p.parent().is_some());

    if let Some(key) = handle_key
        && let Ok(mut handle) = conn.lock_handle().await
    {
        let eviction_guard = ConnCacheEvictionGuard { handle_key: key };
        if handle
            .create_collation(CONN_CACHE_GUARD_COLLATION, move |a, b| {
                let _ = &eviction_guard;
                a.cmp(b)
            })
            .is_ok()
        {
            conn_main_db_cache()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(key, resolved.clone());
        }
    }

    resolved
}

/// Fast, non-blocking write-path dispatch into the cached [`SearchSidecar`] for `conn`.
///
/// Returns `true` when `conn` is file-backed (the op was enqueued directly into the cached
/// sidecar or buffered for asynchronous cold-start opening without performing `canonicalize`
/// or `open_at` inside main `db.sqlite`'s `BEGIN IMMEDIATE` transaction), or `false` when
/// `conn` is in-memory and should fall back to in-connection FTS.
pub(crate) async fn enqueue_write_ops_for_conn<F>(conn: &mut SqliteConnection, build_ops: F) -> bool
where
    F: FnOnce() -> Vec<SearchWriteOp>,
{
    let Some(main_db_path) = resolve_main_db_file(conn).await else {
        return false;
    };
    let ops = build_ops();
    if let Some(sidecar) = try_cached_sidecar_for_main_db(&main_db_path) {
        for op in ops {
            sidecar.enqueue(op);
        }
        return true;
    }

    // Cold start before `sidecar_for_main_db` has opened: buffer ops without blocking the
    // main DB write transaction and spawn a single background opener.
    let should_spawn = {
        let mut guard = cold_start_ops()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Re-check cache under lock in case another task finished opening concurrently.
        if let Some(sidecar) = try_cached_sidecar_for_main_db(&main_db_path) {
            for op in ops {
                sidecar.enqueue(op);
            }
            return true;
        }
        let entry = guard
            .entry(main_db_path.clone())
            .or_insert_with(|| ColdStartBuffer {
                opener_spawned: false,
                ops: Vec::new(),
            });
        entry.ops.extend(ops);
        if entry.opener_spawned {
            false
        } else {
            entry.opener_spawned = true;
            true
        }
    };

    if should_spawn && let Ok(handle) = tokio::runtime::Handle::try_current() {
        let path_for_open = main_db_path;
        handle.spawn(async move {
            let _ = sidecar_for_main_db(&path_for_open).await;
        });
    }
    true
}

/// Resolve or open the cached [`SearchSidecar`] for a file-backed `main_db_path`.
///
/// Serializes concurrent opens for the same canonical directory with a per-key async mutex
/// so parallel callers never spawn duplicate writer tasks or leak Windows file handles.
pub async fn sidecar_for_main_db(main_db_path: &Path) -> Option<Arc<SearchSidecar>> {
    ensure_soft_delete_hook_registered();
    if let Some(existing) = try_cached_sidecar_for_main_db(main_db_path) {
        return Some(existing);
    }

    let data_dir = main_db_path.parent()?.to_path_buf();
    let key = canonicalize_dir(&data_dir);
    let slot = {
        let mut guard = sidecar_registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(
            guard
                .entry(key.clone())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(None))),
        )
    };

    let mut slot_guard = slot.lock().await;
    if let Some(existing) = slot_guard.as_ref() {
        publish_and_drain_cold_start_ops(existing, &key, main_db_path);
        return Some(Arc::clone(existing));
    }

    let opened = SearchSidecar::open_at(
        data_dir,
        main_db_path.to_path_buf(),
        DEFAULT_SEARCH_DEBOUNCE,
    )
    .await;

    // Publish into sync caches and drain any cold-start ops buffered before open finished.
    active_sidecars()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(key.clone(), Arc::clone(&opened));
    publish_and_drain_cold_start_ops(&opened, &key, main_db_path);

    *slot_guard = Some(Arc::clone(&opened));
    Some(opened)
}

/// Remove a directory's sidecar entry from the process registry (useful in tests / shutdown).
pub async fn close_sidecar_for_dir(data_dir: &Path) {
    let key = canonicalize_dir(data_dir);
    let slot = sidecar_registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&key)
        .cloned();

    let removed = if let Some(slot) = slot {
        let mut slot_guard = slot.lock().await;
        let removed = slot_guard.take();
        {
            let mut reg = sidecar_registry()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if reg.get(&key).is_some_and(|entry| Arc::ptr_eq(entry, &slot)) {
                reg.remove(&key);
            }
        }
        active_sidecars()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&key);
        raw_path_sidecars()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|p, _| p.parent().is_none_or(|dir| canonicalize_dir(dir) != key));
        cold_start_ops()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|p, _| p.parent().is_none_or(|dir| canonicalize_dir(dir) != key));
        removed
    } else {
        None
    };

    if let Some(sidecar) = removed {
        sidecar.shutdown().await;
    }
}

/// Return the set of conversation IDs already indexed in `conversation-search.sqlite`.
pub(crate) async fn sidecar_indexed_conversation_ids(
    sidecar: &Arc<SearchSidecar>,
) -> HashSet<String> {
    let Ok(pools) = sidecar.ensure_pools().await else {
        return HashSet::new();
    };
    sqlx::query_scalar::<_, String>("SELECT DISTINCT conversation_id FROM conversation_fts_rowids")
        .fetch_all(&pools.read)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|id| id.replace('-', "").to_ascii_lowercase())
        .collect()
}
