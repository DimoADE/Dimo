//! SQLite-backed `BotItemService` with state-machine validation, optimistic locking,
//! and `BotHostEvent` broadcasting (ADR-0094).

use api_types::bot_v2::{
    BotHostEvent, BotItemRecord, BotItemStatus, CreateBotItemRequest, ResolveNeedsYouRequest,
    UpdateBotItemRequest,
};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use db::models::bot_v2::{BotDb, BotItemDb, BotItemListFilter, NewBotItemRow, UpdateBotItemRow};
use serde_json::json;
use sqlx::SqlitePool;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::{
    error::{BotError, BotResult},
    items::{BotItemListQuery, BotItemService},
};

const DEFAULT_EVENT_CHANNEL_CAPACITY: usize = 256;

/// Validates whether a `BotItem` may transition from `from` to `to`.
///
/// Active states (`open`, `working`, `needs_you`, `waiting`) may transition freely among
/// themselves and into terminal states (`done`, `dismissed`). Terminal `done` may reopen
/// to `open` or resume into `working`; terminal `dismissed` must reopen to `open` first.
pub fn validate_item_status_transition(from: BotItemStatus, to: BotItemStatus) -> BotResult<()> {
    if from == to {
        return Ok(());
    }

    let allowed = match from {
        BotItemStatus::Open
        | BotItemStatus::Working
        | BotItemStatus::NeedsYou
        | BotItemStatus::Waiting => true,
        BotItemStatus::Done => matches!(to, BotItemStatus::Open | BotItemStatus::Working),
        BotItemStatus::Dismissed => matches!(to, BotItemStatus::Open),
    };

    if allowed {
        Ok(())
    } else {
        Err(BotError::InvalidInput(format!(
            "invalid bot_item status transition: `{}` -> `{}`",
            from.as_str(),
            to.as_str()
        )))
    }
}

pub(crate) fn normalize_rfc3339_utc(raw: &str, field: &str) -> BotResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(BotError::InvalidInput(format!("{field} cannot be empty")));
    }
    let parsed = DateTime::parse_from_rfc3339(trimmed).map_err(|err| {
        BotError::InvalidInput(format!("invalid RFC3339 timestamp for `{field}`: {err}"))
    })?;
    Ok(parsed
        .with_timezone(&Utc)
        .to_rfc3339_opts(SecondsFormat::Millis, true))
}

/// Concrete SQLite implementation of [`BotItemService`].
#[derive(Clone)]
pub struct SqliteBotItemService {
    pool: SqlitePool,
    read_pool: SqlitePool,
    event_tx: broadcast::Sender<BotHostEvent>,
}

impl SqliteBotItemService {
    /// Creates a new service with a dedicated broadcast channel for [`BotHostEvent`]s.
    pub fn new(pool: SqlitePool) -> Self {
        let (event_tx, _) = broadcast::channel(DEFAULT_EVENT_CHANNEL_CAPACITY);
        Self {
            read_pool: pool.clone(),
            pool,
            event_tx,
        }
    }

    /// Creates a new service sharing an existing [`BotHostEvent`] broadcast channel.
    pub fn with_event_sender(pool: SqlitePool, event_tx: broadcast::Sender<BotHostEvent>) -> Self {
        Self {
            read_pool: pool.clone(),
            pool,
            event_tx,
        }
    }

    /// Routes read-only queries (`list_items`, `get_item`, `list_group_items`, `list_due_waiting`) onto `read_pool`.
    pub fn with_read_pool(mut self, read_pool: SqlitePool) -> Self {
        self.read_pool = read_pool;
        self
    }

    /// Returns a reference to the underlying SQLite write pool.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Returns a reference to the underlying SQLite read pool.
    pub fn read_pool(&self) -> &SqlitePool {
        &self.read_pool
    }

    /// Returns a clone of the [`BotHostEvent`] broadcast sender.
    pub fn event_sender(&self) -> broadcast::Sender<BotHostEvent> {
        self.event_tx.clone()
    }

    /// Subscribes to [`BotHostEvent`] broadcasts emitted by this service.
    pub fn subscribe(&self) -> broadcast::Receiver<BotHostEvent> {
        self.event_tx.subscribe()
    }

    /// Lists all `BotItem` records projected into a `GroupSpace`.
    pub async fn list_group_items(
        &self,
        group_id: &str,
        status: Option<BotItemStatus>,
    ) -> BotResult<Vec<BotItemRecord>> {
        if group_id.trim().is_empty() {
            return Err(BotError::InvalidInput("group_id cannot be empty".into()));
        }
        Ok(BotItemDb::list_by_group(&self.read_pool, group_id, status).await?)
    }

