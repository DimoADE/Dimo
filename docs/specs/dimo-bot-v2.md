# Dimo Bot v2 Technical Specification

Normative contract for Dimo's workspace-independent Bot runtime (`crates/bots`), file-first `Bot Home`, Coordinator/Multi-Worker execution model, Per-Bot Connector & Loopback MCP Credential Relay, Guarded Memory Tidy-up automation, and Global Multi-Bot `GroupSpace`.

Governed by [ADR-0093](../adr/0093-bot-home-file-first-directory-and-global-identity.md), [ADR-0094](../adr/0094-bot-coordinator-and-observable-multi-worker-execution.md), [ADR-0095](../adr/0095-per-bot-connector-binding-and-loopback-mcp-relay.md), and [ADR-0096](../adr/0096-guarded-memory-tidy-up-and-live-turn-context-diff.md).

---

## 1. Crate Boundaries & Persistence Authority

- **`crates/bots`**: Core Bot v2 domain (`home`, `items`, `memory`, `connectors`, `group`, `migration`). Depends on `db`, `api-types`, `conversations`, `pulse`, `services`, `utils`, `git`; never depends on `server`.
- **`crates/conversations`**: Execution & projection kernel (`ConversationLaunchService`, `DelegationCompletionReactor`, `DelegationQuestionReactor`, `RemoteMcpForwarder`, `isolated_workspace`).
- **SQLite Single Authority (`20261201000000_bot_v2_core.sql`)**:
  - `bots`: Global Bot registry (`id`, `slug`, `name`, `home_path`, `default_agent_id`, `default_model`, `status`, timestamps).
  - `bot_items`: Persistent work items (`id`, `bot_id`, `group_id`, `parent_item_id`, `title`, `summary`, `status`, `priority`, `source_kind`, `source_ref`, `needs_you_reason`, `needs_you_payload`, `waiting_until`, `waiting_event_topic`, `version`, timestamps).
  - `bot_worker_runs`: 1:N worker executions per `BotItem` (`id`, `item_id`, `bot_id`, `delegation_run_id`, `conversation_id`, `role_label`, `target_environment_id`, `target_project_id`, `worktree_strategy`, `worktree_path`, `git_branch`, `agent_id`, `model_id`, `status`, `progress_phase`, `result_summary`, `error_message`, `handed_over_at`, timestamps).
  - `connector_accounts`: Secret-free metadata for Host Vault credentials (`id`, `provider`, `label`, `vault_key`, `auth_kind`, `status`, timestamps).
  - `bot_connector_bindings`: Per-Bot / Per-Group declarative bindings (`id`, `owner_kind`, `owner_id`, `binding_id`, `connector_kind`, `account_id`, `config_json`, `allowed_tools_json`, `inheritable_by_workers`, `who_can_ask_json`, `enabled`, timestamps).
  - `memory_tidy_runs`: Audit and undo ledger for `builtin:memory-tidy-up` (`id`, `bot_id`, `status`, `pre_hash`, `post_hash`, `loss_ratio`, `diff_summary_json`, `undo_snapshot_path`, `error_message`, timestamps).
  - `group_spaces_v2` & `group_memberships_v2`: Global multi-Bot groups (`home_path`, `governance_mode`, `role: supervisor | lead | member`).

---

## 2. Canonical Home Directory Layouts

### 2.1 Bot Home (`~/.dimo/bots/<slug>/`)

| Path | Authority | Purpose |
| :--- | :--- | :--- |
| `bot.json` | File + SQLite sync | Bot manifest (`id`, `slug`, `name`, `default_agent_id`, `default_model`, `schema_version`). |
| `AGENTS.md`, `CLAUDE.md` | Host-generated | Idempotent engine bootstrap pointers (`<!-- Managed by Dimo Host -->`). |
| `SOUL.md` | File | Persona, scope boundaries, communication style, `## Never` hard constraints. |
| `MEMORY.md` | File | L1 hot memory index (undated pinned rules + `[YYYY-MM-DD]` dated facts; soft cap 80 / hard cap 120 lines). |
| `connectors.json` | File + SQLite sync | Secret-free declarative MCP, IM channel, Pulse source bindings, and `who_can_ask` policy. |
| `memory/topics/<slug>.md` | File | L2 topic deep memory files loaded on demand. |
| `memory/journal/YYYY-MM.md` | File | Append-only interaction/decision journal for distillation. |
| `memory/archive.md` | File | Consolidated/expired items with archive date and reason. |
| `memory/readd-guard.json` | Host-managed | 14-day normalized fingerprints of deleted/archived memory items. |
| `memory/undo/<run-id>.json` | Host-managed | Pre-tidy atomic snapshots (retain latest 30). |
| `skills/<name>/SKILL.md` | File | Per-Bot custom skills auto-mounted into the active engine. |
| `automations/*.json` | File + Pulse sync | `memory-tidy-up.json`, `look-around.json`, custom Pulse rules / workflow references. |
| `artifacts/`, `collection/` | File | Bot/Worker deliverables and curated reference materials. |
| `.dimo/` | Host runtime | `context-state.json`, `look-around-state.json` (excluded from `.dimo-bot.zip` exports). |

