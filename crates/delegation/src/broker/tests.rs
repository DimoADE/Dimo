use std::sync::Arc;

use uuid::Uuid;

use super::*;
use crate::{
    testing::{
        MockDepthLookup, MockSpawner, MockStatusLookup, RecordingEventEmitter,
        RecordingMetaWriter,
    },
    types::{DelegationMatchKey, DelegationOutcome, DelegationSuccess},
};

async fn wait_until(cond: impl Fn() -> bool) {
    for _ in 0..400 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("timed out waiting for broker setup");
}

fn request(parent_session_id: Uuid) -> DelegationRequest {
    DelegationRequest {
        parent_connection_id: "parent-conn".to_string(),
        parent_session_id,
        parent_tool_use_id: "toolu_1".to_string(),
        agent_type: AgentId::parse("codex").unwrap(),
        task: "do the thing".to_string(),
        working_dir: Some("/work".to_string()),
        requested_working_dir: Some("/work".to_string()),
        external_handle: None,
        workspace_access: DelegationWorkspaceAccess::ReadOnlyShared,
    }
}

fn scope(parent_conversation_id: Uuid) -> DelegationScope {
    scope_for("parent-conn", parent_conversation_id)
}

fn scope_for(parent_connection_id: &str, parent_conversation_id: Uuid) -> DelegationScope {
    DelegationScope {
        parent_connection_id: parent_connection_id.to_string(),
        parent_conversation_id,
    }
}

struct Harness {
    broker: DelegationBroker,
    spawner: Arc<MockSpawner>,
    events: Arc<RecordingEventEmitter>,
    meta: Arc<RecordingMetaWriter>,
}

fn harness(depth: MockDepthLookup, config: DelegationConfig) -> Harness {
    let spawner = Arc::new(MockSpawner::new());
    let events = Arc::new(RecordingEventEmitter::default());
    let meta = Arc::new(RecordingMetaWriter::default());
    let broker = DelegationBroker::new(
        spawner.clone(),
        Arc::new(depth),
        Arc::new(MockStatusLookup::default()),
        meta.clone(),
        events.clone(),
        config,
    );
    Harness {
        broker,
        spawner,
        events,
        meta,
    }
}

#[tokio::test]
async fn happy_path_registers_running_then_completes() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    let report = h.broker.start_delegation(request(Uuid::nil())).await;

    assert_eq!(report.status, TaskStatus::Running);
    let call_id = report.task_id.clone().expect("task id");
    wait_until(|| h.broker.running_count() == 1).await;
    assert_eq!(h.events.started.lock().unwrap().len(), 1);
    assert_eq!(h.spawner.calls.lock().unwrap().prompts.len(), 1);

    let outcome = DelegationOutcome::Ok(DelegationSuccess {
        text: "all done".to_string(),
        child_session_id: h.spawner.child_session_id,
        child_agent_type: AgentId::parse("codex").unwrap(),
        turn_count: 1,
        duration_ms: 0,
        token_usage: None,
    });
    h.broker.complete_call(&call_id, outcome).await;

    assert_eq!(h.broker.running_count(), 0);
    let completed = h.broker.completed_report(&call_id).expect("completed");
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(completed.text.as_deref(), Some("all done"));
    assert_eq!(h.events.completed.lock().unwrap().len(), 1);
    match &h.events.completed.lock().unwrap()[0].outcome {
        DelegationOutcome::Ok(success) => {
            assert_eq!(Some(success.duration_ms), completed.duration_ms);
        }
        DelegationOutcome::Err { .. } => panic!("expected ok outcome"),
    }
    // Child is torn down (one-shot v1).
    assert_eq!(h.spawner.calls.lock().unwrap().disconnected.len(), 1);
    // Two meta writes: running, then terminal.
    assert_eq!(h.meta.writes.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn claims_a_noted_parent_tool_call_when_mcp_omits_the_id() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    h.broker.note_parent_tool_call(
        "parent-conn",
        "acp-tool-1",
        DelegationMatchKey {
            agent_type: AgentId::parse("codex").unwrap(),
            task: "do the thing".to_string(),
            working_dir: Some("/work".to_string()),
        },
    );
    let mut req = request(Uuid::nil());
    req.parent_tool_use_id.clear();
    let report = h.broker.start_delegation(req).await;
    assert_eq!(report.status, TaskStatus::Running);
    wait_until(|| h.events.started.lock().unwrap().len() == 1).await;
    assert_eq!(
        h.events.started.lock().unwrap()[0].parent_tool_use_id,
        "acp-tool-1"
    );
}

