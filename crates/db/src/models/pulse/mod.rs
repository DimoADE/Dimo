//! SQLite persistence and atomic queue operations for the Pulse event engine.

#[path = "../pulse_rows.rs"]
mod pulse_rows;

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{LazyLock, Mutex as StdMutex},
};

use api_types::pulse::{
    ApprovalOptionSpec, BotConversationScope, BotMailboxPolicy, EventEnvelope, EventSourceKind,
    MandateOrigin, PulseEvalMode, PulseEventSchemaView, PulseObservedCandidateView,
    PulseOutboxEntryView, PulseRuleSpec, PulseRuleView, PulseSourceView, PulseSubscriptionView,
    PulseTaskMeta, PulseUserInteractionView, UserInteractionKind, UserInteractionSeverity,
};
use pulse_rows::*;
use sqlx::SqlitePool;

const PULSE_MIGRATION_SQL: &str =
    include_str!("../../../migrations/20261116020000_pulse_event_engine.sql");

static PULSE_SCHEMA_DDL_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));
static VERIFIED_PULSE_DB_PATHS: LazyLock<StdMutex<HashSet<PathBuf>>> =
    LazyLock::new(|| StdMutex::new(HashSet::new()));

fn persistent_pulse_db_path(pool: &SqlitePool) -> Option<PathBuf> {
    let filename = pool.connect_options().get_filename().to_path_buf();
    let lossy = filename.to_string_lossy();
    // Avoid `ConnectOptions::to_url_lossy()`, which panics on Windows drive-letter paths.
    // `sqlx-sqlite` stores in-memory URIs as `:memory:`, `file:sqlx-in-memory-*`, or `file:<name>`.
    if filename.as_os_str().is_empty()
        || lossy == ":memory:"
        || lossy.starts_with("file:")
        || lossy.contains("mode=memory")
    {
        None
    } else {
        Some(filename)
    }
}

fn cache_verified_pulse_db_path(path: PathBuf) {
    let mut guard = VERIFIED_PULSE_DB_PATHS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if guard.len() >= 128 {
        guard.clear();
    }
    guard.insert(path);
}

async fn pulse_schema_is_ready(pool: &SqlitePool) -> Result<bool, sqlx::Error> {
    let initialized: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'pulse_event_schemas' LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    if initialized.is_none() {
        return Ok(false);
    }
    let has_mailbox_rule_id: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM pragma_table_info('pulse_bot_mailbox') WHERE name = 'rule_id' LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(has_mailbox_rule_id.is_some())
}

static PULSE_OUTBOX_WAKE: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

static PULSE_TEMPORAL_WAKE: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

/// Shared wakeup handle notified whenever a new row is inserted into `pulse_outbox`.
pub fn pulse_outbox_wake() -> &'static tokio::sync::Notify {
    &PULSE_OUTBOX_WAKE
}

/// Wakes any background outbox delivery worker waiting on `pulse_outbox_wake()`.
pub fn notify_pulse_outbox() {
    PULSE_OUTBOX_WAKE.notify_waiters();
}

/// Shared wakeup handle notified whenever a temporal Pulse rule, workflow wait timeout,
/// user-interaction SLA deadline, or usage-limit pause changes.
pub fn pulse_temporal_wake() -> &'static tokio::sync::Notify {
    &PULSE_TEMPORAL_WAKE
}

/// Wakes any background Pulse temporal scheduler sleeping until the next due deadline.
pub fn notify_pulse_temporal() {
    PULSE_TEMPORAL_WAKE.notify_waiters();
}

