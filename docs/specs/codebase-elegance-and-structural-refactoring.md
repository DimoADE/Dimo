# Codebase Elegance & Structural Refactoring Specification

Normative architectural refactoring specification for Dimo, grounded in [`docs/architecture.md`](../architecture.md), [`maiden-skill`](../../.agents/skills/maiden-skill/SKILL.md) (≤ 1,500-line file ceiling, single source of truth, zero residue), and [`scripts/check-arch-invariants.mjs`](../../scripts/check-arch-invariants.mjs) (`I1`–`I5`).

---

## 1. Structural Baseline & Current State

| Dimension | Current State | Normative Target |
| --- | --- | --- |
| **Architecture Invariant Gate (`I1`–`I5`)** | `0` violations, `0` errors, `8` warnings (`I1` pass; `I2` pass with `sqlx=0/0`, `pool=0/0`, `ratchetEntries=0`; `I3` `8` documented active `preview` kinds; `I4` pass with `ratcheted=0`; `I5` pass). | Maintain `0` violations and empty `i2HostSql` / `i3KnownUnregisteredKinds` / `i4DbDependencies` ratchets. |
| **DB Layer Independence (`I4`)** | `crates/db/Cargo.toml` has zero upper-crate dependencies (`executors` and `automation` removed). Pure executor DTOs live in `crates/api-types/src/executor.rs` (`307` L, re-exported by `crates/executors`); `SqliteAutomationStore` lives in `crates/server/src/automation_store.rs` (`1,091` L). | Keep `crates/db` strictly below `executors`, `automation`, `services`, `application`, and `server`. |
| **Host Port Purity (`I2`)** | All `107` files under `crates/server/src/host/` contain `0` direct `sqlx::` calls and `0` `&self.pool`/`db().pool` queries. Persistence is isolated in five typed SQLite stores in `crates/db/src/models/`: `agent_host_store.rs` (`574` L), `plugin_host_store.rs` (`761` L), `workspace_host_store.rs` (`490` L), `collaboration_host_store.rs` (`348` L), and `surface_host_store.rs` (`623` L). | Keep `crates/server/src/host/` free of direct SQL/pool access and route persistence through typed repositories. |
| **Plugin Contribution Catalog (`I3`)** | `contribution-kinds.v1.json` (`23` kinds: `14` `ready`, `8` `preview`, `1` `unimplemented`), `contribution-bindings.v1.json`, and `docs/plugins/contract-bindings.md` are fully aligned (`0` status drift); all `8` `preview` kinds have active Host consumers. | Keep `contribution-kinds.v1.json` and `contribution-bindings.v1.json` synchronized via `generate-contribution-kinds.mjs --check` and `plugin-contract-report.mjs`. |
| **Modularized Core Monoliths (Phase A + Phase C, all ≤ 1,500 L)** | Phase A decomposed 5 core monoliths into 84 files (max `1,362` L). Phase C decomposed all 11 remaining targeted monoliths (`38,638` L total) into 126 files (`0` files over ceiling; max touched/created file `996` L, max sibling in scope `1,243` L): `package.rs`, `worker_host.rs`, `history/mod.rs`, `skills.rs`, `host_ops/mod.rs`, `host/collaboration.rs`, `host/surface.rs`, `host/product.rs`, `SessionCanvasView.tsx`, `HostBrowserPanel.tsx`, and `FileTreePanel.tsx`. | Keep all new and refactored modules `≤ 1,500` lines. |
| **Host Transport Hook Naming (`Tauri` → `Host`)** | `frontend/src/hooks/useHostPatchStream.ts`, `useHostTerminal.ts`, and `HostLogMsg` in `useLogStream.ts` use Host-neutral naming across all callers and contract tests with zero compatibility shims. | Maintain Host-neutral naming across `frontend/src/hooks/` and `frontend/src/lib/transport/`. |
| **Dead Code & Stale Residue** | Avoidable `#[allow(dead_code)]` suppressions cleaned (`product_mcp::remote_mcp_jsonrpc` gated `#[cfg(test)]`, stale `release_download::GithubRelease::tag_name` allow removed, unused `e2ee_client::handshake` removed; only `schemars::schema_for!` struct in `remote-protocol/src/schema.rs` retained); untracked orphan `plugins/open-connector/` removed. | Zero avoidable `#[allow(dead_code)]` suppressions or untracked orphan plugin directories. |
| **Deliberate Compatibility Holds** | `scripts/generate-tauri-bridge-manifest.js` (active in desktop release workflows for Tauri→Electron auto-upgrade), `@vibex/pulse-sdk` / `vibex-pulse` (documented wire/CLI compatibility hold), `legacy-design` CSS scope (Tailwind cascade selector across 160 references). | Retain until explicit migration windows open; never delete silently. |

