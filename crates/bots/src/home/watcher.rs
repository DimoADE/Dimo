//! Debounced filesystem watcher for `Bot Home` directories (ADR-0093).
//!
//! Consolidates per-bot watchers under the same parent directory (e.g. `{data_dir}/bots/`)
//! into a **single shared OS recursive watcher** that routes events by bot subdirectory name,
//! avoiding N OS directory handles and eliminating AB-BA lock inversion via a poison-safe
//! dirty-path coalescer + `tokio::sync::Notify`.

use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::{Component, Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use api_types::bot_v2::BotHostEvent;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::{
    sync::{Notify, broadcast},
    task::JoinHandle,
    time::{Instant, sleep_until},
};
use tracing::warn;

use super::{
    RUNTIME_STATE_DIR,
    path_safety::{is_temp_file_name, to_posix_relative},
};
use crate::error::{BotError, BotResult};

/// Default debounce window for `Bot Home` file change notifications (ADR-0093).
pub const DEFAULT_WATCH_DEBOUNCE_MS: u64 = 200;

/// Upper bound on distinct dirty paths buffered per bot before coalescing.
const MAX_PENDING_BOT_PATHS: usize = 2_048;

static NEXT_REGISTRATION_ID: AtomicU64 = AtomicU64::new(1);

static SHARED_PARENT_WATCHERS: LazyLock<Mutex<HashMap<PathBuf, Arc<SharedParentWatcher>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

struct BotDirtyState {
    paths: BTreeSet<String>,
    needs_rescan: bool,
    closed: bool,
}

struct BotDirtyQueue {
    state: Mutex<BotDirtyState>,
    notify: Notify,
}

impl BotDirtyQueue {
    fn new() -> Self {
        Self {
            state: Mutex::new(BotDirtyState {
                paths: BTreeSet::new(),
                needs_rescan: false,
                closed: false,
            }),
            notify: Notify::new(),
        }
    }

    fn push(&self, rel_path: String) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.closed {
            return;
        }
        if state.paths.len() < MAX_PENDING_BOT_PATHS {
            state.paths.insert(rel_path);
        }
        drop(state);
        self.notify.notify_one();
    }

    fn mark_needs_rescan(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.closed {
            return;
        }
        state.needs_rescan = true;
        drop(state);
        self.notify.notify_one();
    }

    fn close(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.closed = true;
        drop(state);
        self.notify.notify_waiters();
    }

    fn drain_into(&self, target: &mut BTreeSet<String>) -> (bool, bool) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        target.append(&mut state.paths);
        let needs_rescan = std::mem::take(&mut state.needs_rescan);
        (needs_rescan, state.closed)
    }
}

struct BotRoute {
    registration_id: u64,
    canonical_root: PathBuf,
    raw_root: PathBuf,
    queue: Arc<BotDirtyQueue>,
}

struct SharedParentWatcher {
    routes: Arc<Mutex<HashMap<String, Vec<BotRoute>>>>,
    _watcher: RecommendedWatcher,
}

