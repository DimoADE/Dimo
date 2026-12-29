//! The delegation broker: validates a `delegate_to_agent` request, spawns a
//! child ACP session, tracks it, and resolves the parent's tool call when the
//! child's turn completes.
//!
//! This module is the synchronous-resolution core (T2.4): start a delegation,
//! register it as running, and complete it. Async status polling / cancel /
//! result-cache eviction (T2.5) and parallel-fan-out correlation + setup-window
//! race handling (T2.6) build on this state.
//!
//! Concurrency: all task state lives behind a single `std::sync::Mutex`
//! ([`PendingInner`]). The guard is only ever held for synchronous map
//! mutations and is dropped before any `.await`, so no lock is held across a
//! suspension point.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use agents::AgentId;
use conversations::collaboration::{AdmissionDeny, admit_collaboration_child};
use tokio::sync::{Mutex as AsyncMutex, Notify, OwnedMutexGuard};
use uuid::Uuid;

use crate::{
    depth::compute_depth,
    event_emitter::{DelegationCompletedEvent, DelegationEventEmitter, DelegationStartedEvent},
    lookups::{ChildStatusLookup, ChildStatusRecord, DepthLookup},
    meta_writer::DelegationMetaWriter,
    spawner::ConnectionSpawner,
    types::{
        DelegationConfig, DelegationError, DelegationLink, DelegationOutcome, DelegationRequest,
        DelegationScope, DelegationSuccess, DelegationTaskReport, DelegationWorkspaceAccess,
        TaskStatus,
    },
};

const COMPLETED_METADATA_CAP: usize = 4_096;
const PARENT_TOOL_CALL_CLAIM_WAIT: Duration = Duration::from_millis(80);

/// Hard ceiling on a single bounded status wait. The listener also caps the
/// caller's `wait_ms`; this is a defensive backstop inside the broker.
const STATUS_WAIT_MAX_MS: u64 = 60_000;
const TOMBSTONE_CAP: usize = 4_096;

/// How long a status poll should block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusWait {
    /// Return a snapshot immediately.
    Immediate,
    /// Block up to `ms` (capped at [`STATUS_WAIT_MAX_MS`]).
    Bounded(u64),
    /// Block until any requested task reaches a terminal state.
    Infinite,
}

/// A delegation currently running in the background.
struct RunningTask {
    parent_connection_id: String,
    parent_conversation_id: Uuid,
    parent_tool_use_id: String,
    /// Whether `parent_tool_use_id` is a real ACP tool call (vs a synthetic
    /// `delegation-…` id minted when the MCP client supplied none). Meta writes
    /// are skipped when false — there is no real tool call to attach to.
    has_real_tool_call: bool,
    child_connection_id: String,
    child_session_id: Uuid,
    agent_type: AgentId,
    started_at: Instant,
    external_handle: Option<String>,
    max_result_bytes: usize,
    _workspace_write_guard: Option<OwnedMutexGuard<()>>,
}

/// A delegation that has reached a terminal state, cached for status polls.
#[derive(Clone)]
struct CompletedTask {
    parent_connection_id: String,
    parent_conversation_id: Uuid,
    status: TaskStatus,
    child_session_id: Option<Uuid>,
    agent_type: Option<AgentId>,
    text: Option<String>,
    error_code: Option<String>,
    message: Option<String>,
    duration_ms: Option<u64>,
}

struct SetupReservation {
    parent_connection_id: String,
    parent_conversation_id: Uuid,
    started_at: Instant,
    external_handle: Option<String>,
    child_connection_id: String,
    child_session_id: Option<Uuid>,
    agent_type: AgentId,
    workspace_write_guard: Option<OwnedMutexGuard<()>>,
}

struct ParentSetupLease {
    pending: Arc<Mutex<PendingInner>>,
    parent_connection_id: String,
    revoked: Arc<AtomicBool>,
}

impl Drop for ParentSetupLease {
    fn drop(&mut self) {
        remove_parent_setup_lease(
            &mut self.pending.lock().unwrap_or_else(|e| e.into_inner()),
            &self.parent_connection_id,
            &self.revoked,
        );
    }
}

