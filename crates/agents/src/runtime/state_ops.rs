use std::collections::{HashMap, HashSet, VecDeque};

use chrono::Utc;
use tokio::sync::RwLock;

use super::types::{MAX_SETTLED_CONNECTIONS, MAX_SETTLED_PROMPTS, RuntimeState};
use crate::{
    AgentConnectionId, AgentConnectionManager, AgentContentBlock, AgentError, AgentEvent,
    AgentEventEnvelope, AgentPermissionId, AgentPermissionRequest, AgentPromptId,
    AgentPromptStatus, AgentSessionId, AgentSessionStatus, state::AgentConnectionStatus,
};

pub(super) fn active_permissions_from_events(
    events: &VecDeque<AgentEventEnvelope>,
) -> Vec<AgentPermissionRequest> {
    let mut pending = HashMap::<AgentPermissionId, AgentPermissionRequest>::new();

    for envelope in events {
        match &envelope.event {
            AgentEvent::PermissionRequested { request } => {
                pending.insert(request.id, request.clone());
            }
            AgentEvent::PermissionResponded { permission_id, .. } => {
                pending.remove(permission_id);
            }
            _ => {}
        }
    }

    pending.into_values().collect()
}

pub(super) fn fail_prompt_locked(
    state: &mut RuntimeState,
    session_id: AgentSessionId,
    prompt_id: AgentPromptId,
    message: String,
) {
    if state.prompts.get(&prompt_id).is_some_and(|prompt| {
        matches!(
            prompt.status,
            AgentPromptStatus::Completed { .. } | AgentPromptStatus::Failed { .. }
        )
    }) {
        return;
    }
    let now = Utc::now();
    if let Some(prompt) = state.prompts.get_mut(&prompt_id) {
        prompt.status = AgentPromptStatus::Failed {
            message: message.clone(),
        };
        prompt.updated_at = now;
    }
    if let Some(session) = state.sessions.get_mut(&session_id) {
        let _ = session.queue.complete(prompt_id);
        session.snapshot.active_prompt_id = session.queue.active();
        session.snapshot.queued_prompt_ids = session.queue.queued();
        session.snapshot.status = if session.snapshot.active_prompt_id.is_some() {
            AgentSessionStatus::Running
        } else {
            AgentSessionStatus::Ready
        };
        session.snapshot.updated_at = now;

        if let Some(next_prompt_id) = session.snapshot.active_prompt_id
            && let Some(next_prompt) = state.prompts.get_mut(&next_prompt_id)
        {
            next_prompt.status = AgentPromptStatus::Running;
            next_prompt.updated_at = now;
        }
    }

    state.prompt_blocks.remove(&prompt_id);
    state.prompt_display_blocks.remove(&prompt_id);
    state.prompt_options.remove(&prompt_id);
    state.request_activity.remove(&prompt_id);
    state.background_compactions.remove(&prompt_id);
}

pub(super) fn fail_connection_sessions_locked(
    state: &mut RuntimeState,
    connection_id: AgentConnectionId,
    message: String,
) {
    let now = Utc::now();
    let session_ids = state
        .sessions
        .iter()
        .filter_map(|(session_id, session)| {
            (session.snapshot.connection_id == connection_id).then_some(*session_id)
        })
        .collect::<Vec<_>>();

    for session_id in session_ids {
        if let Some(session) = state.sessions.get_mut(&session_id) {
            let mut affected_prompt_ids = Vec::new();
            if let Some(active) = session.queue.active() {
                affected_prompt_ids.push(active);
            }
            affected_prompt_ids.extend(session.queue.queued());

            while let Some(active) = session.queue.active() {
                let _ = session.queue.complete(active);
            }

            session.snapshot.active_prompt_id = None;
            session.snapshot.queued_prompt_ids.clear();
            session.snapshot.status = AgentSessionStatus::Failed;
            session.snapshot.updated_at = now;

            for prompt_id in affected_prompt_ids {
                if let Some(prompt) = state.prompts.get_mut(&prompt_id) {
                    prompt.status = AgentPromptStatus::Failed {
                        message: message.clone(),
                    };
                    prompt.updated_at = now;
                }
                state.prompt_blocks.remove(&prompt_id);
                state.prompt_display_blocks.remove(&prompt_id);
                state.prompt_options.remove(&prompt_id);
                state.request_activity.remove(&prompt_id);
                state.background_compactions.remove(&prompt_id);
            }
        }
    }
}

