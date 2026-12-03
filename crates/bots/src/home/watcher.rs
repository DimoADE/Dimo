//! Debounced filesystem watcher for `Bot Home` directories (ADR-0093).

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use api_types::bot_v2::BotHostEvent;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::{
    sync::{broadcast, mpsc},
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

/// Watches a `Bot Home` directory recursively with debouncing and emits
/// [`BotHostEvent::BotHomeFileChanged`] events while ignoring `.dimo/` and `.tmp.*` files.
pub struct BotHomeWatcher {
    bot_id: String,
    root_dir: PathBuf,
    _watcher: RecommendedWatcher,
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

        let (raw_tx, raw_rx) = mpsc::unbounded_channel::<String>();

        let cb_canonical = canonical_root.clone();
        let cb_raw = raw_root.clone();
        let cb_bot_id = bot_id.clone();

        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let event = match res {
                Ok(event) => event,
                Err(err) => {
                    warn!(bot_id = %cb_bot_id, error = %err, "bot home watcher error");
                    return;
                }
            };

            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }

            let is_modify = matches!(event.kind, EventKind::Modify(_));
            for path in &event.paths {
                if is_modify && path.is_dir() {
                    continue;
                }
                if let Some(rel) = relative_watch_path(&cb_canonical, &cb_raw, path)
                    && !is_ignored_watch_path(&rel)
                {
                    let _ = raw_tx.send(rel);
                }
            }
        })
        .map_err(|err| {
            BotError::Internal(anyhow::anyhow!("failed to initialize watcher: {err}"))
        })?;

        watcher
            .watch(&canonical_root, RecursiveMode::Recursive)
            .map_err(|err| {
                BotError::Internal(anyhow::anyhow!(
                    "failed to watch bot home `{}`: {err}",
                    canonical_root.display()
                ))
            })?;

        let task_bot_id = bot_id.clone();
        let debounce_task =
            tokio::spawn(run_debounce_loop(task_bot_id, debounce, raw_rx, event_tx));

        Ok(Self {
            bot_id,
            root_dir: canonical_root,
            _watcher: watcher,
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
        self.debounce_task.abort();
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
    mut rx: mpsc::UnboundedReceiver<String>,
    event_tx: broadcast::Sender<BotHostEvent>,
) {
    let max_batch_wait = debounce.saturating_mul(4).max(Duration::from_millis(50));
    let mut pending = BTreeSet::new();

    loop {
        let Some(first) = rx.recv().await else {
            break;
        };
        pending.insert(first);

        let batch_start = Instant::now();
        let mut deadline = Instant::now() + debounce;

        loop {
            let max_deadline = batch_start + max_batch_wait;
            let effective_deadline = deadline.min(max_deadline);

            tokio::select! {
                maybe_path = rx.recv() => {
                    match maybe_path {
                        Some(path) => {
                            pending.insert(path);
                            deadline = Instant::now() + debounce;
                        }
                        None => {
                            flush_pending(&bot_id, &mut pending, &event_tx);
                            return;
                        }
                    }
                }
                () = sleep_until(effective_deadline) => {
                    flush_pending(&bot_id, &mut pending, &event_tx);
                    break;
                }
            }
        }
    }
}

fn flush_pending(
    bot_id: &str,
    pending: &mut BTreeSet<String>,
    event_tx: &broadcast::Sender<BotHostEvent>,
) {
    for relative_path in std::mem::take(pending) {
        let _ = event_tx.send(BotHostEvent::BotHomeFileChanged {
            bot_id: bot_id.to_string(),
            relative_path,
        });
    }
}
