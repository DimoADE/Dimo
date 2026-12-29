//! Projects committed conversation runtime batches onto the `desktop-session-attention`
//! [`HostEventBus`] channel so desktop notifications and attention badges fire on turn
//! completion, permission/question prompts, warnings, and errors.

use std::sync::Arc;

use agents::conversation::ConversationEvent;
use api_types::bot_v2::BotInteractionOriginKind;
use conversations::{
    RecordedConversationBatch,
    commit_reminder::{LOCAL_USER_ORIGIN, USER_ORIGIN},
};
use db::models::{conversation::ConversationRecord, workspace::Workspace};
use serde::Serialize;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::{
    HostEventBus, bot_mcp_tools::BotMcpCallerRole, product_mcp::global_bot_session_tokens,
};

pub const DESKTOP_SESSION_ATTENTION_CHANNEL: &str = "desktop-session-attention";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopAttentionKind {
    Permission,
    Question,
    Notice,
    Warning,
    Error,
    Completed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopAttentionTargetKind {
    Session,
    Bot,
    Group,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSessionAttention {
    pub project_id: String,
    pub workspace_id: String,
    pub session_id: String,
    pub turn_id: Option<Uuid>,
    pub kind: DesktopAttentionKind,
    pub title: Option<String>,
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_kind: Option<DesktopAttentionTargetKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub always_notify: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingDesktopAttention {
    conversation_id: Uuid,
    turn_id: Option<Uuid>,
    kind: DesktopAttentionKind,
    title: Option<String>,
    message: Option<String>,
}

pub fn dispatch_recorded_batch(
    pool: SqlitePool,
    events: Arc<HostEventBus>,
    batch: RecordedConversationBatch,
) {
    let items = collect_desktop_attention(batch);
    if items.is_empty() {
        return;
    }

    tokio::spawn(async move {
        emit_pending_items(&pool, &events, items).await;
    });
}

fn collect_desktop_attention(batch: RecordedConversationBatch) -> Vec<PendingDesktopAttention> {
    let mut items = Vec::new();

    for event in batch.events {
        if let Some((kind, title, message)) = attention_from_event(&event.event) {
            items.push(PendingDesktopAttention {
                conversation_id: event.conversation_id,
                turn_id: event.turn_id,
                kind,
                title,
                message,
            });
        }
    }

    for completion in batch.completions {
        if is_user_turn_origin(&completion.origin) {
            items.push(PendingDesktopAttention {
                conversation_id: completion.conversation_id,
                turn_id: Some(completion.turn_id),
                kind: DesktopAttentionKind::Completed,
                title: None,
                message: None,
            });
        }
    }

    items
}

fn is_user_turn_origin(origin: &str) -> bool {
    matches!(origin, LOCAL_USER_ORIGIN | USER_ORIGIN)
}

fn attention_from_event(
    event: &ConversationEvent,
) -> Option<(DesktopAttentionKind, Option<String>, Option<String>)> {
    match event {
        ConversationEvent::PermissionRequested { request } => Some((
            DesktopAttentionKind::Permission,
            Some(request.request.title.clone()),
            None,
        )),
        ConversationEvent::QuestionRequested { request } => Some((
            DesktopAttentionKind::Question,
            Some(request.prompt.clone()),
            None,
        )),
        ConversationEvent::TurnFailed { error } => Some((
            DesktopAttentionKind::Error,
            Some(error.message.clone()),
            None,
        )),
        ConversationEvent::TurnBlocked {
            reason:
                agents::conversation::TurnBlockedReason::Authentication { message }
                | agents::conversation::TurnBlockedReason::Other { message },
        } => Some((DesktopAttentionKind::Error, Some(message.clone()), None)),
        ConversationEvent::TurnBlocked { .. } => None,
        ConversationEvent::AgentBindingRecoveryFailed { reason } => {
            Some((DesktopAttentionKind::Error, Some(reason.clone()), None))
        }
        ConversationEvent::AgentBindingLoadFailed { reason } => match reason {
            agents::conversation::SessionLoadFailureReason::AuthenticationRequired { message } => {
                Some((DesktopAttentionKind::Error, Some(message.clone()), None))
            }
            agents::conversation::SessionLoadFailureReason::Other { message } => {
                Some((DesktopAttentionKind::Warning, Some(message.clone()), None))
            }
            agents::conversation::SessionLoadFailureReason::ResourceNotFound
            | agents::conversation::SessionLoadFailureReason::Unsupported
            | agents::conversation::SessionLoadFailureReason::SessionArchived { .. }
            | agents::conversation::SessionLoadFailureReason::SessionBusy
            | agents::conversation::SessionLoadFailureReason::SessionUnavailable => {
                Some((DesktopAttentionKind::Warning, None, None))
            }
        },
        ConversationEvent::RawDiagnosticRecorded { label, payload } => {
            diagnostic_attention(label, payload.as_ref())
        }
        _ => None,
    }
}

fn diagnostic_attention(
    label: &str,
    payload: Option<&serde_json::Value>,
) -> Option<(DesktopAttentionKind, Option<String>, Option<String>)> {
    let kind = payload
        .and_then(|value| value.get("kind"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or(label);
    match kind {
        "session_config_override_skipped" => Some((
            DesktopAttentionKind::Warning,
            Some(utils::ui_text!(
                "Session settings not applied",
                "会话配置未应用"
            )),
            None,
        )),
        _ => None,
    }
}

async fn emit_pending_items(
    pool: &SqlitePool,
    events: &HostEventBus,
    items: Vec<PendingDesktopAttention>,
) {
    for item in items {
        if let Err(error) = emit_desktop_session_attention(pool, events, &item).await {
            tracing::warn!(
                conversation_id = %item.conversation_id,
                turn_id = ?item.turn_id,
                kind = ?item.kind,
                %error,
                "failed to emit desktop session attention"
            );
        }
    }
}

async fn emit_desktop_session_attention(
    pool: &SqlitePool,
    events: &HostEventBus,
    item: &PendingDesktopAttention,
) -> Result<(), anyhow::Error> {
    let mut target_kind = None;
    let mut bot_id = None;
    let mut group_id = None;

    if let Some(claims) = global_bot_session_tokens().lookup_conversation(item.conversation_id) {
        // Bot Workers are supervised by their Coordinator; suppress passive worker toasts.
        if claims.role == BotMcpCallerRole::Worker {
            return Ok(());
        }
        // Bot Coordinator & GroupSpace conversations use active `dimo bot notify` instead of
        // passive per-turn completion notifications.
        if item.kind == DesktopAttentionKind::Completed {
            return Ok(());
        }
        bot_id = Some(claims.bot_id.clone());
        match claims.origin.as_ref() {
            Some(origin) if origin.kind == BotInteractionOriginKind::GroupChat => {
                target_kind = Some(DesktopAttentionTargetKind::Group);
                group_id = origin.group_id.clone();
            }
            _ => {
                target_kind = Some(DesktopAttentionTargetKind::Bot);
            }
        }
    }

    let conversation = ConversationRecord::find_by_id(pool, item.conversation_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Conversation {} not found", item.conversation_id))?;
    let workspace = Workspace::find_by_id(pool, conversation.workspace_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Workspace {} not found", conversation.workspace_id))?;
    let payload = DesktopSessionAttention {
        project_id: workspace.project_id.to_string(),
        workspace_id: workspace.id.to_string(),
        session_id: item.conversation_id.to_string(),
        turn_id: item.turn_id,
        kind: item.kind,
        title: item.title.clone(),
        message: item.message.clone(),
        target_kind,
        bot_id,
        bot_name: None,
        group_id,
        group_name: None,
        always_notify: None,
    };
    events.emit(DESKTOP_SESSION_ATTENTION_CHANNEL, &payload);
    Ok(())
}

#[cfg(test)]
mod tests {
    use agents::{
        AgentPermissionId, AgentPermissionRequest, AgentSessionId,
        conversation::{ConversationError, ConversationEvent, ConversationPermissionRequest},
    };
    use conversations::{RecordedConversationBatch, RecordedConversationCompletion};
    use sqlx::SqlitePool;
    use uuid::Uuid;

    use super::*;

    #[test]
    fn user_turn_origins_allow_local_and_standard_user_only() {
        assert!(is_user_turn_origin("local_user"));
        assert!(is_user_turn_origin("user"));
        assert!(!is_user_turn_origin("commit_reminder"));
        assert!(!is_user_turn_origin("automation"));
        assert!(!is_user_turn_origin("restart_continuation"));
        assert!(!is_user_turn_origin("workspace_switch"));
        assert!(!is_user_turn_origin("bot_dm"));
        assert!(!is_user_turn_origin("bot_group"));
        assert!(!is_user_turn_origin("bot_worker"));
    }

    #[test]
    fn attention_from_event_maps_permission_error_and_warning() {
        let permission = ConversationEvent::PermissionRequested {
            request: ConversationPermissionRequest {
                permission_id: "p1".into(),
                request: AgentPermissionRequest {
                    id: AgentPermissionId::new(),
                    session_id: AgentSessionId::new(),
                    revision: 0,
                    title: "Edit file".into(),
                    details: None,
                    options: Vec::new(),
                },
            },
        };
        let (kind, title, _) = attention_from_event(&permission).expect("permission");
        assert_eq!(kind, DesktopAttentionKind::Permission);
        assert_eq!(title.as_deref(), Some("Edit file"));

        let failed = ConversationEvent::TurnFailed {
            error: ConversationError::new("boom", None, None),
        };
        assert_eq!(
            attention_from_event(&failed).map(|(kind, _, _)| kind),
            Some(DesktopAttentionKind::Error)
        );

        let skipped = ConversationEvent::RawDiagnosticRecorded {
            label: "diagnostic".into(),
            payload: Some(serde_json::json!({ "kind": "session_config_override_skipped" })),
        };
        assert_eq!(
            attention_from_event(&skipped).map(|(kind, _, _)| kind),
            Some(DesktopAttentionKind::Warning)
        );

        let ack = ConversationEvent::RawDiagnosticRecorded {
            label: "diagnostic".into(),
            payload: Some(serde_json::json!({ "kind": "user_message_acknowledged" })),
        };
        assert_eq!(attention_from_event(&ack), None);

        assert_eq!(
            attention_from_event(&ConversationEvent::TurnCompleted { stop_reason: None }),
            None
        );
    }

    #[tokio::test]
    async fn completed_user_turn_emits_desktop_session_attention_on_host_bus() {
        let pool = SqlitePool::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        sqlx::migrate!("../db/migrations")
            .run(&pool)
            .await
            .expect("run migrations");

        let project_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let workspace_id = Uuid::new_v4();
        let conversation_id = Uuid::new_v4();
        let turn_id = Uuid::new_v4();

        sqlx::query("INSERT INTO projects (id, name) VALUES (?1, 'Test Project')")
            .bind(project_id)
            .execute(&pool)
            .await
            .expect("insert project");
        sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?1, ?2, 'Test Task')")
            .bind(task_id)
            .bind(project_id)
            .execute(&pool)
            .await
            .expect("insert task");
        sqlx::query(
            "INSERT INTO workspaces (id, task_id, project_id, branch, name) VALUES (?1, ?2, ?3, 'main', 'Main')",
        )
        .bind(workspace_id)
        .bind(task_id)
        .bind(project_id)
        .execute(&pool)
        .await
        .expect("insert workspace");
        sqlx::query("INSERT INTO sessions (id, workspace_id) VALUES (?1, ?2)")
            .bind(conversation_id)
            .bind(workspace_id)
            .execute(&pool)
            .await
            .expect("insert session");

        let bus = Arc::new(HostEventBus::new());
        let mut rx = bus.subscribe();

        let batch = RecordedConversationBatch {
            events: Vec::new(),
            completions: vec![
                RecordedConversationCompletion {
                    conversation_id,
                    turn_id,
                    origin: LOCAL_USER_ORIGIN.to_string(),
                },
                RecordedConversationCompletion {
                    conversation_id,
                    turn_id: Uuid::new_v4(),
                    origin: "commit_reminder".to_string(),
                },
            ],
        };

        let items = collect_desktop_attention(batch);
        assert_eq!(items.len(), 1);
        emit_pending_items(&pool, &bus, items).await;

        let event = rx.try_recv().expect("desktop-session-attention event");
        assert_eq!(event.channel, DESKTOP_SESSION_ATTENTION_CHANNEL);
        assert_eq!(event.payload["projectId"], project_id.to_string());
        assert_eq!(event.payload["workspaceId"], workspace_id.to_string());
        assert_eq!(event.payload["sessionId"], conversation_id.to_string());
        assert_eq!(event.payload["turnId"], turn_id.to_string());
        assert_eq!(event.payload["kind"], "completed");
        assert!(rx.try_recv().is_err(), "commit_reminder must not emit");
    }
}