#[tokio::test]
async fn announces_the_child_conversation_before_the_agent_connects() {
    let mut spawner = MockSpawner::new();
    let release = Arc::new(tokio::sync::Notify::new());
    spawner.spawn_release_gate = Some(release.clone());
    let reached = spawner.spawn_reached_gate.clone();
    let spawner = Arc::new(spawner);
    let events = Arc::new(crate::testing::RecordingEventEmitter::default());
    let broker = DelegationBroker::new(
        spawner.clone(),
        Arc::new(MockDepthLookup::default()),
        Arc::new(crate::testing::MockStatusLookup::default()),
        Arc::new(crate::testing::RecordingMetaWriter::default()),
        events.clone(),
        DelegationConfig::default(),
    );
    let start_broker = broker.clone();
    let start =
        tokio::spawn(async move { start_broker.start_delegation(request(Uuid::nil())).await });
    reached.notified().await;

    assert_eq!(events.started.lock().unwrap().len(), 1);
    assert_ne!(
        events.started.lock().unwrap()[0].child_session_id,
        Uuid::nil()
    );

    release.notify_one();
    assert_eq!(start.await.unwrap().status, TaskStatus::Running);
}

#[tokio::test]
async fn lifecycle_events_reference_the_parent_conversation() {
    let parent_conversation_id = Uuid::new_v4();
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());

    let report = h
        .broker
        .start_delegation(request(parent_conversation_id))
        .await;
    let task_id = report.task_id.unwrap();
    h.broker
        .complete_call(&task_id, ok_outcome(h.spawner.child_session_id))
        .await;

    assert_eq!(
        h.events.started.lock().unwrap()[0].parent_conversation_id,
        parent_conversation_id
    );
    assert_eq!(
        h.events.completed.lock().unwrap()[0].parent_conversation_id,
        parent_conversation_id
    );
    assert_eq!(h.events.started.lock().unwrap()[0].delegation_id, task_id);
    assert_eq!(h.events.completed.lock().unwrap()[0].delegation_id, task_id);
}

#[tokio::test]
async fn depth_limit_rejects_before_spawning() {
    // Parent at depth 1 (root -> parent); with default limit 1 the child
    // would be depth 2 and must be rejected.
    let root = Uuid::from_u128(1);
    let parent = Uuid::from_u128(2);
    let h = harness(
        MockDepthLookup::chain(&[root, parent]),
        DelegationConfig::default(),
    );

    let report = h.broker.start_delegation(request(parent)).await;
    assert_eq!(report.status, TaskStatus::Failed);
    assert_eq!(report.error_code.as_deref(), Some("depth_limit"));
    assert!(report.task_id.is_none());
    // Never spawned.
    assert!(h.spawner.calls.lock().unwrap().spawned.is_empty());
    assert_eq!(h.broker.running_count(), 0);
}

#[tokio::test]
async fn depth_limit_is_capped_at_eight() {
    let chain = (1..=9).map(Uuid::from_u128).collect::<Vec<_>>();
    let parent = *chain.last().unwrap();
    let config = DelegationConfig {
        depth_limit: 9,
        ..DelegationConfig::default()
    };
    let h = harness(MockDepthLookup::chain(&chain), config);

    let report = h.broker.start_delegation(request(parent)).await;

    assert_eq!(report.status, TaskStatus::Failed);
    assert_eq!(report.error_code.as_deref(), Some("depth_limit"));
    assert!(h.spawner.calls.lock().unwrap().spawned.is_empty());
}

#[tokio::test]
async fn active_child_budget_rejects_parallel_fan_out_before_spawn() {
    let config = DelegationConfig {
        max_active_children: 1,
        ..DelegationConfig::default()
    };
    let h = harness(MockDepthLookup::default(), config);
    let mut first_request = request(Uuid::nil());
    first_request.workspace_access = DelegationWorkspaceAccess::WriteSerialized;
    let first = h.broker.start_delegation(first_request).await;
    assert_eq!(first.status, TaskStatus::Running);
    wait_until(|| h.spawner.calls.lock().unwrap().spawned.len() == 1).await;

    let rejected = h.broker.start_delegation(request(Uuid::nil())).await;
    assert_eq!(rejected.status, TaskStatus::Failed);
    assert_eq!(rejected.error_code.as_deref(), Some("active_child_limit"));
    assert_eq!(h.spawner.calls.lock().unwrap().spawned.len(), 1);
}

#[tokio::test]
async fn unknown_writers_are_serialized_for_the_same_working_directory() {
    let config = DelegationConfig {
        max_active_children: 2,
        ..DelegationConfig::default()
    };
    let h = harness(MockDepthLookup::default(), config);
    let mut first_request = request(Uuid::nil());
    first_request.workspace_access = DelegationWorkspaceAccess::WriteSerialized;
    let first = h.broker.start_delegation(first_request).await;
    let first_task_id = first.task_id.expect("first task accepted");
    wait_until(|| h.spawner.calls.lock().unwrap().spawned.len() == 1).await;
    wait_until(|| h.broker.running_count() == 1).await;

    let second_broker = h.broker.clone();
    let mut second_request = request(Uuid::nil());
    second_request.workspace_access = DelegationWorkspaceAccess::WriteSerialized;
    let second =
        tokio::spawn(async move { second_broker.start_delegation(second_request).await });
    tokio::task::yield_now().await;
    assert_eq!(
        h.spawner.calls.lock().unwrap().spawned.len(),
        1,
        "second writer must wait before spawning"
    );

    h.broker
        .complete_call(&first_task_id, ok_outcome(h.spawner.child_session_id))
        .await;
    let second = tokio::time::timeout(Duration::from_secs(1), second)
        .await
        .expect("second writer unblocked")
        .expect("join second writer");
    assert_eq!(second.status, TaskStatus::Running);
    assert_eq!(h.spawner.calls.lock().unwrap().spawned.len(), 2);
}

