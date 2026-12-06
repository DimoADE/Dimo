use super::*;
use crate::ConversationInputControl;
use crate::collaboration::test_support::*;

struct ModeDispatcher {
    calls: Arc<std::sync::Mutex<Vec<AssistantDeliveryMode>>>,
    turn_id: Uuid,
    pool: SqlitePool,
}

#[tokio::test]
async fn exact_claim_without_input_resumes_submission_once() {
    for mode in [
        AssistantDeliveryMode::Queue,
        AssistantDeliveryMode::Guide,
        AssistantDeliveryMode::Interrupt,
    ] {
        let pool = setup_pool().await;
        let conversation = Uuid::new_v4();
        create_session(&pool, conversation, Uuid::new_v4(), None).await;
        let request = send_for(
            conversation,
            conversation,
            CompanionWritePolicy::SameWorkspace,
        );
        let digest = if mode == AssistantDeliveryMode::Queue {
            digest_text(&request.text)
        } else {
            digest_text(&json!({"text": request.text, "deliveryMode": mode}).to_string())
        };
        let principal =
            json!({"kind": "companion", "parentConversationId": conversation}).to_string();
        assert!(matches!(
            reserve_send_claim(
                &pool,
                &conversation.to_string(),
                &request.operation_id.to_string(),
                &digest,
                &principal
            )
            .await
            .unwrap(),
            ClaimGate::Reserved
        ));
        let context = DeliveryContext {
            delivery_mode: mode,
            ..Default::default()
        };
        let first = send_session_input_with(&pool, request.clone(), &context)
            .await
            .unwrap();
        let replay = send_session_input_with(&pool, request, &context)
            .await
            .unwrap();
        assert_eq!(first.input_id, replay.input_id);
        assert!(replay.idempotent_replay);
        assert_eq!(input_count(&pool, conversation).await, 1);
        let counts: i64 = sqlx::query_scalar(
            "SELECT SUM(counts) FROM collaboration_send_claim WHERE conversation_id = ?",
        )
        .bind(conversation.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(counts, 1);
    }
}

#[tokio::test]
async fn matching_digest_in_progress_does_not_own_another_operations_claim() {
    let pool = setup_pool().await;
    let conversation = Uuid::new_v4();
    create_session(&pool, conversation, Uuid::new_v4(), None).await;
    let request = send_for(
        conversation,
        conversation,
        CompanionWritePolicy::SameWorkspace,
    );
    let principal = json!({"kind": "companion", "parentConversationId": conversation}).to_string();
    reserve_send_claim(
        &pool,
        &conversation.to_string(),
        &Uuid::new_v4().to_string(),
        &digest_text(&request.text),
        &principal,
    )
    .await
    .unwrap();
    let error = send_session_input_with(&pool, request, &DeliveryContext::default())
        .await
        .unwrap_err();
    assert_eq!(error.code, delivery_in_progress().code);
    assert_eq!(input_count(&pool, conversation).await, 0);
}

#[async_trait]
impl IdleTurnDispatcher for ModeDispatcher {
    async fn start_if_idle(&self, conversation_id: Uuid) -> Result<Option<Uuid>, String> {
        Ok(dispatch_first_input(&self.pool, conversation_id, self.turn_id).await)
    }

    async fn deliver_running_input(
        &self,
        _: Uuid,
        _: Uuid,
        _: Uuid,
        mode: AssistantDeliveryMode,
    ) -> Result<Option<Uuid>, String> {
        self.calls.lock().unwrap().push(mode);
        Ok(Some(self.turn_id))
    }
}

#[tokio::test]
async fn busy_delivery_obeys_each_selected_mode_and_replays_once() {
    for mode in [
        AssistantDeliveryMode::Queue,
        AssistantDeliveryMode::Interrupt,
        AssistantDeliveryMode::Guide,
    ] {
        let pool = setup_pool().await;
        let conversation = Uuid::new_v4();
        create_session(&pool, conversation, Uuid::new_v4(), None).await;
        mark_running(&pool, conversation).await;
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let context = DeliveryContext {
            delivery_mode: mode,
            dispatcher: Some(Arc::new(ModeDispatcher {
                calls: calls.clone(),
                turn_id: Uuid::new_v4(),
                pool: pool.clone(),
            })),
            ..Default::default()
        };
        let request = send_for(
            conversation,
            conversation,
            CompanionWritePolicy::SameWorkspace,
        );
        let first = send_session_input_with(&pool, request.clone(), &context)
            .await
            .unwrap();
        let replay = send_session_input_with(&pool, request, &context)
            .await
            .unwrap();
        assert_eq!(first.input_id, replay.input_id);
        assert_eq!(input_count(&pool, conversation).await, 1);
        let expected = if mode == AssistantDeliveryMode::Queue {
            vec![]
        } else {
            vec![mode]
        };
        assert_eq!(*calls.lock().unwrap(), expected);
        assert_eq!(
            first.delivered,
            if mode == AssistantDeliveryMode::Queue {
                "queued"
            } else {
                "dispatched"
            }
        );
    }
}

#[tokio::test]
async fn idle_delivery_starts_normally_for_every_mode() {
    for mode in [
        AssistantDeliveryMode::Interrupt,
        AssistantDeliveryMode::Guide,
    ] {
        let pool = setup_pool().await;
        let conversation = Uuid::new_v4();
        create_session(&pool, conversation, Uuid::new_v4(), None).await;
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let context = DeliveryContext {
            delivery_mode: mode,
            dispatcher: Some(Arc::new(ModeDispatcher {
                calls: calls.clone(),
                turn_id: Uuid::new_v4(),
                pool: pool.clone(),
            })),
            ..Default::default()
        };
        let receipt = send_session_input_with(
            &pool,
            send_for(
                conversation,
                conversation,
                CompanionWritePolicy::SameWorkspace,
            ),
            &context,
        )
        .await
        .unwrap();
        assert_eq!(receipt.delivered, "dispatched");
        assert!(calls.lock().unwrap().is_empty());
    }
}

#[test]
fn delivery_mode_defaults_to_queue_and_rejects_unknown_modes() {
    assert_eq!(
        AssistantDeliveryMode::default(),
        AssistantDeliveryMode::Queue
    );
    assert_eq!(
        serde_json::from_value::<AssistantDeliveryMode>(json!("guide")).unwrap(),
        AssistantDeliveryMode::Guide
    );
    assert!(serde_json::from_value::<AssistantDeliveryMode>(json!("silent-fallback")).is_err());
}

#[tokio::test]
async fn unavailable_running_delivery_cancels_input_without_silent_queue_or_retry() {
    for mode in [
        AssistantDeliveryMode::Interrupt,
        AssistantDeliveryMode::Guide,
    ] {
        let pool = setup_pool().await;
        let conversation = Uuid::new_v4();
        create_session(&pool, conversation, Uuid::new_v4(), None).await;
        mark_running(&pool, conversation).await;
        let context = DeliveryContext {
            delivery_mode: mode,
            ..Default::default()
        };
        let request = send_for(
            conversation,
            conversation,
            CompanionWritePolicy::SameWorkspace,
        );
        for _ in 0..2 {
            let error = send_session_input_with(&pool, request.clone(), &context)
                .await
                .unwrap_err();
            assert_eq!(error.code, "delivery_mode_failed");
        }
        let inputs = ConversationInputControl::new(pool)
            .list(conversation)
            .await
            .unwrap();
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].status, crate::ConversationInputStatus::Cancelled);
    }
}

