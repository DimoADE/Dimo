use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Arc,
};

use agents::{
    AgentContentBlock, AgentId, AgentRuntime, ConversationInputPayload,
    ConversationSteeringDeliveryMode, SessionLaunchLock, conversation::ContinuationPolicy,
    runtime_event_channel,
};
use conversations::{
    AgentRuntimeLaunchSettings, ConversationContext, ConversationHost, ConversationInputControl,
    ConversationInputStatus, ConversationServiceError, ConversationSessionService,
    ConversationStartTurnInput, ConversationSteerInput, ConversationSteeringStatus,
    SubmitConversationInput,
};
use db::models::{
    conversation::{ConversationAgentBindingRecord, ConversationRecord, CreateConversationRecord},
    conversation_turn::ConversationTurnRecord,
    project::{CreateProject, Project},
    task::{CreateTask, Task},
    workspace::{CreateWorkspace, Workspace},
    workspace_repo::RepoWithTargetBranch,
};
use deployment::Deployment;
use local_deployment::LocalDeployment;
use sqlx::SqlitePool;
use tokio::sync::Mutex;
use uuid::Uuid;

struct SteeringFixtureHost {
    steering_env: Option<String>,
}

#[async_trait::async_trait]
impl ConversationHost for SteeringFixtureHost {
    fn resolve_working_dir(
        &self,
        _: &Workspace,
        container: &str,
        _: &[RepoWithTargetBranch],
    ) -> Option<String> {
        Some(container.into())
    }

    fn resolve_additional_directories(
        &self,
        _: &Workspace,
        _: &str,
        _: &[RepoWithTargetBranch],
        _: &str,
    ) -> Vec<PathBuf> {
        Vec::new()
    }

    async fn build_prompt_blocks(
        &self,
        _: &str,
        text: String,
        _: &[String],
        file_refs: &[agents::ConversationFileRef],
    ) -> Result<Vec<AgentContentBlock>, ConversationServiceError> {
        let mut blocks = vec![AgentContentBlock::Text { text }];
        for file_ref in file_refs {
            blocks.push(AgentContentBlock::Resource {
                uri: format!("file:///{}", file_ref.path),
                title: Some(file_ref.path.clone()),
            });
        }
        Ok(blocks)
    }

    async fn launch_settings(
        &self,
        _: &SqlitePool,
        agent: &AgentId,
    ) -> Result<AgentRuntimeLaunchSettings, ConversationServiceError> {
        let mut env = HashMap::new();
        if let Some(mode) = &self.steering_env {
            env.insert("DIMO_IN_MEMORY_STEERING".to_string(), mode.clone());
        }
        Ok(AgentRuntimeLaunchSettings {
            auto_approve_mode: agents::AgentAutoApproveMode::Off,
            env,
            launch_lock: SessionLaunchLock {
                agent_id: agent.clone(),
                absolute_acp_program: std::env::temp_dir().join("fixture-acp"),
                args: Vec::new(),
                env: BTreeMap::new(),
                runtime_version: "fixture".into(),
                acp_version: "fixture".into(),
            },
        })
    }
}

struct SteeringFixture {
    _data: tempfile::TempDir,
    _work: tempfile::TempDir,
    _event_task: tokio::task::JoinHandle<()>,
    ctx: ConversationContext,
    service: ConversationSessionService,
    inputs: ConversationInputControl,
    conversation: Uuid,
    workspace: Uuid,
}

impl Drop for SteeringFixture {
    fn drop(&mut self) {
        self._event_task.abort();
    }
}

impl SteeringFixture {
    async fn new(steering_env: Option<&str>) -> Self {
        let data = tempfile::tempdir().expect("temp data dir");
        let work = tempfile::tempdir().expect("temp work dir");
        let deployment = Arc::new(
            LocalDeployment::new_at(data.path())
                .await
                .expect("local deployment"),
        );
        let pool = &deployment.db().pool;
        let project = Project::create(
            pool,
            &CreateProject {
                name: "steering-test".into(),
                root_path: work.path().to_string_lossy().into(),
                ..Default::default()
            },
            Uuid::new_v4(),
        )
        .await
        .expect("create project");
        let task = Task::create(
            pool,
            &CreateTask::from_title_description(project.id, "steering-test".into(), None),
            Uuid::new_v4(),
        )
        .await
        .expect("create task");
        let workspace = Workspace::create(
            pool,
            &CreateWorkspace {
                project_id: project.id,
                parent_workspace_id: None,
                branch: "main".into(),
                container_ref: Some(work.path().to_string_lossy().into()),
                use_worktree: false,
                agent_working_dir: Some(work.path().to_string_lossy().into()),
            },
            Uuid::new_v4(),
            task.id,
        )
        .await
        .expect("create workspace");
        let conversation = Uuid::new_v4();
        ConversationRecord::create(
            pool,
            conversation,
            CreateConversationRecord {
                workspace_id: workspace.id,
                task_id: None,
                title: None,
                initial_prompt: None,
                status: None,
                executor: Some("codex"),
            },
        )
        .await
        .expect("create conversation");

        let event_publisher = Arc::new(conversations::NoopConversationEventPublisher);
        let (event_sink, event_rx) = runtime_event_channel();
        let runtime = Arc::new(AgentRuntime::new_with_driver(event_sink, false));
        let ctx = ConversationContext {
            deployment: deployment.clone(),
            agent_runtime: runtime,
            turn_locks: Arc::new(Mutex::new(HashMap::new())),
            runtime_states: Default::default(),
            row_projectors: Default::default(),
            input_edit_locks: Default::default(),
            host: Arc::new(SteeringFixtureHost {
                steering_env: steering_env.map(str::to_string),
            }),
            event_publisher: event_publisher.clone(),
        };
        let event_task = conversations::start_agent_event_persistence(ctx.clone(), event_rx);
        let inputs = ConversationInputControl::with_publisher(pool.clone(), event_publisher);
        Self {
            _data: data,
            _work: work,
            _event_task: event_task,
            service: ConversationSessionService::new(ctx.clone()),
            inputs,
            ctx,
            conversation,
            workspace: workspace.id,
        }
    }

