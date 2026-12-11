# Dimo CLI — Dual-Primitive Workflow DAGs

Always pass `--json`. Always read a workflow source before overwriting so you pass its CAS `expectedRevision` (`sha256:...`).

## Authoring & Catalog

| Command | Flags & Notes |
| :--- | :--- |
| `dimo workflow catalog [--project <pid>]` | List workspace workflow definitions and identify any workflow currently open on the Dimo canvas. |
| `dimo workflow read <path>` | Read a `*.dimo-workflow.json` artifact and its CAS `revision`. |
| `dimo workflow write <path> --file <def.json\|-> [--expected-revision <sha256:...>]` | Validate and atomically save a workflow source artifact. |
| `dimo workflow patch [<path>] --file <ops.json\|-> [--expected-revision <sha256:...>] [--name <n>] [--write\|--no-write]` | Declaratively patch steps/edges (`add_step`, `update_step`, `remove_step`, `connect_steps`, `disconnect_steps`, `apply_preset`) with exhaustive validation. |
| `dimo workflow validate --file <def.json\|->` or `dimo workflow validate <path>` | Exhaustively validate a workflow DAG without persisting. |
| `dimo workflow publish <path> [--definition-id <id>]` | Publish a validated workflow source artifact into the Host runtime catalog. |

## Execution, Debugging & Control

| Command | Flags & Notes |
| :--- | :--- |
| `dimo workflow start <definition_version_id> [--workspace <wid>] [--input <json\|@file>]` | Start a new run of a published workflow version. |
| `dimo workflow inspect <run_id>` | Inspect run state, step statuses, artifacts, candidates, and pending approvals. |
| `dimo workflow debug <path> [--from-step <step_id>] [--run <run_id>] [--input <json\|@file>]` | Run a workflow source in debug mode (`workflow_debug_source`) or replay from a step (`--from-step` -> `workflow_debug_from_step`). |
| `dimo workflow pause <run_id>` | Pause an active workflow run (`workflow_pause_run`). |
| `dimo workflow resume <run_id>` | Resume a paused workflow run (`workflow_resume_run`). |
| `dimo workflow cancel <run_id> [--reason <text>]` | Cancel a running or paused workflow run (`workflow_cancel_run`). |
| `dimo workflow step <pause\|continue\|accept\|review> <run_id> --step <step_id> [--candidate <id>] [--decision <d>] [--note <text>]` | Control individual workflow steps (`workflow_pause_step`, `workflow_continue_step`, `workflow_accept_candidate`, `workflow_review_step`). |
| `dimo workflow approve <run_id> --approval <approval_id> --decision approve\|reject [--note <text>]` | Resolve a `UserGate` approval (`workflow_decide_approval`). |

## Common Pitfalls
- Passing stale `--expected-revision` returns exit code `5` (`conflict`); re-read with `dimo workflow read <path> --json` and re-apply your patch.
- Every `bounded_loop` step must specify `maxIterations`; validation checks the full DAG in a single pass.
- Use `dimo status --json` to verify Host connectivity before publishing/running workflows, `dimo ask` to clarify user intent, and `dimo skills installed --json` to inspect installed workflow/domain skills.