#[tokio::test]
async fn retry_with_a_different_delivery_mode_conflicts() {
    let pool = setup_pool().await;
    let conversation = Uuid::new_v4();
    create_session(&pool, conversation, Uuid::new_v4(), None).await;
    let request = send_for(
        conversation,
        conversation,
        CompanionWritePolicy::SameWorkspace,
    );
    send_session_input_with(&pool, request.clone(), &DeliveryContext::default())
        .await
        .unwrap();
    let error = send_session_input_with(
        &pool,
        request,
        &DeliveryContext {
            delivery_mode: AssistantDeliveryMode::Guide,
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "conversation_control_failed");
    assert_eq!(input_count(&pool, conversation).await, 1);
}

#[tokio::test]
async fn group_deferred_delivery_keeps_persisted_mode_and_replays_once() {
    for mode in [
        AssistantDeliveryMode::Guide,
        AssistantDeliveryMode::Interrupt,
    ] {
        let pool = setup_pool().await;
        let conversation = Uuid::new_v4();
        create_session(&pool, conversation, Uuid::new_v4(), Some("worker")).await;
        let space = space_of(&pool, conversation).await;
        mark_running(&pool, conversation).await;
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let context = DeliveryContext {
            delivery_mode: mode,
            dispatcher: Some(Arc::new(ModeDispatcher {
                calls: calls.clone(),
                turn_id: Uuid::new_v4(),
                pool: pool.clone(),
            })),
            ..Default::default()
        };
        let request = PostToSpace {
            caller_id: None,
            space_id: space.clone(),
            content: "supplement".to_string(),
            summary: None,
            to: vec!["worker".to_string()],
            in_reply_to: None,
            operation_id: Uuid::new_v4(),
        };
        let message_id = request.operation_id.to_string();
        let envelope = json!({
            "id": message_id,
            "sender": "Person",
            "to": ["worker"],
            "content": "supplement",
            "deliveryMode": mode,
        });
        let mut conn = pool.acquire().await.unwrap();
        insert_space_message_tx(
            &mut conn,
            &space,
            &message_id,
            &envelope,
            &now_stamp(),
            "user",
            &message_id,
            0,
            &[QueuedSpaceDelivery {
                conversation_id: conversation,
                operation_id: delivery_operation_id(request.operation_id, conversation),
                round_id: None,
                round_ordinal: None,
            }],
        )
        .await
        .unwrap();
        drop(conn);
        assert!(calls.lock().unwrap().is_empty());
        assert_eq!(
            AssistantDeliveryMode::from_envelope(&load_envelope(&pool, &message_id).await.unwrap())
                .unwrap(),
            mode
        );
        let background = DeliveryContext {
            delivery_mode: AssistantDeliveryMode::Queue,
            ..context.clone()
        };
        redeliver_deferred(&pool, &background).await.unwrap();
        post_to_space_with(&pool, request.clone(), &context)
            .await
            .unwrap();
        assert_eq!(*calls.lock().unwrap(), vec![mode]);
        assert_eq!(input_count(&pool, conversation).await, 1);
        let error = post_to_space_with(&pool, request, &background)
            .await
            .unwrap_err();
        assert!(error.message.contains("different content"));
    }
}

#[test]
fn envelope_replay_checks_mode_without_changing_legacy_queue_requests() {
    let envelope = json!({"sender": "Person", "content": "hello", "to": []});
    let request = json!({"actor": "Person", "content": "hello", "to": []});
    assert!(envelope_matches(&envelope.to_string(), &request));
    let mut guide = request.clone();
    AssistantDeliveryMode::Guide.annotate(&mut guide);
    assert!(!envelope_matches(&envelope.to_string(), &guide));
    let mut queued = request.clone();
    AssistantDeliveryMode::Queue.annotate(&mut queued);
    assert_eq!(queued, request);
}

#[tokio::test]
async fn idle_send_does_not_report_an_older_queued_inputs_turn() {
    let pool = setup_pool().await;
    let conversation = Uuid::new_v4();
    create_session(&pool, conversation, Uuid::new_v4(), None).await;
    let first = send_session_input(
        &pool,
        send_for(
            conversation,
            conversation,
            CompanionWritePolicy::SameWorkspace,
        ),
    )
    .await
    .unwrap();
    let dispatcher_turn = Uuid::new_v4();
    let context = DeliveryContext {
        dispatcher: Some(Arc::new(ModeDispatcher {
            calls: Default::default(),
            turn_id: dispatcher_turn,
            pool: pool.clone(),
        })),
        ..Default::default()
    };
    let mut request = send_for(
        conversation,
        conversation,
        CompanionWritePolicy::SameWorkspace,
    );
    request.text = "second message".to_string();
    let second = send_session_input_with(&pool, request, &context)
        .await
        .unwrap();
    assert_eq!(second.delivered, "queued");
    assert_eq!(second.turn_id, None);
    assert_eq!(
        ConversationInputControl::new(pool)
            .find(conversation, first.input_id.unwrap())
            .await
            .unwrap()
            .turn_id,
        Some(dispatcher_turn)
    );
}

struct SlowDispatcher {
    calls: std::sync::atomic::AtomicUsize,
    started: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
}

#[async_trait]
impl IdleTurnDispatcher for SlowDispatcher {
    async fn start_if_idle(&self, _: Uuid) -> Result<Option<Uuid>, String> {
        Ok(None)
    }
    async fn deliver_running_input(
        &self,
        _: Uuid,
        _: Uuid,
        active: Uuid,
        _: AssistantDeliveryMode,
    ) -> Result<Option<Uuid>, String> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.started.add_permits(1);
        self.release.acquire().await.unwrap().forget();
        Ok(Some(active))
    }
}

