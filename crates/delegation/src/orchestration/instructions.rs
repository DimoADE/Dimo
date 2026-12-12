//! Concise runtime orchestration instructions injected invisibly via
//! `before_turn` (`InternalPromptBlock`) on the first turn of ordinary and
//! delegated child sessions.
//!
//! Strictly skips Collaboration Space (`BotSpace` / `GroupSpace`) sessions
//! (which have their own `dimo-bot` prompt/skill) and skips whenever the
//! delegation MCP surface is disabled.

use std::sync::Arc;

use agents::InternalPromptBlock;
use conversations::BeforeTurnContext;
use db::models::{conversation_delegation::ConversationDelegationRecord, session::Session};
use sqlx::SqlitePool;

pub const ORCHESTRATION_PLUGIN_ID: &str = "dimo.orchestration";

pub const TOP_LEVEL_ORCHESTRATION_INSTRUCTIONS: &str = "\
<dimo_orchestration_instructions>
Ordinary coding tasks need no orchestration tools.

- Subagents & delegation: use your native subagent tool when the child uses your own agent runtime/provider and needs no extra isolation, cross-project target, or remote host. Use `delegate_task` for another agent/model (including explicit `[&Agent](dimo://agent/<id>)` user mentions), isolated git worktrees, cross-project work, or paired remote hosts.
- Discovery before delegating: call `orchestrator_capabilities` (and `environment_links` / `project_list` when targeting another host or project) before choosing an agent, model, options, or target project. Never guess agent IDs, models, or remote host IDs.
- Fail honestly: if the requested agent, model, or host is unavailable, report the error — never silently swap to a different agent or model without asking.
- Async delivery: `delegate_task` (`mode: \"async\"`) automatically pushes coalesced completion results back into this conversation. Follow the returned `next` field; do NOT poll `task_status` in a loop.
- Lifecycle control: use `task_cancel` (not `thread_interrupt`) to stop a delegated task; use `pending_request` to answer or escalate child permission prompts; use `thread_launch` / `create_threads` only when the user explicitly asks to open separate top-level threads.
- Worktree switching: to move this conversation between the project root, an existing worktree, or a newly created isolated worktree, use `worktree_status` and `worktree_switch` (not raw `git worktree add` or `EnterWorktree`) so Dimo's UI, git panel, and session working directory stay in sync. When `worktree_switch` returns `status: \"scheduled\"`, stop making edits and finish your turn immediately so the switch commits cleanly.
- Links: quote returned `dimo://conversation/...` links verbatim when referencing delegated or launched threads.
</dimo_orchestration_instructions>";

pub const TOP_LEVEL_ORCHESTRATION_CLI_INSTRUCTIONS: &str = "\
<dimo_orchestration_instructions>
Ordinary coding tasks need no orchestration commands.

- Subagents & delegation: use your native subagent tool when the child uses your own agent runtime/provider and needs no extra isolation, cross-project target, or remote host. Use `dimo task delegate` for another agent/model (including explicit `[&Agent](dimo://agent/<id>)` user mentions), isolated git worktrees, cross-project work, or paired remote hosts.
- Discovery before delegating: run `dimo env capabilities` (and `dimo env links` / `dimo project list` when targeting another host or project) before choosing an agent, model, options, or target project. Never guess agent IDs, models, or remote host IDs.
- Fail honestly: if the requested agent, model, or host is unavailable, report the error — never silently swap to a different agent or model without asking.
- Async delivery: `dimo task delegate --mode async` automatically pushes coalesced completion results back into this conversation. Follow the returned `next` field; do NOT poll `dimo task status` in a loop.
- Lifecycle control: use `dimo task cancel` (not `dimo session interrupt`) to stop a delegated task; use `dimo approval` to answer or escalate child permission prompts; use `dimo session launch` only when the user explicitly asks to open separate top-level threads.
- Worktree switching: to move this conversation between the project root, an existing worktree, or a newly created isolated worktree, use `dimo worktree status` and `dimo worktree switch` (not raw `git worktree add` or `EnterWorktree`) so Dimo's UI, git panel, and session working directory stay in sync. When `dimo worktree switch` returns `status: \"scheduled\"`, stop making edits and finish your turn immediately so the switch commits cleanly.
- Links: quote returned `dimo://conversation/...` links verbatim when referencing delegated or launched threads.
</dimo_orchestration_instructions>";

