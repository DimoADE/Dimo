# Unified Dimo CLI, Plugin CLI Extension Seam & Progressive Skill Specification

> **Status**: Normative Specification (Canonical Architecture)
> **Scope**: `crates/dimo-cli`, `crates/dimo-mcp`, `crates/delegation-proto`, `crates/application`, `crates/plugins`, `crates/agents`, `crates/server`, `packages/plugin-contract`, `packages/plugin-cli`, `plugins/computer-use`, `electron/`, `scripts/`, `frontend/`
> **Related ADRs**: [ADR-0031](../adr/0031-llm-mediated-delegation-and-ampersand-agent-mentions.md), [ADR-0048](../adr/0048-full-trust-plugin-execution-model.md), [ADR-0054](../adr/0054-host-family-distribution-and-client-surfaces.md), [ADR-0055](../adr/0055-official-product-mcp-activation.md), [ADR-0058](../adr/0058-session-auxiliary-capability-honesty.md), [ADR-0069](../adr/0069-everything-is-a-plugin-platform.md), [ADR-0078](../adr/0078-host-command-registry-single-seam.md), [ADR-0087](../adr/0087-dedicated-agent-engine-first-acp-fallback.md), [ADR-0090](../adr/0090-electron-thin-shell-and-desktop-sidecar.md), [ADR-0091](../adr/0091-sqlite-single-authority-conversation-projection.md), [ADR-0094](../adr/0094-bot-coordinator-and-observable-multi-worker-execution.md), [ADR-0095](../adr/0095-per-bot-connector-binding-and-loopback-mcp-relay.md)

---

## 1. Executive Summary & Architectural Motivation