#[tokio::test]
async fn slow_running_delivery_is_not_executed_again_by_a_concurrent_retry() {
    let pool = setup_pool().await;
    let conversation = Uuid::new_v4();
    create_session(&pool, conversation, Uuid::new_v4(), None).await;
    mark_running(&pool, conversation).await;
    let dispatcher = Arc::new(SlowDispatcher {
        calls: std::sync::atomic::AtomicUsize::new(0),
        started: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
    });
    let context = DeliveryContext {
        delivery_mode: AssistantDeliveryMode::Guide,
        dispatcher: Some(dispatcher.clone()),
        ..Default::default()
    };
    let request = send_for(
        conversation,
        conversation,
        CompanionWritePolicy::SameWorkspace,
    );
    let first = tokio::spawn({
        let pool = pool.clone();
        let context = context.clone();
        let request = request.clone();
        async move { send_session_input_with(&pool, request, &context).await }
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        dispatcher.started.acquire(),
    )
    .await
    .unwrap()
    .unwrap()
    .forget();
    let retry = tokio::spawn({
        let pool = pool.clone();
        let context = context.clone();
        async move { send_session_input_with(&pool, request, &context).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    assert_eq!(
        dispatcher.calls.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    dispatcher.release.add_permits(2);
    let first = first.await.unwrap().unwrap();
    let retry = retry.await.unwrap().unwrap();
    assert_eq!(first.input_id, retry.input_id);
    assert!(retry.idempotent_replay);
    assert_eq!(
        dispatcher.calls.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
}
