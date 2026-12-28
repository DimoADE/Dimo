# Dimo CLI — Bot v2 Items, Workers, Memory, Automations & Groups

Always pass `--json` for structured output. Coordinator-only commands return exit code `3` when invoked from a Bot Worker session.

## Persistent BotItems

| Command | Flags & Notes |
| :--- | :--- |
| `dimo item create --title <t> [--summary <s\|@file>] [--priority low\|normal\|high\|urgent] [--status open\|working\|needs_you\|waiting] [--group <gid>] [--parent <pid>]` | Create a persistent BotItem to track non-trivial work. |
| `dimo item update <item_id> --version <n> [--title <t>] [--summary <s\|@file>] [--status open\|working\|needs_you\|waiting\|done\|dismissed] [--priority <p>] [--needs-you-reason <r>]` | Update a BotItem using optimistic locking (`--version`). On exit code `5`, re-run `dimo item list --json` to read the latest version. |
| `dimo item list [--status <s>] [--limit <n>]` | List BotItems owned by this Bot (read-only; available to Coordinator & Workers). |
| `dimo item resolve <item_id> --version <n> [--summary <s\|@file>] [--status done\|dismissed]` | Shorthand to mark a BotItem `done` (or `dismissed`). |

## Observable Bot Workers

| Command | Flags & Notes |
| :--- | :--- |
| `dimo worker dispatch --item <id> --prompt <text\|@file>` | Optional: `--role <label>`, `--project <pid>`, `--env <eid>`, `--worktree new\|existing\|root\|scratch`, `--worktree-path <p>`, `--branch <b>`, `--agent <a>`, `--model <m>`, `--wake always\|settled_only\|silent`, `--grant <binding_id>` (repeatable). |
| `dimo worker batch-dispatch --file <spec.json\|->` | Dispatch 1..16 Workers in parallel from a JSON spec (`{ "workers": [...] }` or JSON array). |
| `dimo worker inspect <worker_run_id>` | Inspect live status, progress phase, recent turn summaries, and pending questions. |
| `dimo worker steer <worker_run_id> --message <text\|@file>` | Send a follow-up steering instruction to a running or paused Worker. |
| `dimo worker respond <worker_run_id> --payload <json\|@file>` | Answer a blocked Worker's pending permission/question request within mode ceiling. |
| `dimo worker cancel <worker_run_id> [--reason <text>]` | Cancel an active Worker and clean up its temporary worktree if safe. |
| `dimo worker transfer <worker_run_id> --to-bot <bot_id> [--note <text\|@file>]` | Transfer Worker ownership from one Bot to another (see `dimo skills get handoffs`). |

## Bot Memory & Automations

| Command | Flags & Notes |
| :--- | :--- |
| `dimo bot memory read [--path <rel>] [--target memory\|soul\|topic\|archive\|journal\|snapshot] [--topic <slug>]` | Read scoped Bot Home memory (fenced against prompt injection). |
| `dimo bot memory write --content <text\|@file> [--path <rel>] [--target memory\|topic\|journal] [--op add\|replace\|remove\|append] [--section <h>] [--topic <slug>] [--match <text>]` | Write or update Bot Home memory (enforces SecretScanner and line caps). |
| `dimo bot memory search <query> [--topic <slug>] [--limit <n>]` | Search Bot Home memory and topic docs. |
| `dimo bot automation list` | List built-in and custom scheduled/event automations for this Bot. |
| `dimo bot automation upsert --file <spec.json\|->` | Create, update, enable, or pause a Bot automation (`--name`, `--prompt`, `--cron`, `--timezone`, `--enabled` also supported). |
| `dimo bot automation delete <automation_id>` | Delete a custom Bot automation (pause built-ins via `upsert` with `enabled: false`). |

## Bot & Group Management

| Command | Flags & Notes |
| :--- | :--- |
| `dimo bot list` / `dimo bot get <bot_id>` | List or inspect Bot v2 records via `HostCommandRegistry`. |
| `dimo bot notify --message <text\|@file> [--title <t>] [--level info\|success\|warning\|error] [--group <gid>] [--bot <id>] [--respect-focus]` | Send an active desktop notification to the user (auto-infers Bot/Group room from session context). Bot replies are silent by default; call only when user attention is genuinely needed. |
| `dimo bot create --name <n> [--agent <a>] [--model <m>] [--persona <text\|@file>]` | Create a Bot record. |
| `dimo bot update <bot_id> [--name <n>] [--agent <a>] [--model <m>] [--status active\|paused\|archived]` | Update a Bot record. |
| `dimo group list` / `dimo group get <group_id>` / `dimo group create --name <n>` / `dimo group update <group_id> [--name <n>]` | Manage multi-Bot GroupSpaces. |
| `dimo space list [--space <id\|name>]` / `dimo space read <id\|name> [--since-seq <n>] [--limit <n>]` / `dimo space post <id\|name> --message <text\|@file> [--to <nick>...]` | Collaborate across BotSpaces (1v1 Bot-to-Bot DM) and GroupSpaces (including groups you are not a member of). |

## Common Pitfalls
- Never pass plaintext API keys or passwords into `bot memory write`; SecretScanner rejects and redacts them.
- Call `dimo bot notify` sparingly (completed background work, actionable blockers, or explicit user reminders)—not on routine replies.
- Always pass `--version <n>` on `dimo item update`. Exit code `5` means another update won the race—re-read and retry.
- Prefer `--prompt @brief.md` on Windows for multiline Worker briefs containing quotes or `%VAR%`.
- Use `dimo status --json`, `dimo search <query> --json`, `dimo ask ...`, `dimo agent-context --json`, and `dimo skills installed --json` for runtime diagnostics, history lookup, structured user clarification, and skill discovery.
