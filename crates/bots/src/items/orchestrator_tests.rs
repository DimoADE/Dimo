use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use api_types::bot_v2::{
    BotItemPriority, BotItemSourceKind, BotStatus, BotWorkerCompletionWake, CreateBotItemRequest,
};
use db::models::bot_v2::{BotDb, NewBotRow, ensure_bot_v2_schema};

use super::*;
use crate::items::runtime_adapter::WorkerLaunchHandle;

struct SlowLaunchAdapter {
    delay: Duration,
    in_flight: AtomicUsize,
    peak_in_flight: AtomicUsize,
}

#[async_trait]
impl WorkerExecutionAdapter for SlowLaunchAdapter {
    async fn launch_worker(&self, spec: WorkerLaunchSpec) -> BotResult<WorkerLaunchHandle> {
        let current = self.in_flight.fetch_add(1, Ordering::AcqRel) + 1;
        self.peak_in_flight.fetch_max(current, Ordering::AcqRel);
        tokio::time::sleep(self.delay).await;
        self.in_flight.fetch_sub(1, Ordering::AcqRel);
        Ok(WorkerLaunchHandle {
            conversation_id: format!("conv-{}", spec.role_label.unwrap_or_default()),
            delegation_run_id: None,
            worktree_path: None,
            git_branch: None,
        })
    }

    async fn inspect_conversation(
        &self,
        _conversation_id: &str,
        _target_environment_id: Option<&str>,
    ) -> BotResult<(Vec<String>, Option<serde_json::Value>)> {
        Ok((Vec::new(), None))
    }

    async fn steer_conversation(
        &self,
        _conversation_id: &str,
        _target_environment_id: Option<&str>,
        _instruction: &str,
    ) -> BotResult<()> {
        Ok(())
    }

    async fn respond_pending_request(
        &self,
        _conversation_id: &str,
        _target_environment_id: Option<&str>,
        _response: serde_json::Value,
    ) -> BotResult<WorkerRespondOutcome> {
        Ok(WorkerRespondOutcome::Resolved)
    }

    async fn cancel_execution(
        &self,
        _conversation_id: Option<&str>,
        _delegation_run_id: Option<&str>,
        _target_environment_id: Option<&str>,
        _reason: Option<&str>,
    ) -> BotResult<()> {
        Ok(())
    }

    async fn promote_to_user_thread(
        &self,
        conversation_id: &str,
        _worktree_path: Option<&str>,
    ) -> BotResult<String> {
        Ok(conversation_id.to_string())
    }

    async fn query_topology(&self) -> BotResult<WorkspaceTopologySnapshot> {
        Ok(WorkspaceTopologySnapshot {
            hosts: Vec::new(),
            projects: Vec::new(),
            agents: Vec::new(),
            generated_at: Utc::now().to_rfc3339(),
        })
    }
}