pub(super) fn prune_settled_history_locked(state: &mut RuntimeState) -> Vec<AgentSessionId> {
    if state.prompts.len() > MAX_SETTLED_PROMPTS {
        let mut pinned_prompts = HashSet::new();
        for session in state.sessions.values() {
            if let Some(active) = session.queue.active() {
                pinned_prompts.insert(active);
            }
            pinned_prompts.extend(session.queue.queued());
        }
        let mut settled: Vec<(AgentPromptId, chrono::DateTime<Utc>)> = state
            .prompts
            .iter()
            .filter_map(|(pid, prompt)| {
                let is_settled = matches!(
                    prompt.status,
                    AgentPromptStatus::Completed { .. } | AgentPromptStatus::Failed { .. }
                );
                (is_settled && !pinned_prompts.contains(pid)).then_some((*pid, prompt.updated_at))
            })
            .collect();
        if settled.len() > MAX_SETTLED_PROMPTS {
            settled.sort_by_key(|(_, updated_at)| *updated_at);
            let excess = settled.len() - MAX_SETTLED_PROMPTS;
            for (pid, _) in settled.into_iter().take(excess) {
                state.prompts.remove(&pid);
                state.prompt_blocks.remove(&pid);
                state.prompt_display_blocks.remove(&pid);
                state.prompt_options.remove(&pid);
                state.request_activity.remove(&pid);
            }
        }
    }

    let mut evicted_sessions = Vec::new();
    if state.connections.len() > MAX_SETTLED_CONNECTIONS {
        let mut busy_connections = HashSet::new();
        for session in state.sessions.values() {
            if session.queue.active().is_some() || !session.queue.queued().is_empty() {
                busy_connections.insert(session.snapshot.connection_id);
            }
        }
        let mut settled: Vec<(AgentConnectionId, chrono::DateTime<Utc>)> = state
            .connections
            .iter()
            .filter_map(|(cid, conn)| {
                let is_settled = matches!(
                    conn.snapshot.status,
                    AgentConnectionStatus::Disconnected | AgentConnectionStatus::Failed
                );
                (is_settled && !busy_connections.contains(cid))
                    .then_some((*cid, conn.snapshot.updated_at))
            })
            .collect();
        if settled.len() > MAX_SETTLED_CONNECTIONS {
            settled.sort_by_key(|(_, updated_at)| *updated_at);
            let excess = settled.len() - MAX_SETTLED_CONNECTIONS;
            let evicted_cids: HashSet<AgentConnectionId> = settled
                .into_iter()
                .take(excess)
                .map(|(cid, _)| cid)
                .collect();
            for cid in &evicted_cids {
                state.connections.remove(cid);
            }
            state
                .pending_session_connections
                .retain(|_, cid| !evicted_cids.contains(cid));
            evicted_sessions = state
                .sessions
                .iter()
                .filter_map(|(sid, session)| {
                    evicted_cids
                        .contains(&session.snapshot.connection_id)
                        .then_some(*sid)
                })
                .collect();
            for sid in &evicted_sessions {
                state.sessions.remove(sid);
            }
        }
    }
    evicted_sessions
}

pub(super) fn preview_text(text: &str) -> String {
    const MAX_PREVIEW_CHARS: usize = 240;
    let trimmed = text.trim();
    let mut preview = trimmed.chars().take(MAX_PREVIEW_CHARS).collect::<String>();
    if trimmed.chars().count() > MAX_PREVIEW_CHARS {
        preview.push_str("...");
    }
    preview
}

pub(super) fn preview_text_from_blocks(blocks: &[AgentContentBlock]) -> String {
    let text = blocks
        .iter()
        .find_map(|block| match block {
            AgentContentBlock::Text { text } if !text.trim().is_empty() => Some(text.as_str()),
            _ => None,
        })
        .unwrap_or_else(|| {
            if blocks
                .iter()
                .any(|block| matches!(block, AgentContentBlock::Image { .. }))
            {
                "[image]"
            } else {
                ""
            }
        });

    preview_text(text)
}

pub(super) fn session_has_cancelling_prompt(
    state: &RuntimeState,
    session_id: AgentSessionId,
) -> bool {
    state.prompts.values().any(|prompt| {
        prompt.session_id == session_id && matches!(prompt.status, AgentPromptStatus::Cancelling)
    })
}

