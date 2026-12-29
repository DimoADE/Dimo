//! Concrete `DefaultBotMemoryService` implementing `BotMemoryService` (ADR-0096).

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use api_types::bot_v2::{
    BotAutomationRecord, BotMemorySnapshot, MemoryReaddGuardEntry, MemoryTidyRunRecord,
};
use async_trait::async_trait;
use chrono::Utc;
use db::models::bot_v2::{BotDb, MemoryTidyRunDb};
use serde_json::json;
use sqlx::SqlitePool;

use super::{
    BotMemoryService, LOOK_AROUND_MAX_CONSECUTIVE_FAILURES, MEMORY_HARD_LINE_CAP,
    MEMORY_SOFT_LINE_CAP, MEMORY_TIDY_MAX_LOSS_RATIO, MemoryTidyTriggerRequest, TurnContextDelta,
    UpdateBotAutomationPatch,
    context_diff::LiveTurnContextTracker,
    readd_guard::ReaddGuard,
    salvage::ConversationTurnSnippet,
    store::{BotMemoryStore, atomic_write_str, validate_safe_id},
    tidy::{
        MemoryTidyUpRunner, NoopMemoryTidyModel, RuleBasedMemoryTidyModel, ToolFreeMemoryTidyModel,
    },
};
use crate::{
    error::{BotError, BotResult},
    home::AUTOMATIONS_DIR,
};

pub const BUILTIN_MEMORY_TIDY_UP_ID: &str = "builtin:memory-tidy-up";
pub const BUILTIN_LOOK_AROUND_ID: &str = "builtin:look-around";
pub const MEMORY_TIDY_UP_AUTOMATION_FILE: &str = "memory-tidy-up.json";
pub const LOOK_AROUND_AUTOMATION_FILE: &str = "look-around.json";
pub const DEFAULT_MEMORY_TIDY_SCHEDULE: &str = "0 3 * * *";
pub const DEFAULT_LOOK_AROUND_SCHEDULE: &str = "0 */6 * * *";

/// Default SQLite + Bot Home implementation of `BotMemoryService`.
#[derive(Clone)]
pub struct DefaultBotMemoryService {
    #[allow(dead_code)]
    pool: SqlitePool,
    read_pool: SqlitePool,
    runner: MemoryTidyUpRunner,
}

impl DefaultBotMemoryService {
    pub fn new(pool: SqlitePool, model: Arc<dyn ToolFreeMemoryTidyModel>) -> Self {
        let runner = MemoryTidyUpRunner::new(pool.clone(), model);
        Self {
            read_pool: pool.clone(),
            pool,
            runner,
        }
    }

    pub fn with_read_pool(mut self, read_pool: SqlitePool) -> Self {
        self.runner = self.runner.with_read_pool(read_pool.clone());
        self.read_pool = read_pool;
        self
    }

    pub fn with_default_model(pool: SqlitePool) -> Self {
        Self::with_rule_based_model(pool)
    }

    pub fn with_rule_based_model(pool: SqlitePool) -> Self {
        Self::new(pool, Arc::new(RuleBasedMemoryTidyModel::default()))
    }

    pub fn with_noop_model(pool: SqlitePool) -> Self {
        Self::new(pool, Arc::new(NoopMemoryTidyModel))
    }

    /// Runs guarded memory tidy-up while supplying recent conversation turns for
    /// Owner Decision Salvage.
    pub async fn trigger_tidy_up_with_turns(
        &self,
        request: MemoryTidyTriggerRequest,
        recent_turns: &[ConversationTurnSnippet],
    ) -> BotResult<MemoryTidyRunRecord> {
        let home_dir = self.resolve_bot_home(&request.bot_id).await?;
        self.runner
            .run(
                &request.bot_id,
                &home_dir,
                &request,
                recent_turns,
                Utc::now(),
            )
            .await
    }

