# Dimo 100x Stability & Resource Architecture Specification

Normative engineering specification and topological execution plan for Dimo's three-phase stability, storage, process-supervision, transport, and renderer upgrade (`feat/stability-100x`). Grounded in [`docs/architecture.md`](../architecture.md), [`ADR-0078`](../adr/0078-host-command-registry-single-seam.md), [`ADR-0080`](../adr/0080-windows-desktop-memory-and-performance.md), [`ADR-0090`](../adr/0090-electron-thin-shell-and-desktop-sidecar.md), [`ADR-0091`](../adr/0091-sqlite-single-authority-conversation-projection.md), and [`maiden-skill`](../../.agents/skills/maiden-skill/SKILL.md).

---

## 1. Production Telemetry & Codebase Baseline

Captured from live desktop production telemetry (13-day window), live OS process snapshots, git history, and static codebase audit on `feat/stability-100x` (`8e08ed16e`):

### 1.1 SQLite Storage & WAL Footprint

| Artifact / Table | Measured Value | Root Cause |
| --- | --- | --- |
| `db.sqlite` total size | **3,168 MB** (`freelist = 0.22 MB`, `auto_vacuum = 0`) | Unbounded inline JSON/snapshot bloat with no incremental space reclamation. |
| `conversation_checkpoints` | **1,681.5 MB** across **449 rows** (~3.74 MB/row) | Double-escaped `before_snapshot_json` embedded inside `diff_summary_json.before`. |
| `conversation_events` | **791.4 MB** (incl. **5,668** `available_commands_updated` rows with only **27** distinct payloads = **180.4 MB**) | Repeated full command-catalog JSON snapshots persisted on every turn/bind without deduplication. |
| `conversation_tool_calls` | **286.4 MB** | Unbounded raw tool stdout/stderr and file payloads stored inline in SQLite. |
| `conversation_timeline_rows` | **192.6 MB** (max single row **14.99 MB** at `revision=51354`) | Monolithic timeline snapshot re-serialized on high-revision threads. |
| `db.sqlite-wal` | Exact **128.00 MiB** (`journal_size_limit = 134217728`) | Oversized WAL cap + long-held `ReadPool` snapshots preventing passive/shutdown truncation. |

### 1.2 13-Day Runtime Log & Failure Telemetry

| Failure / Latency Signal | Measured Count / Distribution | Primary Code Origin |
| --- | --- | --- |
| `sqlx::pool::acquire > 2s` | **878×** (`p50 = 4.85s`, `p95 = 10.43s`, `max = 16.30s`) | Reads routed onto `WritePool(1)` via `DBService.pool` alias (`358` references), `CommitVisibilityFence` acquiring writer, and 57 raw `BEGIN IMMEDIATE` blocks. |
| Slow SQL `> 1s` | **181×** total: **47×** `16.5–25.4s` full-table scans returning `0` rows; **98×** slow `COMMIT` up to `16.52s` | T+15s startup `event_folding` 40× full-table scan (`crates/conversations/src/event_folding.rs:271-333`) + 128 MiB WAL checkpoints under contention. |
| Foreign-key `SQLITE_CONSTRAINT_FOREIGNKEY` (`787`) drops | **26×** | Non-atomic or out-of-order parent/child deletes and event projection writes. |
| Checkpoint diff failures | **97×** | Unbounded diff/snapshot work and error propagation on dirty/missing worktrees. |
| ACP session bind latency | **125×** (`p50 = 18.06s`, `p95 = 35.82s`) | Cold subprocess boot + synchronous capability/session handshake on every bind. |
| Multi-worker `worker_batch_dispatch` (4 workers) | **92s** serial | Sequential loop in `handle_worker_batch_dispatch` (`crates/server/src/bot_mcp_tools.rs:900`). |
| Unhandled crashes | **7** crashes in 13 days | Double-panic `Drop` `.lock().unwrap()`, unguarded `decodeURIComponent`/`atob`/`JSON.parse`, missing React ErrorBoundaries, pipe deadlocks. |
| Orphan temp artifacts (`acp-tmp`) | **685.5 MB** / **31,390 files** | No TTL or startup garbage collection for agent temporary files. |

### 1.3 Live Desktop Process Footprint & Codebase Archeology

| Metric | Baseline Measurement |
| --- | --- |
| **Electron Renderer** | **956 MB** RAM / **2,047s** cumulative CPU |
| **Chromium GPU Process** | **490 MB** private memory / **1,090s** cumulative CPU |
| **Electron Main** | **127 MB** RAM / **1,084** OS handles (ephemeral session partition & hidden window leaks) |
| **`dimo-server` Sidecar** | **114 MB** RAM / **56** OS threads (6 loopback TCP listeners) |
| **Git Firefighting Ratio** | **79 / 200** (**39.5%**) recent commits are reactive stability/bugfix patches |
| **Static Audit (`8e08ed16e`)** | **57** raw `sqlx::query("BEGIN IMMEDIATE")` calls across **30** files (`56` production + `1` test); **358** `DBService.pool` references; `arch:check` `I1–I5` at `0` violations / `9` warnings |

---

## 2. Confirmed Architectural Decisions

All three strategic decisions below are approved and binding across Phases 0–2:

1. **Legacy Data Compatibility & Zero-Loss Compaction (Phase 1)**:
   - Compact legacy `conversation_checkpoints` (`1.68 GB`) and `available_commands_updated` (`180.4 MB`) automatically during low-priority idle maintenance, paired with `PRAGMA auto_vacuum = INCREMENTAL` and bounded `PRAGMA incremental_vacuum(N)`.
   - Preserve **100% view and rollback semantics** through dual-read compatibility (`blob_ref` external content-addressed store with transparent fallback to legacy inline JSON until migration completes).
2. **Local Desktop Transport Convergence (Phase 2)**:
   - Collapse the **6 loopback listeners** into **1 multiplexed Axum router** inside `dimo-server`.
   - Upgrade local `Renderer <-> dimo-server` communication to unified **local loopback HTTP/2**, eliminating Chromium's 6-connection HTTP/1.1 head-of-line starvation and deleting the Electron Main `HOST_CALL` UTF-16 double-copy IPC proxy.