    fn start_input(&self, text: &str) -> ConversationStartTurnInput {
        ConversationStartTurnInput {
            continuation_policy: Some(ContinuationPolicy::Portable),
            expected_binding_revision: None,
            agent_id: AgentId::parse("codex").expect("agent id"),
            workspace_id: self.workspace,
            conversation_id: self.conversation,
            executor_profile_id: None,
            text: text.into(),
            display_text: None,
            images: Vec::new(),
            mode_override: None,
            config_overrides: Vec::new(),
            workflow_refs: Vec::new(),
            file_refs: Vec::new(),
            internal_prompt_contributions: Vec::new(),
            queued_input_claim: None,
            operation_id: Some(Uuid::new_v4()),
            collaboration_origin: None,
            provider_instance_id: None,
            visibility: agents::ConversationInputVisibility::User,
            internal_event_kind: None,
        }
    }

    fn queue_payload(&self, text: &str) -> ConversationInputPayload {
        ConversationInputPayload {
            continuation_policy: None,
            expected_binding_revision: None,
            agent_id: AgentId::parse("codex").expect("agent id"),
            workspace_id: self.workspace,
            executor_profile_id: None,
            text: text.into(),
            display_text: None,
            images: Vec::new(),
            mode_override: None,
            config_overrides: Vec::new(),
            workflow_refs: Vec::new(),
            file_refs: Vec::new(),
            internal_prompt_contributions: Vec::new(),
            collaboration_origin: None,
            provider_instance_id: None,
            visibility: agents::ConversationInputVisibility::User,
            internal_event_kind: None,
        }
    }
}

#[tokio::test]
async fn non_native_engine_steer_cancels_active_turn_and_restarts_immediately() {
    let fx = SteeringFixture::new(None).await;
    let pool = &fx.ctx.deployment.db().pool;

    let (initial, _) = fx
        .service
        .start_turn(fx.start_input("initial prompt"))
        .await
        .expect("start initial turn");
    assert_eq!(initial.status, "running");

    let op_id = Uuid::new_v4();
    let receipt = fx
        .service
        .steer(ConversationSteerInput {
            conversation_id: fx.conversation,
            operation_id: op_id,
            expected_turn_id: initial.turn_id,
            text: "steered follow-up".into(),
            display_text: None,
            images: Vec::new(),
            file_refs: Vec::new(),
            mode_override: None,
            config_overrides: Vec::new(),
            principal: serde_json::json!({ "kind": "local_desktop" }),
            promoted_input_id: None,
            promoted_input_expected_revision: None,
            allow_interrupt_restart: true,
        })
        .await
        .expect("interrupt_restart steer");

    assert_eq!(receipt.status, ConversationSteeringStatus::Accepted);
    assert_eq!(
        receipt.delivery_mode,
        Some(ConversationSteeringDeliveryMode::InterruptRestart)
    );
    let restarted_turn_id = receipt
        .restarted_turn_id
        .expect("restarted turn id must be populated");
    assert_ne!(restarted_turn_id, initial.turn_id);

    let old_turn = ConversationTurnRecord::find_by_id(pool, initial.turn_id)
        .await
        .expect("query old turn")
        .expect("old turn exists");
    assert_eq!(old_turn.status, "cancelled");

    let new_turn = ConversationTurnRecord::find_by_id(pool, restarted_turn_id)
        .await
        .expect("query new turn")
        .expect("new turn exists");
    assert_eq!(new_turn.status, "running");
    assert_eq!(new_turn.text_preview.as_deref(), Some("steered follow-up"));

    // Idempotent retry with the same operation_id returns identical receipt and creates no extra turn.
    let turns_before = ConversationTurnRecord::list_for_conversation(pool, fx.conversation)
        .await
        .expect("list turns")
        .len();
    let retry_receipt = fx
        .service
        .steer(ConversationSteerInput {
            conversation_id: fx.conversation,
            operation_id: op_id,
            expected_turn_id: initial.turn_id,
            text: "steered follow-up".into(),
            display_text: None,
            images: Vec::new(),
            file_refs: Vec::new(),
            mode_override: None,
            config_overrides: Vec::new(),
            principal: serde_json::json!({ "kind": "local_desktop" }),
            promoted_input_id: None,
            promoted_input_expected_revision: None,
            allow_interrupt_restart: true,
        })
        .await
        .expect("retry steer");
    assert_eq!(retry_receipt, receipt);
    let turns_after = ConversationTurnRecord::list_for_conversation(pool, fx.conversation)
        .await
        .expect("list turns")
        .len();
    assert_eq!(turns_after, turns_before);
}

