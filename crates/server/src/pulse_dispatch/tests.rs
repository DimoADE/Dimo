use std::{path::PathBuf, str::FromStr, sync::Mutex};

use api_types::{
    bot_v2::{
        BotStatus, BotWorkerCompletionWake, BotWorkerStatus, BotWorktreeStrategy,
        ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind, ConnectorOwnerKind,
        DispatchWorkerRequest, MemoryTidyRunStatus,
    },
    pulse::MandateOrigin,
};
use bots::{
    error::BotResult,
    items::{BotWorkerOrchestrator, InMemoryWorkerExecutionAdapter},
    memory::{TidyPromptInput, TidyProposal, ToolFreeMemoryTidyModel},
};
use chrono::Duration;
use db::models::bot_v2::{
    BotConnectorBindingDb, BotItemDb, BotWorkerRunDb, CompleteMemoryTidyRunRow, ConnectorAccountDb,
    MemoryTidyRunDb, NewBotRow, NewBotWorkerRunRow, NewMemoryTidyRunRow, UpdateBotWorkerRunRow,
    UpsertBotConnectorBindingRow, UpsertConnectorAccountRow,
};
use pulse::{LookAroundAutomationConfig, MemoryTidyUpAutomationConfig};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::*;

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "dimo-w3b-dispatch-{label}-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).expect("create scratch dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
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
    ensure_bot_v2_schema(&pool)
        .await
        .expect("ensure bot_v2 schema");
    ensure_pulse_schema(&pool)
        .await
        .expect("ensure pulse schema");
    pool
}

