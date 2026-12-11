# Dimo CLI — Pulse Event Automation

Always pass `--json`. Inspect the live catalog first so event types, source kinds, and target IDs come from workspace state rather than guesswork.

## Command Reference

| Command | Flags & Notes |
| :--- | :--- |
| `dimo pulse catalog [--project <pid>] [--category all\|sources\|schemas\|targets\|presets]` | Inspect configured sources (secrets redacted), event schemas, target Bots/Groups, and Dual-Primitive presets. |
| `dimo pulse event-define --event-type <domain.entity.action> --summary <text> --schema <json\|@file>` | Register or update a custom SDK/internal event JSON Schema (exhaustive validation). |
| `dimo pulse event-emit --event-type <type> --payload <json\|@file> [--thread-key <key>] [--correlation <k>...] [--delivery-id <id>] [--source <id>] [--hop-count <n>]` | Emit a structured custom `EventEnvelope` with loop-guard hop tracking (hard limit <= 5). |
| `dimo pulse timer --file <spec.json\|->` | Schedule a temporal Pulse rule (`cron`, `once`, `interval`, or `inactivity_sla`). Inline flags `--name`, `--temporal <json\|@file>`, `--targets <json\|@file>`, `--eval-mode`, `--id` are also supported. |
| `dimo pulse rule-save --file <spec.json\|->` | Propose or save a Pulse automation rule (respects `MandateOrigin`: untrusted external turns coerce to `draftOnly=true, enabled=false, evalMode=observe`). |
| `dimo pulse rule-dry-run --file <spec.json\|-> [--event <json\|@file>]` | Simulate a Pulse rule against sample events without side effects. |
| `dimo pulse subscribe --thread-key <key> [--action subscribe\|unsubscribe] [--subscriber-kind session\|bot\|group\|workflow] [--subscriber-id <id>] [--subscription-id <id>] [--target <json\|@file>] [--file <spec.json\|->]` | Bind or unbind an external correlation thread key (e.g. `github:org/repo#42`, `jira:PROJ-123`) to a Dimo conversation/Bot/Group/Workflow. |

## Safety & Mandate Rules
- Untrusted external origins (`DIMO_MANDATE_ORIGIN=untrusted_external`) can only create observe-mode draft rules.
- Pass complex rule specs via `--file @rule.json` or stdin (`--file -`) so nested JSON filters are never mangled by shell escaping.
- On schema validation failure (exit code `2`), inspect `error.violations`—Pulse returns all violations in one pass (No Fail-Fast).
- Run `dimo status --json` to inspect your active `mandateOrigin` and Host connectivity, or `dimo agent-context --json` for the complete CLI reference.
