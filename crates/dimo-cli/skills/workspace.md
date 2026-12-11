# Dimo CLI — Host Lifecycle, Agents, Worktrees, Files & Terminals

Always pass `--json` for structured agent output. Use `@<file-path>` or `-` (stdin) for large multiline payloads.

## Host Lifecycle (`open`, `serve`, `host`)

| Command | Purpose |
| :--- | :--- |
| `dimo status --json` | Check Host reachability, `runtime-endpoint.json`, CLI PATH install & caller context. |
| `dimo open [--headless] [--wait-timeout <s>]` | Launch Dimo Desktop (or headless `dimo-server`) if unreachable and wait until healthy (exit 10 on timeout). |
| `dimo serve [--port N] [--lan \| --local] [--rotate-token]` | Start headless Host via sibling `dimo-server` (forwards stdio & exit code). |
| `dimo host login \| logout \| status` | Manage Dimo cloud-relay identity via sibling `dimo-server`. |
| `dimo host pairing [--preset companion\|workstation] [--ttl 30m\|1h\|6h\|1d\|7d\|30d]` | Generate device pairing code. |
| `dimo host tunnel list \| add-url <url> [--label <name>] \| remove-url <id>` | Manage custom Host tunnel endpoints. |

## Coding Agent Discovery (`agent`)

| Command | Purpose |
| :--- | :--- |
| `dimo agent list [--all] [--refresh]` | List available/installed coding agent IDs, engine mode (Native/ACP), and auth status. |
| `dimo agent models <agent-id> [--refresh]` | List exact provider model IDs, default model, and reasoning/effort controls for `--model`. |
| `dimo agent detail <agent-id>` | Inspect agent binary path, version, runtime mode, and diagnostics. |
| `dimo agent install <agent-id> [--yes]` | Install an agent via Host Registry (falls back to sibling `dimo-server install` offline). |

## Managed Worktrees (`worktree`)

| Command | Purpose |
| :--- | :--- |
| `dimo worktree status` | Current conversation worktree status. |
| `dimo worktree switch <branch\|path\|root> [--strategy ...] [--prompt <t>]` | Switch conversation worktree at turn end. |
| `dimo worktree list [--project <id>] [--limit <n>]` | List managed worktrees across all or one project. |
| `dimo worktree show <id\|current>` | Inspect worktree metadata and branch details. |
| `dimo worktree create --project <id> --branch <b> [--base-ref <r>] [--agent <a>] [--prompt <t>]` | Create a managed worktree (optionally starting an agent session in one call). |
| `dimo worktree rm <id> [--force]` | Archive and remove a managed worktree. |
| `dimo worktree git-status [id\|current]` | Structured modified/staged/untracked file list. |
| `dimo worktree diff [id\|current] [--file <path>]` | Workspace diff summary or single-file diff. |
| `dimo worktree ps [--limit <n>] [--project <id>]` | Compact orchestration overview across active worktrees, sessions, workers & terminals. |

## Workbench Editor Files (`file`)

| Command | Purpose |
| :--- | :--- |
| `dimo file open <path> [--line N] [--column N] [--workspace <id>] [--focus]` | Open a file tab in Workbench UI (background by default; `--focus` activates). |
| `dimo file diff <path> [--staged] [--workspace <id>] [--focus]` | Open a file diff tab in Workbench UI. |
| `dimo file open-changed [--mode edit\|diff\|both] [--workspace <id>] [--focus]` | Open all changed files in the workspace for review. |

## Live PTY Terminals (`terminal`)

| Command | Purpose |
| :--- | :--- |
| `dimo terminal list [--workspace <id>]` | List live Host-managed PTY terminals. |
| `dimo terminal create [--workspace <id>] [--title <t>] [--command <cmd>]` | Create a persistent terminal in a workspace. |
| `dimo terminal read <terminal-id> [--lines N]` | Read bounded, `SecretScanner`-redacted terminal snapshot. |
| `dimo terminal send <terminal-id> [--text <str\|@file\|->] [--enter] [--interrupt]` | Send input or Ctrl+C interrupt to a live terminal. |
| `dimo terminal wait <terminal-id> --for exit\|idle\|pattern [--pattern <re>] [--timeout <s>]` | Block until terminal exits, goes idle, or matches regex. |
| `dimo terminal close <terminal-id>` | Close a managed terminal. |