### 2.2 Group Home (`~/.dimo/groups/<slug>/`)

Contains `group.json`, `GROUP.md`, `MEMORY.md`, `connectors.json`, `memory/{topics,archive.md}`, `artifacts/`, and `collection/`.

---

## 3. Coordinator / Worker Contract & MCP Tool Surface

Bot Coordinators run with `cwd = ~/.dimo/bots/<slug>/` and receive `<dimo_bot_v2_preamble>` (turn 1) + `<bot_context_delta>` (turn 2+ on change).

| Tool | Purpose |
| :--- | :--- |
| `bot_item_create`, `bot_item_update`, `bot_item_list` | Manage persistent `BotItem` lifecycle with optimistic `expected_version` locking. |
| `worker_dispatch`, `worker_batch_dispatch` | Spawn 1..N observable Workers across `host` (`local` \| paired `environment_id`), `project`, `worktree` (`new_worktree` \| `existing_worktree` \| `root` \| `scratch`), `agent_id`, `model`, `completion_wake` (`always` \| `settled_only`), and optional `connector_grants`. |
| `worker_inspect`, `worker_steer`, `worker_cancel`, `worker_respond` | Inspect live phase/turns, send follow-up instructions, cancel/rollback worktree, or answer blocked requests within `OrchestrationModeLimit` (escalating above ceiling to `BotItem(needs_you)`). |
| `workspace_topology` | Single-call aggregate of paired hosts (`environment_links`), local/remote projects (`project_list`), and ready agents (`orchestrator_capabilities`). |
| `connector_offer` | Emit inline UI card proposing to bind an unassigned connector to this Bot. |
| `memory_read`, `memory_write`, `memory_search` | Scoped Bot Home memory operations respecting data fences and Re-add Guard. |

### Worker Lifecycle & Hand-over

- Status progression: `preparing` -> `running` -> (`waiting_for_input` | `usage_limit_paused`) -> (`completed` | `failed` | `cancelled` | `handed_over`).
- **Usage Limit Pause**: Rate-limited workers transition to `usage_limit_paused` and register a Pulse timer at `reset_at` to resume automatically.
- **Workspace Hand-over**: Promoting a worker transfers its Git worktree + `Conversation` into a top-level user workspace thread, marks `handed_over_at`, and notifies the Bot not to mutate or clean up that worktree.

---

## 4. Per-Bot Connector Isolation & Relay Security Invariants

1. **No Global MCP Injection for Bots**: Bot Coordinators and Bot Workers connect solely to `POST /mcp/bot/:bot_id` on loopback `127.0.0.1` using an ephemeral per-session bearer token.
2. **Protocol-Level Filtering**: `tools/list` exposes only tools permitted by `bot_connector_bindings` (and for Workers, only bindings with `inheritable_by_workers = true` explicitly named in `connector_grants`); unauthorized `tools/call` returns `403`.
3. **Zero Credential Leakage**: Vault secrets are injected inside Rust Host on outbound calls; cross-host `3xx` redirects are never auto-followed; upstream responses/errors pass through `SecretScanner::redact_text`.
4. **IM Bidirectional Loop & `WhoCanAsk`**: Inbound IM messages resolve via `bot_connector_bindings(im_channels)`, enforce `who_can_ask` (`owner_only` | `allowlist` | `allowlist_with_approval` | `open`), post immediate ack reactions, and deliver replies/approvals back through `pulse_outbox`.

---

## 5. Memory Guardrails & Built-In Automations

- **`builtin:memory-tidy-up`** (default enabled, daily 03:00): Runs strictly tool-free inference over `MEMORY.md`, recent journal entries, and salvaged owner decisions. Commit requires all guards: matching `pre_hash`, zero deleted undated rules, `loss_ratio <= 0.25`, Re-add Guard filtering, and persisted `memory/undo/<run-id>.json`.
- **`builtin:look-around`** (default disabled): Strict read-only inspection emitting deduplicated `Suggestion` items; auto-pauses after 3 consecutive failures.
- **Power-Aware Catch-up**: Electron `powerMonitor` resume events trigger coalesced Pulse catch-up for missed tidy-up schedules and expired rate-limit waits.

---

## 6. Global Multi-Bot `GroupSpace`

- Retains three-tier governance (`supervisor` / `lead` / `member`), sequential rounds with early grace detach (`skip_turn`), and Markdown AST `@mention` routing while removing single-workspace coupling.
- Workers dispatched by any member Bot inside a group carry `group_id` and project into the shared Group Items & Workers view.
