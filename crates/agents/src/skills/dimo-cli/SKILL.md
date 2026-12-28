---
name: dimo-cli
description: Unified native `dimo` CLI for Host lifecycle (`open`, `serve`, `host`, `status`), agent & model discovery (`agent`), Workbench (`worktree`, `file`, `terminal`, `project`, `search`), Bot workers/items/groups/spaces, built-in SaaS connectors (`connector`, `google`, `slack`, `linear`, `github`), built-in Browser (`browser`), Pulse & Workflows, Plugins (`plugin`), and isolated Plugin CLI extensions (`dimo x`). Use whenever invoking Dimo product capabilities from the shell.
---

# Dimo CLI (`dimo`)

Invoke all Dimo product capabilities through the unified native `dimo` binary on `PATH` (session auth is injected via `DIMO_SESSION_TOKEN` and `DIMO_BOT_ID` when running inside Dimo).

## Core Rules

- **Always pass `--json`** on operational commands for `{ "ok", "data" | "error", "meta" }` envelopes. Omit `--json` on `dimo skills get <topic>` (returns raw Markdown).
- **Load domain guides on demand**: run `dimo skills get <topic>` (`orchestration`, `bots`, `handoffs`, `browser`, `pulse`, `workflow`, `connectors`, `workspace`, `plugins`) instead of guessing flags.
- **Multiline / large payloads**: pass `@<path>` or `-` (stdin) to `--prompt`, `--message`, `--content`, `--payload`, `--text`, `--body`, and `--file` to avoid shell quoting bugs and OS command-line limits.
- **Retry safety**: pass `--idempotency-key <uuid>` (alias `--retry-launch <uuid>`) on retried mutations (`worker dispatch`, `session launch`, `session send`, `task delegate`, `item create`).
- **Wait asynchronously**: use `dimo session wait <id> --json`, `dimo task status <id> --wait --json`, `dimo terminal wait <id> --for exit|idle|pattern --json`, or Host completion wakes—never poll in tight loops.
- **Exit codes**:
  - `0` — success
  - `1` — runtime / unexpected error
  - `2` — invalid arguments or schema validation error (inspect `error.violations`)
  - `3` — forbidden / scope denied (**stop**; do not retry)
  - `4` — resource not found
  - `5` — version / CAS / CLI namespace conflict (re-read latest state or use canonical `dimo x <publisher>/<plugin-id>`)
  - `10` — transport or OS sandbox blocked (`DIMO_SANDBOX_TRANSPORT_BLOCKED`)

## Quick Reference

### Host Lifecycle, Discovery, Agents & Search
```bash
dimo status --json
dimo open [--headless] [--wait-timeout 15] --json
dimo serve [--local] [args...]
dimo host login|logout|status|pairing|tunnel [args...]
dimo agent list [--all] [--refresh] --json
dimo agent models <agent_id> [--provider <id>] [--refresh] --json
dimo agent detail <agent_id> --json
dimo agent install <agent_id> [--yes] --json
dimo agent-context [--domain <name>] --json
dimo search "<query>" [--workspace <id>] [--limit 20] --json
```

### Workbench: Worktrees, Files, Terminals & Projects
```bash
dimo worktree ps [--project <id>] [--limit 50] --json
dimo worktree list [--project <id>] --json
dimo worktree show [<id>|current] --json
dimo worktree create --project <id> --branch <name> [--base-ref <ref>] [--agent <id> --prompt @brief.md] --json
dimo worktree rm <id> [--force] --json
dimo worktree git-status [<id>] [--repo <id>] --json
dimo worktree diff [<id>] [--file <path>] [--repo <id>] --json
dimo worktree status --json
dimo worktree switch <branch> --strategy new_worktree --json

dimo file open <path> [--line <n>] [--column <n>] [--focus] --json
dimo file diff <path> [--staged] [--focus] --json
dimo file open-changed [--mode edit|diff|both] [--focus] --json

dimo terminal list [--workspace <id>] --json
dimo terminal create [--workspace <id>] [--command "<cmd>"] [--cwd <path>] --json
dimo terminal read <terminal_id> [--lines 100] --json
dimo terminal send <terminal_id> --text "<cmd>" --enter --json
dimo terminal wait <terminal_id> --for exit|idle|pattern [--pattern "<regex>"] --timeout 30 --json
dimo terminal close <terminal_id> --json

dimo project list --json
dimo project read <project_id> --json
```

### Built-in SaaS Connectors (`google`, `slack`, `linear`, `github`)
```bash
dimo connector list [--provider <p>] --json
dimo connector tools <google|slack|linear|github> --json
dimo connector call <provider> <tool> --payload @args.json --json

dimo google status|mail|calendar|drive|docs|sheets|contacts ... --json
dimo slack status|channels|users|read|post|search ... --json
dimo linear status|teams|search|get|create|update|comment ... --json
dimo github status|repos|file|issues|issue-get|issue-create|comment|prs|runs ... --json
```

### Plugins & Isolated Plugin CLI Extensions (`dimo x`)
```bash
dimo plugin list|info|enable|disable|install|update|uninstall|logs|doctor|marketplace|mcp-status ... --json
dimo plugin cli-alias list|set <ns> <publisher/plugin-id>|clear <ns> --json
dimo plugin init|validate|build|test|dev|reload|pack|toolchain ...   # local authoring track

dimo x list --json                                                  # list active plugin CLI namespaces
dimo x <namespace> <subcommand> [--flag val] --json                 # e.g. dimo x computer windows --json
dimo x <publisher>/<plugin-id> <subcommand> [--flag val] --json     # collision-free canonical address
```

### Bot Items, Workers, Bots, Groups & Spaces
```bash
dimo item create --title "Fix auth race" --priority high --json
dimo item update <item_id> --version <n> --status working --json
dimo item list [--status open] --json
dimo item resolve <item_id> --version <n> --summary @summary.md --json

dimo worker dispatch --item <item_id> --prompt @brief.md --worktree new --wake settled_only --json
dimo worker batch-dispatch --file @workers.json --json
dimo worker inspect|steer|respond|cancel|transfer <worker_run_id> ... --json

dimo bot list|notify|offer|google-setup|memory|automation ... --json
dimo group list --json
dimo space list|read|post ... --json
```

### Sessions, Tasks, Environments, Built-in Browser, Pulse & Workflows
```bash
dimo env capabilities|topology|links --json
dimo session launch|list|read|send|wait|cancel|transfer|hand-to-bot ... --json
dimo task delegate|status|cancel ... --json

dimo browser tabs|open|navigate|close|snapshot|console|screenshot|prefer|click|hover|type|press|select|eval --json
dimo browser upload|dialog|wait|storage|cookie|pdf|profile|annotations ... --json

dimo pulse catalog|rule-dry-run|rule-save|event-emit ... --json
dimo workflow catalog|read|patch|validate|debug|publish|start ... --json
```

### Human Interaction, Secrets, CLI Setup & Progressive Guides
```bash
dimo ask --file @question.json --json
dimo approval request --title "Run migration" --summary @plan.md --json
dimo secret offer --key api_key --label "API Key" --reason "Connect service" --json
dimo feedback check|commit ... --json

dimo cli status --json
dimo cli install
dimo skills list --json
dimo skills get <orchestration|bots|handoffs|browser|pulse|workflow|connectors|workspace|plugins>
```