---

## 2. Structural Standards

1. **Module Size Ceiling (`≤ 1,500` lines)**: New and refactored source modules must remain at or below 1,500 lines per file. Inline test suites larger than 400 lines should live in sibling `tests.rs` or `tests/*.rs` files.
2. **Zero-Breakage Facade Pattern**: When decomposing a Rust file (`foo.rs` → `foo/mod.rs` + submodules) or React runtime (`Foo.tsx` → focused hooks + thin `Foo.tsx`), preserve all public exports and type signatures so callers outside the module remain unaffected. Update any static contract tests or invariant scripts referencing the old file path in the same change.
3. **Ratchet-Only Tightening**: Whenever `pnpm run arch:check` reports a lowered `I2` or `I4` metric, tighten [`scripts/check-arch-ratchet.json`](../../scripts/check-arch-ratchet.json) in the same change so debt cannot regress.
4. **No Parallel Governance Bloat**: Reuse existing verification gates (`pnpm run arch:check`, `pnpm run plugin:no-privilege`, `cargo clippy --workspace --all-targets`, `pnpm run frontend:check`, Vitest/Cargo tests); do not introduce new standalone gate scripts.

---

## 3. Topological Execution DAG (Phase A — Completed)

Tasks were partitioned into file-disjoint waves with explicit dependency edges and verified by global gate checks:

```mermaid
flowchart LR
  S0["S0: Formal Spec & Index\n(docs/specs + docs/INDEX.md)"]

  subgraph W1["Wave 1 — Parallel (File-Disjoint)"]
    T1["T1: I2 Ratchet Tightening,\nDead-Code & Orphan Cleanup"]
    T2["T2: Frontend Tauri Hook\nRename (useHostPatchStream / useHostTerminal)"]
    T3["T3: Split crates/agents/src/runtime.rs\n(-> runtime/*, 13 files, max 1,347 L)"]
    T4["T4: Split crates/services/src/services/mcp/mod.rs\n(-> mcp/*, 15 files, max 1,102 L)"]
    T5["T5: Split CollaborationSpaceRuntime.tsx\n(-> space/*, 33 files, max 1,362 L)"]
  end

  subgraph W2["Wave 2 — Parallel (File-Disjoint)"]
    T6["T6: Split host_capability_broker.rs\n(-> host_capability_broker/*, 11 files, max 1,326 L)"]
    T7["T7: Split PanelActionsContext.tsx\n(-> panel-actions/*, 11 files, max 971 L)"]
  end

  subgraph W3["Wave 3 — Global Verification & Convergence"]
    V1["V1: Completeness, Consistency & Executability Audit\n(+ sync host-bindings, CAPABILITY_BROKER & layout tests)"]
  end

  S0 --> T1 & T2 & T3 & T4 & T5
  T1 & T3 & T4 --> T6
  T2 --> T7
  T5 & T6 & T7 --> V1
```

### Phase A Ownership & Verification Matrix

