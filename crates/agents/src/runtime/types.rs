use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::Arc,
};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Semaphore};
use ts_rs::TS;
use uuid::Uuid;

use crate::{
    AgentAutoApproveMode, AgentConnectionId, AgentContentBlock, AgentElicitationId,
    AgentElicitationResponse, AgentEventEnvelope, AgentId, AgentPermissionId,
    AgentPermissionRequest, AgentPermissionResponse, AgentPromptId, AgentPromptQueue,
    AgentPromptSnapshot, AgentSessionConfigOverride, AgentSessionControlsSnapshot, AgentSessionId,
    AgentSessionSnapshot, SessionLaunchLock, state::AgentConnectionSnapshot,
};

#[derive(Debug, Clone)]
pub struct ConnectAgentInput {
    pub agent_id: AgentId,
    pub launch_lock: SessionLaunchLock,
    pub workspace_id: Uuid,
    pub working_dir: PathBuf,
    pub additional_directories: Vec<PathBuf>,
    pub auto_approve_mode: AgentAutoApproveMode,
    pub env: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct SendAgentPromptInput {
    pub connection_id: AgentConnectionId,
    pub session_id: AgentSessionId,
    pub blocks: Vec<AgentContentBlock>,
    pub mode_override: Option<String>,
    pub config_overrides: Vec<AgentSessionConfigOverride>,
}

#[derive(Debug, Clone)]
pub struct CancelAgentPromptInput {
    pub connection_id: AgentConnectionId,
    pub session_id: AgentSessionId,
    pub prompt_id: AgentPromptId,
}

#[derive(Debug, Clone)]
pub struct SteerAgentPromptInput {
    pub connection_id: AgentConnectionId,
    pub session_id: AgentSessionId,
    pub expected_prompt_id: AgentPromptId,
    pub blocks: Vec<AgentContentBlock>,
}

#[derive(Debug, Clone)]
pub struct RespondAgentPermissionInput {
    pub connection_id: AgentConnectionId,
    pub permission_id: AgentPermissionId,
    pub response: AgentPermissionResponse,
}

#[derive(Debug, Clone)]
pub struct RespondAgentElicitationInput {
    pub connection_id: AgentConnectionId,
    pub elicitation_id: AgentElicitationId,
    pub response: AgentElicitationResponse,
}

#[derive(Debug, Clone)]
pub struct EnsureAgentSessionInput {
    pub agent_id: AgentId,
    pub launch_lock: SessionLaunchLock,
    pub workspace_id: Uuid,
    pub working_dir: PathBuf,
    pub additional_directories: Vec<PathBuf>,
    pub session_id: AgentSessionId,
    pub acp_session_id: String,
    pub auto_approve_mode: AgentAutoApproveMode,
    pub env: HashMap<String, String>,
    /// Applied at `session/new` before the first controls event (CodeG).
    pub preferences: crate::SessionControlPreferences,
}

#[derive(Debug, Clone)]
pub struct ProbeNativeProviderControlsInput {
    pub agent_id: AgentId,
    pub launch_lock: SessionLaunchLock,
    pub auto_approve_mode: AgentAutoApproveMode,
    pub env: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct ResumeAgentSessionInput {
    pub agent_id: AgentId,
    pub launch_lock: SessionLaunchLock,
    pub workspace_id: Uuid,
    pub working_dir: PathBuf,
    pub additional_directories: Vec<PathBuf>,
    pub session_id: AgentSessionId,
    pub external_session_id: String,
    pub auto_approve_mode: AgentAutoApproveMode,
    pub env: HashMap<String, String>,
    /// Applied at `session/load` / `session/resume` before the first controls event.
    pub preferences: crate::SessionControlPreferences,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RuntimeSnapshot {
    pub sequence: i64,
    pub connections: Vec<AgentConnectionSnapshot>,
    pub sessions: Vec<AgentSessionSnapshot>,
    pub prompts: Vec<AgentPromptSnapshot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<AgentPermissionRequest>,
    pub events: Vec<AgentEventEnvelope>,
}

#[derive(Debug, Clone)]
pub(super) struct RuntimeConnectionLaunch {
    pub(super) launch_lock: SessionLaunchLock,
    pub(super) auto_approve_mode: AgentAutoApproveMode,
    pub(super) env: HashMap<String, String>,
}

#[derive(Debug)]
pub(super) struct RuntimeConnection {
    pub(super) snapshot: AgentConnectionSnapshot,
    pub(super) launch: RuntimeConnectionLaunch,
    pub(super) config_stale: bool,
}

#[derive(Debug, Clone)]
pub(super) struct RuntimeSession {
    pub(super) snapshot: AgentSessionSnapshot,
    pub(super) queue: AgentPromptQueue,
    pub(super) ownership: RuntimeSessionOwnership,
    pub(super) controls: AgentSessionControlsSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RuntimeSessionOwnership {
    Owned,
    Prepared,
    Claimed,
}

#[derive(Debug, Default)]
pub(super) struct RuntimeState {
    pub(super) request_activity: HashMap<
        AgentPromptId,
        (
            crate::request_status::RequestActivity,
            chrono::DateTime<Utc>,
        ),
    >,
    pub(super) sequence: i64,
    pub(super) connections: HashMap<AgentConnectionId, RuntimeConnection>,
    pub(super) sessions: HashMap<AgentSessionId, RuntimeSession>,
    pub(super) pending_session_connections: HashMap<AgentSessionId, AgentConnectionId>,
    pub(super) prompts: HashMap<AgentPromptId, AgentPromptSnapshot>,
    pub(super) prompt_blocks: HashMap<AgentPromptId, Vec<AgentContentBlock>>,
    pub(super) prompt_display_blocks: HashMap<AgentPromptId, Vec<AgentContentBlock>>,
    pub(super) prompt_options: HashMap<AgentPromptId, PromptDispatchOptions>,
    pub(super) background_compactions: HashSet<AgentPromptId>,
    pub(super) recent_events: VecDeque<AgentEventEnvelope>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct PromptDispatchOptions {
    pub(super) mode_override: Option<String>,
    pub(super) config_overrides: Vec<AgentSessionConfigOverride>,
}

pub(super) const MAX_RECENT_EVENTS: usize = 2_000;
pub(super) const MAX_SETTLED_PROMPTS: usize = 512;
pub(super) const MAX_SETTLED_CONNECTIONS: usize = 128;
pub(super) const SESSION_PREP_MAX_RETRIES: usize = 2;
pub(super) const SESSION_PREP_RETRY_BACKOFFS_MS: [u64; SESSION_PREP_MAX_RETRIES] = [500, 1500];

pub(super) type ColdSpawnSemaphores = Arc<Mutex<HashMap<String, Arc<Semaphore>>>>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct EnsureSessionKey {
    pub(super) session_id: AgentSessionId,
}

pub(super) type EnsureSessionLocks = Arc<Mutex<HashMap<EnsureSessionKey, Arc<Mutex<()>>>>>;

/// Holds the `ensure_session` serialization lock and drops its map entry once no
/// other task references it. Pruning is best-effort: it is skipped when the map is
/// momentarily contended, and never when the mutex is still referenced — evicting a
/// referenced mutex would let the next `or_insert` mint a second lock for one key.
pub(super) struct EnsureSessionGuard {
    pub(super) locks: EnsureSessionLocks,
    pub(super) key: EnsureSessionKey,
    pub(super) guard: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl Drop for EnsureSessionGuard {
    fn drop(&mut self) {
        self.guard.take();
        let Ok(mut locks) = self.locks.try_lock() else {
            return;
        };
        if locks
            .get(&self.key)
            .is_some_and(|lock| Arc::strong_count(lock) == 1)
        {
            locks.remove(&self.key);
        }
    }
}
