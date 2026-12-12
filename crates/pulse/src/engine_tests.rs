use std::str::FromStr;

use chrono::TimeZone;
use db::models::pulse::ensure_pulse_schema;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::*;

async fn test_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite memory options")
        .create_if_missing(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("connect sqlite memory pool");
    ensure_pulse_schema(&pool)
        .await
        .expect("apply pulse schema");
    pool
}

fn thread_event(delivery_id: &str, thread_key: &str) -> EventEnvelope {
    EventEnvelope {
        event_id: format!("evt-{delivery_id}"),
        delivery_id: delivery_id.to_string(),
        source: EventSourceMeta {
            kind: EventSourceKind::Jira,
            instance_id: "jira-main".to_string(),
            trust_level: EventTrustLevel::VerifiedExternal,
        },
        event_type: "thread.reply".to_string(),
        occurred_at: "2026-11-25T10:00:00Z".to_string(),
        actor: EventActor {
            id: "user-1".to_string(),
            display_name: Some("Alice".to_string()),
            roles: vec!["member".to_string()],
            is_bot: false,
            is_self: false,
        },
        thread_key: Some(thread_key.to_string()),
        correlations: Vec::new(),
        reply_channels: Vec::new(),
        trace: EventTrace {
            root_event_id: format!("evt-{delivery_id}"),
            parent_run_id: None,
            hop_count: 0,
        },
        payload: json!({ "text": format!("reply {delivery_id}") }),
    }
}

#[tokio::test]
async fn thread_subscription_debounce_suppresses_burst_and_allows_after_window() {
    let pool = test_pool().await;
    let engine = PulseEngine::new(pool).with_subscription_debounce_ms(2_000);
    let t0 = Utc.with_ymd_and_hms(2026, 11, 25, 10, 0, 0).unwrap();

    engine
        .store()
        .subscribe_thread(
            "sub-1",
            "thread:debounce-1",
            "session",
            "sess-1",
            &t0.to_rfc3339(),
        )
        .await
        .expect("subscribe thread");

    let first = engine
        .ingest_event(thread_event("d1", "thread:debounce-1"), t0)
        .await
        .expect("ingest first");
    assert_eq!(first.subscription_hits.len(), 1);
    assert_eq!(first.dispatch_plan.actions.len(), 1);
    assert_eq!(first.rejected_reason, None);

    let burst = engine
        .ingest_event(
            thread_event("d2", "thread:debounce-1"),
            t0 + Duration::milliseconds(500),
        )
        .await
        .expect("ingest burst");
    assert!(
        burst.subscription_hits.is_empty(),
        "burst event inside debounce window must be suppressed"
    );
    assert!(burst.dispatch_plan.actions.is_empty());

    let after_window = engine
        .ingest_event(
            thread_event("d3", "thread:debounce-1"),
            t0 + Duration::milliseconds(2_500),
        )
        .await
        .expect("ingest after debounce window");
    assert_eq!(after_window.subscription_hits.len(), 1);
    assert_eq!(after_window.dispatch_plan.actions.len(), 1);
}