| ID | Wave | Owned Scope (Exclusive) | Dependencies | Verification Result |
| --- | --- | --- | --- | --- |
| **T1** | Wave 1 | `scripts/check-arch-ratchet.json`, `crates/server/src/product_mcp.rs`, `crates/server/src/host/catalog/release_download.rs`, `crates/server/src/host/connectivity/e2ee_client.rs`, stale `plugins/open-connector/` | `S0` | `I2` warnings `4 -> 0` (`sqlx 167/167`, `pool 292/292`); `cargo check -p server --tests` clean on touched files. |
| **T2** | Wave 1 | `frontend/src/hooks/useHostPatchStream.*`, `useHostTerminal.*`, `useLogStream.ts` (`HostLogMsg`), 6 callers, `frontend/tests/history-loading-and-terminal-copy.test.js` | `S0` | `12/12` Vitest pass; `4/4` node contract tests pass; `0` ESLint/TS errors. |
| **T3** | Wave 1 | `crates/agents/src/runtime.rs` → `crates/agents/src/runtime/` (13 files, max 1,347 L) | `S0` | `87/87` unit + `7/7` integration tests pass; `clippy -D warnings` clean; `rustfmt` clean. |
| **T4** | Wave 1 | `crates/services/src/services/mcp/mod.rs` → `crates/services/src/services/mcp/*` (15 files, max 1,102 L) | `S0` | `39/39` MCP tests pass; `clippy -D warnings` clean; `rustfmt` clean. |
| **T5** | Wave 1 | `frontend/src/features/collaboration/space/CollaborationSpaceRuntime.tsx` → `space/*` (15 new modules, max 1,362 L) | `S0` | `58/58` `CollaborationSpacePage` + `5/5` `CollaborationCanvasIntegration` + `20/20` space Vitest tests pass; ESLint `--max-warnings 0` pass; `0` TS errors. |
| **T6** | Wave 2 | `crates/plugins/src/host_capability_broker.rs` → `host_capability_broker/` (11 files, max 1,326 L) + `packages/plugin-contract/catalog/host-bindings.v1.json` | `T1, T3, T4` | `141` unit + `136` integration tests pass; `clippy -D warnings` clean; `rustfmt` clean. |
| **T7** | Wave 2 | `frontend/src/contexts/PanelActionsContext.tsx` → `panel-actions/` (10 submodules, max 971 L) | `T2` | `33/33` Vitest pass; ESLint `--max-warnings 0` pass; `0` TS errors. |
| **V1** | Wave 3 | Global audit + sync `scripts/check-arch-shared.mjs`, `scripts/check-arch-invariants.test.mjs`, and `frontend/tests/*-regressions/constraints.test.js` | `T5, T6, T7` | `tsc --noEmit` `0` errors; `arch:check` `0` violations; `10/10` arch tests pass; `plugin:no-privilege` pass; `84/84` files `≤ 1,500` L. |

---

## 4. Architectural Invariant Closure (Phase B — Completed)

Phase B closed the remaining `I4`, `I2`, and `I3` architectural debts across three file-disjoint waves:

```mermaid
flowchart LR
  subgraph BW1["Wave 1 — Parallel"]
    PB1["PB-1: Eliminate I4 Reverse DB Deps\n(api-types/executor.rs + server/automation_store.rs)"]
    PB3["PB-3: Reconcile I3 Contribution Kinds\n(contribution-kinds & bindings catalog sync)"]
  end

  subgraph BW2A["Wave 2a — Parallel (I2 Stores)"]
    PB2A["PB-2a: agent_host_store.rs\n(9 host files, 48 sqlx -> 0)"]
    PB2B["PB-2b: plugin_host_store.rs\n(5 host files, 50 sqlx / 30 pool -> 0)"]
    PB2E["PB-2e: workspace_host_store.rs\n(3 host files, 3 sqlx / 86 pool -> 0)"]
  end

  subgraph BW2B["Wave 2b — Parallel (I2 Stores)"]
    PB2C["PB-2c: collaboration_host_store.rs\n(collaboration.rs, 25 sqlx / 91 pool -> 0)"]
    PB2D["PB-2d: surface_host_store.rs\n(surface.rs, 41 sqlx / 85 pool -> 0)"]
  end

  subgraph BW3["Wave 3 — Global Convergence"]
    V2["V2: Zero Ratchets (i2HostSql={}, i4DbDependencies=[])\n+ Contract Report + Full Workspace Verification"]
  end

  PB1 --> PB2A & PB2B & PB2E
  PB2A & PB2B & PB2E --> PB2C & PB2D
  PB3 & PB2C & PB2D --> V2
```

### Phase B Ownership & Verification Matrix