    /// Lists `waiting` items whose `waiting_until <= now`.
    pub async fn list_due_waiting(&self, now: DateTime<Utc>) -> BotResult<Vec<BotItemRecord>> {
        let now_iso = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        Ok(BotItemDb::list_due_waiting(&self.read_pool, &now_iso).await?)
    }

    /// Deletes a `BotItem` by ID.
    pub async fn delete_item(&self, item_id: &str) -> BotResult<bool> {
        if item_id.trim().is_empty() {
            return Err(BotError::InvalidInput("item_id cannot be empty".into()));
        }
        Ok(BotItemDb::delete(&self.pool, item_id).await?)
    }

    fn emit_item_changed(&self, item: &BotItemRecord) {
        let _ = self.event_tx.send(BotHostEvent::BotItemChanged {
            bot_id: item.bot_id.clone(),
            group_id: item.group_id.clone(),
            item_id: item.id.clone(),
            status: item.status,
            version: item.version,
        });
    }
}

#[async_trait]
impl BotItemService for SqliteBotItemService {
    async fn list_items(&self, query: BotItemListQuery) -> BotResult<Vec<BotItemRecord>> {
        if query.bot_id.trim().is_empty() {
            return Err(BotError::InvalidInput("bot_id cannot be empty".into()));
        }
        let filter = BotItemListFilter {
            status: query.status,
            limit: query.limit.map(|n| i64::try_from(n).unwrap_or(i64::MAX)),
        };
        Ok(BotItemDb::list_by_bot(&self.read_pool, &query.bot_id, filter).await?)
    }

    async fn get_item(&self, item_id: &str) -> BotResult<BotItemRecord> {
        if item_id.trim().is_empty() {
            return Err(BotError::InvalidInput("item_id cannot be empty".into()));
        }
        BotItemDb::get_by_id(&self.read_pool, item_id)
            .await?
            .ok_or_else(|| BotError::NotFound(format!("bot_item `{item_id}`")))
    }

    async fn create_item(&self, request: CreateBotItemRequest) -> BotResult<BotItemRecord> {
        let bot_id = request.bot_id.trim().to_string();
        if bot_id.is_empty() {
            return Err(BotError::InvalidInput("bot_id cannot be empty".into()));
        }
        let title = request.title.trim().to_string();
        if title.is_empty() {
            return Err(BotError::InvalidInput("title cannot be empty".into()));
        }

        if BotDb::get_by_id(&self.read_pool, &bot_id).await?.is_none() {
            return Err(BotError::NotFound(format!("bot `{bot_id}`")));
        }

        if let Some(ref parent_id) = request.parent_item_id {
            let parent = BotItemDb::get_by_id(&self.read_pool, parent_id)
                .await?
                .ok_or_else(|| BotError::NotFound(format!("parent bot_item `{parent_id}`")))?;
            if parent.bot_id != bot_id {
                return Err(BotError::InvalidInput(format!(
                    "parent bot_item `{parent_id}` belongs to bot `{}`, not `{bot_id}`",
                    parent.bot_id
                )));
            }
        }

        let needs_you_reason = request
            .needs_you_reason
            .map(|reason| reason.trim().to_string())
            .filter(|reason| !reason.is_empty());

        if request.status == BotItemStatus::NeedsYou
            && needs_you_reason.is_none()
            && request.needs_you_payload.is_none()
        {
            return Err(BotError::InvalidInput(
                "creating a bot_item in `needs_you` status requires `needs_you_reason` or `needs_you_payload`"
                    .into(),
            ));
        }

        let waiting_until = request
            .waiting_until
            .as_deref()
            .map(|ts| normalize_rfc3339_utc(ts, "waiting_until"))
            .transpose()?;

        let id = format!("item_{}", Uuid::new_v4().simple());
        let record = BotItemDb::insert(
            &self.pool,
            NewBotItemRow {
                id,
                bot_id,
                group_id: request.group_id,
                parent_item_id: request.parent_item_id,
                title,
                summary: request.summary,
                status: request.status,
                priority: request.priority,
                source_kind: request.source_kind,
                source_ref: request.source_ref,
                needs_you_reason,
                needs_you_payload: request.needs_you_payload,
                waiting_until,
                waiting_event_topic: request.waiting_event_topic,
            },
        )
        .await?;

        self.emit_item_changed(&record);
        Ok(record)
    }

