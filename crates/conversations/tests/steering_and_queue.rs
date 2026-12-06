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
    repo::Repo,
    task::{CreateTask, Task},
    workspace::{CreateWorkspace, Workspace},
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
    fn resolve_working_dir(&self, _: &Workspace, container: &str, _: &[Repo]) -> Option<String> {
        Some(container.into())
    }

    fn resolve_additional_directories(
        &self,
        _: &Workspace,
        _: &str,
        _: &[Repo],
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
        }
    }

    fn collaboration_input(
        &self,
        operation_id: Uuid,
    ) -> conversations::collaboration::SendSessionInput {
        conversations::collaboration::SendSessionInput {
            caller_id: self.conversation,
            conversation_id: self.conversation,
            operation_id,
            text: "supplement".to_string(),
            policy: conversations::collaboration::CompanionWritePolicy::SameWorkspace,
            steer: false,
            steer_supported: false,
            expected_turn_id: None,
            delay_seconds: None,
            deliver_at: None,
            delay_cap_hours: 24,
        }
    }
}

#[tokio::test]
async fn collaboration_guide_is_consumed_before_requested_or_rejected_is_published() {
    for host_owns_turn in [true, false] {
        let mut fx = SteeringFixture::new(None).await;
        fx.service
            .start_turn(fx.start_input("initial"))
            .await
            .unwrap();
        if !host_owns_turn {
            fx.ctx.runtime_states.lock().await.clear();
        }
        let request = fx.collaboration_input(Uuid::new_v4());
        let observer = Arc::new(GuidanceInputObserver {
            inputs: fx.inputs.clone(),
            operation_id: request.operation_id,
            statuses: std::sync::Mutex::new(Vec::new()),
        });
        fx.ctx.event_publisher = observer.clone();
        let mut delivery =
            conversations::ScopedConversationControl::new(fx.ctx.clone()).delivery_context();
        delivery.delivery_mode = conversations::collaboration::AssistantDeliveryMode::Guide;
        let error = conversations::collaboration::send_session_input_with(
            &fx.ctx.deployment.db().pool,
            request,
            &delivery,
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "delivery_mode_failed");
        assert_eq!(
            *observer.statuses.lock().unwrap(),
            vec![
                ConversationInputStatus::Cancelled,
                ConversationInputStatus::Cancelled
            ]
        );
    }
}

struct GuidanceInputObserver {
    inputs: ConversationInputControl,
    operation_id: Uuid,
    statuses: std::sync::Mutex<Vec<ConversationInputStatus>>,
}

#[async_trait::async_trait]
impl conversations::ConversationEventPublisher for GuidanceInputObserver {
    async fn publish(&self, record: &db::models::conversation_event::ConversationEventRecord) {
        if matches!(
            serde_json::from_str::<agents::ConversationEvent>(&record.normalized_json),
            Ok(agents::ConversationEvent::ConversationSteering {
                event: agents::ConversationSteeringEvent::Requested { .. }
                    | agents::ConversationSteeringEvent::Rejected { .. }
            })
        ) {
            let input = self
                .inputs
                .list(record.conversation_id)
                .await
                .unwrap()
                .into_iter()
                .find(|input| input.operation_id == self.operation_id)
                .unwrap();
            self.statuses.lock().unwrap().push(input.status);
        }
    }
}

impl SteeringFixture {
    async fn seed_rejected_guidance(
        &self,
        expected_turn_id: Uuid,
    ) -> (conversations::collaboration::SendSessionInput, Uuid) {
        let request = self.collaboration_input(Uuid::new_v4());
        let principal =
            serde_json::json!({"kind": "companion", "parentConversationId": self.conversation});
        let input = self
            .inputs
            .submit(SubmitConversationInput {
                conversation_id: self.conversation,
                operation_id: request.operation_id,
                payload: self.queue_payload(&request.text),
                principal: principal.clone(),
            })
            .await
            .unwrap();
        let pool = &self.ctx.deployment.db().pool;
        let mut conn = pool.acquire().await.unwrap();
        let steering =
            db::models::conversation_steering::ConversationSteeringRecord::create_on_connection(
                &mut conn,
                db::models::conversation_steering::CreateConversationSteering {
                    id: Uuid::new_v4(),
                    conversation_id: self.conversation,
                    operation_id: Uuid::new_v5(
                        &Uuid::NAMESPACE_OID,
                        format!("collaboration-delivery:{}", input.id).as_bytes(),
                    ),
                    expected_turn_id,
                    payload_digest: "legacy-guidance",
                    blocks_json: "[]",
                    principal_json: &principal.to_string(),
                },
            )
            .await
            .unwrap();
        db::models::conversation_steering::ConversationSteeringRecord::settle_on_connection(
            &mut conn,
            self.conversation,
            steering.id,
            expected_turn_id,
            "rejected",
            Some("steering_unsupported"),
            Some("unsupported"),
            None,
            None,
        )
        .await
        .unwrap();
        (request, input.id)
    }
}