| ID | Wave | Owned Scope (Exclusive) | Verification Result |
| --- | --- | --- | --- |
| **PB-1** | Wave 1 | `crates/api-types/src/executor.rs` (`307` L), `crates/executors`, `crates/db/Cargo.toml` + models, `crates/server/src/automation_store.rs` (`1,091` L) + `tests/automation_v2_migration.rs` (`363` L), `scripts/check-arch-invariants*.mjs` | `I4 ratcheted=0` (both `executors` and `automation` removed from `crates/db`); `5/5` `automation_v2_migration` + `11/11` `executors` + `148/148` `db` tests pass; `generate_types --check` up to date. |
| **PB-3** | Wave 1 | `packages/plugin-contract/catalog/contribution-kinds.v1.json`, `contribution-bindings.v1.json`, `docs/plugins/contract-bindings.md` | `0` status drifts between catalog & bindings; all `8` `preview` kinds verified with active Host consumers; `generate-contribution-kinds.mjs --check` exit 0. |
| **PB-2a** | Wave 2a | `crates/db/src/models/agent_host_store.rs` (`574` L) + 9 host files (`catalog*`, `management*`, `native_commands.rs`, `native/*`) | `sqlx:: 48 -> 0`, `pool 0 -> 0`; `3/3` `agent_host_store` + `24/24` targeted host tests pass (`1` unrelated Windows IPv6 loopback permission test in untouched `diagnostics_and_env.rs`). |
| **PB-2b** | Wave 2a | `crates/db/src/models/plugin_host_store.rs` (`761` L) + 5 host files (`plugin_conversation.rs`, `plugin_projections.rs`, `local_history.rs`, `provider_bind.rs`, `row_ops.rs`) | `sqlx:: 50 -> 0`, `pool 30 -> 0`; `I2 reaches_core=true` preserved; `18/18` targeted host tests pass. |
| **PB-2e** | Wave 2a | `crates/db/src/models/workspace_host_store.rs` (`490` L) + 3 host files (`conversation.rs`, `product.rs`, `workspace_parity.rs`) | `sqlx:: 3 -> 0`, `pool 86 -> 0`; `16/16` targeted host tests pass. |
| **PB-2c** | Wave 2b | `crates/db/src/models/collaboration_host_store.rs` (`348` L) + `crates/server/src/host/collaboration.rs` | `sqlx:: 25 -> 0`, `pool 91 -> 0`; `24/24` `collaboration` tests pass. |
| **PB-2d** | Wave 2b | `crates/db/src/models/surface_host_store.rs` (`623` L) + `crates/server/src/host/surface.rs` | `sqlx:: 41 -> 0`, `pool 85 -> 0`; `10/10` `surface` tests pass. |
| **V2** | Wave 3 | `scripts/check-arch-ratchet.json`, `scripts/check-arch-invariants.test.mjs`, `docs/plugins/contract-bindings.md`, `docs/specs/codebase-elegance-and-structural-refactoring.md` | `arch:check` `0` violations (`I1`/`I2`/`I4`/`I5` pass, `sqlx=0/0`, `pool=0/0`, `ratcheted=0`); `10/10` arch tests pass; `plugin-contract-report` `sqlx::` files `4 -> 1`; `cargo check --workspace --lib` clean; `0` clippy warnings in all Phase B files; `159/159` `api-types`/`executors`/`db` tests pass. |

---

## 5. Monolith Modularization Sweep (Phase C — Completed)

Phase C decomposed all 11 remaining targeted monoliths (`38,638` L total) into `126` cohesive files (`0` files over the `1,500`-line ceiling; max touched/created file `996` L, max sibling in scope `1,243` L) using zero-breakage Rust 2018+ (`<name>.rs` + `<name>/*.rs`) and React hook/subcomponent facades:

| ID | Owned Scope (Exclusive) | Decomposition | Verification Result |
| --- | --- | --- | --- |
| **PC-1** | `crates/plugins/src/package.rs` + `package/*` | `4,304` L → `9` files (`package.rs` `75` L, max `839` L) | `generate-contribution-kinds --check` pass; `83/83` package/contribution tests pass; `clippy -D warnings` & `rustfmt` clean. |
| **PC-2** | `crates/agents/src/history/mod.rs` + `history/*` | `4,342` L → `10` touched/new files (`mod.rs` `353` L, max `720` L) | `90/90` `agents::history` tests pass; `clippy -D warnings` & `rustfmt` clean. |
| **PC-3** | `crates/server/src/host_ops/mod.rs` + `host_ops/*` | `3,710` L → `9` touched/new files (`mod.rs` `177` L, max `738` L) | `39/39` `server::host_ops` tests pass; `cargo check` & `rustfmt` clean. |
| **PC-4** | `frontend/src/components/kanban/canvas/SessionCanvasView.tsx` + `session-canvas/*` | `3,333` L → `14` files (`SessionCanvasView.tsx` `15` L, max `503` L) | `354/354` `kanban` Vitest tests pass; `tsc` & `eslint --max-warnings 0` clean. |
| **PC-5** | `crates/plugins/src/worker_host.rs` + `worker_host/*` | `4,027` L → `9` files (`worker_host.rs` `22` L, max `996` L) | `39/39` `plugins` worker tests pass; `clippy -D warnings` & `rustfmt` clean. |
| **PC-6** | `crates/agents/src/skills.rs` + `skills/*` + `windows-hidden-background-commands.test.js` | `3,889` L → `8` files (`skills.rs` `47` L, max `932` L) | `39/39` `agents::skills` tests pass; `clippy -D warnings`, `rustfmt`, & `1/1` node contract test pass. |
| **PC-7** | `crates/server/src/host/collaboration.rs` + `collaboration/*` | `4,503` L → `10` files (`collaboration.rs` `373` L, max `932` L) | `24/24` `host::collaboration` tests pass; `I2` `sqlx=0/0 pool=0/0` & `rustfmt` clean. |
| **PC-8** | `frontend/src/features/host-browser/HostBrowserPanel.tsx` + `panel/*` + `browser-host-architecture.test.js` | `2,401` L → `13` files (`HostBrowserPanel.tsx` `365` L, max `682` L) | `35/35` `HostBrowserPanel` Vitest tests pass; `tsc` & `eslint --max-warnings 0` clean. |
| **PC-9** | `crates/server/src/host/surface.rs` + `surface/*` | `3,426` L → `7` files (`surface.rs` `539` L, max `864` L) | `8/8` `host::surface` tests pass; `I2` `sqlx=0/0 pool=0/0` & `rustfmt` clean. |
| **PC-10** | `crates/server/src/host/product.rs` + `product/*` | `2,322` L → `8` files (`product.rs` `142` L, max `635` L) | `9/9` `host::product` tests pass; `I2` `sqlx=0/0 pool=0/0` & `rustfmt` clean. |
| **PC-11** | `frontend/src/components/file-tree/FileTreePanel.tsx` + `panel/*` + filetree regression tests | `2,379` L → `11` files (`FileTreePanel.tsx` `345` L, max `513` L) | `85/85` `file-tree` Vitest tests pass; `tsc` & `eslint --max-warnings 0` clean. |
| **V3** | Global verification + `browserHostEvent.test.ts` sync (`usePluginPanelActions.ts`) + spec update | `126` files in scope, `0` over `1,500` L | `arch:check` `0` violations (`I1`–`I5` pass, `I2` `107` files `sqlx=0/0 pool=0/0`); `10/10` arch tests; `plugin:no-privilege` pass; `generate-contribution-kinds --check` pass; `350/350` Rust unit tests pass; `tsc` `0` errors; `eslint --max-warnings 0` pass; `62/62` Vitest files (`550/550` tests) pass. |

---

## 6. Scheduled Compatibility-Window Holds (Deferred)

Retained intentionally until explicit migration windows open (never removed silently):

1. `legacy-design` → `tahoe-design` Tailwind cascade scope rename (`160` references).
2. `@vibex/pulse-sdk` / `vibex-pulse` → `@dimoai/pulse-sdk` v2 migration.
3. Post-migration retirement of `scripts/generate-tauri-bridge-manifest.js` once the Tauri→Electron auto-upgrade bridge closes.
