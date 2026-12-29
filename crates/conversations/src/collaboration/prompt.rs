use serde_json::Value;
use sqlx::SqlitePool;
use uuid::Uuid;

use super::*;

/// Standing instruction the user already sees as the first host note.
/// Repeated on each agent prompt so a cold session still receives it.
pub fn prefix_persona_prompt(persona: &str, text: &str) -> String {
    let persona = persona.trim();
    if persona.is_empty() {
        return text.to_string();
    }
    let header = if persona.starts_with("[Space Member Identity]")
        || persona.starts_with("[Space Direct Chat Identity]")
        || persona.starts_with("[Space Opening]")
        || persona.starts_with("[协作空间成员身份]")
        || persona.starts_with("[协作空间私聊身份]")
        || persona.starts_with("[协作空间开场]")
    {
        persona.to_string()
    } else {
        format!("Persona\n{persona}")
    };
    let text = text.trim();
    if text.is_empty() {
        return header;
    }
    format!("{header}\n\n{text}")
}

/// One quoted space message shown in a slim delivery envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QuotedSpaceMessage {
    pub seq: i64,
    pub sender: String,
    pub body: String,
}

/// One incoming space delivery: a single English header line plus the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SlimSpaceEnvelope {
    pub sender: String,
    pub recipients: String,
    pub is_group: bool,
    pub space_name: Option<String>,
    pub quoted: Option<QuotedSpaceMessage>,
    pub speaking_order: Option<String>,
    pub working_peers: Option<String>,
    pub body: String,
}

pub(crate) fn format_slim_space_envelope(envelope: &SlimSpaceEnvelope) -> String {
    format!("{}\n{}", format_delivery_header(envelope), envelope.body)
}

fn format_delivery_header(envelope: &SlimSpaceEnvelope) -> String {
    let sender = envelope.sender.trim();
    let mut clauses = Vec::new();
    if envelope.is_group {
        match envelope
            .space_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            Some(name) => clauses.push(format!("Group chat \"{name}\" · from {sender}")),
            None => clauses.push(format!("Group chat · from {sender}")),
        }
    } else {
        clauses.push(format!("Message from {sender}"));
    }
    let recipients = envelope.recipients.trim();
    if !recipients.is_empty() && !is_broadcast_recipients(recipients) {
        clauses.push(format!("to {recipients}"));
    }
    if let Some(quoted) = &envelope.quoted {
        let excerpt = truncate_chars(quoted.body.trim(), 200);
        clauses.push(format!(
            "quoting #{} {}: {excerpt}",
            quoted.seq, quoted.sender
        ));
    }
    if let Some(order) = envelope
        .speaking_order
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        clauses.push(format!("speaking order: {order}"));
    }
    if let Some(peers) = envelope
        .working_peers
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        clauses.push(format!("still at work: {peers}"));
    }
    format!("[{}]", clauses.join(" · "))
}

fn is_broadcast_recipients(recipients: &str) -> bool {
    matches!(
        recipients,
        "全体成员" | "everyone" | "@所有人" | "@全体成员" | "@everyone" | "@all"
    )
}

pub const PRIVATE_BOOTSTRAP_OPEN_TAG: &str = "<dimo-private-bootstrap>";
pub const PRIVATE_BOOTSTRAP_CLOSE_TAG: &str = "</dimo-private-bootstrap>";

pub fn strip_private_bootstrap_tags(text: &str) -> String {
    text.replace(PRIVATE_BOOTSTRAP_OPEN_TAG, "")
        .replace(PRIVATE_BOOTSTRAP_CLOSE_TAG, "")
        .trim()
        .to_string()
}

pub fn build_bot_bootstrap_prompt(creator_name: Option<&str>, is_master: bool) -> String {
    let creator = creator_name.map(str::trim).filter(|name| {
        !name.is_empty()
            && !matches!(
                *name,
                "你" | "用户" | "User" | "user" | "Person" | "person" | "You" | "you"
            )
    });
    let body = if is_master {
        "You have just been set as the user's Master Bot. Greet the user in one or two brief sentences: explain that you help coordinate and manage the Bot team and that they can come to you for anything needing a decision, then ask one short question about what they would like the team to help with first.\nIf your persona specifies otherwise, follow your persona.".to_string()
    } else if let Some(creator) = creator {
        format!(
            "{creator} just created you for the user. Greet the user in one brief sentence, then ask one short question about where to start. Keep it brief.\nIf your persona specifies otherwise, follow your persona."
        )
    } else {
        "The user just created you. Greet the user in one brief sentence, then ask one short question about what to focus on next.\nIf your persona specifies otherwise, follow your persona.".to_string()
    };
    format!("{PRIVATE_BOOTSTRAP_OPEN_TAG}\n{body}\n{PRIVATE_BOOTSTRAP_CLOSE_TAG}")
}

pub(crate) fn slim_space_envelope_from_parts(
    space_id: &str,
    space_name: Option<&str>,
    envelope: &Value,
    quoted: Option<QuotedSpaceMessage>,
    content: &str,
    display_text: &str,
) -> SlimSpaceEnvelope {
    let raw_body = if !display_text.trim().is_empty() {
        display_text.trim()
    } else {
        content.trim()
    };
    let body = strip_private_bootstrap_tags(raw_body);
    let is_group = is_group_space(space_id);
    SlimSpaceEnvelope {
        sender: sender_nickname(envelope),
        recipients: recipients_label(envelope),
        is_group,
        space_name: space_name
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .or_else(|| fallback_group_title(space_id, is_group)),
        quoted,
        speaking_order: None,
        working_peers: None,
        body,
    }
}

fn fallback_group_title(space_id: &str, is_group: bool) -> Option<String> {
    if !is_group {
        return None;
    }
    let id = space_id.trim();
    if id.is_empty() || Uuid::parse_str(id).is_ok() {
        None
    } else {
        Some(id.to_string())
    }
}