3. **Phased Execution Cadence**:
   - **Phase 0 (Stop-the-Bleeding, ~10x stability)**: Zero schema breakage, RAII write transactions, strict read/write pool separation, deadlock/crash elimination, Electron hygiene, idle GPU stop, and CI static gates (`arch:check` `I6`).
   - **Phase 1 (Architectural Core, ~50x stability)**: Hot/cold content-addressed storage, legacy idle compactor, self-healing conversation/turn state machines, `ManagedProcessSupervisor`, and thin zero-idle-GPU renderer.
   - **Phase 2 (Full Convergence, 100x+ stability)**: Single-port HTTP/2 loopback router, 3-tier `HostEventBus` + WS writer actors, MCP fan-out/`DropGuard`, FTS5 external-content search, Web Worker Markdown/Shiki, ACP prewarm pool, and unified Worktree/Artifact GC.

---

## 3. Seven Architectural Pillars

1. **Pillar 1 — SQLite Storage & Pool Hygiene**: Strict compile-time `ReadPool(4)` vs. `WritePool(1)` separation (no `DBService.pool` alias), RAII `WritePool::begin_immediate()` transactions, `16 MiB` WAL cap + `256 MiB` `mmap_size`, periodic passive WAL checkpoints, content-addressed compressed cold blob storage (`~/.dimo/blobs/sha256/...`), `auto_vacuum = INCREMENTAL`, and bounded hot timeline windows.
2. **Pillar 2 — Self-Healing State Machines & Bounded Concurrency**: Explicit monotonic transition tables for turns, binding generations, and delivery receipts; guaranteed delivery of terminal events (`PromptFinished`, `Error`, `PermissionRequested`); never hold mutexes across `.await`; bounded parallel fan-out for `worker_batch_dispatch` and MCP calls; zero `Drop`-path panics.
3. **Pillar 3 — Unified Process & Pipe Supervision (`ManagedProcessSupervisor`)**: All subprocesses (agent engines, plugin workers/exec/runtime, MCP helpers) run under a single supervisor enforcing OS process-tree teardown (Windows Job Objects / Unix process groups), concurrent stdin/stdout/stderr pumps (eliminating pipe buffer deadlocks), stdin-EOF self-termination, and bounded `acp-tmp` lifecycle cleanup.
4. **Pillar 4 — Electron Thin Shell Hardening & Local HTTP/2 Convergence**: Strict `isTrustedLocalHostSender` enforcement on all privileged IPC (`SHELL_INVOKE`, `FS_*`), removal of `allow_preview_asset_scope` arbitrary read bypass, single reusable ephemeral browser partition, removal of hidden Settings window prewarm, deterministic sidecar shutdown (`8s` grace), bounded backoff with permanent-exit stop, and Phase 2 collapse to one HTTP/2 loopback router without `HOST_CALL` proxying.
5. **Pillar 5 — Thin Renderer, Zero-Idle GPU & Off-Main-Thread Compute**: Per-surface and per-row React ErrorBoundaries, defensive parsing (`decodeURIComponent`, `atob`, `JSON.parse`), zero infinite idle CSS animations and Windows `backdrop-filter` eliminations, immediate `WebglAddon` disposal on hide, `display: none` / eviction instead of `visibility: hidden` keep-alives, 1 Hz streaming status clock, and Phase 2 Web Worker Markdown/Shiki rendering.
6. **Pillar 6 — Event Bus Isolation & Prewarmed Agent Runtime**: 3-tier `HostEventBus` (lossless control, coalesced delta, droppable telemetry) with per-socket bounded WS writer actors, external-content FTS5 search, bounded ACP prewarm standby pool, and unified Worktree + Blob + Temp GC.
7. **Pillar 7 — Static Guardrails & Continuous Chaos Verification**: Enforce regression invariants inside existing `scripts/check-arch-invariants.mjs` (`I6`, honoring `maiden-skill`'s 6-check budget and zero standalone governance script bloat) backed by a 4-layer unit, stress, and chaos test harness.

---

## 4. Quantitative Physical Limits & Target SLOs

| Metric | Production Baseline | Phase 0 (~10x) | Phase 1 (~50x) | Phase 2 (100x+) |
| --- | --- | --- | --- | --- |
| `db.sqlite` size (heavy 13d user) | `3,168 MB` | Growth halted (`< +50 MB/wk`) | **`< 250 MB`** (hot DB) + compressed blobs | **`< 150 MB`** (with FTS5 external content) |
| `db.sqlite-wal` steady-state max | `128.00 MiB` | **`<= 16 MiB`** | **`<= 16 MiB`** | **`<= 16 MiB`** |
| `sqlx::pool::acquire` p95 / max | `10.43s` / `16.30s` (`878× > 2s`) | **`< 50 ms`** / `< 250 ms` (`0× > 2s`) | **`< 20 ms`** / `< 100 ms` | **`< 10 ms`** / `< 50 ms` |
| Slow SQL `> 1s` (13d window) | `181×` (`47×` 25s scans, `98×` 16s commits) | **`0`** startup scans; `< 5` commits | **`0`** | **`0`** |
| FK `787` constraint drops | `26×` | `< 5` | **`0`** | **`0`** |
| ACP session bind `p50` / `p95` | `18.06s` / `35.82s` | `<= 15s` / `<= 30s` | `<= 8s` / `<= 15s` | **`< 1.5s`** / **`< 3.0s`** (prewarm pool) |
| 4-worker `worker_batch_dispatch` | `92s` (serial) | **`<= 28s`** (parallel bounded) | **`<= 20s`** | **`<= 8s`** (prewarmed) |
| Idle Renderer RAM / CPU | `956 MB` / `2,047s` | `< 650 MB` / `< 2%` idle CPU | **`< 400 MB`** / **`< 0.5%`** idle CPU | **`< 300 MB`** / **`< 0.3%`** idle CPU |
| Idle GPU Process RAM / CPU | `490 MB` / `1,090s` | `< 200 MB` / **`< 0.5%`** idle GPU | **`< 120 MB`** / **`0%`** idle repaints | **`< 100 MB`** / **`0%`** idle repaints |
| Electron Main handles | `1,084` (unbounded leak) | **`< 400`** (flat over 24h) | **`< 350`** | **`< 250`** (no `HOST_CALL` proxy) |
| `dimo-server` loopback listeners | `6` TCP listeners | `6` (hardened) | `6` | **`1`** multiplexed HTTP/2 Axum router |
| `acp-tmp` disk footprint | `685.5 MB` / `31,390` files | Bounded new writes | **`< 50 MB`** / `< 500` files | **`< 20 MB`** (unified GC) |
| Unhandled crashes (13d window) | `7` | **`<= 1`** (isolated by boundaries) | **`0`** | **`0`** |
| Firefighting commit ratio | `39.5%` (`79 / 200`) | `< 20%` | `< 10%` | **`< 5%`** |

---

## 5. Four-Layer Verification & Chaos Suite

| Layer | Scope | Execution Trigger | Concrete Assertions |
| --- | --- | --- | --- |
| **L1 — Static CI Gates** | `arch:check` (`I1–I6`), `plugin:no-privilege`, `clippy -D warnings`, `tsc --noEmit`, ESLint `--max-warnings 0`, `prepare-db:check`, `generate-types:check` | Every PR & Wave close | Zero raw `sqlx::query("BEGIN IMMEDIATE")`, zero `DBService.pool` bypass outside `crates/db`, zero unguarded `decodeURIComponent`/`atob` in UI, `<= 1,500`-line file ceiling, exhaustive no-fail-fast reporting. |
| **L2 — Unit & Contract Tests** | Crate-scoped `cargo test -p <crate>`, `frontend` Vitest, `@dimo/electron` Vitest, `test:arch-invariants` | Every task (`T0.1`–`T2.7`) | RAII rollback on drop/cancel, lock-free `.await` idle sweep, pipe backpressure (>1 MiB bidirectional), IPC sender ACL rejection, ErrorBoundary crash containment, `WebglAddon` dispose-on-hide. |
| **L3 — Integration & Stress Benchmarks** | Multi-client SQLite contention, 16 MiB plugin stdin/stdout burst, 4-worker parallel dispatch, 10k-row streaming timeline, Electron reload/sidecar-exit recovery | End of each Phase (`P0`, `P1`, `P2`) | `pool::acquire p95 < SLO`, `worker_batch_dispatch` wall-clock speedup >= 3x, zero handle growth over 100 ephemeral browser tabs, zero idle animation frames when window blurred. |
| **L4 — Chaos & Recovery Suite** | Synthetic 3 GB bloated SQLite migration/rollback parity, abrupt `SIGKILL` mid-transaction / mid-worktree / mid-agent-turn, half-open WS `CLOSING` network drop, malformed URI/base64/JSON fuzzing | End of Phase 1 & Phase 2 | 100% checkpoint view & rollback byte-equality before/after compaction, zero orphan OS child processes after `SIGKILL`, clean WS reconnect without stuck `CLOSING` state, zero renderer white-screens on fuzz corpus. |

---

## 6. Topological Execution DAG & File-Disjoint Waves

Tasks within the same Wave own **strictly disjoint file sets** so parallel Workers never trigger merge conflicts. Cross-Wave dependencies are enforced via explicit `depends_on` edges.

```mermaid
flowchart LR
  subgraph P0A["Wave P0-A — Parallel (Zero File Overlap)"]
    T01["T0.1: SQLite RAII write_tx,\nWAL/PRAGMA & Scan Stop"]
    T02["T0.2: Backend Deadlocks,\nPanics, Identity & Batch Parallel"]
    T03["T0.3: Subprocess & Plugin\nStdio Pipe Deadlocks (5 Bugs)"]
    T04["T0.4: Electron Main Security,\nHandle Leaks & Sidecar Hygiene"]
    T05["T0.5: Frontend ErrorBoundaries,\nIdle GPU Stop & WS CLOSING Fix"]
  end

  subgraph P0B["Wave P0-B — Read/Write Separation"]
    T06["T0.6: Remove DBService.pool Alias\n& CommitVisibilityFence Writer Lock"]
  end

  subgraph P0C["Wave P0-C — Static Gate Closure"]
    T07["T0.7: arch:check Rule I6\n(Stability & Resource Invariants)"]
  end

  subgraph P1A["Wave P1-A — Core Architecture (Parallel)"]
    T11["T1.1: Content-Addressed Blob Store\n& Command Dedup Schema"]
    T12["T1.2: ManagedProcessSupervisor\n(Job Objects / PGID + Pumps)"]
    T13["T1.3: Self-Healing Conversation &\nTurn State Machines"]
    T14["T1.4: Thin Renderer & Zero-Idle\nGPU Visibility Manager"]
  end

  subgraph P1B["Wave P1-B — Migration & Integration (Parallel)"]
    T15["T1.5: Idle Legacy Compactor\n& auto_vacuum=INCREMENTAL"]
    T16["T1.6: Migrate Agents/Plugins/MCP\nto Supervisor + acp-tmp GC"]
    T17["T1.7: Bounded Timeline Windows\n& Incremental Row Compaction"]
  end

  subgraph P1C["Wave P1-C — Phase 1 Certification"]
    T18["T1.8: Phase 1 Chaos Suite\n(3GB Parity + SIGKILL + Idle GPU)"]
  end

  subgraph P2A["Wave P2-A — Transport & Core (Parallel)"]
    T21["T2.1: Unified Single-Port HTTP/2\nRouter & Remove HOST_CALL Proxy"]
    T22["T2.2: HostEventBus 3-Tier Split\n+ Per-Socket WS Actor"]
    T23["T2.3: MCP Bounded Fan-out &\nDropGuard Cancellation"]
    T24["T2.4: FTS5 External-Content\nSearch Index"]
  end

  subgraph P2B["Wave P2-B — Offload, Prewarm & GC (Parallel)"]
    T25["T2.5: Web Worker Markdown &\nShiki Highlight Pipeline"]
    T26["T2.6: ACP Engine Prewarm Pool\n(<1.5s p50 Bind)"]
    T27["T2.7: Unified Worktree/Blob GC\n& 100x Chaos Certification"]
  end

  T01 --> T06
  T02 & T03 & T04 & T05 & T06 --> T07

  T07 --> T11 & T12 & T13 & T14
  T11 --> T15
  T12 --> T16
  T11 & T13 --> T17
  T14 & T15 & T16 & T17 --> T18

  T18 --> T21 & T22 & T23 & T24
  T21 & T22 --> T25
  T21 & T23 --> T26
  T22 & T24 & T25 & T26 --> T27
```

---

### 6.1 Phase 0 — Stop-the-Bleeding (~10x Stability, Zero Schema Breakage)

#### Wave P0-A (5 File-Disjoint Parallel Tracks)

##### `T0.1` — SQLite RAII `write_tx`, WAL/PRAGMA Tuning & Startup Scan Stop
- **`depends_on`**: `[]` (start immediately)
- **Exclusive File Ownership**:
  - `crates/db/src/lib.rs`, `crates/db/src/models/conversation_event.rs`
  - `crates/conversations/src/**` (all raw `BEGIN IMMEDIATE` files + `event_folding.rs` + `turn/commit.rs` checkpoint diff writer)
  - `crates/server/src/composition.rs`, `crates/server/src/auth.rs`, `crates/server/src/automation_store.rs`, `crates/server/src/companion_session.rs`
  - `crates/services/src/services/events/streams.rs`
  - `crates/workflows/src/store.rs`, `crates/workflows/src/service_tests_reconcile.rs`
- **Verified Codebase Anchors & Changes**:
  1. Add RAII `WritePool::begin_immediate(&self)` (`SqlitePool::begin_with("BEGIN IMMEDIATE")`) helper in `crates/db/src/lib.rs` so dropped/cancelled futures automatically roll back instead of leaking an open write transaction on the single `WritePool(1)` connection.
  2. Replace **all 57** raw `sqlx::query("BEGIN IMMEDIATE")` sites across **30 files** (`43` in `crates/conversations`, `6` in `crates/server`, `2` in `crates/db`, `2` in `crates/services`, `2` in `crates/workflows`, `2` in collaboration/roles) with RAII `begin_immediate()`.
  3. Update SQLite connection PRAGMAs in `crates/db/src/lib.rs`: lower `journal_size_limit` from `134217728` (`128 MiB`) to `16777216` (`16 MiB`), enable `PRAGMA mmap_size = 268435456` (`256 MiB`), and add a periodic passive/idle `PRAGMA wal_checkpoint(PASSIVE)` maintenance tick.
  4. Disable the T+15s 40× full-table startup scan in `crates/conversations/src/event_folding.rs:271-333` (replace with indexed dirty-flag/cursor query or opt-in maintenance) and stop embedding double-escaped `before_snapshot_json` inside `diff_summary_json.before` when persisting new checkpoints.
  5. In `crates/server/src/composition.rs:1118-1144`, close `ReadPool` **before** running the shutdown `wal_checkpoint(TRUNCATE)` so active reader snapshots never block WAL truncation.
- **Acceptance Criteria**:
  - `git grep 'sqlx::query("BEGIN IMMEDIATE")' -- crates` returns **0** matches.
  - Unit tests verify: (a) dropping an uncommitted `write_tx` future immediately releases the write lock and rolls back cleanly; (b) new checkpoints do not duplicate `before_snapshot_json` inside `diff_summary_json.before`; (c) shutdown closes `ReadPool` prior to `wal_checkpoint(TRUNCATE)`.
  - `cargo test -p db -p conversations -p workflows` and targeted `server` tests pass.

##### `T0.2` — Backend Deadlocks, Panic Paths, Identity Schema & Batch Parallelism
- **`depends_on`**: `[]` (start immediately)
- **Exclusive File Ownership**:
  - `crates/server/src/pulse_runtime.rs`, `crates/server/src/pulse_dispatch.rs`, `crates/server/src/bot_mcp_tools.rs`
  - `crates/server/src/host/connectivity/host_identity.rs`, `crates/utils/src/assets.rs`
  - `crates/delegation/src/broker.rs`
  - `crates/services/src/services/container.rs`
  - `crates/agents/src/manager.rs`, `crates/agents/src/manager/**`
- **Verified Codebase Anchors & Changes**:
  1. `crates/server/src/pulse_runtime.rs:200`: Break cleanly out of broadcast receive loop on `RecvError::Closed` instead of spinning at 100% CPU.
  2. `crates/server/src/pulse_dispatch.rs:2438`: Fix broken `definition_id` SQL column/binding mismatch.
  3. `crates/delegation/src/broker.rs:110`: Eliminate `.lock().unwrap()` in `impl Drop for ParentSetupLease` (recover poisoned mutex via `unwrap_or_else(|e| e.into_inner())` so unwinding never double-panics and aborts the server).
  4. `crates/services/src/services/container.rs:315-317`: Eliminate `.unwrap()` in `ContainerService::should_finalize`.
  5. `crates/utils/src/assets.rs` vs. `crates/server/src/host/connectivity/host_identity.rs`: Unify `host-identity.json` into a single canonical schema (eliminating dual-schema overwrite/parse collisions).
  6. `crates/agents/src/manager.rs:269-343, 1366`: Guarantee `ManagerEventSender::emit` never drops terminal events (`PromptFinished`, `Error`, `PermissionRequested`) under channel pressure (fallback blocking/reserve or dedicated control path); in `sweep_idle_with_extended`, collect idle entries and drop the `connections` lock **before** `.await`-ing shutdown.
  7. `crates/server/src/bot_mcp_tools.rs:900`: Parallelize `handle_worker_batch_dispatch` with bounded concurrency (`futures::stream::iter(...).buffer_unordered(MAX_PARALLEL)` / `join_all`) while preserving deterministic result ordering.
- **Acceptance Criteria**:
  - Unit tests cover: closed broadcast channel exits `pulse_runtime` immediately; poisoned mutex does not abort in `ParentSetupLease::drop`; terminal `ManagerEventSender` events survive full channel; `sweep_idle_with_extended` does not hold `connections` lock across `.await`; 4-worker `worker_batch_dispatch` runs concurrently (`~1x` single-worker wall time).
  - `cargo test -p agents -p delegation -p services` and targeted `server` tests pass.

##### `T0.3` — Subprocess & Plugin Stdio Pipe Deadlock Fixes (5 Bugs)
- **`depends_on`**: `[]` (start immediately)
- **Exclusive File Ownership**:
  - `crates/agents/src/engine/codex.rs`, `crates/agents/src/engine/muse.rs`
  - `crates/plugins/src/host_capability_broker/exec.rs`, `crates/plugins/src/host_capability_broker/runtime.rs`
  - `crates/plugins/src/worker_host/shared_node.rs`, `crates/plugins/src/worker_host/shared_node_script.rs`
  - `scripts/claude-native-driver.mjs`
  - `crates/dimo-mcp/src/**`
- **Verified Codebase Anchors & Changes**:
  1. `crates/agents/src/engine/codex.rs:991` & `crates/agents/src/engine/muse.rs:1000`: Remove synchronous/inline stdin writes inside the stdout reader task (route outbound responses through a bounded async writer task/channel so full OS pipe buffers can never mutually deadlock Host and child).
  2. `crates/plugins/src/host_capability_broker/exec.rs:75-113` & `crates/plugins/src/host_capability_broker/runtime.rs:57-85`: Run `stdin.write_all` concurrently with stdout/stderr draining inside the same `timeout(...)` envelope (preventing untimed stdin block when child writes >64 KiB before reading stdin).
  3. `crates/plugins/src/worker_host/shared_node.rs:473`: Add a dedicated background stdout reader pump in `SharedNodeWorkerHost` routing muxed frames by `(plugin_id, generation)` so unsolicited logs/events never fill the stdout pipe and stall `write_message_muxed`.
  4. `scripts/claude-native-driver.mjs` & `crates/plugins/src/worker_host/shared_node_script.rs`: Register `process.stdin.on('end' | 'close', () => process.exit(0))` so Node drivers self-terminate cleanly if the parent Host crashes.
  5. `crates/dimo-mcp/src/**`: Share a single pooled `reqwest::Client` with explicit connect/request timeouts instead of per-call untimed clients.
- **Acceptance Criteria**:
  - Stress tests verify >2 MiB simultaneous bidirectional stdin/stdout on `exec`, `runtime`, and `SharedNodeWorkerHost` completes without timeout or deadlock.
  - Stdin EOF test verifies `claude-native-driver.mjs` and shared node worker script exit `0` within 1s.
  - `cargo test -p plugins -p dimo-mcp -p agents` and `node --test scripts/claude-native-driver.test.mjs` pass.

##### `T0.4` — Electron Main Security, Handle Leak & Sidecar Hygiene
- **`depends_on`**: `[]` (start immediately)
- **Exclusive File Ownership**:
  - `electron/src/main/ipc.ts`, `electron/src/main/protocol.ts`, `electron/src/main/browser/controller.ts`, `electron/src/main/browser/nativeTabsRpc.ts`, `electron/src/main/windows.ts`, `electron/src/main/updater.ts`, `electron/src/main/sidecar.ts`, `electron/src/main/index.ts`, `electron/src/main/*.test.ts`
  - `frontend/src/lib/transport/electronTransport.ts` (exclusive ownership in Wave P0-A — includes both reconnect hygiene and `JSON.parse` guard)
- **Verified Codebase Anchors & Changes**:
  1. `electron/src/main/ipc.ts:400-625` & `electron/src/main/protocol.ts`: Enforce `isTrustedLocalHostSender(event.senderFrame)` on `SHELL_INVOKE` and all `FS_*` handlers; remove the `allow_preview_asset_scope` arbitrary filesystem read bypass (scope preview assets strictly to validated workspace/artifact roots).
  2. `electron/src/main/browser/controller.ts`: Reuse a single cleared ephemeral `Electron.Session` partition (e.g., `dimo-browser-ephemeral`) instead of allocating a new permanent `dimo-browser-ephemeral-<tabId>` partition per tab that leaks OS handles and Chromium storage contexts forever.
  3. `electron/src/main/windows.ts`: Remove the 15-minute hidden Settings `BrowserWindow` prewarm timer (instantiate on demand to stop idle Renderer/GPU/handle waste).
  4. `electron/src/main/updater.ts:557-580`: Fix `updater.install` deferred `quitAndInstall` headless zombie path (ensure explicit exit/cleanup fallback if `beforeQuitForUpdate` or window close leaves a lingering background process).
  5. `electron/src/main/browser/nativeTabsRpc.ts` & `frontend/src/lib/transport/electronTransport.ts`: Stop infinite reconnect loops on permanent sidecar exit, add exponential backoff with jitter, and guard `JSON.parse` on transport payloads.
  6. `electron/src/main/ipc.ts` & `electron/src/main/index.ts`: Track and abort in-flight `activeHostCalls` whenever a renderer `webContents` reloads, navigates, crashes (`render-process-gone`), or closes.
  7. `electron/src/main/sidecar.ts:58`: Align `SHUTDOWN_GRACE_MS` from `5_000` to `8_000` so `dimo-server`'s `ReadPool` close + WAL truncate finishes cleanly before force-kill.
- **Acceptance Criteria**:
  - Untrusted sender frame tests confirm `SHELL_INVOKE`, `FS_*`, and `allow_preview_asset_scope` reject non-local/untrusted origins.
  - Ephemeral tab test opens/closes 50 tabs and verifies partition count remains `1`.
  - Reload/crash test verifies all pending `activeHostCalls` receive `AbortSignal` and clear from the map.
  - `pnpm run electron:check && pnpm run electron:test` passes.

##### `T0.5` — Frontend Crash Isolation, Idle GPU Stop & Streaming CPU Fix
- **`depends_on`**: `[]` (start immediately)
- **Exclusive File Ownership**:
  - `frontend/src/components/layout/IDELayout.tsx`
  - `frontend/src/components/kanban/KanbanSessionConversationView.tsx`, `frontend/src/components/kanban/canvas/CanvasPanelNodeBody.tsx`
  - `frontend/src/components/NormalizedConversation/**` (`messageTurnTool.ts`, `MessageTurnView.tsx`, `ConversationTimeline.tsx`, `tools/GeneratedImagesBlock.tsx`, ErrorBoundary wrappers)
  - `frontend/src/features/conversation/timelineImageDecode.ts`
  - `frontend/src/hooks/useFileContent.ts`, `frontend/src/hooks/useHostTerminal.ts`
  - `frontend/src/components/tasks/follow-up/useSessionComposerImageUpload.ts`
  - `frontend/src/pages/workflows/WorkflowInspector.tsx`
  - `frontend/src/lib/transport/webTransport.ts`
  - `frontend/src/styles/**`
- **Verified Codebase Anchors & Changes**:
  1. **ErrorBoundaries**: Wrap Portal conversation trees (`IDELayout.tsx:1321`, `KanbanSessionConversationView.tsx:484`), per-row/tool/markdown renderers (`ConversationTimeline.tsx`, `MessageTurnView.tsx`), and `<ActiveSdkTabComponent>` (`IDELayout.tsx:1278`) in granular fallback ErrorBoundaries so one malformed tool call or plugin tab cannot white-screen the workbench.
  2. **Defensive Parsing**: Guard `decodeURIComponent` (`messageTurnTool.ts:214-215`), `atob` (`timelineImageDecode.ts`, `useFileContent.ts`, `useHostTerminal.ts`), and `JSON.parse` (`WorkflowInspector.tsx`, `webTransport.ts`) with safe helper wrappers returning structured fallback values.
  3. **Memory & State Leak Fixes**: Fix `useSessionComposerImageUpload.ts` cross-workspace attachment leak on workspace switch; fix `GeneratedImagesBlock.tsx` double `URL.revokeObjectURL` race.
  4. **Zero Idle GPU**: Stop infinite idle CSS animations (`.composer-fast-model-flow`, `.composer-option-flow`, `.browser-share-grant-control-icon`, idle `.is-reviewing::after`) and close the 3 remaining Windows `backdrop-filter` gaps (`conv-markdown.css:512`, `dockview-ayu.css:339`, etc.).
  5. **Terminal WebGL & Keep-Alive Hygiene**: Dispose `WebglAddon` immediately when a terminal tab/panel becomes hidden (`useHostTerminal.ts`), fix `CanvasPanelNodeBody.tsx` hardcoded `isVisible = true`, and replace `visibility: hidden` keep-alives that break `offsetParent`/layout measurement with proper hidden/collapsed mount states.
  6. **Streaming CPU & WS Recovery**: Reduce `AssistantStreamingStatus` (`MessageTurnView.tsx:325`) timer from 10 Hz to 1 Hz (or pure CSS) with `tabular-nums`; fix `webTransport.ts:1556` `handleBrokenSocket` `CLOSING` state deadlock so broken half-open sockets transition immediately to reconnect.
- **Acceptance Criteria**:
  - Fault-injection Vitest tests confirm malformed `file://%E0%A4%A` URIs, invalid base64, invalid JSON, and throwing child tool cards render localized fallback UI without crashing parent layouts.
  - `useHostTerminal.test.tsx` verifies `WebglAddon.dispose()` runs immediately on `isVisible: true -> false`.
  - `webTransport` test verifies `readyState === WebSocket.CLOSING` triggers reconnect instead of stalling.
  - `pnpm run frontend:check && pnpm run frontend:lint && pnpm --filter ./frontend test` (targeted + regression suites) passes.

---

#### Wave P0-B (Depends on `T0.1` — Compile-Time Read/Write Pool Separation)

##### `T0.6` — Eliminate `DBService.pool` Alias & `CommitVisibilityFence` Writer Lock
- **`depends_on`**: `[T0.1]`
- **Exclusive File Ownership**:
  - `crates/db/src/lib.rs`, `crates/db/src/models/workspace.rs`, `crates/db/src/models/**`
  - `crates/services/src/services/events.rs`
  - Remaining callers of `DBService.pool` (`358` sites across `crates/`) migrated to explicit `db.reader()` (read queries) or `db.writer()` (mutations)
- **Key Changes**:
  1. Remove `pub pool: Pool<Sqlite>` from `DBService` (`crates/db/src/lib.rs:1082`) or restrict to crate-internal `pub(crate)` strictly for bootstrap/test helpers, forcing compile-time `reader()` vs. `writer()` choice at every call site.
  2. Replace `CommitVisibilityFence` (`crates/db/src/lib.rs:1024`, `crates/services/src/services/events.rs:62`) writer-pool acquisition with a lock-free atomic commit-epoch notification (`AtomicU64` + `tokio::sync::watch`) published immediately after `tx.commit()` completes.
  3. Fix `Workspace::find_by_id_with_status` (`crates/db/src/models/workspace.rs:906`) so it never performs a hidden write on `ReadPool`.
- **Acceptance Criteria**:
  - Zero production calls to `db.pool` outside `crates/db` bootstrap.
  - Concurrent read/write stress test (16 concurrent readers + 1 sustained writer) achieves `p95 acquire < 50 ms` with zero `SQLITE_BUSY` or writer starvation.
  - `cargo check --workspace --all-targets` and `cargo test -p db -p services -p conversations` pass.

---

#### Wave P0-C (Depends on `T0.1`, `T0.5`, `T0.6` — Static Gate Closure)

##### `T0.7` — Extend `arch:check` with Rule `I6` (Stability & Resource Safety Invariants)
- **`depends_on`**: `[T0.1, T0.2, T0.3, T0.4, T0.5, T0.6]`
- **Exclusive File Ownership**:
  - `scripts/check-arch-invariants.mjs` (add Rule `I6` — total blocking rules = `6`, staying within `maiden-skill`'s `<= 6` check budget with **zero** new standalone governance scripts)
  - `scripts/check-arch-invariants.test.mjs`
- **Enforced Static Rules (`I6`, exhaustive single-pass reporting — no fail-fast)**:
  1. Forbid raw `sqlx::query("BEGIN IMMEDIATE")` anywhere in `crates/` (require RAII `begin_immediate()`).
  2. Forbid `DBService.pool` / `db().pool` / `db.pool` access outside `crates/db/src/lib.rs` (require explicit `reader()` / `writer()`).
  3. Forbid unguarded `decodeURIComponent(` and `atob(` in `frontend/src/` outside the designated safe-decode helper module.
  4. Forbid `allow_preview_asset_scope` unrestricted bypass regressions in `electron/src/main/`.
- **Acceptance Criteria**:
  - `pnpm run arch:check` reports `I1–I6` with `0` violations and runtime `< 5s`.
  - `pnpm run test:arch-invariants` tests every `I6` negative and positive case.

---

### 6.2 Phase 1 — Hot/Cold Storage, Self-Healing State Machines, Process Supervisor & Thin Renderer (~50x)

| Task | Wave | `depends_on` | Scope & Deliverables | Key Acceptance Check |
| --- | --- | --- | --- | --- |
| **`T1.1`** | `P1-A` | `[T0.7]` | **Content-Addressed Blob Store & Command Dedup Schema**: Create zstd-compressed `~/.dimo/blobs/sha256/<ab>/<hash>` store in `crates/db` / `crates/artifacts`; add nullable `blob_ref` columns on `conversation_checkpoints` and `conversation_tool_calls` (payloads `> 32 KiB`); add `command_catalog_snapshots(hash PRIMARY KEY, payload_json)` deduplicating `available_commands_updated` (5,668 rows → ~27 rows); dual-read layer preserving 100% legacy compatibility. | `prepare-db` clean; unit tests verify dual-read parity for inline vs. `blob_ref` rows and dedup ratio >95%. |
| **`T1.2`** | `P1-A` | `[T0.7]` | **`ManagedProcessSupervisor`**: Introduce unified process supervision in `crates/utils/src/process_supervisor.rs` (or dedicated module) with Windows Job Objects (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), Unix `setsid`/process-group teardown, concurrent bounded stdin/stdout/stderr pumps, explicit lifecycle telemetry, and graceful-then-forced shutdown. | Integration test kills parent or cancels future and confirms 0 surviving grandchild processes on Windows & Unix. |
| **`T1.3`** | `P1-A` | `[T0.7]` | **Self-Healing Conversation & Turn State Machines**: Replace ad-hoc turn/binding/receipt boolean flags in `crates/conversations` with explicit validated transition tables (`TurnState`, `BindingGeneration`, `DeliveryReceipt`), monotonic epochs, FK-safe upsert/cascade guards, and startup reconciliation for interrupted turns (per `ADR-0001` & `ADR-0071`). | Fuzz transition suite proves invalid transitions are rejected cleanly; 0 FK `787` errors under concurrent delete + append stress. |
| **`T1.4`** | `P1-A` | `[T0.7]` | **Thin Renderer & Zero-Idle GPU**: Centralize Dockview/Canvas/Window visibility controller in `frontend/src/stores/visibilityStore.ts`; evict/suspend offscreen heavy panels; enforce strict `WebglAddon` LRU (`max 2` visible terminals); pause all non-essential timers/animations when window is blurred or minimized. | Idle desktop session stays `< 400 MB` Renderer RAM, `< 120 MB` GPU RAM, `0%` idle GPU repaints. |
| **`T1.5`** | `P1-B` | `[T1.1]` | **Legacy Idle Compactor & `auto_vacuum = INCREMENTAL`**: Background idle maintenance worker (runs only when no turn is active, chunked in small RAII transactions with yield) migrating legacy `conversation_checkpoints` (`1.68 GB`) and `available_commands_updated` (`180 MB`) to `T1.1` blob/dedup storage, enabling `auto_vacuum = INCREMENTAL` + bounded `incremental_vacuum(N)`. | Chaos test on synthetic 3 GB legacy DB compacts to `< 250 MB` with 100% byte-identical checkpoint diff view & rollback results. |
| **`T1.6`** | `P1-B` | `[T1.2]` | **Adopt `ManagedProcessSupervisor` + `acp-tmp` GC**: Migrate `crates/agents` engines, `SharedNodeWorkerHost`, plugin `exec`/`runtime`, and `dimo-mcp` subprocesses onto `T1.2`; add startup + periodic TTL GC for `acp-tmp` capping disk footprint (`< 50 MB`, `< 500` files). | All agent/plugin integration suites pass; `acp-tmp` sweep removes stale dirs without touching live session dirs. |
| **`T1.7`** | `P1-B` | `[T1.1, T1.3]` | **Bounded Timeline Windows & Row Compaction**: Bound hot `conversation_timeline_rows` serialization (`< 256 KiB` window) via paged slice queries and delta checkpoints so high-revision threads (`revision=51354`) never materialize `14.99 MB` single rows. | Replay benchmark on 50k-event thread keeps per-append SQLite write `< 5 ms` and peak row `< 256 KiB`. |
| **`T1.8`** | `P1-C` | `[T1.4, T1.5, T1.6, T1.7]` | **Phase 1 Chaos & Certification Gate**: Run L3/L4 suite (3 GB migration/rollback parity, abrupt `SIGKILL` orphan sweep, idle memory/GPU soak). | All Phase 1 SLOs in §4 verified green. |

---

### 6.3 Phase 2 — Transport Convergence, Off-Main-Thread UI, Prewarm Pool & Unified GC (100x+)

| Task | Wave | `depends_on` | Scope & Deliverables | Key Acceptance Check |
| --- | --- | --- | --- | --- |
| **`T2.1`** | `P2-A` | `[T1.8]` | **Unified Single-Port Loopback HTTP/2 Router & Delete `HOST_CALL` Proxy**: Collapse all 6 loopback listeners (main HTTP/WS, `product_mcp` x2, `preview_proxy`, `plugin_artifact`, browser native tabs RPC) into 1 Axum router with scoped path prefixes & auth middleware; enable HTTP/2 (`h2`) for `Renderer <-> dimo-server` eliminating Chromium's 6-connection HTTP/1.1 limit; remove Electron Main `HOST_CALL` UTF-16 double-copy IPC proxy. | `netstat`/listener test confirms `1` loopback listener; concurrent 32-request burst shows 0 HTTP/1.1 connection queueing; `electron:test` & `remote-protocol-schema:check` pass. |
| **`T2.2`** | `P2-A` | `[T1.8]` | **`HostEventBus` 3-Tier Split + Per-Socket WS Actor**: Split `HostEventBus` into Control (lossless), Delta (per-session coalesced), and Telemetry/Hint (droppable) lanes; back each WebSocket connection with a dedicated bounded writer actor exposing lag/drop metrics instead of blocking producers. | Slow-consumer WS test verifies healthy clients stay `< 5 ms` latency while stalled client drops only Telemetry/coalesced Deltas without blocking Control events. |
| **`T2.3`** | `P2-A` | `[T1.8]` | **MCP Bounded Fan-out & `DropGuard` Cancellation**: Parallelize multi-MCP tool discovery & invocation with per-server semaphore limits, explicit timeouts, and RAII `DropGuard` cancellation on client disconnect or turn abort. | Stalled MCP server cannot block healthy servers; aborted turn cancels in-flight MCP RPCs within `500 ms`. |
| **`T2.4`** | `P2-A` | `[T1.8]` | **FTS5 External-Content Search Index**: Convert conversation search index in `crates/conversations/src/search.rs` to SQLite `FTS5` external-content (`content=...` + incremental sync) eliminating duplicated full-text storage inside `db.sqlite`. | Search parity tests pass; search index size drops >60% with `p95 < 30 ms` query latency. |
| **`T2.5`** | `P2-B` | `[T2.1, T2.2]` | **Web Worker Markdown & Shiki Highlight Pipeline**: Move `unified`/`remark`/`rehype` parsing, `shiki` tokenization, and diagram pre-processing to a pooled Web Worker with bounded LRU cache, returning lightweight render ASTs to React. | 100 tok/s streaming benchmark keeps main-thread frame time `< 8 ms` (`p95`) with 0 dropped frames. |
| **`T2.6`** | `P2-B` | `[T2.1, T2.3]` | **ACP Engine Prewarm Pool**: Maintain a bounded standby pool (`<= 1` pre-initialized process per active `AgentKind`, idle TTL eviction, supervised by `ManagedProcessSupervisor`) so connect-time session bind reuses a warm process. | Warm ACP bind achieves `p50 < 1.5s`, `p95 < 3.0s`; idle eviction reclaims process after TTL with 0 leaks. |
| **`T2.7`** | `P2-B` | `[T2.2, T2.4, T2.5, T2.6]` | **Unified Worktree/Blob/Artifact GC & 100x Certification**: Consolidate worktree bundle cleanup, unreferenced blob mark-and-sweep GC, `acp-tmp`, and crash temp sweep into one scheduled Host maintenance loop; run full Phase 2 L1–L4 chaos certification. | 24h soak & L4 chaos suite meets all Phase 2 SLOs in §4 with `0` crashes, `0` leaks, `0` invariant violations. |

---

## 7. Verified Build, Test & Architecture Gate Commands

All commands below are verified directly against root [`package.json`](../../package.json), [`frontend/package.json`](../../frontend/package.json), [`electron/package.json`](../../electron/package.json), and [`Cargo.toml`](../../Cargo.toml). Run targeted checks per task before running workspace-wide gates.

### 7.1 Architecture & Invariant Gates (Fast — Run After Every Wave)

| Command | Purpose |
| --- | --- |
| `pnpm run arch:check` | Run `scripts/check-arch-invariants.mjs` (`I1–I5`; `I6` added in `T0.7`). |
| `pnpm run test:arch-invariants` | Run unit tests for architecture invariant checks (`scripts/check-arch-invariants.test.mjs`). |
| `pnpm run plugin:no-privilege` | Verify zero official-plugin privilege special cases in Host code. |
| `pnpm run generate-types:check` | Verify `shared/types.ts` matches Rust `#[derive(TS)]` exports. |
| `pnpm run prepare-db:check` | Verify `crates/db/.sqlx/` offline query cache matches SQLx queries & migrations. |
| `pnpm run remote-protocol-schema:check` | Verify `docs/protocol/v1/` matches `crates/remote-protocol`. |

### 7.2 Rust Backend (`Cargo.toml` — 25 Workspace Crates)

| Command | Purpose |
| --- | --- |
| `cargo test -p <crate> --lib` / `cargo test -p <crate> <filter>` | Targeted unit/integration tests for modified crates (`db`, `conversations`, `agents`, `plugins`, `delegation`, `services`, `workflows`, `dimo-mcp`, `server`). |
| `pnpm run backend:check` (`cargo check`) | Fast workspace typecheck. |
| `pnpm run backend:lint` (`cargo clippy --workspace --all-targets --features qa-mode -- -D warnings`) | Strict zero-warning Clippy lint across workspace. |
| `cargo test --workspace` | Full Rust workspace test suite (Phase/Wave closure). |
| `pnpm run prepare-db` | Regenerate `crates/db/.sqlx/` after any SQLx query or migration change. |
| `pnpm run generate-types` | Regenerate `shared/types.ts` after `#[derive(TS)]` changes. |

### 7.3 Frontend (`frontend/package.json`)

| Command | Purpose |
| --- | --- |
| `pnpm --filter ./frontend test -- <file-or-pattern>` | Targeted Vitest run (e.g., `useHostTerminal.test.tsx`). |
| `pnpm --filter ./frontend test` | Full frontend Vitest suite (`vitest run`). |
| `pnpm run frontend:check` | TypeScript check (`tsc --noEmit`). |
| `pnpm run frontend:lint` | ESLint with `--max-warnings 0`. |
| `pnpm run frontend:build` | Production bundle check (`tsc && vite build`). |

### 7.4 Electron Desktop Shell (`electron/package.json`, `@dimo/electron`)

| Command | Purpose |
| --- | --- |
| `pnpm run electron:check` | TypeScript check (`tsc --noEmit`). |
| `pnpm run electron:test` | Electron Main/Preload Vitest suite (`vitest run`). |
| `pnpm run electron:build` | Production bundle build (`tsup`). |

### 7.5 Combined Pre-Merge Verification

| Command | Purpose |
| --- | --- |
| `pnpm run check` | Combined `frontend:check && backend:check`. |
| `pnpm run lint` | Combined `frontend:lint && backend:lint`. |
| `pnpm run format` | `cargo fmt --all && cd frontend && pnpm run format`. |