#[tokio::test]
async fn promoting_third_queued_message_on_non_native_engine_dispatches_msg3_before_msg1_and_msg2()
{
    let fx = SteeringFixture::new(None).await;
    let pool = &fx.ctx.deployment.db().pool;

    let (initial, _) = fx
        .service
        .start_turn(fx.start_input("turn 1"))
        .await
        .expect("start turn 1");

    let msg1 = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("Msg 1"),
            principal: serde_json::json!({ "kind": "local_desktop" }),
        })
        .await
        .expect("queue Msg 1");
    let msg2 = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("Msg 2"),
            principal: serde_json::json!({ "kind": "local_desktop" }),
        })
        .await
        .expect("queue Msg 2");
    let msg3 = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("Msg 3"),
            principal: serde_json::json!({ "kind": "local_desktop" }),
        })
        .await
        .expect("queue Msg 3");

    let receipt = fx
        .service
        .steer(ConversationSteerInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            expected_turn_id: initial.turn_id,
            text: "Msg 3".into(),
            display_text: None,
            images: Vec::new(),
            file_refs: Vec::new(),
            mode_override: None,
            config_overrides: Vec::new(),
            principal: serde_json::json!({ "kind": "local_desktop" }),
            promoted_input_id: Some(msg3.id),
            promoted_input_expected_revision: Some(msg3.revision),
            allow_interrupt_restart: true,
        })
        .await
        .expect("promote Msg 3 to interrupt_restart steer");

    assert_eq!(receipt.status, ConversationSteeringStatus::Accepted);
    assert_eq!(
        receipt.delivery_mode,
        Some(ConversationSteeringDeliveryMode::InterruptRestart)
    );
    let restarted_turn_id = receipt.restarted_turn_id.expect("restarted turn id");

    let msg3_after = fx
        .inputs
        .find(fx.conversation, msg3.id)
        .await
        .expect("find Msg 3");
    assert_eq!(msg3_after.status, ConversationInputStatus::Dispatched);
    assert_eq!(msg3_after.turn_id, Some(restarted_turn_id));

    let active_turn = ConversationTurnRecord::find_by_id(pool, restarted_turn_id)
        .await
        .expect("query restarted turn")
        .expect("restarted turn exists");
    assert_eq!(active_turn.text_preview.as_deref(), Some("Msg 3"));
    assert_eq!(active_turn.status, "running");

    let remaining_queued: Vec<_> = fx
        .inputs
        .list(fx.conversation)
        .await
        .expect("list inputs")
        .into_iter()
        .filter(|item| item.status == ConversationInputStatus::Queued)
        .collect();
    assert_eq!(remaining_queued.len(), 2);
    assert_eq!(remaining_queued[0].id, msg1.id);
    assert_eq!(remaining_queued[1].id, msg2.id);
}

#[tokio::test]
async fn native_engine_steer_injects_without_interrupt_and_consumes_promoted_queue_item() {
    let fx = SteeringFixture::new(Some("1")).await;
    let pool = &fx.ctx.deployment.db().pool;

    let (initial, _) = fx
        .service
        .start_turn(fx.start_input("turn 1"))
        .await
        .expect("start turn 1");

    let msg1 = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("Msg 1"),
            principal: serde_json::json!({ "kind": "local_desktop" }),
        })
        .await
        .expect("queue Msg 1");
    let msg2 = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("Msg 2"),
            principal: serde_json::json!({ "kind": "local_desktop" }),
        })
        .await
        .expect("queue Msg 2");

    let receipt = fx
        .service
        .steer(ConversationSteerInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            expected_turn_id: initial.turn_id,
            text: "Msg 2".into(),
            display_text: None,
            images: Vec::new(),
            file_refs: Vec::new(),
            mode_override: None,
            config_overrides: Vec::new(),
            principal: serde_json::json!({ "kind": "local_desktop" }),
            promoted_input_id: Some(msg2.id),
            promoted_input_expected_revision: Some(msg2.revision),
            allow_interrupt_restart: true,
        })
        .await
        .expect("native steer Msg 2");

    assert_eq!(receipt.status, ConversationSteeringStatus::Accepted);
    assert_eq!(
        receipt.delivery_mode,
        Some(ConversationSteeringDeliveryMode::Native)
    );
    assert_eq!(receipt.restarted_turn_id, None);

    // Original turn is still running without interruption!
    let turn1 = ConversationTurnRecord::find_by_id(pool, initial.turn_id)
        .await
        .expect("query turn 1")
        .expect("turn 1 exists");
    assert_eq!(turn1.status, "running");

    // Msg 2 was consumed (cancelled) from the queue; Msg 1 remains queued.
    let msg2_after = fx
        .inputs
        .find(fx.conversation, msg2.id)
        .await
        .expect("find Msg 2");
    assert_eq!(msg2_after.status, ConversationInputStatus::Cancelled);

    let msg1_after = fx
        .inputs
        .find(fx.conversation, msg1.id)
        .await
        .expect("find Msg 1");
    assert_eq!(msg1_after.status, ConversationInputStatus::Queued);

    // Once turn 1 ends, Msg 1 automatically dispatches next (and Msg 2 is not re-sent).
    fx.service
        .cancel_turn(fx.conversation, Some("finish_turn_1".into()))
        .await
        .expect("end turn 1");

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let current_msg1 = fx
            .inputs
            .find(fx.conversation, msg1.id)
            .await
            .expect("poll Msg 1");
        if current_msg1.status == ConversationInputStatus::Dispatched {
            assert!(current_msg1.turn_id.is_some());
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "Msg 1 should dispatch after turn 1 finishes"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn rpc_steering_unsupported_falls_back_to_interrupt_restart_when_allowed() {
    let fx = SteeringFixture::new(Some("rpc_unsupported")).await;

    let (initial, _) = fx
        .service
        .start_turn(fx.start_input("turn 1"))
        .await
        .expect("start turn 1");

    let receipt = fx
        .service
        .steer(ConversationSteerInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            expected_turn_id: initial.turn_id,
            text: "fallback steer".into(),
            display_text: None,
            images: Vec::new(),
            file_refs: Vec::new(),
            mode_override: None,
            config_overrides: Vec::new(),
            principal: serde_json::json!({ "kind": "local_desktop" }),
            promoted_input_id: None,
            promoted_input_expected_revision: None,
            allow_interrupt_restart: true,
        })
        .await
        .expect("fallback steer");

    assert_eq!(receipt.status, ConversationSteeringStatus::Accepted);
    assert_eq!(
        receipt.delivery_mode,
        Some(ConversationSteeringDeliveryMode::InterruptRestart)
    );
    assert!(receipt.restarted_turn_id.is_some());
}