#[tokio::test]
async fn call_budget_counts_completed_and_failed_attempts() {
    let config = DelegationConfig {
        max_active_children: 2,
        max_calls_per_parent: 2,
        ..DelegationConfig::default()
    };
    let h = harness(MockDepthLookup::default(), config);
    for _ in 0..2 {
        let started = h.broker.start_delegation(request(Uuid::nil())).await;
        let task_id = started.task_id.expect("accepted task");
        wait_until(|| h.broker.running_count() == 1).await;
        h.broker
            .complete_call(&task_id, ok_outcome(h.spawner.child_session_id))
            .await;
    }

    let rejected = h.broker.start_delegation(request(Uuid::nil())).await;
    assert_eq!(rejected.status, TaskStatus::Failed);
    assert_eq!(rejected.error_code.as_deref(), Some("call_limit"));
    assert_eq!(h.spawner.calls.lock().unwrap().spawned.len(), 2);
}

#[tokio::test]
async fn result_text_uses_the_snapshotted_byte_limit() {
    let outcome = ok_text_outcome(Uuid::new_v4(), "界".repeat(1_000));
    let (_, text, _, _) = terminal_fields(&outcome, 1_024);
    let text = text.expect("capped result");
    assert!(text.len() <= 1_024);
    assert!(text.is_char_boundary(text.len()));
}

#[tokio::test]
async fn spawn_failure_returns_failed_report() {
    let mut spawner = MockSpawner::new();
    spawner.spawn_error = Some("no binary".to_string());
    let spawner = Arc::new(spawner);
    let broker = DelegationBroker::new(
        spawner.clone(),
        Arc::new(MockDepthLookup::default()),
        Arc::new(MockStatusLookup::default()),
        Arc::new(RecordingMetaWriter::default()),
        Arc::new(RecordingEventEmitter::default()),
        DelegationConfig::default(),
    );

    let report = broker.start_delegation(request(Uuid::nil())).await;
    assert_eq!(report.status, TaskStatus::Failed);
    assert_eq!(report.error_code.as_deref(), Some("spawn_failed"));
    assert_eq!(broker.running_count(), 0);
}

#[tokio::test]
async fn disabled_config_returns_canceled() {
    let config = DelegationConfig {
        enabled: false,
        ..DelegationConfig::default()
    };
    let h = harness(MockDepthLookup::default(), config);
    let report = h.broker.start_delegation(request(Uuid::nil())).await;
    assert_eq!(report.status, TaskStatus::Canceled);
    assert!(h.spawner.calls.lock().unwrap().spawned.is_empty());
}

#[tokio::test]
async fn complete_call_with_error_marks_failed() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    let report = h.broker.start_delegation(request(Uuid::nil())).await;
    let call_id = report.task_id.unwrap();

    h.broker
        .complete_call(
            &call_id,
            DelegationOutcome::from_err(DelegationError::ChildRefusal, None),
        )
        .await;

    let completed = h.broker.completed_report(&call_id).unwrap();
    assert_eq!(completed.status, TaskStatus::Failed);
    assert_eq!(completed.error_code.as_deref(), Some("child_refusal"));
}

fn ok_outcome(child: Uuid) -> DelegationOutcome {
    ok_text_outcome(child, "all done".to_string())
}

fn ok_text_outcome(child: Uuid, text: String) -> DelegationOutcome {
    DelegationOutcome::Ok(DelegationSuccess {
        text,
        child_session_id: child,
        child_agent_type: AgentId::parse("codex").unwrap(),
        turn_count: 1,
        duration_ms: 0,
        token_usage: None,
    })
}

#[tokio::test]
async fn status_immediate_reflects_running_then_completed() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    let call_id = h
        .broker
        .start_delegation(request(Uuid::nil()))
        .await
        .task_id
        .unwrap();

    let running = h
        .broker
        .get_tasks_status(
            &scope(Uuid::nil()),
            std::slice::from_ref(&call_id),
            StatusWait::Immediate,
        )
        .await;
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].status, TaskStatus::Running);

    h.broker
        .complete_call(&call_id, ok_outcome(h.spawner.child_session_id))
        .await;

    let done = h
        .broker
        .get_tasks_status(&scope(Uuid::nil()), &[call_id], StatusWait::Immediate)
        .await;
    assert_eq!(done[0].status, TaskStatus::Completed);
}