impl SharedParentWatcher {
    fn new(watch_root: PathBuf, raw_parent: Option<PathBuf>) -> BotResult<Self> {
        let routes: Arc<Mutex<HashMap<String, Vec<BotRoute>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let routes_for_cb = Arc::clone(&routes);
        let cb_watch_root = watch_root.clone();
        let cb_raw_parent = raw_parent;

        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let event = match res {
                Ok(event) => event,
                Err(err) => {
                    warn!(
                        watch_root = %cb_watch_root.display(),
                        error = %err,
                        "shared bot home watcher error"
                    );
                    return;
                }
            };

            if matches!(event.kind, EventKind::Access(_)) && !event.need_rescan() {
                return;
            }

            let is_modify = matches!(event.kind, EventKind::Modify(_));

            if event.need_rescan() {
                // Mark `needs_rescan` and wake all active bots under this parent so
                // `ERROR_NOTIFY_ENUM_DIR` overflows always emit a change notification.
                let guard = routes_for_cb
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                for list in guard.values() {
                    for route in list {
                        route.queue.mark_needs_rescan();
                    }
                }
                return;
            }

            // Collect (subdir_key, raw_event_path) without holding the routes lock during path checks.
            for path in &event.paths {
                let Some((subdir_key, rel_inside_bot)) =
                    extract_bot_subdir_and_rel(&cb_watch_root, cb_raw_parent.as_deref(), path)
                else {
                    // Fallback: check direct root registrations (when a bot root has no parent).
                    let guard = routes_for_cb
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if let Some(direct_routes) = guard.get("") {
                        for route in direct_routes {
                            if let Some(rel) =
                                relative_watch_path(&route.canonical_root, &route.raw_root, path)
                                && !is_ignored_watch_path(&rel)
                                && !(is_modify && path.is_dir())
                            {
                                route.queue.push(rel);
                            }
                        }
                    }
                    continue;
                };

                if is_ignored_watch_path(&rel_inside_bot) {
                    continue;
                }
                if is_modify && path.is_dir() {
                    continue;
                }

                let guard = routes_for_cb
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(matched_routes) = guard.get(&subdir_key) {
                    for route in matched_routes {
                        route.queue.push(rel_inside_bot.clone());
                    }
                }
            }
        })
        .map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "failed to initialize shared bot watcher: {err}"
            ))
        })?;

        watcher
            .watch(&watch_root, RecursiveMode::Recursive)
            .map_err(|err| {
                BotError::Internal(anyhow::anyhow!(
                    "failed to watch bot parent directory `{}`: {err}",
                    watch_root.display()
                ))
            })?;

        Ok(Self {
            routes,
            _watcher: watcher,
        })
    }

    fn register(&self, subdir_key: String, route: BotRoute) {
        let mut guard = self
            .routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.entry(subdir_key).or_default().push(route);
    }

    /// Unregister `registration_id`. Returns `true` if no registrations remain.
    fn unregister(&self, subdir_key: &str, registration_id: u64) -> bool {
        let mut guard = self
            .routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(list) = guard.get_mut(subdir_key) {
            list.retain(|route| route.registration_id != registration_id);
            if list.is_empty() {
                guard.remove(subdir_key);
            }
        }
        guard.is_empty()
    }
}

/// Watches a `Bot Home` directory recursively with debouncing and emits
/// [`BotHostEvent::BotHomeFileChanged`] events while ignoring `.dimo/` and `.tmp.*` files.
///
/// Multiple `BotHomeWatcher` instances whose homes share the same parent directory
/// (such as `{data_dir}/bots/`) automatically share a **single OS recursive watcher**
/// and route events by bot subdirectory name.
pub struct BotHomeWatcher {
    bot_id: String,
    root_dir: PathBuf,
    watch_root: PathBuf,
    subdir_key: String,
    registration_id: u64,
    shared_watcher: Arc<SharedParentWatcher>,
    dirty_queue: Arc<BotDirtyQueue>,
    debounce_task: JoinHandle<()>,
}

impl BotHomeWatcher {
    /// Starts watching `bot_home_dir` using the default 200ms debounce window.
    pub fn watch(
        bot_id: impl Into<String>,
        bot_home_dir: impl Into<PathBuf>,
        event_tx: broadcast::Sender<BotHostEvent>,
    ) -> BotResult<Self> {
        Self::watch_with_debounce(
            bot_id,
            bot_home_dir,
            Duration::from_millis(DEFAULT_WATCH_DEBOUNCE_MS),
            event_tx,
        )
    }