#[tokio::test]
async fn collaboration_retry_cancels_legacy_rejected_guidance() {
    let fx = SteeringFixture::new(None).await;
    let (initial, _) = fx
        .service
        .start_turn(fx.start_input("initial"))
        .await
        .unwrap();
    let (request, input_id) = fx.seed_rejected_guidance(initial.turn_id).await;
    let mut delivery =
        conversations::ScopedConversationControl::new(fx.ctx.clone()).delivery_context();
    delivery.delivery_mode = conversations::collaboration::AssistantDeliveryMode::Guide;
    for _ in 0..2 {
        let error = conversations::collaboration::send_session_input_with(
            &fx.ctx.deployment.db().pool,
            request.clone(),
            &delivery,
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "delivery_mode_failed");
        assert_eq!(
            fx.inputs
                .find(fx.conversation, input_id)
                .await
                .unwrap()
                .status,
            ConversationInputStatus::Cancelled
        );
    }
}

#[tokio::test]
async fn startup_pump_cancels_legacy_rejected_guidance_before_claiming() {
    let fx = SteeringFixture::new(None).await;
    let pool = &fx.ctx.deployment.db().pool;
    let old_turn_id = Uuid::new_v4();
    // Seed the restart state without cancel_turn's automatic background pump.
    ConversationTurnRecord::create_pending(
        pool,
        old_turn_id,
        db::models::conversation_turn::CreateConversationTurn {
            conversation_id: fx.conversation,
            prompt_id: None,
            text_preview: Some("previous turn"),
            input_blocks_json: "[]",
        },
    )
    .await
    .unwrap();
    ConversationTurnRecord::mark_cancelled(pool, old_turn_id, None)
        .await
        .unwrap();
    let (_, rejected_id) = fx.seed_rejected_guidance(old_turn_id).await;
    let next = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("ordinary next input"),
            principal: serde_json::json!({"kind": "local_desktop"}),
        })
        .await
        .unwrap();
    assert_eq!(fx.service.dispatch_queued_inputs().await.unwrap(), 1);
    assert_eq!(
        fx.inputs
            .find(fx.conversation, rejected_id)
            .await
            .unwrap()
            .status,
        ConversationInputStatus::Cancelled
    );
    assert_eq!(
        fx.inputs
            .find(fx.conversation, next.id)
            .await
            .unwrap()
            .status,
        ConversationInputStatus::Dispatched
    );
}