#[tokio::test]
async fn identical_parallel_tasks_keep_independent_task_ids() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    let (first, second) = tokio::join!(
        h.broker.start_delegation(request(Uuid::nil())),
        h.broker.start_delegation(request(Uuid::nil())),
    );
    let first_id = first.task_id.unwrap();
    let second_id = second.task_id.unwrap();
    assert_ne!(first_id, second_id);

    h.broker
        .complete_call(
            &first_id,
            ok_text_outcome(h.spawner.child_session_id, "first result".to_string()),
        )
        .await;
    let reports = h
        .broker
        .get_tasks_status(
            &scope(Uuid::nil()),
            &[first_id, second_id],
            StatusWait::Immediate,
        )
        .await;

    assert_eq!(reports[0].status, TaskStatus::Completed);
    assert_eq!(reports[0].text.as_deref(), Some("first result"));
    assert_eq!(reports[1].status, TaskStatus::Running);
}

#[tokio::test]
async fn status_wait_blocks_until_completion() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    let call_id = h
        .broker
        .start_delegation(request(Uuid::nil()))
        .await
        .task_id
        .unwrap();

    let broker = h.broker.clone();
    let child = h.spawner.child_session_id;
    let id = call_id.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        broker.complete_call(&id, ok_outcome(child)).await;
    });

    let reports = h
        .broker
        .get_tasks_status(&scope(Uuid::nil()), &[call_id], StatusWait::Bounded(5_000))
        .await;
    assert_eq!(reports[0].status, TaskStatus::Completed);
}

#[tokio::test]
async fn status_unknown_for_unrecognized_id() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    let reports = h
        .broker
        .get_tasks_status(
            &scope(Uuid::nil()),
            &["nope".to_string()],
            StatusWait::Immediate,
        )
        .await;
    assert_eq!(reports[0].status, TaskStatus::Unknown);
}

#[tokio::test]
async fn status_falls_back_to_db_for_evicted_task() {
    let status = Arc::new(MockStatusLookup {
        record: Some(ChildStatusRecord {
            child_session_id: Uuid::from_u128(7),
            parent_conversation_id: Some(Uuid::nil()),
            status: TaskStatus::Completed,
            agent_type: Some(AgentId::parse("gemini").unwrap()),
        }),
    });
    let broker = DelegationBroker::new(
        Arc::new(MockSpawner::new()),
        Arc::new(MockDepthLookup::default()),
        status,
        Arc::new(RecordingMetaWriter::default()),
        Arc::new(RecordingEventEmitter::default()),
        DelegationConfig::default(),
    );
    let reports = broker
        .get_tasks_status(
            &scope(Uuid::nil()),
            &["evicted".to_string()],
            StatusWait::Immediate,
        )
        .await;
    assert_eq!(reports[0].status, TaskStatus::Completed);
    assert_eq!(reports[0].child_session_id, Some(Uuid::from_u128(7)));
}

#[tokio::test]
async fn cancel_running_task_marks_canceled_and_tears_down() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    let started = h.broker.start_delegation(request(Uuid::nil())).await;
    let call_id = started.task_id.clone().unwrap();
    let child_session_id = started.child_session_id.expect("child session");

    let report = h
        .broker
        .cancel_delegation(&scope(Uuid::nil()), &call_id)
        .await;
    assert_eq!(report.status, TaskStatus::Canceled);
    assert_eq!(h.broker.running_count(), 0);
    let calls = h.spawner.calls.lock().unwrap();
    assert_eq!(calls.canceled.len(), 1);
    assert_eq!(calls.released, vec![child_session_id]);
    assert_eq!(calls.disconnected.len(), 1);
}

#[tokio::test]
async fn cancel_already_completed_returns_completed() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    let call_id = h
        .broker
        .start_delegation(request(Uuid::nil()))
        .await
        .task_id
        .unwrap();
    h.broker
        .complete_call(&call_id, ok_outcome(h.spawner.child_session_id))
        .await;

    let report = h
        .broker
        .cancel_delegation(&scope(Uuid::nil()), &call_id)
        .await;
    assert_eq!(report.status, TaskStatus::Completed);
    assert!(h.spawner.calls.lock().unwrap().canceled.is_empty());
}

#[tokio::test]
async fn completed_status_does_not_duplicate_child_output_in_memory() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    let started = h.broker.start_delegation(request(Uuid::nil())).await;
    let task_id = started.task_id.clone().unwrap();
    let child_session_id = started.child_session_id.expect("child session");
    h.broker
        .complete_call(
            &task_id,
            ok_text_outcome(child_session_id, "x".repeat(300 * 1024)),
        )
        .await;

    let reports = h
        .broker
        .get_tasks_status(&scope(Uuid::nil()), &[task_id], StatusWait::Immediate)
        .await;

    assert_eq!(reports[0].status, TaskStatus::Completed);
    assert_eq!(reports[0].child_session_id, Some(child_session_id));
    let text = reports[0].text.as_ref().expect("capped result");
    assert!(text.len() <= 256 * 1024);
}

