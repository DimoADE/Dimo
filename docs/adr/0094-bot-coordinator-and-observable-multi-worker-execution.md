---
status: accepted
date: 2026-11-30
title: Bot Coordinator and Observable Multi-Worker Execution Model
scope: crates/bots, crates/conversations, crates/server, frontend
---

# Bot Coordinator and Observable Multi-Worker Execution Model

## Context

Previously, Dimo Bot sessions executed directly inside a single project directory using `MemberWriteAccess::WriteIsolated` for isolation, while `install_orchestration_before_turn_hook` skipped Bot/Space sessions. As a result, Bots acted as single-threaded local coding sessions rather than decomposing tasks and dispatching observable workers across projects, worktrees, and paired remote hosts.

## Decision

1. **Strict Coordinator / Worker Separation**:
   - A Bot Coordinator runs with its working directory fixed to its `Bot Home` (`~/.dimo/bots/<slug>/`). It plans, clarifies, decomposes multi-step work, manages `BotItem` state, dispatches Workers, synthesizes results, and handles lightweight direct replies or `Bot Home` operations.
   - Codebase edits, builds, tests, deep repo analysis, and remote host work execute in dedicated **Task Workers** running in target project Git worktrees (default `new_worktree`) or remote paired hosts. Legacy Bot seat `WriteIsolated` / `WriteSerialized` modes are retired.
2. **First-Class `BotItem` & `BotWorkerRun` Projections**:
   - Every non-trivial task is persisted in `bot_items` (`open | working | needs_you | waiting | done | dismissed`) with optimistic locking (`version`).
   - Every dispatched worker is persisted in `bot_worker_runs` (`preparing | running | waiting_for_input | usage_limit_paused | completed | failed | cancelled | handed_over`) and maps 1:1 to an observable `Conversation` timeline (`conversation_id`, optional `target_environment_id`).
3. **Reuse Existing Orchestration Engine as Primary Powertrain**:
   - `BotWorkerOrchestrator` wraps `ConversationLaunchService` (two-phase worktree preparation + rollback), `DelegationCompletionReactor` (coalesced push wakeups), `DelegationQuestionReactor` (monotonic `OrchestrationModeLimit` escalation to `NeedsYou`), and `RemoteMcpForwarder` (cross-host shadow tracking).
   - Bot sessions receive `<dimo_bot_v2_preamble>` with a compact `workspace_topology` snapshot and first-class MCP tools (`bot_item_*`, `worker_dispatch`, `worker_batch_dispatch`, `worker_inspect`, `worker_steer`, `worker_cancel`, `worker_respond`, `workspace_topology`).
4. **Usage-Limit Recovery & Workspace Hand-over**:
   - Rate-limited workers transition to `usage_limit_paused` and schedule a Pulse recovery timer instead of failing immediately.
   - Users can open any Worker's live timeline from the Bot workbench, steer it directly, or invoke **Hand-over** to promote its worktree and conversation into a top-level user workspace thread.

## Consequences

- Bots naturally parallelize multi-repo, multi-engine, and cross-host tasks while giving users complete visibility and control over every Worker.
- Normative state machines, tables, and MCP tool schemas live in [docs/specs/dimo-bot-v2.md](../specs/dimo-bot-v2.md).