#[tokio::test]
async fn dispatch_worker_batch_runs_concurrently_and_preserves_order() {
    use std::str::FromStr;

    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("in-memory sqlite");
    ensure_bot_v2_schema(&pool).await.expect("bot v2 schema");
    BotDb::insert(
        &pool,
        NewBotRow {
            id: "bot-par".into(),
            slug: "bot-par".into(),
            name: "Parallel Bot".into(),
            home_path: "/tmp/bot-par".into(),
            default_agent_id: Some("claude_code".into()),
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("insert bot");

    let adapter = Arc::new(SlowLaunchAdapter {
        delay: Duration::from_millis(80),
        in_flight: AtomicUsize::new(0),
        peak_in_flight: AtomicUsize::new(0),
    });
    let (event_tx, _rx) = broadcast::channel(64);
    let orchestrator =
        DefaultBotWorkerOrchestrator::with_event_sender(pool.clone(), adapter.clone(), event_tx);

    let item = orchestrator
        .item_service()
        .create_item(CreateBotItemRequest {
            bot_id: "bot-par".into(),
            group_id: None,
            parent_item_id: None,
            title: "Parallel batch item".into(),
            summary: "Dispatch 4 workers concurrently".into(),
            status: BotItemStatus::Open,
            priority: BotItemPriority::Normal,
            source_kind: BotItemSourceKind::User,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create item");

    let requests: Vec<DispatchWorkerRequest> = (0..4)
        .map(|idx| DispatchWorkerRequest {
            bot_id: "bot-par".into(),
            item_id: item.id.clone(),
            prompt: format!("Run task {idx}"),
            role_label: Some(format!("worker-{idx}")),
            target_environment_id: None,
            target_project_id: None,
            worktree_strategy: BotWorktreeStrategy::Scratch,
            worktree_path: None,
            git_branch: None,
            agent_id: Some("claude_code".into()),
            model_id: None,
            completion_wake: BotWorkerCompletionWake::Always,
            connector_grants: Vec::new(),
        })
        .collect();

    let started = Instant::now();
    let workers = orchestrator
        .dispatch_worker_batch(requests)
        .await
        .expect("parallel batch dispatch");
    let elapsed = started.elapsed();

    assert_eq!(workers.len(), 4);
    for (idx, worker) in workers.iter().enumerate() {
        assert_eq!(worker.status, BotWorkerStatus::Running);
        assert_eq!(
            worker.role_label.as_deref(),
            Some(format!("worker-{idx}").as_str())
        );
        assert_eq!(
            worker.conversation_id.as_deref(),
            Some(format!("conv-worker-{idx}").as_str())
        );
    }
    assert!(
        adapter.peak_in_flight.load(Ordering::Acquire) >= 2,
        "expected concurrent launches, peak_in_flight={}",
        adapter.peak_in_flight.load(Ordering::Acquire)
    );
    assert!(
        elapsed < Duration::from_millis(280),
        "4x 80ms concurrent launches should finish well under serial 320ms, took {elapsed:?}"
    );

    let updated_item = orchestrator
        .item_service()
        .get_item(&item.id)
        .await
        .expect("get updated item");
    assert_eq!(updated_item.status, BotItemStatus::Working);
}

struct PanickingLaunchAdapter {
    panic_role_prefix: String,
}

#[async_trait]
impl WorkerExecutionAdapter for PanickingLaunchAdapter {
    async fn launch_worker(&self, spec: WorkerLaunchSpec) -> BotResult<WorkerLaunchHandle> {
        let role = spec.role_label.unwrap_or_default();
        if role.starts_with(&self.panic_role_prefix) {
            panic!("simulated worker launch panic for {role}");
        }
        Ok(WorkerLaunchHandle {
            conversation_id: format!("conv-{role}"),
            delegation_run_id: None,
            worktree_path: None,
            git_branch: None,
        })
    }

    async fn inspect_conversation(
        &self,
        _conversation_id: &str,
        _target_environment_id: Option<&str>,
    ) -> BotResult<(Vec<String>, Option<serde_json::Value>)> {
        Ok((Vec::new(), None))
    }

    async fn steer_conversation(
        &self,
        _conversation_id: &str,
        _target_environment_id: Option<&str>,
        _instruction: &str,
    ) -> BotResult<()> {
        Ok(())
    }

    async fn respond_pending_request(
        &self,
        _conversation_id: &str,
        _target_environment_id: Option<&str>,
        _response: serde_json::Value,
    ) -> BotResult<WorkerRespondOutcome> {
        Ok(WorkerRespondOutcome::Resolved)
    }

    async fn cancel_execution(
        &self,
        _conversation_id: Option<&str>,
        _delegation_run_id: Option<&str>,
        _target_environment_id: Option<&str>,
        _reason: Option<&str>,
    ) -> BotResult<()> {
        Ok(())
    }

    async fn promote_to_user_thread(
        &self,
        conversation_id: &str,
        _worktree_path: Option<&str>,
    ) -> BotResult<String> {
        Ok(conversation_id.to_string())
    }

    async fn query_topology(&self) -> BotResult<WorkspaceTopologySnapshot> {
        Ok(WorkspaceTopologySnapshot {
            hosts: Vec::new(),
            projects: Vec::new(),
            agents: Vec::new(),
            generated_at: Utc::now().to_rfc3339(),
        })
    }
}

#[tokio::test]
async fn dispatch_worker_batch_preserves_indices_and_surfaces_error_on_task_panic() {
    use std::str::FromStr;

    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("in-memory sqlite");
    ensure_bot_v2_schema(&pool).await.expect("bot v2 schema");
    BotDb::insert(
        &pool,
        NewBotRow {
            id: "bot-panic".into(),
            slug: "bot-panic".into(),
            name: "Panic Test Bot".into(),
            home_path: "/tmp/bot-panic".into(),
            default_agent_id: Some("claude_code".into()),
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("insert bot");

    let adapter = Arc::new(PanickingLaunchAdapter {
        panic_role_prefix: "panic-".into(),
    });
    let (event_tx, _rx) = broadcast::channel(64);
    let orchestrator =
        DefaultBotWorkerOrchestrator::with_event_sender(pool.clone(), adapter, event_tx);

    let item = orchestrator
        .item_service()
        .create_item(CreateBotItemRequest {
            bot_id: "bot-panic".into(),
            group_id: None,
            parent_item_id: None,
            title: "Panic batch item".into(),
            summary: "Verify panic handling preserves indices and surfaces errors".into(),
            status: BotItemStatus::Open,
            priority: BotItemPriority::Normal,
            source_kind: BotItemSourceKind::User,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create item");

    let make_req = |role: &str| DispatchWorkerRequest {
        bot_id: "bot-panic".into(),
        item_id: item.id.clone(),
        prompt: format!("Run {role}"),
        role_label: Some(role.into()),
        target_environment_id: None,
        target_project_id: None,
        worktree_strategy: BotWorktreeStrategy::Scratch,
        worktree_path: None,
        git_branch: None,
        agent_id: Some("claude_code".into()),
        model_id: None,
        completion_wake: BotWorkerCompletionWake::Always,
        connector_grants: Vec::new(),
    };

    // 1. Middle task panics: detailed outcomes must preserve length 3 and exact indices.
    let detailed = orchestrator
        .dispatch_worker_batch_detailed(vec![
            make_req("ok-0"),
            make_req("panic-1"),
            make_req("ok-2"),
        ])
        .await
        .expect("detailed batch dispatch");
    assert_eq!(detailed.len(), 3);
    match &detailed[0] {
        WorkerBatchDispatchOutcome::Persisted { worker } => {
            assert_eq!(worker.role_label.as_deref(), Some("ok-0"));
        }
        other => panic!("expected index 0 Persisted, got {other:?}"),
    }
    match &detailed[1] {
        WorkerBatchDispatchOutcome::Rejected { index, error } => {
            assert_eq!(*index, 1, "panicked task must keep original index 1");
            assert!(
                error.contains("panicked"),
                "expected panic message, got: {error}"
            );
        }
        other => panic!("expected index 1 Rejected, got {other:?}"),
    }
    match &detailed[2] {
        WorkerBatchDispatchOutcome::Persisted { worker } => {
            assert_eq!(worker.role_label.as_deref(), Some("ok-2"));
        }
        other => panic!("expected index 2 Persisted without index shift, got {other:?}"),
    }

    // 2. All tasks panic: `dispatch_worker_batch` must return Err, never Ok(vec![]).
    let all_panic_err = orchestrator
        .dispatch_worker_batch(vec![make_req("panic-a"), make_req("panic-b")])
        .await
        .expect_err("all-panicked batch must return Err instead of Ok(vec![])");
    match all_panic_err {
        BotError::Internal(err) => {
            let msg = err.to_string();
            assert!(
                msg.contains("panicked"),
                "expected panic detail in BotError::Internal, got: {msg}"
            );
        }
        other => panic!("expected BotError::Internal, got {other:?}"),
    }
}
