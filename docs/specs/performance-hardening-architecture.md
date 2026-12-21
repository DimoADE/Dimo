# Dimo Zero-Compromise Performance Hardening Architecture

Normative engineering specification and file-disjoint execution plan for Dimo's zero-compromise performance upgrade across SQLite persistence, Rust Host runtime, Git/Filesystem/Plugin services, Electron desktop shell, and React 19 workbench. Grounded in [`docs/architecture.md`](../architecture.md), [`docs/specs/stability-100x-architecture.md`](stability-100x-architecture.md), [`ADR-0078`](../adr/0078-host-command-registry-single-seam.md), [`ADR-0080`](../adr/0080-windows-desktop-memory-and-performance.md), [`ADR-0090`](../adr/0090-electron-thin-shell-and-desktop-sidecar.md), [`ADR-0091`](../adr/0091-sqlite-single-authority-conversation-projection.md), and [`maiden-skill`](../../.agents/skills/maiden-skill/SKILL.md).

---

## 1. Non-Negotiable Engineering Guardrails

Every optimization in this specification satisfies all three binding constraints:

1. **No Added Control or Scheduling Complexity**: Prefer deleting waste, fixing misrouted pools, and removing redundant work over introducing new orchestrators, dual storage engines, or heuristic eviction schedulers.
2. **Zero Feature or UX Sacrifice**: Preserve every existing capability, visual language (including macOS glass surfaces and platform-specific `<webview>` safety guards), editor parity, and multi-client protocol contract.
3. **Zero Stability Regression**: Preserve single-authority SQLite consistency, per-item batch `SAVEPOINT` error isolation, Windows Git `fsmonitor` safety isolation, and cross-platform memory allocator stability.

---

## 2. Explicitly Rejected Over-Optimizations

The following proposals were evaluated against the codebase and **explicitly rejected** because they violate Section 1:

| Rejected Proposal | Code-Grounded Rejection Rationale |
| --- | --- |
| Dual-engine `rusqlite` writer alongside SQLx | Splits `WritePool(1)` single-writer authority, bypasses `EventService` SQLite hooks and `CommitVisibilityFence`, and reintroduces cross-connection `SQLITE_BUSY`. |
| Deferred `conversation_timeline_rows` checkpoints (5–10s lag) | Breaks SQLite single-authority reads across multi-window, WebUI, mobile, and search; demands a fragile in-memory/DB merge and crash-replay scheduler. |
| Forced offscreen Spatial Canvas eviction / aggressive 2m `<webview>` teardown | Destroys live editor cursors, scroll state, forms, and active tabs; macOS `shouldKeepPaintableWhenInactive` (`electronBrowserViewportLayout.ts`) guards against macOS Chromium compositor black frames. |
| Introducing CodeMirror 6 alongside Monaco | Duplicates editor infrastructure and fragments keybindings, IntelliSense, search, and plugin completion (`monacopilot`). |
| Re-enabling `core.fsmonitor` in `GitCli` | `crates/git/src/cli/ops.rs` disables `core.useBuiltinFSMonitor` defensively; enabling it spawns persistent daemons that lock Windows worktree directories during cleanup. |
| Migrating desktop transport to UDS / Named Pipe or breaking Remote Protocol v1 | Chromium Renderer `fetch`/`WebSocket` cannot speak UDS directly (forcing IPC double-hops), and protocol forks break WebUI/iOS/Android parity. |
| Blindly removing `serde_json/preserve_order` or forcing `mimalloc` | Config write-back key order and deterministic schema/hash snapshots rely on stable order; replacing system allocators across OS targets requires dedicated soak validation. |
| Building a central VFS daemon across watchers/search/git | Adds a complex stateful subsystem when 90% of gains come from fixing 4 localized bugs (pre-filter skip-dirs, `spawn_blocking`, top-K heap, `git diff --numstat`). |

---

## 3. Verified Bottlenecks & Zero-Compromise Remedies

### 3.1 SQLite Persistence & Idle Memory Reclamation (`W1`)