#[tokio::test]
async fn submit_and_dispatch_pre_turn_failure_returns_err_and_cancels_input_without_stranding_queue()
 {
    let fx = SteeringFixture::new(None).await;

    let mut bad_input = fx.start_input("trigger pre-turn failure");
    bad_input.workspace_id = Uuid::new_v4();
    let err = fx
        .service
        .submit_and_dispatch(bad_input, "user")
        .await
        .expect_err("missing workspace must propagate pre-turn NotFound error");
    assert!(
        matches!(err, ConversationServiceError::NotFound(_)),
        "expected NotFound, got: {err:?}"
    );

    let items = fx.inputs.list(fx.conversation).await.expect("list inputs");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].status, ConversationInputStatus::Cancelled);

    // Subsequent valid prompt must dispatch normally instead of stalling behind a stranded queue row.
    let next = fx
        .service
        .submit_and_dispatch(fx.start_input("valid follow-up"), "user")
        .await
        .expect("subsequent valid submit_and_dispatch");
    assert!(next.turn.is_some());
}

#[tokio::test]
async fn interrupt_restart_steer_preserves_display_text_file_refs_and_control_overrides() {
    let fx = SteeringFixture::new(None).await;
    let pool = &fx.ctx.deployment.db().pool;

    let (initial, _) = fx
        .service
        .start_turn(fx.start_input("turn 1"))
        .await
        .expect("start turn 1");

    let file_refs = vec![agents::ConversationFileRef {
        path: "src/lib.rs".into(),
        start_line: Some(1),
        end_line: Some(10),
    }];
    let config_overrides = vec![agents::AgentSessionConfigOverride {
        key: "reasoning_effort".into(),
        value: "high".into(),
    }];

    let receipt = fx
        .service
        .steer(ConversationSteerInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            expected_turn_id: initial.turn_id,
            text: "expanded @src/lib.rs check this".into(),
            display_text: Some("[@:src/lib.rs](src/lib.rs) check this".into()),
            images: Vec::new(),
            file_refs: file_refs.clone(),
            mode_override: Some("plan".into()),
            config_overrides: config_overrides.clone(),
            principal: serde_json::json!({ "kind": "local_desktop" }),
            promoted_input_id: None,
            promoted_input_expected_revision: None,
            allow_interrupt_restart: true,
        })
        .await
        .expect("interrupt_restart steer with display_text, file_refs, and overrides");

    let restarted_turn_id = receipt.restarted_turn_id.expect("restarted turn id");
    let dispatched = fx
        .inputs
        .list(fx.conversation)
        .await
        .expect("list inputs")
        .into_iter()
        .find(|item| item.turn_id == Some(restarted_turn_id))
        .expect("dispatched restarted input exists");

    assert_eq!(
        dispatched.payload.display_text.as_deref(),
        Some("[@:src/lib.rs](src/lib.rs) check this")
    );
    assert_eq!(dispatched.payload.file_refs, file_refs);
    assert_eq!(dispatched.payload.mode_override.as_deref(), Some("plan"));
    assert_eq!(dispatched.payload.config_overrides, config_overrides);

    let active_binding =
        ConversationAgentBindingRecord::active_for_conversation(pool, fx.conversation)
            .await
            .expect("query active binding")
            .expect("active binding exists");
    assert_eq!(active_binding.current_mode.as_deref(), Some("plan"));
    assert!(
        active_binding
            .config_selection_json
            .contains("\"reasoning_effort\":\"high\""),
        "expected reasoning_effort in config_selection_json: {}",
        active_binding.config_selection_json
    );

    let user_input_json: String = sqlx::query_scalar(
        "SELECT normalized_json FROM conversation_events
         WHERE conversation_id = ? AND turn_id = ? AND event_kind = 'user_turn_created'
         ORDER BY sequence DESC LIMIT 1",
    )
    .bind(fx.conversation)
    .bind(restarted_turn_id)
    .fetch_one(pool)
    .await
    .expect("restarted turn user_turn_created event");
    assert!(
        user_input_json.contains("[@:src/lib.rs](src/lib.rs) check this"),
        "user_turn_created event must preserve display_text: {user_input_json}"
    );
    assert!(
        user_input_json.contains("\"kind\":\"resource\"")
            && user_input_json.contains("\"uri\":\"src/lib.rs\""),
        "user_turn_created event must include file_ref resource block: {user_input_json}"
    );
}