#[tokio::test]
async fn early_completion_during_setup_is_not_dropped() {
    // A child that finishes while start_delegation is still parked in
    // send_prompt_linked must have its terminal applied at registration,
    // not dropped.
    let mut spawner = MockSpawner::new();
    let release = Arc::new(tokio::sync::Notify::new());
    spawner.release_gate = Some(release.clone());
    let reached = spawner.send_reached_gate.clone();
    let captured = spawner.captured_call_id.clone();
    let child = spawner.child_session_id;
    let spawner = Arc::new(spawner);
    let events = Arc::new(RecordingEventEmitter::default());

    let broker = DelegationBroker::new(
        spawner,
        Arc::new(MockDepthLookup::default()),
        Arc::new(MockStatusLookup::default()),
        Arc::new(RecordingMetaWriter::default()),
        events.clone(),
        DelegationConfig::default(),
    );

    let start_broker = broker.clone();
    let start =
        tokio::spawn(async move { start_broker.start_delegation(request(Uuid::nil())).await });

    // Wait until start_delegation is parked inside send_prompt_linked, then
    // complete the call before it registers as running.
    reached.notified().await;
    let call_id = captured.lock().unwrap().clone().expect("captured call id");
    broker.complete_call(&call_id, ok_outcome(child)).await;
    release.notify_one();

    let report = start.await.unwrap();
    assert_eq!(
        report.status,
        TaskStatus::Completed,
        "early terminal applied"
    );
    assert_eq!(broker.running_count(), 0);
    let done = broker
        .get_tasks_status(&scope(Uuid::nil()), &[call_id], StatusWait::Immediate)
        .await;
    assert_eq!(done[0].status, TaskStatus::Completed);
    assert_eq!(*events.order.lock().unwrap(), vec!["started", "completed"]);
}

#[tokio::test]
async fn empty_tool_use_id_gets_synthetic_id_and_skips_meta() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    let mut req = request(Uuid::nil());
    req.parent_tool_use_id = String::new();

    let report = h.broker.start_delegation(req).await;
    assert_eq!(report.status, TaskStatus::Running);
    // Synthetic ids have no real tool call, so no meta is written.
    assert!(h.meta.writes.lock().unwrap().is_empty());
    // The start event still fires (UI can show the card by connection).
    assert_eq!(h.events.started.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn status_wait_does_not_hang_on_db_recovered_running() {
    // A task resolvable only from the DB (as Running) has no in-memory entry,
    // so no notify will ever fire for it. An Infinite wait must still return.
    let status = Arc::new(MockStatusLookup {
        record: Some(ChildStatusRecord {
            child_session_id: Uuid::nil(),
            parent_conversation_id: Some(Uuid::nil()),
            status: TaskStatus::Running,
            agent_type: None,
        }),
    });
    let broker = DelegationBroker::new(
        Arc::new(MockSpawner::new()),
        Arc::new(MockDepthLookup::default()),
        status,
        Arc::new(RecordingMetaWriter::default()),
        Arc::new(RecordingEventEmitter::default()),
        DelegationConfig::default(),
    );

    let reports = tokio::time::timeout(
        Duration::from_secs(1),
        broker.get_tasks_status(
            &scope(Uuid::nil()),
            &["db-only".to_string()],
            StatusWait::Infinite,
        ),
    )
    .await
    .expect("must not block on a DB-only running task");
    assert_eq!(reports[0].status, TaskStatus::Running);
}

#[tokio::test]
async fn cancel_during_setup_window_is_honored() {
    let mut spawner = MockSpawner::new();
    let release = Arc::new(tokio::sync::Notify::new());
    spawner.release_gate = Some(release.clone());
    let reached = spawner.send_reached_gate.clone();
    let captured = spawner.captured_call_id.clone();
    let spawner = Arc::new(spawner);

    let broker = DelegationBroker::new(
        spawner.clone(),
        Arc::new(MockDepthLookup::default()),
        Arc::new(MockStatusLookup::default()),
        Arc::new(RecordingMetaWriter::default()),
        Arc::new(RecordingEventEmitter::default()),
        DelegationConfig::default(),
    );

    let start_broker = broker.clone();
    let start =
        tokio::spawn(async move { start_broker.start_delegation(request(Uuid::nil())).await });

    // Cancel while start_delegation is parked in send (task is in `setups`).
    reached.notified().await;
    let call_id = captured.lock().unwrap().clone().expect("captured call id");
    let cancel_report = broker
        .cancel_delegation(&scope(Uuid::nil()), &call_id)
        .await;
    assert_eq!(cancel_report.status, TaskStatus::Canceled);
    assert_eq!(spawner.calls.lock().unwrap().canceled.len(), 1);
    assert_eq!(spawner.calls.lock().unwrap().disconnected.len(), 1);
    release.notify_one();

    let start_report = start.await.unwrap();
    // start_delegation drained the buffered cancel → resolved as Canceled,
    // never left running, and tore the child down.
    assert_eq!(start_report.status, TaskStatus::Canceled);
    assert_eq!(broker.running_count(), 0);
    assert!(
        !spawner.calls.lock().unwrap().disconnected.is_empty(),
        "setup teardown is idempotent"
    );
}

#[tokio::test]
async fn early_cancel_wins_over_later_setup_completion() {
    let mut spawner = MockSpawner::new();
    let release = Arc::new(tokio::sync::Notify::new());
    spawner.release_gate = Some(release.clone());
    let reached = spawner.send_reached_gate.clone();
    let captured = spawner.captured_call_id.clone();
    let child = spawner.child_session_id;
    let spawner = Arc::new(spawner);
    let broker = DelegationBroker::new(
        spawner,
        Arc::new(MockDepthLookup::default()),
        Arc::new(MockStatusLookup::default()),
        Arc::new(RecordingMetaWriter::default()),
        Arc::new(RecordingEventEmitter::default()),
        DelegationConfig::default(),
    );
    let start_broker = broker.clone();
    let start =
        tokio::spawn(async move { start_broker.start_delegation(request(Uuid::nil())).await });
    reached.notified().await;
    let call_id = captured.lock().unwrap().clone().expect("captured call id");

    let canceled = broker
        .cancel_delegation(&scope(Uuid::nil()), &call_id)
        .await;
    assert_eq!(canceled.status, TaskStatus::Canceled);
    broker.complete_call(&call_id, ok_outcome(child)).await;
    release.notify_one();

    let report = start.await.unwrap();
    assert_eq!(report.status, TaskStatus::Canceled);
}

#[tokio::test]
async fn external_handle_cancel_stops_the_correlated_task() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    let mut req = request(Uuid::nil());
    req.external_handle = Some("mcp-request-1".to_string());
    let started = h.broker.start_delegation(req).await;

    let canceled = h
        .broker
        .cancel_external(&scope(Uuid::nil()), "mcp-request-1")
        .await
        .expect("running handle resolves to a task");

    assert_eq!(canceled.task_id, started.task_id);
    assert_eq!(canceled.status, TaskStatus::Canceled);
    assert_eq!(h.spawner.calls.lock().unwrap().canceled.len(), 1);
}

