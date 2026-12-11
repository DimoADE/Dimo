# Dimo CLI — Multi-Agent Orchestration, Sessions, Projects & Worktrees

Always pass `--json` for machine-readable output. Pass large or multiline prompts with `--prompt @path/to/brief.md` or `--prompt -` (stdin) to avoid OS command-line quoting or length limits.

## Environment Discovery, Diagnostics & Search

| Command | Purpose |
| :--- | :--- |
| `dimo status` | Inspect Host connectivity, `runtime-endpoint.json`, CLI PATH install status, and active caller context (`conversationId`, `botId`, `product`). |
| `dimo search <query> [--project <id>] [--workspace <id>] [--limit <n>] [--offset <n>]` | Full-text search across conversation history. |
| `dimo agent-context` | Machine-readable JSON index of all CLI domains, subcommands, key flags, exit codes, and skill topics. |
| `dimo skills installed` | List built-in CLI skill topics and disk-installed skills (`~/.dimo/skills` and common agent directories). |
| `dimo env capabilities [--query <q>] [--refresh] [--env <id>]` | List available local/remote agents, models, modes, and mode ceiling. |
| `dimo env links [--query <q>]` | List paired remote Dimo Hosts (`environment_id`). |
| `dimo env topology [--include-offline] [--include-unavailable]` | Single-call aggregate snapshot of hosts, projects, and ready agents. |

## Tasks (One-Shot Delegations)

| Command | Flags & Notes |
| :--- | :--- |
| `dimo task delegate --agent <a> --prompt <text\|@file>` | Optional: `--role <r>`, `--project <pid>`, `--model <m>`, `--provider <id>`, `--isolation shared\|worktree`, `--branch <b>`, `--base-ref <ref>`, `--mode async\|wait`, `--timeout <sec>`, `--env <eid>`. |
| `dimo task status <task_id> [--wait] [--timeout <sec>]` | Inspect run status, worktree, pending requests, and result. Use `--wait` or rely on async push wakes; never poll in a tight loop. |
| `dimo task cancel <task_id> [--reason <text>]` | Cancel a preparing or running delegated task and roll back temporary worktrees. |

## Durable Sessions (Threads)

| Command | Flags & Notes |
| :--- | :--- |
| `dimo session launch --agent <a> [--prompt <text\|@file>]` | Optional: `--project <pid>`, `--scratch`, `--title <t>`, `--worktree root\|worktree\|existing_worktree`, `--branch <b>`, `--base-ref <ref>`, `--worktree-path <p>`, `--model <m>`, `--runtime-mode approval_required\|full_access`, `--interaction-mode default\|plan`, `--batch-file <spec.json\|->`. |
| `dimo session list [--project <pid>] [--workspace <wid>] [--status <s>] [--query <q>] [--limit <n>]` | List durable conversations and metadata. |
| `dimo session read <conversation_id> [--limit <n>] [--max-chars <n>] [--tail] [--item-id <id>...]` | Read conversation metadata, recent turns, or full historical item IDs. |
| `dimo session send <conversation_id> --message <text\|@file> [--mode enqueue\|steer]` | Send a follow-up instruction. Always pass `--idempotency-key <uuid>` when retrying. |
| `dimo session wait <conversation_id> [--timeout <sec>] [--after-sequence <n>]` | Block cleanly until turn completion or sequence advance. |
| `dimo session cancel <conversation_id> [--reason <text>]` | Interrupt an in-flight turn. |
| `dimo session info [<conversation_id>] [--max-messages <n>]` | Inspect metadata and recent turns of the current or referenced conversation. |
| `dimo session create [--agent <a>] [--role <rid>] [--title <t>] [--prompt <text\|@file>]` | Create a durable first-class conversation in the current workspace. |
| `dimo session pending <conversation_id> [--respond <json\|@file>]` | Read or answer pending permission / question requests on a child session. |

## Projects & Worktrees

| Command | Flags & Notes |
| :--- | :--- |
| `dimo project list [--query <q>]` | List registered projects. |
| `dimo project read <project_id>` | Inspect project repos, default branch, and active worktrees. |
| `dimo project create --path <dir> [--name <n>] [--branch <main>]` | Register an existing local directory as a Dimo Project. |
| `dimo project clone --url <git_url> --dest <dir> [--name <n>] [--branch <b>]` | Clone a repository and register it as a Dimo Project. |
| `dimo worktree status` | Inspect the current conversation's worktree binding and sibling worktrees. |
| `dimo worktree switch <branch\|path\|root> [--strategy new_worktree\|existing_worktree\|root] [--base-ref <ref>] [--prompt <text\|@file>]` | Switch this conversation to a new/existing worktree or project root cleanly at turn end. |

## Operational Rules
- Always call `dimo env capabilities --json` before picking non-default models or remote hosts.
- Use `--idempotency-key <uuid>` on `session send`, `session launch`, and `task delegate` so retries never duplicate work.
- Check `dimo feedback check --json` before major architectural turns to catch user steering notes.