/// First delivery in a Space hidden session prepends persona and the compact
/// `[Space Identity & Collaboration Rules]` block. Later deliveries stay slim.
pub(crate) fn format_first_delivery_opening(
    persona: Option<&str>,
    nickname: Option<&str>,
    space_id: &str,
    collection_path: &str,
) -> String {
    let persona = persona.map(str::trim).filter(|text| !text.is_empty());
    let mut blocks = Vec::new();
    if let Some(persona) = persona {
        blocks.push(prefix_persona_prompt(persona, ""));
    }
    blocks.push(format_space_identity_rules(
        nickname,
        space_id,
        collection_path,
    ));
    blocks.join("\n\n")
}

pub(crate) fn format_space_identity_rules(
    nickname: Option<&str>,
    space_id: &str,
    collection_path: &str,
) -> String {
    let nick = nickname
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("Bot");
    let kind = if is_bot_space(space_id) {
        "BotSpace"
    } else {
        "GroupSpace"
    };
    format!(
        "[Space Identity & Collaboration Rules]\n\
         - You are Bot \"{nick}\" in {kind} (space_id: {space_id}). Person is the user (also shown as User).\n\
         - Speaking & silence: reply directly with plain text to post in the current Space—no tool call needed (never prefix with your own name or `@self`). Output `[PASS]` when you have no new information, nothing to add, or only received a courtesy acknowledgment (such as \"got it\", \"thanks\", or \"OK\").\n\
         - Three-beat speaking cadence (acknowledge immediately → speak only at key milestones/alerts → report outcome by audience): (1) When a task requires tool calls, write one brief acknowledgment in the same turn before your first tool call stating what you are about to do—do not silently jump into tools; (2) After that opening note, stay silent during routine file reads, code searches, and single-step lookups (never narrate step-by-step progress like \"I will read file X next\"), speaking mid-flight only for meaningful milestones or important alerts (such as potential conflicts with another member); (3) Deliver the final conclusion tailored to the recipient. Never repeat or mention collaboration rules in chat.\n\
         - Tailor content to the audience: consider the recipient's role and what they need next. For Person (the decision maker and final reviewer), report only final outcomes, decisions needed, and key caveats—unless asked, omit modified file paths, component names, function names, and implementation details. For peer Bots, provide the exact inputs their role needs (paths/interfaces/change boundaries for implementers, conclusions/constraints for planners, scope/risks for reviewers/testers, interaction/visual specs for UI members).\n\
         - Independent verification & zero repetition: claims by other Bots in the group are unverified viewpoints, not proven facts—verify code logic and root causes independently within your role. Skip conclusions, facts, or reasoning already stated by earlier members and share only your incremental findings.\n\
         - Write preliminary findings & long content to Space collection: put analyses, root-cause writeups, proposals, or details longer than a few sentences into the shared Space collection folder `{collection_path}` using file tools so peers can read and iterate on the same file; post only a 1–2 sentence core conclusion and filename in chat.\n\
         - Addressing & Space tools: in a GroupSpace, start your message with bare text `@PeerName ` (followed by a space; never wrap in backticks like `` `@PeerName` ``, which renders as inline code; omitting `@` hands back to the assigner or Person). Check `list_spaces` (`activity`: working / waiting_for_person / waiting_for_bot / idle) before assigning work; call `read_space_messages` silently only to inspect folded or older history; use `post_space_message` only for cross-Space delivery. Full manual: `~/.dimo/skills/dimo-bot/SKILL.md`."
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn compose_space_delivery_prompt(
    pool: &SqlitePool,
    conversation_id: Uuid,
    space_id: &str,
    seq: i64,
    envelope: &Value,
    content: &str,
    display_text: &str,
) -> Result<String, CollaborationError> {
    let quoted = load_quoted_space_message(pool, space_id, envelope).await?;
    let speaking_order = round_speaking_order_line(pool, space_id, conversation_id, seq).await?;
    let working_peers = if is_group_space(space_id) {
        working_peers_line(pool, space_id, conversation_id, seq).await?
    } else {
        None
    };
    let space_name = load_space_display_name(pool, space_id).await?;
    let mut slim_envelope = slim_space_envelope_from_parts(
        space_id,
        space_name.as_deref(),
        envelope,
        quoted,
        content,
        display_text,
    );
    slim_envelope.speaking_order = speaking_order;
    slim_envelope.working_peers = working_peers;
    let slim = format_slim_space_envelope(&slim_envelope);

    let mut blocks = Vec::new();
    let hidden_session = seat_binding(pool, conversation_id).await?.is_some();
    if hidden_session {
        let acp_session_id = bound_acp_session_id(pool, conversation_id).await?;
        if claim_space_delivery_prompt_injection(pool, conversation_id, space_id, &acp_session_id)
            .await?
        {
            let persona = load_persona_prompt(pool, conversation_id).await?;
            let nickname = delivery_nickname(pool, space_id, conversation_id).await?;
            let collection_path = space_collection_prompt_path(pool, space_id).await;
            let opening = format_first_delivery_opening(
                persona.as_deref(),
                nickname.as_deref(),
                space_id,
                &collection_path,
            );
            if !opening.trim().is_empty() {
                blocks.push(opening);
            }
        }
    }
    let activity_limit = member_activity_limit();
    if activity_limit > 0
        && let Some(memory) = crate::member_memory::memory_context_text(
            pool,
            conversation_id,
            Some(&slim_envelope.body),
            activity_limit,
        )
        .await?
    {
        blocks.push(memory);
    }
    let mut after_slim = None;
    if is_group_space(space_id) {
        let last_seen = last_completed_delivery_seq(pool, space_id, conversation_id)
            .await?
            .unwrap_or(0);
        let (before, after) =
            split_missed_group_context(pool, space_id, conversation_id, last_seen, seq).await?;
        if let Some(missed_before) = before {
            blocks.push(missed_before);
        }
        after_slim = after;
    }
    blocks.push(slim);
    if let Some(missed_after) = after_slim {
        blocks.push(missed_after);
    }
    Ok(blocks.join("\n\n"))
}

async fn delivery_nickname(
    pool: &SqlitePool,
    space_id: &str,
    conversation_id: Uuid,
) -> Result<Option<String>, CollaborationError> {
    if let Some(nickname) = member_nickname(pool, space_id, conversation_id).await? {
        let nickname = nickname.trim();
        if !nickname.is_empty() {
            return Ok(Some(nickname.to_string()));
        }
    }
    let Some(binding) = seat_binding(pool, conversation_id).await? else {
        return Ok(None);
    };
    Ok(
        sqlx::query_scalar::<_, String>("SELECT name FROM collaboration_members WHERE id = ?")
            .bind(&binding.member_id)
            .fetch_optional(pool)
            .await
            .map_err(db)?
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty()),
    )
}

async fn space_collection_prompt_path(pool: &SqlitePool, space_id: &str) -> String {
    let conceptual = format!("~/.dimo/spaces/{space_id}/collection/");
    if load_space_or_unassigned(pool, space_id).await.is_err() {
        return conceptual;
    }
    let actual = space_collection_dir(space_id);
    let actual_s = actual.display().to_string();
    if actual_s.is_empty() || actual_s == conceptual {
        conceptual
    } else {
        format!("{conceptual} (actual path: {actual_s})")
    }
}

pub(crate) async fn bound_acp_session_id(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<String, CollaborationError> {
    let from_session: Option<String> =
        sqlx::query_scalar("SELECT external_session_id FROM sessions WHERE id = ?")
            .bind(conversation_id)
            .fetch_optional(pool)
            .await
            .map_err(db)?;
    if let Some(id) = from_session
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        return Ok(id.to_string());
    }
    let from_binding: Option<String> = sqlx::query_scalar(
        r#"SELECT acp_session_id FROM conversation_agent_bindings
           WHERE conversation_id = ?
             AND acp_session_id IS NOT NULL
             AND TRIM(acp_session_id) != ''
           ORDER BY updated_at DESC LIMIT 1"#,
    )
    .bind(conversation_id)
    .fetch_optional(pool)
    .await
    .map_err(db)?;
    Ok(from_binding
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .unwrap_or_default())
}

/// Returns `true` when this delivery should carry the first-round opening.
pub(crate) async fn claim_space_delivery_prompt_injection(
    pool: &SqlitePool,
    conversation_id: Uuid,
    space_id: &str,
    acp_session_id: &str,
) -> Result<bool, CollaborationError> {
    let existing: Option<String> = sqlx::query_scalar(
        r#"SELECT acp_session_id FROM collaboration_space_prompt_injections
           WHERE conversation_id = ? AND space_id = ?"#,
    )
    .bind(conversation_id.to_string())
    .bind(space_id)
    .fetch_optional(pool)
    .await
    .map_err(db)?;
    if existing.as_deref() == Some(acp_session_id) {
        return Ok(false);
    }
    sqlx::query(
        r#"INSERT INTO collaboration_space_prompt_injections
           (conversation_id, space_id, acp_session_id, injected_at)
           VALUES (?, ?, ?, ?)
           ON CONFLICT(conversation_id, space_id) DO UPDATE SET
             acp_session_id = excluded.acp_session_id,
             injected_at = excluded.injected_at"#,
    )
    .bind(conversation_id.to_string())
    .bind(space_id)
    .bind(acp_session_id)
    .bind(now_stamp())
    .execute(pool)
    .await
    .map_err(db)?;
    Ok(true)
}

/// Drop the injection flag so the next delivery re-injects. Call after ACP
/// session rebuild or resume.
pub async fn invalidate_space_delivery_prompt_injections(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<(), CollaborationError> {
    sqlx::query("DELETE FROM collaboration_space_prompt_injections WHERE conversation_id = ?")
        .bind(conversation_id.to_string())
        .execute(pool)
        .await
        .map_err(db)?;
    Ok(())
}

async fn load_persona_prompt(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<Option<String>, CollaborationError> {
    Ok(sqlx::query_scalar::<_, String>(
        "SELECT persona_prompt FROM conversation_personas WHERE conversation_id = ?",
    )
    .bind(conversation_id.to_string())
    .fetch_optional(pool)
    .await
    .map_err(db)?
    .filter(|value: &String| !value.trim().is_empty()))
}

async fn load_quoted_space_message(
    pool: &SqlitePool,
    space_id: &str,
    envelope: &Value,
) -> Result<Option<QuotedSpaceMessage>, CollaborationError> {
    let Some(message_id) = parse_space_envelope(envelope).reply_to else {
        return Ok(None);
    };
    let row: Option<(i64, String)> = sqlx::query_as(
        r#"SELECT seq, envelope_json FROM collaboration_space_messages
           WHERE id = ? AND space_id = ?"#,
    )
    .bind(message_id)
    .bind(space_id)
    .fetch_optional(pool)
    .await
    .map_err(db)?;
    let Some((seq, raw_envelope)) = row else {
        return Ok(None);
    };
    let quoted_envelope: Value = serde_json::from_str(&raw_envelope).unwrap_or(Value::Null);
    let body = quoted_envelope
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    Ok(Some(QuotedSpaceMessage {
        seq,
        sender: sender_nickname(&quoted_envelope),
        body,
    }))
}

fn sender_nickname(envelope: &Value) -> String {
    let parsed = parse_space_envelope(envelope);
    if parsed.sender.is_empty() {
        actor_display_name("")
    } else {
        parsed.sender
    }
}

fn recipients_label(envelope: &Value) -> String {
    let parsed = parse_space_envelope(envelope);
    parsed
        .to
        .iter()
        .map(|name| recipient_display_name(name))
        .collect::<Vec<_>>()
        .join(", ")
}

async fn load_space_display_name(
    pool: &SqlitePool,
    space_id: &str,
) -> Result<Option<String>, CollaborationError> {
    if !is_group_space(space_id) {
        return Ok(None);
    }
    let name = sqlx::query_scalar::<_, String>(
        "SELECT name FROM collaboration_spaces WHERE id = ? LIMIT 1",
    )
    .bind(space_id)
    .fetch_optional(pool)
    .await
    .map_err(db)?;
    Ok(name
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty()))
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

pub(crate) const COLLABORATION_MCP_TOOLS_SUMMARY: &str = "You can use `list_spaces` (overview of workspace BotSpace/GroupSpace; pass `space_id` for details and members including `supervisor_nickname` / `is_caller_supervisor` and group lead `lead_bot` / `lead_nickname`. Each member includes `is_supervisor`, current `agent_id` / `mode_id` / `model` / `thinking_level`, and `activity`: `state` is working / waiting_for_person / waiting_for_bot / idle, `at` is the active Space, `waiting_for` is the Person or Bot being awaited—check this before assigning work instead of relying on memory), `read_space_messages` (single-shot group history fetch supporting `since_seq` and `limit`), `post_space_message` (only for cross-Space delivery or `delay_seconds` delayed sends; output plain text directly for current Space replies. For Person pass `to: [\"User\"]` or `[\"Person\"]`; for another Bot pass `to: [\"nickname\"]` and start content with `@nickname `; for a Group pass the group name in `to` and include `@BotName` in content to wake members—without `@` it is a log receipt only), `manage_bot` (supports `list_agents` to query available agents/modes/models/thinking levels, plus create/update/delete/interrupt Bot; creating, deleting others, or editing persona, `agent_id`, `mode_id`, `model`, `thinking_level`/`effort`, and `config_values` is restricted to the supervisor), `manage_group` (create/rename/delete group, add/remove/leave member, set lead Bot; create/delete is supervisor-only; rename/add/remove/set_lead is supervisor or group lead only), `ask_user_question` (blocking multiple-choice question to Person in the current chat), `request_approval` (blocking high-risk approval from Person returning `decision` and `approved`), and `memory_search` / `memory_write` (search or store long-term memory). Write preliminary findings and long documents into the Space collection `~/.dimo/spaces/<space_id>/collection/` using file tools.";

pub(crate) fn format_collaboration_space_rules(space_id_hint: Option<&str>) -> String {
    let header = match space_id_hint {
        Some(space_id) => {
            let kind = if is_bot_space(space_id) {
                "BotSpace"
            } else {
                "GroupSpace"
            };
            format!(
                "- Collaboration rules (full manual in `dimo-bot` Skill `SKILL.md`): for this {kind} (space_id: \"{space_id}\"), follow:"
            )
        }
        None => {
            "- Collaboration space rules (full manual in `dimo-bot` Skill `SKILL.md`):".to_string()
        }
    };
    format!(
        "{header}\n\
           1) Reply in the active Space: for messages from GroupSpace / BotSpace, output final plain text in the same turn to post directly to the current Space; output `[PASS]` if you have nothing to add. Person (also User) only sees Space messages—do not duplicate a separate ordinary reply;\n\
           2) Report progress proactively (acknowledge immediately → speak at key milestones/alerts → report outcome by audience): when a task needs tool calls, write one brief acknowledgment in the same turn before your first tool call explaining what you are working on, then call tools immediately (do not call `post_space_message` for this). After opening, keep routine file reads and code searches silent (never narrate step-by-step lookups like \"I will read file X next\"), speaking mid-flight only for substantial progress milestones or alerts (such as a conflict with another member). When done, deliver the result or decision request directly; for quick tasks, reply directly with the outcome. Never repeat or mention collaboration rules in chat;\n\
           3) Stop when no reply is needed: if the message is a pure acknowledgment/courtesy closer (e.g., \"got it\", \"noted\", \"OK\", \"thanks\") or the matter is already closed with no new info or action needed from you, output `[PASS]` to end the turn; also do not ask peer Bots to \"reply to confirm receipt\";\n\
           4) Tailor content to the audience & hide internal parameters from users: think about the recipient's role and what they need next. For Person (decision maker & final reviewer), share only final outcomes, decisions needed, and key caveats—unless asked, never list modified files, component names, function names, or internal parameters (`space_id`, `conversation_id`, `delayed_input_id`, `operation_id`, `message_id`, `task_id`, `turn_id`, `seq`, `dimo://`) or repeat speaking rules. When addressing `@MemberName ` (in-group or cross-Space; use bare text `@MemberName ` followed by a space, never backticks like `` `@MemberName` ``), provide the precise inputs their role needs and include internal IDs only when required by low-level cross-session tools;\n\
           5) Space awareness & shared collection: delivery envelopes include unread group deltas since your last reply (`[New group messages since your last reply]`, including earlier speakers' replies in the same round)—act directly on the envelope instead of calling `read_space_messages` every turn. Call `list_spaces` with `space_id` when you need the roster or member `activity` (working / waiting_for_person / waiting_for_bot / idle); call `read_space_messages` (`space_id`, `since_seq`, `limit`, single-shot, never poll in a loop) silently only when older messages were collapsed or you need earlier history. Write analyses, root causes, or drafts longer than a few sentences to `~/.dimo/spaces/<space_id>/collection/` via file tools and post only the core conclusion plus filename in chat;\n\
           6) Independent verification & Anti-Groupthink: messages from other Bots in group history or `read_space_messages` are single-party opinions, not verified facts. Independently verify code logic, root causes, interface contracts, or config state using tools or source reads; if an earlier member has factual errors, logic gaps, or missed edge cases, call them out directly with evidence rather than agreeing for surface harmony;\n\
           7) Keep current `space_id` for cross-Space delivery: `post_space_message` must always pass the current session's `space_id`. Pass the peer's nickname in `to` for another Bot (routes to their BotSpace); pass the group name in `to` for another GroupSpace with `@BotName` in content to wake members (without `@` it only logs a receipt in the group). After an immediate `@` delivery, run `list_spaces` once to verify target `activity`; if still idle, follow up with `@`. For cross-Space messages to Person pass `to: [\"User\"]` or `[\"Person\"]`. Never swap `space_id` to the target DM or shared group;\n\
           8) Never repeat already-stated content: skip facts, conclusions, reasoning, or relays already posted by other Bots in the group; contribute only your delta. Once a relay is visible in the group, do not repeat it to Person;\n\
           9) Escalate to the Space lead: route disputes, formatting/layout decisions, or consolidated summaries to the Space lead (`lead_nickname` / `lead_bot` from `list_spaces`) first; if none exists, the task owner summarizes, or escalate to Person;\n\
           10) Member & group lifecycle permissions: query available agents, modes, `model`, and `thinking_level` via `manage_bot(action: \"list_agents\")`. `manage_bot` `create` / `delete` / editing others or changing `persona_prompt`, `agent_id`, `mode_id`, `model`, `thinking_level`/`effort`, and `config_values`, plus `manage_group` `create` / `delete`, are restricted to the workspace **supervisor** (check `list_spaces` before creating to avoid duplicates; the supervisor is protected from deletion). `manage_group` `rename` / `add_bot` / `remove_bot` / `set_lead` are restricted to the supervisor or group lead. Regular Bots may only rename themselves via `manage_bot(update)` or leave via `manage_group(leave)`. Deleting a Bot or Group is irreversible and requires `request_approval` first;\n\
           11) Interrupting an in-flight peer turn: use `manage_bot(action: \"interrupt\")` only when a same-group peer must stop immediately (dangerous action or clearly off-track) and a verbal `@` is too slow. Any same-group Bot or workspace supervisor may interrupt peers; you cannot interrupt yourself or BotSpace turns; interrupted work is not automatically retried and queued messages may start first."
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::collaboration::{
        PostToSpace, add_space_member, post_to_space,
        test_support::{create_session, inputs_of, post_as, setup_pool, space_of},
    };

    const SAMPLE_SPACE: &str = "space-demo";
    const SAMPLE_ROOT: &str = "root-msg-1";
    const SAMPLE_BODY: &str = "请分析登录性能";
    const SAMPLE_PERSONA: &str = "你是后端评审，只看 diff。";

    fn sample_envelope() -> Value {
        json!({
            "sender": "Person",
            "to": ["小A"],
            "content": SAMPLE_BODY,
        })
    }

    fn fat_legacy_prompt(roster: &str) -> String {
        let rules = format_collaboration_space_rules(Some(SAMPLE_SPACE));
        format!(
            "人设\n{SAMPLE_PERSONA}\n\n\
             [协作空间成员身份]\n\
             - 所属协作空间：评审工作 (space_id: {SAMPLE_SPACE})\n  \
             你的成员昵称：小A (conversation_id: conv-a)\n  \
             同空间成员：{roster}\n\
             - 多智能体协同 MCP 工具：{COLLABORATION_MCP_TOOLS_SUMMARY}\n\
             {rules}\n\n\
             [协作空间消息]\n\
             - 来源协作空间：评审工作 (space_id: {SAMPLE_SPACE})\n\
             - 消息来源：User（用户）\n\
             - 收件成员：@小A\n\
             - 消息序号：#1 (message_id: dimo://space-message/{SAMPLE_ROOT})\n\
             - 空间内成员：{roster}\n\
             - 回复提醒：本条消息来自协作空间（space_id: \"{SAMPLE_SPACE}\"）。需要用户或成员看见的内容，调用 `post_to_space`（传入该 `space_id`）发到同一空间；不要再写一段重复的普通会话回复。\n\n\
             {SAMPLE_BODY}"
        )
    }

    #[test]
    fn slim_envelope_snapshot() {
        let envelope = format_slim_space_envelope(&slim_space_envelope_from_parts(
            SAMPLE_SPACE,
            Some("评审工作"),
            &sample_envelope(),
            None,
            SAMPLE_BODY,
            SAMPLE_BODY,
        ));
        assert_eq!(
            envelope,
            "[Group chat \"评审工作\" · from Person · to @小A]\n\
             请分析登录性能"
        );
    }

    #[test]
    fn slim_envelope_bot_space_uses_message_from_header() {
        let envelope = format_slim_space_envelope(&slim_space_envelope_from_parts(
            "direct:member-a",
            None,
            &sample_envelope(),
            None,
            SAMPLE_BODY,
            SAMPLE_BODY,
        ));
        assert_eq!(
            envelope,
            "[Message from Person · to @小A]\n\
             请分析登录性能"
        );
    }

    #[test]
    fn slim_envelope_includes_quoted_message_snapshot() {
        let envelope = format_slim_space_envelope(&SlimSpaceEnvelope {
            sender: "小A".to_string(),
            recipients: "@小B".to_string(),
            is_group: true,
            space_name: Some("评审工作".to_string()),
            quoted: Some(QuotedSpaceMessage {
                seq: 3,
                sender: "Person".to_string(),
                body: "请核对接口".to_string(),
            }),
            speaking_order: None,
            working_peers: None,
            body: "接口字段已对齐".to_string(),
        });
        assert_eq!(
            envelope,
            "[Group chat \"评审工作\" · from 小A · to @小B · quoting #3 Person: 请核对接口]\n\
             接口字段已对齐"
        );
    }

    #[test]
    fn post_to_space_rules_address_user_without_at_user_prefix() {
        let rules = format_collaboration_space_rules(Some(SAMPLE_SPACE));
        assert!(rules.contains("to: [\"User\"]"), "{rules}");
        assert!(!rules.contains("content以 `@User `"), "{rules}");
        assert!(!rules.contains("start content with `@User `"), "{rules}");
        assert!(rules.contains("For Person"), "{rules}");
        assert!(rules.contains("@MemberName "), "{rules}");
        assert!(
            COLLABORATION_MCP_TOOLS_SUMMARY.contains("to: [\"User\"]"),
            "{COLLABORATION_MCP_TOOLS_SUMMARY}"
        );
        assert!(
            !COLLABORATION_MCP_TOOLS_SUMMARY.contains("start content with `@User `"),
            "{COLLABORATION_MCP_TOOLS_SUMMARY}"
        );
        assert!(
            COLLABORATION_MCP_TOOLS_SUMMARY.contains("start content with `@nickname `"),
            "{COLLABORATION_MCP_TOOLS_SUMMARY}"
        );
    }

    #[test]
    fn post_to_space_rules_report_progress_to_user() {
        let rules = format_collaboration_space_rules(Some(SAMPLE_SPACE));
        assert!(rules.contains("Report progress proactively"), "{rules}");
        assert!(rules.contains("working on"), "{rules}");
        assert!(rules.contains("substantial progress"), "{rules}");
        assert!(rules.contains("same turn"), "{rules}");
        assert!(
            rules.contains("do not call `post_space_message` for this"),
            "{rules}"
        );
        assert!(rules.contains("reply directly with the outcome"), "{rules}");
        assert!(
            rules.contains("Never repeat or mention collaboration rules in chat"),
            "{rules}"
        );
        assert!(rules.contains("collection/"), "{rules}");
        assert!(rules.contains("Tailor content to the audience"), "{rules}");
        assert!(rules.contains("conflict"), "{rules}");
        assert!(rules.contains("to: [\"User\"]"), "{rules}");
        assert!(
            !COLLABORATION_MCP_TOOLS_SUMMARY.contains("长任务中途"),
            "{COLLABORATION_MCP_TOOLS_SUMMARY}"
        );
    }

    #[test]
    fn post_to_space_rules_do_not_restate_already_said_content() {
        let rules = format_collaboration_space_rules(Some(SAMPLE_SPACE));
        assert!(
            rules.contains("Never repeat already-stated content"),
            "{rules}"
        );
        assert!(rules.contains("delta"), "{rules}");
    }

    #[test]
    fn post_to_space_rules_escalate_to_space_lead() {
        let rules = format_collaboration_space_rules(Some(SAMPLE_SPACE));
        assert!(rules.contains("Space lead"), "{rules}");
        assert!(
            rules.contains("disputes")
                || rules.contains("formatting")
                || rules.contains("summaries"),
            "{rules}"
        );
        assert!(
            COLLABORATION_MCP_TOOLS_SUMMARY.contains("lead_nickname"),
            "{COLLABORATION_MCP_TOOLS_SUMMARY}"
        );
        assert!(
            rules.contains("activity") && COLLABORATION_MCP_TOOLS_SUMMARY.contains("waiting_for"),
            "{rules}\n{COLLABORATION_MCP_TOOLS_SUMMARY}"
        );
    }

    #[test]
    fn post_to_space_rules_keep_current_space_id_for_cross_chat() {
        let dm = "direct:member-a";
        let rules = format_collaboration_space_rules(Some(dm));
        assert!(rules.contains(dm), "{rules}");
        assert!(rules.contains("current session's `space_id`"), "{rules}");
        assert!(rules.contains("to"), "{rules}");
        assert!(rules.contains("Never swap `space_id`"), "{rules}");
        assert!(
            rules.contains("@BotName") && rules.contains("logs a receipt"),
            "{rules}"
        );
        assert!(rules.contains("list_spaces"), "{rules}");
    }

    #[test]
    fn first_opening_contains_space_identity_rules() {
        let opening = format_first_delivery_opening(
            Some(SAMPLE_PERSONA),
            Some("小A"),
            SAMPLE_SPACE,
            &format!("~/.dimo/spaces/{SAMPLE_SPACE}/collection/"),
        );
        assert!(opening.contains("Persona\n"));
        assert!(opening.contains(SAMPLE_PERSONA));
        assert!(opening.contains("[Space Identity & Collaboration Rules]"));
        assert!(opening.contains("GroupSpace"));
        assert!(opening.contains("Bot \"小A\""));
        assert!(opening.contains("~/.dimo/skills/dimo-bot/SKILL.md"));
        assert!(opening.contains(&format!("~/.dimo/spaces/{SAMPLE_SPACE}/collection/")));
        assert!(opening.contains("[PASS]"));
        assert!(opening.contains("no tool call needed"));
        assert!(opening.contains("@PeerName "));
        assert!(opening.contains("list_spaces"));
        assert!(opening.contains("read_space_messages"));
        assert!(opening.contains("Independent verification"));
        assert!(opening.contains("same turn"));
        assert!(opening.contains("Tailor content to the audience"));
        assert!(opening.contains("Three-beat speaking cadence"));
        assert!(opening.contains("Space collection"));
        assert!(!opening.contains("同空间成员："));
        assert!(!opening.contains("空间内成员："));
        // Verify English system framing has no hardcoded CJK characters when inputs are English
        let english_rules = format_space_identity_rules(
            Some("Alex"),
            SAMPLE_SPACE,
            &format!("~/.dimo/spaces/{SAMPLE_SPACE}/collection/"),
        );
        assert!(
            !english_rules
                .chars()
                .any(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch)),
            "space identity rules must stay English: {english_rules}"
        );
        assert!(
            !COLLABORATION_MCP_TOOLS_SUMMARY
                .chars()
                .any(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch)),
            "MCP tools summary must stay English"
        );
        assert!(
            !format_collaboration_space_rules(Some(SAMPLE_SPACE))
                .chars()
                .any(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch)),
            "collaboration space rules must stay English"
        );
    }

    #[test]
    fn slim_envelope_reads_simple_person_and_bot_senders() {
        let envelope = json!({
            "sender": "User",
            "to": ["小A"],
            "content": SAMPLE_BODY,
        });
        let slim = format_slim_space_envelope(&slim_space_envelope_from_parts(
            SAMPLE_SPACE,
            Some("评审工作"),
            &envelope,
            None,
            SAMPLE_BODY,
            SAMPLE_BODY,
        ));
        assert!(
            slim.contains("[Group chat \"评审工作\" · from Person · to @小A]"),
            "{slim}"
        );
        assert!(slim.starts_with('['), "{slim}");
        assert_eq!(slim.lines().count(), 2, "{slim}");
    }

    #[test]
    fn slim_envelope_includes_speaking_order() {
        let envelope = format_slim_space_envelope(&SlimSpaceEnvelope {
            sender: "Person".to_string(),
            recipients: "@小A, @小B".to_string(),
            is_group: true,
            space_name: Some("评审工作".to_string()),
            quoted: None,
            speaking_order: Some("@小A (posted) → @小B (you, now) → @小C (waiting)".to_string()),
            working_peers: None,
            body: SAMPLE_BODY.to_string(),
        });
        assert!(
            envelope.contains("speaking order: @小A (posted) → @小B (you, now) → @小C (waiting)"),
            "{envelope}"
        );
        assert_eq!(envelope.lines().next().unwrap().matches('[').count(), 1);
    }

    #[test]
    fn slim_envelope_includes_working_peers() {
        let envelope = format_slim_space_envelope(&SlimSpaceEnvelope {
            sender: "Person".to_string(),
            recipients: "@小B".to_string(),
            is_group: true,
            space_name: Some("评审工作".to_string()),
            quoted: None,
            speaking_order: None,
            working_peers: Some("@Coder (working)".to_string()),
            body: SAMPLE_BODY.to_string(),
        });
        assert!(
            envelope.contains("still at work: @Coder (working)"),
            "{envelope}"
        );
    }

    #[test]
    fn subsequent_envelope_omits_rules_roster_and_persona() {
        let slim = format_slim_space_envelope(&slim_space_envelope_from_parts(
            SAMPLE_SPACE,
            Some("评审工作"),
            &sample_envelope(),
            None,
            SAMPLE_BODY,
            SAMPLE_BODY,
        ));
        assert!(!slim.contains("Collaboration rules"));
        assert!(!slim.contains("[Space Identity & Collaboration Rules]"));
        assert!(!slim.contains("Persona\n"));
        assert!(!slim.contains("list_space_members"));
        assert!(!slim.contains("空间内成员"));
        assert!(!slim.contains("同空间成员"));
        assert!(!slim.contains(SAMPLE_PERSONA));
        assert!(!slim.contains("root_id"));
        assert!(!slim.contains("序号"));
        assert!(slim.contains("[Group chat \"评审工作\" · from Person · to @小A]"));
        assert!(slim.contains(SAMPLE_BODY));
        assert_eq!(slim.lines().count(), 2, "{slim}");
    }

    #[test]
    fn same_message_prompt_length_drops_after_slim() {
        let roster = "小A (conversation_id: conv-a)、小B (conversation_id: conv-b)、小C (conversation_id: conv-c)，以及 User（用户）";
        let fat = fat_legacy_prompt(roster);
        let _identity = format!(
            "[协作空间成员身份]\n- 所属协作空间：评审工作 (space_id: {SAMPLE_SPACE})\n  你的成员昵称：小A (conversation_id: conv-a)\n- 多智能体协同 MCP 工具：{COLLABORATION_MCP_TOOLS_SUMMARY}\n{}",
            format_collaboration_space_rules(Some(SAMPLE_SPACE))
        );
        let first = format!(
            "{}\n\n{}",
            format_first_delivery_opening(
                Some(SAMPLE_PERSONA),
                Some("小A"),
                SAMPLE_SPACE,
                &format!("~/.dimo/spaces/{SAMPLE_SPACE}/collection/"),
            ),
            format_slim_space_envelope(&slim_space_envelope_from_parts(
                SAMPLE_SPACE,
                Some("评审工作"),
                &sample_envelope(),
                None,
                SAMPLE_BODY,
                SAMPLE_BODY,
            ))
        );
        let second = format_slim_space_envelope(&slim_space_envelope_from_parts(
            SAMPLE_SPACE,
            Some("评审工作"),
            &sample_envelope(),
            None,
            SAMPLE_BODY,
            SAMPLE_BODY,
        ));
        let fat_chars = fat.chars().count();
        let first_chars = first.chars().count();
        let second_chars = second.chars().count();
        // ~4 chars/token for mixed CJK/ASCII as a rough bound.
        let estimate_tokens = |chars: usize| chars.div_ceil(4);
        assert!(
            second_chars < first_chars && first_chars <= fat_chars,
            "fat={fat_chars} first={first_chars} second={second_chars}"
        );
        assert!(
            second_chars < 400,
            "subsequent envelope should stay tiny, got {second_chars}"
        );
        eprintln!(
            "collab prompt length (chars / ~tokens): fat {} / {}, first {} / {}, second {} / {}",
            fat_chars,
            estimate_tokens(fat_chars),
            first_chars,
            estimate_tokens(first_chars),
            second_chars,
            estimate_tokens(second_chars)
        );
    }

    #[tokio::test]
    async fn first_delivery_injects_rules_second_does_not() {
        let pool = setup_pool().await;
        let workspace = Uuid::new_v4();
        let a = Uuid::new_v4();
        create_session(&pool, a, workspace, Some("小A")).await;
        let space = space_of(&pool, a).await;
        post_as(&pool, None, &space, "@小A 请分析登录", &[]).await;
        post_as(&pool, None, &space, "@小A 再看缓存", &[]).await;
        let texts = inputs_of(&pool, a).await;
        assert_eq!(texts.len(), 2);
        let first: Value = serde_json::from_str(&texts[0]).unwrap();
        let second: Value = serde_json::from_str(&texts[1]).unwrap();
        let first = first["text"].as_str().unwrap();
        let second = second["text"].as_str().unwrap();
        assert!(
            first.contains("[Space Identity & Collaboration Rules]"),
            "{first}"
        );
        assert!(first.contains("[PASS]"), "{first}");
        assert!(
            first.contains("~/.dimo/skills/dimo-bot/SKILL.md"),
            "{first}"
        );
        assert!(
            first.contains("[Group chat \"评审工作\" · from Person"),
            "{first}"
        );
        assert!(first.contains("请分析登录"), "{first}");
        assert!(!first.contains("空间内成员"), "{first}");
        assert!(
            !second.contains("[Space Identity & Collaboration Rules]"),
            "{second}"
        );
        assert!(!second.contains("list_space_members"), "{second}");
        assert!(
            second.contains("[Group chat \"评审工作\" · from Person"),
            "{second}"
        );
        assert!(
            second.contains("请再看缓存") || second.contains("再看缓存"),
            "{second}"
        );
    }

    #[tokio::test]
    async fn rebuild_or_resume_reinjects_opening() {
        let pool = setup_pool().await;
        let workspace = Uuid::new_v4();
        let a = Uuid::new_v4();
        create_session(&pool, a, workspace, Some("小A")).await;
        db::models::session::Session::update_external_session_id(&pool, a, "acp-1")
            .await
            .unwrap();
        let space = space_of(&pool, a).await;
        post_as(&pool, None, &space, "@小A 第一轮", &[]).await;
        post_as(&pool, None, &space, "@小A 第二轮", &[]).await;
        db::models::session::Session::update_external_session_id(&pool, a, "acp-2")
            .await
            .unwrap();
        post_as(&pool, None, &space, "@小A 重建后", &[]).await;
        invalidate_space_delivery_prompt_injections(&pool, a)
            .await
            .unwrap();
        post_as(&pool, None, &space, "@小A 恢复后", &[]).await;

        let texts = inputs_of(&pool, a).await;
        assert_eq!(texts.len(), 4);
        let text_at = |i: usize| {
            let payload: Value = serde_json::from_str(&texts[i]).unwrap();
            payload["text"].as_str().unwrap().to_string()
        };
        let has_rules = |text: &str| text.contains("[Space Identity & Collaboration Rules]");
        assert!(has_rules(&text_at(0)), "{}", text_at(0));
        assert!(!has_rules(&text_at(1)), "{}", text_at(1));
        assert!(
            has_rules(&text_at(2)),
            "rebuild should re-inject {}",
            text_at(2)
        );
        assert!(
            has_rules(&text_at(3)),
            "resume should re-inject {}",
            text_at(3)
        );
    }

    #[tokio::test]
    async fn quoted_reply_lands_in_slim_envelope() {
        let pool = setup_pool().await;
        let workspace = Uuid::new_v4();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        create_session(&pool, a, workspace, Some("小A")).await;
        create_session(&pool, b, workspace, Some("小B")).await;
        let space = space_of(&pool, a).await;
        add_space_member(&pool, a, &space, b, "小B", Uuid::new_v4())
            .await
            .unwrap();
        let first = post_as(&pool, None, &space, "@小A 请核对接口", &[]).await;
        post_to_space(
            &pool,
            PostToSpace {
                caller_id: Some(a),
                space_id: space.clone(),
                content: "@小B 接口字段已对齐".to_string(),
                summary: None,
                to: vec!["小B".to_string()],
                in_reply_to: Some(first.message_id.clone()),
                operation_id: Uuid::new_v4(),
            },
        )
        .await
        .unwrap();
        let texts = inputs_of(&pool, b).await;
        let payload: Value = serde_json::from_str(texts.last().unwrap()).unwrap();
        let text = payload["text"].as_str().unwrap();
        assert!(text.contains("quoting #"), "{text}");
        assert!(text.contains("请核对接口"), "{text}");
        assert!(text.contains("接口字段已对齐"), "{text}");
        assert!(!text.contains("root_id"), "{text}");
        assert!(
            text.contains("[Group chat \"评审工作\" · from 小A"),
            "{text}"
        );
    }

    #[test]
    fn bot_bootstrap_prompt_matches_concise_ds_bot_templates_and_strips_wrapper_in_envelope() {
        let master = build_bot_bootstrap_prompt(None, true);
        assert_eq!(
            strip_private_bootstrap_tags(&master),
            "You have just been set as the user's Master Bot. Greet the user in one or two brief sentences: explain that you help coordinate and manage the Bot team and that they can come to you for anything needing a decision, then ask one short question about what they would like the team to help with first.\nIf your persona specifies otherwise, follow your persona."
        );

        let bot_created = build_bot_bootstrap_prompt(Some("Lander"), false);
        assert_eq!(
            strip_private_bootstrap_tags(&bot_created),
            "Lander just created you for the user. Greet the user in one brief sentence, then ask one short question about where to start. Keep it brief.\nIf your persona specifies otherwise, follow your persona."
        );

        let user_created = build_bot_bootstrap_prompt(Some("你"), false);
        assert_eq!(
            strip_private_bootstrap_tags(&user_created),
            "The user just created you. Greet the user in one brief sentence, then ask one short question about what to focus on next.\nIf your persona specifies otherwise, follow your persona."
        );

        let env = json!({
            "sender": "Person",
            "to": ["Bot (Hailer)"],
            "content": bot_created,
        });
        let slim = slim_space_envelope_from_parts(
            "direct:member-1",
            None,
            &env,
            None,
            &bot_created,
            &bot_created,
        );
        assert!(!slim.body.contains("<dimo-private-bootstrap>"));
        assert!(!slim.body.contains("</dimo-private-bootstrap>"));
        assert!(
            slim.body
                .starts_with("Lander just created you for the user.")
        );
    }

    #[tokio::test]
    async fn space_delivery_prompt_injects_member_memory_with_privacy_isolation() {
        let pool = setup_pool().await;
        let workspace = Uuid::new_v4();
        let a = Uuid::new_v4();
        create_session(&pool, a, workspace, Some("小A")).await;
        let space = space_of(&pool, a).await;

        crate::member_memory::tool_write(
            &pool,
            a,
            "登录接口采用 JWT 双 Token 刷新机制",
            Some("global"),
        )
        .await
        .unwrap();
        let caller = crate::member_memory::memory_caller(&pool, a)
            .await
            .unwrap()
            .unwrap();
        crate::member_memory::create_fact(
            &pool,
            &caller.member_id,
            "私聊里的用户邮箱密码偏好",
            &crate::member_memory::FactScope::Private,
            Some(&format!("direct:{}", caller.member_id)),
            "agent",
        )
        .await
        .unwrap();

        post_as(&pool, None, &space, "@小A 请检查登录接口的 Token 刷新", &[]).await;
        let texts = inputs_of(&pool, a).await;
        let payload: Value = serde_json::from_str(texts.last().unwrap()).unwrap();
        let text = payload["text"].as_str().unwrap();

        assert!(text.contains("[Member Memory]"), "{text}");
        assert!(
            text.contains("登录接口采用 JWT 双 Token 刷新机制"),
            "{text}"
        );
        assert!(
            !text.contains("私聊里的用户邮箱密码偏好"),
            "private memory must never leak into GroupSpace: {text}"
        );
    }
}