pub const DELEGATED_CHILD_INSTRUCTIONS: &str = "\
<dimo_delegated_child_instructions>
You are running inside a delegated child task. Complete the assigned brief directly and report a concise, factual summary. Avoid spawning further nested delegations unless explicitly required by your brief.
</dimo_delegated_child_instructions>";

/// Compute implicit orchestration prompt blocks for a turn (legacy MCP surface).
pub async fn build_orchestration_before_turn_blocks(
    pool: &SqlitePool,
    ctx: &BeforeTurnContext,
    delegation_enabled: bool,
) -> Vec<InternalPromptBlock> {
    build_orchestration_before_turn_blocks_with_cli_mode(pool, ctx, delegation_enabled, false).await
}

/// Compute implicit orchestration prompt blocks for a turn, selecting CLI-first
/// or MCP instructions based on `cli_first_active`.
///
/// Injects at most once per conversation (on turn #1):
/// - Skips when `delegation_enabled` is false.
/// - Skips Collaboration Space sessions (`origin == "collaboration"` or
///   registered in `space_members` / `bot_spaces`).
/// - Injects the compact child block for delegated child sessions and the
///   concise top-level orchestration rules for ordinary sessions.
pub async fn build_orchestration_before_turn_blocks_with_cli_mode(
    pool: &SqlitePool,
    ctx: &BeforeTurnContext,
    delegation_enabled: bool,
    cli_first_active: bool,
) -> Vec<InternalPromptBlock> {
    if !delegation_enabled {
        return Vec::new();
    }

    if ctx.origin.eq_ignore_ascii_case("collaboration")
        || ctx.origin.starts_with("bot_v2")
        || ctx.origin.starts_with("group_v2")
        || ctx.origin.eq_ignore_ascii_case("pulse_bot_mailbox")
    {
        return Vec::new();
    }

    if conversations::collaboration::conversation_is_space_session(pool, ctx.conversation_id)
        .await
        .unwrap_or(false)
    {
        return Vec::new();
    }

    let conv_id_str = ctx.conversation_id.to_string();
    let is_bot_v2_session = sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM bot_worker_runs WHERE conversation_id = ? LIMIT 1",
    )
    .bind(&conv_id_str)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .is_some()
        || sqlx::query_scalar::<_, i64>(
            "SELECT 1 FROM bot_v2_migration_state
             WHERE ((entity_kind = 'run' AND legacy_id LIKE 'coordinator_chat:%')
                    OR entity_kind = 'bot')
               AND primary_conversation_id = ?
             LIMIT 1",
        )
        .bind(&conv_id_str)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .is_some();
    if is_bot_v2_session {
        return Vec::new();
    }

    // `commit_new_turn` inserts the current turn row before `prepare_turn_prompt`
    // invokes `before_turn` hooks, so turn #1 observes count <= 1 while turn #2+
    // observes count >= 2.
    let turn_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_turns WHERE conversation_id = ?")
            .bind(ctx.conversation_id)
            .fetch_one(pool)
            .await
            .unwrap_or(0);
    if turn_count > 1 {
        return Vec::new();
    }

    let is_delegated_child =
        ConversationDelegationRecord::find_by_child_conversation(pool, ctx.conversation_id)
            .await
            .ok()
            .flatten()
            .is_some()
            || Session::find_by_id(pool, ctx.conversation_id)
                .await
                .ok()
                .flatten()
                .is_some_and(|session| session.delegation_call_id.is_some());

    let (label, content) = if is_delegated_child {
        ("Dimo Delegated Child", DELEGATED_CHILD_INSTRUCTIONS)
    } else if cli_first_active {
        (
            "Dimo Orchestration",
            TOP_LEVEL_ORCHESTRATION_CLI_INSTRUCTIONS,
        )
    } else {
        ("Dimo Orchestration", TOP_LEVEL_ORCHESTRATION_INSTRUCTIONS)
    };

    vec![InternalPromptBlock {
        plugin_id: ORCHESTRATION_PLUGIN_ID.to_string(),
        label: Some(label.to_string()),
        content: content.to_string(),
        priority: Some(10),
    }]
}

/// Register the global async `before_turn` orchestration instruction injector.
pub fn install_orchestration_before_turn_hook<F>(pool: SqlitePool, delegation_enabled: F)
where
    F: Fn() -> bool + Send + Sync + 'static,
{
    let enabled = Arc::new(delegation_enabled);
    conversations::register_async_before_turn_hook(move |ctx| {
        let pool = pool.clone();
        let enabled = enabled.clone();
        async move { build_orchestration_before_turn_blocks(&pool, &ctx, enabled()).await }
    });
}
