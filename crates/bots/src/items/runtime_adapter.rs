//! Execution runtime seam (`WorkerExecutionAdapter`) decoupling `crates/bots` from
//! `crates/server` (`ConversationLaunchService`, `RemoteMcpForwarder`) while providing
//! a deterministic `InMemoryWorkerExecutionAdapter` for unit and integration tests.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use api_types::bot_v2::{
    BotWorkerCompletionWake, BotWorktreeStrategy, WorkspaceTopologyAgent, WorkspaceTopologyHost,
    WorkspaceTopologyProject, WorkspaceTopologySnapshot,
};
use async_trait::async_trait;
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{BotError, BotResult};

/// Resolved specification passed to [`WorkerExecutionAdapter::launch_worker`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerLaunchSpec {
    pub worker_run_id: String,
    pub bot_id: String,
    pub item_id: String,
    pub prompt: String,
    #[serde(default)]
    pub role_label: Option<String>,
    #[serde(default)]
    pub target_environment_id: Option<String>,
    #[serde(default)]
    pub target_project_id: Option<String>,
    pub worktree_strategy: BotWorktreeStrategy,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub git_branch: Option<String>,
    pub agent_id: String,
    #[serde(default)]
    pub model_id: Option<String>,
    pub completion_wake: BotWorkerCompletionWake,
    #[serde(default)]
    pub connector_grants: Vec<String>,
}

/// Runtime handle returned once a Worker conversation / delegation has been launched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerLaunchHandle {
    pub conversation_id: String,
    #[serde(default)]
    pub delegation_run_id: Option<String>,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub git_branch: Option<String>,
}

/// Outcome of routing an answer to a blocked Worker's pending permission or question prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkerRespondOutcome {
    /// Answer satisfied the pending request within caller `OrchestrationModeLimit`.
    Resolved,
    /// Request exceeded `OrchestrationModeLimit` or explicitly requested human sign-off.
    EscalateToHuman {
        reason: String,
        #[serde(default)]
        payload: Option<serde_json::Value>,
    },
}

/// Object-safe runtime seam bound in `crates/server` to `ConversationLaunchService`,
/// `ConversationSessionService`, and `RemoteMcpForwarder`.
#[async_trait]
pub trait WorkerExecutionAdapter: Send + Sync {
    async fn launch_worker(&self, spec: WorkerLaunchSpec) -> BotResult<WorkerLaunchHandle>;

    async fn inspect_conversation(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
    ) -> BotResult<(Vec<String>, Option<serde_json::Value>)>;

    async fn steer_conversation(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
        instruction: &str,
    ) -> BotResult<()>;

    async fn respond_pending_request(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
        response: serde_json::Value,
    ) -> BotResult<WorkerRespondOutcome>;

    async fn cancel_execution(
        &self,
        conversation_id: Option<&str>,
        delegation_run_id: Option<&str>,
        target_env_id: Option<&str>,
        reason: Option<&str>,
    ) -> BotResult<()>;

    async fn promote_to_user_thread(
        &self,
        conversation_id: &str,
        worktree_path: Option<&str>,
    ) -> BotResult<String>;

    async fn query_topology(&self) -> BotResult<WorkspaceTopologySnapshot>;

    /// Resumes a paused worker conversation (for example after a usage-limit window resets).
    /// Defaults to steering the existing conversation.
    async fn resume_conversation(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
        instruction: &str,
    ) -> BotResult<()> {
        self.steer_conversation(conversation_id, target_env_id, instruction)
            .await
    }
}

/// Recorded steer/resume call captured by [`InMemoryWorkerExecutionAdapter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedSteerCall {
    pub conversation_id: String,
    pub target_env_id: Option<String>,
    pub instruction: String,
}

/// Recorded cancel call captured by [`InMemoryWorkerExecutionAdapter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedCancelCall {
    pub conversation_id: Option<String>,
    pub delegation_run_id: Option<String>,
    pub target_env_id: Option<String>,
    pub reason: Option<String>,
}

/// Recorded hand-over promotion call captured by [`InMemoryWorkerExecutionAdapter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedPromoteCall {
    pub conversation_id: String,
    pub worktree_path: Option<String>,
    pub promoted_conversation_id: String,
}

#[derive(Debug, Default)]
struct InMemoryState {
    topology: WorkspaceTopologySnapshot,
    launched: Vec<WorkerLaunchSpec>,
    steered: Vec<RecordedSteerCall>,
    cancelled: Vec<RecordedCancelCall>,
    promoted: Vec<RecordedPromoteCall>,
    responses: HashMap<String, Vec<serde_json::Value>>,
    turn_summaries: HashMap<String, Vec<String>>,
    pending_questions: HashMap<String, serde_json::Value>,
    respond_outcomes: HashMap<String, VecDeque<WorkerRespondOutcome>>,
    fail_launch_by_project: HashMap<String, String>,
    fail_launch_by_role: HashMap<String, String>,
}

