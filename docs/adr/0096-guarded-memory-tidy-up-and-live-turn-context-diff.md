---
status: accepted
date: 2026-11-30
title: Guarded Memory Tidy-Up Automation and Live Turn-Context Diff Injection
scope: crates/bots, crates/pulse, crates/server, electron
---

# Guarded Memory Tidy-Up Automation and Live Turn-Context Diff Injection

## Context

Legacy member memory review triggered ad-hoc after 30 messages with `AllowAlways` tool auto-approval, lacked loss bounds, undo snapshots, or re-add guards, and only injected persona/memory on turn 1—leaving long-running Bot sessions blind to subsequent edits in `SOUL.md`, `MEMORY.md`, or connectors.

## Decision

1. **Four-Tier File Memory with Prompt-Injection Data Fences**:
   - Memory is organized into `SOUL.md` (L0 persona & `## Never`), `MEMORY.md` (L1 hot index: undated pinned rules + `[YYYY-MM-DD]` dated facts, soft cap 80 lines / hard cap 120 lines), `memory/topics/<slug>.md` (L2 topic files), and `memory/journal/YYYY-MM.md` + `memory/archive.md` + `artifacts/` + `collection/` (L3).
   - Memory injected into prompts is wrapped in non-instruction data fence tags (`<untrusted_memory_data>`) with forged-tag stripping.
2. **Built-In `builtin:memory-tidy-up` Pulse Automation**:
   - Every Bot ships with a built-in Pulse automation (`automations/memory-tidy-up.json`, default daily 03:00, configurable model/schedule) running **strictly tool-free** inference to propose structured memory consolidation diffs.
   - Rust Host enforces deterministic commit guards before atomic write:
     - **Stale Hash Guard**: `sha256(MEMORY.md)` must match pre-run snapshot.
     - **Undated Rule Protection**: undated rules in `MEMORY.md` may never be removed or archived automatically.
     - **Loss Cap**: archived/deleted fraction must satisfy `loss_ratio <= 0.25`.
     - **14-Day Re-Add Guard**: deleted or archived fingerprints stored in `memory/readd-guard.json` are blocked from re-insertion for 14 days.
     - **Owner Decision Salvage**: explicit user corrections from recent turns are surfaced as high-priority candidates.
     - **One-Click Undo**: pre-run snapshots persist in `memory/undo/<run-id>.json` and `memory_tidy_runs`.
3. **Built-In `builtin:look-around` & Power-Aware Scheduling**:
   - Optional read-only `builtin:look-around` automation surfaces deduplicated `Suggestion` cards without taking mutating actions and auto-pauses after 3 consecutive failures.
   - Electron `powerMonitor` notifies `crates/pulse` on wake so missed tidy-up runs and expired rate-limit timers coalesce cleanly.
4. **Live Turn-Context Diff Injection**:
   - `LiveTurnContextTracker` hashes `SOUL.md`, `MEMORY.md`, `connectors.json`, and topology state in `.dimo/context-state.json`. On turn 2+, unchanged state incurs 0 tokens; changes inject a compact `<bot_context_delta>` block without restarting the session.

## Consequences

- Memory maintenance is autonomous, auditable, reversible, and immune to runaway tool execution or catastrophic drift.
- Detailed guard thresholds and schema contracts live in [docs/specs/dimo-bot-v2.md](../specs/dimo-bot-v2.md).