    /// Starts watching `bot_home_dir` with a custom debounce duration.
    pub fn watch_with_debounce(
        bot_id: impl Into<String>,
        bot_home_dir: impl Into<PathBuf>,
        debounce: Duration,
        event_tx: broadcast::Sender<BotHostEvent>,
    ) -> BotResult<Self> {
        let bot_id = bot_id.into();
        let raw_root = bot_home_dir.into();
        let canonical_root = fs::canonicalize(&raw_root).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                BotError::NotFound(format!(
                    "bot home directory `{}` does not exist",
                    raw_root.display()
                ))
            } else {
                BotError::Io(err)
            }
        })?;

        let (watch_root, raw_parent, subdir_key) = match (
            canonical_root.parent(),
            canonical_root.file_name().and_then(|n| n.to_str()),
        ) {
            (Some(parent), Some(dir_name)) if !parent.as_os_str().is_empty() => (
                parent.to_path_buf(),
                raw_root.parent().map(Path::to_path_buf),
                normalize_subdir_key(dir_name),
            ),
            _ => (
                canonical_root.clone(),
                Some(raw_root.clone()),
                String::new(),
            ),
        };

        let registration_id = NEXT_REGISTRATION_ID.fetch_add(1, Ordering::Relaxed);
        let dirty_queue = Arc::new(BotDirtyQueue::new());
        let route = BotRoute {
            registration_id,
            canonical_root: canonical_root.clone(),
            raw_root,
            queue: Arc::clone(&dirty_queue),
        };

        let shared_watcher = {
            let mut registry = SHARED_PARENT_WATCHERS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let watcher = match registry.get(&watch_root) {
                Some(existing) => Arc::clone(existing),
                None => {
                    let created =
                        Arc::new(SharedParentWatcher::new(watch_root.clone(), raw_parent)?);
                    registry.insert(watch_root.clone(), Arc::clone(&created));
                    created
                }
            };
            watcher.register(subdir_key.clone(), route);
            watcher
        };

        let task_bot_id = bot_id.clone();
        let task_queue = Arc::clone(&dirty_queue);
        let debounce_task = tokio::spawn(run_debounce_loop(
            task_bot_id,
            debounce,
            task_queue,
            event_tx,
        ));

        Ok(Self {
            bot_id,
            root_dir: canonical_root,
            watch_root,
            subdir_key,
            registration_id,
            shared_watcher,
            dirty_queue,
            debounce_task,
        })
    }

    pub fn bot_id(&self) -> &str {
        &self.bot_id
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }
}

impl Drop for BotHomeWatcher {
    fn drop(&mut self) {
        self.dirty_queue.close();
        self.debounce_task.abort();

        // Hold registry lock while unregistering and checking emptiness so a concurrent
        // `watch()` cannot race with watcher teardown.
        let mut registry = SHARED_PARENT_WATCHERS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now_empty = self
            .shared_watcher
            .unregister(&self.subdir_key, self.registration_id);
        if now_empty
            && registry
                .get(&self.watch_root)
                .is_some_and(|entry| Arc::ptr_eq(entry, &self.shared_watcher))
        {
            registry.remove(&self.watch_root);
        }
    }
}

/// Returns `true` if `relative_path` should be ignored by the Bot Home watcher
/// (`.dimo/**`, `.git/**`, or any `.tmp.*` atomic temp file).
pub fn is_ignored_watch_path(relative_path: &str) -> bool {
    let trimmed = relative_path.trim().trim_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return true;
    }

    for segment in trimmed.split(['/', '\\']) {
        if segment.is_empty() {
            continue;
        }
        if segment == RUNTIME_STATE_DIR
            || segment == ".git"
            || is_temp_file_name(segment)
            || super::skills::is_bot_skill_projection_segment(segment)
        {
            return true;
        }
    }

    false
}

fn normalize_subdir_key(name: &str) -> String {
    #[cfg(windows)]
    {
        name.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        name.to_string()
    }
}

fn strip_parent_prefix_owned(parent: &Path, event_path: &Path) -> Option<PathBuf> {
    if let Ok(rel) = event_path.strip_prefix(parent) {
        return Some(rel.to_path_buf());
    }
    // On Windows, `fs::canonicalize` returns `\\?\C:\...` while `notify` may emit `C:\...`
    // (or vice versa, or different drive/directory casing).
    let norm_parent = utils::path::normalize_windows_extended_path_prefix(parent);
    let norm_event = utils::path::normalize_windows_extended_path_prefix(event_path);
    if let Ok(rel) = norm_event.strip_prefix(&norm_parent) {
        return Some(rel.to_path_buf());
    }
    #[cfg(windows)]
    {
        let parent_parts: Vec<Component<'_>> = norm_parent
            .components()
            .filter(|c| !matches!(c, Component::CurDir))
            .collect();
        let event_parts: Vec<Component<'_>> = norm_event
            .components()
            .filter(|c| !matches!(c, Component::CurDir))
            .collect();
        if event_parts.len() >= parent_parts.len()
            && parent_parts.iter().zip(event_parts.iter()).all(|(p, e)| {
                p.as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&e.as_os_str().to_string_lossy())
            })
        {
            let mut rel = PathBuf::new();
            for comp in &event_parts[parent_parts.len()..] {
                rel.push(comp.as_os_str());
            }
            return Some(rel);
        }
    }
    None
}

