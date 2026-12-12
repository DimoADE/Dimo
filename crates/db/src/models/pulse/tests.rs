use super::*;
use crate::DBService;

#[tokio::test]
async fn coalesce_batch_never_swallows_or_merges_workflow_bot_items() {
    let db = DBService::new_in_memory_for_tests().await.expect("db");
    let pool = db.writer().as_pool().clone();
    ensure_pulse_schema(&pool).await.expect("pulse schema");
    let store = SqlitePulseStore::new(pool);

    let item = |id: &str, ts: &str| PulseBotMailboxItem {
        id: id.to_string(),
        member_id: "bot-ops".to_string(),
        conversation_scope: BotConversationScope::FixedPrimary,
        mailbox_policy: BotMailboxPolicy::CoalesceBatch,
        thread_key: None,
        event_id: format!("ev-{id}"),
        rule_id: Some("rule-ops".to_string()),
        prompt_text: format!("prompt-{id}"),
        status: "queued".to_string(),
        created_at: ts.to_string(),
        claimed_at: None,
    };
    store
        .enqueue_bot_turn(&item("pulse-1", "2026-11-17T00:00:01Z"))
        .await
        .unwrap();
    store
        .enqueue_bot_turn(&item("pulse-2", "2026-11-17T00:00:02Z"))
        .await
        .unwrap();
    store
        .enqueue_bot_turn(&item("wf-bot:run1:s1:1", "2026-11-17T00:00:03Z"))
        .await
        .unwrap();
    store
        .enqueue_bot_turn(&item("wf-bot:run2:s1:1", "2026-11-17T00:00:04Z"))
        .await
        .unwrap();

    let first = store
        .claim_next_bot_turn("bot-ops", "2026-11-17T00:01:00Z")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.primary.id, "pulse-1");
    assert_eq!(first.primary.rule_id.as_deref(), Some("rule-ops"));
    assert_eq!(
        first
            .coalesced_items
            .iter()
            .map(|i| i.id.as_str())
            .collect::<Vec<_>>(),
        vec!["pulse-2"]
    );
    assert!(store.complete_bot_turn(&first.primary.id).await.unwrap());

    let second = store
        .claim_next_bot_turn("bot-ops", "2026-11-17T00:02:00Z")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second.primary.id, "wf-bot:run1:s1:1");
    assert!(second.coalesced_items.is_empty());
    assert!(store.complete_bot_turn(&second.primary.id).await.unwrap());

    let third = store
        .claim_next_bot_turn("bot-ops", "2026-11-17T00:03:00Z")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(third.primary.id, "wf-bot:run2:s1:1");
    assert!(third.coalesced_items.is_empty());
}

#[tokio::test]
async fn set_rule_mode_with_state_syncs_enabled_draft_and_next_fire_at() {
    let db = DBService::new_in_memory_for_tests().await.expect("db");
    let pool = db.writer().as_pool().clone();
    ensure_pulse_schema(&pool).await.expect("pulse schema");
    let store = SqlitePulseStore::new(pool);

    let spec = PulseRuleSpec {
        name: "Daily Bot Summary".to_string(),
        description: None,
        project_id: None,
        workspace_id: Some("ws-1".to_string()),
        eval_mode: PulseEvalMode::Off,
        orchestrator: Default::default(),
        filter: Default::default(),
        temporal: None,
        debounce_ms: 0,
        claim_exclusive: false,
        targets: vec![],
        callback: None,
        task_meta: None,
    };
    store
        .save_rule(PulseRuleUpsert {
            id: "rule-sync".to_string(),
            enabled: false,
            draft_only: true,
            mandate_origin: MandateOrigin::UntrustedExternal,
            spec,
            webhook_route_id: None,
            next_fire_at: None,
            now: "2026-11-23T00:00:00Z".to_string(),
        })
        .await
        .unwrap();

    let active = store
        .set_rule_mode_with_state(
            "rule-sync",
            PulseEvalMode::Auto,
            true,
            true,
            Some(Some("2026-11-24T01:00:00Z")),
            "2026-11-23T00:01:00Z",
        )
        .await
        .unwrap()
        .unwrap();
    assert!(active.enabled);
    assert!(!active.draft_only);
    assert_eq!(active.mandate_origin, MandateOrigin::ExplicitHuman);
    assert_eq!(active.spec.eval_mode, PulseEvalMode::Auto);
    assert_eq!(active.next_fire_at.as_deref(), Some("2026-11-24T01:00:00Z"));

    let disabled = store
        .set_rule_mode_with_state(
            "rule-sync",
            PulseEvalMode::Off,
            false,
            false,
            Some(None),
            "2026-11-23T00:02:00Z",
        )
        .await
        .unwrap()
        .unwrap();
    assert!(!disabled.enabled);
    assert_eq!(disabled.spec.eval_mode, PulseEvalMode::Off);
    assert!(disabled.next_fire_at.is_none());
}