#[tokio::test]
async fn set_session_mode_and_config_before_first_bind_persist_selection_and_emit_events() {
    let fx = SteeringFixture::new(None).await;
    let pool = &fx.ctx.deployment.db().pool;

    fx.service
        .set_session_mode(fx.conversation, "plan".into())
        .await
        .expect("set_session_mode before first bind");

    fx.service
        .set_session_config_option(fx.conversation, "reasoning_effort".into(), "high".into())
        .await
        .expect("set_session_config_option before first bind");

    let active_binding =
        ConversationAgentBindingRecord::active_for_conversation(pool, fx.conversation)
            .await
            .expect("query active binding")
            .expect("binding opened for pre-bind control selection");
    assert_eq!(active_binding.agent_id.as_str(), "codex");
    assert_eq!(active_binding.current_mode.as_deref(), Some("plan"));
    assert!(
        active_binding
            .config_selection_json
            .contains("\"reasoning_effort\":\"high\""),
        "expected reasoning_effort in config_selection_json: {}",
        active_binding.config_selection_json
    );

    let event_kinds: Vec<String> = sqlx::query_scalar(
        "SELECT event_kind FROM conversation_events WHERE conversation_id = ? ORDER BY sequence ASC",
    )
    .bind(fx.conversation)
    .fetch_all(pool)
    .await
    .expect("query conversation_events");
    assert!(
        event_kinds.iter().any(|k| k == "session_mode_updated"),
        "expected session_mode_updated in {event_kinds:?}"
    );
    assert!(
        event_kinds
            .iter()
            .any(|k| k == "session_config_options_updated"),
        "expected session_config_options_updated in {event_kinds:?}"
    );
}

#[tokio::test]
async fn reload_session_controls_does_not_drop_live_connection_during_active_turn() {
    let fx = SteeringFixture::new(Some("native")).await;
    let pool = &fx.ctx.deployment.db().pool;
    let session_id = agents::AgentSessionId(fx.conversation);

    // Start a turn that stays running on the live connection.
    let (started, _) = fx
        .service
        .start_turn(fx.start_input("hold turn open"))
        .await
        .expect("start active turn");
    assert_eq!(started.status, "running");

    let live_conn_before = fx
        .ctx
        .agent_runtime
        .live_connection_id(session_id)
        .await
        .expect("live connection for active turn");

    // A queued or manual `reload: true` request arriving while the turn is running
    // must NOT drop the healthy connection and fail the turn with connection_closed.
    fx.service
        .ensure_session_controls_with_reload(fx.conversation, true)
        .await
        .expect("reload during active turn returns live controls");

    let live_conn_after = fx
        .ctx
        .agent_runtime
        .live_connection_id(session_id)
        .await
        .expect("connection must still be live");
    assert_eq!(
        live_conn_after, live_conn_before,
        "reload must not replace a healthy connection while a turn is actively running"
    );

    let turn_after = ConversationTurnRecord::find_by_id(pool, started.turn_id)
        .await
        .expect("load turn")
        .expect("turn exists");
    assert_eq!(
        turn_after.status, "running",
        "active turn must remain running after reload attempt"
    );

    let failed_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_events WHERE conversation_id = ? AND event_kind = 'turn_failed'",
    )
    .bind(fx.conversation)
    .fetch_one(pool)
    .await
    .expect("count turn_failed events");
    assert_eq!(failed_events, 0, "reload must not emit turn_failed");

    // Once the turn is cancelled/settled, `reload: true` must still drop and replace the connection.
    fx.service
        .cancel_turn(fx.conversation, None)
        .await
        .expect("cancel active turn");

    fx.service
        .ensure_session_controls_with_reload(fx.conversation, true)
        .await
        .expect("reload after turn settles");

    let live_conn_reloaded = fx
        .ctx
        .agent_runtime
        .live_connection_id(session_id)
        .await
        .expect("new connection after idle reload");
    assert_ne!(
        live_conn_reloaded, live_conn_before,
        "reload must still replace the connection once no turn is active"
    );
}