pub(super) fn is_connection_loss_during_session_preparation(error: &AgentError) -> bool {
    matches!(
        error,
        AgentError::ConnectionNotFound(_) | AgentError::AcpSessionNotBound
    ) || error.is_connection_death()
        || matches!(
            error,
            AgentError::Runtime(message)
                if message.contains("agent connection closed before")
                    || message.contains("ACP session preparation timed out")
        )
}

pub(super) fn is_transient_session_prep_error(error: &AgentError) -> bool {
    if matches!(
        error,
        AgentError::NotInstalled(_)
            | AgentError::AuthenticationRequired(_)
            | AgentError::UnsupportedAgent(_)
            | AgentError::UnsupportedPlatform { .. }
            | AgentError::InvalidDistribution(_)
            | AgentError::PiProjectTrustRequired(_)
    ) {
        return false;
    }
    if is_connection_loss_during_session_preparation(error)
        || matches!(
            error,
            AgentError::SessionLoadFailed(crate::SessionLoadFailureReason::SessionBusy)
        )
    {
        return true;
    }
    let AgentError::Runtime(message) = error else {
        return false;
    };
    if message.contains("agent connection disconnected before it became ready")
        || message.contains("agent connection discarded before it became ready")
    {
        return false;
    }
    let lower = message.to_ascii_lowercase();
    lower.contains("acp handshake timed out")
        || lower.contains("agent connection failed before it became ready")
        || lower.contains("broken pipe")
        || lower.contains("unexpected eof")
        || lower.contains("connection reset")
        || message.contains(crate::manager::ANTIGRAVITY_NO_MODELS_ERROR)
}

/// Host-invented ACP ids that must never be persisted or resumed.
pub fn is_placeholder_acp_session_id(acp_session_id: &str) -> bool {
    let id = acp_session_id.trim();
    id.is_empty()
        || id.starts_with("dimo-new-session-")
        || id.starts_with("vibex-new-session-")
        || id.starts_with("prepared-")
        || id.starts_with("pending-")
        || id.starts_with("claude-native-")
        || id.starts_with("codex-native-")
        || id.starts_with("muse-native-")
}

/// True when `acp_session_id` is an agent-assigned thread id that can be
/// resumed or loaded. Empty and host placeholders are not restorable.
pub fn is_restorable_acp_session_id(acp_session_id: &str) -> bool {
    !is_placeholder_acp_session_id(acp_session_id)
}

/// True when `acp_session_id` represents an active live binding on a connected
/// runner, including a `prepared-*` native session awaiting its Turn 1 upstream ID.
pub(crate) fn is_live_bound_session_id(acp_session_id: &str) -> bool {
    is_restorable_acp_session_id(acp_session_id) || acp_session_id.trim().starts_with("prepared-")
}

/// Events the workbench hydrate actually folds into UI state.
///
/// Message chunks, tool calls, plans, terminal output, and raw ACP diagnostics
/// are transcript. The conversation row stream is what the timeline renders.
pub(super) fn workbench_snapshot_keeps(event: &AgentEvent) -> bool {
    !matches!(
        event,
        AgentEvent::MessageChunk { .. }
            | AgentEvent::ThoughtChunk { .. }
            | AgentEvent::ToolCall { .. }
            | AgentEvent::ToolCallUpdate { .. }
            | AgentEvent::Plan { .. }
            | AgentEvent::Usage { .. }
            | AgentEvent::TerminalCreated { .. }
            | AgentEvent::TerminalOutput { .. }
            | AgentEvent::Error { .. }
            | AgentEvent::RawAcpDiagnostic { .. }
    )
}

pub(super) fn workbench_snapshot_events(
    events: &std::collections::VecDeque<AgentEventEnvelope>,
) -> Vec<AgentEventEnvelope> {
    events
        .iter()
        .filter(|envelope| workbench_snapshot_keeps(&envelope.event))
        .cloned()
        .collect()
}

pub(super) async fn touch_session_ids(
    state: &RwLock<RuntimeState>,
    manager: &AgentConnectionManager,
    session_ids: impl IntoIterator<Item = AgentSessionId>,
) {
    for session_id in session_ids {
        let connection_id = {
            let state = state.read().await;
            state
                .sessions
                .get(&session_id)
                .map(|session| session.snapshot.connection_id)
        };
        if let Some(connection_id) = connection_id {
            let _ = manager.touch(connection_id).await;
        }
    }
}