- **Read-on-`WritePool(1)` pollution & broken `WalCheckpointOwner` shrink**: `WritePool(1)` increments `CommitVisibilityFence` on every `after_release`, including read-only `SELECT`s. Periodic readers (`WorkspaceHostStore`, `bot_runtime`, `delegation`, `chat_inbound`, `collaboration`, `pr_monitor`, `ConversationLivePipeline`) reset `WalCheckpointOwner::last_activity_at` every ≤ 2s, permanently starving 10s WAL truncation and 30s `PRAGMA shrink_memory` (~100–128 MiB retained page cache).
  - *Fix*: Route read-only queries to `ReadPool(4)` and drive `WalCheckpointOwner` idle/write accounting directly from SQLite's native `sqlite3_commit_hook` (`CommitVisibilityFence::write_generation()`, zero extra SQL queries on release); wait on `wait_until_visible(target_gen)` in `EventService::create_hook` (capturing `target_gen` synchronously inside `commit_hook`) to eliminate `sqlx-core` `Pool::num_idle()` visibility races.
- **198 unbatched startup migration `UPDATE`s**: `crates/db/src/lib.rs` runs 198 individual autocommit `UPDATE _sqlx_migrations` statements on every launch.
  - *Fix*: Query stored `(version, checksum)` once and only update mismatched rows inside a single transaction (0 writes on steady-state boot).
- **Missing hot indexes, uncached schema probes & `statement_cache_capacity`**:
  - *Fix*: Add partial/targeted indexes for `bot_worker_runs(status)`, `conversation_agent_bindings(acp_session_id)`, `sessions(external_session_id)`, `sessions(status, updated_at DESC)`, and `conversation_turns(status, conversation_id, ordinal)`; drop strictly redundant `idx_workflow_events_run` (retaining `idx_conversation_events_turn_sequence` for `FOREIGN KEY (turn_id) ON DELETE SET NULL` and turn-scoped lookups); cache `ensure_pulse_schema` per verified persistent DB path; raise `statement_cache_capacity` to 512 with `.max_lifetime(None)` on SQLite pools; fix `health.rs` nonexistent `byte_len` fallback.

### 3.2 Conversation Projection Hot Path (`W2`)

- **3× redundant JSON parsing & per-flush state cloning**: `ConversationEventAppender::append_batch` re-parses `normalized_json` twice inside `BEGIN IMMEDIATE` and a third time during publishing, deep-clones `WriteSideProjectorState`, issues `SAVEPOINT sp_item` even for 1-item batches, runs `SELECT COUNT(*)` across all conversation rows on every 400ms flush, and triggers `notify_space_turn_streaming` on `WritePool(1)` even for non-collaboration chats.
  - *Fix*: Carry typed `Arc<ConversationEvent>` through batch application and publishing; skip `SAVEPOINT` only when `range.len() == 1` (preserve per-item isolation for multi-item batches); mutate `WriteSideProjectorState` in place with rollback invalidation on error; maintain `total_rows` incrementally; fix `backfill.rs` `.or` → `.or_else` and `ensure_turn_loaded_on_conn` double-fetch; deduplicate `(conversation_id, row_id)` ops inside `SearchSidecar` batches; route `post_commit.rs` and `collaboration/routing.rs` read probes to `ReadPool(4)`.

### 3.3 Host EventBus, Scoped Wakeups, WS Isolation & Server Runtime (`W3`)

- **Defeated zero-copy `HostEventBus`**: `bot_runtime::spawn_worker_event_bridge` calls legacy `events.subscribe()`, forcing every emitted event across the server to re-parse into `serde_json::Value` (`IndexMap`).
  - *Fix*: Migrate to `events.subscribe_topic(...)` for `"conversation-after-turn"` and rate-limit channels.
- **`DurableWakeTarget::All` read storm & multiplexed WS drop**: Every SQLite commit wakes every WS client to re-query all active subscriptions; a single lagging `LiveDelta` frame evicts the entire multiplexed WebSocket.
  - *Fix*: Scope durable wakeups to affected conversation/workflow targets where available; detach only the lagging `LiveDelta` subscription on queue saturation instead of dropping the whole socket.
