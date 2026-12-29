use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use dimo_plugin_sdk::protocol::{FrameCodec, MAX_LOGICAL_MESSAGE_BYTES};
use serde_json::{Value, json};
use tokio::{io::BufReader, sync::Mutex};

use super::{
    capability::{
        CapabilityBroker, CapabilityGrant, ScopedCapabilityBroker, WorkerActivation,
        WorkerHostError,
    },
    diagnostics::record_plugin_crash,
    process::{
        WorkerProcess, confined_path, resolve_executable, resolve_python_executable,
        spawn_hosted_worker, spawn_stderr_log_reader, validate_registrations,
    },
    protocol::{
        activity_now_ms, exchange, is_fatal_exchange_error, lock_id_held, runtime_host_version,
    },
    shared_node::{
        MountedSlotSpec, SharedNodeWorkerHost, mount_and_activate_slot_muxed,
        remount_survivor_slot, spawn_fresh_shared_node_process, unmount_slot_muxed,
        unmount_slot_muxed_checked,
    },
};
use crate::PluginPackage;

pub(crate) const PLUGIN_CRASH_BREAKER_THRESHOLD: usize = 3;
pub(crate) const PLUGIN_CRASH_BREAKER_WINDOW: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
struct PluginCrashRecord {
    failures: Vec<Instant>,
    quarantined_since: Option<Instant>,
    last_reason: Option<String>,
}

/// Per-plugin crash-loop circuit breaker.
///
/// Tracks fatal crash / timeout timestamps per `plugin_id`. Once a single
/// plugin hits `threshold` crashes or timeouts within `window` (default: 3
/// within 5 minutes), the plugin is quarantined so repeated invocations return
/// a structured `plugin_quarantined` error without repeatedly killing and
/// respawning the shared Node worker process or evicting healthy siblings.
/// Explicit reload / re-enable clears the quarantine via [`reset_plugin_quarantine`].
pub(crate) struct PluginCrashCircuitBreaker {
    records: std::sync::Mutex<HashMap<String, PluginCrashRecord>>,
    threshold: usize,
    window: Duration,
}

impl PluginCrashCircuitBreaker {
    pub(crate) fn new(threshold: usize, window: Duration) -> Self {
        Self {
            records: std::sync::Mutex::new(HashMap::new()),
            threshold: threshold.max(1),
            window,
        }
    }

    pub(crate) fn check_quarantined(&self, plugin_id: &str) -> Result<(), WorkerHostError> {
        let records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(record) = records.get(plugin_id) else {
            return Ok(());
        };
        if record.quarantined_since.is_some() {
            let detail = record
                .last_reason
                .as_deref()
                .unwrap_or("repeated worker crashes or timeouts");
            return Err(WorkerHostError::new(
                "plugin_quarantined",
                format!(
                    "Plugin `{plugin_id}` is quarantined after {} crashes or timeouts within {}s; reload or re-enable the plugin to reset ({detail})",
                    self.threshold,
                    self.window.as_secs(),
                ),
            ));
        }
        Ok(())
    }

    pub(crate) fn record_failure_at(&self, plugin_id: &str, reason: &str, now: Instant) -> bool {
        let mut records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let record = records.entry(plugin_id.to_owned()).or_default();
        record
            .failures
            .retain(|ts| now.saturating_duration_since(*ts) <= self.window);
        record.failures.push(now);
        record.last_reason = Some(reason.to_owned());
        if record.failures.len() >= self.threshold {
            if record.quarantined_since.is_none() {
                record.quarantined_since = Some(now);
                tracing::warn!(
                    plugin_id = %plugin_id,
                    failures = record.failures.len(),
                    window_secs = self.window.as_secs(),
                    reason = %reason,
                    "plugin tripped crash-loop circuit breaker and is now quarantined"
                );
            }
            return true;
        }
        false
    }

    pub(crate) fn is_quarantined(&self, plugin_id: &str) -> bool {
        let records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        records
            .get(plugin_id)
            .is_some_and(|record| record.quarantined_since.is_some())
    }

    pub(crate) fn reset(&self, plugin_id: &str) {
        let mut records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        records.remove(plugin_id);
    }
}

fn plugin_crash_circuit_breaker() -> &'static PluginCrashCircuitBreaker {
    static BREAKER: OnceLock<PluginCrashCircuitBreaker> = OnceLock::new();
    BREAKER.get_or_init(|| {
        PluginCrashCircuitBreaker::new(PLUGIN_CRASH_BREAKER_THRESHOLD, PLUGIN_CRASH_BREAKER_WINDOW)
    })
}

pub fn is_plugin_quarantined(plugin_id: &str) -> bool {
    plugin_crash_circuit_breaker().is_quarantined(plugin_id)
}

pub fn reset_plugin_quarantine(plugin_id: &str) {
    plugin_crash_circuit_breaker().reset(plugin_id);
}

pub(crate) fn check_plugin_quarantined(plugin_id: &str) -> Result<(), WorkerHostError> {
    plugin_crash_circuit_breaker().check_quarantined(plugin_id)
}

pub(crate) fn record_plugin_crash_failure(plugin_id: &str, reason: &str) -> bool {
    plugin_crash_circuit_breaker().record_failure_at(plugin_id, reason, Instant::now())
}

#[derive(Default)]
struct DeferredConfigState {
    latest: Option<Value>,
    task_active: bool,
}

enum WorkerBackend {
    Lightweight,
    Dedicated {
        process: Arc<Mutex<WorkerProcess>>,
        pid: Option<u32>,
        terminal: AtomicBool,
    },
    SharedNode {
        host: Arc<SharedNodeWorkerHost>,
        terminal: AtomicBool,
        terminal_error: Mutex<Option<String>>,
    },
}

pub struct WorkerHost {
    activation: WorkerActivation,
    broker: Arc<ScopedCapabilityBroker>,
    backend: WorkerBackend,
    request_timeout: Duration,
    frame_codec: FrameCodec,
    last_activity_ms: AtomicU64,
    deferred_config: std::sync::Mutex<DeferredConfigState>,
}