#[tokio::test]
async fn external_cancel_before_call_prevents_spawn() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    assert!(
        h.broker
            .cancel_external(&scope(Uuid::nil()), "mcp-request-early")
            .await
            .is_none()
    );
    let mut req = request(Uuid::nil());
    req.external_handle = Some("mcp-request-early".to_string());

    let report = h.broker.start_delegation(req).await;

    assert_eq!(report.status, TaskStatus::Canceled);
    assert!(h.spawner.calls.lock().unwrap().spawned.is_empty());
}

#[tokio::test]
async fn consumed_pre_cancel_does_not_evict_a_reused_handle() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    let parent = scope(Uuid::nil());

    h.broker.cancel_external(&parent, "reused").await;
    let mut first = request(Uuid::nil());
    first.external_handle = Some("reused".to_string());
    assert_eq!(
        h.broker.start_delegation(first).await.status,
        TaskStatus::Canceled
    );

    for index in 0..(TOMBSTONE_CAP - 1) {
        h.broker
            .cancel_external(&parent, &format!("other-{index}"))
            .await;
    }
    h.broker.cancel_external(&parent, "reused").await;
    h.broker.cancel_external(&parent, "overflow").await;

    let mut reused = request(Uuid::nil());
    reused.external_handle = Some("reused".to_string());
    assert_eq!(
        h.broker.start_delegation(reused).await.status,
        TaskStatus::Canceled
    );
}

#[tokio::test]
async fn setup_cancel_remains_terminal_when_send_later_fails() {
    let mut spawner = MockSpawner::new();
    spawner.send_error = Some("late send failure".to_string());
    let release = Arc::new(tokio::sync::Notify::new());
    spawner.release_gate = Some(release.clone());
    let reached = spawner.send_reached_gate.clone();
    let captured = spawner.captured_call_id.clone();
    let spawner = Arc::new(spawner);
    let broker = DelegationBroker::new(
        spawner,
        Arc::new(MockDepthLookup::default()),
        Arc::new(MockStatusLookup::default()),
        Arc::new(RecordingMetaWriter::default()),
        Arc::new(RecordingEventEmitter::default()),
        DelegationConfig::default(),
    );
    let start_broker = broker.clone();
    let start =
        tokio::spawn(async move { start_broker.start_delegation(request(Uuid::nil())).await });
    reached.notified().await;
    let call_id = captured.lock().unwrap().clone().expect("captured call id");
    let canceled = broker
        .cancel_delegation(&scope(Uuid::nil()), &call_id)
        .await;
    assert_eq!(canceled.status, TaskStatus::Canceled);
    release.notify_one();

    let report = start.await.unwrap();
    assert_eq!(report.status, TaskStatus::Canceled);
    assert_eq!(report.error_code.as_deref(), Some("canceled"));
    let status = broker
        .get_tasks_status(&scope(Uuid::nil()), &[call_id], StatusWait::Immediate)
        .await;
    assert_eq!(status[0].status, TaskStatus::Canceled);
}