- **Transport, crypto, background pollers & release profile**:
  - *Fix*: Add `tower-http` HTTP compression and static asset `ETag`/`Cache-Control`; cache `LessSafeKey` and use atomic `last_used` in `E2eeSession`; move `bot_runtime` remote worker reconciliation, `chat_inbound`, `delegation` deadline watchdog, and `pr_monitor` read polls onto `ReadPool(4)` with event-driven/relaxed idle caps; enable `lto = "thin"` in `[profile.release]`.

### 3.4 Git, File Search, Watcher, Stdio Framing, Browser Host & Plugin Runtime (`W4`)

- **Blocking async workers & redundant allocations**:
  - *Fix*: Reuse line buffers, use `String::from_utf8` fast path, and stop deep-cloning `params` in `JsonRpcStdioTransport`; check `should_skip_dir` before `canonicalize_lossy` in `filesystem_watcher.rs`; deduplicate `FileSearchService` keys, offload `match_entries` to `spawn_blocking` with top-K selection, and batch deletes; parallelize `search_workspace_text_at_path` with 8 KiB binary detection.
- **Git `stats_only` over-reading**: Add a `git diff --numstat` fast path for `stats_only` requests so diff badges never load up to 64 MiB of file contents into RAM (while strictly retaining `core.fsmonitor=` and `core.useBuiltinFSMonitor=false`).
- **Browser host & plugin runtime**: Offload PNG decode/scale/composite and `std::fs::read` in `crates/browser-host` to `tokio::task::spawn_blocking`; cache `PluginWorkerRuntimeProvider::resolve()` without spawning `node --version` per call; offload `WorkerHost::spawn_lightweight` directory hashing; relax `plugin-link-watch` resync cadence to 30s while keeping `~/.dimo/plugins` auto-discovery and runtime `dimo plugin link` hot-reload active.

### 3.5 Frontend Rendering, Compiler Hygiene & Electron Main (`W5`)

- **React Compiler production misconfiguration**: `frontend/vite.config.ts` sets `target: '18'` on React 19.2.8 and leaves `enableResetCacheOnSourceFileChanges: true` active in production builds, leaking 2,422 SHA-256 HMR strings into `dist/`.
  - *Fix*: Set `target: '19'` and gate `enableResetCacheOnSourceFileChanges` to `command === 'serve'`.
- **Streaming `React.memo` thrashing, forced reflows & KaTeX remounts**:
  - *Fix*: Stabilize the 13 per-`conversationId` callbacks in `conversationTimelineView.ts`; add a tail-only measurement fast path in `useTimelineScrollController.ts` while preserving full remeasure on conversation switch, expand/collapse, and prepend; stabilize `AstryxMarkdown` dynamic `span`/`input` components via ref/context and add an LRU cache for `katex.renderToString`; bound `shikiHighlighter` cache by total characters.
- **Scroll reflows, eager bundle loads & Electron main-thread sync I/O**:
  - *Fix*: Replace global capturing unthrottled `window` scroll listeners in `ElectronBrowserWebview.tsx` with passive rAF-coalesced geometry sync (retaining macOS `shouldKeepPaintableWhenInactive`); gate `preloadMonacoEditor()` in `DockviewPreviewPanel.tsx` to text/code previews; fix full-store Zustand subscriptions in `GitLogView.tsx` and `SearchPalette.tsx`; cache extracted `@font-face` rules per stylesheet via `WeakMap` in `AppSurfaceHost.tsx`; cache non-null `canonicalHome` in `electron/src/main/protocol.ts`; lazy-connect `RemoteHostEventBridge` only when a remote host window is active.

---

## 4. File-Disjoint Execution Waves

All five tracks own strictly disjoint file sets to enable conflict-free parallel implementation:

| Wave | Scope | Owned Paths (Strict) | Primary Verification |
| --- | --- | --- | --- |
| **W1** | DB Pool Hygiene, WAL Shrink, Migrations & Indexes | `crates/db/src/lib.rs`, `crates/db/src/wal_owner.rs`, `crates/db/src/health.rs`, `crates/db/src/models/workspace_host_store.rs`, `crates/db/src/models/pulse/mod.rs`, `crates/db/src/models/conversation_event.rs`, `crates/db/migrations/*`, `crates/services/src/services/events.rs` | `cargo test -p db`, `cargo test -p services --lib -- services::events::streams::tests::`, `pnpm run prepare-db:check` |
| **W2** | Conversation Projection & Search Sidecar | `crates/conversations/src/**` | `cargo test -p conversations` |
| **W3** | Host EventBus, WS, E2EE, HTTP Compression & Pollers | `crates/server/src/bot_runtime/**`, `crates/server/src/composition/mod.rs`, `crates/server/src/ws.rs`, `crates/server/src/host/events.rs`, `crates/server/src/host/project_summary_stream.rs`, `crates/server/src/e2ee.rs`, `crates/server/src/runtime/mod.rs`, `crates/server/Cargo.toml`, `crates/server/src/chat_inbound/mod.rs`, `crates/delegation/src/orchestration/reactors.rs`, `crates/services/src/services/pr_monitor.rs`, `Cargo.toml` | `cargo test -p server`, `cargo clippy --workspace` |
| **W4** | Git, FileSearch, Watcher, JsonRpc, BrowserHost & Plugins | `crates/utils/src/jsonrpc_stdio.rs`, `crates/services/src/services/filesystem_watcher.rs`, `crates/services/src/services/file_search.rs`, `crates/services/src/services/diff_stream.rs`, `crates/server/src/host_ops/file_search.rs`, `crates/git/src/diff_ops.rs`, `crates/git/src/cli/ops.rs`, `crates/browser-host/src/cli_ops.rs`, `crates/browser-host/src/capture.rs`, `crates/plugins/src/runtime.rs`, `crates/plugins/src/worker_host/host.rs`, `crates/plugins/src/link_watch.rs`, `crates/server/src/composition/startup_helpers.rs` | `cargo test -p utils -p git -p services -p browser-host -p plugins` |
| **W5** | Frontend Rendering, Compiler & Electron Shell | `frontend/vite.config.ts`, `frontend/src/features/conversation/conversationTimelineView.ts`, `frontend/src/components/NormalizedConversation/useTimelineScrollController.ts`, `frontend/src/components/NormalizedConversation/AstryxMarkdown.tsx`, `frontend/src/utils/shikiHighlighter.ts`, `frontend/src/features/host-browser/ElectronBrowserWebview.tsx`, `frontend/src/components/panels/DockviewPreviewPanel.tsx`, `frontend/src/components/panels/git/GitLogView.tsx`, `frontend/src/components/search/SearchPalette.tsx`, `frontend/src/components/plugins/AppSurfaceHost.tsx`, `frontend/src/features/plugins/pluginEsmEvaluator.ts`, `electron/src/main/protocol.ts`, `electron/src/main/remoteHostEventBridge.ts`, `electron/src/main/index.ts` | `pnpm run frontend:check`, `pnpm run frontend:lint`, `pnpm --filter ./frontend test`, `pnpm run electron:check`, `pnpm run electron:test` |

---

## 5. Controlled Follow-Up Items (Require Visual / Platform Soak Validation)

Tracked for subsequent dedicated waves once visual parity or per-agent compatibility is independently verified:

1. Pure CSS macOS `HostGlass` replacement (requires macOS visual parity sign-off).
2. Occluded center Dockview group visibility suspension while Spatial Canvas covers center stage (preserving exposed sidebars and zero DOM eviction).
3. Internal `Electron Main <-> dimo-server` binary screenshot channel (no Remote Protocol v1 change).
4. Standalone minimal HTML entry for `desktop-toast` window.
5. Materialized `sessions.last_activity_at` and legacy UUID index normalization migration.