/// Deterministic in-memory implementation of [`WorkerExecutionAdapter`] for unit and
/// server integration testing without spawning real CLI agent processes.
#[derive(Debug, Clone)]
pub struct InMemoryWorkerExecutionAdapter {
    seq: Arc<AtomicU64>,
    state: Arc<Mutex<InMemoryState>>,
}

impl Default for InMemoryWorkerExecutionAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryWorkerExecutionAdapter {
    pub fn new() -> Self {
        let default_topology = WorkspaceTopologySnapshot {
            generated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            hosts: vec![WorkspaceTopologyHost {
                environment_id: "local".into(),
                label: "Local Host".into(),
                is_local: true,
                online: true,
            }],
            projects: vec![WorkspaceTopologyProject {
                project_id: "proj_local".into(),
                name: "Local Project".into(),
                environment_id: "local".into(),
                root_path: Some("/workspace/local-project".into()),
                default_branch: Some("main".into()),
            }],
            agents: vec![WorkspaceTopologyAgent {
                agent_id: "claude_code".into(),
                display_name: "Claude Code".into(),
                available: true,
                default_model: Some("claude-sonnet-4-5".into()),
            }],
        };

        Self {
            seq: Arc::new(AtomicU64::new(0)),
            state: Arc::new(Mutex::new(InMemoryState {
                topology: default_topology,
                ..Default::default()
            })),
        }
    }

    pub fn with_topology(self, topology: WorkspaceTopologySnapshot) -> Self {
        self.set_topology(topology);
        self
    }

    pub fn set_topology(&self, topology: WorkspaceTopologySnapshot) {
        self.state.lock().expect("adapter lock").topology = topology;
    }

    /// Programs `launch_worker` to fail whenever `spec.target_project_id == Some(project_id)`.
    pub fn fail_launch_for_project(
        &self,
        project_id: impl Into<String>,
        reason: impl Into<String>,
    ) {
        self.state
            .lock()
            .expect("adapter lock")
            .fail_launch_by_project
            .insert(project_id.into(), reason.into());
    }

    /// Programs `launch_worker` to fail whenever `spec.role_label == Some(role_label)`.
    pub fn fail_launch_for_role(&self, role_label: impl Into<String>, reason: impl Into<String>) {
        self.state
            .lock()
            .expect("adapter lock")
            .fail_launch_by_role
            .insert(role_label.into(), reason.into());
    }

    pub fn set_turn_summaries(&self, conversation_id: impl Into<String>, summaries: Vec<String>) {
        self.state
            .lock()
            .expect("adapter lock")
            .turn_summaries
            .insert(conversation_id.into(), summaries);
    }

    pub fn set_pending_question(
        &self,
        conversation_id: impl Into<String>,
        question: Option<serde_json::Value>,
    ) {
        let mut guard = self.state.lock().expect("adapter lock");
        match question {
            Some(q) => {
                guard.pending_questions.insert(conversation_id.into(), q);
            }
            None => {
                guard.pending_questions.remove(&conversation_id.into());
            }
        }
    }

    /// Enqueues the next [`WorkerRespondOutcome`] returned for `conversation_id`.
    pub fn enqueue_respond_outcome(
        &self,
        conversation_id: impl Into<String>,
        outcome: WorkerRespondOutcome,
    ) {
        self.state
            .lock()
            .expect("adapter lock")
            .respond_outcomes
            .entry(conversation_id.into())
            .or_default()
            .push_back(outcome);
    }

    pub fn launched_specs(&self) -> Vec<WorkerLaunchSpec> {
        self.state.lock().expect("adapter lock").launched.clone()
    }

    pub fn steered_calls(&self) -> Vec<RecordedSteerCall> {
        self.state.lock().expect("adapter lock").steered.clone()
    }

    pub fn cancelled_calls(&self) -> Vec<RecordedCancelCall> {
        self.state.lock().expect("adapter lock").cancelled.clone()
    }

    pub fn promoted_calls(&self) -> Vec<RecordedPromoteCall> {
        self.state.lock().expect("adapter lock").promoted.clone()
    }

    pub fn recorded_responses(&self, conversation_id: &str) -> Vec<serde_json::Value> {
        self.state
            .lock()
            .expect("adapter lock")
            .responses
            .get(conversation_id)
            .cloned()
            .unwrap_or_default()
    }
}

