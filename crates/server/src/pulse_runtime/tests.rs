use super::*;

mod trace_propagation_tests {
    use super::*;

    #[test]
    fn build_emitted_envelope_preserves_and_increments_sdk_trace_chain() {
        let now = Utc::now();
        let payload = json!({
            "eventType": "ci.followup",
            "sourceInstanceId": "dimo-mcp",
            "hopCount": 3,
            "rootEventId": "evt_root_1",
            "parentRunId": "run_parent_7",
            "payload": { "step": "lint" }
        });
        let env = build_emitted_envelope(&Principal::LocalDesktop, &payload, now)
            .expect("sdk envelope builds");
        assert_eq!(env.trace.hop_count, 3);
        assert_eq!(env.trace.root_event_id, "evt_root_1");
        assert_eq!(env.trace.parent_run_id.as_deref(), Some("run_parent_7"));

        let parent_only = json!({
            "eventType": "ci.followup",
            "parentHopCount": 2,
            "rootEventId": "evt_root_2",
            "payload": {}
        });
        let child = build_emitted_envelope(&Principal::LocalDesktop, &parent_only, now)
            .expect("parent hop increments");
        assert_eq!(child.trace.hop_count, 3);
        assert_eq!(child.trace.root_event_id, "evt_root_2");

        let overflow = json!({
            "eventType": "ci.overflow",
            "hopCount": (1u64 << 32),
            "payload": {}
        });
        let clamped = build_emitted_envelope(&Principal::LocalDesktop, &overflow, now)
            .expect("overflow clamps to u32::MAX");
        assert_eq!(clamped.trace.hop_count, u32::MAX);
    }

    #[test]
    fn build_emitted_envelope_remote_preserves_non_zero_trace_chain() {
        let now = Utc::now();
        let principal = Principal::remote("pulse-sdk:agent-1", [String::from("automation.write")]);
        let payload = json!({
            "eventId": "evt-forged-id",
            "deliveryId": "dlv-1",
            "source": {
                "kind": "sdk_custom",
                "instanceId": "agent-1",
                "trustLevel": "trusted_internal"
            },
            "eventType": "sdk.chained",
            "occurredAt": now.to_rfc3339(),
            "actor": { "id": "agent-1", "isBot": true, "isSelf": false },
            "trace": {
                "rootEventId": "evt-original-root",
                "parentRunId": "run-5",
                "hopCount": 4
            },
            "payload": {}
        });
        let env =
            build_emitted_envelope(&principal, &payload, now).expect("remote envelope builds");
        assert_ne!(env.event_id, "evt-forged-id");
        assert_eq!(env.trace.root_event_id, "evt-original-root");
        assert_eq!(env.trace.parent_run_id.as_deref(), Some("run-5"));
        assert_eq!(env.trace.hop_count, 4);
    }
}

mod power_resume_catchup_tests {
    use std::{fs, path::PathBuf, str::FromStr};

    use api_types::{
        bot_v2::{
            BotItemPriority, BotItemSourceKind, BotItemStatus, BotStatus, BotWorkerCompletionWake,
            BotWorkerStatus, BotWorktreeStrategy, CreateBotItemRequest, DispatchWorkerRequest,
        },
        pulse::{
            BotConversationScope, BotMailboxPolicy, GateFilterAst, GateFilterCondition,
            PresetOrchestratorKind, PulseTargetSpec,
        },
    };
    use bots::{
        items::{
            BotItemService, BotWorkerOrchestrator, DefaultBotWorkerOrchestrator,
            InMemoryWorkerExecutionAdapter, SqliteBotItemService,
        },
        memory::NoopMemoryTidyModel,
    };
    use chrono::Duration;
    use db::models::bot_v2::{
        BotDb, BotItemDb, BotItemListFilter, BotWorkerRunDb, NewBotRow, NewBotWorkerRunRow,
        UpdateBotWorkerRunRow,
    };
    use pulse::{LOOK_AROUND_AUTOMATION_REL_PATH, MEMORY_TIDY_UP_AUTOMATION_REL_PATH};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    use super::*;

    struct ScratchDir(PathBuf);

