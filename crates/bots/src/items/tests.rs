//! Unit tests for `SqliteBotItemService`, `WorkerExecutionAdapter`, and
//! `DefaultBotWorkerOrchestrator`.

use std::{str::FromStr, sync::Arc};

use api_types::bot_v2::{
    BotHostEvent, BotItemPriority, BotItemSourceKind, BotItemStatus, BotStatus,
    BotWorkerCompletionWake, BotWorkerStatus, BotWorktreeStrategy, CreateBotItemRequest,
    DispatchWorkerRequest, ResolveNeedsYouRequest, UpdateBotItemRequest, WorkspaceTopologyAgent,
    WorkspaceTopologyHost, WorkspaceTopologyProject, WorkspaceTopologySnapshot,
};
use chrono::{Duration, SecondsFormat, TimeZone, Utc};
use db::models::bot_v2::{BotDb, NewBotRow, ensure_bot_v2_schema};
use serde_json::json;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tokio::sync::broadcast;

use crate::{
    error::BotError,
    items::{
        BotItemListQuery, BotItemService, BotWorkerOrchestrator, DefaultBotWorkerOrchestrator,
        InMemoryWorkerExecutionAdapter, SqliteBotItemService, WorkerBatchDispatchOutcome,
        WorkerExecutionAdapter, WorkerRespondOutcome,
    },
};

struct TestHarness {
    pool: SqlitePool,
    item_service: Arc<SqliteBotItemService>,
    orchestrator: DefaultBotWorkerOrchestrator,
    adapter: Arc<InMemoryWorkerExecutionAdapter>,
    events: broadcast::Receiver<BotHostEvent>,
}

async fn setup_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory sqlite pool");
    ensure_bot_v2_schema(&pool)
        .await
        .expect("bot_v2 schema initialized");
    pool
}