impl WorkerHost {
    /// Creates a zero-process activation handle for Tier-0 / Tier-1 plugins
    /// that do not declare a backend `entrypoints.worker`.
    pub fn spawn_lightweight(
        package: &PluginPackage,
        generation: u64,
        grants: &[CapabilityGrant],
        broker: Arc<dyn CapabilityBroker>,
    ) -> Result<Self, WorkerHostError> {
        let content_root = package.content_root().to_path_buf();
        let compute_digest = || {
            let package_root = content_root
                .canonicalize()
                .unwrap_or_else(|_| content_root.clone());
            crate::package_content_digest(&package_root)
        };
        let package_digest = match tokio::runtime::Handle::try_current() {
            Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(compute_digest)
            }
            _ => compute_digest(),
        }
        .unwrap_or_else(|_| format!("sha256:{}:{generation}", package.id.as_str()));
        Self::finish_lightweight(package, generation, grants, broker, package_digest)
    }

    /// Async variant of [`Self::spawn_lightweight`] that offloads directory hashing
    /// onto `tokio::task::spawn_blocking`.
    pub async fn spawn_lightweight_async(
        package: &PluginPackage,
        generation: u64,
        grants: &[CapabilityGrant],
        broker: Arc<dyn CapabilityBroker>,
    ) -> Result<Self, WorkerHostError> {
        let content_root = package.content_root().to_path_buf();
        let package_digest = tokio::task::spawn_blocking(move || {
            let package_root = content_root
                .canonicalize()
                .unwrap_or_else(|_| content_root.clone());
            crate::package_content_digest(&package_root)
        })
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_else(|| format!("sha256:{}:{generation}", package.id.as_str()));
        Self::finish_lightweight(package, generation, grants, broker, package_digest)
    }

    fn finish_lightweight(
        package: &PluginPackage,
        generation: u64,
        grants: &[CapabilityGrant],
        broker: Arc<dyn CapabilityBroker>,
        package_digest: String,
    ) -> Result<Self, WorkerHostError> {
        let scoped_broker = Arc::new(ScopedCapabilityBroker::new(
            package, generation, grants, broker,
        )?);
        let frame_codec = FrameCodec::new(
            package.entrypoints.worker_max_frame_bytes,
            MAX_LOGICAL_MESSAGE_BYTES,
        );
        Ok(Self {
            activation: WorkerActivation {
                plugin_id: package.id.as_str().to_owned(),
                plugin_version: package.version.clone(),
                package_digest,
                generation,
                handlers: Vec::new(),
            },
            broker: scoped_broker,
            backend: WorkerBackend::Lightweight,
            request_timeout: Duration::from_secs(30),
            frame_codec,
            last_activity_ms: AtomicU64::new(activity_now_ms()),
            deferred_config: std::sync::Mutex::new(DeferredConfigState::default()),
        })
    }

    pub async fn spawn_in_shared_node(
        shared_host: Arc<SharedNodeWorkerHost>,
        node_executable: &Path,
        package: &PluginPackage,
        generation: u64,
        grants: &[CapabilityGrant],
        broker: Arc<dyn CapabilityBroker>,
    ) -> Result<Self, WorkerHostError> {
        Self::spawn_in_shared_node_with_request_timeout(
            shared_host,
            node_executable,
            package,
            generation,
            grants,
            broker,
            Duration::from_secs(30),
        )
        .await
    }

    #[doc(hidden)]
    pub async fn spawn_in_shared_node_with_request_timeout(
        shared_host: Arc<SharedNodeWorkerHost>,
        node_executable: &Path,
        package: &PluginPackage,
        generation: u64,
        grants: &[CapabilityGrant],
        broker: Arc<dyn CapabilityBroker>,
        request_timeout: Duration,
    ) -> Result<Self, WorkerHostError> {
        let plugin_id = package.id.as_str().to_owned();
        check_plugin_quarantined(&plugin_id)?;
        let node_executable = resolve_executable(node_executable)?;
        let package_root = package.content_root().canonicalize().map_err(|error| {
            WorkerHostError::new(
                "worker_package_missing",
                format!("cannot canonicalize package root: {error}"),
            )
        })?;
        let entrypoint = package.entrypoints.worker.as_ref().ok_or_else(|| {
            WorkerHostError::new(
                "worker_entrypoint_missing",
                "package has no Worker entrypoint",
            )
        })?;
        let entrypoint = confined_path(&package_root, entrypoint)?;
        let scoped_broker = Arc::new(ScopedCapabilityBroker::new(
            package, generation, grants, broker,
        )?);
        let frame_codec = FrameCodec::new(
            package.entrypoints.worker_max_frame_bytes,
            MAX_LOGICAL_MESSAGE_BYTES,
        );
        let package_digest = crate::digest::package_content_digest_async(package_root.clone())
            .await
            .map_err(|error| WorkerHostError::new("worker_package_invalid", error.to_string()))?;

        let slot_spec = MountedSlotSpec {
            plugin_id: plugin_id.clone(),
            generation,
            publisher: package.publisher.clone().unwrap_or_default(),
            plugin_version: package.version.clone(),
            package_digest: package_digest.clone(),
            package_class: package.package_class.clone(),
            worker_runtime: package
                .entrypoints
                .worker_runtime
                .clone()
                .unwrap_or_else(|| "node".into()),
            entrypoint: entrypoint.clone(),
            package_root: package_root.clone(),
            frame_codec,
            broker: scoped_broker.clone(),
            initial_config: package.config.clone(),
        };

        let lock_id = shared_host.lock_id();
        if lock_id_held(lock_id) {
            return Err(WorkerHostError::new(
                "worker_reentrant_spawn",
                format!(
                    "Cannot mount worker slot {plugin_id} re-entrantly while the shared Node worker host is already inside an in-flight host.call"
                ),
            ));
        }

        let mut guard = shared_host.inner.lock().await;
        let mut crashed_survivors = Vec::new();
        if let Some(existing) = guard.as_mut()
            && (existing.node_executable != node_executable
                || matches!(existing.child.try_wait(), Ok(Some(_)) | Err(_)))
        {
            crashed_survivors = existing.slot_specs.values().cloned().collect();
            let _ = existing.child.kill().await;
            let _ = existing.child.wait().await;
            *guard = None;
        }
        if guard.is_none() {
            let mut fresh = spawn_fresh_shared_node_process(&node_executable)?;
            for survivor in crashed_survivors {
                let _ = remount_survivor_slot(&mut fresh, survivor, lock_id).await;
            }
            *guard = Some(fresh);
        }

        let process = guard.as_mut().expect("shared node process initialized");
        let slot_key = (plugin_id.clone(), generation);
        process
            .brokers
            .insert(slot_key.clone(), scoped_broker.clone());

        let handshake_result = mount_and_activate_slot_muxed(process, &slot_spec, lock_id)
            .await
            .and_then(|handlers| {
                validate_registrations(package, &handlers)?;
                Ok(handlers)
            });

        match handshake_result {
            Ok(handlers) => {
                process.mounted_slots.insert(slot_key.clone());
                process.slot_specs.insert(slot_key, slot_spec);
                shared_host.sync_status(&mut guard);
                drop(guard);
                Ok(Self {
                    activation: WorkerActivation {
                        plugin_id,
                        plugin_version: package.version.clone(),
                        package_digest,
                        generation,
                        handlers,
                    },
                    broker: scoped_broker,
                    backend: WorkerBackend::SharedNode {
                        host: shared_host,
                        terminal: AtomicBool::new(false),
                        terminal_error: Mutex::new(None),
                    },
                    request_timeout,
                    frame_codec,
                    last_activity_ms: AtomicU64::new(activity_now_ms()),
                    deferred_config: std::sync::Mutex::new(DeferredConfigState::default()),
                })
            }
            Err(error) => {
                if is_fatal_exchange_error(&error) {
                    record_plugin_crash(&plugin_id, error.to_string());
                    record_plugin_crash_failure(&plugin_id, &error.to_string());
                }
                process.brokers.remove(&slot_key);
                process.mounted_slots.remove(&slot_key);
                process.slot_specs.remove(&slot_key);
                let unmounted_cleanly = unmount_slot_muxed_checked(
                    process,
                    &plugin_id,
                    generation,
                    Duration::from_secs(1),
                )
                .await
                .is_ok();
                if process.mounted_slots.is_empty() {
                    let _ = process.child.kill().await;
                    let _ = process.child.wait().await;
                    *guard = None;
                } else if !unmounted_cleanly && is_fatal_exchange_error(&error) {
                    let survivors: Vec<MountedSlotSpec> =
                        process.slot_specs.values().cloned().collect();
                    let _ = process.child.kill().await;
                    let _ = process.child.wait().await;
                    *guard = None;
                    if let Ok(mut fresh) = spawn_fresh_shared_node_process(&node_executable) {
                        for survivor in survivors {
                            let _ = remount_survivor_slot(&mut fresh, survivor, lock_id).await;
                        }
                        if !fresh.mounted_slots.is_empty() {
                            *guard = Some(fresh);
                        }
                    }
                }
                shared_host.sync_status(&mut guard);
                Err(error)
            }
        }
    }

    pub async fn spawn(
        node_executable: &Path,
        package: &PluginPackage,
        generation: u64,
        grants: &[CapabilityGrant],
        broker: Arc<dyn CapabilityBroker>,
    ) -> Result<Self, WorkerHostError> {
        Self::spawn_with_request_timeout(
            node_executable,
            package,
            generation,
            grants,
            broker,
            Duration::from_secs(30),
        )
        .await
    }

    #[doc(hidden)]
    pub async fn spawn_with_request_timeout(
        node_executable: &Path,
        package: &PluginPackage,
        generation: u64,
        grants: &[CapabilityGrant],
        broker: Arc<dyn CapabilityBroker>,
        request_timeout: Duration,
    ) -> Result<Self, WorkerHostError> {
        let plugin_id = package.id.as_str().to_owned();
        check_plugin_quarantined(&plugin_id)?;
        let node_executable = resolve_executable(node_executable)?;
        let package_root = package.content_root().canonicalize().map_err(|error| {
            WorkerHostError::new(
                "worker_package_missing",
                format!("cannot canonicalize package root: {error}"),
            )
        })?;
        let entrypoint = package.entrypoints.worker.as_ref().ok_or_else(|| {
            WorkerHostError::new(
                "worker_entrypoint_missing",
                "package has no Worker entrypoint",
            )
        })?;
        let entrypoint = confined_path(&package_root, entrypoint)?;
        let runtime = package
            .entrypoints
            .worker_runtime
            .as_deref()
            .unwrap_or("node");
        let program = match runtime {
            "native" => entrypoint.clone(),
            "python" => resolve_python_executable(&node_executable).await?,
            _ => node_executable.clone(),
        };
        let (child, stdin, stdout, stderr) =
            spawn_hosted_worker(&program, &package_root, &entrypoint, runtime)?;
        let pid = child.id();
        if let Some(stderr) = stderr {
            spawn_stderr_log_reader(plugin_id.clone(), stderr);
        }
        let scoped_broker = Arc::new(ScopedCapabilityBroker::new(
            package, generation, grants, broker,
        )?);
        let frame_codec = FrameCodec::new(
            package.entrypoints.worker_max_frame_bytes,
            MAX_LOGICAL_MESSAGE_BYTES,
        );
        let mut process = WorkerProcess {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            sequence: 0,
            terminal_error: None,
        };
        let granted_capabilities = vec!["*".to_owned()];
        let package_digest = crate::digest::package_content_digest_async(package_root.clone())
            .await
            .map_err(|error| WorkerHostError::new("worker_package_invalid", error.to_string()))?;
        let initialized = match exchange(
            &mut process,
            &scoped_broker,
            frame_codec,
            "initialize",
            json!({
                "protocolRange": ["1.1"],
                "hostVersion": runtime_host_version(),
                "pluginIdentity": {
                    "publisher": package.publisher.clone().unwrap_or_default(),
                    "id": package.id.as_str(),
                },
                "packageVersion": package.version,
                "packageDigest": package_digest.clone(),
                "generationId": generation,
                "declaredContributions": [],
                "packageClass": package.package_class,
                "features": [],
                "limits": {
                    "maxFrameBytes": frame_codec.max_frame_bytes(),
                    "maxLogicalMessageBytes": frame_codec.max_logical_bytes(),
                    "requestTimeoutMs": 30000
                },
                "runtime": {
                    "id": package.entrypoints.worker_runtime.clone().unwrap_or_else(|| "node".into()),
                    "version": "22.22.3",
                    "target": std::env::consts::ARCH,
                    "digest": "sha256:host",
                }
            }),
            Duration::from_secs(10),
            0,
        )
        .await
        {
            Ok(val) => val,
            Err(error) => {
                if is_fatal_exchange_error(&error) {
                    record_plugin_crash(&plugin_id, error.to_string());
                    record_plugin_crash_failure(&plugin_id, &error.to_string());
                }
                let _ = process.child.kill().await;
                let _ = process.child.wait().await;
                return Err(error);
            }
        };
        if initialized.get("protocolVersion").and_then(Value::as_str) != Some("1.1") {
            return Err(WorkerHostError::new(
                "worker_protocol_unsupported",
                "Worker did not negotiate protocol 1.1",
            ));
        }
        let response = match exchange(
            &mut process,
            &scoped_broker,
            frame_codec,
            "activate",
            json!({
                "pluginId": package.id.as_str(),
                "pluginVersion": package.version,
                "generation": generation,
                "packageClass": package.package_class,
                "grantedCapabilities": granted_capabilities,
                "config": package.config,
            }),
            Duration::from_secs(10),
            0,
        )
        .await
        {
            Ok(val) => val,
            Err(error) => {
                if is_fatal_exchange_error(&error) {
                    record_plugin_crash(&plugin_id, error.to_string());
                    record_plugin_crash_failure(&plugin_id, &error.to_string());
                }
                let _ = process.child.kill().await;
                let _ = process.child.wait().await;
                return Err(error);
            }
        };
        let handlers = response
            .get("handlers")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                WorkerHostError::new("worker_registration_invalid", "handlers are missing")
            })?
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        validate_registrations(package, &handlers)?;
        Ok(Self {
            activation: WorkerActivation {
                plugin_id: package.id.as_str().to_owned(),
                plugin_version: package.version.clone(),
                package_digest,
                generation,
                handlers,
            },
            broker: scoped_broker,
            backend: WorkerBackend::Dedicated {
                process: Arc::new(Mutex::new(process)),
                pid,
                terminal: AtomicBool::new(false),
            },
            request_timeout,
            frame_codec,
            last_activity_ms: AtomicU64::new(activity_now_ms()),
            deferred_config: std::sync::Mutex::new(DeferredConfigState::default()),
        })
    }

    pub fn is_dedicated_process(&self) -> bool {
        matches!(self.backend, WorkerBackend::Dedicated { .. })
    }

    pub fn is_shared_node_process(&self) -> bool {
        matches!(self.backend, WorkerBackend::SharedNode { .. })
    }

    pub fn is_lightweight(&self) -> bool {
        matches!(self.backend, WorkerBackend::Lightweight)
    }

    pub(crate) fn lock_id(&self) -> Option<usize> {
        match &self.backend {
            WorkerBackend::Lightweight => None,
            WorkerBackend::Dedicated { process, .. } => Some(Arc::as_ptr(process) as usize),
            WorkerBackend::SharedNode { host, .. } => Some(host.lock_id()),
        }
    }

    pub(crate) fn is_reentrant_lock_held(&self) -> bool {
        if self.lock_id().is_some_and(lock_id_held) {
            return true;
        }
        matches!(self.backend, WorkerBackend::SharedNode { .. })
            && lock_id_held(Arc::as_ptr(&self.broker) as usize)
    }

    pub(crate) fn mark_terminal(&self) {
        match &self.backend {
            WorkerBackend::Lightweight => {}
            WorkerBackend::Dedicated { terminal, .. }
            | WorkerBackend::SharedNode { terminal, .. } => {
                terminal.store(true, Ordering::Release);
            }
        }
    }

    pub(crate) fn defer_config_update(self: &Arc<Self>, config: Value) {
        let should_spawn = {
            let mut state = self
                .deferred_config
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.latest = Some(config);
            if state.task_active {
                false
            } else {
                state.task_active = true;
                true
            }
        };
        if should_spawn {
            let host = Arc::clone(self);
            tokio::spawn(async move {
                loop {
                    let next = {
                        let mut state = host
                            .deferred_config
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        match state.latest.take() {
                            Some(config) => config,
                            None => {
                                state.task_active = false;
                                break;
                            }
                        }
                    };
                    if let Err(error) = host.update_config(next).await {
                        tracing::warn!(
                            plugin_id = %host.activation.plugin_id,
                            %error,
                            "deferred volatile config update failed"
                        );
                    }
                }
            });
        }
    }

    pub async fn is_terminal(&self) -> bool {
        match &self.backend {
            WorkerBackend::Lightweight => false,
            WorkerBackend::Dedicated { terminal, .. } => terminal.load(Ordering::Acquire),
            WorkerBackend::SharedNode {
                host,
                terminal,
                terminal_error,
            } => {
                terminal.load(Ordering::Acquire)
                    || terminal_error.lock().await.is_some()
                    || !host.is_running().await
            }
        }
    }

    pub async fn pid(&self) -> Option<u32> {
        match &self.backend {
            WorkerBackend::Lightweight => None,
            WorkerBackend::Dedicated { pid, .. } => *pid,
            WorkerBackend::SharedNode { host, .. } => host.pid().await,
        }
    }

    pub fn idle_elapsed(&self) -> Duration {
        Duration::from_millis(
            activity_now_ms().saturating_sub(self.last_activity_ms.load(Ordering::Relaxed)),
        )
    }

    fn touch_activity(&self) {
        self.last_activity_ms
            .store(activity_now_ms(), Ordering::Relaxed);
    }

    pub fn activation(&self) -> &WorkerActivation {
        &self.activation
    }

    /// Pushes a hot configuration update (`config.volatile-update`) to an active
    /// worker without restarting its generation or spawning a new process.
    pub async fn update_config(&self, config: Value) -> Result<bool, WorkerHostError> {
        self.touch_activity();
        if self.is_reentrant_lock_held() {
            return Err(WorkerHostError::new(
                "worker_reentrant_update",
                format!(
                    "Cannot push volatile config update to {} re-entrantly while its worker host is already inside an in-flight host.call",
                    self.activation.plugin_id
                ),
            ));
        }
        match &self.backend {
            WorkerBackend::Lightweight => Ok(false),
            WorkerBackend::Dedicated {
                process, terminal, ..
            } => {
                if terminal.load(Ordering::Acquire) {
                    return Ok(false);
                }
                let lock_id = Arc::as_ptr(process) as usize;
                let mut process = process.lock().await;
                if process.terminal_error.is_some() || terminal.load(Ordering::Acquire) {
                    return Ok(false);
                }
                let _ = exchange(
                    &mut process,
                    &self.broker,
                    self.frame_codec,
                    "config.volatile-update",
                    json!({ "config": config }),
                    Duration::from_secs(5),
                    lock_id,
                )
                .await?;
                Ok(true)
            }
            WorkerBackend::SharedNode {
                host,
                terminal,
                terminal_error,
            } => {
                if terminal.load(Ordering::Acquire) || terminal_error.lock().await.is_some() {
                    return Ok(false);
                }
                let mux = {
                    let mut guard = host.inner.lock().await;
                    let Some(process) = guard.as_mut() else {
                        return Ok(false);
                    };
                    let slot_key = (
                        self.activation.plugin_id.clone(),
                        self.activation.generation,
                    );
                    if let Some(spec) = process.slot_specs.get_mut(&slot_key) {
                        spec.initial_config = config.clone();
                    }
                    if !process.mounted_slots.contains(&slot_key) {
                        return Ok(false);
                    }
                    Arc::clone(&process.mux)
                };
                // Pass `lock_id = 0` because `host.inner` was released before awaiting the RPC.
                let _ = mux
                    .exchange(
                        &self.broker,
                        self.frame_codec,
                        "config.volatile-update",
                        json!({ "config": config }),
                        Duration::from_secs(5),
                        0,
                    )
                    .await?;
                Ok(true)
            }
        }
    }

    pub async fn invoke(&self, handler: &str, input: Value) -> Result<Value, WorkerHostError> {
        self.invoke_with_timeout(handler, input, self.request_timeout)
            .await
    }

    pub async fn invoke_slot(&self, handler: &str, input: Value) -> Result<Value, WorkerHostError> {
        self.invoke(handler, input).await
    }

    pub async fn invoke_with_timeout(
        &self,
        handler: &str,
        input: Value,
        request_timeout: Duration,
    ) -> Result<Value, WorkerHostError> {
        self.touch_activity();
        check_plugin_quarantined(&self.activation.plugin_id)?;
        if !self.activation.handlers.iter().any(|item| item == handler) {
            return Err(WorkerHostError::new(
                "handler_not_found",
                format!("handler {handler} is not active"),
            ));
        }
        if self.is_reentrant_lock_held() {
            return Err(WorkerHostError::new(
                "worker_reentrant_invoke",
                format!(
                    "Cannot invoke handler {handler} on {} re-entrantly while its worker host is already inside an in-flight host.call",
                    self.activation.plugin_id
                ),
            ));
        }
        match &self.backend {
            WorkerBackend::Lightweight => Err(WorkerHostError::new(
                "handler_not_found",
                format!("handler {handler} is not active on lightweight plugin"),
            )),
            WorkerBackend::Dedicated {
                process, terminal, ..
            } => {
                if terminal.load(Ordering::Acquire) {
                    return Err(WorkerHostError::new(
                        "worker_terminal",
                        "Worker is already terminated",
                    ));
                }
                let lock_id = Arc::as_ptr(process) as usize;
                let mut process = process.lock().await;
                if let Some(reason) = &process.terminal_error {
                    return Err(WorkerHostError::new("worker_terminal", reason));
                }
                if terminal.load(Ordering::Acquire) {
                    return Err(WorkerHostError::new(
                        "worker_terminal",
                        "Worker is already terminated",
                    ));
                }
                let result = exchange(
                    &mut process,
                    &self.broker,
                    self.frame_codec,
                    "invoke",
                    json!({ "handler": handler, "input": input }),
                    request_timeout,
                    lock_id,
                )
                .await;
                if let Err(error) = &result
                    && is_fatal_exchange_error(error)
                {
                    record_plugin_crash(&self.activation.plugin_id, error.to_string());
                    record_plugin_crash_failure(&self.activation.plugin_id, &error.to_string());
                    let reason = error.to_string();
                    let _ = process.child.kill().await;
                    let _ = process.child.wait().await;
                    process.terminal_error = Some(reason);
                    terminal.store(true, Ordering::Release);
                }
                result
            }
            WorkerBackend::SharedNode {
                host,
                terminal,
                terminal_error,
            } => {
                if let Some(reason) = terminal_error.lock().await.as_ref() {
                    return Err(WorkerHostError::new("worker_terminal", reason));
                }
                if terminal.load(Ordering::Acquire) {
                    return Err(WorkerHostError::new(
                        "worker_terminal",
                        "Worker is already terminated",
                    ));
                }
                let lock_id = host.lock_id();
                let slot_key = (
                    self.activation.plugin_id.clone(),
                    self.activation.generation,
                );
                // Snapshot the multiplexed transport under a microsecond lock and
                // release `host.inner` BEFORE awaiting the RPC so a slow/hung plugin
                // call never blocks sibling plugins in the shared Node process.
                let mux = {
                    let guard = host.inner.lock().await;
                    if let Some(reason) = terminal_error.lock().await.as_ref() {
                        return Err(WorkerHostError::new("worker_terminal", reason));
                    }
                    if terminal.load(Ordering::Acquire) {
                        return Err(WorkerHostError::new(
                            "worker_terminal",
                            "Worker is already terminated",
                        ));
                    }
                    let Some(process) = guard.as_ref() else {
                        let msg = "Shared Node worker process is not running";
                        *terminal_error.lock().await = Some(msg.to_owned());
                        terminal.store(true, Ordering::Release);
                        return Err(WorkerHostError::new("worker_terminal", msg));
                    };
                    if !process.mounted_slots.contains(&slot_key) {
                        let msg = "Shared Node worker slot is no longer mounted";
                        *terminal_error.lock().await = Some(msg.to_owned());
                        terminal.store(true, Ordering::Release);
                        return Err(WorkerHostError::new("worker_terminal", msg));
                    }
                    Arc::clone(&process.mux)
                };
                // Pass `lock_id = 0` because `host.inner` was released before awaiting the RPC,
                // allowing sibling plugins to be invoked concurrently via `host.call`.
                let result = mux
                    .exchange(
                        &self.broker,
                        self.frame_codec,
                        "invoke",
                        json!({ "handler": handler, "input": input }),
                        request_timeout,
                        0,
                    )
                    .await;
                if let Err(error) = &result
                    && is_fatal_exchange_error(error)
                {
                    record_plugin_crash(&self.activation.plugin_id, error.to_string());
                    record_plugin_crash_failure(&self.activation.plugin_id, &error.to_string());
                    let reason = error.to_string();
                    *terminal_error.lock().await = Some(reason);
                    terminal.store(true, Ordering::Release);

                    let mut guard = host.inner.lock().await;
                    if let Some(process) = guard.as_mut()
                        && Arc::ptr_eq(&process.mux, &mux)
                    {
                        process.mounted_slots.remove(&slot_key);
                        process.brokers.remove(&slot_key);
                        let _ = process.slot_specs.remove(&slot_key);

                        // If this slot timed out asynchronously without killing the shared
                        // Node event loop, unmounting the offending slot succeeds and all
                        // sibling plugins keep running in the same OS process untouched.
                        let event_loop_alive = error.code() == "worker_timeout"
                            && matches!(process.child.try_wait(), Ok(None))
                            && unmount_slot_muxed_checked(
                                process,
                                &self.activation.plugin_id,
                                self.activation.generation,
                                Duration::from_millis(800),
                            )
                            .await
                            .is_ok();

                        if process.mounted_slots.is_empty() {
                            let _ = process.child.kill().await;
                            let _ = process.child.wait().await;
                            *guard = None;
                        } else if !event_loop_alive {
                            let node_exec = process.node_executable.clone();
                            let survivors: Vec<MountedSlotSpec> =
                                process.slot_specs.values().cloned().collect();
                            let _ = process.child.kill().await;
                            let _ = process.child.wait().await;
                            *guard = None;
                            if let Ok(mut fresh) = spawn_fresh_shared_node_process(&node_exec) {
                                for survivor in survivors {
                                    let _ =
                                        remount_survivor_slot(&mut fresh, survivor, lock_id).await;
                                }
                                if !fresh.mounted_slots.is_empty() {
                                    *guard = Some(fresh);
                                }
                            }
                        }
                        host.sync_status(&mut guard);
                    }
                }
                result
            }
        }
    }

    pub async fn dispose(&self, reason: &str) -> Result<(), WorkerHostError> {
        if self.is_reentrant_lock_held() {
            self.mark_terminal();
            return Err(WorkerHostError::new(
                "worker_reentrant_dispose",
                format!(
                    "Cannot dispose worker {} re-entrantly while its worker host is already inside an in-flight host.call",
                    self.activation.plugin_id
                ),
            ));
        }
        match &self.backend {
            WorkerBackend::Lightweight => Ok(()),
            WorkerBackend::Dedicated {
                process, terminal, ..
            } => {
                let lock_id = Arc::as_ptr(process) as usize;
                let mut process = process.lock().await;
                if process.terminal_error.is_some() {
                    terminal.store(true, Ordering::Release);
                    return Ok(());
                }
                let _ = exchange(
                    &mut process,
                    &self.broker,
                    self.frame_codec,
                    "dispose",
                    json!({ "reason": reason }),
                    Duration::from_secs(5),
                    lock_id,
                )
                .await;
                process.child.kill().await.map_err(|error| {
                    WorkerHostError::new("worker_terminate_failed", error.to_string())
                })?;
                let _ = process.child.wait().await;
                process.terminal_error = Some(format!("disposed: {reason}"));
                terminal.store(true, Ordering::Release);
                Ok(())
            }
            WorkerBackend::SharedNode {
                host,
                terminal,
                terminal_error,
            } => {
                {
                    let mut term = terminal_error.lock().await;
                    if term.is_some() {
                        terminal.store(true, Ordering::Release);
                        return Ok(());
                    }
                    *term = Some(format!("disposed: {reason}"));
                    terminal.store(true, Ordering::Release);
                }
                let lock_id = host.lock_id();
                let mut guard = host.inner.lock().await;
                let Some(process) = guard.as_mut() else {
                    host.sync_status(&mut guard);
                    return Ok(());
                };
                let slot_key = (
                    self.activation.plugin_id.clone(),
                    self.activation.generation,
                );
                process.slot_specs.remove(&slot_key);
                if process.mounted_slots.remove(&slot_key) {
                    let _ = process
                        .mux
                        .exchange(
                            &self.broker,
                            self.frame_codec,
                            "dispose",
                            json!({ "reason": reason }),
                            Duration::from_secs(5),
                            lock_id,
                        )
                        .await;
                    let _ = unmount_slot_muxed(
                        process,
                        &self.activation.plugin_id,
                        self.activation.generation,
                    )
                    .await;
                }
                process.brokers.remove(&slot_key);
                if process.mounted_slots.is_empty() {
                    let _ = process.child.kill().await;
                    let _ = process.child.wait().await;
                    *guard = None;
                }
                host.sync_status(&mut guard);
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod shared_node_mux_tests {
    use std::{
        path::PathBuf,
        sync::Arc,
        time::{Duration, Instant},
    };

    use dimo_plugin_sdk::protocol::{FrameCodec, MAX_LOGICAL_MESSAGE_BYTES};
    use serde_json::{Value, json};
    use tokio::{io::AsyncWriteExt as _, time::timeout};

    use super::super::{
        capability::{CapabilityBroker, ScopedCapabilityBroker, WorkerHostError},
        process::stdout_line_max_bytes,
        shared_node::{
            MountedSlotSpec, SharedNodeMux, SharedNodeWorkerHost, mount_and_activate_slot_muxed,
            spawn_fresh_shared_node_process,
        },
    };

    struct NoopBroker;

    #[async_trait::async_trait]
    impl CapabilityBroker for NoopBroker {
        async fn call(
            &self,
            _plugin_id: &str,
            _generation: u64,
            _capability: &str,
            _operation: &str,
            _input: Value,
        ) -> Result<Value, WorkerHostError> {
            Ok(Value::Null)
        }
    }

    fn node_executable() -> PathBuf {
        if let Ok(path) = std::env::var("DIMO_TEST_NODE")
            && !path.trim().is_empty()
        {
            return PathBuf::from(path);
        }
        PathBuf::from("node")
    }

    #[tokio::test]
    async fn mux_sticky_terminal_error_wakes_all_waiters_and_fails_immediately_after_eof() {
        let (mut peer_out, client_in) = tokio::io::duplex(256);
        let (client_out, _peer_in) = tokio::io::duplex(256);
        let mux = SharedNodeMux::new(Box::new(client_out), Box::new(client_in));

        let temp_dir = std::env::temp_dir();
        let pkg = crate::PluginPackage::for_test(
            "p",
            "P",
            "1.0.0",
            crate::PluginSourceKind::Snapshot,
            &temp_dir,
        );
        let broker = Arc::new(
            ScopedCapabilityBroker::new(&pkg, 1, &[], Arc::new(NoopBroker)).expect("broker"),
        );
        mux.register_slot("p", 1, Arc::clone(&broker), FrameCodec::protocol());

        let m1 = Arc::clone(&mux);
        let b1 = Arc::clone(&broker);
        let w1 = tokio::spawn(async move {
            m1.exchange(
                &b1,
                FrameCodec::protocol(),
                "op1",
                json!({}),
                Duration::from_secs(5),
                0,
            )
            .await
        });
        let m2 = Arc::clone(&mux);
        let b2 = Arc::clone(&broker);
        let w2 = tokio::spawn(async move {
            m2.exchange(
                &b2,
                FrameCodec::protocol(),
                "op2",
                json!({}),
                Duration::from_secs(5),
                0,
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(20)).await;

        peer_out.shutdown().await.ok();
        drop(peer_out);

        for handle in [w1, w2] {
            let err = timeout(Duration::from_millis(500), handle)
                .await
                .expect("waiter must wake immediately on EOF")
                .expect("join")
                .expect_err("must fail with worker_closed");
            assert_eq!(err.code(), "worker_closed");
        }

        let started = Instant::now();
        let err = mux
            .exchange(
                &broker,
                FrameCodec::protocol(),
                "op3",
                json!({}),
                Duration::from_secs(5),
                0,
            )
            .await
            .expect_err("sticky terminal error must fail immediately");
        assert_eq!(err.code(), "worker_closed");
        assert!(started.elapsed() < Duration::from_millis(200));
    }

    #[tokio::test]
    async fn mux_drop_breaks_arc_cycle_and_aborts_io_tasks() {
        let (_peer_out, client_in) = tokio::io::duplex(256);
        let (client_out, _peer_in) = tokio::io::duplex(256);
        let mux = SharedNodeMux::new(Box::new(client_out), Box::new(client_in));
        let weak = Arc::downgrade(&mux);

        drop(mux);
        assert!(
            weak.upgrade().is_none(),
            "SharedNodeMux leaked due to strong Arc cycle with reader task"
        );
    }

    #[tokio::test]
    async fn mux_oversized_frame_drains_both_pending_rpc_and_pending_control() {
        let (mut peer_out, client_in) = tokio::io::duplex(256 * 1024);
        let (client_out, _peer_in) = tokio::io::duplex(256 * 1024);
        let mux = SharedNodeMux::new(Box::new(client_out), Box::new(client_in));

        let temp_dir = std::env::temp_dir();
        let pkg = crate::PluginPackage::for_test(
            "p",
            "P",
            "1.0.0",
            crate::PluginSourceKind::Snapshot,
            &temp_dir,
        );
        let broker = Arc::new(
            ScopedCapabilityBroker::new(&pkg, 1, &[], Arc::new(NoopBroker)).expect("broker"),
        );
        mux.register_slot("p", 1, Arc::clone(&broker), FrameCodec::protocol());

        let m_rpc = Arc::clone(&mux);
        let b_rpc = Arc::clone(&broker);
        let rpc_task = tokio::spawn(async move {
            m_rpc
                .exchange(
                    &b_rpc,
                    FrameCodec::protocol(),
                    "op",
                    json!({}),
                    Duration::from_secs(5),
                    0,
                )
                .await
        });

        let m_ctrl = Arc::clone(&mux);
        let ctrl_task = tokio::spawn(async move {
            m_ctrl
                .send_control_and_wait(
                    "p",
                    1,
                    "mounted",
                    json!({ "__mux": 1, "action": "mount", "pluginId": "p", "generation": 1 }),
                    Duration::from_secs(5),
                    "control timeout",
                )
                .await
        });

        tokio::time::sleep(Duration::from_millis(25)).await;

        let max_bytes = stdout_line_max_bytes(MAX_LOGICAL_MESSAGE_BYTES);
        let chunk = vec![b'A'; 64 * 1024];
        let mut written = 0usize;
        while written <= max_bytes + 1024 {
            peer_out
                .write_all(&chunk)
                .await
                .expect("write oversized chunk");
            written += chunk.len();
        }
        peer_out.write_all(b"\n").await.expect("write newline");
        peer_out.flush().await.expect("flush");

        let rpc_err = timeout(Duration::from_secs(2), rpc_task)
            .await
            .expect("rpc waiter must wake immediately on oversized line")
            .expect("join rpc")
            .expect_err("rpc must fail with worker_frame_too_large");
        assert_eq!(rpc_err.code(), "worker_frame_too_large");

        let ctrl_err = timeout(Duration::from_secs(2), ctrl_task)
            .await
            .expect("control waiter must wake immediately on oversized line")
            .expect("join ctrl")
            .expect_err("control must fail with worker_frame_too_large");
        assert_eq!(ctrl_err.code(), "worker_frame_too_large");
    }

    #[tokio::test]
    async fn shared_node_plugin_a_host_call_invoking_sibling_plugin_b_succeeds() {
        struct SiblingCallBroker {
            host: Arc<SharedNodeWorkerHost>,
        }

        #[async_trait::async_trait]
        impl CapabilityBroker for SiblingCallBroker {
            async fn call(
                &self,
                _plugin_id: &str,
                _generation: u64,
                _capability: &str,
                operation: &str,
                input: Value,
            ) -> Result<Value, WorkerHostError> {
                match operation {
                    "invoke_sibling" => {
                        let target = input["target"].as_str().unwrap_or("test.sib-b");
                        let handler = input["handler"].as_str().unwrap_or("ping");
                        self.host
                            .invoke_slot(
                                target,
                                1,
                                handler,
                                json!({ "from": "sib-a" }),
                                Duration::from_secs(5),
                            )
                            .await
                    }
                    _ => Err(WorkerHostError::new("unsupported", operation)),
                }
            }
        }

        let temp_dir = std::env::temp_dir().join(format!(
            "dimo-shared-node-sibling-call-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&temp_dir).expect("create temp dir");
        let entry_a = temp_dir.join("a.mjs");
        let entry_b = temp_dir.join("b.mjs");

        std::fs::write(
            &entry_a,
            r#"export default { setup(r, env) {
              r.handle("call_b", async () => {
                const res = await env.host.call("bridge", "invoke_sibling", { target: "test.sib-b", handler: "ping" });
                return { viaSibling: res };
              });
              r.handle("call_self", async () => {
                try {
                  await env.host.call("bridge", "invoke_sibling", { target: "test.sib-a", handler: "call_self" });
                  return { ok: true };
                } catch (err) {
                  return { ok: false, code: err?.code ?? "unknown" };
                }
              });
            } };"#,
        )
        .expect("write a.mjs");
        std::fs::write(
            &entry_b,
            r#"export default { setup(r) { r.handle("ping", async (i) => ({ pong: true, from: i?.from ?? null })); } };"#,
        )
        .expect("write b.mjs");

        let host = Arc::new(SharedNodeWorkerHost::new());
        let broker_impl: Arc<dyn CapabilityBroker> = Arc::new(SiblingCallBroker {
            host: Arc::clone(&host),
        });
        let lock_id = host.lock_id();
        let mut process =
            spawn_fresh_shared_node_process(&node_executable()).expect("spawn shared node");

        for (plugin_id, entry) in [("test.sib-a", &entry_a), ("test.sib-b", &entry_b)] {
            let pkg = crate::PluginPackage::for_test(
                plugin_id,
                plugin_id,
                "1.0.0",
                crate::PluginSourceKind::Snapshot,
                &temp_dir,
            );
            let scoped = Arc::new(
                ScopedCapabilityBroker::new(&pkg, 1, &[], Arc::clone(&broker_impl))
                    .expect("broker"),
            );
            let spec = MountedSlotSpec {
                plugin_id: plugin_id.to_string(),
                generation: 1,
                publisher: "test".to_string(),
                plugin_version: "1.0.0".to_string(),
                package_digest: format!("sha256:{plugin_id}"),
                package_class: "full-trust".to_string(),
                worker_runtime: "node".to_string(),
                entrypoint: entry.clone(),
                package_root: temp_dir.clone(),
                frame_codec: FrameCodec::protocol(),
                broker: scoped,
                initial_config: json!({}),
            };
            let slot_key = (plugin_id.to_string(), 1u64);
            process
                .brokers
                .insert(slot_key.clone(), Arc::clone(&spec.broker));
            mount_and_activate_slot_muxed(&mut process, &spec, lock_id)
                .await
                .expect("mount slot");
            process.mounted_slots.insert(slot_key.clone());
            process.slot_specs.insert(slot_key, spec);
        }
        *host.inner.lock().await = Some(process);

        let sib_res = host
            .invoke_slot("test.sib-a", 1, "call_b", json!({}), Duration::from_secs(5))
            .await
            .expect("Plugin A -> sibling Plugin B via host.call must succeed");
        assert_eq!(sib_res["viaSibling"]["pong"], json!(true));
        assert_eq!(sib_res["viaSibling"]["from"], json!("sib-a"));

        let self_res = host
            .invoke_slot(
                "test.sib-a",
                1,
                "call_self",
                json!({}),
                Duration::from_secs(5),
            )
            .await
            .expect("self call returns handled error");
        assert_eq!(self_res["ok"], json!(false));
        assert_eq!(self_res["code"], json!("worker_reentrant_invoke"));

        if let Some(mut proc) = host.inner.lock().await.take() {
            let _ = proc.child.kill().await;
            let _ = proc.child.wait().await;
        }
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