    impl ScratchDir {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "dimo-w3b-runtime-{label}-{}",
                Uuid::new_v4().simple()
            ));
            fs::create_dir_all(&dir).expect("create scratch dir");
            Self(dir)
        }
    }

    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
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
        ensure_pulse_schema(&pool)
            .await
            .expect("ensure pulse schema");
        ensure_bot_v2_schema(&pool)
            .await
            .expect("ensure bot_v2 schema");
        pool
    }

    #[tokio::test]
    async fn power_resume_catchup_coalesces_missed_tidy_skips_stale_interval_and_resumes_worker() {
        let pool = setup_pool().await;
        let engine = PulseEngine::new(pool.clone());
        let home = ScratchDir::new("catchup");
        fs::create_dir_all(home.0.join("automations")).expect("automations dir");
        fs::create_dir_all(home.0.join("memory")).expect("memory dir");
        fs::write(
            home.0.join("MEMORY.md"),
            "# Memory\n\n- Keep catch-up coalesced.\n",
        )
        .expect("MEMORY.md");
        fs::write(home.0.join("SOUL.md"), "# Soul\n").expect("SOUL.md");

        let tidy_cfg = MemoryTidyUpAutomationConfig::default_for_bot("bot-wake");
        fs::write(
            home.0.join(MEMORY_TIDY_UP_AUTOMATION_REL_PATH),
            serde_json::to_string_pretty(&tidy_cfg.to_automation_record()).expect("tidy json"),
        )
        .expect("write tidy automation");

        BotDb::insert(
            &pool,
            NewBotRow {
                id: "bot-wake".into(),
                slug: "bot-wake".into(),
                name: "Wake Bot".into(),
                home_path: home.0.to_string_lossy().into_owned(),
                default_agent_id: Some("claude_code".into()),
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("insert bot");

        // Machine went to sleep at 01:00 UTC and woke at 09:00 UTC (8h sleep).
        let sleep_at = DateTime::parse_from_rfc3339("2026-11-30T01:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let wake_at = DateTime::parse_from_rfc3339("2026-11-30T09:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        // 1. Sync built-in automations before sleep: memory-tidy-up scheduled for 03:00 UTC (missed by 6h, inside 24h daily grace).
        let synced = sync_bot_builtin_automations_with(&engine, "bot-wake", None, None, sleep_at)
            .await
            .expect("sync builtin automations");
        assert_eq!(synced.len(), 2);
        let tidy_rule_id = MemoryTidyUpAutomationConfig::rule_id_for_bot("bot-wake");
        let look_rule_id = LookAroundAutomationConfig::rule_id_for_bot("bot-wake");
        assert!(synced.iter().any(|r| r.id == tidy_rule_id && r.enabled));
        assert!(synced.iter().any(|r| r.id == look_rule_id && !r.enabled));

        // 2. Add a 5-minute interval rule whose scheduled fire was 01:05 UTC (missed by ~8h > 15m default grace).
        let stale_rule_id = "custom-interval-stale".to_string();
        let stale_spec = PulseRuleSpec {
            name: "Stale 5m poll".into(),
            description: None,
            project_id: None,
            workspace_id: None,
            eval_mode: PulseEvalMode::Auto,
            orchestrator: PresetOrchestratorKind::DirectReflex,
            filter: GateFilterAst {
                source_kinds: Vec::new(),
                source_instance_ids: Vec::new(),
                event_types: vec!["time.interval.tick".into()],
                allowed_actors: Vec::new(),
                conditions: vec![GateFilterCondition::Eq {
                    pointer: "/ruleId".into(),
                    value: Value::String(stale_rule_id.clone()),
                }],
            },
            temporal: Some(PulseTemporalSpec::Interval {
                every_seconds: 300,
                skip_if_busy: true,
            }),
            debounce_ms: 0,
            claim_exclusive: false,
            targets: vec![PulseTargetSpec::Bot {
                member_id: "bot-wake".into(),
                thread_id: None,
                conversation_scope: BotConversationScope::FixedPrimary,
                mailbox_policy: BotMailboxPolicy::CoalesceBatch,
                subscribe_thread: false,
                prompt_template: "poll".into(),
            }],
            callback: None,
            task_meta: None,
        };
        engine
            .save_rule(
                Some(stale_rule_id.clone()),
                true,
                MandateOrigin::ExplicitHuman,
                stale_spec,
                None,
                sleep_at,
            )
            .await
            .expect("save stale interval rule");

        // 3. Pause a worker until 04:00 UTC and register its one-shot usage-limit resume timer.
        let item_service = Arc::new(SqliteBotItemService::new(pool.clone()));
        let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new());
        let orchestrator = DefaultBotWorkerOrchestrator::new(item_service.clone(), adapter.clone());
        let item = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-wake".into(),
                group_id: None,
                parent_item_id: None,
                title: "Overnight refactor".into(),
                summary: "Resume after quota reset".into(),
                status: BotItemStatus::Working,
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
        let worker = orchestrator
            .dispatch_worker(DispatchWorkerRequest {
                bot_id: "bot-wake".into(),
                item_id: item.id.clone(),
                prompt: "Finish overnight refactor".into(),
                role_label: Some("worker".into()),
                target_environment_id: None,
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::NewWorktree,
                worktree_path: None,
                git_branch: None,
                agent_id: Some("claude_code".into()),
                model_id: None,
                completion_wake: BotWorkerCompletionWake::Always,
                connector_grants: Vec::new(),
            })
            .await
            .expect("dispatch worker");
        let reset_at = sleep_at + Duration::hours(3); // 04:00 UTC (missed by 5h > 15m, must ALWAYS catch up!)
        orchestrator
            .handle_usage_limit_pause(
                &worker.id,
                &reset_at.to_rfc3339_opts(SecondsFormat::Millis, true),
                Some("quota reached"),
            )
            .await
            .expect("pause worker");
        let resume_plan = UsageLimitResumePlan::new(
            "bot-wake",
            &item.id,
            &worker.id,
            worker.conversation_id.clone(),
            reset_at,
            Some("quota reached".into()),
        );
        let resume_rule = register_usage_limit_resume_timer_with(&engine, &resume_plan, sleep_at)
            .await
            .expect("register resume timer");

        // 4. Execute coalesced power-resume catch-up at 09:00 UTC.
        let req = PowerResumeCatchupRequest {
            event: Some("coalesced".into()),
            resumed_at: Some(wake_at.to_rfc3339_opts(SecondsFormat::Millis, true)),
            suspended_at: Some(sleep_at.to_rfc3339_opts(SecondsFormat::Millis, true)),
            sleep_duration_ms: Some(8 * 3600 * 1000),
            sleep_duration_secs: Some(8 * 3600),
            trigger_events: vec!["resume".into(), "unlock-screen".into()],
            ..Default::default()
        };
        let execution = run_power_resume_catchup_with(
            &pool,
            &engine,
            &req,
            &HashSet::new(),
            Arc::new(NoopMemoryTidyModel),
            Arc::new(ServerLookAroundInspector::new(pool.clone())),
            adapter.clone(),
            wake_at,
        )
        .await
        .expect("power resume catch-up succeeds");

        assert!(
            execution.report.executed_rule_ids.contains(&tidy_rule_id),
            "daily memory-tidy-up missed during sleep must catch up once"
        );
        assert!(
            execution.report.executed_rule_ids.contains(&resume_rule.id),
            "usage-limit resume one-shot timer must always catch up"
        );
        assert!(
            execution.report.skipped_rule_ids.contains(&stale_rule_id),
            "5m interval missed by 8h must be skipped outside 15m grace window"
        );
        assert_eq!(execution.tidy_runs.len(), 1);
        assert_eq!(execution.report.resumed_worker_ids, vec![worker.id.clone()]);
        assert_eq!(adapter.steered_calls().len(), 1);

        // Verify schedules advanced past wake_at so subsequent regular ticks do not re-fire.
        let stale_after = engine
            .store()
            .get_rule(&stale_rule_id)
            .await
            .expect("get stale rule")
            .expect("exists");
        let stale_next = DateTime::parse_from_rfc3339(
            stale_after.next_fire_at.as_deref().expect("next_fire_at"),
        )
        .unwrap()
        .with_timezone(&Utc);
        assert!(
            stale_next > wake_at,
            "skipped stale interval rule must be rescheduled strictly after wake_at"
        );

        let resume_rule_after = engine
            .store()
            .get_rule(&resume_rule.id)
            .await
            .expect("get resume rule")
            .expect("exists");
        assert!(
            !resume_rule_after.enabled,
            "one-shot usage-limit resume rule must be disabled after firing"
        );

        let item_after = BotItemDb::get_by_id(&pool, &item.id)
            .await
            .expect("get item")
            .expect("exists");
        assert_eq!(item_after.status, BotItemStatus::Working);

        // Running catch-up a second time immediately is a clean no-op (at most 1 catch-up execution).
        let second = run_power_resume_catchup_with(
            &pool,
            &engine,
            &req,
            &HashSet::new(),
            Arc::new(NoopMemoryTidyModel),
            Arc::new(ServerLookAroundInspector::new(pool.clone())),
            adapter,
            wake_at,
        )
        .await
        .expect("second catch-up is idempotent");
        assert!(second.report.executed_rule_ids.is_empty());
        assert!(second.report.resumed_worker_ids.is_empty());
    }

    #[tokio::test]
    async fn power_resume_catchup_runs_server_look_around_inspector_and_emits_deduped_findings() {
        let pool = setup_pool().await;
        let engine = PulseEngine::new(pool.clone());
        let home = ScratchDir::new("catchup-look-around");
        fs::create_dir_all(home.0.join("automations")).expect("automations dir");
        fs::create_dir_all(home.0.join("memory")).expect("memory dir");

        let mut look_cfg = LookAroundAutomationConfig::default_for_bot("bot-look-wake");
        look_cfg.enabled = true;
        look_cfg.catch_up_once = true;
        look_cfg.schedule = "0 */4 * * *".into();
        look_cfg.model_id = Some("claude-haiku-4-5".into());
        let look_rec = look_cfg.to_automation_record();
        fs::write(
            home.0.join(LOOK_AROUND_AUTOMATION_REL_PATH),
            serde_json::to_string_pretty(&look_rec).expect("look json"),
        )
        .expect("write look-around.json");

        BotDb::insert(
            &pool,
            NewBotRow {
                id: "bot-look-wake".into(),
                slug: "bot-look-wake".into(),
                name: "Look Wake Bot".into(),
                home_path: home.0.to_string_lossy().into_owned(),
                default_agent_id: Some("claude_code".into()),
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("insert bot");

        // Align sleep/wake timestamps around `Utc::now()` so item/worker timestamps are consistent.
        let now = Utc::now();
        let sleep_at = now - Duration::minutes(10);
        let wake_at = now;
        let look_rule_id = look_cfg.rule_id();

        let synced = sync_bot_builtin_automations_with(
            &engine,
            "bot-look-wake",
            None,
            Some(&look_rec),
            sleep_at,
        )
        .await
        .expect("sync look-around rule");
        assert!(synced.iter().any(|r| r.id == look_rule_id && r.enabled));

        // Force look-around rule's next_fire_at to 5 minutes before wake_at (inside 15m grace window).
        let due_fire_at = (wake_at - Duration::minutes(5)).to_rfc3339();
        let now_iso = wake_at.to_rfc3339();
        engine
            .store()
            .update_rule_schedule(&look_rule_id, Some(&due_fire_at), false, &now_iso)
            .await
            .expect("schedule look-around rule due");

        // Seed a stale NeedsYou item (waiting 3h) and a recently failed worker run.
        let item_service = SqliteBotItemService::new(pool.clone());
        let needs_you = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-look-wake".into(),
                group_id: None,
                parent_item_id: None,
                title: "Confirm staging cutover".into(),
                summary: "Waiting for approval".into(),
                status: BotItemStatus::NeedsYou,
                priority: BotItemPriority::High,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: Some("Manual approval required".into()),
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create needs_you item");
        let three_hours_ago =
            (wake_at - Duration::hours(3)).to_rfc3339_opts(SecondsFormat::Millis, true);
        sqlx::query("UPDATE bot_items SET updated_at = ? WHERE id = ?")
            .bind(&three_hours_ago)
            .bind(&needs_you.id)
            .execute(&pool)
            .await
            .expect("backdate needs_you item");

        let active_item = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-look-wake".into(),
                group_id: None,
                parent_item_id: None,
                title: "Run nightly smoke suite".into(),
                summary: "Execute end-to-end tests".into(),
                status: BotItemStatus::Working,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::Pulse,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create active item");
        let failed_worker = BotWorkerRunDb::insert(
            &pool,
            NewBotWorkerRunRow {
                id: "wrk-wake-fail-1".into(),
                item_id: active_item.id.clone(),
                bot_id: "bot-look-wake".into(),
                delegation_run_id: None,
                conversation_id: None,
                role_label: Some("qa-worker".into()),
                target_environment_id: None,
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::Scratch,
                worktree_path: None,
                git_branch: None,
                agent_id: "claude_code".into(),
                model_id: None,
                status: BotWorkerStatus::Running,
                progress_phase: Some("smoke tests".into()),
            },
        )
        .await
        .expect("insert worker");
        BotWorkerRunDb::update_status(
            &pool,
            &failed_worker.id,
            UpdateBotWorkerRunRow {
                status: BotWorkerStatus::Failed,
                error_message: Some(Some("smoke suite exited with code 1".into())),
                ..Default::default()
            },
        )
        .await
        .expect("fail worker");

        let req = PowerResumeCatchupRequest {
            event: Some("resume".into()),
            resumed_at: Some(wake_at.to_rfc3339_opts(SecondsFormat::Millis, true)),
            sleep_duration_secs: Some(600),
            ..Default::default()
        };
        let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new());
        let execution = run_power_resume_catchup_with(
            &pool,
            &engine,
            &req,
            &HashSet::new(),
            Arc::new(NoopMemoryTidyModel),
            Arc::new(ServerLookAroundInspector::new(pool.clone())),
            adapter.clone(),
            wake_at,
        )
        .await
        .expect("power resume catch-up with real look-around inspector");

        assert!(execution.report.executed_rule_ids.contains(&look_rule_id));
        assert_eq!(
            execution.bot_item_events.len(),
            2,
            "expected 2 look-around findings (NeedsYou + Failed worker), got: {:?}",
            execution.bot_item_events
        );

        let all_items =
            BotItemDb::list_by_bot(&pool, "bot-look-wake", BotItemListFilter::default())
                .await
                .expect("list bot items");
        let look_around_refs: HashSet<String> = all_items
            .iter()
            .filter(|i| i.source_kind == BotItemSourceKind::LookAround)
            .filter_map(|i| i.source_ref.clone())
            .collect();
        assert!(look_around_refs.contains(&format!("look-around:needs-you:{}", needs_you.id)));
        assert!(
            look_around_refs.contains(&format!("look-around:worker-failed:{}", failed_worker.id))
        );

        // Next due catch-up slot 2h later deduplicates cleanly and emits zero duplicate events.
        let later_wake = wake_at + Duration::hours(2);
        let later_due = (later_wake - Duration::minutes(2)).to_rfc3339();
        let later_iso = later_wake.to_rfc3339();
        engine
            .store()
            .update_rule_schedule(&look_rule_id, Some(&later_due), false, &later_iso)
            .await
            .expect("reschedule look-around due again");
        let later_req = PowerResumeCatchupRequest {
            event: Some("resume".into()),
            resumed_at: Some(later_wake.to_rfc3339_opts(SecondsFormat::Millis, true)),
            sleep_duration_secs: Some(300),
            ..Default::default()
        };
        let second = run_power_resume_catchup_with(
            &pool,
            &engine,
            &later_req,
            &HashSet::new(),
            Arc::new(NoopMemoryTidyModel),
            Arc::new(ServerLookAroundInspector::new(pool.clone())),
            adapter,
            later_wake,
        )
        .await
        .expect("second catch-up deduplicates");
        assert!(second.report.executed_rule_ids.contains(&look_rule_id));
        assert!(
            second.bot_item_events.is_empty(),
            "consecutive catch-up pass must deduplicate findings without spamming"
        );
    }

    #[tokio::test]
    async fn closed_after_turn_rx_disables_branch_and_does_not_spin() {
        let (tx, rx) = tokio::sync::broadcast::channel::<()>(4);
        drop(tx);
        let mut after_turn_rx = Some(rx);

        let outbox_notify = tokio::sync::Notify::new();
        let temporal_notify = tokio::sync::Notify::new();

        let outbox_woken = outbox_notify.notified();
        tokio::pin!(outbox_woken);
        outbox_woken.as_mut().enable();

        let temporal_woken = temporal_notify.notified();
        tokio::pin!(temporal_woken);
        temporal_woken.as_mut().enable();

        let kind = {
            let wake_fut = next_pulse_worker_wake(
                std::time::Duration::from_millis(120),
                outbox_woken,
                temporal_woken,
                &mut after_turn_rx,
            );
            tokio::pin!(wake_fut);

            // If RecvError::Closed spun into WakeKind::Tick, this 40ms timeout would
            // resolve immediately instead of waiting for the 120ms sleep duration.
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(40), &mut wake_fut)
                    .await
                    .is_err(),
                "closed after_turn_rx must not spin into immediate WakeKind::Tick"
            );

            // Once the 120ms deadline elapses, the timer tick still fires normally and
            // `after_turn_rx` remains disabled (`None`).
            tokio::time::timeout(std::time::Duration::from_secs(2), wake_fut)
                .await
                .expect("deadline tick should still fire after after_turn_rx closes")
        };
        assert_eq!(kind, PulseWorkerWakeKind::Tick);
        assert!(after_turn_rx.is_none());

        // Event-driven temporal notification wakes immediately without waiting for the 5m idle cap.
        let outbox_woken2 = outbox_notify.notified();
        tokio::pin!(outbox_woken2);
        outbox_woken2.as_mut().enable();
        let temporal_woken2 = temporal_notify.notified();
        tokio::pin!(temporal_woken2);
        temporal_woken2.as_mut().enable();

        temporal_notify.notify_waiters();
        let woke = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            next_pulse_worker_wake(
                PULSE_IDLE_FALLBACK_CAP,
                outbox_woken2,
                temporal_woken2,
                &mut after_turn_rx,
            ),
        )
        .await
        .expect("temporal notify must wake idle sleeper immediately");
        assert_eq!(woke, PulseWorkerWakeKind::Tick);
    }
}