    async fn update_item(&self, request: UpdateBotItemRequest) -> BotResult<BotItemRecord> {
        if request.item_id.trim().is_empty() {
            return Err(BotError::InvalidInput("item_id cannot be empty".into()));
        }
        if request.expected_version < 1 {
            return Err(BotError::InvalidInput(
                "expected_version must be >= 1".into(),
            ));
        }

        let existing = self.get_item(&request.item_id).await?;
        if existing.version != request.expected_version {
            return Err(BotError::OptimisticLockConflict {
                item_id: request.item_id,
                expected_version: request.expected_version,
            });
        }

        let title = match request.title {
            Some(raw) => {
                let trimmed = raw.trim().to_string();
                if trimmed.is_empty() {
                    return Err(BotError::InvalidInput("title cannot be empty".into()));
                }
                Some(trimmed)
            }
            None => None,
        };

        let target_status = request.status.unwrap_or(existing.status);
        validate_item_status_transition(existing.status, target_status)?;

        let mut needs_you_reason = match request.needs_you_reason {
            Some(Some(raw)) => {
                let trimmed = raw.trim().to_string();
                if trimmed.is_empty() {
                    return Err(BotError::InvalidInput(
                        "needs_you_reason cannot be blank".into(),
                    ));
                }
                Some(Some(trimmed))
            }
            other => other,
        };
        let needs_you_payload = request.needs_you_payload;

        let effective_reason = match &needs_you_reason {
            Some(val) => val.as_ref(),
            None => existing.needs_you_reason.as_ref(),
        };
        let effective_payload = match &needs_you_payload {
            Some(val) => val.as_ref(),
            None => existing.needs_you_payload.as_ref(),
        };

        if target_status == BotItemStatus::NeedsYou
            && effective_reason.is_none()
            && effective_payload.is_none()
        {
            return Err(BotError::InvalidInput(
                "transitioning bot_item to `needs_you` requires `needs_you_reason` or `needs_you_payload`"
                    .into(),
            ));
        }

        if existing.status == BotItemStatus::NeedsYou
            && target_status != BotItemStatus::NeedsYou
            && needs_you_reason.is_none()
        {
            needs_you_reason = Some(None);
        }

        let mut waiting_until = match request.waiting_until {
            Some(Some(ts)) => Some(Some(normalize_rfc3339_utc(&ts, "waiting_until")?)),
            other => other,
        };
        let mut waiting_event_topic = request.waiting_event_topic;

        if existing.status == BotItemStatus::Waiting && target_status != BotItemStatus::Waiting {
            if waiting_until.is_none() {
                waiting_until = Some(None);
            }
            if waiting_event_topic.is_none() {
                waiting_event_topic = Some(None);
            }
        }

        let updated = BotItemDb::update_optimistic(
            &self.pool,
            &request.item_id,
            request.expected_version,
            UpdateBotItemRow {
                title,
                summary: request.summary,
                status: request.status,
                priority: request.priority,
                needs_you_reason,
                needs_you_payload,
                waiting_until,
                waiting_event_topic,
            },
        )
        .await?;

        self.emit_item_changed(&updated);
        Ok(updated)
    }

    async fn resolve_needs_you(&self, request: ResolveNeedsYouRequest) -> BotResult<BotItemRecord> {
        if request.item_id.trim().is_empty() {
            return Err(BotError::InvalidInput("item_id cannot be empty".into()));
        }
        let decision = request.decision.trim().to_string();
        if decision.is_empty() {
            return Err(BotError::InvalidInput("decision cannot be empty".into()));
        }

        let existing = self.get_item(&request.item_id).await?;
        if existing.version != request.expected_version {
            return Err(BotError::OptimisticLockConflict {
                item_id: request.item_id,
                expected_version: request.expected_version,
            });
        }
        if existing.status != BotItemStatus::NeedsYou {
            return Err(BotError::InvalidInput(format!(
                "bot_item `{}` is in status `{}`, expected `needs_you`",
                existing.id,
                existing.status.as_str()
            )));
        }

        let resolved_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let resolution_record = json!({
            "resolved": true,
            "decision": decision,
            "note": request.note,
            "responsePayload": request.response_payload,
            "resolvedAt": resolved_at,
            "previousReason": existing.needs_you_reason,
            "previousPayload": existing.needs_you_payload,
        });

        let next_status = match decision.to_ascii_lowercase().as_str() {
            "reject" | "rejected" | "dismiss" | "dismissed" | "cancel" | "cancelled"
            | "canceled" => BotItemStatus::Dismissed,
            _ => BotItemStatus::Working,
        };

        let updated = BotItemDb::update_optimistic(
            &self.pool,
            &request.item_id,
            request.expected_version,
            UpdateBotItemRow {
                status: Some(next_status),
                needs_you_reason: Some(None),
                needs_you_payload: Some(Some(resolution_record)),
                ..Default::default()
            },
        )
        .await?;

        self.emit_item_changed(&updated);
        Ok(updated)
    }
}
