//! Strictly isolated bounded warm subprocess pool for `ClaudeSidecarClient`.
//!
//! Pool keys strictly include `(provider_instance_id, auth_hash, canonical_cwd, sandbox_hash)`
//! so sessions belonging to different projects, accounts/credentials, environment overrides,
//! MCP server sets, or sandbox/config overrides NEVER share a warm sidecar process.
//!
//! Any sidecar that encounters a protocol error, oversized frame, transport EOF, or timeout
//! is marked poisoned and immediately evicted/killed rather than returned to the pool.

use std::{
    collections::VecDeque,
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{EngineStartSpec, claude::ClaudeSidecarClient};

/// Maximum idle warm Claude sidecar processes retained per pool.
pub const CLAUDE_POOL_DEFAULT_MAX_IDLE: usize = 4;
/// Maximum idle time before a pooled Claude sidecar is swept and terminated.
pub const CLAUDE_POOL_DEFAULT_IDLE_TTL: Duration = Duration::from_secs(10 * 60);

/// Strict isolation key for warm pooled `ClaudeSidecarClient` processes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ClaudePoolKey {
    pub provider_instance_id: Option<String>,
    pub auth_hash: String,
    pub canonical_cwd: PathBuf,
    pub sandbox_hash: String,
}

impl ClaudePoolKey {
    /// Derives a deterministic isolation key from `spec`.
    pub fn from_spec(spec: &EngineStartSpec) -> Self {
        let provider_instance_id = spec
            .provider_instance_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let canonical_cwd = canonicalize_cwd_for_pool(&spec.working_dir);
        let auth_hash = compute_claude_auth_hash(spec);
        let sandbox_hash = compute_claude_sandbox_hash(spec);

        Self {
            provider_instance_id,
            auth_hash,
            canonical_cwd,
            sandbox_hash,
        }
    }
}

fn canonicalize_cwd_for_pool(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    workspace_utils::path::normalize_windows_extended_path_prefix(resolved)
}

fn feed_lp(hasher: &mut Sha256, tag: &str, value: &str) {
    hasher.update(tag.as_bytes());
    hasher.update(b":");
    hasher.update((value.len() as u64).to_le_bytes());
    hasher.update(value.as_bytes());
    hasher.update([0xff]);
}

fn feed_canonical_json(hasher: &mut Sha256, value: &Value) {
    match value {
        Value::Null => hasher.update(b"N"),
        Value::Bool(b) => hasher.update(if *b { b"T" } else { b"F" }),
        Value::Number(n) => feed_lp(hasher, "num", &n.to_string()),
        Value::String(s) => feed_lp(hasher, "str", s),
        Value::Array(items) => {
            hasher.update(b"[");
            hasher.update((items.len() as u64).to_le_bytes());
            for item in items {
                feed_canonical_json(hasher, item);
            }
            hasher.update(b"]");
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            hasher.update(b"{");
            hasher.update((entries.len() as u64).to_le_bytes());
            for (k, v) in entries {
                feed_lp(hasher, "k", k);
                feed_canonical_json(hasher, v);
            }
            hasher.update(b"}");
        }
    }
}

fn finalize_hex(hasher: Sha256) -> String {
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn compute_claude_auth_hash(spec: &EngineStartSpec) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"dimo-claude-pool-auth-v1\0");
    feed_lp(&mut hasher, "auth_fp", &spec.auth_fingerprint());
    feed_lp(
        &mut hasher,
        "isolate_profile",
        if spec.isolate_profile { "1" } else { "0" },
    );

    let mut env_entries: Vec<(&String, &String)> = spec.env.iter().collect();
    env_entries.sort_by(|(a, _), (b, _)| a.cmp(b));
    for (k, v) in env_entries {
        feed_lp(&mut hasher, "env.k", k);
        feed_lp(&mut hasher, "env.v", v);
    }

    let mut scrubbed: Vec<&str> = spec.scrubbed_env_keys.iter().map(String::as_str).collect();
    scrubbed.sort_unstable();
    scrubbed.dedup();
    for key in scrubbed {
        feed_lp(&mut hasher, "scrub", key);
    }

    finalize_hex(hasher)
}