#[async_trait]
impl WorkerExecutionAdapter for InMemoryWorkerExecutionAdapter {
    async fn launch_worker(&self, spec: WorkerLaunchSpec) -> BotResult<WorkerLaunchHandle> {
        let mut guard = self.state.lock().expect("adapter lock");

        if let Some(ref project_id) = spec.target_project_id
            && let Some(err) = guard.fail_launch_by_project.get(project_id)
        {
            return Err(BotError::Internal(anyhow::anyhow!("{err}")));
        }

        if let Some(ref role_label) = spec.role_label
            && let Some(err) = guard.fail_launch_by_role.get(role_label)
        {
            return Err(BotError::Internal(anyhow::anyhow!("{err}")));
        }

        let n = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let env_prefix = spec
            .target_environment_id
            .as_deref()
            .filter(|env| !env.is_empty() && *env != "local");

        let conversation_id = match env_prefix {
            Some(env) => format!("remote-{env}-conv-{n}"),
            None => format!("local-conv-{n}"),
        };
        let delegation_run_id = Some(format!("del-{n}"));

        let git_branch = spec
            .git_branch
            .clone()
            .or_else(|| match spec.worktree_strategy {
                BotWorktreeStrategy::NewWorktree => Some(format!("bot/worker-{n}")),
                BotWorktreeStrategy::ExistingWorktree | BotWorktreeStrategy::Root => {
                    Some("main".into())
                }
                BotWorktreeStrategy::Scratch => None,
            });

        let worktree_path = spec.worktree_path.clone().or_else(|| {
            let proj = spec.target_project_id.as_deref().unwrap_or("default");
            match spec.worktree_strategy {
                BotWorktreeStrategy::NewWorktree => Some(match env_prefix {
                    Some(env) => format!("/remote/{env}/worktrees/{proj}/worker-{n}"),
                    None => format!("/worktrees/{proj}/worker-{n}"),
                }),
                BotWorktreeStrategy::Root => Some(format!("/projects/{proj}")),
                BotWorktreeStrategy::Scratch => Some(format!("/scratch/worker-{n}")),
                BotWorktreeStrategy::ExistingWorktree => None,
            }
        });

        guard.turn_summaries.insert(
            conversation_id.clone(),
            vec![format!("Dispatched: {}", spec.prompt)],
        );
        guard.launched.push(spec);

        Ok(WorkerLaunchHandle {
            conversation_id,
            delegation_run_id,
            worktree_path,
            git_branch,
        })
    }

    async fn inspect_conversation(
        &self,
        conversation_id: &str,
        _target_env_id: Option<&str>,
    ) -> BotResult<(Vec<String>, Option<serde_json::Value>)> {
        let guard = self.state.lock().expect("adapter lock");
        let summaries = guard
            .turn_summaries
            .get(conversation_id)
            .cloned()
            .unwrap_or_default();
        let pending = guard.pending_questions.get(conversation_id).cloned();
        Ok((summaries, pending))
    }

    async fn steer_conversation(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
        instruction: &str,
    ) -> BotResult<()> {
        let mut guard = self.state.lock().expect("adapter lock");
        guard.steered.push(RecordedSteerCall {
            conversation_id: conversation_id.to_string(),
            target_env_id: target_env_id.map(str::to_string),
            instruction: instruction.to_string(),
        });
        guard
            .turn_summaries
            .entry(conversation_id.to_string())
            .or_default()
            .push(format!("Steer: {instruction}"));
        Ok(())
    }

    async fn respond_pending_request(
        &self,
        conversation_id: &str,
        _target_env_id: Option<&str>,
        response: serde_json::Value,
    ) -> BotResult<WorkerRespondOutcome> {
        let mut guard = self.state.lock().expect("adapter lock");
        guard
            .responses
            .entry(conversation_id.to_string())
            .or_default()
            .push(response);

        let outcome = guard
            .respond_outcomes
            .get_mut(conversation_id)
            .and_then(VecDeque::pop_front)
            .unwrap_or(WorkerRespondOutcome::Resolved);

        if matches!(outcome, WorkerRespondOutcome::Resolved) {
            guard.pending_questions.remove(conversation_id);
        }
        Ok(outcome)
    }

    async fn cancel_execution(
        &self,
        conversation_id: Option<&str>,
        delegation_run_id: Option<&str>,
        target_env_id: Option<&str>,
        reason: Option<&str>,
    ) -> BotResult<()> {
        self.state
            .lock()
            .expect("adapter lock")
            .cancelled
            .push(RecordedCancelCall {
                conversation_id: conversation_id.map(str::to_string),
                delegation_run_id: delegation_run_id.map(str::to_string),
                target_env_id: target_env_id.map(str::to_string),
                reason: reason.map(str::to_string),
            });
        Ok(())
    }

    async fn promote_to_user_thread(
        &self,
        conversation_id: &str,
        worktree_path: Option<&str>,
    ) -> BotResult<String> {
        let promoted_conversation_id = format!("user-thread-{conversation_id}");
        self.state
            .lock()
            .expect("adapter lock")
            .promoted
            .push(RecordedPromoteCall {
                conversation_id: conversation_id.to_string(),
                worktree_path: worktree_path.map(str::to_string),
                promoted_conversation_id: promoted_conversation_id.clone(),
            });
        Ok(promoted_conversation_id)
    }

    async fn query_topology(&self) -> BotResult<WorkspaceTopologySnapshot> {
        let mut snapshot = self.state.lock().expect("adapter lock").topology.clone();
        if snapshot.generated_at.is_empty() {
            snapshot.generated_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        }
        Ok(snapshot)
    }
}
