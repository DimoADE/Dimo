# Dimo CLI — Cross-Agent, Bot-to-Bot & Session-to-Bot Handoffs

Dimo supports three distinct, first-class handoff primitives. Pick the exact command matching the ownership transition:

## 1. Workspace Session -> Bot (`dimo session hand-to-bot`)
Promote an interactive workspace conversation into an observable Bot Worker owned by a Bot Coordinator:

```bash
dimo session hand-to-bot <conversation_id> --bot <bot_id> [--title "Fix auth regression"] [--note "Finish regression tests and merge"] --json
```

- Calls Host command `bot_v2.session_hand_to_bot`.
- Preserves the existing conversation history, git worktree, and branch.
- Creates (or links) a `BotItem` and observable `BotWorkerRun` under `<bot_id>` so the Bot's Coordinator dock tracks it live.
- Duplicate handoff of a session already owned by the same Bot fails with exit code `5` (`conflict`).

## 2. Bot Worker -> Another Bot (`dimo worker transfer`)
Transfer an active or waiting Bot Worker from its current Bot Coordinator to another Bot:

```bash
dimo worker transfer <worker_run_id> --to-bot <target_bot_id> [--note "Security Bot: please review and sign off"] --json
```

- Calls Host command `bot_v2.worker_transfer`.
- Atomically revokes the previous Bot's worker token scope, reassigns ownership to `<target_bot_id>`, and notifies both Bots via `HostEventBus`.
- Same-Bot transfer is rejected with exit code `2` or `5`.

## 3. Session Fork / Merge-Back / Agent Transfer (`dimo session transfer`)
Fork a session to another coding agent, or merge a structured summary back into a target conversation:

```bash
# Fork to a different coding agent
dimo session transfer <conversation_id> --to-agent codex [--title "Review with Codex"] --json

# Merge summary back into a parent or sibling conversation
dimo session transfer <source_conversation_id> --action merge_back --to-session <target_conversation_id> [--summary @summary.md] --json
```

- Calls MCP tool `thread_transfer`.
- Default `--action` is `fork` when `--to-agent` is supplied, or `merge_back` when `--to-session` is supplied.

## Handoff Best Practices
- Always inspect current state first (`dimo worker inspect <id> --json` or `dimo session read <id> --json`) before handing off.
- Include a concise `--note` explaining what is already verified and what remains so the receiving Bot/agent avoids duplicate work.
- Use `--idempotency-key <uuid>` when retrying a handoff after a transient timeout.