#[tokio::test]
async fn linked_send_failure_emits_a_durable_terminal_lifecycle() {
    let mut spawner = MockSpawner::new();
    spawner.send_error_after_link = Some("agent rejected first prompt".to_string());
    let events = Arc::new(RecordingEventEmitter::default());
    let broker = DelegationBroker::new(
        Arc::new(spawner),
        Arc::new(MockDepthLookup::default()),
        Arc::new(MockStatusLookup::default()),
        Arc::new(RecordingMetaWriter::default()),
        events.clone(),
        DelegationConfig::default(),
    );

    let report = broker.start_delegation(request(Uuid::nil())).await;

    assert_eq!(report.status, TaskStatus::Failed);
    assert_eq!(
        events.order.lock().unwrap().as_slice(),
        &["started", "completed"]
    );
    assert_eq!(events.started.lock().unwrap().len(), 1);
    assert_eq!(events.completed.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn parent_closed_cascades_only_its_running_children() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());
    let first = h
        .broker
        .start_delegation(request(Uuid::nil()))
        .await
        .task_id
        .unwrap();
    let second = h
        .broker
        .start_delegation(request(Uuid::nil()))
        .await
        .task_id
        .unwrap();
    let mut other_parent = request(Uuid::nil());
    other_parent.parent_connection_id = "conn-2".to_string();
    let unaffected = h
        .broker
        .start_delegation(other_parent)
        .await
        .task_id
        .unwrap();

    let canceled = h.broker.parent_closed("parent-conn").await;

    assert_eq!(canceled.len(), 2);
    assert!(
        canceled
            .iter()
            .all(|report| report.status == TaskStatus::Canceled)
    );
    let status = h
        .broker
        .get_tasks_status(&scope(Uuid::nil()), &[first, second], StatusWait::Immediate)
        .await;
    let unaffected_status = h
        .broker
        .get_tasks_status(
            &scope_for("conn-2", Uuid::nil()),
            &[unaffected],
            StatusWait::Immediate,
        )
        .await;
    assert_eq!(status[0].status, TaskStatus::Canceled);
    assert_eq!(status[1].status, TaskStatus::Canceled);
    assert_eq!(unaffected_status[0].status, TaskStatus::Running);
}

#[tokio::test]
async fn parent_closed_before_call_prevents_child_spawn() {
    let h = harness(MockDepthLookup::default(), DelegationConfig::default());

    h.broker.parent_closed("parent-conn").await;
    let report = h.broker.start_delegation(request(Uuid::nil())).await;

    assert_eq!(report.status, TaskStatus::Canceled);
    assert!(h.spawner.calls.lock().unwrap().spawned.is_empty());
}

#[tokio::test]
async fn parent_closed_during_setup_cancels_the_child() {
    let mut spawner = MockSpawner::new();
    let release = Arc::new(tokio::sync::Notify::new());
    spawner.release_gate = Some(release.clone());
    let reached = spawner.send_reached_gate.clone();
    let spawner = Arc::new(spawner);
    let broker = DelegationBroker::new(
        spawner.clone(),
        Arc::new(MockDepthLookup::default()),
        Arc::new(MockStatusLookup::default()),
        Arc::new(RecordingMetaWriter::default()),
        Arc::new(RecordingEventEmitter::default()),
        DelegationConfig::default(),
    );
    let start_broker = broker.clone();
    let start =
        tokio::spawn(async move { start_broker.start_delegation(request(Uuid::nil())).await });
    reached.notified().await;

    let canceled = broker.parent_closed("parent-conn").await;
    assert_eq!(spawner.calls.lock().unwrap().canceled.len(), 1);
    assert_eq!(spawner.calls.lock().unwrap().disconnected.len(), 1);
    release.notify_one();

    assert_eq!(canceled.len(), 1);
    assert_eq!(canceled[0].status, TaskStatus::Canceled);
    assert_eq!(start.await.unwrap().status, TaskStatus::Canceled);
    assert!(
        !spawner.calls.lock().unwrap().disconnected.is_empty(),
        "setup teardown is idempotent"
    );
}