fn compute_claude_sandbox_hash(spec: &EngineStartSpec) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"dimo-claude-pool-sandbox-v1\0");
    feed_lp(
        &mut hasher,
        "model",
        spec.model.as_deref().map(str::trim).unwrap_or(""),
    );
    hasher.update(b"cfg:");
    feed_canonical_json(&mut hasher, &spec.config_overrides);
    hasher.update(b"mcp:");
    feed_canonical_json(&mut hasher, &spec.mcp_servers);

    let mut extra_dirs: Vec<String> = spec
        .additional_directories
        .iter()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| canonicalize_cwd_for_pool(p).to_string_lossy().into_owned())
        .collect();
    extra_dirs.sort();
    extra_dirs.dedup();
    for dir in extra_dirs {
        feed_lp(&mut hasher, "add_dir", &dir);
    }

    finalize_hex(hasher)
}

struct IdleClaudeSidecar {
    key: ClaudePoolKey,
    sidecar: Arc<ClaudeSidecarClient>,
    idle_since: Instant,
}

/// Bounded warm pool of idle `ClaudeSidecarClient` subprocesses keyed by [`ClaudePoolKey`].
pub struct ClaudeSidecarPool {
    max_idle: usize,
    idle_ttl: Duration,
    idle: Mutex<VecDeque<IdleClaudeSidecar>>,
}

impl Default for ClaudeSidecarPool {
    fn default() -> Self {
        Self::new(CLAUDE_POOL_DEFAULT_MAX_IDLE, CLAUDE_POOL_DEFAULT_IDLE_TTL)
    }
}

impl ClaudeSidecarPool {
    pub fn new(max_idle: usize, idle_ttl: Duration) -> Self {
        Self {
            max_idle,
            idle_ttl,
            idle: Mutex::new(VecDeque::new()),
        }
    }

    /// Acquires an alive, unpoisoned warm sidecar matching `key` exclusively,
    /// sweeping expired or dead entries and returning them for async shutdown.
    pub fn acquire_with_evictions(
        &self,
        key: &ClaudePoolKey,
    ) -> (
        Option<Arc<ClaudeSidecarClient>>,
        Vec<Arc<ClaudeSidecarClient>>,
    ) {
        let now = Instant::now();
        let mut evicted = Vec::new();
        let mut matched = None;
        let mut guard = self.idle.lock().unwrap_or_else(|e| e.into_inner());

        let mut kept = VecDeque::with_capacity(guard.len());
        while let Some(entry) = guard.pop_front() {
            let expired = now.saturating_duration_since(entry.idle_since) >= self.idle_ttl;
            if expired || !entry.sidecar.is_reusable_for_pool() {
                evicted.push(entry.sidecar);
                continue;
            }
            if matched.is_none() && &entry.key == key {
                matched = Some(entry.sidecar);
            } else {
                kept.push_back(entry);
            }
        }
        *guard = kept;
        (matched, evicted)
    }

    /// Acquires a warm sidecar matching `key`, shutting down any expired/dead
    /// entries asynchronously.
    pub async fn acquire(&self, key: &ClaudePoolKey) -> Option<Arc<ClaudeSidecarClient>> {
        let (matched, evicted) = self.acquire_with_evictions(key);
        for sidecar in evicted {
            let _ = sidecar.shutdown().await;
        }
        matched
    }