#[derive(Default)]
struct PendingInner {
    running: HashMap<String, RunningTask>,
    completed: HashMap<String, CompletedTask>,
    /// FIFO for a bounded cache of terminal metadata. Full output remains only
    /// in the child conversation and the durable completion event.
    completed_order: VecDeque<String>,
    /// Call ids reserved during the spawn→send setup window (value = reserve
    /// instant). Lets a child that finishes mid-setup buffer its terminal
    /// outcome rather than have it dropped.
    setups: HashMap<String, SetupReservation>,
    /// Terminal outcomes that arrived before the task was registered as running;
    /// drained by `start_delegation` at registration.
    early_completes: HashMap<String, DelegationOutcome>,
    /// Scoped MCP handles canceled before the corresponding `Call` arrived.
    pre_canceled_handles: HashSet<(DelegationScope, String)>,
    pre_canceled_order: VecDeque<(DelegationScope, String)>,
    /// Parent connection ids that reached teardown. Connection ids are unique
    /// per launch, so any later setup for one must fail closed.
    closed_parents: HashSet<String>,
    closed_parent_order: VecDeque<String>,
    /// Revocable leases for starts currently suspended before setup
    /// reservation. Parent teardown marks these even if its bounded historical
    /// tombstone is later evicted.
    parent_setup_leases: HashMap<String, Vec<Weak<AtomicBool>>>,
    /// Accepted starts that have not reached the setup map yet. They count
    /// against active-child limits so parallel callers cannot oversubscribe.
    active_reservations: HashMap<String, String>,
    /// Monotonic for one parent connection lifetime. Failed spawn attempts are
    /// still calls and therefore consume the hard budget.
    calls_started: HashMap<String, u32>,
    /// ACP `tool_call_id`s announced on the parent, waiting to be claimed by
    /// an MCP `delegate_to_agent` that did not send `_meta.tool_use_id`.
    pending_tool_calls: HashMap<String, Vec<(crate::DelegationMatchKey, String)>>,
}

/// Everything `finalize` needs to resolve a task to a terminal report,
/// regardless of whether it resolved normally or won the setup-window race.
struct FinalizeCtx {
    call_id: String,
    parent_connection_id: String,
    parent_conversation_id: Uuid,
    parent_tool_use_id: String,
    has_real_tool_call: bool,
    child_connection_id: String,
    child_session_id: Uuid,
    agent_type: AgentId,
    duration_ms: u64,
    max_result_bytes: usize,
    _workspace_write_guard: Option<OwnedMutexGuard<()>>,
}

/// Outcome of the post-send registration step.
enum Resolution {
    /// A terminal outcome beat registration; resolve immediately.
    Early {
        outcome: DelegationOutcome,
        reserved_at: Instant,
        workspace_write_guard: Option<OwnedMutexGuard<()>>,
    },
    /// No early terminal; the task is now tracked as running.
    Registered,
}

/// Keep the newest result for each parent. Older text is dropped first when the
/// parent exceeds `cap_bytes` (0 = no byte budget). Entry count is still bounded.
fn insert_completed(
    inner: &mut PendingInner,
    call_id: String,
    task: CompletedTask,
    cap_bytes: u64,
) {
    if inner.completed.insert(call_id.clone(), task).is_none() {
        inner.completed_order.push_back(call_id);
    }
    evict_completed(inner, cap_bytes);
}

fn evict_completed(inner: &mut PendingInner, cap_bytes: u64) {
    while inner.completed.len() > COMPLETED_METADATA_CAP {
        let Some(oldest) = inner.completed_order.pop_front() else {
            break;
        };
        inner.completed.remove(&oldest);
    }
    if cap_bytes == 0 {
        return;
    }
    let mut parents = std::collections::BTreeSet::new();
    for task in inner.completed.values() {
        parents.insert(task.parent_connection_id.clone());
    }
    for parent in parents {
        loop {
            let parent_ids: Vec<String> = inner
                .completed_order
                .iter()
                .filter(|id| {
                    inner
                        .completed
                        .get(*id)
                        .is_some_and(|task| task.parent_connection_id == parent)
                })
                .cloned()
                .collect();
            if parent_ids.len() <= 1 {
                break;
            }
            let used: u64 = parent_ids
                .iter()
                .filter_map(|id| inner.completed.get(id))
                .map(completed_task_bytes)
                .sum();
            if used <= cap_bytes {
                break;
            }
            let Some(oldest) = parent_ids.first().cloned() else {
                break;
            };
            inner.completed.remove(&oldest);
            inner.completed_order.retain(|id| id != &oldest);
        }
    }
}