#[tokio::test]
async fn parent_close_lease_survives_closed_history_eviction() {
    let mut spawner = MockSpawner::new();
    let release = Arc::new(tokio::sync::Notify::new());
    spawner.spawn_release_gate = Some(release.clone());
    let reached = spawner.spawn_reached_gate.clone();
    let spawner = Arc::new(spawner);
    let broker = DelegationBroker::new(
        spawner.clone(),
        Arc::new(MockDepthLookup::default()),
        Arc::new(MockStatusLookup::default()),
        Arc::new(RecordingMetaWriter::default()),
        Arc::new(RecordingEventEmitter::default()),
        DelegationConfig::default(),
    );
    let start_broker = broker.clone();
    let start =
        tokio::spawn(async move { start_broker.start_delegation(request(Uuid::nil())).await });
    reached.notified().await;

    broker.parent_closed("parent-conn").await;
    for index in 0..TOMBSTONE_CAP {
        broker.parent_closed(&format!("newer-parent-{index}")).await;
    }
    release.notify_one();

    assert_eq!(start.await.unwrap().status, TaskStatus::Canceled);
    assert!(spawner.calls.lock().unwrap().prompts.is_empty());
    assert_eq!(spawner.calls.lock().unwrap().disconnected.len(), 1);
}

#[tokio::test]
async fn parent_close_lease_starts_before_async_depth_lookup() {
    let reached = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let depth = MockDepthLookup {
        parents: HashMap::new(),
        reached_gate: Some(reached.clone()),
        release_gate: Some(release.clone()),
    };
    let h = Arc::new(harness(depth, DelegationConfig::default()));
    let start = tokio::spawn({
        let h = h.clone();
        async move { h.broker.start_delegation(request(Uuid::nil())).await }
    });
    reached.notified().await;

    h.broker.parent_closed("parent-conn").await;
    for index in 0..TOMBSTONE_CAP {
        h.broker
            .parent_closed(&format!("newer-depth-parent-{index}"))
            .await;
    }
    release.notify_one();

    assert_eq!(start.await.unwrap().status, TaskStatus::Canceled);
    assert!(h.spawner.calls.lock().unwrap().spawned.is_empty());
}

#[test]
fn completed_cache_evicts_oldest_text_for_the_same_parent() {
    let mut inner = PendingInner::default();
    for index in 0..3 {
        insert_completed(
            &mut inner,
            format!("task-{index}"),
            CompletedTask {
                parent_connection_id: "parent".into(),
                parent_conversation_id: Uuid::nil(),
                status: TaskStatus::Completed,
                child_session_id: None,
                agent_type: None,
                text: Some("x".repeat(8)),
                error_code: None,
                message: None,
                duration_ms: None,
            },
            16,
        );
    }
    assert!(!inner.completed.contains_key("task-0"));
    assert!(inner.completed.contains_key("task-2"));
    assert_eq!(inner.completed["task-2"].text.as_deref(), Some("xxxxxxxx"));
}

#[test]
fn parent_close_drops_that_parents_cached_results() {
    let mut inner = PendingInner::default();
    insert_completed(
        &mut inner,
        "keep".into(),
        CompletedTask {
            parent_connection_id: "other".into(),
            parent_conversation_id: Uuid::nil(),
            status: TaskStatus::Completed,
            child_session_id: None,
            agent_type: None,
            text: Some("kept".into()),
            error_code: None,
            message: None,
            duration_ms: None,
        },
        0,
    );
    insert_completed(
        &mut inner,
        "drop".into(),
        CompletedTask {
            parent_connection_id: "parent".into(),
            parent_conversation_id: Uuid::nil(),
            status: TaskStatus::Completed,
            child_session_id: None,
            agent_type: None,
            text: Some("gone".into()),
            error_code: None,
            message: None,
            duration_ms: None,
        },
        0,
    );
    drop_completed_for_parent(&mut inner, "parent");
    assert!(inner.completed.contains_key("keep"));
    assert!(!inner.completed.contains_key("drop"));
}

#[test]
fn parent_setup_lease_drop_survives_poisoned_mutex_without_aborting() {
    let pending = Arc::new(Mutex::new(PendingInner::default()));
    let revoked = Arc::new(AtomicBool::new(false));
    {
        let mut guard = pending.lock().unwrap();
        guard
            .parent_setup_leases
            .entry("parent-poison".to_string())
            .or_default()
            .push(Arc::downgrade(&revoked));
    }

    // Poison `pending` from another thread.
    let poison_target = Arc::clone(&pending);
    let _ = std::thread::spawn(move || {
        let _guard = poison_target.lock().unwrap();
        panic!("intentional poison");
    })
    .join();
    assert!(pending.is_poisoned());

    // Dropping a ParentSetupLease during an active unwind must NEVER double-panic abort.
    let lease_pending = Arc::clone(&pending);
    let lease_revoked = Arc::clone(&revoked);
    let unwind_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _lease = ParentSetupLease {
            pending: lease_pending,
            parent_connection_id: "parent-poison".to_string(),
            revoked: lease_revoked,
        };
        panic!("simulated unwind while holding ParentSetupLease");
    }));
    assert!(
        unwind_result.is_err(),
        "outer panic should unwind cleanly instead of aborting"
    );

    let guard = pending.lock().unwrap_or_else(|e| e.into_inner());
    assert!(
        !guard.parent_setup_leases.contains_key("parent-poison"),
        "ParentSetupLease::drop should still clean up its lease entry after poison recovery"
    );
}