    /// Returns a sidecar to the idle pool if it is healthy and unpoisoned.
    /// Returns any sidecars that must be shut down immediately (either `sidecar`
    /// itself if poisoned/unhealthy/max_idle==0, or expired/LRU-evicted entries).
    pub fn release_with_evictions(
        &self,
        key: ClaudePoolKey,
        sidecar: Arc<ClaudeSidecarClient>,
    ) -> Vec<Arc<ClaudeSidecarClient>> {
        if self.max_idle == 0 || !sidecar.is_reusable_for_pool() {
            return vec![sidecar];
        }

        let now = Instant::now();
        let mut evicted = Vec::new();
        let mut guard = self.idle.lock().unwrap_or_else(|e| e.into_inner());

        let mut kept = VecDeque::with_capacity(guard.len() + 1);
        while let Some(entry) = guard.pop_front() {
            let expired = now.saturating_duration_since(entry.idle_since) >= self.idle_ttl;
            if expired || !entry.sidecar.is_reusable_for_pool() {
                evicted.push(entry.sidecar);
            } else {
                kept.push_back(entry);
            }
        }

        while kept.len() >= self.max_idle {
            if let Some(oldest) = kept.pop_front() {
                evicted.push(oldest.sidecar);
            }
        }

        kept.push_back(IdleClaudeSidecar {
            key,
            sidecar,
            idle_since: now,
        });
        *guard = kept;
        evicted
    }

    /// Returns a sidecar to the pool and shuts down any rejected or evicted sidecars.
    pub async fn release(&self, key: ClaudePoolKey, sidecar: Arc<ClaudeSidecarClient>) {
        let evicted = self.release_with_evictions(key, sidecar);
        for sidecar in evicted {
            let _ = sidecar.shutdown().await;
        }
    }

    /// Drains all idle entries and shuts them down immediately.
    pub async fn invalidate_and_shutdown_all(&self) -> usize {
        let drained: Vec<Arc<ClaudeSidecarClient>> = {
            let mut guard = self.idle.lock().unwrap_or_else(|e| e.into_inner());
            guard.drain(..).map(|entry| entry.sidecar).collect()
        };
        let count = drained.len();
        for sidecar in drained {
            let _ = sidecar.shutdown().await;
        }
        count
    }

    pub fn max_idle(&self) -> usize {
        self.max_idle
    }