    /// Records a failure against an automation (auto-pausing `builtin:look-around`
    /// once `consecutive_failures >= LOOK_AROUND_MAX_CONSECUTIVE_FAILURES`).
    pub async fn record_automation_failure(
        &self,
        bot_id: &str,
        automation_id: &str,
    ) -> BotResult<BotAutomationRecord> {
        let home_dir = self.resolve_bot_home(bot_id).await?;
        ensure_builtin_automations(&home_dir, bot_id)?;
        let (path, mut record) = find_automation_file(&home_dir, automation_id)?;
        record.consecutive_failures = record.consecutive_failures.saturating_add(1);
        if record.kind == BUILTIN_LOOK_AROUND_ID
            && record.consecutive_failures >= LOOK_AROUND_MAX_CONSECUTIVE_FAILURES
        {
            record.enabled = false;
        }
        write_automation_file(&path, &record)?;
        Ok(record)
    }

    async fn resolve_bot_home(&self, bot_id: &str) -> BotResult<PathBuf> {
        let bot = BotDb::get_by_id(&self.read_pool, bot_id)
            .await?
            .ok_or_else(|| BotError::NotFound(format!("bot `{bot_id}`")))?;
        Ok(PathBuf::from(bot.home_path))
    }

    async fn load_recent_coordinator_turns(
        &self,
        bot_id: &str,
        max_turns: usize,
    ) -> Vec<ConversationTurnSnippet> {
        let Some(conv_uuid) =
            resolve_active_coordinator_conversation_id(&self.read_pool, bot_id).await
        else {
            return Vec::new();
        };
        let fetch_limit = i64::try_from(max_turns.saturating_mul(2).max(20)).unwrap_or(60);
        let rows = match sqlx::query_scalar::<_, String>(
            "SELECT row_json
             FROM conversation_timeline_rows
             WHERE conversation_id = ?
               AND deleted_sequence IS NULL
             ORDER BY sort_index DESC, row_id DESC
             LIMIT ?",
        )
        .bind(conv_uuid)
        .bind(fetch_limit)
        .fetch_all(&self.read_pool)
        .await
        {
            Ok(rows) => rows,
            Err(_) => return Vec::new(),
        };

        let mut turns = Vec::with_capacity(max_turns.min(rows.len()));
        for row_json in rows {
            if let Some(snippet) = parse_timeline_turn_snippet(&row_json) {
                turns.push(snippet);
                if turns.len() >= max_turns {
                    break;
                }
            }
        }
        turns.reverse();
        turns
    }
}

const DEFAULT_TIDY_RECENT_TURNS_LIMIT: usize = 30;
const BOOTSTRAP_GREETING_MARKER: &str = "<dimo-private-bootstrap>";
const LEGACY_GOOGLE_SETUP_MARKER: &str = "[Google Setup]";
const LEGACY_NEEDS_YOU_RESOLVED_MARKER: &str = "[NeedsYou Resolved]";

async fn resolve_active_coordinator_conversation_id(
    pool: &SqlitePool,
    bot_id: &str,
) -> Option<uuid::Uuid> {
    let coordinator_key = format!("coordinator_chat:{bot_id}");
    if let Ok(Some(conv_str)) = sqlx::query_scalar::<_, String>(
        "SELECT primary_conversation_id
         FROM bot_v2_migration_state
         WHERE entity_kind = 'run'
           AND legacy_id = ?
           AND primary_conversation_id IS NOT NULL
         LIMIT 1",
    )
    .bind(&coordinator_key)
    .fetch_optional(pool)
    .await
        && let Ok(uuid) = uuid::Uuid::parse_str(conv_str.trim())
    {
        return Some(uuid);
    }

    if let Ok(Some(conv_str)) = sqlx::query_scalar::<_, String>(
        "SELECT primary_conversation_id
         FROM bot_v2_migration_state
         WHERE entity_kind = 'bot'
           AND v2_id = ?
           AND primary_conversation_id IS NOT NULL
         LIMIT 1",
    )
    .bind(bot_id)
    .fetch_optional(pool)
    .await
        && let Ok(uuid) = uuid::Uuid::parse_str(conv_str.trim())
    {
        return Some(uuid);
    }

    None
}

