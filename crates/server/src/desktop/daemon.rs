//! Persistent kept-agent daemon lifecycle for `dimo-server --desktop`.
//!
//! When Electron closes while agent turns or background async tasks are still running,
//! it calls `POST /api/v1/desktop/detach`. `dimo-server` stays alive (suppressing the
//! parent-exit and stdin-EOF watchdogs) and keeps its `desktop-daemon.json` lockfile
//! intact so the next Electron launch can hot-reattach via `POST /api/v1/desktop/attach`
//! without interrupting in-flight turns. Once detached work settles and remains idle for
//! the grace period without Electron reattaching, an idle reaper cleanly shuts the daemon
//! down and removes the lockfile.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use agents::{ActiveWorkSummary, AgentRuntime};
use serde::{Deserialize, Serialize};
use tokio::{sync::Notify, task::AbortHandle};

pub const DESKTOP_DAEMON_LOCKFILE_NAME: &str = "desktop-daemon.json";
const DEFAULT_DETACHED_IDLE_GRACE_SECS: u64 = 60;
const IDLE_REAPER_POLL_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopDaemonRecord {
    pub pid: u32,
    pub port: u16,
    pub listen_addr: String,
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incarnation: Option<String>,
    #[serde(default)]
    pub dual_mode: bool,
    pub app_version: String,
    pub data_dir: String,
    pub protocol_version: String,
    pub started_at: String,
}

pub fn daemon_lockfile_path(data_dir: &Path) -> PathBuf {
    data_dir.join(DESKTOP_DAEMON_LOCKFILE_NAME)
}

/// Atomically writes `desktop-daemon.json` with owner-only permissions on Unix.
pub fn write_daemon_record(data_dir: &Path, record: &DesktopDaemonRecord) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(data_dir)?;
    let path = daemon_lockfile_path(data_dir);
    let tmp_path = data_dir.join(format!(
        ".{DESKTOP_DAEMON_LOCKFILE_NAME}.{}.tmp",
        std::process::id()
    ));
    let body = serde_json::to_vec_pretty(record)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;

    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp_path)?;
        file.write_all(&body)?;
        file.sync_all()?;
    }

    #[cfg(not(unix))]
    {
        std::fs::write(&tmp_path, &body)?;
    }

    if let Err(err) = std::fs::rename(&tmp_path, &path) {
        let _ = std::fs::remove_file(&path);
        std::fs::rename(&tmp_path, &path).map_err(|_| err)?;
    }
    Ok(path)
}