fn completed_task_bytes(task: &CompletedTask) -> u64 {
    task.text
        .as_ref()
        .map(|text| text.len() as u64)
        .unwrap_or(0)
}

fn drop_completed_for_parent(inner: &mut PendingInner, parent_connection_id: &str) {
    inner
        .completed
        .retain(|_, task| task.parent_connection_id != parent_connection_id);
    inner
        .completed_order
        .retain(|id| inner.completed.contains_key(id));
}

/// Cheap-to-clone handle over the broker's `Arc`-wrapped dependencies + state.
#[derive(Clone)]
pub struct DelegationBroker {
    spawner: Arc<dyn ConnectionSpawner>,
    depth_lookup: Arc<dyn DepthLookup>,
    status_lookup: Arc<dyn ChildStatusLookup>,
    meta_writer: Arc<dyn DelegationMetaWriter>,
    event_emitter: Arc<dyn DelegationEventEmitter>,
    config: Arc<Mutex<DelegationConfig>>,
    pending: Arc<Mutex<PendingInner>>,
    /// Woken whenever a task reaches a terminal state (used by status waits in T2.5).
    result_notify: Arc<Notify>,
    /// Unknown writers are serialized per canonical working directory. Weak
    /// values let idle directories disappear without a cleanup task.
    workspace_write_locks: Arc<Mutex<HashMap<String, Weak<AsyncMutex<()>>>>>,
    /// Shared zero-context secret vault for `request_secret` flows.
    secret_vault: Arc<crate::SecretVault>,
}

impl DelegationBroker {
    pub fn new(
        spawner: Arc<dyn ConnectionSpawner>,
        depth_lookup: Arc<dyn DepthLookup>,
        status_lookup: Arc<dyn ChildStatusLookup>,
        meta_writer: Arc<dyn DelegationMetaWriter>,
        event_emitter: Arc<dyn DelegationEventEmitter>,
        config: DelegationConfig,
    ) -> Self {
        Self {
            spawner,
            depth_lookup,
            status_lookup,
            meta_writer,
            event_emitter,
            config: Arc::new(Mutex::new(config.normalized())),
            pending: Arc::new(Mutex::new(PendingInner::default())),
            result_notify: Arc::new(Notify::new()),
            workspace_write_locks: Arc::new(Mutex::new(HashMap::new())),
            secret_vault: Arc::new(crate::SecretVault::new()),
        }
    }

    pub fn secret_vault(&self) -> Arc<crate::SecretVault> {
        Arc::clone(&self.secret_vault)
    }

    async fn acquire_workspace_write(
        &self,
        working_dir: Option<&str>,
    ) -> Option<OwnedMutexGuard<()>> {
        let key = working_dir?.to_string();
        let lock = {
            let mut locks = self
                .workspace_write_locks
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            locks.retain(|_, lock| lock.strong_count() > 0);
            match locks.get(&key).and_then(Weak::upgrade) {
                Some(lock) => lock,
                None => {
                    let lock = Arc::new(AsyncMutex::new(()));
                    locks.insert(key, Arc::downgrade(&lock));
                    lock
                }
            }
        };
        Some(lock.lock_owned().await)
    }