Dimo previously split CLI and agent tooling across four separate surfaces:
1. **`Dimo-superagent-mcp` / `dimo-mcp`** (95 stateful MCP tools injected into coding agents),
2. **`dimo-server`** (Host daemon startup, cloud-relay login, tunnels, pairing, and agent installs),
3. **`dimo-plugin`** (`@dimoai/plugin-cli` Node authoring toolchain separate from Host plugin runtime controls), and
4. **Plugin-owned MCP servers** (such as `plugins/computer-use`'s 18 desktop automation tools).

Using stateful MCP for Dimo's own internal product capabilities and fragmenting CLI entrypoints created four systemic problems:

1. **Protocol & Lifecycle Fragility**: Long-lived coding agent sessions maintain stateful MCP connections initialized once at session start. Any sidecar rebuild, flag mismatch, idle disconnect, port rebind, or bearer token expiry aborted the session.
2. **Engine-Specific MCP Injection Drift**: Each agent engine expects a different MCP schema and transport configuration.
3. **Context Window Bloat**: Injecting dozens of JSON tool schemas at session start consumed tens of thousands of tokens even when unused.
4. **Fragmented Entrypoints**: Humans and coding agents had to learn separate CLIs (`dimo`, `dimo-server`, `dimo-plugin`) and separate MCP namespaces (`computer_*`, `google_*`, `slack_*`, `linear_*`, `github_*`).

### Core Decision: Single Public `dimo` CLI + Plugin `cli.command` Seam + Progressive Skills

Dimo converges **all** product, Host, plugin-toolchain, connector, and plugin-contributed CLI workflows behind **one public `dimo` executable** using a **CLI-first, Hybrid-Layered** model (default mode: `hybrid_cli_first`):

1. **Internal Product & Workbench Capabilities → Native `dimo` CLI + Progressive Skills**: Orchestration, Bot v2 Workers, sessions, worktrees, IDE files, PTY terminals, agent/model discovery, built-in browser, Pulse automation, Workflow DAGs, and native SaaS connectors (`google`, `slack`, `linear`, `github`) execute through `dimo` calling `dimo-server` (`POST /api/v1/call/{command}` & `/internal/companion`).
2. **Host Lifecycle & Plugin Authoring → Transparent Sibling Delegation**: `dimo` stays a small, `<15 ms` cold-start Rust binary. Heavy Host daemon commands (`dimo serve`, `dimo open`, offline `dimo host ...`) transparently delegate to sibling `dimo-server`; local plugin authoring commands (`dimo plugin init|validate|build|test|dev|reload|pack|toolchain`) delegate to the bundled `plugin-cli` Node toolchain.
3. **Plugin-Contributed CLI Commands → `cli.command` Host Seam Under `dimo x`**: Official and third-party v4 plugins (starting with `plugins/computer-use`) register CLI subcommands declaratively via the `cli.command` contribution kind and execute strictly under the isolated `dimo x` prefix—zero plugin-ID hardcoding in Host or `dimo-cli`, zero ability to modify official commands or hijack other plugins.
4. **Synchronous Human Questions → Agent-Native Protocols (with `dimo ask` CLI Fallback)**: Structured user questions use each engine's native interactive protocol (`AskUserQuestion`, Codex `requestUserInput`, ACP `QuestionRequest`) with `dimo ask` available as a CLI fallback.
5. **Secret & Credential Collection → Async Non-Blocking Host Cards**: `dimo bot offer` / `dimo secret offer` persists an inline Vault/OAuth card and exits immediately; plaintext secrets never enter model context or child env vars.
6. **External Third-Party Tools & No-Shell Fallbacks → Scoped MCP**: MCP is reserved strictly for third-party user/Bot MCP servers (`POST /mcp/bot/{bot_id}` per ADR-0095) and compatibility fallback for non-shell clients (`qa_mock`) or `agent_tooling_mode = mcp_legacy`.

```mermaid
flowchart TD
    Caller["Human Terminal / Coding Agents (Claude, Codex, Antigravity, Muse, ACP)"] --> CLI["dimo / dimo.exe (lightweight Rust CLI, <15 ms cold start)"]

    CLI --> Spec["Declarative CommandSpec\n(single source for args, --help, agent-context --json)"]

    CLI -->|"1. Official Product & Workbench Commands\n(agent, worktree, file, terminal, browser, bot,\nworker, session, pulse, workflow, connector, plugin runtime)"| Transport["HostClient\n(Local IPC / Loopback HTTP + Bearer + SecretScanner + 7 Exit Codes)"]
    CLI -->|"2. Plugin CLI Commands (Option A)\ndimo x <ns> <subcmd> | dimo x <pub>/<id> <subcmd>"| Transport
    CLI -->|"3. Host Daemon & Offline Ops\ndimo open | serve | host ..."| ServerBin["Sibling sidecar: dimo-server\n(exec / transparent stdio & exit forwarding)"]
    CLI -->|"4. Plugin Local Authoring\ndimo plugin init|validate|build|test|dev|pack"| PluginCli["Bundled Node Toolchain\n(plugin-cli/dist/cli.js)"]

    Transport --> Auth["Scoped Lifetime-Bound Token Validator"] --> Registry["HostCommandRegistry (crates/application)"]

    Registry --> Native["Native Host Services\n(Workspaces, Terminals, Browser, Agents,\nConnectors Vault, Bots, Pulse, Workflows)"]
    Registry -->|"plugin_cli_catalog / plugin_cli_invoke\n(Zero Plugin Privilege)"| ExtReg["CliExtensionRegistry (crates/plugins)\nImmutable Snapshot + Fail-Closed Collision Map"]
    ExtReg --> PluginRT["Enabled v4 Plugin Runtime\n(Plugin's own Managed MCP or Worker Handler,\ne.g. computer-use: dimo x computer ...)"]
    Registry --> Bus["HostEventBus"] --> UI["Electron / Web Workbench UI\n(File/Diff Tabs, Worker Dock, Offer/CLI Cards)"]
```

---

## 2. Preserved Architectural Invariants

Every core invariant in [`AGENTS.md`](../../AGENTS.md) is preserved and reinforced:

| Invariant | Guarantee |
| :--- | :--- |
| **Single-Seam Rust Host + Electron Thin Shell** (ADR-0078, ADR-0090) | `dimo` calls the exact same `HostCommandRegistry` and `HostEventBus` seam as Electron Desktop and Remote clients—zero duplicate business logic in CLI or Electron. |
| **Dedicated Agent Engine First, ACP Fallback** (ADR-0087) | All coding agents remain routed through `crates/agents` + `crates/conversations`; `crates/executors` remains workspace shell scripts only. |
| **SQLite Single-Authority Conversations** (ADR-0091) | Conversation history, `bot_items`, `bot_worker_runs`, `conversation_relations`, and delegation views remain authoritative in SQLite. |
| **Full-Trust v4 Plugins with Zero Host Privilege** (ADR-0048, ADR-0069) | Official plugins (including `plugins/computer-use`) use the exact same `cli.command` contract as third-party plugins—zero plugin-ID special cases in `crates/dimo-cli` or `crates/server`. |
| **Zero Secret Exposure to Model Context** (ADR-0095) | Connector OAuth tokens, API keys, and Vault credentials remain inside Host `CredentialVault`, refresh automatically on Host, and never appear in CLI env vars or stdout. |

---

## 3. Hybrid Layering Boundary

Every product and plugin capability maps to one target layer:

| Layer | Mechanism | Scope & Authority |
| :--- | :--- | :--- |
| **L1: Official `dimo` CLI + Progressive Skills** | Native `dimo` binary (`--json`) | Host lifecycle (`open`/`serve`/`host`), Agent discovery (`agent`), Workbench (`worktree`/`file`/`terminal`/`project`), Orchestration (`session`/`task`/`env`), Bot v2 (`item`/`worker`/`bot`/`group`/`space`), Built-in Browser (`browser`), Pulse (`pulse`), Workflows (`workflow`), Built-in SaaS Connectors (`connector`/`google`/`slack`/`linear`/`github`), Plugin runtime & authoring (`plugin`), Meta (`status`/`search`/`agent-context`/`skills`/`cli`), Feedback & Approvals (`feedback`/`approval`). |
| **L2: Plugin CLI Extension Seam (`dimo x`)** | `cli.command` contribution + `plugin_cli_invoke` | Official and third-party plugin CLI commands strictly namespaced under `dimo x <namespace>` / `dimo x <publisher>/<plugin-id>` (first official consumer: `plugins/computer-use` → `dimo x computer ...`). |
| **L3: Agent-Native Interactive Protocol** | Engine-native ask/permission hooks (`dimo ask` fallback) | `ask_user_question` → Claude `AskUserQuestion`, Codex `requestUserInput`, ACP `QuestionRequest`, or `dimo ask`. |
| **L4: Async Non-Blocking Host Card** | `dimo secret offer` / `dimo bot offer` | `request_secret` / connector OAuth → persists inline Vault/Connector card and exits immediately; Host wakes the turn on user submission. |
| **L5: Scoped MCP (Retained)** | Loopback Relay & Fallback `dimo-mcp` | Third-party user/Bot MCP servers (`POST /mcp/bot/{bot_id}`) and fallback for non-shell clients (`qa_mock`) or `agent_tooling_mode = mcp_legacy`. |

---

## 4. Native Binary Architecture, Packaging & Declarative `CommandSpec`

### 4.1 Binary & Delegation Topology

1. **`crates/dimo-cli` (`dimo` / `dimo.exe`)**:
   - Lightweight, stateless single-shot Rust executable (`< 15 ms` cold start, no SQLx/SQLite/Axum runtime).
   - Executes Host commands via `HostClient` (`POST /api/v1/call/{command}` & `/internal/companion`), embeds version-locked skill guides via `include_str!`, and redacts all outputs via `SecretScanner`.
   - Delegates heavy Host daemon operations (`dimo serve`, `dimo open`, offline `dimo host`) to sibling `dimo-server(.exe)` in the same directory as `current_exe()`.
   - Delegates local plugin authoring (`dimo plugin init|validate|build|test|dev|reload|pack|toolchain`) to the bundled `@dimoai/plugin-cli` (`resources/plugin-cli/cli.js` in packaged builds, `packages/plugin-cli/dist/cli.js` in dev) via `node`, preserving stdio and exit code.
2. **`crates/server` (`dimo-server` / `dimo-server.exe`)**:
   - Remains the internal sidecar binary spawned by Electron (`dimo-server --desktop`) and by `dimo serve` / `dimo open`. No longer documented as a separate user-facing CLI.
3. **`packages/plugin-cli` (`dimo-plugin`)**:
   - Bundled as `dimo`'s authoring backend; standalone npm `dimo-plugin` remains a thin deprecated alias for external package consumers.
4. **`crates/dimo-mcp` (`dimo-mcp` / `dimo-mcp.exe`)**:
   - Retained strictly as compatibility fallback for external MCP clients, no-shell sandboxes, non-CLI engines (`qa_mock`), and `agent_tooling_mode = mcp_legacy`.

### 4.2 Declarative `CommandSpec` Single Source of Truth

All official `dimo` domains, subcommands, positional arguments, flags (typed as `Bool | String | U64 | Payload`), aliases, repeatability, examples, and notes live in a single declarative registry (`crates/dimo-cli/src/spec.rs`). Three consumers read from this single table with zero drift:

1. **Argument Parser (`args.rs`)**: Automatically resolves boolean vs. value vs. repeatable flags per command—eliminating manual `is_boolean_flag` sync bugs.
2. **Help Renderer (`--help` / `dimo help <domain> [subcmd]`)**: Generates exact per-domain and per-subcommand usage directly from `CommandSpec` (and appends active `dimo x` plugin namespaces when Host is reachable).
3. **Machine Discovery (`dimo agent-context --json [--domain <name>]`)**: Emits full per-command machine-readable schemas (`schemaVersion`, `commandCount`, `commands[]` with `command`, `path`, `aliases`, `summary`, `usage`, `flags`, `repeatableFlags`, `positionalArgs`, `examples`, `notes`, `exitCodes`), merged dynamically with `plugin_cli_catalog` plugin commands under `dimo x`.

### 4.3 Sidecar Bundling, Dev Isolation & Automatic PATH Provisioning

| File | Bundling Role |
| :--- | :--- |
| `scripts/stage-host-sidecars.js` | Stages `dimo`, `dimo-server`, `dimo-mcp`, and `plugin-cli` into `electron/resources/bin/` and `electron/resources/plugin-cli/`. |
| `scripts/watch-host-sidecars.js` & `scripts/run-backend-dev.js` | Compiles `dimo`, `dimo-server`, and `dimo-mcp` in the same cargo invocation so binary versions never skew during `pnpm run dev`. |
| `electron/electron-builder.yml` & `scripts/package-host-family.js` | Packages `dimo(.exe)` + `dimo-server(.exe)` + `plugin-cli` inside Desktop installers (NSIS, DMG, AppImage/DEB) and standalone server archives. |

- **Child-Process Injection**: `crates/agents` prepends the active build's sidecar bin directory to every child agent and terminal `PATH` and sets `DIMO_CLI_BIN=<abs-path-to-dimo(.exe)>` (always native `.exe` on Windows—never `.cmd`/`.bat`). Dev sessions stay strictly isolated from installed production instances.
- **Startup Global PATH Registration**: On `dimo-server` boot, a non-blocking task checks `dimo cli status --json` and runs `dimo cli install --json` (without `--force`) when `!installed || stale` and `!conflict` (atomic symlink on macOS/Linux; hardlink/copy + User `PATH` on Windows; skipped in tests or when `DIMO_SKIP_CLI_AUTO_INSTALL=1`).

---

## 5. Official CLI Command Contract & Complete Surface

### 5.1 Global Flags, Output Envelope, Payload Safety & Exit Codes

**Global flags** (accepted before or after subcommands):
- `--json`: Structured JSON envelope `{ ok, data, meta }` / `{ ok: false, error }` (default when stdout is non-TTY; recommended for all agent calls).
- `--pretty`: Human-readable table/Markdown output (default on TTY).
- `--env <environment-id>`: Target a paired remote Host (`local` by default).
- `--idempotency-key <id>` / `--retry-launch <id>`: Replay-safe `OperationId` forwarded to `HostCommandRegistry`.
- `--timeout <seconds>`: Override request or wait timeout.
- `-h, --help` / `-V, --version`: Help and version.

**Payload Safety**:
- Every text/JSON payload flag (`--prompt`, `--message`, `--content`, `--payload`, `--text`, `--file`) accepts `@<file-path>` or `-` (stdin) so large multiline UTF-8 payloads never hit Windows 32 KB `CreateProcess` limits or shell quoting corruption.
- Sensitive input commands (`browser type`, `dimo x computer type`, etc.) additionally accept `--value-stdin` (read value from stdin without exposing it in `argv`) or `--secret-ref <ref>` (Host Vault substitution).

**Standard `--json` Envelope & Deterministic Exit Codes**:

| Exit Code | Code / Meaning | Agent Recovery Guidance |
| :---: | :--- | :--- |
| `0` | Success (`{ ok: true, data, meta }`) | Parse `data`. |
| `1` | General runtime/internal error | Inspect `error.message` & `error.retryable`. |
| `2` | Invalid arguments or schema violation | Fix flags/payload using `error.violations` or `--help`. |
| `3` | Unauthorized / forbidden / scope violation | Caller lacks scope (e.g. Worker calling Coordinator command, ungranted connector service, or archived Bot). Do not retry. |
| `4` | Resource or capability not found | Re-list resources or verify plugin/connector is installed and enabled. |
| `5` | Conflict / optimistic lock / URL guard / namespace collision | Re-read latest version/URL, or disambiguate conflicting `dimo x` namespace via canonical `dimo x <publisher>/<id>`. |
| `10` | Host unreachable or OS sandbox blocked (`DIMO_SANDBOX_TRANSPORT_BLOCKED`) | Surface sandbox/connectivity diagnostic or fall back to scoped MCP. |

### 5.2 Complete Official Domain Tree

#### A. Host Lifecycle, Discovery & Agent Inspection *(Core + P0)*
| Domain & Subcommands | Purpose | Host / Runtime Binding |
| :--- | :--- | :--- |
| `dimo status` | Host connectivity, `runtime-endpoint.json`, CLI PATH install, active caller context | `HostClient` + `BrokerMessage::Ping` |
| `dimo open [--headless] [--wait-timeout <s>]` | Launch Dimo Desktop (or headless `dimo-server`) if unreachable and wait until healthy | Sibling Desktop / `dimo-server` + health poll |
| `dimo serve [--port N] [--lan \| --local] [--rotate-token]` | Start headless Host and print console status, token, and addresses | Sibling `dimo-server serve ...` |
| `dimo host login \| logout \| status \| pairing [--preset] [--ttl]` | Cloud relay sign-in/out, host identity, and device pairing codes | HostCommand (online) / `dimo-server` (offline) |
| `dimo host tunnel list \| add-url <url> [--label] \| remove-url <id>` | Manage custom tunnel endpoints | `dimo-server tunnel ...` |
| `dimo agent list [--all] [--refresh]` | List installed/available Agent IDs, engine mode (Native/ACP), and auth readiness | `agent_management_bar` + `agent_capability_catalog` |
| `dimo agent models <agent-id> [--refresh]` | List valid provider model IDs, default model, and reasoning/effort options for `--model` | `agent_capability_catalog` + `agent_model_provider_catalog` |
| `dimo agent detail <agent-id>` | Inspect binary path, version, configuration, and diagnostics | `agent_management_detail` |
| `dimo agent install <agent-id> [--yes]` | Install an agent CLI via Registry | `agent_registry_add_and_install` / `dimo-server install` |
| `dimo search <query> [--project <id>] [--workspace <id>] [--limit <n>]` | Full-text search across conversation history | `conversation_search` |
| `dimo agent-context [--domain <name>]` | Full machine-readable command schema (official + active `dimo x` plugin commands) | `CommandSpec` + `plugin_cli_catalog` |
| `dimo skills list \| installed \| get <topic>` | Progressive version-locked Markdown guides and installed disk skills | Embedded `crates/dimo-cli/skills/*.md` |
| `dimo cli status \| install \| uninstall` | Global terminal PATH registration management | Local filesystem / OS PATH |

#### B. Workbench: Worktrees, Editor Files, Terminals & Projects *(Core + P0)*
| Domain & Subcommands | Purpose | Host Binding |
| :--- | :--- | :--- |
| `dimo worktree status \| switch <branch\|path>` | Current conversation worktree status and turn-end switching | `worktree_status` / `worktree_switch` |
| `dimo worktree list [--project <id>] [--limit <n>]` | List managed worktrees with branch, path, and active session status | `get_workspaces` / `get_project_workspaces` |
| `dimo worktree show <id\|current>` | Inspect worktree metadata, git branch status, and child sessions | `get_workspace` + `get_workspace_branch_status` |
| `dimo worktree create --project <id> --branch <b> [--base-ref <r>] [--agent <a>] [--prompt <t>]` | Create a managed worktree (optionally launching an agent session in one call) | `create_workspace` (+ optional `conversation_create`) |
| `dimo worktree rm <id> [--force]` | Archive and remove a managed worktree | `delete_workspace` |
| `dimo worktree git-status [id\|current]` | Structured modified/staged/untracked file list | `get_workspace_git_status` |
| `dimo worktree diff [id\|current] [--file <path>]` | Workspace diff summary or single-file diff | `get_workspace_file_diffs` |
| `dimo worktree ps [--limit <n>]` | Compact orchestration overview across active worktrees, sessions, workers, and terminals | `workspace_ps` |
| `dimo file open <path> [--line N] [--column N] [--workspace <id>] [--focus]` | Open a file tab in Workbench UI (background by default; `--focus` activates) | `ui.open_file` → `HostEventBus` |
| `dimo file diff <path> [--staged] [--workspace <id>] [--focus]` | Open a file diff tab in Workbench UI | `ui.open_diff` → `HostEventBus` |
| `dimo file open-changed [--mode edit\|diff\|both] [--workspace <id>] [--focus]` | Open all changed files in the workspace for human review | `ui.open_changed_files` → `HostEventBus` |
| `dimo terminal list [--workspace <id>]` | List live Host-managed PTY terminals | `agent_list_live_terminals` |
| `dimo terminal create [--workspace <id>] [--title <t>] [--command <cmd>]` | Create a persistent terminal in a workspace | `create_terminal` |
| `dimo terminal read <terminal-id> [--lines N]` | Read bounded, `SecretScanner`-redacted terminal snapshot | `terminal_snapshot` |
| `dimo terminal send <terminal-id> --text <str> [--enter] [--interrupt]` | Send input or Ctrl+C interrupt to a live terminal | `terminal_send` |
| `dimo terminal wait <terminal-id> --for exit\|idle\|pattern [--pattern <re>] [--timeout <s>]` | Block until terminal exits, goes idle, or matches regex | `terminal_wait` |
| `dimo terminal close <terminal-id>` | Close a managed terminal | `close_terminal` |
| `dimo project list \| read \| create \| clone` | Manage registered Dimo projects | Companion / `HostCommandRegistry` |

#### C. Multi-Agent Orchestration, Sessions & Bot v2 *(Core)*
| Domain & Subcommands | Purpose |
| :--- | :--- |
| `dimo env capabilities \| links \| topology` | Host capabilities, paired remote links, and Bot workspace topology |
| `dimo task delegate \| status \| cancel` | One-shot delegated tasks |
| `dimo session launch \| list \| read \| send \| wait \| cancel \| transfer \| hand-to-bot \| info \| create \| pending` | Durable agent sessions, history inspection, steering, waiting, cross-agent transfer, and Session → Bot handoff |
| `dimo item create \| update \| list \| resolve` | Bot v2 persistent work items with optimistic locking (`--version`) |
| `dimo worker dispatch \| batch-dispatch \| inspect \| steer \| respond \| cancel \| transfer` | Observable Bot Workers and Bot → Bot worker transfer |
| `dimo bot list \| get \| create \| update \| offer \| google-setup \| memory (read\|write\|search) \| automation (list\|upsert\|delete)` | Bot v2 records, connector offers, Google guided setup, file-first Bot memory, and Bot automations |
| `dimo group list \| get \| create \| update` | Multi-Bot GroupSpaces |
| `dimo space list \| read \| post` | BotSpace and GroupSpace messaging |
| `dimo ask` / `dimo feedback check\|commit` / `dimo approval request` / `dimo secret offer` | Structured user questions, live turn steering feedback, approval gates, and async non-blocking masked secret cards |

#### D. Built-in Browser *(Core + P0 Deepening: 14 → 22 commands)*
All browser commands route through `browser.dispatch` in `HostCommandRegistry`:
- **Navigation & Tabs**: `tabs`, `open <url>`, `navigate <url>`, `close [<tab_id>]`, `prefer <tab_id>`, `profile list|create|set|delete`
- **Inspection**: `snapshot`, `console`, `screenshot [--out <path>]`, `pdf --out <path>`, `annotations` (user-drawn page notes)
- **DOM & Page Actions**: `click`, `hover`, `type` (`--secret-ref` / `--value-stdin`), `press`, `select`, `eval`, `upload --ref <eN> --files <paths>`, `dialog accept|dismiss`, `wait [--selector|--text|--url|--idle]`
- **Session State**: `storage local|session get|set|clear`, `cookie list|get|set|clear`
- **Action Safety Guard**: Mutating actions (`click`, `type`, `press`, `select`, `eval`, `upload`) accept `--expect-url <url-or-prefix>`; if the page navigated away before execution, the Host rejects with `ExitCode::Conflict (5)`.

#### E. Pulse Event Automation & Dual-Primitive Workflows *(Core)*
- `dimo pulse catalog | event-define | event-emit | timer | rule-save | rule-dry-run | subscribe`
- `dimo workflow catalog | read | write | patch | validate | publish | start | inspect | debug | pause | resume | cancel | step | approve` (including local CAS file authoring with `--expected-revision`)

#### F. Built-in SaaS Connectors Read/Write CLI *(P1)*
Reuses the **32 native Rust connector tools** already implemented in [`crates/server/src/connector_providers/`](../../crates/server/src/connector_providers/mod.rs) backed by Host `CredentialVault` automatic OAuth refresh and `SecretScanner` redaction:

- **Universal Host Gateway (`HostCommandRegistry`)**:
  - `connector.list` (`connector.read`): resolves available providers, bound accounts, enabled `selectedServices`, and granted tools for the caller (`x-dimo-bot-id` Bot binding when present, otherwise User Vault bindings).
  - `connector.call` (`connector.call`): `{ provider, tool, arguments, bot_id? }` → verifies provider binding, `selectedServices` scope, and write policy → invokes `connector_providers::call_tool(...)` → audits and redacts response.
- **CLI Surface**:
  - Universal escape hatch (works automatically for any future built-in provider):
    `dimo connector list | tools <provider> | call <provider> <tool> --payload <json|@file|->`
  - First-class ergonomic shortcuts mapped directly to `connector.call`:
    - `dimo google status | mail (search|read|draft|send) | calendar (list|create|update|delete) | drive (search|read) | docs append | sheets (read|update) | contacts search`
    - `dimo slack channels | users | read | post | search`
    - `dimo linear teams | search | get | create | update | comment`
    - `dimo github repos | file | issues | issue-get | issue-create | comment | prs | runs`

#### G. Unified Plugin Management & Authoring (`dimo plugin`) *(P1)*
| Mode | Commands | Execution Path |
| :--- | :--- | :--- |
| **Host Runtime (Pure Rust)** | `dimo plugin list \| info \| enable \| disable \| install \| update \| uninstall \| logs \| doctor \| marketplace \| mcp-status \| invoke \| cli-alias (list\|set\|clear)` | Direct `HostCommandRegistry` (`plugin_control_*`, `plugin_marketplace_*`, `plugin_mcp_status`, `plugin_command_invoke`, `plugin_cli_alias_*`) |
| **Local Authoring (Delegated)** | `dimo plugin init \| validate \| build \| test \| dev \| reload \| pack \| toolchain` | Transparent delegation to bundled `plugin-cli/dist/cli.js` |

---

## 6. Plugin CLI Capability Seam (`cli.command`) — Isolated `dimo x` Design

To let official and third-party v4 plugins expose CLI commands without violating ADR-0069 (zero Host privilege) and without risking command hijacking or silent name collisions, Dimo provides a declarative **`cli.command`** contribution seam governed by **Option A (strict `dimo x` prefix isolation)**.

### 6.1 Security & Namespace Invariants (Non-Negotiable)

1. **Strict Official Top-Level Reservation**:
   - Every top-level `dimo <domain>` slot belongs exclusively to built-in Dimo commands (`RESERVED_OFFICIAL_DOMAINS`, compile-time constant shared by `crates/dimo-cli` and `crates/plugins`).
   - Plugins **never** register top-level commands, **never** modify or shadow official commands, and **never** register into or modify another plugin's namespace.
   - `dimo`'s static top-level router always resolves official domains first; plugin lookup is entered **only** on `dimo x ...`.
2. **Collision-Free Canonical Address (Always Available)**:
   - Every plugin CLI command is permanently addressable by its globally unique v4 plugin identity `(publisher, plugin-id)`:
     ```text
     dimo x <publisher>/<plugin-id> <subcommand> [flags...]
     ```
   - Example: `dimo x dimo/dimo-plugin-computer-use snapshot --window win_1 --json`.
   - Canonical addresses cannot collide across different plugins and never change regardless of what other plugins are installed.
3. **Fail-Closed Short Namespaces Under `dimo x`**:
   - A plugin may request a short `namespace` (pattern `^[a-z][a-z0-9-]{1,31}$`, no `/`, forbidden from matching `RESERVED_OFFICIAL_DOMAINS` or `x`/`ext`):
     ```text
     dimo x <namespace> <subcommand> [flags...]
     ```
     Example: `dimo x computer snapshot --window win_1 --json`.
   - **Uniqueness Rule**:
     - If **exactly one** enabled plugin declares `<namespace>`, `dimo x <namespace>` resolves directly to that plugin.
     - If **two or more** enabled plugins declare the same `<namespace>` and no explicit user override exists, **neither plugin wins (Fail-Closed)**. Invoking `dimo x <namespace> ...` returns `ExitCode::Conflict (5)` with structured conflict details listing every conflicting plugin's canonical `dimo x <publisher>/<plugin-id>` address and the disambiguation command:
       ```text
       dimo plugin cli-alias set <namespace> <publisher>/<plugin-id>
       ```
     - Once pinned by the user, the alias persists in SQLite (`plugin_cli_aliases`) until cleared or until the pinned plugin is disabled/uninstalled.
4. **Self-Owned Binding Enforcement**:
   - A plugin's `cli.command` entries may only bind to MCP tools declared in **that same plugin's** `content.mcp` or Worker handlers in **that same plugin's** worker entrypoint. Cross-plugin bindings and direct Host-internal bindings are rejected at `dimo plugin validate`, import, and runtime invocation.

### 6.2 Manifest & Resource Schema (`kind: "cli.command"`)

`cli.command` is registered in `packages/plugin-contract/catalog/contribution-kinds.v1.json` (regenerated via `node scripts/generate-contribution-kinds.mjs` and reflected in `docs/plugins/contract-bindings.md`).

In `.dimo-plugin/plugin.json`:
```json
{
  "id": "computer-cli",
  "kind": "cli.command",
  "namespace": "computer",
  "resource": "contents/cli/computer.json"
}
```

In `contents/cli/<name>.json`:
```json
{
  "schemaVersion": 1,
  "summary": "Desktop window perception and background automation",
  "commands": [
    {
      "name": "snapshot",
      "summary": "Capture accessibility tree snapshot of a shared window",
      "binding": { "type": "mcp", "tool": "computer_snapshot" },
      "positionals": [],
      "flags": [
        { "name": "window", "type": "string", "required": true, "description": "Shared window target ID" },
        { "name": "max-chars", "type": "u64", "description": "Maximum snapshot character budget" }
      ],
      "examples": ["dimo x computer snapshot --window win_1 --json"]
    },
    {
      "name": "type",
      "summary": "Type text into a shared window or element ref",
      "binding": { "type": "mcp", "tool": "computer_type" },
      "flags": [
        { "name": "window", "type": "string", "required": true },
        { "name": "ref", "type": "string" },
        { "name": "text", "type": "payload", "description": "Literal text, @file, or - (stdin)" }
      ]
    }
  ]
}
```

Supported `binding` variants:
- `{ "type": "mcp", "tool": "<tool_name>" }` — Host ensures the plugin's own Managed MCP runtime is running (`plugin_mcp_ensure_running`) and executes JSON-RPC `tools/call`.
- `{ "type": "worker", "handler": "<handler_name>" }` — Host invokes the plugin's own Worker entrypoint handler via the existing `plugin_command_invoke` pipeline.

### 6.3 Host Seam (`crates/plugins` & `HostCommandRegistry`)

`crates/plugins` maintains an immutable `CliExtensionRegistry` snapshot rebuilt atomically on every plugin Activation Generation transition (enable, disable, reload, update, uninstall, or alias change):

- `canonical_index`: `HashMap<(PluginKey, SubcommandName), ResolvedCliCommand>`
- `namespace_index`: `HashMap<Namespace, NamespaceResolution>` where `NamespaceResolution` is `Unique(PluginKey) | Pinned(PluginKey) | Conflict(Vec<PluginKey>)`

Four generic commands are registered in `HostCommandRegistry`:

| HostCommand | Scope | Behavior |
| :--- | :--- | :--- |
| `plugin_cli_catalog` | `plugin.read` | Returns all active plugin CLI commands, canonical keys, effective `dimo x <namespace>` mappings, and active namespace conflicts (merged into `dimo --help`, `dimo x --help`, and `dimo agent-context --json`). |
| `plugin_cli_invoke` | `plugin.surface` | Accepts `{ target: { kind: "canonical", plugin } \| { kind: "namespace", namespace }, subcommand, arguments }`; enforces Fail-Closed conflict check, validates flags against the plugin's declared schema, executes the plugin's own MCP tool or Worker handler, and redacts output via `SecretScanner`. |
| `plugin_cli_alias_list` | `plugin.read` | Lists user-pinned `dimo x <namespace>` overrides and current conflicts. |
| `plugin_cli_alias_set` / `plugin_cli_alias_clear` | `plugin.write` | Pins or clears explicit namespace ownership for disambiguation. |

### 6.4 First Official Dogfood Consumer: `plugins/computer-use`

`plugins/computer-use` migrates onto `cli.command` with zero Host privilege and zero changes to its native safety kernel:

1. Add `plugins/computer-use/contents/cli/computer.json` declaring all 18 `computer_*` MCP tools under `namespace: "computer"` (`binding.type = "mcp"`):
   - **Perception & Verification**: `apps`, `windows`, `snapshot`, `screenshot`, `verify`
   - **Input & Actions**: `click`, `drag`, `scroll`, `type`, `press-key`, `hold-key`, `set-value`, `invoke-menu`, `restore`
   - **Apps, Windows & Clipboard**: `launch-app`, `set-window-frame`, `clipboard-read`, `clipboard-write`
2. Register `{ "id": "computer-cli", "kind": "cli.command", "namespace": "computer", "resource": "contents/cli/computer.json" }` in [`plugins/computer-use/.dimo-plugin/plugin.json`](../../plugins/computer-use/.dimo-plugin/plugin.json).
3. Update `plugins/computer-use/contents/skills/computer-use/SKILL.md` to invoke `dimo x computer <subcommand> --json` (with `dimo x dimo/dimo-plugin-computer-use <subcommand>` noted as canonical fallback).
4. **Native Safety Unchanged**: [`plugins/computer-use/native/src/commands/computer.rs`](../../plugins/computer-use/native/src/commands/computer.rs) keeps its 5-step gate (master switch → window/app grant → kernel PID/start-time identity check → post-read re-check → panel audit log), Desktop-only window sharing, Never-Share blocklist, and global physical Stop shortcut completely intact.
5. **Graceful Unavailability**: If the user disables or uninstalls `computer-use`, `dimo x computer ...` returns `ExitCode::NotFound (4)` with a clear hint to enable/install the plugin in Settings.

---

## 7. Transport, Identity, Auth & Security Model

### 7.1 Dual Transport with Local IPC Primary

1. **Primary Transport — Local IPC Socket / Named Pipe**:
   - **Windows**: `\\.\pipe\dimo-host-<instance-id>` (ACL restricted to current user SID).
   - **macOS / Linux**: `<runtime_dir>/dimo-host-<instance-id>.sock` (`0600` permissions).
   - Serves the same HTTP/1.1 router over local IPC streams so OS network sandboxes blocking loopback TCP still reach Host.
2. **Fallback Transport — Loopback HTTP**:
   - `http://127.0.0.1:<port>` (discovered via `DIMO_HOST_URL` or `<data_dir>/runtime-endpoint.json`) for containers, WSL2, and remote SSH hosts.

### 7.2 Scoped Lifetime-Bound Session Token (`DIMO_SESSION_TOKEN`)

Every Agent process spawned by Dimo receives a minimal, secret-free environment block:

```text
DIMO_CLI_BIN=<absolute path to dimo(.exe)>
DIMO_IPC_ENDPOINT=<named pipe or unix socket path>
DIMO_HOST_URL=http://127.0.0.1:<port>
DIMO_SESSION_TOKEN=dimo_cst_<256-bit random token>
DIMO_CONVERSATION_ID=<conversation uuid>
DIMO_BOT_ID=<bot id, only for Bot Coordinator / Worker sessions>
DIMO_MANDATE_ORIGIN=<explicit_human | trusted_internal | untrusted_external>
```

**Security Invariants**:
1. **Authoritative Server-Side Claims**: `DIMO_SESSION_TOKEN` resolves server-side to `(role, conversation_id, bot_id, worker_run_id, group_id, delegation_depth, mandate_origin)`. Spoofed env vars cannot escalate privileges.
2. **Lifetime-Bound (No Arbitrary 1-Hour Expiry)**: Tokens stay valid for the full lifetime of the active session/Bot and are revoked immediately on Worker cancel/transfer, Bot pause/archive/delete, conversation delete, or Host shutdown.
3. **Zero Vault Secrets in Child Env**: Connector OAuth tokens and Vault credentials never enter child process env vars.
4. **Live Authorization on Every Call**: Host re-verifies Bot status, connector `selectedServices`, `MandateOrigin`, `MAX_DELEGATION_DEPTH`, and plugin enabled state on every CLI invocation.
5. **Output Secret Redaction**: All CLI responses (including `terminal read`, `connector call`, and `dimo x` plugin outputs) pass through `SecretScanner::redact_text` before writing to stdout.

---

## 8. Per-Engine Shell Sandbox & Approval Policy Matrix

| Engine | Sandbox / Permission Mechanism | Dimo Adaptation | Approval UX Target |
| :--- | :--- | :--- | :--- |
| **Claude Code** | `--allowedTools` / `.claude/settings` / OS sandbox | Inject `Bash(dimo *)` allowlist for managed sessions; exclude `dimo` transport from sandbox network block. | Zero prompts for safe orchestration/read calls; user-governed in manual mode. |
| **Codex** (`codex app-server`) | `sandboxPolicy` + `approvalPolicy` + `execpolicy` | Grant `DIMO_IPC_ENDPOINT`/loopback access in workspace policy; add `dimo` prefix rule in managed `execpolicy`; detect blocks in `codex_sandbox.rs`. | Seamless in `workspaceWrite` and managed Bot sessions. |
| **Antigravity** | Built-in shell approval + workspace sandbox | Prepend `dimo` bin dir to `PATH`; no internal MCP initialization fragility. | Eliminates internal MCP startup and token-expiry failures. |
| **Muse (`muse_code`)** | `--disable-sandbox` vs sandboxed mode | CLI-first enabled alongside Claude, Codex, and Antigravity; receives injected `PATH` + `DIMO_*` env vars. | Zero friction. |
| **ACP Fallback & Non-Shell Agents** | Varies by vendor CLI | Inject `PATH` + env vars universally; non-shell/mock agents (`qa_mock`) or blocked-IPC sandboxes automatically fall back to scoped `dimo-mcp`. | Universal compatibility with zero silent breakage. |

When `dimo` exits with code `10` (`DIMO_SANDBOX_TRANSPORT_BLOCKED`), `crates/agents` logs a structured diagnostic (ADR-0058) and triggers lightweight MCP fallback where configured.

---

## 9. Progressive Skill Architecture & Automatic Provisioning

1. **Built-in CLI-First Skills (Auto-Provisioned on Startup)**:
   - On `dimo-server` boot, `agents::skills::sync_builtin_workflow_pulse_skills()` and `sync_host_multi_agent_skill()` sync Dimo's built-in CLI-first skills (`dimo-cli`, `dimo-bot`, `dimo-browser`, `dimo-chat-visuals`, `dimo-workflow-creator`, `pulse-automation-architect`, `pulse-workflow-author`) into `~/.dimo/skills` and every supported Agent CLI global skill directory.
   - Plugin-provided skills (such as `plugins/computer-use/contents/skills/computer-use`) continue to be provisioned through the standard `content.skill` plugin pipeline and document `dimo x <namespace> ...` invocations.
2. **Embedded Topic Guides (Zero Version Skew)**:
   - Compiled into `crates/dimo-cli/skills/*.md` via `include_str!` and served via `dimo skills get <topic>` (`orchestration`, `workspace`, `bots`, `handoffs`, `browser`, `pulse`, `workflow`, `connectors`, `plugins`).
3. **Contradiction-Free Bot Coordinator Preamble & Live Context Delta**:
   - When CLI-first is active, `<dimo_bot_v2_preamble>` exclusively instructs `dimo` CLI commands; `<bot_context_delta>` (ADR-0096) remains preserved via `before_turn`.

---

## 10. UI Observability & Visualization Parity

| UI Surface | Authoritative Data Source | Parity Guarantee |
| :--- | :--- | :--- |
| **Bot Workers Composer Dock & Inspector Drawer** | SQLite `bot_items` + `bot_worker_runs` + `HostEventBus` | 100% identical across CLI and UI. |
| **Connector Offer, Google Setup, `NeedsYou` & Secret Offer Cards** | SQLite persisted offers + `HostEventBus` | 100% identical and non-blocking. |
| **Subagent & Delegation Cards** (`subagentCardModel.ts`, `hostDelegation.ts`, `dimoCliCardModel.ts`) | Backend semantic `kind = "subagent"` / `meta.subagent` + SQLite `ConversationDelegationView` fallback side rows + `dimoCliCardModel` shell recognizer | Covers native subagents, ACP subagents, CLI delegations (`task delegate`, `worker dispatch`, `worker batch-dispatch`, `session launch/create`), and unclaimed SQLite delegations. |
| **Workbench CLI Activity Chips** (`dimoCliCardModel.ts`) | Shell recognizer for all official domains (`agent`, `worktree`, `file`, `terminal`, `browser`, `connector`, `google`, `slack`, `linear`, `github`, `plugin`, `host`, `serve`, `open`) + `dimo x <ns\|pub/id>` plugin commands | Compact domain/connector/plugin chips + inline screenshot previews for `browser screenshot` and `dimo x computer screenshot`. |
| **Editor File / Diff Tabs** | `HostEventBus` UI intent events (`ui.open_file`, `ui.open_diff`, `ui.open_changed_files`) | Background tab open by default; `--focus` activates the tab. |
| **Status Bar Capability Indicator** (`StatusBarMcp.tsx`) | Host runtime capability state | Clearly separates **Host CLI (`dimo`)**, **Plugin CLI Extensions (`dimo x`)**, and **External MCP Servers** (ADR-0058). |

---

## 11. Runtime Tooling Modes & Rollback Switch

Host config persists `agent_tooling_mode` (default: `hybrid_cli_first`, overridable via `DIMO_AGENT_TOOLING_MODE`):
- `hybrid_cli_first` *(default)*: Injects `dimo` CLI + auto-provisioned Skills for shell-capable CLI-first engines; keeps third-party Bot MCP Relay and automatic `dimo-mcp` fallback for non-shell clients.
- `cli_only_internal`: Disables internal product MCP for all shell-capable agents.
- `mcp_legacy`: Emergency rollback restoring internal `Dimo-superagent-mcp` / `Dimo-bot-mcp` stdio injection.

---

## 12. Phased Delivery & Verification Gates

### Phased Rollout

| Phase | Scope | Core Crates / Packages |
| :--- | :--- | :--- |
| **Phase 1: Unified Entrypoint & `CommandSpec`** | Declarative `CommandSpec` + full `dimo agent-context --json` + `dimo open / serve / host` (converging `dimo-server`) + `dimo agent list\|models\|detail\|install` | `crates/dimo-cli`, `crates/server` |
| **Phase 2: P0 Workbench & Browser Deepening** | Full `dimo worktree` lifecycle + `dimo file open\|diff\|open-changed` + `dimo terminal` + 8 new `dimo browser` ops + `--expect-url` & `--value-stdin` | `crates/dimo-cli`, `crates/application`, `crates/server`, `frontend/` |
| **Phase 3: P1 SaaS Connector CLI** | `connector.list` / `connector.call` in `HostCommandRegistry` + `dimo connector / google / slack / linear / github` reusing `connector_providers/*` | `crates/server/src/connector_providers`, `crates/application`, `crates/dimo-cli` |
| **Phase 4: P1 `dimo plugin` & `cli.command` Seam (`dimo x`)** | `dimo plugin` dual-track convergence (Host runtime + bundled `plugin-cli`) + `cli.command` contribution kind + `CliExtensionRegistry` + `plugin_cli_catalog/invoke/alias` + `plugins/computer-use` migration to `dimo x computer` | `packages/plugin-contract`, `crates/plugins`, `crates/application`, `crates/dimo-cli`, `plugins/computer-use`, `electron/` |

### Mandatory Acceptance Gates

1. **Architecture & Zero-Privilege Gates**: `pnpm run arch:check` (0 violations, `cli.command` marked `ready` with active official dogfood consumer), `pnpm run plugin:no-privilege` (0 plugin-ID references in Host or `dimo-cli`), `pnpm run remote-protocol-schema:check`, and `node scripts/plugin-contract-report.mjs`.
2. **Namespace Isolation & Collision Tests**:
   - Plugin manifest declaring a reserved official domain or non-owned binding fails `dimo plugin validate` and Host import.
   - Two enabled plugins declaring the same `namespace` trigger Fail-Closed `ExitCode::Conflict (5)` on `dimo x <namespace>`, while both canonical `dimo x <publisher>/<plugin-id>` addresses continue working; `dimo plugin cli-alias set` cleanly resolves the short name.
   - Disabling `computer-use` causes `dimo x computer ...` to return `ExitCode::NotFound (4)`.
3. **Security & Isolation Tests**: Spoofed env vars cannot override `DIMO_SESSION_TOKEN` claims; Worker tokens receive `ExitCode::Forbidden (3)` on Coordinator-only commands; connector scope violations receive `ExitCode::Forbidden (3)`; `SecretScanner` asserts zero secret leakage across stdout/stderr.
4. **`CommandSpec` Parity & Windows Payload Stress Tests**: `dimo agent-context --json` matches `CommandSpec` with 0 unknown flags across all skill guides; multiline UTF-8 CJK + JSON + `%PATH%` payloads pass intact via `@file` and `-` stdin through `dimo.exe`.
5. **Engine, Sandbox & UI Regression Suite**: Native + ACP engine matrix tests, `dimoCliCardModel` / `NormalizedConversation` / `StatusBarMcp` Vitest suites, and sidecar bundling checks (`dimo`, `dimo-server`, `dimo-mcp`, `plugin-cli`).