/// Applies the Pulse SQLite schema once per database, avoiding repeated multi-statement DDL locks.
///
/// Once verified once per persistent DB file path in this process, subsequent calls return
/// immediately without issuing `sqlite_master` or `pragma_table_info` queries on `WritePool(1)`.
/// Isolated `:memory:` test pools bypass the path cache so each in-memory DB can bootstrap cleanly.
pub async fn ensure_pulse_schema(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let cache_key = persistent_pulse_db_path(pool);
    if let Some(ref path) = cache_key {
        let guard = VERIFIED_PULSE_DB_PATHS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.contains(path) {
            return Ok(());
        }
    }

    if pulse_schema_is_ready(pool).await? {
        if let Some(path) = cache_key {
            cache_verified_pulse_db_path(path);
        }
        return Ok(());
    }

    let _guard = PULSE_SCHEMA_DDL_LOCK.lock().await;
    if pulse_schema_is_ready(pool).await? {
        if let Some(path) = cache_key {
            cache_verified_pulse_db_path(path);
        }
        return Ok(());
    }

    let recheck: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'pulse_event_schemas' LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    if recheck.is_none() {
        sqlx::raw_sql(PULSE_MIGRATION_SQL).execute(pool).await?;
    }
    let recheck_rule_id: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM pragma_table_info('pulse_bot_mailbox') WHERE name = 'rule_id' LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    if recheck_rule_id.is_none() {
        sqlx::query("ALTER TABLE pulse_bot_mailbox ADD COLUMN rule_id TEXT")
            .execute(pool)
            .await?;
    }
    if let Some(path) = cache_key {
        cache_verified_pulse_db_path(path);
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct SqlitePulseStore {
    pool: SqlitePool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PulseSourceRecord {
    pub view: PulseSourceView,
    pub config_json: serde_json::Value,
    pub signing_secret: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug)]
pub struct PulseSourceUpsert {
    pub id: String,
    pub kind: EventSourceKind,
    pub title: String,
    pub enabled: bool,
    pub healthy: bool,
    pub status_message: Option<String>,
    pub cursor_watermark: Option<String>,
    pub public_webhook_path: Option<String>,
    pub config_json: serde_json::Value,
    pub signing_secret: Option<String>,
    pub now: String,
}

#[derive(Clone, Debug)]
pub struct PulseRuleUpsert {
    pub id: String,
    pub enabled: bool,
    pub draft_only: bool,
    pub mandate_origin: MandateOrigin,
    pub spec: PulseRuleSpec,
    pub webhook_route_id: Option<String>,
    pub next_fire_at: Option<String>,
    pub now: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PulseObservedCandidateRecord {
    pub view: PulseObservedCandidateView,
    pub envelope: EventEnvelope,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PulseBotMailboxItem {
    pub id: String,
    pub member_id: String,
    pub conversation_scope: BotConversationScope,
    pub mailbox_policy: BotMailboxPolicy,
    pub thread_key: Option<String>,
    pub event_id: String,
    pub rule_id: Option<String>,
    pub prompt_text: String,
    pub status: String,
    pub created_at: String,
    pub claimed_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PulseClaimedBotTurn {
    pub primary: PulseBotMailboxItem,
    pub coalesced_items: Vec<PulseBotMailboxItem>,
    pub combined_prompt: String,
}

#[derive(Clone, Debug)]
pub struct PulseCreateUserInteraction {
    pub id: String,
    pub rule_id: Option<String>,
    pub workflow_run_id: Option<String>,
    pub step_id: Option<String>,
    pub kind: UserInteractionKind,
    pub severity: UserInteractionSeverity,
    pub title: String,
    pub body: String,
    pub approval_options: Vec<ApprovalOptionSpec>,
    pub form_schema: Option<serde_json::Value>,
    pub sla_deadline_at: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PulseUserInteractionRecord {
    pub view: PulseUserInteractionView,
    pub resolution: Option<serde_json::Value>,
    pub sla_deadline_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PulseOutboxRecord {
    pub id: String,
    pub dedupe_key: String,
    pub target_kind: String,
    pub payload: serde_json::Value,
    pub status: String,
    pub attempts: u32,
    pub next_attempt_at: String,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl PulseOutboxRecord {
    pub fn to_entry_view(&self) -> PulseOutboxEntryView {
        let rule_id = self
            .payload
            .get("ruleId")
            .or_else(|| self.payload.get("rule_id"))
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);

        let destination = self
            .payload
            .get("destination")
            .or_else(|| self.payload.get("url"))
            .or_else(|| self.payload.get("channel"))
            .or_else(|| self.payload.get("target"))
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| {
                let rc = self.payload.get("replyChannel")?;
                let kind = rc.get("sourceKind")?.as_str()?;
                let cid = rc.get("channelId")?.as_str()?;
                Some(format!("{kind}:{cid}"))
            });

        PulseOutboxEntryView {
            id: self.id.clone(),
            rule_id,
            target_kind: self.target_kind.clone(),
            destination,
            status: self.status.clone(),
            attempts: self.attempts,
            last_error: self.last_error.clone(),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
        }
    }
}

impl SqlitePulseStore {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    // --- Sources (`pulse_sources`) ---

    pub async fn upsert_source(
        &self,
        input: PulseSourceUpsert,
    ) -> Result<PulseSourceRecord, sqlx::Error> {
        let kind_str = encode_enum_str(&input.kind)?;
        let config_str = serde_json::to_string(&input.config_json).map_err(protocol_error)?;

        sqlx::query(
            "INSERT INTO pulse_sources (
                id, kind, title, enabled, healthy, status_message, cursor_watermark,
                public_webhook_path, config_json, signing_secret, received_count_24h,
                rejected_count_24h, created_at, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, 0, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
                kind = excluded.kind,
                title = excluded.title,
                enabled = excluded.enabled,
                healthy = excluded.healthy,
                status_message = COALESCE(excluded.status_message, pulse_sources.status_message),
                cursor_watermark = COALESCE(excluded.cursor_watermark, pulse_sources.cursor_watermark),
                public_webhook_path = COALESCE(excluded.public_webhook_path, pulse_sources.public_webhook_path),
                config_json = excluded.config_json,
                signing_secret = COALESCE(excluded.signing_secret, pulse_sources.signing_secret),
                updated_at = excluded.updated_at",
        )
        .bind(&input.id)
        .bind(kind_str)
        .bind(&input.title)
        .bind(input.enabled)
        .bind(input.healthy)
        .bind(&input.status_message)
        .bind(&input.cursor_watermark)
        .bind(&input.public_webhook_path)
        .bind(config_str)
        .bind(&input.signing_secret)
        .bind(&input.now)
        .bind(&input.now)
        .execute(&self.pool)
        .await?;

        self.get_source(&input.id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }

    pub async fn clear_source_signing_secret(
        &self,
        id: &str,
        now: &str,
    ) -> Result<Option<PulseSourceRecord>, sqlx::Error> {
        sqlx::query("UPDATE pulse_sources SET signing_secret = NULL, updated_at = ? WHERE id = ?")
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        self.get_source(id).await
    }

    pub async fn get_source(&self, id: &str) -> Result<Option<PulseSourceRecord>, sqlx::Error> {
        self.fetch_source_by("id", id).await
    }

    pub async fn get_source_by_webhook_path(
        &self,
        webhook_path: &str,
    ) -> Result<Option<PulseSourceRecord>, sqlx::Error> {
        self.fetch_source_by("public_webhook_path", webhook_path)
            .await
    }

    async fn fetch_source_by(
        &self,
        column: &str,
        value: &str,
    ) -> Result<Option<PulseSourceRecord>, sqlx::Error> {
        let sql = format!("SELECT {SOURCE_COLUMNS} FROM pulse_sources WHERE {column} = ?");
        sqlx::query_as::<_, SourceRow>(&sql)
            .bind(value)
            .fetch_optional(&self.pool)
            .await?
            .map(parse_source_row)
            .transpose()
    }

    pub async fn list_sources(&self) -> Result<Vec<PulseSourceView>, sqlx::Error> {
        Ok(self
            .list_source_records()
            .await?
            .into_iter()
            .map(|r| r.view)
            .collect())
    }

    pub async fn list_source_records(&self) -> Result<Vec<PulseSourceRecord>, sqlx::Error> {
        let sql =
            format!("SELECT {SOURCE_COLUMNS} FROM pulse_sources ORDER BY created_at ASC, id ASC");
        sqlx::query_as::<_, SourceRow>(&sql)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(parse_source_row)
            .collect()
    }

    pub async fn update_source_health_and_cursor(
        &self,
        id: &str,
        healthy: bool,
        status_message: Option<&str>,
        cursor_watermark: Option<&str>,
        now: &str,
    ) -> Result<(), sqlx::Error> {
        let sql = "UPDATE pulse_sources SET healthy = ?, status_message = ?, cursor_watermark = COALESCE(?, cursor_watermark), updated_at = ? WHERE id = ?";
        sqlx::query(sql)
            .bind(healthy)
            .bind(status_message)
            .bind(cursor_watermark)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn increment_source_rejected(
        &self,
        id: &str,
        status_message: Option<&str>,
        now: &str,
    ) -> Result<(), sqlx::Error> {
        let sql = "UPDATE pulse_sources SET rejected_count_24h = rejected_count_24h + 1, status_message = COALESCE(?, status_message), updated_at = ? WHERE id = ?";
        sqlx::query(sql)
            .bind(status_message)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn delete_source(&self, id: &str) -> Result<bool, sqlx::Error> {
        self.exec_affected("DELETE FROM pulse_sources WHERE id = ?", id)
            .await
    }

    // --- Event Receipts (`pulse_event_receipts`) ---

    /// Atomically deduplicates `(source_id, delivery_id)` and persists the captured envelope.
    pub async fn insert_receipt_if_new(
        &self,
        source_id: &str,
        envelope: &EventEnvelope,
        received_at: &str,
    ) -> Result<bool, sqlx::Error> {
        let envelope_json = serde_json::to_string(envelope).map_err(protocol_error)?;
        let mut tx = self.pool.begin().await?;

        let result = sqlx::query(
            "INSERT OR IGNORE INTO pulse_event_receipts
             (source_id, delivery_id, event_id, event_type, thread_key, envelope_json, received_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(source_id)
        .bind(&envelope.delivery_id)
        .bind(&envelope.event_id)
        .bind(&envelope.event_type)
        .bind(&envelope.thread_key)
        .bind(envelope_json)
        .bind(received_at)
        .execute(&mut *tx)
        .await?;

        let inserted = result.rows_affected() == 1;
        if inserted {
            sqlx::query(
                "UPDATE pulse_sources
                 SET received_count_24h = received_count_24h + 1, updated_at = ?
                 WHERE id = ?",
            )
            .bind(received_at)
            .bind(source_id)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(inserted)
    }

    pub async fn list_recent_envelopes(
        &self,
        limit: u32,
    ) -> Result<Vec<EventEnvelope>, sqlx::Error> {
        let raw_rows: Vec<String> = sqlx::query_scalar(
            "SELECT envelope_json FROM pulse_event_receipts
             ORDER BY received_at DESC, rowid DESC LIMIT ?",
        )
        .bind(i64::from(limit.clamp(1, 500)))
        .fetch_all(&self.pool)
        .await?;

        raw_rows
            .into_iter()
            .map(|raw| serde_json::from_str::<EventEnvelope>(&raw).map_err(protocol_error))
            .collect()
    }

    pub async fn get_envelope_by_event_id(
        &self,
        event_id: &str,
    ) -> Result<Option<EventEnvelope>, sqlx::Error> {
        let raw: Option<String> = sqlx::query_scalar(
            "SELECT envelope_json FROM pulse_event_receipts WHERE event_id = ? LIMIT 1",
        )
        .bind(event_id)
        .fetch_optional(&self.pool)
        .await?;

        raw.map(|s| serde_json::from_str::<EventEnvelope>(&s).map_err(protocol_error))
            .transpose()
    }

    pub async fn prune_receipts_before(&self, cutoff_iso: &str) -> Result<u64, sqlx::Error> {
        let res = sqlx::query("DELETE FROM pulse_event_receipts WHERE received_at < ?")
            .bind(cutoff_iso)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }

    // --- Rules (`pulse_rules`) ---

    pub async fn save_rule(&self, input: PulseRuleUpsert) -> Result<PulseRuleView, sqlx::Error> {
        let mandate_str = encode_enum_str(&input.mandate_origin)?;
        let eval_mode_str = encode_enum_str(&input.spec.eval_mode)?;
        let spec_json = serde_json::to_string(&input.spec).map_err(protocol_error)?;

        sqlx::query(
            "INSERT INTO pulse_rules (
                id, revision, enabled, draft_only, mandate_origin, project_id, workspace_id,
                eval_mode, spec_json, webhook_route_id, next_fire_at, matched_count,
                observed_count, created_at, updated_at
             ) VALUES (?, 1, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, 0, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
                revision = pulse_rules.revision + 1,
                enabled = excluded.enabled,
                draft_only = excluded.draft_only,
                mandate_origin = excluded.mandate_origin,
                project_id = excluded.project_id,
                workspace_id = excluded.workspace_id,
                eval_mode = excluded.eval_mode,
                spec_json = excluded.spec_json,
                webhook_route_id = COALESCE(excluded.webhook_route_id, pulse_rules.webhook_route_id),
                next_fire_at = excluded.next_fire_at,
                updated_at = excluded.updated_at",
        )
        .bind(&input.id)
        .bind(input.enabled)
        .bind(input.draft_only)
        .bind(mandate_str)
        .bind(&input.spec.project_id)
        .bind(&input.spec.workspace_id)
        .bind(eval_mode_str)
        .bind(spec_json)
        .bind(&input.webhook_route_id)
        .bind(&input.next_fire_at)
        .bind(&input.now)
        .bind(&input.now)
        .execute(&self.pool)
        .await?;

        self.get_rule(&input.id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }

    pub async fn get_rule(&self, id: &str) -> Result<Option<PulseRuleView>, sqlx::Error> {
        self.fetch_rule_by("id", id).await
    }

    async fn fetch_rule_by(
        &self,
        column: &str,
        value: &str,
    ) -> Result<Option<PulseRuleView>, sqlx::Error> {
        let sql = format!("SELECT {RULE_COLUMNS} FROM pulse_rules WHERE {column} = ?");
        sqlx::query_as::<_, RuleRow>(&sql)
            .bind(value)
            .fetch_optional(&self.pool)
            .await?
            .map(parse_rule_row)
            .transpose()
    }

    pub async fn list_rules(
        &self,
        project_id: Option<&str>,
    ) -> Result<Vec<PulseRuleView>, sqlx::Error> {
        let sql = format!(
            "SELECT {RULE_COLUMNS} FROM pulse_rules WHERE (? IS NULL OR project_id = ? OR project_id IS NULL) ORDER BY created_at DESC, id ASC"
        );
        sqlx::query_as::<_, RuleRow>(&sql)
            .bind(project_id)
            .bind(project_id)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(parse_rule_row)
            .collect()
    }

    pub async fn list_enabled_rules(&self) -> Result<Vec<PulseRuleView>, sqlx::Error> {
        let sql = format!(
            "SELECT {RULE_COLUMNS} FROM pulse_rules WHERE enabled = 1 AND draft_only = 0 AND eval_mode != 'off' ORDER BY created_at ASC, id ASC"
        );
        sqlx::query_as::<_, RuleRow>(&sql)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(parse_rule_row)
            .collect()
    }

    pub async fn list_due_temporal_rules(
        &self,
        now_iso: &str,
    ) -> Result<Vec<PulseRuleView>, sqlx::Error> {
        let sql = format!(
            "SELECT {RULE_COLUMNS} FROM pulse_rules WHERE enabled = 1 AND draft_only = 0 AND eval_mode != 'off' AND next_fire_at IS NOT NULL AND next_fire_at <= ? ORDER BY next_fire_at ASC, id ASC"
        );
        sqlx::query_as::<_, RuleRow>(&sql)
            .bind(now_iso)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(parse_rule_row)
            .collect()
    }

    pub async fn set_rule_mode(
        &self,
        id: &str,
        eval_mode: PulseEvalMode,
        now: &str,
    ) -> Result<Option<PulseRuleView>, sqlx::Error> {
        let Some(mut current) = self.get_rule(id).await? else {
            return Ok(None);
        };
        current.spec.eval_mode = eval_mode;
        let eval_mode_str = encode_enum_str(&eval_mode)?;
        let spec_json = serde_json::to_string(&current.spec).map_err(protocol_error)?;
        let sql = "UPDATE pulse_rules SET eval_mode = ?, spec_json = ?, revision = revision + 1, updated_at = ? WHERE id = ?";
        sqlx::query(sql)
            .bind(eval_mode_str)
            .bind(spec_json)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        self.get_rule(id).await
    }

    pub async fn set_rule_mode_with_state(
        &self,
        id: &str,
        eval_mode: PulseEvalMode,
        enabled: bool,
        promote_draft: bool,
        next_fire_at: Option<Option<&str>>,
        now: &str,
    ) -> Result<Option<PulseRuleView>, sqlx::Error> {
        let Some(mut current) = self.get_rule(id).await? else {
            return Ok(None);
        };
        current.spec.eval_mode = eval_mode;
        let eval_mode_str = encode_enum_str(&eval_mode)?;
        let spec_json = serde_json::to_string(&current.spec).map_err(protocol_error)?;
        let clear_draft = current.draft_only && promote_draft && enabled;
        let update_fire = next_fire_at.is_some();
        let fire_value = next_fire_at.flatten();
        let sql = "UPDATE pulse_rules
            SET eval_mode = ?,
                spec_json = ?,
                enabled = ?,
                draft_only = CASE WHEN ? THEN 0 ELSE draft_only END,
                mandate_origin = CASE WHEN ? THEN 'explicit_human' ELSE mandate_origin END,
                next_fire_at = CASE WHEN ? THEN ? ELSE next_fire_at END,
                revision = revision + 1,
                updated_at = ?
            WHERE id = ?";
        sqlx::query(sql)
            .bind(eval_mode_str)
            .bind(spec_json)
            .bind(enabled)
            .bind(clear_draft)
            .bind(clear_draft)
            .bind(update_fire)
            .bind(fire_value)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        self.get_rule(id).await
    }

    pub async fn set_rule_enabled(
        &self,
        id: &str,
        enabled: bool,
        next_fire_at: Option<Option<&str>>,
        now: &str,
    ) -> Result<Option<PulseRuleView>, sqlx::Error> {
        let Some(current) = self.get_rule(id).await? else {
            return Ok(None);
        };
        let promote_draft = current.draft_only && enabled;
        let fire_value = next_fire_at.flatten();
        let update_fire = if promote_draft {
            fire_value.is_some()
        } else {
            next_fire_at.is_some()
        };
        let sql = "UPDATE pulse_rules SET enabled = ?, draft_only = CASE WHEN ? THEN 0 ELSE draft_only END, mandate_origin = CASE WHEN ? THEN 'explicit_human' ELSE mandate_origin END, next_fire_at = CASE WHEN ? THEN ? ELSE next_fire_at END, revision = revision + 1, updated_at = ? WHERE id = ?";
        sqlx::query(sql)
            .bind(enabled)
            .bind(promote_draft)
            .bind(promote_draft)
            .bind(update_fire)
            .bind(fire_value)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        self.get_rule(id).await
    }

    pub async fn update_rule_schedule(
        &self,
        id: &str,
        next_fire_at: Option<&str>,
        disable_rule: bool,
        now: &str,
    ) -> Result<bool, sqlx::Error> {
        let sql = "UPDATE pulse_rules SET next_fire_at = ?, enabled = CASE WHEN ? THEN 0 ELSE enabled END, updated_at = ? WHERE id = ?";
        let res = sqlx::query(sql)
            .bind(next_fire_at)
            .bind(disable_rule)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn increment_rule_matched(&self, id: &str, now: &str) -> Result<(), sqlx::Error> {
        self.increment_rule_counter("matched_count", id, now).await
    }

    pub async fn increment_rule_observed(&self, id: &str, now: &str) -> Result<(), sqlx::Error> {
        self.increment_rule_counter("observed_count", id, now).await
    }

    async fn increment_rule_counter(
        &self,
        col: &str,
        id: &str,
        now: &str,
    ) -> Result<(), sqlx::Error> {
        let sql = format!("UPDATE pulse_rules SET {col} = {col} + 1, updated_at = ? WHERE id = ?");
        sqlx::query(&sql)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn record_rule_task_run(
        &self,
        id: &str,
        run_status: &str,
        run_summary: &str,
        now: &str,
    ) -> Result<bool, sqlx::Error> {
        let Some(mut current) = self.get_rule(id).await? else {
            return Ok(false);
        };
        let mut meta = current
            .spec
            .task_meta
            .take()
            .unwrap_or_else(PulseTaskMeta::default);
        meta.last_run_at = Some(now.to_string());
        meta.last_run_status = Some(run_status.to_string());
        meta.last_run_summary = Some(run_summary.to_string());
        current.spec.task_meta = Some(meta);

        let spec_json = serde_json::to_string(&current.spec).map_err(protocol_error)?;
        let res = sqlx::query("UPDATE pulse_rules SET spec_json = ?, updated_at = ? WHERE id = ?")
            .bind(spec_json)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn delete_rule(&self, id: &str) -> Result<bool, sqlx::Error> {
        self.exec_affected("DELETE FROM pulse_rules WHERE id = ?", id)
            .await
    }

    // --- Thread Subscriptions (`pulse_thread_subscriptions`) ---

    pub async fn subscribe_thread(
        &self,
        id: &str,
        thread_key: &str,
        subscriber_kind: &str,
        subscriber_id: &str,
        now: &str,
    ) -> Result<PulseSubscriptionView, sqlx::Error> {
        let upsert_sql = "INSERT INTO pulse_thread_subscriptions (id, thread_key, subscriber_kind, subscriber_id, active, created_at) VALUES (?, ?, ?, ?, 1, ?) ON CONFLICT(thread_key, subscriber_kind, subscriber_id) DO UPDATE SET active = 1";
        sqlx::query(upsert_sql)
            .bind(id)
            .bind(thread_key)
            .bind(subscriber_kind)
            .bind(subscriber_id)
            .bind(now)
            .execute(&self.pool)
            .await?;

        let sql = format!(
            "SELECT {SUBSCRIPTION_COLUMNS} FROM pulse_thread_subscriptions WHERE thread_key = ? AND subscriber_kind = ? AND subscriber_id = ?"
        );
        let row = sqlx::query_as::<_, SubscriptionRow>(&sql)
            .bind(thread_key)
            .bind(subscriber_kind)
            .bind(subscriber_id)
            .fetch_one(&self.pool)
            .await?;
        Ok(parse_subscription_row(row))
    }

    pub async fn unsubscribe_thread(&self, subscription_id: &str) -> Result<bool, sqlx::Error> {
        let sql = "UPDATE pulse_thread_subscriptions SET active = 0 WHERE id = ? AND active = 1";
        self.exec_affected(sql, subscription_id).await
    }

    /// O(1) indexed lookup by `(thread_key, active)`.
    pub async fn list_active_subscriptions_for_thread(
        &self,
        thread_key: &str,
    ) -> Result<Vec<PulseSubscriptionView>, sqlx::Error> {
        let sql = format!(
            "SELECT {SUBSCRIPTION_COLUMNS} FROM pulse_thread_subscriptions WHERE thread_key = ? AND active = 1 ORDER BY created_at ASC, id ASC"
        );
        let rows = sqlx::query_as::<_, SubscriptionRow>(&sql)
            .bind(thread_key)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(parse_subscription_row).collect())
    }

    pub async fn bind_session_thread_subscription(
        &self,
        thread_key: &str,
        session_id: &str,
        now: &str,
    ) -> Result<PulseSubscriptionView, sqlx::Error> {
        sqlx::query(
            "DELETE FROM pulse_thread_subscriptions
             WHERE thread_key = ? AND subscriber_kind = 'session' AND subscriber_id LIKE 'session:%'",
        )
        .bind(thread_key)
        .execute(&self.pool)
        .await?;
        let sub_id = format!("sub-session-{thread_key}-{session_id}");
        self.subscribe_thread(&sub_id, thread_key, "session", session_id, now)
            .await
    }

    pub async fn list_active_subscriptions(
        &self,
    ) -> Result<Vec<PulseSubscriptionView>, sqlx::Error> {
        let sql = format!(
            "SELECT {SUBSCRIPTION_COLUMNS} FROM pulse_thread_subscriptions WHERE active = 1 ORDER BY created_at DESC, id ASC LIMIT 200"
        );
        let rows = sqlx::query_as::<_, SubscriptionRow>(&sql)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(parse_subscription_row).collect())
    }

    pub async fn count_active_subscriptions(&self) -> Result<u32, sqlx::Error> {
        self.count_u32("SELECT COUNT(*) FROM pulse_thread_subscriptions WHERE active = 1")
            .await
    }

    // --- Observed Candidates (`pulse_observed_candidates`) ---

    pub async fn insert_observed_candidate(
        &self,
        id: &str,
        rule_id: &str,
        rule_name: &str,
        summary: &str,
        envelope: &EventEnvelope,
    ) -> Result<PulseObservedCandidateView, sqlx::Error> {
        let source_kind_str = encode_enum_str(&envelope.source.kind)?;
        let envelope_json = serde_json::to_string(envelope).map_err(protocol_error)?;

        sqlx::query(
            "INSERT INTO pulse_observed_candidates (
                id, rule_id, rule_name, event_id, event_type, source_kind,
                thread_key, summary, envelope_json, occurred_at, promoted
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0)",
        )
        .bind(id)
        .bind(rule_id)
        .bind(rule_name)
        .bind(&envelope.event_id)
        .bind(&envelope.event_type)
        .bind(source_kind_str)
        .bind(&envelope.thread_key)
        .bind(summary)
        .bind(envelope_json)
        .bind(&envelope.occurred_at)
        .execute(&self.pool)
        .await?;

        Ok(PulseObservedCandidateView {
            id: id.to_string(),
            rule_id: rule_id.to_string(),
            rule_name: rule_name.to_string(),
            event_id: envelope.event_id.clone(),
            event_type: envelope.event_type.clone(),
            source_kind: envelope.source.kind,
            thread_key: envelope.thread_key.clone(),
            summary: summary.to_string(),
            occurred_at: envelope.occurred_at.clone(),
            promoted: false,
        })
    }

    pub async fn get_observed_candidate(
        &self,
        id: &str,
    ) -> Result<Option<PulseObservedCandidateRecord>, sqlx::Error> {
        let sql = format!("SELECT {CANDIDATE_COLUMNS} FROM pulse_observed_candidates WHERE id = ?");
        sqlx::query_as::<_, ObservedCandidateRow>(&sql)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .map(parse_candidate_row)
            .transpose()
    }

    /// Atomically transitions `promoted = 0 -> 1` so concurrent callers cannot double-promote.
    pub async fn mark_candidate_promoted(
        &self,
        id: &str,
    ) -> Result<Option<PulseObservedCandidateRecord>, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE pulse_observed_candidates SET promoted = 1 WHERE id = ? AND promoted = 0",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;

        if res.rows_affected() == 0 {
            return Ok(None);
        }
        self.get_observed_candidate(id).await
    }

    pub async fn list_observed_candidates(
        &self,
        include_promoted: bool,
        limit: u32,
    ) -> Result<Vec<PulseObservedCandidateView>, sqlx::Error> {
        let sql = format!(
            "SELECT {CANDIDATE_COLUMNS} FROM pulse_observed_candidates
             WHERE (? OR promoted = 0)
             ORDER BY occurred_at DESC, rowid DESC LIMIT ?"
        );
        sqlx::query_as::<_, ObservedCandidateRow>(&sql)
            .bind(include_promoted)
            .bind(i64::from(limit.clamp(1, 500)))
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|r| parse_candidate_row(r).map(|rec| rec.view))
            .collect()
    }
}

mod mailbox_and_outbox;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod schema_cache_tests {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    use super::{VERIFIED_PULSE_DB_PATHS, ensure_pulse_schema};

    #[tokio::test]
    async fn ensure_pulse_schema_caches_verified_persistent_db_path() {
        let db_path = std::env::temp_dir().join(format!(
            "dimo-pulse-schema-cache-{}.sqlite",
            uuid::Uuid::new_v4().simple()
        ));
        let options = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("file sqlite pool");

        ensure_pulse_schema(&pool)
            .await
            .expect("first ensure_pulse_schema");
        assert!(
            VERIFIED_PULSE_DB_PATHS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&db_path),
            "persistent DB path must be cached after first verification"
        );
        ensure_pulse_schema(&pool)
            .await
            .expect("cached ensure_pulse_schema");

        pool.close().await;
        let _ = std::fs::remove_file(&db_path);
    }
}