    pub fn config_snapshot(&self) -> DelegationConfig {
        self.config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_config(&self, config: DelegationConfig) {
        *self.config.lock().unwrap_or_else(|e| e.into_inner()) = config.normalized();
    }

    /// Remember an ACP parent tool call so a later MCP round-trip without
    /// `_meta.tool_use_id` can still bind the child session to that card.
    pub fn note_parent_tool_call(
        &self,
        parent_connection_id: &str,
        tool_call_id: &str,
        key: crate::DelegationMatchKey,
    ) {
        if parent_connection_id.is_empty() || tool_call_id.is_empty() {
            return;
        }
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_tool_calls
            .entry(parent_connection_id.to_string())
            .or_default()
            .push((key, tool_call_id.to_string()));
    }

    fn take_matching_tool_call(
        &self,
        parent_connection_id: &str,
        key: &crate::DelegationMatchKey,
    ) -> Option<String> {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let list = pending.pending_tool_calls.get_mut(parent_connection_id)?;
        let index = list.iter().position(|(candidate, _)| candidate == key)?;
        Some(list.remove(index).1)
    }

    /// Validate, spawn, and register a delegation. Returns a `Running` ack on
    /// success, or a terminal report when setup fails (disabled / depth / spawn
    /// / send). The child runs in the background; [`Self::complete_call`]
    /// resolves it later.
    pub async fn start_delegation(&self, mut req: DelegationRequest) -> DelegationTaskReport {
        let config = self.config_snapshot();
        if !config.enabled {
            return failed_setup_report("canceled", "delegation is disabled");
        }

        // Acquire parent authority before the first await. Teardown can revoke
        // this lease even if its bounded historical tombstone is evicted while
        // depth lookup or child spawn is suspended.
        let scope = DelegationScope {
            parent_connection_id: req.parent_connection_id.clone(),
            parent_conversation_id: req.parent_session_id,
        };
        let parent_setup_lease = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if pending.closed_parents.contains(&req.parent_connection_id) {
                return failed_setup_report("canceled", "parent connection is closed");
            }
            let lease = Arc::new(AtomicBool::new(false));
            let leases = pending
                .parent_setup_leases
                .entry(req.parent_connection_id.clone())
                .or_default();
            leases.retain(|lease| lease.strong_count() > 0);
            leases.push(Arc::downgrade(&lease));
            ParentSetupLease {
                pending: self.pending.clone(),
                parent_connection_id: req.parent_connection_id.clone(),
                revoked: lease,
            }
        };
        if self.take_pre_canceled_handle(&scope, req.external_handle.as_deref()) {
            return failed_setup_report("canceled", "canceled by MCP client");
        }

        // Depth pre-check: walk the parent chain. Reject if the child would sit
        // strictly past the configured limit (root delegates at depth 1).
        let depth_lookup = self.depth_lookup.clone();
        let parent_depth = match compute_depth(
            req.parent_session_id,
            move |id| {
                let lookup = depth_lookup.clone();
                async move { lookup.parent_session_id(id).await }
            },
            config.depth_limit + 1,
        )
        .await
        {
            Ok(depth) => depth,
            Err(err) => return failed_setup_report("subagent_error", &err.to_string()),
        };
        if let Err(AdmissionDeny::Depth { current, limit }) = admit_collaboration_child(
            parent_depth,
            0,
            config.depth_limit,
            config.max_active_children,
        ) {
            let err = DelegationError::DepthLimitExceeded {
                current_depth: current,
                limit,
            };
            return failed_setup_report("depth_limit", &err.to_string());
        }
        if parent_setup_lease.revoked.load(Ordering::Acquire) {
            return failed_setup_report("canceled", "parent connection is closed");
        }

        let durable = match self
            .depth_lookup
            .active_durable_children(req.parent_session_id)
            .await
        {
            Ok(count) => count,
            Err(error) => return failed_setup_report("subagent_error", &error.to_string()),
        };
        let call_id = Uuid::new_v4().to_string();
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            let started = pending
                .calls_started
                .get(&req.parent_connection_id)
                .copied()
                .unwrap_or(0);
            if started >= config.max_calls_per_parent {
                let error = DelegationError::CallLimitExceeded {
                    started,
                    limit: config.max_calls_per_parent,
                };
                return failed_setup_report("call_limit", &error.to_string());
            }
            let active = pending
                .active_reservations
                .values()
                .filter(|parent| *parent == &req.parent_connection_id)
                .count()
                + pending
                    .setups
                    .values()
                    .filter(|setup| setup.parent_connection_id == req.parent_connection_id)
                    .count()
                + pending
                    .running
                    .values()
                    .filter(|task| task.parent_connection_id == req.parent_connection_id)
                    .count();
            let active = active.saturating_add(durable as usize);
            if let Err(AdmissionDeny::Active { active, limit }) = admit_collaboration_child(
                0,
                active as u32,
                config.depth_limit,
                config.max_active_children,
            ) {
                let error = DelegationError::ActiveChildLimitExceeded { active, limit };
                return failed_setup_report("active_child_limit", &error.to_string());
            }
            pending
                .calls_started
                .insert(req.parent_connection_id.clone(), started + 1);
            pending
                .active_reservations
                .insert(call_id.clone(), req.parent_connection_id.clone());
        }
        // Fall back to a synthetic tool-use id when the MCP client didn't supply
        // one. Prefer an ACP tool_call announced on this parent with the same
        // (agent_type, task, working_dir). Do not wait here — Grok is blocked on
        // this MCP round-trip until we return a task_id.
        if req.parent_tool_use_id.trim().is_empty() {
            let key = crate::DelegationMatchKey {
                agent_type: req.agent_type.clone(),
                task: req.task.clone(),
                working_dir: req.requested_working_dir.clone(),
            };
            if let Some(id) = self.take_matching_tool_call(&req.parent_connection_id, &key) {
                req.parent_tool_use_id = id;
            }
        }
        let has_real_tool_call = !req.parent_tool_use_id.trim().is_empty();
        let parent_tool_use_id = if has_real_tool_call {
            req.parent_tool_use_id.clone()
        } else {
            format!("delegation-{call_id}")
        };

