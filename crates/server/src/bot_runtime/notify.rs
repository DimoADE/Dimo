//! Active desktop notification dispatch for Bot Coordinators & GroupSpaces (`bot_v2.notify`).

use api_types::bot_v2::BotInteractionOriginKind;
use db::models::{conversation::ConversationRecord, workspace::Workspace};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::*;
use crate::{
    composition::desktop_attention::{
        DESKTOP_SESSION_ATTENTION_CHANNEL, DesktopAttentionKind, DesktopAttentionTargetKind,
        DesktopSessionAttention,
    },
    host::events::HostEventBus,
    product_mcp::global_bot_session_tokens,
};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotNotificationRequest {
    #[serde(default, alias = "bot_id")]
    pub bot_id: Option<String>,
    #[serde(default, alias = "group_id")]
    pub group_id: Option<String>,
    #[serde(default, alias = "conversation_id")]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(alias = "body", alias = "text")]
    pub message: String,
    #[serde(default, alias = "kind")]
    pub level: Option<String>,
    #[serde(default, alias = "respect_focus")]
    pub respect_focus: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotNotificationResult {
    pub delivered: bool,
    pub target_kind: DesktopAttentionTargetKind,
    pub bot_id: String,
    pub bot_name: String,
    pub group_id: Option<String>,
    pub group_name: Option<String>,
    pub title: String,
    pub message: String,
    pub level: String,
}

fn parse_notification_level(
    raw: Option<&str>,
) -> Result<(&'static str, DesktopAttentionKind), BotError> {
    let normalized = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("info");
    match normalized.to_ascii_lowercase().as_str() {
        "info" | "notice" => Ok(("info", DesktopAttentionKind::Notice)),
        "success" | "completed" | "done" => Ok(("success", DesktopAttentionKind::Completed)),
        "warning" | "warn" => Ok(("warning", DesktopAttentionKind::Warning)),
        "error" | "danger" | "failed" => Ok(("error", DesktopAttentionKind::Error)),
        other => Err(BotError::InvalidInput(format!(
            "unsupported notification level `{other}` (expected: info, success, warning, error)"
        ))),
    }
}

impl BotRuntime {
    /// Emits an explicit desktop notification requested by a Bot Coordinator (or CLI caller).
    ///
    /// Automatically infers `bot_id` and `group_id` from the caller's registered
    /// `conversation_id` when running inside a Bot DM or GroupSpace room, resolves human-readable
    /// Bot/Group names, and publishes onto `desktop-session-attention`.
    pub async fn send_bot_notification(
        &self,
        events: &HostEventBus,
        request: BotNotificationRequest,
    ) -> BotResult<BotNotificationResult> {
        let message = request.message.trim().to_string();
        if message.is_empty() {
            return Err(BotError::InvalidInput(
                "notification `message` must not be empty".to_string(),
            ));
        }
        let (level_label, kind) = parse_notification_level(request.level.as_deref())?;

        let conv_uuid = request
            .conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| Uuid::parse_str(s).ok());
        let claims = conv_uuid.and_then(|cid| global_bot_session_tokens().lookup_conversation(cid));

        let bot_id = request
            .bot_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| claims.as_ref().map(|c| c.bot_id.clone()))
            .ok_or_else(|| {
                BotError::InvalidInput(
                    "missing `botId` (pass `--bot <bot_id>` or run inside a Bot session)"
                        .to_string(),
                )
            })?;

        let inferred_group_id = claims.as_ref().and_then(|c| {
            c.origin
                .as_ref()
                .filter(|origin| origin.kind == BotInteractionOriginKind::GroupChat)
                .and_then(|origin| origin.group_id.clone())
        });
        let group_id = request
            .group_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(inferred_group_id);

        let bot = self.homes.get_bot(&bot_id).await?;
        let group_name = if let Some(ref gid) = group_id {
            match self.groups.get_group(gid).await {
                Ok(detail) => Some(detail.group.name),
                Err(_) => None,
            }
        } else {
            None
        };

        let target_kind = if group_id.is_some() {
            DesktopAttentionTargetKind::Group
        } else {
            DesktopAttentionTargetKind::Bot
        };

        let default_title = match (&target_kind, &group_name) {
            (DesktopAttentionTargetKind::Group, Some(gname)) => {
                format!("{gname} · {}", bot.name)
            }
            _ => bot.name.clone(),
        };
        let title = request
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or(default_title);

        let (project_id, workspace_id, session_id) = if let Some(cid) = conv_uuid {
            let ws = match ConversationRecord::find_by_id(&self.read_pool, cid)
                .await
                .ok()
                .flatten()
            {
                Some(conv) => Workspace::find_by_id(&self.read_pool, conv.workspace_id)
                    .await
                    .ok()
                    .flatten(),
                None => None,
            };
            match ws {
                Some(workspace) => (
                    workspace.project_id.to_string(),
                    workspace.id.to_string(),
                    cid.to_string(),
                ),
                None => (String::new(), String::new(), cid.to_string()),
            }
        } else {
            (String::new(), String::new(), String::new())
        };

        let payload = DesktopSessionAttention {
            project_id,
            workspace_id,
            session_id,
            turn_id: None,
            kind,
            title: Some(title.clone()),
            message: Some(message.clone()),
            target_kind: Some(target_kind),
            bot_id: Some(bot.id.clone()),
            bot_name: Some(bot.name.clone()),
            group_id: group_id.clone(),
            group_name: group_name.clone(),
            always_notify: Some(!request.respect_focus.unwrap_or(false)),
        };
        events.emit(DESKTOP_SESSION_ATTENTION_CHANNEL, &payload);

        Ok(BotNotificationResult {
            delivered: true,
            target_kind,
            bot_id: bot.id,
            bot_name: bot.name,
            group_id,
            group_name,
            title,
            message,
            level: level_label.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_notification_level_maps_known_levels_and_rejects_unknown() {
        assert_eq!(
            parse_notification_level(None).unwrap(),
            ("info", DesktopAttentionKind::Notice)
        );
        assert_eq!(
            parse_notification_level(Some("success")).unwrap(),
            ("success", DesktopAttentionKind::Completed)
        );
        assert_eq!(
            parse_notification_level(Some("warning")).unwrap(),
            ("warning", DesktopAttentionKind::Warning)
        );
        assert_eq!(
            parse_notification_level(Some("error")).unwrap(),
            ("error", DesktopAttentionKind::Error)
        );
        assert!(parse_notification_level(Some("loud")).is_err());
    }
}
