---
name: pulse-automation-architect
description: Pulse event automation architecture and rule authoring via the native `dimo pulse` CLI. Use when wiring webhooks, platform events (GitHub, Jira, Feishu), timers/SLAs, custom SDK events, thread subscriptions, or choosing between Session, Bot, Group, User, and Workflow targets.
---

# Pulse Automation Architect

Author deterministic, loop-safe event rules on Dimo's Pulse engine using `dimo pulse <subcommand> --json` (pass complex JSON specs via `--file @rule.json` or `--file -` stdin; run `dimo skills get pulse` for flag details). For multi-step DAGs mixing ephemeral Sessions and persistent Bots, use `pulse-workflow-author`.

## Built-in Pulse CLI Commands (`dimo pulse`)

- `dimo pulse catalog [--project <pid>] [--category all|sources|schemas|targets|presets] --json`: Inspect configured event sources (secrets redacted), schemas, active rules, target Bots/Groups, and connector health.
- `dimo pulse event-define --event-type <domain.entity.action> --summary "<text>" --schema @schema.json --json`: Register or update a custom event type JSON Schema.
- `dimo pulse event-emit --event-type <type> --payload @event.json [--thread-key <key>] [--correlation <k>...] [--delivery-id <id>] [--source <id>] [--hop-count <n>] --json`: Emit a structured `EventEnvelope` with loop-guard hop tracking.
- `dimo pulse timer --file @timer.json --json`: Schedule a one-shot delayed timer, cron, interval, or inactivity SLA rule (inline `--name`, `--temporal`, `--targets`, `--eval-mode`, `--id` also supported).
- `dimo pulse rule-save --file @rule.json --json`: Create, propose, or update a `PulseRuleSpec` (temporal schedules, webhook/connector triggers, `GateFilterAst`, `PulseTargetSpec`, `evalMode`, `enabled`). Untrusted contexts coerce to `draftOnly=true, enabled=false, evalMode=observe` until user approval.
- `dimo pulse rule-dry-run --file @rule.json [--event @sample.json] --json`: Replay or simulate a rule against sample or recent events without firing side effects.
- `dimo pulse subscribe --thread-key <key> [--rule <id>] [--target @target.json] [--file @sub.json] --json`: Bind a `thread_key` directly to an active Session or Bot owner so follow-up replies route without re-running broad triage rules.

## Authoring Sequence

1. **Inspect catalog**: Run `dimo pulse catalog --json` to verify active source IDs, event types, existing rules, and target Bot/Group/Workflow IDs.
2. **Draft with anti-loop guards**: Choose the smallest receptor from the matrix below, attach `{ "op": "not_bot_actor" }` on external platform/chat sources, and start in `evalMode: "observe"`.
3. **Dry-run & save**: Validate matching with `dimo pulse rule-dry-run --file @rule.json --json`, then persist with `dimo pulse rule-save --file @rule.json --json`. On exit code `2`, inspect `error.violations` and fix every validation violation in a single pass.
4. **Promote `observe` -> `auto`**: After verifying zero false positives, update the rule to `evalMode: "auto"` and `enabled: true` via `dimo pulse rule-save --file @rule.json --json`.

## Receptor Matrix (`PulseTargetSpec`)

| Receptor | Context & Workspace Lifecycle | Choose When | Key Fields |
| :--- | :--- | :--- | :--- |
| **`session`** | `ephemeral_fresh`, `thread_keyed`, or `existing_session`; `isolated_worktree` / `project_root` / `scratch` | Ticket/PR coding, bug repro, CI repair needing clean context and Git worktree isolation | `mode`, `agentId`, `workspaceIsolation`, `subscribeThread`, `promptTemplate` |
| **`bot`** | Persistent Bot Coordinator (`memberId` = Bot ID) rooted at its Bot Home with 4-tier guarded memory and serialized `BotTurnMailbox` | Triage leads, release monitors, QA assistants, or domain Bots accumulating long-term memory across events | `memberId`, `conversationScope` (`fixed_primary` \| `per_thread_topic`), `mailboxPolicy` (`fifo_serial` \| `coalesce_batch` \| `steer_active`), `subscribeThread`, `promptTemplate` |
| **`group`** | Global `GroupSpace` (`spaceId` = Group ID) routed via `GroupRoundScheduler` (`supervisor_led` \| `lead_coordinated` \| `peer_round_robin`) | Cross-functional triage, multi-Bot reviews, or escalations inside a GroupSpace | `spaceId`, `dispatchMode` (`specific_seat` \| `mention_seats` \| `moderator_triage` \| `broadcast_log_only`), `messageTemplate` |
| **`user`** | Direct human attention surface | High-blast-radius sign-off, missing structured inputs, SLA breach alerts, digests | `interactionKind` (`approval` \| `ask_form` \| `notify` \| `digest`), `titleTemplate`, `bodyTemplate`, `formSchema` |
| **`workflow`** | Pinned immutable DAG / Saga (`workflowId` + `pinnedVersion`) | Multi-stage pipelines mixing `bot` coordination, `session` worktrees, `bounded_loop`, or `wait_for_event` | `workflowId`, `pinnedVersion`, `inputTemplate` |

## Deterministic `GateFilterAst` & Zero-Eval Templates

- **Header fast-path first**: Constrain `sourceKinds`, `sourceInstanceIds`, `eventTypes`, and `allowedActors` before adding payload conditions.
- **RFC 6901 JSON Pointers**: Every condition `pointer` starts with `/` (max 128 conditions/rule). Escape `~` as `~0` and `/` in keys as `~1`. Resolves against `envelope.payload` first, then root `envelope`.
- **Linear-time ops**: `eq`, `neq`, `lt`, `lte`, `gt`, `gte`, `contains`, `in_set`, `exists`, `regex` (anchored, non-backtracking), `not_bot_actor`.
- **Template interpolation**: Use `{{event.id}}`, `{{event.type}}`, `{{actor.id}}`, `{{actor.displayName}}`, `{{threadKey}}`, or payload paths (`{{issue.key}}`, `{{/issue/priority}}`). Treat external webhook strings strictly as untrusted data.

## Temporal Rules & SLA Timers

- `cron`: 5- or 6-field `expression` + explicit IANA `timezone` + optional `weekdaysOnly`.
- `once`: ISO-8601 UTC `fireAt` (or `dimo pulse timer --file @timer.json --json`).
- `interval`: `everySeconds >= 5` + optional `jitterSeconds`.
- `inactivity_sla`: Matches `threadKeyPrefix` and fires when `timeoutSeconds >= 10` elapses without any `expectedEventTypes`.

## Anti-Loop Hygiene

1. Always include `{ "op": "not_bot_actor" }` on chat/issue/PR rules (`feishu`, `jira`, `github`).
2. Preserve `--thread-key` (`<platform>:<id>`) when running `dimo pulse event-emit`; Pulse enforces `MAX_HOP_COUNT = 5`.
3. Set `debounceMs` on noisy webhooks, `mailboxPolicy: "coalesce_batch"` on digest Bots, and `claimExclusive: true` on IM triggers.
4. Set `subscribeThread: true` or run `dimo pulse subscribe --thread-key <key> ... --json` so follow-up human replies route directly to the active owner.
