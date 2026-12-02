---
name: pulse-automation-architect
description: Pulse event automation architecture and rule authoring. Use when wiring webhooks, platform events (GitHub, Jira, Feishu), timers/SLAs, custom SDK events, thread subscriptions, or choosing between Session, Bot, Group, User, and Workflow targets.
---

# Pulse Automation Architect

Author deterministic, loop-safe event rules on Dimo's Pulse engine using `pulse_*` tools from `Dimo-superagent-mcp`. For multi-step DAGs mixing ephemeral Sessions and persistent Bots, use `pulse-workflow-author`.

## Built-in Pulse MCP Tools (`Dimo-superagent-mcp`)

- `pulse_catalog_inspect`: Inspect configured event sources, schemas, active rules, and connector health.
- `pulse_event_define`: Register or update a custom event type schema.
- `pulse_event_emit`: Emit a structured `EventEnvelope` (`source`, `event_type`, `payload`, `thread_key`).
- `pulse_timer_schedule`: Schedule a one-shot delayed timer or inactivity SLA event.
- `pulse_rule_propose_or_save`: Create, propose, or update a `PulseRuleSpec` (temporal schedules, webhook/connector triggers, `GateFilterAst`, `PulseTargetSpec`, `evalMode`, `enabled`). Untrusted contexts remain `draft`/`shadow` until user approval.
- `pulse_rule_dry_run`: Replay or simulate a rule against sample or recent events without firing side effects.
- `pulse_thread_subscribe`: Bind a `thread_key` directly to an active Session or Bot owner so follow-up replies route without re-running broad triage rules.

## Authoring Sequence

1. **Inspect catalog**: Call `pulse_catalog_inspect` to verify active source IDs, event types, existing rules, and target Bot/Group/Workflow IDs.
2. **Draft with anti-loop guards**: Choose the smallest receptor from the matrix below, attach `{ "op": "not_bot_actor" }` on external platform/chat sources, and start in `evalMode: "observe"`.
3. **Dry-run & save**: Validate matching with `pulse_rule_dry_run`, then persist with `pulse_rule_propose_or_save`. Fix every validation violation in a single pass.
4. **Promote `observe` -> `auto`**: After verifying zero false positives, update the rule to `evalMode: "auto"` and `enabled: true` via `pulse_rule_propose_or_save`.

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
- `once`: ISO-8601 UTC `fireAt` (or `pulse_timer_schedule`).
- `interval`: `everySeconds >= 5` + optional `jitterSeconds`.
- `inactivity_sla`: Matches `threadKeyPrefix` and fires when `timeoutSeconds >= 10` elapses without any `expectedEventTypes`.

## Anti-Loop Hygiene

1. Always include `{ "op": "not_bot_actor" }` on chat/issue/PR rules (`feishu`, `jira`, `github`).
2. Preserve `thread_key` (`<platform>:<id>`) when calling `pulse_event_emit`; Pulse enforces `MAX_HOP_COUNT = 5`.
3. Set `debounceMs` on noisy webhooks, `mailboxPolicy: "coalesce_batch"` on digest Bots, and `claimExclusive: true` on IM triggers.
4. Set `subscribeThread: true` or call `pulse_thread_subscribe` so follow-up human replies route directly to the active owner.