fn parse_timeline_turn_snippet(row_json: &str) -> Option<ConversationTurnSnippet> {
    use super::salvage::TurnRole;

    let value: serde_json::Value = serde_json::from_str(row_json).ok()?;
    let inner = value.get("row").unwrap_or(&value);
    if inner.get("kind").and_then(|v| v.as_str()) != Some("message_turn") {
        return None;
    }
    let turn = inner.get("turn")?;
    let role = match turn.get("role").and_then(|v| v.as_str())? {
        "user" => TurnRole::User,
        "assistant" => TurnRole::Assistant,
        _ => return None,
    };
    let blocks = turn.get("blocks").and_then(|v| v.as_array())?;
    let mut parts = Vec::new();
    for block in blocks {
        if block.get("type").and_then(|v| v.as_str()) == Some("text")
            && let Some(text) = block.get("text").and_then(|v| v.as_str())
        {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed);
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    let content = parts.join("\n");
    if matches!(role, TurnRole::User) {
        let trimmed_content = content.trim_start();
        if trimmed_content.starts_with(BOOTSTRAP_GREETING_MARKER)
            || trimmed_content.starts_with(LEGACY_GOOGLE_SETUP_MARKER)
            || trimmed_content.starts_with(LEGACY_NEEDS_YOU_RESOLVED_MARKER)
        {
            return None;
        }
    }
    let timestamp = turn
        .get("completed_at")
        .or_else(|| turn.get("completedAt"))
        .or_else(|| turn.get("timestamp"))
        .and_then(|v| v.as_str())
        .map(str::to_string);

    Some(ConversationTurnSnippet {
        role,
        content,
        timestamp,
    })
}

fn resolve_tidy_model_override(
    home_dir: &Path,
    explicit_override: Option<String>,
) -> Option<String> {
    if let Some(model) = explicit_override
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
    {
        return Some(model);
    }
    find_automation_file(home_dir, BUILTIN_MEMORY_TIDY_UP_ID)
        .ok()
        .and_then(|(_, record)| record.model_id)
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
}

#[async_trait]
impl BotMemoryService for DefaultBotMemoryService {
    async fn get_memory_snapshot(&self, bot_id: &str) -> BotResult<BotMemorySnapshot> {
        let home_dir = self.resolve_bot_home(bot_id).await?;
        BotMemoryStore::new(home_dir).build_snapshot(bot_id)
    }

    async fn trigger_tidy_up(
        &self,
        mut request: MemoryTidyTriggerRequest,
    ) -> BotResult<MemoryTidyRunRecord> {
        let home_dir = self.resolve_bot_home(&request.bot_id).await?;
        request.model_override = resolve_tidy_model_override(&home_dir, request.model_override);
        let recent_turns = self
            .load_recent_coordinator_turns(&request.bot_id, DEFAULT_TIDY_RECENT_TURNS_LIMIT)
            .await;
        self.trigger_tidy_up_with_turns(request, &recent_turns)
            .await
    }

    async fn list_tidy_history(
        &self,
        bot_id: &str,
        limit: usize,
    ) -> BotResult<Vec<MemoryTidyRunRecord>> {
        let _ = self.resolve_bot_home(bot_id).await?;
        let limit_i64 = i64::try_from(limit.max(1)).unwrap_or(200);
        let rows = MemoryTidyRunDb::list_by_bot(&self.read_pool, bot_id, limit_i64).await?;
        Ok(rows)
    }

    async fn undo_tidy_run(&self, bot_id: &str, run_id: &str) -> BotResult<MemoryTidyRunRecord> {
        let home_dir = self.resolve_bot_home(bot_id).await?;
        self.runner.undo_run(bot_id, &home_dir, run_id).await
    }

    async fn list_readd_guard_entries(
        &self,
        bot_id: &str,
    ) -> BotResult<Vec<MemoryReaddGuardEntry>> {
        let home_dir = self.resolve_bot_home(bot_id).await?;
        let guard = ReaddGuard::load_from_home(&home_dir, Utc::now())?;
        Ok(guard.into_entries())
    }

    async fn list_automations(&self, bot_id: &str) -> BotResult<Vec<BotAutomationRecord>> {
        let home_dir = self.resolve_bot_home(bot_id).await?;
        ensure_builtin_automations(&home_dir, bot_id)?;
        let records = load_all_automations(&home_dir)?;
        Ok(records.into_iter().map(|(_, rec)| rec).collect())
    }

    async fn update_automation(
        &self,
        bot_id: &str,
        automation_id: &str,
        patch: UpdateBotAutomationPatch,
    ) -> BotResult<BotAutomationRecord> {
        let home_dir = self.resolve_bot_home(bot_id).await?;
        ensure_builtin_automations(&home_dir, bot_id)?;
        let (path, mut record) = find_automation_file(&home_dir, automation_id)?;

        if let Some(enabled) = patch.enabled {
            record.enabled = enabled;
            if enabled {
                record.consecutive_failures = 0;
            }
        }
        if let Some(schedule) = patch.schedule {
            record.schedule = schedule;
        }
        if let Some(model_id) = patch.model_id {
            record.model_id = model_id;
        }
        if let Some(config_json) = patch.config_json {
            record.config_json = config_json;
        }

        write_automation_file(&path, &record)?;
        Ok(record)
    }

    async fn compute_turn_context_delta(
        &self,
        bot_id: &str,
    ) -> BotResult<Option<TurnContextDelta>> {
        let home_dir = self.resolve_bot_home(bot_id).await?;
        LiveTurnContextTracker::new(home_dir).compute_turn_context_delta(bot_id)
    }
}

/// Default `automations/memory-tidy-up.json` record (enabled, daily 03:00).
pub fn default_memory_tidy_automation(bot_id: &str) -> BotAutomationRecord {
    BotAutomationRecord {
        id: BUILTIN_MEMORY_TIDY_UP_ID.to_string(),
        bot_id: bot_id.to_string(),
        kind: BUILTIN_MEMORY_TIDY_UP_ID.to_string(),
        name: "Memory Tidy-Up".to_string(),
        enabled: true,
        schedule: Some(DEFAULT_MEMORY_TIDY_SCHEDULE.to_string()),
        model_id: None,
        consecutive_failures: 0,
        config_json: json!({
            "softLineCap": MEMORY_SOFT_LINE_CAP,
            "hardLineCap": MEMORY_HARD_LINE_CAP,
            "maxLossRatio": MEMORY_TIDY_MAX_LOSS_RATIO,
        }),
        last_run_at: None,
        next_run_at: None,
    }
}

/// Default `automations/look-around.json` record (disabled, read-only, auto-pause at 3 failures).
pub fn default_look_around_automation(bot_id: &str) -> BotAutomationRecord {
    BotAutomationRecord {
        id: BUILTIN_LOOK_AROUND_ID.to_string(),
        bot_id: bot_id.to_string(),
        kind: BUILTIN_LOOK_AROUND_ID.to_string(),
        name: "Look Around".to_string(),
        enabled: false,
        schedule: Some(DEFAULT_LOOK_AROUND_SCHEDULE.to_string()),
        model_id: None,
        consecutive_failures: 0,
        config_json: json!({
            "readOnly": true,
            "maxConsecutiveFailures": LOOK_AROUND_MAX_CONSECUTIVE_FAILURES,
        }),
        last_run_at: None,
        next_run_at: None,
    }
}

fn ensure_builtin_automations(home_dir: &Path, bot_id: &str) -> BotResult<()> {
    let dir = home_dir.join(AUTOMATIONS_DIR);
    fs::create_dir_all(&dir)?;

    let tidy_path = dir.join(MEMORY_TIDY_UP_AUTOMATION_FILE);
    if !tidy_path.exists() {
        write_automation_file(&tidy_path, &default_memory_tidy_automation(bot_id))?;
    }

    let look_path = dir.join(LOOK_AROUND_AUTOMATION_FILE);
    if !look_path.exists() {
        write_automation_file(&look_path, &default_look_around_automation(bot_id))?;
    }
    Ok(())
}

fn load_all_automations(home_dir: &Path) -> BotResult<Vec<(PathBuf, BotAutomationRecord)>> {
    let dir = home_dir.join(AUTOMATIONS_DIR);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with(".json") {
            continue;
        }
        let raw = fs::read_to_string(&path)?;
        let record: BotAutomationRecord = serde_json::from_str(&raw)?;
        out.push((path, record));
    }
    out.sort_by(|a, b| a.1.id.cmp(&b.1.id));
    Ok(out)
}