#[tokio::test]
async fn lazy_bind_after_idle_close_persists_connecting_status_for_conversation() {
    let fx = SteeringFixture::new(Some("native")).await;
    let pool = &fx.ctx.deployment.db().pool;
    let session_id = agents::AgentSessionId(fx.conversation);

    let (first, _) = fx
        .service
        .start_turn(fx.start_input("first turn"))
        .await
        .expect("start first turn");
    fx.service
        .cancel_turn(fx.conversation, None)
        .await
        .expect("settle first turn");
    let first_conn = fx
        .ctx
        .agent_runtime
        .live_connection_id(session_id)
        .await
        .expect("first connection");

    // Simulate idle sweep closing the connection before the next turn.
    fx.ctx
        .agent_runtime
        .disconnect(first_conn)
        .await
        .expect("disconnect idle connection");

    let seq_before: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(sequence), 0) FROM conversation_events WHERE conversation_id = ?",
    )
    .bind(fx.conversation)
    .fetch_one(pool)
    .await
    .expect("query max sequence");

    let (second, _) = fx
        .service
        .start_turn(fx.start_input("second turn after idle"))
        .await
        .expect("start second turn");
    assert_ne!(second.turn_id, first.turn_id);

    // Wait briefly for the async runtime_events persistence task to flush.
    let mut saw_connecting = false;
    for _ in 0..40 {
        let payloads: Vec<String> = sqlx::query_scalar(
            "SELECT normalized_json FROM conversation_events WHERE conversation_id = ? AND sequence > ? AND event_kind = 'agent_connection_status_changed' ORDER BY sequence ASC",
        )
        .bind(fx.conversation)
        .bind(seq_before)
        .fetch_all(pool)
        .await
        .expect("query connection status events");
        if payloads
            .iter()
            .any(|json| json.contains("\"status\":\"connecting\""))
        {
            saw_connecting = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        saw_connecting,
        "lazy bind after idle disconnect must persist a session-scoped connecting status event"
    );

    fx.service
        .cancel_turn(fx.conversation, None)
        .await
        .expect("cleanup second turn");
}

#[tokio::test]
async fn editing_head_queued_input_blocks_dispatch_and_trailing_items_until_edit_finishes() {
    let fx = SteeringFixture::new(None).await;

    let (first_turn, _) = fx
        .service
        .start_turn(fx.start_input("turn 1"))
        .await
        .expect("start turn 1");
    assert_eq!(first_turn.status, "running");

    // Enqueue two messages behind the active turn.
    let msg1 = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("queued msg 1"),
            principal: serde_json::json!({ "kind": "local_desktop" }),
        })
        .await
        .expect("submit msg 1");
    let msg2 = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("queued msg 2"),
            principal: serde_json::json!({ "kind": "local_desktop" }),
        })
        .await
        .expect("submit msg 2");

    // Start editing the head queued message while turn 1 is still running.
    let locked = fx
        .service
        .set_input_editing(fx.conversation, msg1.id, true, None)
        .await
        .expect("lock msg 1 for editing");
    assert!(locked.is_editing);
    assert!(
        !locked.blocked_by_edit,
        "not blocked yet while turn 1 is still running"
    );

    // End turn 1 and trigger queue dispatch: neither msg1 nor msg2 may dispatch.
    fx.service
        .cancel_turn(fx.conversation, None)
        .await
        .expect("end turn 1");
    let dispatched = fx
        .service
        .dispatch_next_queued_input(fx.conversation)
        .await
        .expect("dispatch while head is being edited");
    assert!(
        dispatched.is_none(),
        "queue must not dispatch msg1 or jump ahead to msg2 while msg1 is being edited"
    );

    // Both msg1 (editing head) and msg2 (trailing) must remain queued and report blocked_by_edit.
    let mut listed = fx.inputs.list(fx.conversation).await.expect("list inputs");
    fx.service
        .annotate_inputs_with_edit_state(fx.conversation, &mut listed)
        .await
        .expect("annotate edit state");
    let view1 = listed.iter().find(|i| i.id == msg1.id).expect("msg1");
    let view2 = listed.iter().find(|i| i.id == msg2.id).expect("msg2");
    assert_eq!(view1.status, ConversationInputStatus::Queued);
    assert!(view1.is_editing);
    assert!(view1.blocked_by_edit);
    assert_eq!(view2.status, ConversationInputStatus::Queued);
    assert!(!view2.is_editing);
    assert!(view2.blocked_by_edit);

    // Finish editing msg1 (update payload + release edit lock) -> msg1 dispatches now.
    let updated = fx
        .inputs
        .update(conversations::UpdateConversationInput {
            conversation_id: fx.conversation,
            input_id: msg1.id,
            operation_id: Uuid::new_v4(),
            expected_revision: msg1.revision,
            payload: fx.queue_payload("queued msg 1 edited"),
            delay_seconds: None,
        })
        .await
        .expect("update msg1");
    fx.service.unlock_input_edit(fx.conversation, msg1.id);
    let dispatched_turn = fx
        .service
        .dispatch_next_queued_input(fx.conversation)
        .await
        .expect("dispatch after edit finished");

    // A background dispatcher may have claimed msg1 first.
    let after_msg1 = fx
        .inputs
        .find(fx.conversation, updated.id)
        .await
        .expect("find msg1");
    let turn_id = after_msg1
        .turn_id
        .expect("msg1 must dispatch once edit finishes");
    assert_ne!(turn_id, first_turn.turn_id);
    if let Some(turn) = dispatched_turn {
        assert_eq!(turn.turn_id, turn_id);
    }
    let turn = ConversationTurnRecord::find_by_id(&fx.ctx.deployment.db().pool, turn_id)
        .await
        .expect("query msg1 turn")
        .expect("msg1 turn exists");
    assert_eq!(turn.text_preview.as_deref(), Some("queued msg 1 edited"));
    let after_msg2 = fx
        .inputs
        .find(fx.conversation, msg2.id)
        .await
        .expect("find msg2");
    assert_eq!(after_msg1.status, ConversationInputStatus::Dispatched);
    assert_eq!(after_msg1.payload.text, "queued msg 1 edited");
    assert_eq!(
        after_msg2.status,
        ConversationInputStatus::Queued,
        "msg2 must wait for msg1's turn to finish"
    );

    fx.service
        .cancel_turn(fx.conversation, None)
        .await
        .expect("cleanup msg1 turn");
}