fn extract_bot_subdir_and_rel(
    canonical_parent: &Path,
    raw_parent: Option<&Path>,
    event_path: &Path,
) -> Option<(String, String)> {
    let rel_owned = strip_parent_prefix_owned(canonical_parent, event_path)
        .or_else(|| raw_parent.and_then(|raw| strip_parent_prefix_owned(raw, event_path)))?;

    let mut components = rel_owned.components();
    let first = match components.next()? {
        Component::Normal(name) => name.to_str()?,
        _ => return None,
    };

    let mut rest_segments = Vec::new();
    for component in components {
        match component {
            Component::Normal(part) => rest_segments.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if rest_segments.is_empty() {
        return None;
    }

    Some((normalize_subdir_key(first), rest_segments.join("/")))
}

fn relative_watch_path(
    canonical_root: &Path,
    raw_root: &Path,
    event_path: &Path,
) -> Option<String> {
    to_posix_relative(canonical_root, event_path)
        .or_else(|| to_posix_relative(raw_root, event_path))
}

async fn run_debounce_loop(
    bot_id: String,
    debounce: Duration,
    queue: Arc<BotDirtyQueue>,
    event_tx: broadcast::Sender<BotHostEvent>,
) {
    let max_batch_wait = debounce.saturating_mul(4).max(Duration::from_millis(50));
    let mut pending = BTreeSet::new();
    let mut pending_rescan = false;

    loop {
        let (rescan, closed) = queue.drain_into(&mut pending);
        pending_rescan |= rescan;
        if pending.is_empty() && !pending_rescan {
            if closed {
                break;
            }
            queue.notify.notified().await;
            continue;
        }

        let batch_start = Instant::now();
        let mut deadline = Instant::now() + debounce;

        loop {
            let max_deadline = batch_start + max_batch_wait;
            let effective_deadline = deadline.min(max_deadline);

            tokio::select! {
                () = queue.notify.notified() => {
                    let prev_len = pending.len();
                    let prev_rescan = pending_rescan;
                    let (rescan, closed) = queue.drain_into(&mut pending);
                    pending_rescan |= rescan;
                    if closed {
                        flush_pending(&bot_id, &mut pending, &mut pending_rescan, &event_tx);
                        return;
                    }
                    if pending.len() > prev_len || (pending_rescan && !prev_rescan) {
                        deadline = Instant::now() + debounce;
                    }
                }
                () = sleep_until(effective_deadline) => {
                    let (rescan, _) = queue.drain_into(&mut pending);
                    pending_rescan |= rescan;
                    flush_pending(&bot_id, &mut pending, &mut pending_rescan, &event_tx);
                    break;
                }
            }
        }
    }
}

fn flush_pending(
    bot_id: &str,
    pending: &mut BTreeSet<String>,
    pending_rescan: &mut bool,
    event_tx: &broadcast::Sender<BotHostEvent>,
) {
    let had_rescan = std::mem::take(pending_rescan);
    for relative_path in std::mem::take(pending) {
        let _ = event_tx.send(BotHostEvent::BotHomeFileChanged {
            bot_id: bot_id.to_string(),
            relative_path,
        });
    }
    if had_rescan {
        let _ = event_tx.send(BotHostEvent::BotHomeFileChanged {
            bot_id: bot_id.to_string(),
            relative_path: ".".to_string(),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use api_types::bot_v2::BotHostEvent;
    use tempfile::TempDir;
    use tokio::sync::broadcast;

    use super::*;

    fn has_shared_watcher_for(parent: &Path) -> bool {
        let canonical = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        let registry = SHARED_PARENT_WATCHERS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        registry.contains_key(&canonical)
    }

    fn route_count_for(parent: &Path) -> usize {
        let canonical = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        let registry = SHARED_PARENT_WATCHERS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        registry
            .get(&canonical)
            .map(|w| {
                w.routes
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .values()
                    .map(Vec::len)
                    .sum()
            })
            .unwrap_or(0)
    }

    #[tokio::test]
    async fn multiple_bots_share_single_parent_watcher_and_route_by_subdir() {
        let td = TempDir::new().expect("tempdir");
        let bots_dir = td.path().join("bots");
        let bot_a_dir = bots_dir.join("bot-a");
        let bot_b_dir = bots_dir.join("bot-b");
        let bot_c_dir = bots_dir.join("bot-c");
        fs::create_dir_all(bot_a_dir.join(".dimo")).expect("mkdir a");
        fs::create_dir_all(&bot_b_dir).expect("mkdir b");
        fs::create_dir_all(&bot_c_dir).expect("mkdir c");

        let (tx, mut rx) = broadcast::channel(128);
        let debounce = Duration::from_millis(60);

        let w_a = BotHomeWatcher::watch_with_debounce("bot-a", &bot_a_dir, debounce, tx.clone())
            .expect("watch bot-a");
        let w_b = BotHomeWatcher::watch_with_debounce("bot-b", &bot_b_dir, debounce, tx.clone())
            .expect("watch bot-b");
        let w_c = BotHomeWatcher::watch_with_debounce("bot-c", &bot_c_dir, debounce, tx.clone())
            .expect("watch bot-c");

        assert!(has_shared_watcher_for(&bots_dir));
        assert_eq!(route_count_for(&bots_dir), 3);
        assert!(Arc::ptr_eq(&w_a.shared_watcher, &w_b.shared_watcher));
        assert!(Arc::ptr_eq(&w_b.shared_watcher, &w_c.shared_watcher));

        // Ignored internal runtime file in bot-a must NOT emit.
        fs::write(bot_a_dir.join(".dimo/runtime.json"), "{}").expect("write ignored");
        // Real edits in bot-a and bot-c must route strictly to their own bot_id.
        fs::write(bot_a_dir.join("SOUL.md"), "alpha").expect("write a");
        fs::write(bot_c_dir.join("MEMORY.md"), "gamma").expect("write c");

        let mut seen = BTreeSet::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        while seen.len() < 2 && tokio::time::Instant::now() < deadline {
            if let Ok(Ok(BotHostEvent::BotHomeFileChanged {
                bot_id,
                relative_path,
            })) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await
            {
                assert_ne!(bot_id, "bot-b", "bot-b must not receive sibling events");
                assert!(
                    !relative_path.contains(".dimo"),
                    "ignored path leaked: {relative_path}"
                );
                seen.insert((bot_id, relative_path));
            }
        }

        assert!(
            seen.contains(&("bot-a".to_string(), "SOUL.md".to_string())),
            "expected bot-a/SOUL.md, got {seen:?}"
        );
        assert!(
            seen.contains(&("bot-c".to_string(), "MEMORY.md".to_string())),
            "expected bot-c/MEMORY.md, got {seen:?}"
        );

        drop(w_a);
        assert_eq!(route_count_for(&bots_dir), 2);
        assert!(has_shared_watcher_for(&bots_dir));

        drop(w_b);
        drop(w_c);
        assert!(
            !has_shared_watcher_for(&bots_dir),
            "shared watcher must be removed once last bot watcher is dropped"
        );
    }

    #[tokio::test]
    async fn rescan_overflow_signal_emits_bot_home_change_notification_even_with_empty_path_queue()
    {
        let (tx, mut rx) = broadcast::channel(16);
        let queue = Arc::new(BotDirtyQueue::new());
        let handle = tokio::spawn(run_debounce_loop(
            "bot-overflow".to_string(),
            Duration::from_millis(25),
            Arc::clone(&queue),
            tx,
        ));

        // Simulate `event.need_rescan()` (`ERROR_NOTIFY_ENUM_DIR`) with zero specific paths queued.
        queue.mark_needs_rescan();

        let event = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("rescan overflow must emit a change notification promptly")
            .expect("broadcast recv");
        assert_eq!(
            event,
            BotHostEvent::BotHomeFileChanged {
                bot_id: "bot-overflow".to_string(),
                relative_path: ".".to_string(),
            }
        );

        queue.close();
        let _ = handle.await;
    }
}
