//! Multi-account rate-limit auto-failover for Codex & Claude Code conversations.

use agents::rate_limit_recovery::{
    DEFAULT_CONTINUATION_PROMPT, LOCAL_ACCOUNT_INSTANCE_ID, UsageLimitRecovery,
    canonical_cooldown_agent_id, canonical_cooldown_instance_id,
};
use chrono::{Duration, Utc};
use db::models::{
    provider_instance::ProviderInstanceRecord,
    session::{Session, normalize_provider_instance_id},
};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::host::{
    events::HostEventBus,
    rewind_and_recovery::{RateLimitPatchDecision, classify_rate_limit_patch},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AccountFailoverOutcome {
    pub agent_id: String,
    pub from_instance_id: String,
    pub to_instance_id: String,
    pub to_instance_name: String,
    pub continuation_prompt: String,
}

const DEFAULT_FAILOVER_COOLDOWN_MINUTES: i64 = 15;

/// Records a rate-limit cooldown for the conversation's active account and, when
/// auto-failover is enabled for Codex or Claude and a healthy sibling account exists,
/// switches the session to that account and emits an `account_failover` event so the
/// caller can resume immediately without waiting for the rate-limit window to reset.
pub(crate) async fn attempt_rate_limit_account_failover(
    pool: &SqlitePool,
    recovery: &UsageLimitRecovery,
    events: &HostEventBus,
    conversation_id: Uuid,
    engine_id: &str,
    patch: &Value,
) -> Option<AccountFailoverOutcome> {
    let (decision, rate_limits) = classify_rate_limit_patch(patch)?;
    let canonical_agent = canonical_cooldown_agent_id(engine_id);
    if !matches!(canonical_agent.as_str(), "codex" | "claude_code") {
        return None;
    }

    let session = Session::find_by_id(pool, conversation_id).await.ok()??;
    let current_instance = canonical_cooldown_instance_id(session.provider_instance_id.as_deref());

    match decision {
        RateLimitPatchDecision::Cleared => {
            recovery.clear_account_rate_limit(&canonical_agent, Some(&current_instance));
            return None;
        }
        RateLimitPatchDecision::RateLimited => {}
    }

    let reset_at = UsageLimitRecovery::parse_reset_at(&canonical_agent, rate_limits)
        .unwrap_or_else(|| Utc::now() + Duration::minutes(DEFAULT_FAILOVER_COOLDOWN_MINUTES));
    recovery.mark_account_rate_limited(&canonical_agent, Some(&current_instance), reset_at);

    if !recovery.is_auto_failover_enabled() {
        return None;
    }

    let custom_instances = ProviderInstanceRecord::list_by_agent(pool, &canonical_agent)
        .await
        .ok()?;
    if custom_instances.is_empty() {
        return None;
    }

    let mut candidates = Vec::with_capacity(custom_instances.len() + 1);
    candidates.push(LOCAL_ACCOUNT_INSTANCE_ID.to_string());
    for record in &custom_instances {
        if !record
            .instance_id
            .eq_ignore_ascii_case(LOCAL_ACCOUNT_INSTANCE_ID)
        {
            candidates.push(record.instance_id.clone());
        }
    }

    let next_instance = recovery.select_failover_instance(
        &canonical_agent,
        Some(&current_instance),
        &candidates,
    )?;
    let next_storage = normalize_provider_instance_id(Some(&next_instance));
    if let Err(err) =
        Session::update_provider_instance_id(pool, conversation_id, next_storage.as_deref()).await
    {
        tracing::warn!(
            %conversation_id,
            agent_id = %canonical_agent,
            %next_instance,
            %err,
            "failed to persist failover provider_instance_id on session"
        );
        return None;
    }

    let to_instance_name = if next_instance == LOCAL_ACCOUNT_INSTANCE_ID {
        "Local".to_string()
    } else {
        custom_instances
            .iter()
            .find(|r| r.instance_id == next_instance)
            .map(|r| r.display_name.clone())
            .unwrap_or_else(|| next_instance.clone())
    };

    recovery.cancel_wait(conversation_id);
    let continuation_prompt = DEFAULT_CONTINUATION_PROMPT.to_string();
    events.emit(
        format!("conversation-rate-limit:{conversation_id}"),
        json!({
            "conversationId": conversation_id,
            "kind": "account_failover",
            "agentId": canonical_agent,
            "fromInstanceId": current_instance,
            "toInstanceId": next_instance,
            "toInstanceName": to_instance_name,
            "resetAt": reset_at.to_rfc3339(),
            "continuationPrompt": continuation_prompt,
        }),
    );

    Some(AccountFailoverOutcome {
        agent_id: canonical_agent,
        from_instance_id: current_instance,
        to_instance_id: next_instance,
        to_instance_name,
        continuation_prompt,
    })
}