#[tokio::test]
async fn cancelling_edit_or_deleting_blocked_head_resumes_queue_dispatch() {
    let fx = SteeringFixture::new(None).await;

    let (first_turn, _) = fx
        .service
        .start_turn(fx.start_input("turn 1"))
        .await
        .expect("start turn 1");

    let msg1 = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("msg 1"),
            principal: serde_json::json!({ "kind": "local_desktop" }),
        })
        .await
        .expect("submit msg 1");
    let msg2 = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("msg 2"),
            principal: serde_json::json!({ "kind": "local_desktop" }),
        })
        .await
        .expect("submit msg 2");

    // Lock msg1, finish turn 1, verify blocked.
    fx.service
        .set_input_editing(fx.conversation, msg1.id, true, None)
        .await
        .expect("lock msg 1");
    fx.service
        .cancel_turn(fx.conversation, None)
        .await
        .expect("end turn 1");
    assert!(
        fx.service
            .dispatch_next_queued_input(fx.conversation)
            .await
            .expect("dispatch blocked")
            .is_none()
    );

    // Cancel edit lock via set_input_editing(false): msg1 should immediately dispatch.
    let unlocked = fx
        .service
        .set_input_editing(fx.conversation, msg1.id, false, None)
        .await
        .expect("unlock msg 1");
    assert!(!unlocked.is_editing);
    assert!(!unlocked.blocked_by_edit);

    let msg1_after = fx
        .inputs
        .find(fx.conversation, msg1.id)
        .await
        .expect("find msg1");
    assert_eq!(msg1_after.status, ConversationInputStatus::Dispatched);
    assert_ne!(msg1_after.turn_id, Some(first_turn.turn_id));

    // Trying to lock an already-dispatched input must fail with Conflict.
    let conflict = fx
        .service
        .set_input_editing(fx.conversation, msg1.id, true, None)
        .await
        .expect_err("dispatched input cannot be locked for editing");
    assert!(matches!(conflict, ConversationServiceError::Conflict(_)));

    // Now lock msg2 (currently head while msg1's turn is running), end msg1's turn, then delete msg2.
    fx.service
        .set_input_editing(fx.conversation, msg2.id, true, None)
        .await
        .expect("lock msg 2");
    let msg3 = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("msg 3"),
            principal: serde_json::json!({ "kind": "local_desktop" }),
        })
        .await
        .expect("submit msg 3");
    fx.service
        .cancel_turn(fx.conversation, None)
        .await
        .expect("end msg1 turn");
    // Give the background runtime event pump time to run after msg1 ends;
    // neither msg2 (editing) nor msg3 (trailing) may dispatch.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        fx.service
            .dispatch_next_queued_input(fx.conversation)
            .await
            .expect("dispatch blocked by msg2")
            .is_none()
    );
    assert_eq!(
        fx.inputs
            .find(fx.conversation, msg2.id)
            .await
            .expect("find msg2")
            .status,
        ConversationInputStatus::Queued
    );
    assert_eq!(
        fx.inputs
            .find(fx.conversation, msg3.id)
            .await
            .expect("find msg3")
            .status,
        ConversationInputStatus::Queued
    );

    // Deleting msg2 releases the lock and allows msg3 to dispatch.
    let cancelled_msg2 = fx
        .inputs
        .cancel(conversations::CancelConversationInput {
            conversation_id: fx.conversation,
            input_id: msg2.id,
            operation_id: Uuid::new_v4(),
            expected_revision: msg2.revision,
        })
        .await
        .expect("cancel msg2");
    assert_eq!(cancelled_msg2.status, ConversationInputStatus::Cancelled);
    fx.service.unlock_input_edit(fx.conversation, msg2.id);
    let msg3_turn = fx
        .service
        .dispatch_next_queued_input(fx.conversation)
        .await
        .expect("dispatch msg3")
        .expect("msg3 should dispatch after msg2 deleted");
    let msg3_after = fx
        .inputs
        .find(fx.conversation, msg3.id)
        .await
        .expect("find msg3");
    assert_eq!(msg3_after.status, ConversationInputStatus::Dispatched);
    assert_eq!(msg3_after.turn_id, Some(msg3_turn.turn_id));

    fx.service
        .cancel_turn(fx.conversation, None)
        .await
        .expect("cleanup msg3 turn");
}