async fn seed_bot(pool: &SqlitePool, id: &str, slug: &str) {
    BotDb::insert(
        pool,
        NewBotRow {
            id: id.into(),
            slug: slug.into(),
            name: format!("Bot {slug}"),
            home_path: format!("/tmp/dimo/bots/{slug}"),
            default_agent_id: Some("claude_code".into()),
            default_model: Some("claude-sonnet-4-5".into()),
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("seed bot");
}

async fn build_harness() -> TestHarness {
    let pool = setup_pool().await;
    seed_bot(&pool, "bot-1", "release-bot").await;
    seed_bot(&pool, "bot-2", "qa-bot").await;

    let item_service = Arc::new(SqliteBotItemService::new(pool.clone()));
    let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new());
    let orchestrator = DefaultBotWorkerOrchestrator::new(
        Arc::clone(&item_service),
        Arc::clone(&adapter) as Arc<dyn WorkerExecutionAdapter>,
    );
    let events = orchestrator.subscribe();

    TestHarness {
        pool,
        item_service,
        orchestrator,
        adapter,
        events,
    }
}

fn drain_events(rx: &mut broadcast::Receiver<BotHostEvent>) -> Vec<BotHostEvent> {
    let mut collected = Vec::new();
    while let Ok(event) = rx.try_recv() {
        collected.push(event);
    }
    collected
}

fn sample_create_item(bot_id: &str, title: &str) -> CreateBotItemRequest {
    CreateBotItemRequest {
        bot_id: bot_id.into(),
        group_id: None,
        parent_item_id: None,
        title: title.into(),
        summary: "Initial summary".into(),
        status: BotItemStatus::Open,
        priority: BotItemPriority::High,
        source_kind: BotItemSourceKind::User,
        source_ref: Some("chat:1".into()),
        needs_you_reason: None,
        needs_you_payload: None,
        waiting_until: None,
        waiting_event_topic: None,
    }
}

fn sample_dispatch_request(bot_id: &str, item_id: &str, prompt: &str) -> DispatchWorkerRequest {
    DispatchWorkerRequest {
        bot_id: bot_id.into(),
        item_id: item_id.into(),
        prompt: prompt.into(),
        role_label: Some("implementer".into()),
        target_environment_id: Some("local".into()),
        target_project_id: Some("proj_local".into()),
        worktree_strategy: BotWorktreeStrategy::NewWorktree,
        worktree_path: None,
        git_branch: None,
        agent_id: None,
        model_id: None,
        completion_wake: BotWorkerCompletionWake::Always,
        connector_grants: vec!["github-mcp".into()],
    }
}

#[test]
fn worker_execution_adapter_is_object_safe() {
    fn assert_send_sync<T: ?Sized + Send + Sync>() {}
    assert_send_sync::<dyn WorkerExecutionAdapter>();
}

#[tokio::test]
async fn item_crud_state_transitions_optimistic_lock_and_events() {
    let mut h = build_harness().await;

    let created = h
        .item_service
        .create_item(sample_create_item("bot-1", "Fix flaky migration test"))
        .await
        .expect("create item");
    assert_eq!(created.version, 1);
    assert_eq!(created.status, BotItemStatus::Open);

    let listed = h
        .item_service
        .list_items(BotItemListQuery {
            bot_id: "bot-1".into(),
            status: Some(BotItemStatus::Open),
            limit: Some(10),
        })
        .await
        .expect("list items");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, created.id);

    // Valid transition: open -> working (v1 -> v2)
    let working = h
        .item_service
        .update_item(UpdateBotItemRequest {
            item_id: created.id.clone(),
            expected_version: 1,
            title: None,
            summary: Some("Investigating root cause".into()),
            status: Some(BotItemStatus::Working),
            priority: Some(BotItemPriority::Urgent),
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("update open -> working");
    assert_eq!(working.version, 2);
    assert_eq!(working.status, BotItemStatus::Working);
    assert_eq!(working.priority, BotItemPriority::Urgent);

    // Optimistic lock conflict with stale version 1
    let conflict = h
        .item_service
        .update_item(UpdateBotItemRequest {
            item_id: created.id.clone(),
            expected_version: 1,
            title: None,
            summary: None,
            status: Some(BotItemStatus::Done),
            priority: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect_err("stale expected_version must conflict");
    assert!(matches!(
        conflict,
        BotError::OptimisticLockConflict {
            expected_version: 1,
            ..
        }
    ));

    // Transition working -> dismissed (v2 -> v3), then verify dismissed -> working is blocked
    let dismissed = h
        .item_service
        .update_item(UpdateBotItemRequest {
            item_id: created.id.clone(),
            expected_version: 2,
            title: None,
            summary: None,
            status: Some(BotItemStatus::Dismissed),
            priority: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("working -> dismissed");
    assert_eq!(dismissed.version, 3);

    let invalid = h
        .item_service
        .update_item(UpdateBotItemRequest {
            item_id: created.id.clone(),
            expected_version: 3,
            title: None,
            summary: None,
            status: Some(BotItemStatus::Working),
            priority: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect_err("dismissed -> working must be rejected");
    assert!(matches!(invalid, BotError::InvalidInput(_)));

    // Reopen dismissed -> open (v3 -> v4), then complete open -> done (v4 -> v5)
    let reopened = h
        .item_service
        .update_item(UpdateBotItemRequest {
            item_id: created.id.clone(),
            expected_version: 3,
            title: None,
            summary: None,
            status: Some(BotItemStatus::Open),
            priority: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("dismissed -> open");
    assert_eq!(reopened.version, 4);

    let done = h
        .item_service
        .update_item(UpdateBotItemRequest {
            item_id: created.id.clone(),
            expected_version: 4,
            title: None,
            summary: None,
            status: Some(BotItemStatus::Done),
            priority: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("open -> done");
    assert_eq!(done.version, 5);

    // Done -> NeedsYou is disallowed without reopening
    let done_to_needs_you = h
        .item_service
        .update_item(UpdateBotItemRequest {
            item_id: created.id.clone(),
            expected_version: 5,
            title: None,
            summary: None,
            status: Some(BotItemStatus::NeedsYou),
            priority: None,
            needs_you_reason: Some(Some("Should fail".into())),
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect_err("done -> needs_you must fail");
    assert!(matches!(done_to_needs_you, BotError::InvalidInput(_)));

    let emitted = drain_events(&mut h.events);
    assert_eq!(emitted.len(), 5);
    assert!(matches!(
        &emitted[0],
        BotHostEvent::BotItemChanged {
            status: BotItemStatus::Open,
            version: 1,
            ..
        }
    ));
    assert!(matches!(
        &emitted[4],
        BotHostEvent::BotItemChanged {
            status: BotItemStatus::Done,
            version: 5,
            ..
        }
    ));
}

#[tokio::test]
async fn resolve_needs_you_records_resolution_and_transitions_to_working() {
    let mut h = build_harness().await;

    let item = h
        .item_service
        .create_item(sample_create_item("bot-1", "Deploy release 0.6.0"))
        .await
        .expect("create item");

    let needs_you = h
        .item_service
        .update_item(UpdateBotItemRequest {
            item_id: item.id.clone(),
            expected_version: 1,
            title: None,
            summary: None,
            status: Some(BotItemStatus::NeedsYou),
            priority: None,
            needs_you_reason: Some(Some("Approve production push".into())),
            needs_you_payload: Some(Some(json!({ "target": "prod-us-east" }))),
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("mark needs_you");
    assert_eq!(needs_you.status, BotItemStatus::NeedsYou);
    assert_eq!(needs_you.version, 2);

    // Stale version fails with OptimisticLockConflict
    let conflict = h
        .item_service
        .resolve_needs_you(ResolveNeedsYouRequest {
            item_id: item.id.clone(),
            expected_version: 1,
            decision: "approve".into(),
            note: None,
            response_payload: None,
        })
        .await
        .expect_err("stale version must fail");
    assert!(matches!(
        conflict,
        BotError::OptimisticLockConflict {
            expected_version: 1,
            ..
        }
    ));

    let resolved = h
        .item_service
        .resolve_needs_you(ResolveNeedsYouRequest {
            item_id: item.id.clone(),
            expected_version: 2,
            decision: "approve".into(),
            note: Some("Green light after soak test".into()),
            response_payload: Some(json!({ "approvedBy": "owner" })),
        })
        .await
        .expect("resolve needs_you");
    assert_eq!(resolved.status, BotItemStatus::Working);
    assert_eq!(resolved.version, 3);
    assert!(resolved.needs_you_reason.is_none());
    let payload = resolved.needs_you_payload.expect("resolution payload");
    assert_eq!(payload["resolved"], json!(true));
    assert_eq!(payload["decision"], json!("approve"));
    assert_eq!(payload["note"], json!("Green light after soak test"));
    assert_eq!(payload["previousReason"], json!("Approve production push"));
    assert_eq!(
        payload["previousPayload"],
        json!({ "target": "prod-us-east" })
    );

    let events = drain_events(&mut h.events);
    assert!(events.iter().any(|ev| matches!(
        ev,
        BotHostEvent::BotItemChanged {
            status: BotItemStatus::NeedsYou,
            version: 2,
            ..
        }
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        BotHostEvent::BotItemChanged {
            status: BotItemStatus::Working,
            version: 3,
            ..
        }
    )));
}

#[tokio::test]
async fn dispatch_worker_validates_ownership_and_transitions_parent_item() {
    let mut h = build_harness().await;

    let item = h
        .item_service
        .create_item(sample_create_item("bot-1", "Refactor SQLite queries"))
        .await
        .expect("create item");
    drain_events(&mut h.events);

    // Mismatched bot_id must fail without persisting any worker row
    let bad_dispatch = h
        .orchestrator
        .dispatch_worker(sample_dispatch_request("bot-2", &item.id, "Fix queries"))
        .await
        .expect_err("cross-bot item dispatch must fail");
    assert!(matches!(bad_dispatch, BotError::InvalidInput(_)));
    assert!(
        h.orchestrator
            .list_item_workers(&item.id)
            .await
            .expect("list workers")
            .is_empty()
    );

    // Valid dispatch uses bot default agent/model, runs adapter, and sets parent item to working
    let worker = h
        .orchestrator
        .dispatch_worker(sample_dispatch_request("bot-1", &item.id, "Fix queries"))
        .await
        .expect("dispatch worker");
    assert_eq!(worker.status, BotWorkerStatus::Running);
    assert_eq!(worker.agent_id, "claude_code");
    assert_eq!(worker.model_id.as_deref(), Some("claude-sonnet-4-5"));
    assert!(worker.conversation_id.is_some());
    assert!(worker.delegation_run_id.is_some());
    assert!(worker.worktree_path.is_some());
    assert!(worker.git_branch.is_some());

    let parent = h.item_service.get_item(&item.id).await.expect("get parent");
    assert_eq!(parent.status, BotItemStatus::Working);
    assert_eq!(parent.version, 2);

    let events = drain_events(&mut h.events);
    assert!(events.iter().any(|ev| matches!(
        ev,
        BotHostEvent::BotWorkerUpdated {
            status: BotWorkerStatus::Preparing,
            ..
        }
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        BotHostEvent::BotWorkerUpdated {
            status: BotWorkerStatus::Running,
            ..
        }
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        BotHostEvent::BotItemChanged {
            status: BotItemStatus::Working,
            ..
        }
    )));
}

#[tokio::test]
async fn dispatch_worker_batch_isolates_partial_failures_across_local_and_remote_hosts() {
    let h = build_harness().await;
    h.adapter
        .fail_launch_for_project("proj_broken", "simulated worktree checkout failure");

    let item = h
        .item_service
        .create_item(sample_create_item(
            "bot-1",
            "Parallel local + remote CI sweep",
        ))
        .await
        .expect("create item");

    let req_local = DispatchWorkerRequest {
        role_label: Some("local-rust".into()),
        target_environment_id: Some("local".into()),
        target_project_id: Some("proj_local".into()),
        ..sample_dispatch_request("bot-1", &item.id, "Run local cargo tests")
    };
    let req_failing = DispatchWorkerRequest {
        role_label: Some("broken-repo".into()),
        target_environment_id: Some("local".into()),
        target_project_id: Some("proj_broken".into()),
        ..sample_dispatch_request("bot-1", &item.id, "Run failing checkout")
    };
    let req_remote = DispatchWorkerRequest {
        role_label: Some("remote-gpu".into()),
        target_environment_id: Some("env-gpu-1".into()),
        target_project_id: Some("proj_remote".into()),
        agent_id: Some("codex".into()),
        ..sample_dispatch_request("bot-1", &item.id, "Run remote GPU benchmarks")
    };

    let workers = h
        .orchestrator
        .dispatch_worker_batch(vec![req_local, req_failing, req_remote])
        .await
        .expect("batch dispatch should isolate failures");

    assert_eq!(workers.len(), 3);
    assert_eq!(workers[0].status, BotWorkerStatus::Running);
    assert!(
        workers[0]
            .conversation_id
            .as_deref()
            .unwrap()
            .starts_with("local-conv-")
    );
    assert_eq!(workers[1].status, BotWorkerStatus::Failed);
    assert!(
        workers[1]
            .error_message
            .as_deref()
            .unwrap_or("")
            .contains("simulated worktree checkout failure")
    );
    assert!(workers[1].finished_at.is_some());
    assert_eq!(workers[2].status, BotWorkerStatus::Running);
    assert_eq!(
        workers[2].target_environment_id.as_deref(),
        Some("env-gpu-1")
    );
    assert!(
        workers[2]
            .conversation_id
            .as_deref()
            .unwrap()
            .starts_with("remote-env-gpu-1-conv-")
    );

    let persisted = h
        .orchestrator
        .list_item_workers(&item.id)
        .await
        .expect("list workers");
    assert_eq!(persisted.len(), 3);

    // Also verify detailed batch reporting isolates pre-validation rejections
    let detailed = h
        .orchestrator
        .dispatch_worker_batch_detailed(vec![
            sample_dispatch_request("bot-2", &item.id, "Wrong bot owner"),
            sample_dispatch_request("bot-1", &item.id, "Valid sibling"),
        ])
        .await
        .expect("detailed batch");
    assert_eq!(detailed.len(), 2);
    assert!(matches!(
        detailed[0],
        WorkerBatchDispatchOutcome::Rejected { index: 0, .. }
    ));
    assert!(matches!(
        detailed[1],
        WorkerBatchDispatchOutcome::Persisted { .. }
    ));
}

#[tokio::test]
async fn inspect_steer_and_permission_escalation_to_needs_you() {
    let mut h = build_harness().await;

    let item = h
        .item_service
        .create_item(sample_create_item("bot-1", "Run database migration"))
        .await
        .expect("create item");

    let worker = h
        .orchestrator
        .dispatch_worker(sample_dispatch_request(
            "bot-1",
            &item.id,
            "Apply schema migration",
        ))
        .await
        .expect("dispatch worker");
    let conv_id = worker.conversation_id.clone().expect("conversation_id");

    h.adapter.set_turn_summaries(
        &conv_id,
        vec![
            "Analyzed pending SQL migrations".into(),
            "Requesting permission to drop legacy index".into(),
        ],
    );
    h.adapter.set_pending_question(
        &conv_id,
        Some(json!({
            "kind": "permission_request",
            "command": "DROP INDEX idx_legacy_sessions"
        })),
    );

    let snapshot = h
        .orchestrator
        .inspect_worker(&worker.id)
        .await
        .expect("inspect worker");
    assert_eq!(snapshot.recent_turn_summaries.len(), 2);
    assert!(snapshot.pending_question.is_some());

    // Steer worker
    let steered = h
        .orchestrator
        .steer_worker(&worker.id, "Prefer CONCURRENTLY where supported")
        .await
        .expect("steer worker");
    assert_eq!(steered.progress_phase.as_deref(), Some("steered"));
    assert_eq!(h.adapter.steered_calls().len(), 1);

    // First response resolves normally within OrchestrationModeLimit
    h.adapter
        .enqueue_respond_outcome(&conv_id, WorkerRespondOutcome::Resolved);
    let resolved_worker = h
        .orchestrator
        .respond_worker(
            &worker.id,
            json!({ "approved": true, "scope": "read_only" }),
        )
        .await
        .expect("respond resolved");
    assert_eq!(resolved_worker.status, BotWorkerStatus::Running);

    drain_events(&mut h.events);

    // Second response exceeds mode ceiling -> EscalateToHuman -> parent BotItem transitions to needs_you
    h.adapter.enqueue_respond_outcome(
        &conv_id,
        WorkerRespondOutcome::EscalateToHuman {
            reason: "Destructive DDL exceeds coordinator OrchestrationModeLimit".into(),
            payload: Some(json!({
                "requiredMode": "full_access",
                "command": "DROP INDEX idx_legacy_sessions"
            })),
        },
    );
    let escalated = h
        .orchestrator
        .respond_worker(&worker.id, json!({ "approved": true }))
        .await
        .expect("respond escalated");
    assert_eq!(escalated.status, BotWorkerStatus::WaitingForInput);

    let parent = h
        .item_service
        .get_item(&item.id)
        .await
        .expect("parent item");
    assert_eq!(parent.status, BotItemStatus::NeedsYou);
    assert_eq!(
        parent.needs_you_reason.as_deref(),
        Some("Destructive DDL exceeds coordinator OrchestrationModeLimit")
    );
    let ny_payload = parent.needs_you_payload.expect("structured payload");
    assert_eq!(ny_payload["kind"], json!("worker_escalation"));
    assert_eq!(ny_payload["workerRunId"], json!(worker.id));
    assert_eq!(ny_payload["conversationId"], json!(conv_id));
    assert_eq!(ny_payload["details"]["requiredMode"], json!("full_access"));

    let events = drain_events(&mut h.events);
    assert!(events.iter().any(|ev| matches!(
        ev,
        BotHostEvent::BotItemChanged {
            status: BotItemStatus::NeedsYou,
            ..
        }
    )));
}

#[tokio::test]
async fn usage_limit_pause_and_staggered_auto_resume() {
    let mut h = build_harness().await;

    let item = h
        .item_service
        .create_item(sample_create_item("bot-1", "Large multi-crate refactor"))
        .await
        .expect("create item");

    let w1 = h
        .orchestrator
        .dispatch_worker(sample_dispatch_request("bot-1", &item.id, "Crate A"))
        .await
        .expect("dispatch w1");
    let w2 = h
        .orchestrator
        .dispatch_worker(sample_dispatch_request("bot-1", &item.id, "Crate B"))
        .await
        .expect("dispatch w2");

    let base = Utc.with_ymd_and_hms(2026, 11, 30, 10, 0, 0).unwrap();
    let reset_w1 = (base + Duration::minutes(10)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let reset_w2 = (base + Duration::minutes(30)).to_rfc3339_opts(SecondsFormat::Millis, true);

    let paused_w1 = h
        .orchestrator
        .handle_usage_limit_pause(&w1.id, &reset_w1, Some("Anthropic 5h window limit"))
        .await
        .expect("pause w1");
    assert_eq!(paused_w1.status, BotWorkerStatus::UsageLimitPaused);

    let paused_w2 = h
        .orchestrator
        .handle_usage_limit_pause(&w2.id, &reset_w2, Some("Secondary rate limit"))
        .await
        .expect("pause w2");
    assert_eq!(paused_w2.status, BotWorkerStatus::UsageLimitPaused);

    // Parent item should be `waiting` with earliest `waiting_until` (reset_w1)
    let parent_waiting = h.item_service.get_item(&item.id).await.expect("get parent");
    assert_eq!(parent_waiting.status, BotItemStatus::Waiting);
    assert_eq!(
        parent_waiting.waiting_until.as_deref(),
        Some(reset_w1.as_str())
    );

    // At T + 5m: nothing is due yet
    let resumed_early = h
        .orchestrator
        .resume_due_usage_limit_workers(base + Duration::minutes(5))
        .await
        .expect("resume early");
    assert!(resumed_early.is_empty());

    // At T + 15m: only w1 resumes; parent stays `waiting` until reset_w2
    let resumed_first = h
        .orchestrator
        .resume_due_usage_limit_workers(base + Duration::minutes(15))
        .await
        .expect("resume w1");
    assert_eq!(resumed_first.len(), 1);
    assert_eq!(resumed_first[0].id, w1.id);
    assert_eq!(resumed_first[0].status, BotWorkerStatus::Running);
    assert!(resumed_first[0].error_message.is_none());

    let parent_mid = h.item_service.get_item(&item.id).await.expect("parent mid");
    assert_eq!(parent_mid.status, BotItemStatus::Waiting);
    assert_eq!(parent_mid.waiting_until.as_deref(), Some(reset_w2.as_str()));

    drain_events(&mut h.events);

    // At T + 35m: w2 resumes; parent item transitions back to `working` and clears `waiting_until`
    let resumed_second = h
        .orchestrator
        .resume_due_usage_limit_workers(base + Duration::minutes(35))
        .await
        .expect("resume w2");
    assert_eq!(resumed_second.len(), 1);
    assert_eq!(resumed_second[0].id, w2.id);
    assert_eq!(resumed_second[0].status, BotWorkerStatus::Running);

    let parent_resumed = h
        .item_service
        .get_item(&item.id)
        .await
        .expect("parent resumed");
    assert_eq!(parent_resumed.status, BotItemStatus::Working);
    assert!(parent_resumed.waiting_until.is_none());

    // Both conversations received a resume steer instruction
    assert_eq!(h.adapter.steered_calls().len(), 2);

    let events = drain_events(&mut h.events);
    assert!(events.iter().any(|ev| matches!(
        ev,
        BotHostEvent::BotWorkerUpdated {
            status: BotWorkerStatus::Running,
            ..
        }
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        BotHostEvent::BotItemChanged {
            status: BotItemStatus::Working,
            ..
        }
    )));
}

#[tokio::test]
async fn live_progress_updates_and_worker_completion() {
    let mut h = build_harness().await;

    let item = h
        .item_service
        .create_item(sample_create_item("bot-1", "Compile & verify release"))
        .await
        .expect("create item");
    let w1 = h
        .orchestrator
        .dispatch_worker(sample_dispatch_request("bot-1", &item.id, "Build crate"))
        .await
        .expect("dispatch w1");
    let w2 = h
        .orchestrator
        .dispatch_worker(sample_dispatch_request("bot-1", &item.id, "Lint crate"))
        .await
        .expect("dispatch w2");
    drain_events(&mut h.events);

    let progressed = h
        .orchestrator
        .record_worker_progress(&w1.id, "running cargo test")
        .await
        .expect("record progress");
    assert_eq!(
        progressed.progress_phase.as_deref(),
        Some("running cargo test")
    );

    let completed = h
        .orchestrator
        .handle_worker_completion(&w1.id, true, Some("42 tests passed"))
        .await
        .expect("complete w1");
    assert_eq!(completed.status, BotWorkerStatus::Completed);
    assert_eq!(completed.result_summary.as_deref(), Some("42 tests passed"));
    assert!(completed.finished_at.is_some());

    // Recording progress after terminal completion is rejected
    let after_terminal = h
        .orchestrator
        .record_worker_progress(&w1.id, "late phase")
        .await
        .expect_err("terminal worker cannot record progress");
    assert!(matches!(after_terminal, BotError::InvalidInput(_)));

    let failed = h
        .orchestrator
        .handle_worker_completion(&w2.id, false, Some("clippy found 2 warnings"))
        .await
        .expect("fail w2");
    assert_eq!(failed.status, BotWorkerStatus::Failed);
    assert_eq!(
        failed.error_message.as_deref(),
        Some("clippy found 2 warnings")
    );
    assert!(failed.finished_at.is_some());

    let events = drain_events(&mut h.events);
    assert!(events.iter().any(|ev| matches!(
        ev,
        BotHostEvent::BotWorkerUpdated {
            progress_phase: Some(phase),
            ..
        } if phase == "running cargo test"
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        BotHostEvent::BotWorkerUpdated {
            status: BotWorkerStatus::Completed,
            ..
        }
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        BotHostEvent::BotWorkerUpdated {
            status: BotWorkerStatus::Failed,
            ..
        }
    )));
}

#[tokio::test]
async fn cancel_worker_and_workspace_hand_over() {
    let mut h = build_harness().await;

    let item = h
        .item_service
        .create_item(sample_create_item("bot-1", "Feature implementation"))
        .await
        .expect("create item");

    let w_cancel = h
        .orchestrator
        .dispatch_worker(sample_dispatch_request(
            "bot-1",
            &item.id,
            "Experimental spike",
        ))
        .await
        .expect("dispatch w_cancel");
    let w_handover = h
        .orchestrator
        .dispatch_worker(sample_dispatch_request(
            "bot-1",
            &item.id,
            "Implement settings UI",
        ))
        .await
        .expect("dispatch w_handover");
    drain_events(&mut h.events);

    // Cancel w_cancel
    let cancelled = h
        .orchestrator
        .cancel_worker(&w_cancel.id, Some("superseded by new approach"))
        .await
        .expect("cancel worker");
    assert_eq!(cancelled.status, BotWorkerStatus::Cancelled);
    assert_eq!(
        cancelled.error_message.as_deref(),
        Some("superseded by new approach")
    );
    assert!(cancelled.finished_at.is_some());
    assert_eq!(h.adapter.cancelled_calls().len(), 1);

    // Idempotent second cancel does not call adapter again
    let cancelled_again = h
        .orchestrator
        .cancel_worker(&w_cancel.id, Some("duplicate"))
        .await
        .expect("idempotent cancel");
    assert_eq!(cancelled_again.status, BotWorkerStatus::Cancelled);
    assert_eq!(h.adapter.cancelled_calls().len(), 1);

    // Cannot hand over a cancelled worker
    let handover_cancelled = h
        .orchestrator
        .hand_over_worker(&w_cancel.id)
        .await
        .expect_err("cannot hand over cancelled worker");
    assert!(matches!(handover_cancelled, BotError::InvalidInput(_)));

    // Workspace Hand-over on w_handover
    let handover = h
        .orchestrator
        .hand_over_worker(&w_handover.id)
        .await
        .expect("hand over worker");
    assert_eq!(handover.worker.status, BotWorkerStatus::HandedOver);
    assert!(handover.worker.handed_over_at.is_some());
    assert!(handover.worker.finished_at.is_some());
    assert_eq!(handover.worktree_path, w_handover.worktree_path);
    assert!(
        handover
            .promoted_conversation_id
            .starts_with("user-thread-")
    );
    assert_eq!(h.adapter.promoted_calls().len(), 1);

    // Handed-over worker cannot be mutated/cancelled by Bot
    let cancel_after_handover = h
        .orchestrator
        .cancel_worker(&w_handover.id, Some("bot cleanup"))
        .await
        .expect_err("cannot cancel handed_over worker");
    assert!(matches!(cancel_after_handover, BotError::InvalidInput(_)));

    let events = drain_events(&mut h.events);
    assert!(events.iter().any(|ev| matches!(
        ev,
        BotHostEvent::BotWorkerUpdated {
            status: BotWorkerStatus::Cancelled,
            ..
        }
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        BotHostEvent::BotWorkerUpdated {
            status: BotWorkerStatus::HandedOver,
            ..
        }
    )));
}

#[tokio::test]
async fn workspace_topology_aggregates_hosts_projects_and_ready_agents() {
    let h = build_harness().await;
    h.adapter.set_topology(WorkspaceTopologySnapshot {
        generated_at: String::new(),
        hosts: vec![
            WorkspaceTopologyHost {
                environment_id: "local".into(),
                label: "Workstation".into(),
                is_local: true,
                online: true,
            },
            WorkspaceTopologyHost {
                environment_id: "env-gpu-1".into(),
                label: "Build Box".into(),
                is_local: false,
                online: true,
            },
        ],
        projects: vec![
            WorkspaceTopologyProject {
                project_id: "proj_dimo".into(),
                name: "Dimo".into(),
                environment_id: "local".into(),
                root_path: Some("/src/dimo".into()),
                default_branch: Some("main".into()),
            },
            WorkspaceTopologyProject {
                project_id: "proj_gpu".into(),
                name: "ML Eval".into(),
                environment_id: "env-gpu-1".into(),
                root_path: Some("/srv/ml-eval".into()),
                default_branch: Some("main".into()),
            },
        ],
        agents: vec![
            WorkspaceTopologyAgent {
                agent_id: "claude_code".into(),
                display_name: "Claude Code".into(),
                available: true,
                default_model: Some("claude-sonnet-4-5".into()),
            },
            WorkspaceTopologyAgent {
                agent_id: "codex".into(),
                display_name: "Codex".into(),
                available: true,
                default_model: Some("gpt-5.4".into()),
            },
        ],
    });

    let topology = h
        .orchestrator
        .workspace_topology()
        .await
        .expect("workspace topology");
    assert!(!topology.generated_at.is_empty());
    assert_eq!(topology.hosts.len(), 2);
    assert_eq!(topology.projects.len(), 2);
    assert_eq!(topology.agents.len(), 2);
}

#[tokio::test]
async fn usage_limit_pause_keeps_item_working_while_sibling_worker_is_still_running() {
    let h = build_harness().await;
    let item = h
        .item_service
        .create_item(sample_create_item("bot-1", "Parallel sibling workers"))
        .await
        .expect("create item");

    let w1 = h
        .orchestrator
        .dispatch_worker(sample_dispatch_request("bot-1", &item.id, "Worker 1"))
        .await
        .expect("dispatch w1");
    let w2 = h
        .orchestrator
        .dispatch_worker(sample_dispatch_request("bot-1", &item.id, "Worker 2"))
        .await
        .expect("dispatch w2");

    let base = Utc.with_ymd_and_hms(2026, 11, 30, 10, 0, 0).unwrap();
    let reset_w1 = (base + Duration::minutes(10)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let reset_w2 = (base + Duration::minutes(20)).to_rfc3339_opts(SecondsFormat::Millis, true);

    h.orchestrator
        .handle_usage_limit_pause(&w1.id, &reset_w1, Some("rate limited"))
        .await
        .expect("pause w1");

    // Sibling w2 is still Running, so parent item MUST remain Working (not Waiting).
    let after_w1 = h.item_service.get_item(&item.id).await.expect("get item");
    assert_eq!(after_w1.status, BotItemStatus::Working);
    assert_eq!(after_w1.waiting_until.as_deref(), Some(reset_w1.as_str()));

    // Once w2 also pauses, no sibling is Running/Preparing, so item transitions to Waiting.
    h.orchestrator
        .handle_usage_limit_pause(&w2.id, &reset_w2, Some("rate limited"))
        .await
        .expect("pause w2");
    let after_w2 = h.item_service.get_item(&item.id).await.expect("get item");
    assert_eq!(after_w2.status, BotItemStatus::Waiting);
}

#[tokio::test]
async fn dispatch_persists_worker_connector_grants_and_cancels_zombie_on_running_update_error() {
    let h = build_harness().await;
    let item = h
        .item_service
        .create_item(sample_create_item("bot-1", "Connector grant worker"))
        .await
        .expect("create item");

    let mut req = sample_dispatch_request("bot-1", &item.id, "Use github connector");
    req.connector_grants = vec!["binding-gh-1".into(), "binding-linear-2".into()];
    let worker = h
        .orchestrator
        .dispatch_worker(req)
        .await
        .expect("dispatch worker with grants");

    let loaded_grants = super::load_worker_connector_grants(&h.pool, &worker.id)
        .await
        .expect("load grants");
    assert_eq!(
        loaded_grants,
        vec!["binding-gh-1".to_string(), "binding-linear-2".to_string()]
    );

    // Install a SQLite trigger that rejects transitioning a worker row to `running`,
    // forcing `BotWorkerRunDb::update_status(..., Running)` to fail after `launch_worker`.
    sqlx::query(
        r#"
        CREATE TRIGGER fail_running_transition
        BEFORE UPDATE OF status ON bot_worker_runs
        WHEN NEW.status = 'running'
        BEGIN
            SELECT RAISE(ABORT, 'simulated running update failure');
        END;
        "#,
    )
    .execute(&h.pool)
    .await
    .expect("create failure trigger");

    let err = h
        .orchestrator
        .dispatch_worker(sample_dispatch_request(
            "bot-1",
            &item.id,
            "Trigger zombie cancel",
        ))
        .await
        .expect_err("dispatch should fail when Running update fails");
    assert!(matches!(err, BotError::Database(_)));

    // Adapter MUST have been told to cancel the launched worker so it does not leak as a zombie.
    let cancelled = h.adapter.cancelled_calls();
    assert_eq!(cancelled.len(), 1);
    assert_eq!(
        cancelled[0].reason.as_deref(),
        Some("failed to persist worker running status")
    );
}

#[tokio::test]
async fn resolve_needs_you_reject_transitions_item_to_dismissed() {
    let h = build_harness().await;
    let item = h
        .item_service
        .create_item(sample_create_item("bot-1", "Approval gate"))
        .await
        .expect("create item");

    let needs_you = h
        .item_service
        .update_item(UpdateBotItemRequest {
            item_id: item.id.clone(),
            expected_version: item.version,
            title: None,
            summary: None,
            status: Some(BotItemStatus::NeedsYou),
            priority: None,
            needs_you_reason: Some(Some("Confirm destructive action".into())),
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("move to needs_you");

    let resolved = h
        .item_service
        .resolve_needs_you(ResolveNeedsYouRequest {
            item_id: needs_you.id.clone(),
            expected_version: needs_you.version,
            decision: "reject".into(),
            note: Some("Too risky for this release".into()),
            response_payload: None,
        })
        .await
        .expect("resolve_needs_you with reject");

    assert_eq!(resolved.status, BotItemStatus::Dismissed);
    assert_eq!(resolved.needs_you_reason, None);
}

