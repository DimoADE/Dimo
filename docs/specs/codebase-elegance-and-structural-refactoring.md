# Codebase Elegance & Structural Refactoring Specification

Normative architectural refactoring specification for Dimo, grounded in [`docs/architecture.md`](../architecture.md), [`maiden-skill`](../../.agents/skills/maiden-skill/SKILL.md) (≤ 1,500-line file ceiling, single source of truth, zero residue), and [`scripts/check-arch-invariants.mjs`](../../scripts/check-arch-invariants.mjs) (`I1`–`I5`).

---

## 1. Structural Baseline & Current State

| Dimension | Current State | Normative Target |
| --- | --- | --- |
| **Architecture Invariant Gate (`I1`–`I5`)** | `0` violations, `0` errors, `10` warnings (`0` `I2` ratchet drift warnings; `8` unused `I3` plugin contribution kinds; `2` `I4` reverse DB dependencies). | Maintain `0` violations & `0` `I2` drift; eliminate `I4` reverse deps in Phase B-1; reconcile `I3` unused kinds in Phase B-3. |
| **Modularized Core Monoliths (Phase A, all ≤ 1,500 L)** | 5 largest monoliths decomposed into 84 cohesive files (max `1,362` L, `0` files over ceiling): `crates/agents/src/runtime/` (13 files, max 1,347 L), `crates/services/src/services/mcp/` (15 files, max 1,102 L), `crates/plugins/src/host_capability_broker/` (11 files, max 1,326 L), `frontend/src/features/collaboration/space/` (33 files, max 1,362 L), `frontend/src/contexts/PanelActionsContext.tsx` + `panel-actions/` (11 files, max 971 L). | Keep all new and refactored modules `≤ 1,500` lines; split remaining > 1,500-line monoliths in Phase C (`package.rs`, `worker_host.rs`, `history/mod.rs`, `skills.rs`, `host_ops/mod.rs`, `SessionCanvasView.tsx`, `HostBrowserPanel.tsx`, `FileTreePanel.tsx`). |
| **Host Transport Hook Naming (`Tauri` → `Host`)** | `frontend/src/hooks/useHostPatchStream.ts` and `useHostTerminal.ts` replace legacy `useTauri*` hooks across all callers and contract tests with zero compatibility shims. | Maintain Host-neutral naming across `frontend/src/hooks/` and `frontend/src/lib/transport/`. |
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
    V1["V1: Completeness, Consistency & Executability Audit\n(+ sync CAPABILITY_BROKER & layout contract tests)"]
  end

  S0 --> T1 & T2 & T3 & T4 & T5
  T1 & T3 & T4 --> T6
  T2 --> T7
  T5 & T6 & T7 --> V1
```

### Task Ownership & Verification Matrix

| ID | Wave | Owned Scope (Exclusive) | Dependencies | Verification Result |
| --- | --- | --- | --- | --- |
| **T1** | Wave 1 | `scripts/check-arch-ratchet.json`, `crates/server/src/product_mcp.rs`, `crates/server/src/host/catalog/release_download.rs`, `crates/server/src/host/connectivity/e2ee_client.rs`, stale `plugins/open-connector/` | `S0` | `I2` warnings `4 -> 0` (`sqlx 167/167`, `pool 292/292`); `cargo check -p server --tests` clean on touched files. |
| **T2** | Wave 1 | `frontend/src/hooks/useHostPatchStream.*`, `frontend/src/hooks/useHostTerminal.*`, 6 callers, `frontend/tests/history-loading-and-terminal-copy.test.js` | `S0` | `12/12` Vitest pass; `4/4` node contract tests pass; `0` ESLint/TS errors. |
| **T3** | Wave 1 | `crates/agents/src/runtime.rs` → `crates/agents/src/runtime/` (13 files, max 1,347 L) | `S0` | `87/87` unit + `7/7` integration tests pass; `clippy -D warnings` clean; `rustfmt` clean. |
| **T4** | Wave 1 | `crates/services/src/services/mcp/mod.rs` → `crates/services/src/services/mcp/*` (15 files, max 1,102 L) | `S0` | `39/39` MCP tests pass; `clippy -D warnings` clean; `rustfmt` clean. |
| **T5** | Wave 1 | `frontend/src/features/collaboration/space/CollaborationSpaceRuntime.tsx` → `space/*` (15 new modules, max 1,362 L) | `S0` | `20/20` space Vitest tests pass; ESLint `--max-warnings 0` pass; `0` TS errors in refactored files. |
| **T6** | Wave 2 | `crates/plugins/src/host_capability_broker.rs` → `host_capability_broker/` (11 files, max 1,326 L) | `T1, T3, T4` | `141` unit + `136` integration tests pass; `clippy -D warnings` clean; `rustfmt` clean. |
| **T7** | Wave 2 | `frontend/src/contexts/PanelActionsContext.tsx` → `panel-actions/` (10 submodules, max 971 L) | `T2` | `32/33` Vitest pass (1 pre-existing baseline failure at line 1112); ESLint `--max-warnings 0` pass; `0` TS errors. |
| **V1** | Wave 3 | Global audit + sync `scripts/check-arch-shared.mjs`, `scripts/check-arch-invariants.test.mjs`, and `frontend/tests/*-regressions/constraints.test.js` | `T5, T6, T7` | `arch:check` `0` violations / `0` errors / `10` warnings; `10/10` arch tests pass; `plugin:no-privilege` pass; `84/84` files `≤ 1,500` L. |

---

## 4. Follow-On Roadmap (Phase B & C — Planned Architectural Tracks)

These higher-blast-radius tracks are intentionally separated from Phase A because they modify cross-crate ports, SQLite persistence ownership, or global CSS/package contracts:

1. **Phase B-1 — Eliminate `I4` Reverse Dependencies (`crates/db` → `executors` / `automation`)**:
   - Extract `ExecutorProfileId` / `ExecutorConfig` pure DTOs to `crates/api-types` and decouple `ExecutorAction` persistence from `crates/executors::actions::mod.rs` (coordinating with `I5` AST checks in `scripts/check-arch-invariants.mjs`).
   - Relocate `SqliteAutomationStore` port implementation (`crates/db/src/models/automation_v2.rs`) to an adapter layer above `automation` and `db` so `crates/db` no longer depends on `automation`.
2. **Phase B-2 — `I2` Host SQL Port Migration**:
   - Systematically move direct `sqlx` / pool queries out of the remaining 19 files in `crates/server/src/host/` (prioritizing `collaboration.rs` and `surface.rs`) into `crates/db` repositories and `crates/application` ports, ratcheting `i2HostSql` down to zero.
3. **Phase B-3 — `I3` Contribution Kinds Reconciliation**:
   - Retire or archive `provider.remote.provisioner` (unused after `remote-ssh` plugin retirement) and resolve the 7 unused `preview` contribution kinds in `packages/plugin-contract/catalog/contribution-kinds.v1.json`.
4. **Phase C — Remaining Monolith Splits & Global Renames**:
   - Split remaining > 1,500-line files (`crates/plugins/src/package.rs`, `worker_host.rs`, `crates/agents/src/history/mod.rs`, `skills.rs`, `crates/server/src/host_ops/mod.rs`, `SessionCanvasView.tsx`, `HostBrowserPanel.tsx`, `FileTreePanel.tsx`).
   - Plan dedicated breaking-change windows for `legacy-design` → `tahoe-design` Tailwind scope rename, `@vibex/pulse-sdk` → `@dimoai/pulse-sdk` v2 migration, and post-migration retirement of `scripts/generate-tauri-bridge-manifest.js`.