#[tokio::test]
async fn steering_edit_locked_queued_input_unlocks_and_dispatches_without_deadlock() {
    // 1. Interrupt-restart path: promoting an edit-locked queued input unlocks it
    //    before promote_to_front so dispatch_next_queued_input does not deadlock.
    let fx = SteeringFixture::new(Some("off")).await;
    let (first_turn, _) = fx
        .service
        .start_turn(fx.start_input("long running turn"))
        .await
        .expect("start long running turn");
    let msg1 = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("msg 1"),
            principal: serde_json::json!({ "kind": "local_desktop" }),
        })
        .await
        .expect("submit msg 1");
    let msg2 = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("msg 2"),
            principal: serde_json::json!({ "kind": "local_desktop" }),
        })
        .await
        .expect("submit msg 2");

    // Lock msg2 for editing before steering/promoting it via interrupt-restart.
    fx.service
        .set_input_editing(fx.conversation, msg2.id, true, None)
        .await
        .expect("lock msg 2");

    let receipt = fx
        .service
        .steer(ConversationSteerInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            expected_turn_id: first_turn.turn_id,
            text: "msg 2".into(),
            display_text: None,
            images: Vec::new(),
            file_refs: Vec::new(),
            mode_override: None,
            config_overrides: Vec::new(),
            principal: serde_json::json!({ "kind": "local_desktop" }),
            promoted_input_id: Some(msg2.id),
            promoted_input_expected_revision: Some(msg2.revision),
            allow_interrupt_restart: true,
        })
        .await
        .expect("interrupt-restart steer on edit-locked input");
    assert_eq!(receipt.status, ConversationSteeringStatus::Accepted);
    assert_eq!(
        receipt.delivery_mode,
        Some(ConversationSteeringDeliveryMode::InterruptRestart)
    );
    let restarted_turn_id = receipt
        .restarted_turn_id
        .expect("interrupt-restart must start a new turn for unlocked msg2");
    assert_ne!(restarted_turn_id, first_turn.turn_id);
    let msg2_after = fx
        .inputs
        .find(fx.conversation, msg2.id)
        .await
        .expect("find msg2");
    assert_eq!(msg2_after.status, ConversationInputStatus::Dispatched);
    assert_eq!(msg2_after.turn_id, Some(restarted_turn_id));
    let mut views = fx.inputs.list(fx.conversation).await.expect("list inputs");
    fx.service
        .annotate_inputs_with_edit_state(fx.conversation, &mut views)
        .await
        .expect("annotate edit state");
    assert!(
        views
            .iter()
            .all(|view| !view.is_editing && !view.blocked_by_edit),
        "edit lock on promoted msg2 must be cleared"
    );
    fx.service
        .cancel_turn(fx.conversation, None)
        .await
        .expect("cleanup restarted turn");
    // Cancel msg1 if dispatched or queued.
    let _ = fx.service.cancel_turn(fx.conversation, None).await;
    let _ = msg1;

    // 2. Native-steer path: consuming an edit-locked queued input clears its edit lock.
    let native_fx = SteeringFixture::new(Some("1")).await;
    let (running, _) = native_fx
        .service
        .start_turn(native_fx.start_input("native running turn"))
        .await
        .expect("start native running turn");
    let queued = native_fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: native_fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: native_fx.queue_payload("native steer msg"),
            principal: serde_json::json!({ "kind": "local_desktop" }),
        })
        .await
        .expect("submit queued");
    native_fx
        .service
        .set_input_editing(native_fx.conversation, queued.id, true, None)
        .await
        .expect("lock queued");
    let native_receipt = native_fx
        .service
        .steer(ConversationSteerInput {
            conversation_id: native_fx.conversation,
            operation_id: Uuid::new_v4(),
            expected_turn_id: running.turn_id,
            text: "native steer msg".into(),
            display_text: None,
            images: Vec::new(),
            file_refs: Vec::new(),
            mode_override: None,
            config_overrides: Vec::new(),
            principal: serde_json::json!({ "kind": "local_desktop" }),
            promoted_input_id: Some(queued.id),
            promoted_input_expected_revision: Some(queued.revision),
            allow_interrupt_restart: true,
        })
        .await
        .expect("native steer on edit-locked input");
    assert_eq!(native_receipt.status, ConversationSteeringStatus::Accepted);
    assert_eq!(
        native_receipt.delivery_mode,
        Some(ConversationSteeringDeliveryMode::Native)
    );
    let mut native_views = native_fx
        .inputs
        .list(native_fx.conversation)
        .await
        .expect("list native inputs");
    native_fx
        .service
        .annotate_inputs_with_edit_state(native_fx.conversation, &mut native_views)
        .await
        .expect("annotate native inputs");
    assert!(
        native_views.iter().all(|view| !view.is_editing),
        "native steer must release edit lock on consumed input"
    );
    native_fx
        .service
        .cancel_turn(native_fx.conversation, None)
        .await
        .expect("cleanup native turn");
}