async fn seed_bot(pool: &SqlitePool, bot_id: &str, home_dir: &Path) {
    fs::create_dir_all(home_dir.join("automations")).expect("automations dir");
    fs::create_dir_all(home_dir.join("memory")).expect("memory dir");
    fs::write(
        home_dir.join("MEMORY.md"),
        "# Memory\n\n- Always run cargo fmt before commit.\n- 2026-11-29: Shipped W2-C.\n",
    )
    .expect("write MEMORY.md");
    fs::write(home_dir.join("SOUL.md"), "# Soul\nStay reliable.\n").expect("write SOUL.md");

    let tidy_rec = MemoryTidyUpAutomationConfig::default_for_bot(bot_id).to_automation_record();
    fs::write(
        home_dir.join(MEMORY_TIDY_UP_AUTOMATION_REL_PATH),
        serde_json::to_string_pretty(&tidy_rec).expect("serialize tidy"),
    )
    .expect("write memory-tidy-up.json");

    let mut look_cfg = LookAroundAutomationConfig::default_for_bot(bot_id);
    look_cfg.enabled = true;
    let look_rec = look_cfg.to_automation_record();
    fs::write(
        home_dir.join(LOOK_AROUND_AUTOMATION_REL_PATH),
        serde_json::to_string_pretty(&look_rec).expect("serialize look-around"),
    )
    .expect("write look-around.json");

    BotDb::insert(
        pool,
        NewBotRow {
            id: bot_id.to_string(),
            slug: format!("{bot_id}-slug"),
            name: format!("Bot {bot_id}"),
            home_path: home_dir.to_string_lossy().into_owned(),
            default_agent_id: Some("claude_code".into()),
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("insert bot");
}

struct AppendingTidyModel;

#[async_trait]
impl ToolFreeMemoryTidyModel for AppendingTidyModel {
    async fn propose_tidy(&self, input: TidyPromptInput) -> BotResult<TidyProposal> {
        Ok(TidyProposal {
            proposed_memory_markdown: format!(
                "{}\n- 2026-11-30: Tidy completed.\n",
                input.raw_memory_markdown.trim_end()
            ),
            topic_updates: Vec::new(),
            archived_entries: Vec::new(),
            notes: vec!["consolidated memory".into()],
        })
    }
}

struct ScriptedInspector {
    outcomes: Mutex<std::collections::VecDeque<Result<Vec<SuggestionCandidate>, String>>>,
    observed_read_only: Mutex<Vec<bool>>,
    observed_models: Mutex<Vec<Option<String>>>,
}

impl ScriptedInspector {
    fn new(items: Vec<Result<Vec<SuggestionCandidate>, String>>) -> Self {
        Self {
            outcomes: Mutex::new(items.into()),
            observed_read_only: Mutex::new(Vec::new()),
            observed_models: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl LookAroundInspector for ScriptedInspector {
    async fn inspect(
        &self,
        ctx: &LookAroundExecutionContext,
        _bot_home: &Path,
        _now: DateTime<Utc>,
    ) -> Result<Vec<SuggestionCandidate>, String> {
        self.observed_read_only
            .lock()
            .expect("lock")
            .push(ctx.read_only);
        self.observed_models
            .lock()
            .expect("lock")
            .push(ctx.model_id.clone());
        self.outcomes
            .lock()
            .expect("lock")
            .pop_front()
            .unwrap_or_else(|| Ok(Vec::new()))
    }
}

#[tokio::test]
async fn memory_tidy_up_dispatch_runs_runner_and_updates_automation_file() {
    let pool = setup_pool().await;
    let dir = ScratchDir::new("tidy");
    seed_bot(&pool, "bot-tidy", dir.path()).await;
    let now = DateTime::parse_from_rfc3339("2026-11-30T03:00:00Z")
        .unwrap()
        .with_timezone(&Utc);

    let record = dispatch_builtin_memory_tidy_up_with(
        &pool,
        "bot-tidy",
        Some("haiku".into()),
        false,
        Arc::new(AppendingTidyModel),
        now,
    )
    .await
    .expect("tidy dispatch succeeds");

    assert_eq!(record.status, MemoryTidyRunStatus::Committed);
    let updated_memory = fs::read_to_string(dir.path().join("MEMORY.md")).expect("read memory");
    assert!(updated_memory.contains("Tidy completed."));
    let updated_auto = read_automation_record(&dir.path().join(MEMORY_TIDY_UP_AUTOMATION_REL_PATH))
        .expect("read updated tidy automation");
    assert!(updated_auto.last_run_at.is_some());
    assert_eq!(updated_auto.consecutive_failures, 0);
}

#[tokio::test]
async fn look_around_enforces_read_only_deduplicates_and_auto_pauses_at_three_failures() {
    let pool = setup_pool().await;
    let engine = PulseEngine::new(pool.clone());
    let dir = ScratchDir::new("look-around");
    seed_bot(&pool, "bot-look", dir.path()).await;
    let now = DateTime::parse_from_rfc3339("2026-11-30T08:00:00Z")
        .unwrap()
        .with_timezone(&Utc);

    let mut look_cfg = LookAroundAutomationConfig::default_for_bot("bot-look");
    look_cfg.enabled = true;
    let rule_id = look_cfg.rule_id();
    engine
        .save_rule(
            Some(rule_id.clone()),
            true,
            MandateOrigin::ExplicitHuman,
            look_cfg.to_pulse_rule_spec().expect("look rule spec"),
            None,
            now,
        )
        .await
        .expect("save look-around pulse rule");

    // 1. Read-only guard rejects mutating binding before calling inspector.
    let mutating_err = dispatch_builtin_look_around_with(
        &pool,
        &engine,
        &rule_id,
        "bot-look",
        false,
        None,
        Arc::new(ServerLookAroundInspector::new(pool.clone())),
        now,
    )
    .await
    .expect_err("non-read-only binding must be rejected");
    assert!(mutating_err.contains("read-only"));

    // 2. Suggestion fingerprint deduplication across consecutive runs + model_override propagation.
    let suggestion = SuggestionCandidate {
        title: "Open PR #42 needs rebase".into(),
        summary: "CI failed due to merge conflict".into(),
        source_ref: Some("github:pr:42".into()),
        category: Some("github".into()),
    };
    let dedup_inspector = Arc::new(ScriptedInspector::new(vec![
        Ok(vec![suggestion.clone(), suggestion.clone()]),
        Ok(vec![suggestion]),
    ]));

    let first = dispatch_builtin_look_around_with(
        &pool,
        &engine,
        &rule_id,
        "bot-look",
        true,
        Some("claude-haiku-4-5".into()),
        dedup_inspector.clone(),
        now,
    )
    .await
    .expect("first look-around pass");
    match first {
        LookAroundDispatchOutcome::Completed {
            created_items,
            deduplicated_count,
        } => {
            assert_eq!(created_items.len(), 1);
            assert_eq!(deduplicated_count, 1);
            assert_eq!(created_items[0].source_kind, BotItemSourceKind::LookAround);
        }
        other => panic!("expected Completed, got {other:?}"),
    }

    let second = dispatch_builtin_look_around_with(
        &pool,
        &engine,
        &rule_id,
        "bot-look",
        true,
        None,
        dedup_inspector.clone(),
        now + Duration::hours(1),
    )
    .await
    .expect("second look-around pass");
    match second {
        LookAroundDispatchOutcome::Completed {
            created_items,
            deduplicated_count,
        } => {
            assert!(created_items.is_empty());
            assert_eq!(deduplicated_count, 1);
        }
        other => panic!("expected Completed, got {other:?}"),
    }
    assert_eq!(
        *dedup_inspector.observed_read_only.lock().expect("lock"),
        vec![true, true]
    );
    assert_eq!(
        *dedup_inspector.observed_models.lock().expect("lock"),
        vec![Some("claude-haiku-4-5".to_string()), None]
    );

    // 3. Three consecutive failures auto-pause rule, disable automation file, and emit NeedsYou alert item.
    let failing_inspector = Arc::new(ScriptedInspector::new(vec![
        Err("connector timeout #1".into()),
        Err("connector timeout #2".into()),
        Err("connector timeout #3".into()),
    ]));

    for expected_strike in 1..=2 {
        let outcome = dispatch_builtin_look_around_with(
            &pool,
            &engine,
            &rule_id,
            "bot-look",
            true,
            None,
            failing_inspector.clone(),
            now + Duration::hours(2 + i64::from(expected_strike)),
        )
        .await
        .expect("strike recorded");
        match outcome {
            LookAroundDispatchOutcome::Failed {
                consecutive_failures,
                remaining_before_pause,
                ..
            } => {
                assert_eq!(consecutive_failures, expected_strike);
                assert_eq!(remaining_before_pause, 3 - expected_strike);
            }
            other => panic!("expected Failed, got {other:?}"),
        }
    }

    let third = dispatch_builtin_look_around_with(
        &pool,
        &engine,
        &rule_id,
        "bot-look",
        true,
        None,
        failing_inspector,
        now + Duration::hours(5),
    )
    .await
    .expect("third strike auto-pauses");
    match third {
        LookAroundDispatchOutcome::AutoPausedNeedsYou {
            consecutive_failures,
            alert_item,
            ..
        } => {
            assert_eq!(consecutive_failures, 3);
            assert_eq!(alert_item.status, BotItemStatus::NeedsYou);
            assert!(
                alert_item
                    .needs_you_reason
                    .as_deref()
                    .unwrap_or_default()
                    .contains("auto-paused")
            );
            assert!(alert_item.needs_you_payload.is_some());
        }
        other => panic!("expected AutoPausedNeedsYou, got {other:?}"),
    }

    let rule_after = engine
        .store()
        .get_rule(&rule_id)
        .await
        .expect("get rule")
        .expect("rule exists");
    assert!(!rule_after.enabled, "Pulse rule must be auto-disabled");

    let auto_after = read_automation_record(&dir.path().join(LOOK_AROUND_AUTOMATION_REL_PATH))
        .expect("read look-around.json");
    assert!(
        !auto_after.enabled,
        "automations/look-around.json must be auto-disabled"
    );
    assert_eq!(auto_after.consecutive_failures, 3);
}

#[tokio::test]
async fn server_look_around_inspector_quiet_heartbeat_for_clean_bot() {
    let pool = setup_pool().await;
    let engine = PulseEngine::new(pool.clone());
    let dir = ScratchDir::new("look-clean");
    seed_bot(&pool, "bot-clean", dir.path()).await;

    let item_service = SqliteBotItemService::new(pool.clone());
    let now = Utc::now();

    // Active Open item -> quiet.
    item_service
        .create_item(CreateBotItemRequest {
            bot_id: "bot-clean".into(),
            group_id: None,
            parent_item_id: None,
            title: "Backlog triage".into(),
            summary: "Normal open backlog item".into(),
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
        .expect("create open item");

    // Fresh NeedsYou item (within 2h grace threshold) -> quiet.
    item_service
        .create_item(CreateBotItemRequest {
            bot_id: "bot-clean".into(),
            group_id: None,
            parent_item_id: None,
            title: "Just asked question".into(),
            summary: "Waiting 5 minutes".into(),
            status: BotItemStatus::NeedsYou,
            priority: BotItemPriority::High,
            source_kind: BotItemSourceKind::User,
            source_ref: None,
            needs_you_reason: Some("Confirm deploy window".into()),
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create fresh needs_you item");

    // Waiting item with future deadline -> quiet.
    let future_deadline = (now + Duration::hours(6)).to_rfc3339_opts(SecondsFormat::Millis, true);
    item_service
        .create_item(CreateBotItemRequest {
            bot_id: "bot-clean".into(),
            group_id: None,
            parent_item_id: None,
            title: "Scheduled follow-up".into(),
            summary: "Check back later".into(),
            status: BotItemStatus::Waiting,
            priority: BotItemPriority::Normal,
            source_kind: BotItemSourceKind::User,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: Some(future_deadline),
            waiting_event_topic: None,
        })
        .await
        .expect("create future waiting item");

    // Working item with a healthy recently-updated worker -> quiet even if item updated_at is old.
    let working_item = item_service
        .create_item(CreateBotItemRequest {
            bot_id: "bot-clean".into(),
            group_id: None,
            parent_item_id: None,
            title: "Active long build".into(),
            summary: "Worker is actively streaming progress".into(),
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
        .expect("create working item");
    let old_item_ts = (now - Duration::hours(6)).to_rfc3339_opts(SecondsFormat::Millis, true);
    sqlx::query("UPDATE bot_items SET updated_at = ? WHERE id = ?")
        .bind(&old_item_ts)
        .bind(&working_item.id)
        .execute(&pool)
        .await
        .expect("backdate working item");
    BotWorkerRunDb::insert(
        &pool,
        NewBotWorkerRunRow {
            id: "worker-healthy".into(),
            item_id: working_item.id.clone(),
            bot_id: "bot-clean".into(),
            delegation_run_id: None,
            conversation_id: None,
            role_label: Some("builder".into()),
            target_environment_id: None,
            target_project_id: None,
            worktree_strategy: BotWorktreeStrategy::NewWorktree,
            worktree_path: None,
            git_branch: None,
            agent_id: "claude_code".into(),
            model_id: None,
            status: BotWorkerStatus::Running,
            progress_phase: Some("running tests".into()),
        },
    )
    .await
    .expect("insert healthy worker");

    // Completed item with a historical failed worker -> terminal parent item is ignored.
    let done_item = item_service
        .create_item(CreateBotItemRequest {
            bot_id: "bot-clean".into(),
            group_id: None,
            parent_item_id: None,
            title: "Already resolved issue".into(),
            summary: "Closed after retry".into(),
            status: BotItemStatus::Done,
            priority: BotItemPriority::Normal,
            source_kind: BotItemSourceKind::User,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create done item");
    BotWorkerRunDb::insert(
        &pool,
        NewBotWorkerRunRow {
            id: "worker-historical-fail".into(),
            item_id: done_item.id.clone(),
            bot_id: "bot-clean".into(),
            delegation_run_id: None,
            conversation_id: None,
            role_label: None,
            target_environment_id: None,
            target_project_id: None,
            worktree_strategy: BotWorktreeStrategy::Scratch,
            worktree_path: None,
            git_branch: None,
            agent_id: "claude_code".into(),
            model_id: None,
            status: BotWorkerStatus::Failed,
            progress_phase: None,
        },
    )
    .await
    .expect("insert historical failed worker");

    // Healthy active connector binding -> quiet.
    ConnectorAccountDb::upsert(
        &pool,
        UpsertConnectorAccountRow {
            id: "acct-gh-ok".into(),
            provider: "github".into(),
            label: "Primary GitHub".into(),
            vault_key: "vault:gh:ok".into(),
            auth_kind: ConnectorAuthKind::Oauth,
            status: ConnectorAccountStatus::Active,
        },
    )
    .await
    .expect("upsert active connector account");
    BotConnectorBindingDb::upsert(
        &pool,
        UpsertBotConnectorBindingRow {
            id: "bind-gh-ok".into(),
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-clean".into(),
            binding_id: "github-main".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: Some("acct-gh-ok".into()),
            config_json: json!({}),
            allowed_tools: vec!["list_prs".into()],
            inheritable_by_workers: true,
            who_can_ask: None,
            enabled: true,
        },
    )
    .await
    .expect("upsert healthy connector binding");

    let inspector = Arc::new(ServerLookAroundInspector::new(pool.clone()));
    let rule_id = LookAroundAutomationConfig::rule_id_for_bot("bot-clean");
    let outcome = dispatch_builtin_look_around_with(
        &pool,
        &engine,
        &rule_id,
        "bot-clean",
        true,
        Some("claude-haiku-4-5".into()),
        inspector,
        now + Duration::minutes(5),
    )
    .await
    .expect("clean bot look-around succeeds");

    match outcome {
        LookAroundDispatchOutcome::Completed {
            created_items,
            deduplicated_count,
        } => {
            assert!(
                created_items.is_empty(),
                "clean bot must return empty findings, got: {created_items:?}"
            );
            assert_eq!(deduplicated_count, 0);
        }
        other => panic!("expected Completed quiet heartbeat, got {other:?}"),
    }
}

#[tokio::test]
async fn server_look_around_inspector_detects_all_issue_classes_and_deduplicates_across_ticks() {
    let pool = setup_pool().await;
    let engine = PulseEngine::new(pool.clone());
    let dir = ScratchDir::new("look-findings");
    seed_bot(&pool, "bot-real", dir.path()).await;

    let item_service = SqliteBotItemService::new(pool.clone());
    let now = Utc::now();

    // 1. Stale NeedsYou item (waiting 4h > 2h threshold).
    let needs_you_item = item_service
        .create_item(CreateBotItemRequest {
            bot_id: "bot-real".into(),
            group_id: None,
            parent_item_id: None,
            title: "Approve production release".into(),
            summary: "Needs human sign-off".into(),
            status: BotItemStatus::NeedsYou,
            priority: BotItemPriority::Urgent,
            source_kind: BotItemSourceKind::User,
            source_ref: None,
            needs_you_reason: Some("Release tag v1.8 requires sign-off".into()),
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create needs_you item");
    let four_hours_ago = (now - Duration::hours(4)).to_rfc3339_opts(SecondsFormat::Millis, true);
    sqlx::query("UPDATE bot_items SET updated_at = ? WHERE id = ?")
        .bind(&four_hours_ago)
        .bind(&needs_you_item.id)
        .execute(&pool)
        .await
        .expect("backdate needs_you item");

    // 2a. Stale Working item (idle 6h > 4h threshold, no healthy worker).
    let stale_working = item_service
        .create_item(CreateBotItemRequest {
            bot_id: "bot-real".into(),
            group_id: None,
            parent_item_id: None,
            title: "Refactor billing webhook".into(),
            summary: "No worker updates".into(),
            status: BotItemStatus::Working,
            priority: BotItemPriority::High,
            source_kind: BotItemSourceKind::Pulse,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create stale working item");
    let six_hours_ago = (now - Duration::hours(6)).to_rfc3339_opts(SecondsFormat::Millis, true);
    sqlx::query("UPDATE bot_items SET updated_at = ? WHERE id = ?")
        .bind(&six_hours_ago)
        .bind(&stale_working.id)
        .execute(&pool)
        .await
        .expect("backdate stale working item");

    // 2b. Overdue Waiting item (waiting_until in the past).
    let overdue_deadline =
        (now - Duration::minutes(45)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let overdue_waiting = item_service
        .create_item(CreateBotItemRequest {
            bot_id: "bot-real".into(),
            group_id: None,
            parent_item_id: None,
            title: "Verify canary metrics".into(),
            summary: "Check error rate after soak".into(),
            status: BotItemStatus::Waiting,
            priority: BotItemPriority::Normal,
            source_kind: BotItemSourceKind::User,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: Some(overdue_deadline),
            waiting_event_topic: Some("canary.soak.complete".into()),
        })
        .await
        .expect("create overdue waiting item");

    // 2c. Blocked Waiting item without deadline (idle 30h > 24h threshold).
    let blocked_waiting = item_service
        .create_item(CreateBotItemRequest {
            bot_id: "bot-real".into(),
            group_id: None,
            parent_item_id: None,
            title: "Await security audit".into(),
            summary: "Blocked on external review".into(),
            status: BotItemStatus::Waiting,
            priority: BotItemPriority::Normal,
            source_kind: BotItemSourceKind::User,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: Some("security.audit.approved".into()),
        })
        .await
        .expect("create blocked waiting item");
    let thirty_hours_ago = (now - Duration::hours(30)).to_rfc3339_opts(SecondsFormat::Millis, true);
    sqlx::query("UPDATE bot_items SET updated_at = ? WHERE id = ?")
        .bind(&thirty_hours_ago)
        .bind(&blocked_waiting.id)
        .execute(&pool)
        .await
        .expect("backdate blocked waiting item");

    // 3a. Recently Failed worker run on an active item.
    let worker_host_item = item_service
        .create_item(CreateBotItemRequest {
            bot_id: "bot-real".into(),
            group_id: None,
            parent_item_id: None,
            title: "Migrate SQLite indexes".into(),
            summary: "Run schema benchmark".into(),
            status: BotItemStatus::Working,
            priority: BotItemPriority::High,
            source_kind: BotItemSourceKind::User,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create worker host item");
    let failed_worker = BotWorkerRunDb::insert(
        &pool,
        NewBotWorkerRunRow {
            id: "wrk-failed-1".into(),
            item_id: worker_host_item.id.clone(),
            bot_id: "bot-real".into(),
            delegation_run_id: None,
            conversation_id: None,
            role_label: Some("db-worker".into()),
            target_environment_id: None,
            target_project_id: None,
            worktree_strategy: BotWorktreeStrategy::NewWorktree,
            worktree_path: None,
            git_branch: None,
            agent_id: "codex".into(),
            model_id: None,
            status: BotWorkerStatus::Running,
            progress_phase: Some("running migrations".into()),
        },
    )
    .await
    .expect("insert failed worker");
    BotWorkerRunDb::update_status(
        &pool,
        &failed_worker.id,
        UpdateBotWorkerRunRow {
            status: BotWorkerStatus::Failed,
            error_message: Some(Some("SQLITE_BUSY: database is locked".into())),
            ..Default::default()
        },
    )
    .await
    .expect("mark worker failed");

    // 3b. Stalled Running worker run (idle 2h > 1h threshold).
    let stalled_worker = BotWorkerRunDb::insert(
        &pool,
        NewBotWorkerRunRow {
            id: "wrk-stalled-1".into(),
            item_id: worker_host_item.id.clone(),
            bot_id: "bot-real".into(),
            delegation_run_id: None,
            conversation_id: None,
            role_label: Some("bench-worker".into()),
            target_environment_id: None,
            target_project_id: None,
            worktree_strategy: BotWorktreeStrategy::NewWorktree,
            worktree_path: None,
            git_branch: None,
            agent_id: "claude_code".into(),
            model_id: None,
            status: BotWorkerStatus::Running,
            progress_phase: Some("compiling".into()),
        },
    )
    .await
    .expect("insert stalled worker");
    let two_hours_ago = (now - Duration::hours(2)).to_rfc3339_opts(SecondsFormat::Millis, true);
    sqlx::query("UPDATE bot_worker_runs SET updated_at = ? WHERE id = ?")
        .bind(&two_hours_ago)
        .bind(&stalled_worker.id)
        .execute(&pool)
        .await
        .expect("backdate stalled worker");

    // 4a. Enabled connector binding with Expired account.
    ConnectorAccountDb::upsert(
        &pool,
        UpsertConnectorAccountRow {
            id: "acct-slack-expired".into(),
            provider: "slack".into(),
            label: "Ops Slack".into(),
            vault_key: "vault:slack:ops".into(),
            auth_kind: ConnectorAuthKind::BotToken,
            status: ConnectorAccountStatus::Expired,
        },
    )
    .await
    .expect("upsert expired account");
    BotConnectorBindingDb::upsert(
        &pool,
        UpsertBotConnectorBindingRow {
            id: "bind-slack-ops".into(),
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-real".into(),
            binding_id: "slack-ops".into(),
            connector_kind: ConnectorBindingKind::ImChannel,
            account_id: Some("acct-slack-expired".into()),
            config_json: json!({}),
            allowed_tools: Vec::new(),
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        },
    )
    .await
    .expect("upsert expired binding");

    // 4b. Failing enabled automation descriptor on disk + recent failed memory tidy run.
    patch_automation_file(
        &dir.path().join(MEMORY_TIDY_UP_AUTOMATION_REL_PATH),
        |rec| {
            rec.enabled = true;
            rec.consecutive_failures = 2;
        },
    )
    .expect("mark tidy automation failing");
    let tidy_run = MemoryTidyRunDb::insert(
        &pool,
        NewMemoryTidyRunRow {
            id: "tidy-fail-1".into(),
            bot_id: "bot-real".into(),
            pre_hash: "abc123".into(),
            undo_snapshot_path: None,
        },
    )
    .await
    .expect("insert tidy run");
    MemoryTidyRunDb::complete(
        &pool,
        &tidy_run.id,
        CompleteMemoryTidyRunRow {
            status: MemoryTidyRunStatus::Failed,
            post_hash: None,
            loss_ratio: None,
            diff_summary: None,
            error_message: Some("loss ratio exceeded limit".into()),
        },
    )
    .await
    .expect("mark tidy failed");

    // Direct read-only enforcement check on ServerLookAroundInspector.
    let mut non_ro_ctx = LookAroundExecutionContext::new_read_only("bot-real", None, 3600, 3);
    non_ro_ctx.read_only = false;
    let inspector = Arc::new(ServerLookAroundInspector::new(pool.clone()));
    let ro_err = inspector
        .inspect(&non_ro_ctx, dir.path(), now)
        .await
        .expect_err("ServerLookAroundInspector must reject non-read-only context");
    assert!(ro_err.contains("read-only"));

    // First dispatch pass produces all 9 concrete structured findings with deterministic source_refs.
    let rule_id = LookAroundAutomationConfig::rule_id_for_bot("bot-real");
    let first = dispatch_builtin_look_around_with(
        &pool,
        &engine,
        &rule_id,
        "bot-real",
        true,
        Some("claude-sonnet-4-5".into()),
        inspector.clone(),
        now,
    )
    .await
    .expect("first real look-around pass");

    let expected_refs: BTreeSet<String> = [
        format!("look-around:needs-you:{}", needs_you_item.id),
        format!("look-around:stale-item:{}", stale_working.id),
        format!("look-around:waiting-overdue:{}", overdue_waiting.id),
        format!("look-around:stale-waiting:{}", blocked_waiting.id),
        format!("look-around:worker-failed:{}", failed_worker.id),
        format!("look-around:worker-stalled:{}:running", stalled_worker.id),
        "look-around:connector-status:slack-ops:acct-slack-expired:expired".to_string(),
        "look-around:automation-failing:builtin:memory-tidy-up".to_string(),
        format!("look-around:memory-tidy-failed:{}", tidy_run.id),
    ]
    .into_iter()
    .collect();

    match first {
        LookAroundDispatchOutcome::Completed {
            created_items,
            deduplicated_count,
        } => {
            assert_eq!(deduplicated_count, 0);
            let actual_refs: BTreeSet<String> = created_items
                .iter()
                .filter_map(|item| item.source_ref.clone())
                .collect();
            assert_eq!(actual_refs, expected_refs);
            assert!(
                created_items
                    .iter()
                    .all(|item| item.source_kind == BotItemSourceKind::LookAround)
            );
            let failed_item = created_items
                .iter()
                .find(|item| {
                    item.source_ref.as_deref()
                        == Some(&format!("look-around:worker-failed:{}", failed_worker.id))
                })
                .expect("failed worker finding");
            assert!(failed_item.summary.contains("SQLITE_BUSY"));
        }
        other => panic!("expected Completed with findings, got {other:?}"),
    }

    // Second dispatch pass 2h later deduplicates all findings cleanly (no duplicate spam,
    // and LookAround's own created Open items never self-trigger new findings).
    let second = dispatch_builtin_look_around_with(
        &pool,
        &engine,
        &rule_id,
        "bot-real",
        true,
        Some("claude-sonnet-4-5".into()),
        inspector,
        now + Duration::hours(2),
    )
    .await
    .expect("second real look-around pass");
    match second {
        LookAroundDispatchOutcome::Completed {
            created_items,
            deduplicated_count,
        } => {
            assert!(
                created_items.is_empty(),
                "consecutive tick must not spam duplicate notifications, got: {created_items:?}"
            );
            assert_eq!(deduplicated_count, expected_refs.len());
        }
        other => panic!("expected Completed with deduplication, got {other:?}"),
    }
}

#[tokio::test]
async fn usage_limit_resume_wakes_due_worker_and_restores_parent_item() {
    let pool = setup_pool().await;
    let dir = ScratchDir::new("usage-resume");
    seed_bot(&pool, "bot-worker", dir.path()).await;

    let item_service = Arc::new(SqliteBotItemService::new(pool.clone()));
    let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new());
    let orchestrator = DefaultBotWorkerOrchestrator::new(item_service.clone(), adapter.clone());

    let item = item_service
        .create_item(CreateBotItemRequest {
            bot_id: "bot-worker".into(),
            group_id: None,
            parent_item_id: None,
            title: "Implement auth migration".into(),
            summary: "Run migration tests".into(),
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
            bot_id: "bot-worker".into(),
            item_id: item.id.clone(),
            prompt: "Implement OAuth refresh".into(),
            role_label: Some("backend".into()),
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

    let reset_at = DateTime::parse_from_rfc3339("2026-11-30T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let paused = orchestrator
        .handle_usage_limit_pause(
            &worker.id,
            &reset_at.to_rfc3339_opts(SecondsFormat::Millis, true),
            Some("quota exhausted"),
        )
        .await
        .expect("pause worker");
    assert_eq!(paused.status, BotWorkerStatus::UsageLimitPaused);

    // Before reset_at: nothing resumes.
    let before =
        dispatch_usage_limit_resume_with(&pool, adapter.clone(), reset_at - Duration::minutes(1))
            .await
            .expect("check before reset");
    assert!(before.is_empty());

    // At/after reset_at: worker wakes up and parent item returns to Working.
    let resumed =
        dispatch_usage_limit_resume_with(&pool, adapter.clone(), reset_at + Duration::seconds(5))
            .await
            .expect("resume due worker");
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].id, worker.id);
    assert_eq!(resumed[0].status, BotWorkerStatus::Running);
    assert_eq!(adapter.steered_calls().len(), 1);

    let updated_item = BotItemDb::get_by_id(&pool, &item.id)
        .await
        .expect("fetch item")
        .expect("item exists");
    assert_eq!(updated_item.status, BotItemStatus::Working);
}

#[tokio::test]
async fn group_v2_pulse_dispatch_mode_honors_broadcast_log_only_and_specific_seat() {
    use api_types::bot_v2::{GroupGovernanceMode, GroupMemberRole};
    use db::models::bot_v2::{
        GroupMembershipV2Db, GroupSpaceV2Db, NewGroupSpaceV2Row, UpsertGroupMembershipV2Row,
    };

    let pool = setup_pool().await;
    let dir = ScratchDir::new("group-pulse-mode");
    seed_bot(&pool, "bot-lead", &dir.path().join("lead")).await;
    seed_bot(&pool, "bot-qa", &dir.path().join("qa")).await;

    let lead = BotDb::get_by_id(&pool, "bot-lead")
        .await
        .expect("get lead")
        .expect("lead exists");
    let qa = BotDb::get_by_id(&pool, "bot-qa")
        .await
        .expect("get qa")
        .expect("qa exists");

    GroupSpaceV2Db::insert(
        &pool,
        NewGroupSpaceV2Row {
            id: "grp-pulse-1".into(),
            slug: "pulse-group".into(),
            name: "Pulse Group".into(),
            home_path: dir
                .path()
                .join("grp-pulse-1")
                .to_string_lossy()
                .into_owned(),
            governance_mode: GroupGovernanceMode::SupervisorLed,
            tag_hue: None,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("insert group");

    let m_lead = GroupMembershipV2Db::upsert(
        &pool,
        UpsertGroupMembershipV2Row {
            id: "gm-lead".into(),
            group_id: "grp-pulse-1".into(),
            bot_id: "bot-lead".into(),
            role: GroupMemberRole::Supervisor,
        },
    )
    .await
    .expect("upsert lead");
    let m_qa = GroupMembershipV2Db::upsert(
        &pool,
        UpsertGroupMembershipV2Row {
            id: "gm-qa".into(),
            group_id: "grp-pulse-1".into(),
            bot_id: "bot-qa".into(),
            role: GroupMemberRole::Member,
        },
    )
    .await
    .expect("upsert qa");

    let memberships = vec![m_lead, m_qa];
    let active_bots = vec![lead.clone(), qa.clone()];

    // 1. BroadcastLogOnly plans 0 Bot turns and persists a log-only announcement row
    let log_plan = resolve_group_v2_pulse_plan(
        "grp-pulse-1",
        &memberships,
        &active_bots,
        &GroupDispatchMode::BroadcastLogOnly,
    )
    .expect("broadcast plan");
    assert_eq!(log_plan, GroupPulseV2Plan::BroadcastLogOnly);

    let log_row = record_group_v2_pulse_broadcast_log(
        &pool,
        "grp-pulse-1",
        "Nightly build passed (log only)",
    )
    .await
    .expect("record broadcast log");
    assert_eq!(log_row.sender_name.as_deref(), Some("Pulse"));
    assert!(log_row.routed_bot_ids.is_empty());
    assert!(log_row.dispatched_turns.is_empty());

    // 2. SpecificSeat routes strictly to the specified seat and errors on unknown seat
    let specific_plan = resolve_group_v2_pulse_plan(
        "grp-pulse-1",
        &memberships,
        &active_bots,
        &GroupDispatchMode::SpecificSeat {
            member_id: "bot-qa".into(),
        },
    )
    .expect("specific seat plan");
    assert_eq!(
        specific_plan,
        GroupPulseV2Plan::DirectSeats(vec![qa.clone()])
    );

    let missing_err = resolve_group_v2_pulse_plan(
        "grp-pulse-1",
        &memberships,
        &active_bots,
        &GroupDispatchMode::SpecificSeat {
            member_id: "bot-ghost".into(),
        },
    )
    .unwrap_err();
    assert!(missing_err.contains("no active seat matching `bot-ghost`"));

    // 3. MentionSeats routes strictly to listed active seats; empty ModeratorTriage falls back to governance
    let mention_plan = resolve_group_v2_pulse_plan(
        "grp-pulse-1",
        &memberships,
        &active_bots,
        &GroupDispatchMode::MentionSeats {
            member_id_list: vec!["bot-qa".into(), "bot-lead".into()],
            order: api_types::pulse::GroupMentionOrder::Sequential,
        },
    )
    .expect("mention plan");
    assert_eq!(mention_plan, GroupPulseV2Plan::DirectSeats(vec![qa, lead]));

    let gov_plan = resolve_group_v2_pulse_plan(
        "grp-pulse-1",
        &memberships,
        &active_bots,
        &GroupDispatchMode::ModeratorTriage {
            moderator_member_id: String::new(),
        },
    )
    .expect("governance fallback plan");
    assert_eq!(gov_plan, GroupPulseV2Plan::GovernanceScheduler);
}

#[tokio::test]
async fn compute_busy_pulse_rule_ids_detects_bot_v2_coordinator_and_group_v2_in_flight_turns() {
    use api_types::pulse::{BotConversationScope, BotMailboxPolicy, PulseEvalMode, PulseRuleSpec};
    use db::bot_v2_migration::{
        MigrationEntityKind, ensure_migration_state_table, upsert_migration_mapping,
    };

    let pool = setup_pool().await;
    ensure_migration_state_table(&pool)
        .await
        .expect("ensure migration state table");
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS conversation_turns (
            id BLOB PRIMARY KEY,
            conversation_id BLOB NOT NULL,
            ordinal INTEGER NOT NULL,
            agent_binding_id BLOB,
            prompt_id TEXT,
            role TEXT NOT NULL,
            origin TEXT NOT NULL,
            completion_effects_claimed_at TEXT,
            status TEXT NOT NULL,
            text_preview TEXT,
            input_blocks_json TEXT NOT NULL,
            stop_reason TEXT,
            model TEXT,
            usage_json TEXT,
            error_json TEXT,
            started_at TEXT,
            completed_at TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        )",
    )
    .execute(&pool)
    .await
    .expect("create conversation_turns");

    let dir = ScratchDir::new("busy-check");
    seed_bot(&pool, "bot-busy", &dir.path().join("busy")).await;
    seed_bot(&pool, "bot-idle", &dir.path().join("idle")).await;

    let busy_coord_conv = Uuid::new_v4();
    let idle_coord_conv = Uuid::new_v4();
    let busy_group_conv = Uuid::new_v4();

    upsert_migration_mapping(
        &pool,
        MigrationEntityKind::Run,
        "coordinator_chat:bot-busy",
        "bot-busy",
        Some(&busy_coord_conv.to_string()),
        &json!({ "kind": "bot_coordinator_chat" }),
    )
    .await
    .expect("map busy bot coordinator");
    upsert_migration_mapping(
        &pool,
        MigrationEntityKind::Run,
        "coordinator_chat:bot-idle",
        "bot-idle",
        Some(&idle_coord_conv.to_string()),
        &json!({ "kind": "bot_coordinator_chat" }),
    )
    .await
    .expect("map idle bot coordinator");
    upsert_migration_mapping(
        &pool,
        MigrationEntityKind::Run,
        "group_chat_conv:grp-busy:bot-busy",
        "bot-busy",
        Some(&busy_group_conv.to_string()),
        &json!({ "kind": "bot_group_chat" }),
    )
    .await
    .expect("map busy group chat");

    let now = Utc::now();
    for conv_id in [busy_coord_conv, busy_group_conv] {
        sqlx::query(
            "INSERT INTO conversation_turns
             (id, conversation_id, ordinal, role, origin, status, input_blocks_json, created_at, updated_at)
             VALUES (?, ?, 1, 'assistant', 'user', 'running', '[]', ?, ?)",
        )
        .bind(Uuid::new_v4())
        .bind(conv_id)
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .expect("insert running turn");
    }
    assert_eq!(
        ConversationTurnRecord::list_in_flight(&pool)
            .await
            .expect("list in-flight turns")
            .len(),
        2
    );

    let engine = PulseEngine::new(pool.clone());
    let make_rule = |id: &str, target: PulseTargetSpec| -> PulseRuleSpec {
        let mut spec = LookAroundAutomationConfig::default_for_bot("tmp")
            .to_pulse_rule_spec()
            .expect("base PulseRuleSpec");
        spec.name = id.to_string();
        spec.eval_mode = PulseEvalMode::Auto;
        spec.temporal = Some(PulseTemporalSpec::Interval {
            every_seconds: 60,
            skip_if_busy: true,
        });
        spec.targets = vec![target];
        spec
    };

    engine
        .save_rule(
            Some("rule-bot-busy".into()),
            true,
            MandateOrigin::ExplicitHuman,
            make_rule(
                "rule-bot-busy",
                PulseTargetSpec::Bot {
                    member_id: "bot-busy".into(),
                    conversation_scope: BotConversationScope::FixedPrimary,
                    mailbox_policy: BotMailboxPolicy::FifoSerial,
                    prompt_template: "check".into(),
                    subscribe_thread: false,
                    thread_id: None,
                },
            ),
            None,
            Utc::now(),
        )
        .await
        .expect("save rule-bot-busy");
    engine
        .save_rule(
            Some("rule-bot-idle".into()),
            true,
            MandateOrigin::ExplicitHuman,
            make_rule(
                "rule-bot-idle",
                PulseTargetSpec::Bot {
                    member_id: "bot-idle".into(),
                    conversation_scope: BotConversationScope::FixedPrimary,
                    mailbox_policy: BotMailboxPolicy::FifoSerial,
                    prompt_template: "check".into(),
                    subscribe_thread: false,
                    thread_id: None,
                },
            ),
            None,
            Utc::now(),
        )
        .await
        .expect("save rule-bot-idle");
    engine
        .save_rule(
            Some("rule-group-busy".into()),
            true,
            MandateOrigin::ExplicitHuman,
            make_rule(
                "rule-group-busy",
                PulseTargetSpec::Group {
                    space_id: "grp-busy".into(),
                    dispatch_mode: GroupDispatchMode::SpecificSeat {
                        member_id: "bot-busy".into(),
                    },
                    message_template: "ping".into(),
                },
            ),
            None,
            Utc::now(),
        )
        .await
        .expect("save rule-group-busy");
    engine
        .save_rule(
            Some("rule-group-log-only".into()),
            true,
            MandateOrigin::ExplicitHuman,
            make_rule(
                "rule-group-log-only",
                PulseTargetSpec::Group {
                    space_id: "grp-busy".into(),
                    dispatch_mode: GroupDispatchMode::BroadcastLogOnly,
                    message_template: "log".into(),
                },
            ),
            None,
            Utc::now(),
        )
        .await
        .expect("save rule-group-log-only");

    let busy = compute_busy_pulse_rule_ids_with(&pool, &engine, None).await;
    assert!(
        busy.contains("rule-bot-busy"),
        "Bot V2 running Coordinator must be busy"
    );
    assert!(
        !busy.contains("rule-bot-idle"),
        "Idle Bot V2 must not be busy"
    );
    assert!(
        busy.contains("rule-group-busy"),
        "Group V2 running seat must be busy"
    );
    assert!(
        !busy.contains("rule-group-log-only"),
        "BroadcastLogOnly group rule never wakes turns and must not be marked busy"
    );
}

#[tokio::test]
async fn dispatch_group_v2_seat_turn_uses_global_default_agent_and_skips_inactive() {
    use api_types::bot_v2::{
        CreateBotRequest, GroupGovernanceMode, GroupMemberRole, UpdateBotRequest,
    };
    use bots::{
        BotHomeService, GroupSpaceV2Service,
        group::{CreateGroupSpaceV2Input, GroupMemberAssignment, UpdateGroupSpaceV2Input},
    };

    let harness = crate::bot_runtime::test_support::build_bot_host_test_harness().await;
    let domains = harness.server.domains().clone();

    // Configure global_default_agent to `codex` (distinct from legacy `claude_code`).
    domains
        .bots
        .set_global_default_agent(Some(AgentId::parse("codex").expect("parse codex")));

    let bot = domains
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Pulse Seat Bot".to_string(),
            slug: Some("pulse-seat-bot".to_string()),
            default_agent_id: None,
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");

    let group = domains
        .bots
        .groups
        .create_group(CreateGroupSpaceV2Input {
            name: "Pulse Group".to_string(),
            slug: Some("pulse-group".to_string()),
            governance_mode: GroupGovernanceMode::PeerRoundRobin,
            tag_hue: None,
            charter_markdown: None,
            members: vec![GroupMemberAssignment {
                bot_id: bot.id.clone(),
                role: GroupMemberRole::Lead,
            }],
        })
        .await
        .expect("create group");

    // 1. Active group + active bot with default_agent_id=None resolves global_default_agent (`codex`).
    let dispatched = domains
        .dispatch_group_v2_seat_turn(
            &group.group.id,
            &bot,
            "pulse announcement",
            Some("pulse announcement".to_string()),
            "pulse_group_stage",
        )
        .await
        .expect("dispatch_group_v2_seat_turn should succeed")
        .expect("active group + active bot must produce a dispatched turn");
    assert_eq!(dispatched.bot_id, bot.id);

    let conv_uuid = Uuid::parse_str(&dispatched.conversation_id).expect("valid conversation uuid");
    let session = Session::find_by_id(&domains.pool, conv_uuid)
        .await
        .expect("query session")
        .expect("session exists");
    assert_eq!(
        session.agent_id.as_ref().map(|id| id.as_str()),
        Some("codex"),
        "group seat session must use global_default_agent (`codex`), not hardcoded `claude_code`"
    );
    let turns_before = ConversationTurnRecord::list_for_conversation(&domains.pool, conv_uuid)
        .await
        .expect("list turns before")
        .len();

    // 2. Paused group skips cleanly without spawning any new turn.
    domains
        .bots
        .groups
        .update_group(
            &group.group.id,
            UpdateGroupSpaceV2Input {
                status: Some(BotStatus::Paused),
                ..Default::default()
            },
        )
        .await
        .expect("pause group");
    let paused_group_res = domains
        .dispatch_group_v2_seat_turn(
            &group.group.id,
            &bot,
            "paused group ping",
            None,
            "pulse_group_stage",
        )
        .await
        .expect("paused group must skip cleanly");
    assert!(paused_group_res.is_none());

    // 3. Archived group skips cleanly without spawning any new turn.
    domains
        .bots
        .groups
        .update_group(
            &group.group.id,
            UpdateGroupSpaceV2Input {
                status: Some(BotStatus::Archived),
                ..Default::default()
            },
        )
        .await
        .expect("archive group");
    let archived_group_res = domains
        .dispatch_group_v2_seat_turn(
            &group.group.id,
            &bot,
            "archived group ping",
            None,
            "pulse_group_stage",
        )
        .await
        .expect("archived group must skip cleanly");
    assert!(archived_group_res.is_none());

    // 4. Reactivate group, then pause & archive bot -> both skip cleanly.
    domains
        .bots
        .groups
        .update_group(
            &group.group.id,
            UpdateGroupSpaceV2Input {
                status: Some(BotStatus::Active),
                ..Default::default()
            },
        )
        .await
        .expect("reactivate group");

    let paused_bot = domains
        .bots
        .homes
        .update_bot(
            &bot.id,
            UpdateBotRequest {
                status: Some(BotStatus::Paused),
                ..Default::default()
            },
        )
        .await
        .expect("pause bot");
    assert!(
        domains
            .dispatch_group_v2_seat_turn(
                &group.group.id,
                &paused_bot,
                "paused bot ping",
                None,
                "pulse_group_stage",
            )
            .await
            .expect("paused bot must skip cleanly")
            .is_none()
    );
    // Even if caller passes a stale `BotStatus::Active` copy of `bot`, live DB check skips it.
    assert!(
        domains
            .dispatch_group_v2_seat_turn(
                &group.group.id,
                &bot,
                "stale active snapshot for paused bot",
                None,
                "pulse_group_stage",
            )
            .await
            .expect("stale snapshot for paused bot must skip cleanly")
            .is_none()
    );

    let archived_bot = domains
        .bots
        .homes
        .update_bot(
            &bot.id,
            UpdateBotRequest {
                status: Some(BotStatus::Archived),
                ..Default::default()
            },
        )
        .await
        .expect("archive bot");
    assert!(
        domains
            .dispatch_group_v2_seat_turn(
                &group.group.id,
                &archived_bot,
                "archived bot ping",
                None,
                "pulse_group_stage",
            )
            .await
            .expect("archived bot must skip cleanly")
            .is_none()
    );

    let turns_after = ConversationTurnRecord::list_for_conversation(&domains.pool, conv_uuid)
        .await
        .expect("list turns after")
        .len();
    assert_eq!(
        turns_after, turns_before,
        "skipped paused/archived group or bot turns must not spawn new turns"
    );
}

#[tokio::test]
async fn drain_bot_mailbox_skips_paused_and_archived_bots_and_groups() {
    use api_types::{
        bot_v2::{CreateBotRequest, GroupGovernanceMode, GroupMemberRole, UpdateBotRequest},
        pulse::{BotConversationScope, BotMailboxPolicy},
    };
    use bots::{
        BotHomeService, GroupSpaceV2Service,
        group::{CreateGroupSpaceV2Input, GroupMemberAssignment, UpdateGroupSpaceV2Input},
    };
    use db::models::pulse::PulseBotMailboxItem;

    let harness = crate::bot_runtime::test_support::build_bot_host_test_harness().await;
    let domains = harness.server.domains().clone();
    ensure_pulse_schema(&domains.pool)
        .await
        .expect("pulse schema");

    // 1. Paused bot DM mailbox item is drained/completed cleanly with 0 dispatched turns.
    let paused_bot = domains
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Mailbox Paused Bot".to_string(),
            slug: Some("mailbox-paused-bot".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");
    domains
        .bots
        .homes
        .update_bot(
            &paused_bot.id,
            UpdateBotRequest {
                status: Some(BotStatus::Paused),
                ..Default::default()
            },
        )
        .await
        .expect("pause bot");

    let dm_item_id = format!("mb-paused-dm-{}", Uuid::new_v4());
    crate::chat_inbound::register_im_reply_route(
        &dm_item_id,
        crate::chat_inbound::ImReplyRouteContext {
            platform: crate::chat_notify::ImPlatform::Telegram,
            channel_id: "tg-1".to_string(),
            chat_id: "chat-1".to_string(),
            reply_to_message_id: None,
            thread_id: None,
            message_type: None,
            account_id: None,
            binding_id: None,
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: paused_bot.id.clone(),
            group_message_id: None,
            ack_handle: None,
        },
    );
    domains
        .pulse_engine
        .store()
        .enqueue_bot_turn(&PulseBotMailboxItem {
            id: dm_item_id.clone(),
            member_id: paused_bot.id.clone(),
            rule_id: None,
            event_id: String::new(),
            prompt_text: "hello paused bot".to_string(),
            conversation_scope: BotConversationScope::FixedPrimary,
            thread_key: None,
            mailbox_policy: BotMailboxPolicy::FifoSerial,
            status: "queued".to_string(),
            created_at: Utc::now().to_rfc3339(),
            claimed_at: None,
        })
        .await
        .expect("enqueue paused bot mailbox item");

    let drained = domains
        .drain_bot_mailbox(&paused_bot.id)
        .await
        .expect("drain_bot_mailbox should skip cleanly");
    assert_eq!(drained, 0, "paused bot mailbox item must not dispatch");
    assert!(
        domains
            .pulse_engine
            .store()
            .peek_next_bot_turn(&paused_bot.id)
            .await
            .expect("peek paused bot mailbox")
            .is_none(),
        "skipped mailbox item must not remain stuck in queued state"
    );
    assert!(
        crate::chat_inbound::get_im_reply_route(&dm_item_id).is_none(),
        "per-item IM reply route must be cleaned up on skip"
    );

    // 2. Active bot receiving a Group IM mailbox item for a paused group skips cleanly.
    let active_bot = domains
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Mailbox Active Bot".to_string(),
            slug: Some("mailbox-active-bot".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create active bot");
    let group = domains
        .bots
        .groups
        .create_group(CreateGroupSpaceV2Input {
            name: "Paused IM Group".to_string(),
            slug: Some("paused-im-group".to_string()),
            governance_mode: GroupGovernanceMode::PeerRoundRobin,
            tag_hue: None,
            charter_markdown: None,
            members: vec![GroupMemberAssignment {
                bot_id: active_bot.id.clone(),
                role: GroupMemberRole::Lead,
            }],
        })
        .await
        .expect("create group");
    domains
        .bots
        .groups
        .update_group(
            &group.group.id,
            UpdateGroupSpaceV2Input {
                status: Some(BotStatus::Paused),
                ..Default::default()
            },
        )
        .await
        .expect("pause group");

    let grp_item_id = format!("mb-paused-grp-{}", Uuid::new_v4());
    crate::chat_inbound::register_im_reply_route(
        &grp_item_id,
        crate::chat_inbound::ImReplyRouteContext {
            platform: crate::chat_notify::ImPlatform::Telegram,
            channel_id: "tg-2".to_string(),
            chat_id: "chat-grp-2".to_string(),
            reply_to_message_id: None,
            thread_id: None,
            message_type: None,
            account_id: None,
            binding_id: None,
            owner_kind: ConnectorOwnerKind::Group,
            owner_id: group.group.id.clone(),
            group_message_id: None,
            ack_handle: None,
        },
    );
    domains
        .pulse_engine
        .store()
        .enqueue_bot_turn(&PulseBotMailboxItem {
            id: grp_item_id.clone(),
            member_id: active_bot.id.clone(),
            rule_id: None,
            event_id: String::new(),
            prompt_text: "hello paused group via IM".to_string(),
            conversation_scope: BotConversationScope::FixedPrimary,
            thread_key: None,
            mailbox_policy: BotMailboxPolicy::FifoSerial,
            status: "queued".to_string(),
            created_at: Utc::now().to_rfc3339(),
            claimed_at: None,
        })
        .await
        .expect("enqueue paused group mailbox item");

    let drained_grp = domains
        .drain_bot_mailbox(&active_bot.id)
        .await
        .expect("drain_bot_mailbox for paused group should skip cleanly");
    assert_eq!(
        drained_grp, 0,
        "paused group mailbox item must not dispatch"
    );
    assert!(
        domains
            .pulse_engine
            .store()
            .peek_next_bot_turn(&active_bot.id)
            .await
            .expect("peek active bot mailbox")
            .is_none(),
        "skipped group mailbox item must not remain stuck in queued state"
    );
    assert!(
        crate::chat_inbound::get_im_reply_route(&grp_item_id).is_none(),
        "per-item group IM reply route must be cleaned up on skip"
    );
}

#[tokio::test]
async fn compute_busy_pulse_rule_ids_detects_active_workflow_runs_via_definition_versions() {
    let harness = crate::bot_runtime::test_support::build_bot_host_test_harness().await;
    let domains = harness.server.domains().clone();
    ensure_pulse_schema(&domains.pool)
        .await
        .expect("pulse schema");

    let definition_id = Uuid::new_v4();
    let version_id = Uuid::new_v4();
    let run_id = Uuid::new_v4();
    let workspace_id = Uuid::new_v4();
    let project_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();

    sqlx::query("INSERT INTO projects (id, name) VALUES (?, ?)")
        .bind(project_id)
        .bind("wf-busy-project")
        .execute(&domains.pool)
        .await
        .expect("insert project");
    sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?, ?, ?)")
        .bind(task_id)
        .bind(project_id)
        .bind("wf-busy-task")
        .execute(&domains.pool)
        .await
        .expect("insert task");
    sqlx::query("INSERT INTO workspaces (id, task_id, branch) VALUES (?, ?, ?)")
        .bind(workspace_id)
        .bind(task_id)
        .bind("main")
        .execute(&domains.pool)
        .await
        .expect("insert workspace");

    sqlx::query("INSERT INTO workflow_definitions (id, name) VALUES (?, ?)")
        .bind(definition_id)
        .bind("Busy Test Workflow")
        .execute(&domains.pool)
        .await
        .expect("insert workflow definition");
    sqlx::query(
        "INSERT INTO workflow_definition_versions (
             id, definition_id, version, digest, normalized_json,
             operation_id, payload_digest, principal_json
         ) VALUES (?, ?, 1, 'digest-1', '{}', ?, 'digest-1', '{}')",
    )
    .bind(version_id)
    .bind(definition_id)
    .bind(Uuid::new_v4())
    .execute(&domains.pool)
    .await
    .expect("insert workflow definition version");
    sqlx::query(
        "INSERT INTO workflow_runs (
             id, definition_version_id, workspace_id, status, input_json,
             policy_json, operation_id, payload_digest, principal_json, deadline_at
         ) VALUES (?, ?, ?, 'running', '{}', '{}', ?, 'digest-run', '{}', '2099-01-01T00:00:00Z')",
    )
    .bind(run_id)
    .bind(version_id)
    .bind(workspace_id)
    .bind(Uuid::new_v4())
    .execute(&domains.pool)
    .await
    .expect("insert running workflow run");

    let rule_id = format!("wf-busy-rule-{}", Uuid::new_v4());
    let mut rule_spec = LookAroundAutomationConfig::default_for_bot("tmp")
        .to_pulse_rule_spec()
        .expect("base PulseRuleSpec");
    rule_spec.name = "Workflow Skip If Busy".to_string();
    rule_spec.eval_mode = api_types::PulseEvalMode::Auto;
    rule_spec.temporal = Some(PulseTemporalSpec::Interval {
        every_seconds: 60,
        skip_if_busy: true,
    });
    rule_spec.targets = vec![PulseTargetSpec::Workflow {
        workflow_id: definition_id.to_string(),
        pinned_version: 1,
        input_mapping: Default::default(),
    }];
    domains
        .pulse_engine
        .save_rule(
            Some(rule_id.clone()),
            true,
            MandateOrigin::ExplicitHuman,
            rule_spec,
            None,
            Utc::now(),
        )
        .await
        .expect("save workflow temporal rule");

    let busy_while_running =
        compute_busy_pulse_rule_ids_with(&domains.pool, &domains.pulse_engine, None).await;
    assert!(
        busy_while_running.contains(&rule_id),
        "running workflow run must mark rule busy via workflow_definition_versions join"
    );

    sqlx::query("UPDATE workflow_runs SET status = 'waiting' WHERE id = ?")
        .bind(run_id)
        .execute(&domains.pool)
        .await
        .expect("update run to waiting");
    let busy_while_waiting =
        compute_busy_pulse_rule_ids_with(&domains.pool, &domains.pulse_engine, None).await;
    assert!(
        busy_while_waiting.contains(&rule_id),
        "waiting workflow run must mark rule busy"
    );

    sqlx::query("UPDATE workflow_runs SET status = 'completed' WHERE id = ?")
        .bind(run_id)
        .execute(&domains.pool)
        .await
        .expect("update run to completed");
    let busy_after_complete =
        compute_busy_pulse_rule_ids_with(&domains.pool, &domains.pulse_engine, None).await;
    assert!(
        !busy_after_complete.contains(&rule_id),
        "completed workflow run must not mark rule busy"
    );
}