    pub fn idle_len(&self) -> usize {
        self.idle.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

pub(crate) fn global_claude_sidecar_pool() -> &'static Arc<ClaudeSidecarPool> {
    static POOL: OnceLock<Arc<ClaudeSidecarPool>> = OnceLock::new();
    POOL.get_or_init(|| Arc::new(ClaudeSidecarPool::default()))
}

/// Evicts and terminates all idle warm Claude sidecar processes.
pub async fn invalidate_claude_sidecar_pool() -> usize {
    global_claude_sidecar_pool()
        .invalidate_and_shutdown_all()
        .await
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use uuid::Uuid;

    use super::*;
    use crate::engine::{EngineAuth, EngineError};

    fn make_spec(
        instance: Option<&str>,
        api_key: &str,
        cwd: &Path,
        sandbox_mode: &str,
    ) -> EngineStartSpec {
        let mut env = HashMap::new();
        env.insert("ANTHROPIC_API_KEY".to_string(), api_key.to_string());
        EngineStartSpec {
            workspace_id: Uuid::new_v4(),
            working_dir: cwd.to_path_buf(),
            provider_instance_id: instance.map(str::to_string),
            isolate_profile: true,
            auth: EngineAuth::ApiKey {
                api_key: api_key.to_string(),
                base_url: None,
            },
            model: Some("claude-sonnet-4-5".to_string()),
            config_overrides: json!({ "sandboxMode": sandbox_mode }),
            env,
            ..Default::default()
        }
    }

    fn spawn_mock_sidecar() -> (Arc<ClaudeSidecarClient>, tokio::task::JoinHandle<()>) {
        let (mut peer_out, client_in) = tokio::io::duplex(4096);
        let (client_out, peer_in) = tokio::io::duplex(4096);
        let peer = tokio::spawn(async move {
            let mut reader = BufReader::new(peer_in);
            let mut line = String::new();
            while let Ok(n) = reader.read_line(&mut line).await {
                if n == 0 {
                    break;
                }
                if let Ok(req) = serde_json::from_str::<Value>(line.trim())
                    && let Some(id) = req.get("id")
                {
                    let reply = json!({ "jsonrpc": "2.0", "id": id, "result": { "ok": true } });
                    let encoded = format!("{}\n", serde_json::to_string(&reply).unwrap());
                    if peer_out.write_all(encoded.as_bytes()).await.is_err() {
                        break;
                    }
                    let _ = peer_out.flush().await;
                }
                line.clear();
            }
        });
        let client = ClaudeSidecarClient::connect_over_io(client_in, client_out, None, true);
        (client, peer)
    }

    #[tokio::test]
    async fn claude_pool_isolates_provider_auth_cwd_and_sandbox_and_reuses_matching_key() {
        let dir_a = tempfile::tempdir().expect("dir_a");
        let dir_b = tempfile::tempdir().expect("dir_b");

        let base_spec = make_spec(Some("inst-a"), "sk-key-1", dir_a.path(), "workspace-write");
        let same_spec = make_spec(Some("inst-a"), "sk-key-1", dir_a.path(), "workspace-write");
        let diff_instance = make_spec(Some("inst-b"), "sk-key-1", dir_a.path(), "workspace-write");
        let diff_auth = make_spec(Some("inst-a"), "sk-key-2", dir_a.path(), "workspace-write");
        let diff_cwd = make_spec(Some("inst-a"), "sk-key-1", dir_b.path(), "workspace-write");
        let diff_sandbox = make_spec(Some("inst-a"), "sk-key-1", dir_a.path(), "read-only");

        let base_key = ClaudePoolKey::from_spec(&base_spec);
        let same_key = ClaudePoolKey::from_spec(&same_spec);
        assert_eq!(base_key, same_key);
        assert_ne!(base_key, ClaudePoolKey::from_spec(&diff_instance));
        assert_ne!(base_key, ClaudePoolKey::from_spec(&diff_auth));
        assert_ne!(base_key, ClaudePoolKey::from_spec(&diff_cwd));
        assert_ne!(base_key, ClaudePoolKey::from_spec(&diff_sandbox));

        let pool = ClaudeSidecarPool::new(4, Duration::from_secs(600));
        let (sidecar, peer) = spawn_mock_sidecar();
        pool.release(base_key.clone(), Arc::clone(&sidecar)).await;
        assert_eq!(pool.idle_len(), 1);

        // None of the mismatched isolation dimensions may ever acquire this pooled process.
        for mismatched in [&diff_instance, &diff_auth, &diff_cwd, &diff_sandbox] {
            let key = ClaudePoolKey::from_spec(mismatched);
            assert!(
                pool.acquire(&key).await.is_none(),
                "mismatched pool key must never share a pooled Claude sidecar"
            );
        }
        assert_eq!(pool.idle_len(), 1);

        // Matching key reuses the exact same Arc<ClaudeSidecarClient> cleanly.
        let reused = pool
            .acquire(&same_key)
            .await
            .expect("matching key must reuse pooled sidecar");
        assert!(Arc::ptr_eq(&reused, &sidecar));
        assert_eq!(pool.idle_len(), 0);

        let _ = reused.shutdown().await;
        peer.abort();
    }

    #[tokio::test]
    async fn claude_pool_enforces_max_idle_cap_and_kills_evicted_sidecar() {
        let dir = tempfile::tempdir().expect("dir");
        let pool = ClaudeSidecarPool::new(2, Duration::from_secs(600));

        let (s1, p1) = spawn_mock_sidecar();
        let (s2, p2) = spawn_mock_sidecar();
        let (s3, p3) = spawn_mock_sidecar();

        let k1 = ClaudePoolKey::from_spec(&make_spec(Some("i1"), "k1", dir.path(), "rw"));
        let k2 = ClaudePoolKey::from_spec(&make_spec(Some("i2"), "k2", dir.path(), "rw"));
        let k3 = ClaudePoolKey::from_spec(&make_spec(Some("i3"), "k3", dir.path(), "rw"));

        pool.release(k1.clone(), Arc::clone(&s1)).await;
        pool.release(k2.clone(), Arc::clone(&s2)).await;
        pool.release(k3.clone(), Arc::clone(&s3)).await;

        assert_eq!(pool.idle_len(), 2);
        assert!(
            !s1.is_alive(),
            "oldest idle sidecar evicted by max_idle cap must be shut down immediately"
        );
        assert!(s2.is_alive());
        assert!(s3.is_alive());

        let evicted = pool.invalidate_and_shutdown_all().await;
        assert_eq!(evicted, 2);
        assert!(!s2.is_alive());
        assert!(!s3.is_alive());
        for p in [p1, p2, p3] {
            p.abort();
        }
    }

    #[tokio::test]
    async fn claude_sidecar_timeout_poisons_kills_and_blocks_pool_reuse() {
        let (_peer_out, client_in) = tokio::io::duplex(1024);
        let (client_out, mut peer_in) = tokio::io::duplex(4096);
        let drain = tokio::spawn(async move {
            let mut buf = [0u8; 256];
            while let Ok(n) = tokio::io::AsyncReadExt::read(&mut peer_in, &mut buf).await {
                if n == 0 {
                    break;
                }
            }
        });

        let sidecar = ClaudeSidecarClient::connect_over_io(client_in, client_out, None, true);
        let err = sidecar
            .request_with_timeout("prompt/send", json!({}), Duration::from_millis(80))
            .await
            .expect_err("hung sidecar request must time out");
        assert!(matches!(err, EngineError::Timeout { .. }));
        assert!(sidecar.is_poisoned());
        assert!(!sidecar.is_alive());
        assert!(!sidecar.is_reusable_for_pool());

        let dir = tempfile::tempdir().expect("dir");
        let key = ClaudePoolKey::from_spec(&make_spec(Some("i1"), "k1", dir.path(), "rw"));
        let pool = ClaudeSidecarPool::new(4, Duration::from_secs(600));
        pool.release(key, Arc::clone(&sidecar)).await;
        assert_eq!(
            pool.idle_len(),
            0,
            "poisoned sidecar must never be accepted back into the warm pool"
        );
        drain.abort();
    }

    #[tokio::test]
    async fn claude_sidecar_rejects_oversized_stdout_line_without_oom() {
        let (mut peer_out, client_in) = tokio::io::duplex(64 * 1024);
        let (client_out, peer_in) = tokio::io::duplex(64 * 1024);

        let sidecar = ClaudeSidecarClient::connect_over_io(client_in, client_out, None, true);
        let peer = tokio::spawn(async move {
            let mut reader = BufReader::new(peer_in);
            let mut line = String::new();
            let _ = reader.read_line(&mut line).await;

            // Flood >16 MiB without any newline.
            let chunk = vec![b'X'; 64 * 1024];
            let chunks = (workspace_utils::jsonrpc_stdio::DEFAULT_MAX_LINE_BYTES / chunk.len()) + 3;
            for _ in 0..chunks {
                if peer_out.write_all(&chunk).await.is_err() {
                    break;
                }
            }
        });

        let err = sidecar
            .request_with_timeout("models/list", json!({}), Duration::from_secs(5))
            .await
            .expect_err("oversized stdout line must terminate request cleanly");
        assert!(
            matches!(err, EngineError::Transport(ref msg) if msg.contains("exceeded maximum allowed size")),
            "unexpected error: {err:?}"
        );
        assert!(sidecar.is_poisoned());
        assert!(!sidecar.is_alive());
        let _ = peer.await;
    }

    #[tokio::test]
    async fn claude_pool_rejects_active_turn_sidecar_and_resets_idle_sidecar_before_reuse() {
        use std::sync::{Arc as StdArc, Mutex as StdMutex};

        use crate::engine::{ClaudeNativeDriver, NativeEngineDriver};

        let dir = tempfile::tempdir().expect("dir");
        let spec = make_spec(
            Some("inst-reset"),
            "sk-key-reset",
            dir.path(),
            "workspace-write",
        );
        let pool = Arc::new(ClaudeSidecarPool::new(4, Duration::from_secs(600)));
        let driver = ClaudeNativeDriver::with_pool(Arc::clone(&pool));

        // 1. A sidecar with an active turn MUST NOT be reusable and MUST be killed on shutdown.
        let (busy_sidecar, busy_peer) = spawn_mock_sidecar();
        busy_sidecar.note_turn_started("prompt-busy-1");
        assert!(busy_sidecar.has_active_turns());
        assert!(
            !busy_sidecar.is_reusable_for_pool(),
            "sidecar with an active turn must never be reusable for pool"
        );
        let busy_handle =
            driver.bind_existing_sidecar(spec.clone(), Arc::clone(&busy_sidecar), None);
        driver.shutdown(busy_handle).await.expect("shutdown busy");
        assert_eq!(
            pool.idle_len(),
            0,
            "busy sidecar must NEVER be returned to ClaudeSidecarPool"
        );
        assert!(
            !busy_sidecar.is_alive(),
            "busy sidecar must be terminated immediately on shutdown"
        );
        busy_peer.abort();

        // 2. An idle sidecar MUST call `session/reset` before pooling, clear Rust caches,
        //    and re-call `initialize` when re-acquired via `ClaudeNativeDriver::start()`.
        let methods_seen: StdArc<StdMutex<Vec<String>>> = StdArc::new(StdMutex::new(Vec::new()));
        let methods_for_peer = StdArc::clone(&methods_seen);
        let (mut peer_out, client_in) = tokio::io::duplex(8192);
        let (client_out, peer_in) = tokio::io::duplex(8192);
        let peer = tokio::spawn(async move {
            let mut reader = BufReader::new(peer_in);
            let mut line = String::new();
            while let Ok(n) = reader.read_line(&mut line).await {
                if n == 0 {
                    break;
                }
                if let Ok(req) = serde_json::from_str::<Value>(line.trim()) {
                    if let Some(method) = req.get("method").and_then(Value::as_str) {
                        methods_for_peer
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(method.to_string());
                    }
                    if let Some(id) = req.get("id") {
                        let reply = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "ok": true,
                                "reset": true,
                                "officialAnthropicSession": true,
                                "models": [],
                                "modelsProbeSkipped": true,
                            }
                        });
                        let encoded = format!("{}\n", serde_json::to_string(&reply).unwrap());
                        if peer_out.write_all(encoded.as_bytes()).await.is_err() {
                            break;
                        }
                        let _ = peer_out.flush().await;
                    }
                }
                line.clear();
            }
        });

        let clean_sidecar = ClaudeSidecarClient::connect_over_io(client_in, client_out, None, true);
        let handle = driver.bind_existing_sidecar(spec.clone(), Arc::clone(&clean_sidecar), None);
        driver
            .shutdown(handle)
            .await
            .expect("shutdown idle sidecar");

        assert_eq!(
            pool.idle_len(),
            1,
            "reset idle sidecar should enter warm pool"
        );
        assert!(clean_sidecar.is_alive());
        assert!(clean_sidecar.latest_cache_status().is_none());
        assert!(clean_sidecar.latest_rate_limits().is_none());
        {
            let seen = methods_seen.lock().unwrap_or_else(|e| e.into_inner());
            assert!(
                seen.iter().any(|m| m == "session/reset"),
                "shutdown must invoke session/reset before pooling; saw {seen:?}"
            );
        }

        // Re-acquiring via `driver.start(spec)` must re-invoke `initialize` on the pooled sidecar!
        let reacquired = driver
            .start(spec)
            .await
            .expect("start reuses pooled sidecar");
        assert_eq!(pool.idle_len(), 0);
        {
            let seen = methods_seen.lock().unwrap_or_else(|e| e.into_inner());
            assert!(
                seen.iter().any(|m| m == "initialize"),
                "re-acquired pooled sidecar must re-apply initialize; saw {seen:?}"
            );
        }
        let _ = driver.shutdown(reacquired).await;
        let _ = pool.invalidate_and_shutdown_all().await;
        peer.abort();
    }
}