        if parent_setup_lease.revoked.load(Ordering::Acquire) {
            self.pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .active_reservations
                .remove(&call_id);
            return failed_setup_report("canceled", "parent connection is closed");
        }

        let child_session_id = Uuid::new_v4();
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.active_reservations.remove(&call_id);
            pending.setups.insert(
                call_id.clone(),
                SetupReservation {
                    parent_connection_id: req.parent_connection_id.clone(),
                    parent_conversation_id: req.parent_session_id,
                    started_at: Instant::now(),
                    external_handle: req.external_handle.clone(),
                    child_connection_id: String::new(),
                    child_session_id: Some(child_session_id),
                    agent_type: req.agent_type.clone(),
                    workspace_write_guard: None,
                },
            );
        }

        let defaults = config
            .agent_defaults
            .get(req.agent_type.as_str())
            .cloned()
            .unwrap_or_default();
        let link = DelegationLink {
            parent_session_id: req.parent_session_id,
            parent_tool_use_id: parent_tool_use_id.clone(),
            delegation_call_id: call_id.clone(),
            agent_type: req.agent_type.clone(),
            policy: config.policy_snapshot(req.workspace_access),
            preferred_mode_id: defaults.mode_id,
            preferred_config_values: defaults.config_values,
        };

        let ack_agent = req.agent_type.clone();
        let ack_call_id = call_id.clone();
        // Tests drive spawn inline so failure/cancel during setup still comes
        // back on this call. Production returns the running ack immediately so
        // the parent can poll instead of hanging on child process start.
        #[cfg(test)]
        {
            self.finish_start_delegation(
                req,
                call_id,
                parent_tool_use_id,
                has_real_tool_call,
                child_session_id,
                link,
                scope,
                parent_setup_lease,
                config,
            )
            .await;
            if let Some(done) = self.completed_report(&ack_call_id) {
                return done;
            }
            running_report(&ack_call_id, Some(child_session_id), ack_agent)
        }
        #[cfg(not(test))]
        {
            let broker = self.clone();
            tokio::spawn(async move {
                broker
                    .finish_start_delegation(
                        req,
                        call_id,
                        parent_tool_use_id,
                        has_real_tool_call,
                        child_session_id,
                        link,
                        scope,
                        parent_setup_lease,
                        config,
                    )
                    .await;
            });
            running_report(&ack_call_id, Some(child_session_id), ack_agent)
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn finish_start_delegation(
        &self,
        req: DelegationRequest,
        call_id: String,
        mut parent_tool_use_id: String,
        mut has_real_tool_call: bool,
        child_session_id: Uuid,
        mut link: DelegationLink,
        scope: DelegationScope,
        parent_setup_lease: ParentSetupLease,
        config: DelegationConfig,
    ) {
        if parent_tool_use_id.starts_with("delegation-") {
            tokio::time::sleep(PARENT_TOOL_CALL_CLAIM_WAIT).await;
            let key = crate::DelegationMatchKey {
                agent_type: req.agent_type.clone(),
                task: req.task.clone(),
                working_dir: req.requested_working_dir.clone(),
            };
            if let Some(id) = self.take_matching_tool_call(&req.parent_connection_id, &key) {
                parent_tool_use_id = id.clone();
                has_real_tool_call = true;
                link.parent_tool_use_id = id;
            }
        }

        match self
            .spawner
            .create_child_conversation(child_session_id, &req.task, &link)
            .await
        {
            Ok(_) => {}
            Err(err) => {
                self.fail_started(
                    &call_id,
                    &req,
                    parent_tool_use_id,
                    has_real_tool_call,
                    child_session_id,
                    "spawn_failed",
                    &err.to_string(),
                    &parent_setup_lease,
                    config.max_result_bytes,
                )
                .await;
                return;
            }
        }
        self.event_emitter
            .emit_started(DelegationStartedEvent {
                delegation_id: call_id.clone(),
                parent_connection_id: req.parent_connection_id.clone(),
                parent_conversation_id: req.parent_session_id,
                parent_tool_use_id: parent_tool_use_id.clone(),
                child_session_id,
                agent_type: req.agent_type.clone(),
                task_preview: req.task.clone(),
            })
            .await;

        let workspace_write_guard =
            if req.workspace_access == DelegationWorkspaceAccess::WriteSerialized {
                self.acquire_workspace_write(req.working_dir.as_deref())
                    .await
            } else {
                None
            };
        let canceled_before_spawn = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(setup) = pending.setups.get_mut(&call_id) {
                setup.workspace_write_guard = workspace_write_guard;
            }
            parent_setup_lease.revoked.load(Ordering::Acquire)
                || pending.closed_parents.contains(&req.parent_connection_id)
                || pending.early_completes.contains_key(&call_id)
                || req.external_handle.as_ref().is_some_and(|handle| {
                    remove_pre_canceled(&mut pending, &(scope.clone(), handle.clone()))
                })
        };
        if canceled_before_spawn {
            self.fail_started(
                &call_id,
                &req,
                parent_tool_use_id,
                has_real_tool_call,
                child_session_id,
                "canceled",
                "canceled by MCP client",
                &parent_setup_lease,
                config.max_result_bytes,
            )
            .await;
            return;
        }

        // Spawn the child connection.
        let child_connection_id = match self
            .spawner
            .spawn(
                &req.parent_connection_id,
                req.agent_type.clone(),
                req.working_dir.clone(),
                child_session_id,
            )
            .await
        {
            Ok(id) => id,
            Err(err) => {
                self.fail_started(
                    &call_id,
                    &req,
                    parent_tool_use_id,
                    has_real_tool_call,
                    child_session_id,
                    "spawn_failed",
                    &err.to_string(),
                    &parent_setup_lease,
                    config.max_result_bytes,
                )
                .await;
                return;
            }
        };
        // Reserve the call id BEFORE sending so a child that finishes during the
        // send window buffers its terminal outcome instead of having it dropped.
        let canceled_before_reservation = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            let canceled = parent_setup_lease.revoked.load(Ordering::Acquire)
                || pending.closed_parents.contains(&req.parent_connection_id)
                || pending.early_completes.contains_key(&call_id)
                || req.external_handle.as_ref().is_some_and(|handle| {
                    remove_pre_canceled(&mut pending, &(scope.clone(), handle.clone()))
                });
            remove_parent_setup_lease(
                &mut pending,
                &req.parent_connection_id,
                &parent_setup_lease.revoked,
            );
            pending.active_reservations.remove(&call_id);
            if let Some(setup) = pending.setups.get_mut(&call_id) {
                setup.child_connection_id = child_connection_id.clone();
            }
            canceled
        };
        if canceled_before_reservation {
            self.fail_started(
                &call_id,
                &req,
                parent_tool_use_id,
                has_real_tool_call,
                child_session_id,
                "canceled",
                "canceled by MCP client",
                &parent_setup_lease,
                config.max_result_bytes,
            )
            .await;
            return;
        }

        if let Err(err) = self
            .spawner
            .send_prompt_linked(
                &child_connection_id,
                child_session_id,
                req.task.clone(),
                link,
            )
            .await
        {
            // Preserve whichever terminal arrived first. A cancellation
            // buffered during setup must not be overwritten by a later send
            // error.
            let (early_outcome, reserved_at, workspace_write_guard) = {
                let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
                let reservation = pending.setups.remove(&call_id);
                let reserved_at = reservation
                    .as_ref()
                    .map(|reservation| reservation.started_at)
                    .unwrap_or_else(Instant::now);
                let workspace_write_guard =
                    reservation.and_then(|reservation| reservation.workspace_write_guard);
                (
                    pending.early_completes.remove(&call_id),
                    reserved_at,
                    workspace_write_guard,
                )
            };
            let outcome = early_outcome.unwrap_or_else(|| DelegationOutcome::Err {
                code: "spawn_failed".to_string(),
                message: err.to_string(),
                child_session_id: Some(child_session_id),
            });
            self.finalize(
                FinalizeCtx {
                    call_id,
                    parent_connection_id: req.parent_connection_id,
                    parent_conversation_id: req.parent_session_id,
                    parent_tool_use_id,
                    has_real_tool_call,
                    child_connection_id,
                    child_session_id,
                    agent_type: req.agent_type,
                    duration_ms: reserved_at.elapsed().as_millis() as u64,
                    max_result_bytes: config.max_result_bytes,
                    _workspace_write_guard: workspace_write_guard,
                },
                outcome,
            )
            .await;
            return;
        }

        // Drain any terminal that beat registration; otherwise register running.
        let resolution = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            let reservation = pending.setups.remove(&call_id);
            let reserved_at = reservation
                .as_ref()
                .map(|reservation| reservation.started_at)
                .unwrap_or_else(Instant::now);
            let workspace_write_guard =
                reservation.and_then(|reservation| reservation.workspace_write_guard);
            if let Some(outcome) = pending.early_completes.remove(&call_id) {
                Resolution::Early {
                    outcome,
                    reserved_at,
                    workspace_write_guard,
                }
            } else {
                pending.running.insert(
                    call_id.clone(),
                    RunningTask {
                        parent_connection_id: req.parent_connection_id.clone(),
                        parent_conversation_id: req.parent_session_id,
                        parent_tool_use_id: parent_tool_use_id.clone(),
                        has_real_tool_call,
                        child_connection_id: child_connection_id.clone(),
                        child_session_id,
                        agent_type: req.agent_type.clone(),
                        started_at: reserved_at,
                        external_handle: req.external_handle.clone(),
                        max_result_bytes: config.max_result_bytes,
                        _workspace_write_guard: workspace_write_guard,
                    },
                );
                Resolution::Registered
            }
        };

        match resolution {
            Resolution::Early {
                outcome,
                reserved_at,
                workspace_write_guard,
            } => {
                let ctx = FinalizeCtx {
                    call_id,
                    parent_connection_id: req.parent_connection_id,
                    parent_conversation_id: req.parent_session_id,
                    parent_tool_use_id,
                    has_real_tool_call,
                    child_connection_id,
                    child_session_id,
                    agent_type: req.agent_type.clone(),
                    duration_ms: reserved_at.elapsed().as_millis() as u64,
                    max_result_bytes: config.max_result_bytes,
                    _workspace_write_guard: workspace_write_guard,
                };
                self.finalize(ctx, outcome).await;
            }
            Resolution::Registered => {
                if has_real_tool_call {
                    self.meta_writer
                        .write_meta(
                            &req.parent_connection_id,
                            &parent_tool_use_id,
                            running_meta(&child_session_id, &req.agent_type),
                        )
                        .await;
                }
                let broker = self.clone();
                let deadline_call_id = call_id.clone();
                let deadline_ms = config.child_deadline_ms;
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(deadline_ms)).await;
                    broker
                        .complete_call(
                            &deadline_call_id,
                            DelegationOutcome::from_err(
                                DelegationError::DeadlineExceeded {
                                    limit_ms: deadline_ms,
                                },
                                Some(child_session_id),
                            ),
                        )
                        .await;
                });
            }
        }
    }
}

mod lifecycle;
#[allow(unused_imports)]
use lifecycle::*;
pub(crate) use lifecycle::{failed_setup_report, unknown_report};

#[cfg(test)]
mod tests;