#[tokio::test]
async fn collaboration_interrupt_forces_restart_even_when_native_steering_is_available() {
    use conversations::collaboration::{AssistantDeliveryMode, send_session_input_with};
    let fx = SteeringFixture::new(Some("1")).await;
    let (initial, _) = fx
        .service
        .start_turn(fx.start_input("initial"))
        .await
        .unwrap();
    let backlog = fx
        .inputs
        .submit(SubmitConversationInput {
            conversation_id: fx.conversation,
            operation_id: Uuid::new_v4(),
            payload: fx.queue_payload("older queued message"),
            principal: serde_json::json!({"kind": "local_desktop"}),
        })
        .await
        .unwrap();
    let mut delivery =
        conversations::ScopedConversationControl::new(fx.ctx.clone()).delivery_context();
    delivery.delivery_mode = AssistantDeliveryMode::Interrupt;
    let request = fx.collaboration_input(Uuid::new_v4());
    let pool = &fx.ctx.deployment.db().pool;
    let receipt = send_session_input_with(pool, request.clone(), &delivery)
        .await
        .unwrap();
    assert_eq!(receipt.delivered, "dispatched");
    assert_ne!(receipt.turn_id, Some(initial.turn_id));
    assert!(receipt.turn_id.is_some());
    let submitted = fx
        .inputs
        .find(fx.conversation, receipt.input_id.unwrap())
        .await
        .unwrap();
    assert_eq!(submitted.status, ConversationInputStatus::Dispatched);
    assert_eq!(submitted.turn_id, receipt.turn_id);
    assert_eq!(
        fx.inputs
            .find(fx.conversation, backlog.id)
            .await
            .unwrap()
            .status,
        ConversationInputStatus::Queued
    );
    let original = ConversationTurnRecord::find_by_id(pool, initial.turn_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(original.status, "cancelled");
    let replay = send_session_input_with(pool, request, &delivery)
        .await
        .unwrap();
    assert_eq!(replay.input_id, receipt.input_id);
    assert_eq!(replay.turn_id, receipt.turn_id);
    assert!(replay.idempotent_replay);
}

#[tokio::test]
async fn collaboration_guide_consumes_input_without_interrupting_or_double_sending() {
    use conversations::collaboration::{AssistantDeliveryMode, send_session_input_with};
    let fx = SteeringFixture::new(Some("1")).await;
    let (initial, _) = fx
        .service
        .start_turn(fx.start_input("initial"))
        .await
        .unwrap();
    let mut delivery =
        conversations::ScopedConversationControl::new(fx.ctx.clone()).delivery_context();
    delivery.delivery_mode = AssistantDeliveryMode::Guide;
    let request = fx.collaboration_input(Uuid::new_v4());
    let pool = &fx.ctx.deployment.db().pool;
    let receipt = send_session_input_with(pool, request.clone(), &delivery)
        .await
        .unwrap();
    assert_eq!(receipt.delivered, "dispatched");
    assert_eq!(receipt.turn_id, Some(initial.turn_id));
    assert_eq!(
        fx.inputs
            .find(fx.conversation, receipt.input_id.unwrap())
            .await
            .unwrap()
            .status,
        ConversationInputStatus::Cancelled
    );
    assert_eq!(
        ConversationTurnRecord::find_by_id(pool, initial.turn_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        "running"
    );
    let replay = send_session_input_with(pool, request, &delivery)
        .await
        .unwrap();
    assert_eq!(receipt.input_id, replay.input_id);
    assert!(replay.idempotent_replay);
    let requests: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_steering WHERE conversation_id = ?")
            .bind(fx.conversation)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(requests, 1);
}

#[tokio::test]
async fn collaboration_unsupported_guide_never_falls_back_to_interrupt_or_queue() {
    use conversations::collaboration::{AssistantDeliveryMode, send_session_input_with};
    let fx = SteeringFixture::new(None).await;
    let (initial, _) = fx
        .service
        .start_turn(fx.start_input("initial"))
        .await
        .unwrap();
    let mut delivery =
        conversations::ScopedConversationControl::new(fx.ctx.clone()).delivery_context();
    delivery.delivery_mode = AssistantDeliveryMode::Guide;
    let request = fx.collaboration_input(Uuid::new_v4());
    let pool = &fx.ctx.deployment.db().pool;
    for _ in 0..2 {
        let error = send_session_input_with(pool, request.clone(), &delivery)
            .await
            .unwrap_err();
        assert_eq!(error.code, "delivery_mode_failed");
    }
    assert_eq!(
        ConversationTurnRecord::find_by_id(pool, initial.turn_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        "running"
    );
    let inputs = fx.inputs.list(fx.conversation).await.unwrap();
    let submitted: Vec<_> = inputs
        .iter()
        .filter(|input| input.operation_id == request.operation_id)
        .collect();
    assert_eq!(submitted.len(), 1);
    assert_eq!(submitted[0].status, ConversationInputStatus::Cancelled);
    assert!(
        !inputs
            .iter()
            .any(|input| input.status == ConversationInputStatus::Queued)
    );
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
