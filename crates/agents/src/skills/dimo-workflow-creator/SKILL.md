---
name: dimo-workflow-creator
description: Design, edit, validate, publish, inspect, and debug Dimo *.dimo-workflow.json DAGs with the native `dimo workflow` CLI.
---

# Dimo Workflow Creator

Use this Skill when the user asks to create or change a Dimo Workflow. The source artifact is the fact. An in-memory graph, a Studio screenshot, or a conversation outline is not.

Invoke all workflow operations through `dimo workflow <subcommand> --json` (pass JSON payloads via `--file @<path>` or `--file -` stdin; run `dimo skills get workflow` for a full flag sheet).

## Source artifact

1. Inspect existing workflows with `dimo workflow catalog [--project <pid>] --json`, or create one `*.dimo-workflow.json` file either project-relative or below `~/.dimo/workflows/`.
2. Read an existing artifact with `dimo workflow read <path> --json` before editing and keep its CAS `revision` (`sha256:<hex>`).
3. Save with `dimo workflow write <path> --file @def.json --expected-revision <sha256:...> --json` or declaratively with `dimo workflow patch <path> --file @ops.json --expected-revision <sha256:...> --json`. On exit code `5` (CAS conflict), re-read via `dimo workflow read <path> --json` and reconcile. Never overwrite blindly.

## Graph rules

- Model nodes as durable steps, not as Agents. An Agent Step owns one child Conversation; retries and continuation add Turns to that same Conversation.
- Give every step a stable kebab-case ID. Encode ordering only through `dependsOn`. Never create a cycle or reference a missing step.
- Use `inputBindings` and JSON Pointers for data flow.
- `outputSchema` is embedded into the prompt and strictly validated against the step's parsed JSON output before completion or downstream binding resolution succeeds.
- Select `executorProfileId`, `modeOverride`, and `configOverrides` from the Agent's native session controls. Do not invent Workflow-specific permission modes.
- Omit scheduling metadata unless the user asks for a workspace-isolation strategy. Use `completionPolicy: manual` only when the user wants a confirmation gate after the Agent Step.

## Debug versus publish

Save and validate (`dimo workflow validate <path> --json` or `dimo workflow validate --file @def.json --json`) before any test.

- `dimo workflow debug <path> [--input @in.json] --json` tests the current unpublished source through a hidden durable snapshot. It must not publish a version or retarget an Automation.
- Later debug attempts pass `--run <parent_run_id>` (and `--from-step <step_id>` to isolate a node or rerun a selected branch while keeping unchanged completed ancestors).
- `dimo workflow publish <path> [--definition-id <id>] --json` creates an immutable visible version, and only when the user asks for a release.
- `dimo workflow start <definition_version_id> [--workspace <workspace_id>] [--input @in.json] --json` runs a published version against a real Dimo workspace ID.
- `dimo workflow inspect <run_id> --json` inspects run state, step statuses, artifacts, candidates, and pending approvals.

## Pause, continue, review & approve

- `dimo workflow pause <run_id> --json` stops the DAG without failure; `dimo workflow resume <run_id> --json` resumes it.
- `dimo workflow step pause <run_id> --step <step_id> --json` then `dimo workflow step continue <run_id> --step <step_id> [--note "..."] --json` intervene in one node Conversation. Any intervened Turn needs `dimo workflow step accept <run_id> --step <step_id> [--candidate <id>] --json` before downstream execution.
- A manual Agent Step's confirmation node is a Studio projection, not a definition step or dependency.
- `dimo workflow step review <run_id> --step <step_id> --decision <retry|accept|skip> [--note "..."] --json` resolves a step that is explicitly `needs_review`.
- `dimo workflow approve <run_id> --approval <approval_id> --decision approve|reject [--note "..."] --json` resolves a pending `UserGate` approval.
- `dimo workflow cancel <run_id> [--reason "..."] --json` is permanent termination. Pause is the default reversible stop.

## Do not

- Do not edit database records or invent version IDs.
- Do not copy credentials into source files.
- Do not treat Studio as a second source of truth.
- Do not publish in order to "just test".