#[tokio::test]
async fn thread_subscription_fanout_trips_chain_rate_breaker_and_halts_dispatch() {
    let pool = test_pool().await;
    let engine = PulseEngine::with_guards(
        pool.clone(),
        ChainRateBreaker::new(Duration::seconds(60), 2),
        DEFAULT_MAX_HOP_COUNT,
    )
    .with_subscription_debounce_ms(0);
    let t0 = Utc.with_ymd_and_hms(2026, 11, 25, 10, 0, 0).unwrap();

    engine
        .store()
        .subscribe_thread(
            "sub-bot-1",
            "thread:rate-1",
            "bot",
            "bot-alpha",
            &t0.to_rfc3339(),
        )
        .await
        .expect("subscribe bot");

    for i in 1..=2 {
        let outcome = engine
            .ingest_event(
                thread_event(&format!("r{i}"), "thread:rate-1"),
                t0 + Duration::seconds(i),
            )
            .await
            .expect("ingest allowed event");
        assert_eq!(outcome.subscription_hits.len(), 1);
        assert_eq!(outcome.dispatch_plan.actions.len(), 1);
        assert_eq!(outcome.rejected_reason, None);
    }

    let tripped = engine
        .ingest_event(
            thread_event("r3", "thread:rate-1"),
            t0 + Duration::seconds(3),
        )
        .await
        .expect("ingest tripped event");
    assert!(tripped.subscription_hits.is_empty());
    assert!(tripped.dispatch_plan.actions.is_empty());
    assert_eq!(
        tripped.rejected_reason.as_deref(),
        Some("rate_breaker_tripped")
    );

    let queued_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pulse_bot_mailbox WHERE member_id = 'bot-alpha'")
            .fetch_one(&pool)
            .await
            .expect("count bot mailbox rows");
    assert_eq!(
        queued_count, 2,
        "rate-breaker-tripped subscription must not enqueue additional bot mailbox work"
    );
}

#[tokio::test]
async fn next_due_at_queries_sla_deadline_at_and_returns_earliest_deadline() {
    let pool = test_pool().await;
    let engine = PulseEngine::new(pool.clone());
    let t0 = Utc.with_ymd_and_hms(2026, 12, 10, 12, 0, 0).unwrap();
    let rule_fire_at = t0 + Duration::minutes(10);
    let earlier_sla_at = t0 + Duration::minutes(3);

    engine
        .store()
        .save_rule(PulseRuleUpsert {
            id: "rule-next-due-1".to_string(),
            enabled: true,
            draft_only: false,
            mandate_origin: MandateOrigin::ExplicitHuman,
            spec: PulseRuleSpec {
                name: "Scheduled check".to_string(),
                description: None,
                project_id: None,
                workspace_id: None,
                eval_mode: PulseEvalMode::Auto,
                orchestrator: api_types::pulse::PresetOrchestratorKind::DirectReflex,
                filter: api_types::pulse::GateFilterAst::default(),
                temporal: Some(PulseTemporalSpec::Interval {
                    every_seconds: 600,
                    skip_if_busy: false,
                }),
                debounce_ms: 0,
                claim_exclusive: false,
                targets: vec![PulseTargetSpec::User {
                    interaction_kind: api_types::pulse::UserInteractionKind::Notify,
                    severity: api_types::pulse::UserInteractionSeverity::Info,
                    title_template: "Check".to_string(),
                    body_template: "Tick".to_string(),
                    mirror_to_channels: Vec::new(),
                    approval_options: Vec::new(),
                    form_schema: None,
                    sla_timeout_seconds: None,
                }],
                callback: None,
                task_meta: None,
            },
            webhook_route_id: None,
            next_fire_at: Some(rule_fire_at.to_rfc3339()),
            now: t0.to_rfc3339(),
        })
        .await
        .expect("insert pending rule");

    assert_eq!(
        engine.next_due_at().await.expect("next_due_at with rule"),
        Some(rule_fire_at)
    );

    engine
        .store()
        .create_user_interaction(PulseCreateUserInteraction {
            id: "interaction-sla-1".to_string(),
            rule_id: Some("rule-next-due-1".to_string()),
            workflow_run_id: None,
            step_id: None,
            kind: api_types::pulse::UserInteractionKind::Approval,
            severity: api_types::pulse::UserInteractionSeverity::Warning,
            title: "Approve deploy".to_string(),
            body: "Please approve".to_string(),
            approval_options: Vec::new(),
            form_schema: None,
            sla_deadline_at: Some(earlier_sla_at.to_rfc3339()),
            created_at: t0.to_rfc3339(),
        })
        .await
        .expect("insert pending interaction with sla_deadline_at");

    assert_eq!(
        engine
            .next_due_at()
            .await
            .expect("next_due_at with earlier interaction sla_deadline_at"),
        Some(earlier_sla_at)
    );
}