pub fn read_daemon_record(data_dir: &Path) -> Option<DesktopDaemonRecord> {
    let bytes = std::fs::read(daemon_lockfile_path(data_dir)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Removes `desktop-daemon.json` only if it still belongs to `expected_pid`
/// (preventing a stale exiting process from deleting a newer daemon's lockfile).
pub fn remove_daemon_record_if_owned(data_dir: &Path, expected_pid: u32) {
    let path = daemon_lockfile_path(data_dir);
    if let Ok(bytes) = std::fs::read(&path)
        && let Ok(record) = serde_json::from_slice::<DesktopDaemonRecord>(&bytes)
        && record.pid != expected_pid
    {
        return;
    }
    let _ = std::fs::remove_file(path);
}

/// RAII guard that removes `desktop-daemon.json` when the owning `dimo-server` exits.
pub struct DaemonLockfileGuard {
    data_dir: PathBuf,
    pid: u32,
}

impl DaemonLockfileGuard {
    pub fn arm(data_dir: PathBuf, record: &DesktopDaemonRecord) -> std::io::Result<Self> {
        write_daemon_record(&data_dir, record)?;
        Ok(Self {
            data_dir,
            pid: record.pid,
        })
    }
}

impl Drop for DaemonLockfileGuard {
    fn drop(&mut self) {
        remove_daemon_record_if_owned(&self.data_dir, self.pid);
    }
}

pub fn detached_idle_grace() -> Duration {
    let secs = std::env::var("DIMO_DAEMON_IDLE_GRACE_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_DETACHED_IDLE_GRACE_SECS);
    Duration::from_secs(secs)
}

#[derive(Clone)]
pub struct DesktopDaemonState {
    detached: Arc<AtomicBool>,
    agent_runtime: Arc<AgentRuntime>,
    shutdown: Arc<Notify>,
    idle_reaper: Arc<Mutex<Option<AbortHandle>>>,
}

impl DesktopDaemonState {
    pub fn new(
        detached: Arc<AtomicBool>,
        agent_runtime: Arc<AgentRuntime>,
        shutdown: Arc<Notify>,
    ) -> Self {
        Self {
            detached,
            agent_runtime,
            shutdown,
            idle_reaper: Arc::new(Mutex::new(None)),
        }
    }

    pub fn is_detached(&self) -> bool {
        self.detached.load(Ordering::SeqCst)
    }

    pub fn detached_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.detached)
    }

    pub async fn active_work(&self) -> ActiveWorkSummary {
        self.agent_runtime.active_work_summary().await
    }

    /// Marks the server as detached from Electron and starts a background idle
    /// reaper that shuts the daemon down once active work has settled for `grace`.
    pub fn enter_detached_mode(&self, grace: Duration) {
        self.detached.store(true, Ordering::SeqCst);
        self.cancel_idle_reaper();

        let detached = Arc::clone(&self.detached);
        let agent_runtime = Arc::clone(&self.agent_runtime);
        let shutdown = Arc::clone(&self.shutdown);
        let handle = tokio::spawn(async move {
            let mut idle_since: Option<tokio::time::Instant> = None;
            loop {
                tokio::time::sleep(IDLE_REAPER_POLL_INTERVAL).await;
                if !detached.load(Ordering::SeqCst) {
                    return;
                }
                let work = agent_runtime.active_work_summary().await;
                if work.has_active_work() {
                    idle_since = None;
                    continue;
                }
                let since = *idle_since.get_or_insert_with(tokio::time::Instant::now);
                if since.elapsed() >= grace {
                    tracing::info!(
                        grace_secs = grace.as_secs(),
                        "detached dimo-server idle grace elapsed with no active work; shutting down"
                    );
                    shutdown.notify_waiters();
                    shutdown.notify_one();
                    return;
                }
            }
        });
        if let Ok(mut guard) = self.idle_reaper.lock() {
            *guard = Some(handle.abort_handle());
        }
    }

    /// Reattaches Electron to this daemon, clearing detached mode and stopping the idle reaper.
    pub fn attach_client(&self, new_parent_pid: Option<u32>) {
        self.detached.store(false, Ordering::SeqCst);
        self.cancel_idle_reaper();

        if let Some(pid) = new_parent_pid
            && pid > 0
            && pid != std::process::id()
        {
            let detached = Arc::clone(&self.detached);
            let shutdown = Arc::clone(&self.shutdown);
            let _ = std::thread::Builder::new()
                .name(format!("dimo-parent-watchdog-{pid}"))
                .spawn(move || {
                    utils::parent_watch::wait_for_parent_exit(pid);
                    if detached.load(Ordering::SeqCst) {
                        tracing::info!(
                            parent_pid = pid,
                            "reattached Electron parent exited while detached; keeping dimo-server alive"
                        );
                        return;
                    }
                    tracing::info!(
                        parent_pid = pid,
                        "reattached Electron parent exited unexpectedly; shutting down"
                    );
                    shutdown.notify_waiters();
                    shutdown.notify_one();
                });
        }
    }

    fn cancel_idle_reaper(&self) {
        if let Ok(mut guard) = self.idle_reaper.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_record_round_trips_and_respects_pid_ownership_on_remove() {
        let dir = tempfile::tempdir().expect("tempdir");
        let rec = DesktopDaemonRecord {
            pid: 4242,
            port: 39123,
            listen_addr: "127.0.0.1:39123".to_string(),
            token: "secret-token-123".to_string(),
            tls_fingerprint: Some("sha256:abc".to_string()),
            incarnation: Some("inc-1".to_string()),
            dual_mode: true,
            app_version: "1.2.3".to_string(),
            data_dir: dir.path().to_string_lossy().into_owned(),
            protocol_version: "v1".to_string(),
            started_at: "2026-01-01T00:00:00Z".to_string(),
        };
        write_daemon_record(dir.path(), &rec).expect("write daemon record");
        let loaded = read_daemon_record(dir.path()).expect("read daemon record");
        assert_eq!(loaded, rec);

        // Wrong PID must NOT delete another daemon's lockfile.
        remove_daemon_record_if_owned(dir.path(), 9999);
        assert!(read_daemon_record(dir.path()).is_some());

        // Matching PID removes lockfile cleanly.
        remove_daemon_record_if_owned(dir.path(), 4242);
        assert!(read_daemon_record(dir.path()).is_none());
    }

    #[tokio::test]
    async fn detached_mode_toggles_and_reattaches_cleanly() {
        let detached = Arc::new(AtomicBool::new(false));
        let runtime = Arc::new(AgentRuntime::default());
        let shutdown = Arc::new(Notify::new());
        let daemon = DesktopDaemonState::new(Arc::clone(&detached), runtime, Arc::clone(&shutdown));

        assert!(!daemon.is_detached());
        daemon.enter_detached_mode(Duration::from_secs(300));
        assert!(daemon.is_detached());

        daemon.attach_client(None);
        assert!(!daemon.is_detached());
    }
}