fn find_automation_file(
    home_dir: &Path,
    automation_id: &str,
) -> BotResult<(PathBuf, BotAutomationRecord)> {
    let target = validate_safe_id(automation_id)?;
    for (path, record) in load_all_automations(home_dir)? {
        let stem_matches = path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|stem| stem == target);
        if record.id == target || stem_matches {
            return Ok((path, record));
        }
    }
    Err(BotError::NotFound(format!("automation `{target}`")))
}

fn write_automation_file(path: &Path, record: &BotAutomationRecord) -> BotResult<()> {
    let serialized = serde_json::to_string_pretty(record)?;
    atomic_write_str(path, &format!("{serialized}\n"))
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use api_types::bot_v2::{BotStatus, MemoryTidyRunStatus};
    use db::models::bot_v2::{BotDb, NewBotRow, ensure_bot_v2_schema};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use tempfile::TempDir;

    use super::*;
    use crate::{
        home::{MEMORY_FILE, SOUL_FILE},
        memory::tidy::{ArchivedMemoryProposal, TidyPromptInput, TidyProposal},
    };

    struct FixedTidyModel(TidyProposal);

    #[async_trait]
    impl ToolFreeMemoryTidyModel for FixedTidyModel {
        async fn propose_tidy(&self, _input: TidyPromptInput) -> BotResult<TidyProposal> {
            Ok(self.0.clone())
        }
    }

    async fn setup_service(
        model: Arc<dyn ToolFreeMemoryTidyModel>,
    ) -> (DefaultBotMemoryService, TempDir, String) {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .unwrap()
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        ensure_bot_v2_schema(&pool).await.unwrap();

        let tmp = TempDir::new().unwrap();
        let bot_id = "bot-svc-1".to_string();
        BotDb::insert(
            &pool,
            NewBotRow {
                id: bot_id.clone(),
                slug: "svc-bot".into(),
                name: "Service Bot".into(),
                home_path: tmp.path().to_string_lossy().into_owned(),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .unwrap();

        (DefaultBotMemoryService::new(pool, model), tmp, bot_id)
    }

    #[tokio::test]
    async fn service_handles_snapshot_automations_tidy_undo_and_context_delta() {
        let proposal = TidyProposal {
            proposed_memory_markdown: "\
# Memory
- Always keep tests green
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-30] Fresh fact
"
            .into(),
            topic_updates: Vec::new(),
            archived_entries: vec![ArchivedMemoryProposal {
                text: "Old fact 3".into(),
                reason: "expired".into(),
            }],
            notes: vec!["ok".into()],
        };
        let (service, tmp, bot_id) = setup_service(Arc::new(FixedTidyModel(proposal))).await;

        fs::write(tmp.path().join(SOUL_FILE), "# Soul\nHelpful ops bot.\n").unwrap();
        fs::write(
            tmp.path().join(MEMORY_FILE),
            "\
# Memory
- Always keep tests green
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-03] Old fact 3
",
        )
        .unwrap();

        // Snapshot
        let snap = service.get_memory_snapshot(&bot_id).await.unwrap();
        assert_eq!(snap.bot_id, bot_id);
        assert_eq!(snap.memory_line_count, 5);

        // Built-in automations seeded & updatable
        let automations = service.list_automations(&bot_id).await.unwrap();
        assert_eq!(automations.len(), 2);
        let updated_auto = service
            .update_automation(
                &bot_id,
                BUILTIN_LOOK_AROUND_ID,
                UpdateBotAutomationPatch {
                    enabled: Some(true),
                    schedule: Some(Some("0 */2 * * *".into())),
                    model_id: Some(Some("claude-haiku-4-5".into())),
                    config_json: None,
                },
            )
            .await
            .unwrap();
        assert!(updated_auto.enabled);
        assert_eq!(updated_auto.schedule.as_deref(), Some("0 */2 * * *"));

        // Auto-pause look-around after 3 consecutive failures
        for _ in 0..LOOK_AROUND_MAX_CONSECUTIVE_FAILURES {
            let _ = service
                .record_automation_failure(&bot_id, BUILTIN_LOOK_AROUND_ID)
                .await
                .unwrap();
        }
        let reloaded_autos = service.list_automations(&bot_id).await.unwrap();
        let look_around = reloaded_autos
            .iter()
            .find(|a| a.id == BUILTIN_LOOK_AROUND_ID)
            .unwrap();
        assert!(!look_around.enabled);
        assert_eq!(
            look_around.consecutive_failures,
            LOOK_AROUND_MAX_CONSECUTIVE_FAILURES
        );

        // Turn-context baseline (None) before tidy-up
        assert!(
            service
                .compute_turn_context_delta(&bot_id)
                .await
                .unwrap()
                .is_none()
        );

        // Tidy-up commit
        let run = service
            .trigger_tidy_up(MemoryTidyTriggerRequest {
                bot_id: bot_id.clone(),
                dry_run: false,
                model_override: None,
            })
            .await
            .unwrap();
        assert_eq!(run.status, MemoryTidyRunStatus::Committed);

        let readd_entries = service.list_readd_guard_entries(&bot_id).await.unwrap();
        assert_eq!(readd_entries.len(), 1);

        // Turn-context delta detects MEMORY.md change from tidy-up
        let delta = service
            .compute_turn_context_delta(&bot_id)
            .await
            .unwrap()
            .expect("delta after tidy-up");
        assert_eq!(delta.changed_sections, vec!["memory"]);

        // History + Undo
        let history = service.list_tidy_history(&bot_id, 10).await.unwrap();
        assert_eq!(history.len(), 1);
        let undone = service.undo_tidy_run(&bot_id, &run.id).await.unwrap();
        assert_eq!(undone.status, MemoryTidyRunStatus::Undone);
    }

    #[tokio::test]
    async fn trigger_tidy_up_loads_recent_sqlite_turns_skips_bootstrap_and_forwards_model_override()
    {
        use std::sync::Mutex;

        use db::bot_v2_migration::{
            MigrationEntityKind, ensure_migration_state_table, upsert_migration_mapping,
        };

        struct CapturingTidyModel {
            captured: Arc<Mutex<Vec<TidyPromptInput>>>,
            inner: RuleBasedMemoryTidyModel,
        }

        #[async_trait]
        impl ToolFreeMemoryTidyModel for CapturingTidyModel {
            async fn propose_tidy(&self, input: TidyPromptInput) -> BotResult<TidyProposal> {
                self.captured.lock().unwrap().push(input.clone());
                self.inner.propose_tidy(input).await
            }
        }

        let captured = Arc::new(Mutex::new(Vec::new()));
        let model = Arc::new(CapturingTidyModel {
            captured: captured.clone(),
            inner: RuleBasedMemoryTidyModel::default(),
        });
        let (service, tmp, bot_id) = setup_service(model).await;

        fs::write(tmp.path().join(SOUL_FILE), "# Soul\nOps assistant.\n").unwrap();
        fs::write(
            tmp.path().join(MEMORY_FILE),
            "# Memory\n- Keep logs structured\n",
        )
        .unwrap();

        // Create minimal conversation_timeline_rows table matching production schema.
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS conversation_timeline_rows (
                 conversation_id BLOB NOT NULL,
                 sort_index INTEGER NOT NULL,
                 row_id TEXT NOT NULL,
                 revision INTEGER NOT NULL,
                 row_json TEXT NOT NULL,
                 deleted_sequence INTEGER
             )",
        )
        .execute(&service.pool)
        .await
        .unwrap();

        ensure_migration_state_table(&service.pool).await.unwrap();
        let conv_id = uuid::Uuid::new_v4();
        upsert_migration_mapping(
            &service.pool,
            MigrationEntityKind::Run,
            &format!("coordinator_chat:{bot_id}"),
            &bot_id,
            Some(&conv_id.to_string()),
            &json!({}),
        )
        .await
        .unwrap();

        // Row 1: bootstrap prompt (MUST be skipped even though it says "Always").
        let bootstrap_row = json!({
            "row_id": "turn-0:user",
            "revision": 1,
            "row": {
                "kind": "message_turn",
                "phase": "settled",
                "turn": {
                    "id": "turn-0",
                    "role": "user",
                    "blocks": [{ "type": "text", "text": "<dimo-private-bootstrap>Always greet warmly on startup</dimo-private-bootstrap>" }],
                    "timestamp": "2026-12-01T10:00:00Z"
                }
            }
        });
        // Row 2: real owner directive (MUST be salvaged).
        let owner_directive_row = json!({
            "row_id": "turn-1:user",
            "revision": 1,
            "row": {
                "kind": "message_turn",
                "phase": "settled",
                "turn": {
                    "id": "turn-1",
                    "role": "user",
                    "blocks": [{ "type": "text", "text": "Remember: always run cargo test before pushing." }],
                    "timestamp": "2026-12-01T10:05:00Z"
                }
            }
        });
        // Row 3: assistant reply.
        let assistant_row = json!({
            "row_id": "turn-2:assistant",
            "revision": 1,
            "row": {
                "kind": "message_turn",
                "phase": "settled",
                "turn": {
                    "id": "turn-2",
                    "role": "assistant",
                    "blocks": [{ "type": "text", "text": "Got it, I will run cargo test before pushing." }],
                    "timestamp": "2026-12-01T10:05:10Z"
                }
            }
        });

        for (sort_index, row_id, payload) in [
            (1_000_000_i64, "turn-0:user", bootstrap_row),
            (2_000_000_i64, "turn-1:user", owner_directive_row),
            (2_000_001_i64, "turn-2:assistant", assistant_row),
        ] {
            sqlx::query(
                "INSERT INTO conversation_timeline_rows
                 (conversation_id, sort_index, row_id, revision, row_json, deleted_sequence)
                 VALUES (?, ?, ?, 1, ?, NULL)",
            )
            .bind(conv_id)
            .bind(sort_index)
            .bind(row_id)
            .bind(payload.to_string())
            .execute(&service.pool)
            .await
            .unwrap();
        }

        let run = service
            .trigger_tidy_up(MemoryTidyTriggerRequest {
                bot_id: bot_id.clone(),
                dry_run: false,
                model_override: Some("claude-sonnet-4-5".into()),
            })
            .await
            .unwrap();
        assert_eq!(run.status, MemoryTidyRunStatus::Committed);

        let recorded = captured.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            recorded[0].model_override.as_deref(),
            Some("claude-sonnet-4-5")
        );
        assert_eq!(recorded[0].salvaged_decisions.len(), 1);
        assert!(
            recorded[0].salvaged_decisions[0]
                .text
                .contains("cargo test before pushing"),
            "expected salvaged owner decision, got: {:?}",
            recorded[0].salvaged_decisions
        );
        assert!(
            !recorded[0]
                .salvaged_decisions
                .iter()
                .any(|d| d.text.contains("dimo-private-bootstrap")),
            "bootstrap prompt must never be salvaged"
        );
        let diff = run.diff_summary.expect("diff summary");
        assert_eq!(diff.salvaged_decisions_count, 1);
    }
}
