# 跨项目关联与 Agent 沙箱放行规格（P0）

状态：规划中（可执行规格）  
范围：核心数据模型、Host Command Registry、Agent 引擎沙箱放行、项目导入/设置/会话/权限拦截 UI。  
前置原则：严格保留 Dimo 现有「1 Project = 1 目录（0 或 1 个 Git 仓库）」的清爽项目模型（不回退 `ProjectError::MultiRepoRetired`），通过**显式关联引用（Project Links）**与**会话临时挂载目录（Session Extra Directories）**解决跨项目协同被沙箱拦截的问题。

---

## 1. 目标与非目标

### 1.1 目标

1. **导入即关联**：用户在导入或新建项目时，除扫描嵌套子仓库外，可直接勾选 Dimo 中已有的其他项目或添加磁盘上任意外部目录作为关联目录。
2. **随时可维护**：在「设置 → 项目与关联」、项目右键菜单以及会话工具栏中，均可查看与调整当前项目的持久关联或当前会话的临时挂载目录。
3. **全引擎沙箱放行**：将关联目录统一汇入 `additional_directories`，穿透至 Claude Code Native、Codex Native、Muse Native 及具备 `additionalDirectories` 能力的 ACP Agent（含 Antigravity），并支持**会话运行期热更新**。
4. **上下文与附件对齐**：向 Agent 注入结构化 `<linked_projects>` 上下文，放宽聊天文件/图片附件校验边界至已授权关联目录。
5. **拦截闭环**：当 Agent 访问未关联项目触发权限请求（或 Codex `auto` 沙箱报错）时，在既有权限卡片/提示条中提供一键「本次会话关联」或「永久关联到当前项目」。

### 1.2 非目标（留给 P1 / P2）

- 跨项目联合 Worktree 创建与多仓 Diff Review（见 [`multi-project-worktree-isolation.md`](multi-project-worktree-isolation.md)）。
- `.code-workspace` 自动发现、协作空间（助手/群组）多项目协同、只读沙箱策略与敏感路径黑名单护栏（见 [`cross-project-discovery-collaboration-and-guardrails.md`](cross-project-discovery-collaboration-and-guardrails.md)）。

---

## 2. 端到端数据流

```mermaid
flowchart LR
  UI["导入弹窗 / 设置页 / 会话挂载 / 权限卡片"] -->|HostCommandRegistry| APP["crates/application (DomainCommand)"]
  APP --> DB["SQLite: project_links & session_extra_directories"]
  DB --> HOST["crates/conversations/src/host.rs\nresolve_workspace_additional_directories"]
  HOST -->|"stored + canonical 路径"| TURN["turn/binding.rs & turn/start.rs"]
  HOST -->|"<linked_projects> 上下文"| PROMPT["turn/commit.rs"]
  HOST -->|"附件边界白名单"| ATTACH["read_workspace_file_link / image_block"]
  TURN --> CLAUDE["Claude Native\nadditionalDirectories / --add-dir"]
  TURN --> CODEX["Codex Native\nworkspaceWrite.writableRoots"]
  TURN --> MUSE["Muse Native\nworkspaceRoots"]
  TURN --> ACP["ACP Runner\nsession/new|resume|load|fork (能力协商)"]
```

---

## 3. 数据模型与 SQLite 迁移

### 3.1 迁移文件

新增迁移：`crates/db/migrations/<YYYYMMDDHHMMSS>_project_links_and_session_extra_dirs.sql`，执行 `pnpm run prepare-db` 更新 `.sqlx/` 缓存。

```sql
-- 持久化项目级关联：支持指向已有 Project 或任意外部目录
CREATE TABLE IF NOT EXISTS project_links (
    id                 BLOB PRIMARY KEY,
    project_id         BLOB NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    target_project_id  BLOB REFERENCES projects(id) ON DELETE CASCADE,
    external_path      TEXT,
    label              TEXT,
    access_mode        TEXT NOT NULL DEFAULT 'read_write'
                       CHECK (access_mode IN ('read_write', 'read_only')),
    sort_order         INTEGER NOT NULL DEFAULT 0,
    created_at         TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at         TEXT NOT NULL DEFAULT (datetime('now')),
    CHECK (
        (target_project_id IS NOT NULL AND external_path IS NULL) OR
        (target_project_id IS NULL AND external_path IS NOT NULL)
    ),
    CHECK (target_project_id IS NULL OR target_project_id != project_id)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_project_links_target_project
    ON project_links(project_id, target_project_id)
    WHERE target_project_id IS NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_project_links_external_path
    ON project_links(project_id, external_path)
    WHERE external_path IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_project_links_project_id
    ON project_links(project_id, sort_order, created_at);

-- 会话级临时挂载目录：不污染项目配置，随会话销毁级联清理
CREATE TABLE IF NOT EXISTS session_extra_directories (
    id                 BLOB PRIMARY KEY,
    session_id         BLOB NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    target_project_id  BLOB REFERENCES projects(id) ON DELETE SET NULL,
    path               TEXT NOT NULL,
    label              TEXT,
    access_mode        TEXT NOT NULL DEFAULT 'read_write'
                       CHECK (access_mode IN ('read_write', 'read_only')),
    created_at         TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (session_id, path)
);

CREATE INDEX IF NOT EXISTS idx_session_extra_dirs_session_id
    ON session_extra_directories(session_id, created_at);
```

### 3.2 Rust 模型与类型生成

在 `crates/db/src/models/project_link.rs` 与 `crates/api-types/` 中定义以下类型，注册至 [`crates/server/src/bin/generate_types.rs`](../../crates/server/src/bin/generate_types.rs) 并运行 `pnpm run generate-types` 生成 `shared/types.ts`：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum LinkedDirectoryAccessMode {
    ReadWrite,
    ReadOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct ProjectLinkView {
    pub id: Uuid,
    pub project_id: Uuid,
    pub target_project_id: Option<Uuid>,
    pub resolved_path: String,
    pub display_name: String,
    pub is_git: bool,
    pub path_exists: bool,
    pub access_mode: LinkedDirectoryAccessMode,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct SessionExtraDirectoryView {
    pub id: Uuid,
    pub session_id: Uuid,
    pub target_project_id: Option<Uuid>,
    pub path: String,
    pub display_name: String,
    pub is_git: bool,
    pub path_exists: bool,
    pub access_mode: LinkedDirectoryAccessMode,
    /// `project_link` 来自所属项目持久关联；`session_override` 来自本会话临时挂载
    pub source: SessionDirectorySource,
}
```

### 3.3 校验规则（非 Fail-Fast 批量校验）

在 `crates/services/src/services/project_link.rs` 中实现 `ProjectLinkService::validate_batch`，对批量提交条目执行**全量遍历并一次性返回全部违规项**（不遇到第一条就中止）：

1. 目标项目不得等于自身 `project_id`。
2. 外部目录必须为已存在的绝对目录路径，统一经 `normalize_windows_extended_path_prefix` 规范化；Windows 下采用大小写不敏感去重。
3. 若外部路径与某个已导入 `Project.root_path` 完全相同，自动归一为 `target_project_id` 引用（避免重复与路径漂移）。
4. 禁止将主项目自身 `root_path` 设为关联目录。
5. 单项目持久关联上限 `32` 个，单会话合并后总额外目录上限 `32` 个（P2 可通过配置调整，硬上限 `64`）。
6. 已保存的目录在磁盘上被移动/删除时不阻塞读取，返回 `path_exists: false`，由 UI 标注失效并提供一键移除或重新定位。

---

## 4. Host Command Registry 与事件契约

遵循 ADR-0078，在 [`crates/application/src/domain.rs`](../../crates/application/src/domain.rs) 注册命令并同步至 `shared/hostCommands.ts`、`crates/server/src/host_ops/` 与 `frontend/src/lib/api/`：

| `DomainCommand` 枚举 | 命令名 | 能力范围 | 请求参数 | 返回值 |
| :--- | :--- | :--- | :--- | :--- |
| `ProjectLinksList` | `get_project_links` | `application.call` | `{ project_id }` | `Vec<ProjectLinkView>` |
| `ProjectLinkAdd` | `add_project_link` | `application.call` | `{ project_id, target_project_id?, external_path?, label?, access_mode? }` | `ProjectLinkView` |
| `ProjectLinkRemove` | `remove_project_link` | `application.call` | `{ project_id, link_id }` | `()` |
| `ProjectLinksBatchSet` | `set_project_links` | `application.call` | `{ project_id, items: Vec<ProjectLinkInput> }` | `Vec<ProjectLinkView>` |
| `SessionExtraDirectoriesList` | `get_session_extra_directories` | `conversation.read` | `{ session_id }` | `Vec<SessionExtraDirectoryView>` |
| `SessionExtraDirectoryAdd` | `add_session_extra_directory` | `conversation.write` | `{ session_id, target_project_id?, path?, persist_to_project: bool }` | `Vec<SessionExtraDirectoryView>` |
| `SessionExtraDirectoryRemove` | `remove_session_extra_directory` | `conversation.write` | `{ session_id, entry_id }` | `Vec<SessionExtraDirectoryView>` |

**事件推送（`HostEventBus`）**：

- `ProjectLinksChanged { project_id: Uuid }`：项目关联增删后广播，驱动设置页、侧边栏与关联项目的会话工具栏实时刷新。
- `SessionExtraDirectoriesChanged { session_id: Uuid, effective_count: usize }`：会话目录变化后广播，同时触发对应活跃会话的目录刷新标记。

**向后兼容**：`ProjectCreate`（`create_project`）扩展可选字段 `linked_project_ids?: Vec<Uuid>`、`linked_external_paths?: Vec<String>`，缺失时默认空数组，保持 Remote Protocol v1 兼容（变更后执行 `pnpm run remote-protocol-schema`）。

---

## 5. Agent 运行时、沙箱穿透与上下文注入

### 5.1 目录汇合与双路径规范化

扩展 [`resolve_workspace_additional_directories`](../../crates/conversations/src/host.rs#L799-L838)（签名增加 `project_links: &[ProjectLinkView]` 与 `session_extras: &[SessionExtraDirectoryView]`，同步更新 `ConversationHost::resolve_additional_directories`）：

1. **汇合顺序**：`workspace_repos` → `project_links`（过滤 `path_exists == true`）→ `session_extras`（过滤 `path_exists == true`）。
2. **双路径授权（借鉴 T3Code `WorkspaceFolders.ts`）**：
   - 对每个目录记录 `stored_path`（经 `normalize_windows_extended_path_prefix` 规范化）。
   - 调用 `std::fs::canonicalize` 获取 `canonical_path`（同样剥离 Windows `\\?\` 前缀）。
   - 传给沙箱的 `additional_directories` **同时包含 `stored_path` 与不相等时的 `canonical_path`**，避免符号链接/挂载点在 OS 沙箱层被误拦截；提示词与 UI 仅展示 `stored_path`。
3. **去重与排除 `cwd`**：排除等于当前 `cwd`（及其 `canonical_path`）的条目，保持有序稳定去重（Windows 大小写不敏感）。

### 5.2 逐引擎放行与运行期热更新

| 引擎 | 代码位置 | 改动要点 | 热更新行为（增删关联目录后） |
| :--- | :--- | :--- | :--- |
| **Native Runner 公共层** | [`crates/agents/src/manager/runner/native.rs`](../../crates/agents/src/manager/runner/native.rs#L569)、[`crates/conversations/src/turn/start.rs`](../../crates/conversations/src/turn/start.rs#L352) | 解除 `start.rs` 对 `_additional_directories` 的忽略；每轮 `send_prompt` 传入最新目录列表并同步更新 `self.snapshot.additional_directories`。 | 下一轮 Turn 立即生效，无需重启会话。 |
| **Claude Code Native** | [`crates/agents/src/engine/claude.rs`](../../crates/agents/src/engine/claude.rs#L1060-L1081)、[`scripts/claude-native-driver.mjs`](../../scripts/claude-native-driver.mjs#L644-L650)、[`scripts/claude-native-cli.mjs`](../../scripts/claude-native-cli.mjs#L196-L201) | 对比本次 `params.additionalDirectories` 与活跃 query 的目录快照；若发生变化，在 `claude-native-driver.mjs` 中触发带 `resume: sessionId` 的 query 重建，确保 SDK 内部权限表刷新（不中断当前进行中的 Turn，待下一轮发送时切换）。 | 下一轮自动刷新 SDK `additionalDirectories` / `--add-dir`。 |
| **Codex Native** | [`crates/agents/src/engine/codex.rs`](../../crates/agents/src/engine/codex.rs#L633-L640)、[`crates/agents/src/engine/codex_protocol.rs`](../../crates/agents/src/engine/codex_protocol.rs#L227-L259) | `build_codex_turn_policy` 在每轮 `turn/start` 自动将最新 `additional_directories` 合并至 `sandboxPolicy.writableRoots`；若 `auto`/`acceptEdits` 模式下工具输出命中跨目录只读/权限拒绝错误，在错误分类器打标 `CrossDirectorySandboxBlocked { target_path }` 供 UI 展示快捷挂载按钮。 | 下一轮 `turn/start` 直接生效。 |
| **Muse Native** | [`crates/agents/src/engine/muse.rs`](../../crates/agents/src/engine/muse.rs#L742-L756) | 每轮 `turn/start` 发送最新 `workspaceRoots: [working_dir, ...additional_directories]`。 | 下一轮直接生效。 |
| **ACP（含 Antigravity 等）** | [`crates/agents/src/manager/runner/session.rs`](../../crates/agents/src/manager/runner/session.rs#L335-L586) | 1. 补齐 `fork_acp_session` 对 `additional_directories` 的能力协商转发；<br>2. 记录绑定时的 `bound_additional_directories_hash`；若后续目录列表变更且 Agent 声明了 `session_capabilities.additional_directories`，在下一轮发送前通过 `session/resume` 或 `session/load` 重建绑定以传入新目录。 | 支持 `additionalDirectories` 的 ACP 在下一轮自动重绑生效；不支持的 ACP 在 UI 诚实提示（见第 6.4 节）。 |

### 5.3 附件边界放宽

修改 [`read_workspace_file_link`](../../crates/conversations/src/host.rs#L569-L613) 与 [`read_workspace_image_block`](../../crates/conversations/src/host.rs#L615)：

- 将原先单一 `canonical_root` 校验改为 `allowed_roots: &[PathBuf]`（包含 `canonical(cwd)` 及所有已授权的 `canonical(additional_directories)`）。
- 支持相对 `cwd` 路径及落在任一 `allowed_roots` 内的绝对路径；若仍落在所有授权根目录之外，返回明确错误 `"File path must stay inside the workspace or linked projects"`。

### 5.4 `<linked_projects>` 系统上下文注入

在 `crates/conversations/src/turn/commit.rs`（首轮发送或 `additional_directories` 集合较上一轮变更时）拼装精简上下文块（总字节严格 ≤ `3,600` bytes，兼容 Codex 4KB 单条上下文上限）：

```xml
<linked_projects>
Current workspace: /path/to/frontend (git)
Linked directories authorized for cross-project work:
- backend (git): /path/to/backend
- shared-types (folder): /path/to/shared-types
Run git commands inside the specific repository directory when modifying linked repositories.
</linked_projects>
```

超出字节预算时保留高优先级条目（会话临时挂载 > 靠前的项目关联），末尾附加 `... (+N more linked directories)` 摘要，不截断半行路径。

---

## 6. 设置与 UI 设计规格

本节严格遵循 [`DESIGN.md`](../../DESIGN.md)、[`frontend/CLAUDE.md`](../../frontend/CLAUDE.md)、[`context-menu-surfaces.md`](context-menu-surfaces.md) 与 `maiden-skill`：

- **双层不透明材质**：窗口框架/侧栏使用 `--surface-sidebar` / `--surface-topbar`（`#f4f4f4` / `#1b1b1b`），卡片/弹窗/弹层使用 `--surface-card-strong` / `--surface-dialog` / `--surface-popover`（`#ffffff` / `#262626`），跨平台同色、禁用半透明混色与局部硬编码色值。
- **语义圆角与高度**：容器 `rounded-lg`（`12px`）、控件 `rounded-md`（`10px`）、紧凑内项 `rounded-sm`（`6px`）、状态胶囊 `rounded-full`；标准按钮/输入框/下拉选择高度 `32px`，次级按钮与下拉复用 `.raised-control`。
- **单边框与去装饰**：每个控件仅一个元素承担背景/边框/圆角/聚焦环；`.settings-card` 内兄弟行仅靠间距分隔，**不画内部横向分隔线**；禁止 `> 1px` 装饰性左侧彩条。
- **文案克制**：仅呈现帮助用户行动、决策、理解状态或恢复错误的文案；不出现 `SQLite`、`additional_directories`、`settings.json`、`HostCommandRegistry` 等实现术语。所有数字计数应用 `tabular-nums`。

### 6.1 设置入口：「设置 → 项目与关联」（`/settings/projects`）

1. **导航与搜索注册**
   - 在 [`SettingsLayout.tsx`](../../frontend/src/pages/settings/SettingsLayout.tsx#L87-L123) 的 `For Human` 分组、`/settings/worktrees` 之前新增导航项：
     - `path: '/settings/projects'`、`labelKey: 'projects'`、`icon: FolderKanban`（`lucide-react`）、`capability: 'application.call'`。
   - 在 [`settingsSearchCatalog.ts`](../../frontend/src/pages/settings/settingsSearchCatalog.ts) 注册 `projects` 页面及子项索引（`projects.linkedProjectsTitle`、`projects.addLinkedProject`）。
2. **页面布局（复用 `WorktreeSettings.tsx` 头部项目选择器模式）**
   - 顶部为页面标题与项目选择器行（`Select`，`.raised-control`，`h-8`，支持从路由 `?projectId=<uuid>` 直达）。
   - 主内容区使用 [`SettingsSection`](../../frontend/src/pages/settings/SettingsUi.tsx#L28)（标题与图标位于 `.settings-card` 外部，遵循 macOS 分组表单范式）：
     - **分组标题**：`关联项目与目录`（图标 `Link2`）
     - **分组说明**：`让当前项目的会话可直接读写关联目录，无需反复审批。`
     - **右上角动作（`action`）**：
       - 次级按钮 `关联已有项目`（`.raised-control`，点击打开搜索多选 Popover `--surface-popover`、`rounded-lg`）
       - 次级按钮 `添加外部文件夹`（`.raised-control`，调用 `FolderPickerDialog`）
     - **卡片内容（`.settings-card`）**：
       - 密集列表行（每行高度 `48px`，间距 `gap-1` 排列，**无内部底边分隔线**，hover 使用 `--surface-control-hover`，不发生几何抖动）：
         - 左侧：`FolderGit2` / `Folder` 图标 + 两行文字：第一行项目名（`text-sm font-medium text-foreground`），第二行规范路径（`font-mono text-xs text-muted-foreground truncate`）。
         - 失效状态：当 `path_exists === false` 时，在名称旁显示 Ayu Amber 状态标签（`AlertTriangle` 图标 + `路径不存在`，非仅靠颜色表达）。
         - 右侧：移除按钮（`Button variant="ghost" size="icon"`，`h-8 w-8`，`aria-label="移除关联"`，hover 仅图标变 `--destructive`）。
       - 空态：使用既有 `EmptyState` 组件（精简文案 `暂无关联项目`，直接附带「关联已有项目」按钮）。
   - 提交模式：单条增删即时生效（参考 `useLiveSettingsCommit` + 失败 `toast.error` 回滚），无需额外保存按钮。

### 6.2 项目导入弹窗改造（`ProjectFormDialog.tsx`）

在 [`ProjectFormDialog.tsx`](../../frontend/src/components/dialogs/projects/ProjectFormDialog.tsx#L547-L619)「打开现有文件夹」与「新建项目」两种模式的表单底部（提交按钮栏上方），新增可折叠区块 **「关联项目与目录（可选）」**：

```text
▸ 关联项目与目录（可选）                              已选 2 项
```

- **默认状态**：折叠（减少普通单仓导入的视觉噪声）；若扫描到多个嵌套子仓库且用户勾选 ≥ 2 个子仓库，自动在子仓库列表下方显示一条轻量复选框：`为选中的子项目互相建立关联`（默认勾选）。
- **展开状态**（在 `--surface-dialog` 内使用单层 `rounded-lg border border-border p-3` 容器）：
  1. **搜索已有项目**：单框搜索输入（`h-8 rounded-md`，遵循单边框规则）+ 最多 `max-h-36 overflow-y-auto` 的已有项目复选列表（显示项目名 + `font-mono text-xs` 路径，自动排除当前正在导入的路径）。
  2. **添加外部文件夹**：行尾 `Button variant="outline" size="sm"`（`h-8`，`FolderPlus` 图标 + `添加外部文件夹`），选中的外部目录以紧凑列表行展示并可移除。
- **提交行为**：调用 `createProject` 时一并提交 `linked_project_ids` 与 `linked_external_paths`；若开启了“子项目互相关联”，逐对调用 `set_project_links` 建立互相关联。

### 6.3 项目侧栏右键菜单（`ProjectQuickSwitcher.tsx`）

遵循 [`context-menu-surfaces.md`](context-menu-surfaces.md)「一条动作一个入口」原则：

- 在项目条目的右键菜单中新增菜单项：`管理关联项目…`（位于 `在终端中打开` / `初始化 Git` 之后，隐藏/删除之前）。
- 点击后直接导航至 `/settings/projects?projectId=<project.id>`（复用 6.1 节设置页，不另建平行弹窗）。

### 6.4 会话内临时挂载入口（Composer / 会话工具栏）

位置：[`ComposerContextFooter.tsx`](../../frontend/src/components/tasks/follow-up/ComposerContextFooter.tsx)（或会话底部工具栏次级操作区），不挤占主发送按钮与 Agent Bar：

- **触发按钮**：紧凑胶囊/图标按钮（`Link2` 图标 + 计数，仅在有挂载项时展示 `tabular-nums` 数字，如 `2`，无挂载时仅图标 + `aria-label="关联目录"`；高度 `28px` 或与邻近工具栏按钮齐平）。
- **Popover 内容**（`--surface-popover`、`rounded-lg`、宽 `320px`）：
  1. **来自项目关联**（仅当存在项时显示小节标题 `项目关联` `text-xs text-muted-foreground` + 右侧链接 `管理` 跳转 `/settings/projects?projectId=...`）：只读列出，避免在会话里误删全局配置。
  2. **仅本次会话挂载**（小节标题 `本会话临时添加`）：列出临时挂载项，每行右侧提供 `X` 移除按钮（即时触发 `remove_session_extra_directory`）。
  3. **底部操作行**：`关联已有项目`（切换为搜索列表）与 `选择文件夹`（调用 `FolderPickerDialog`）。
  4. **能力诚实提示（ADR-0058）**：若当前会话绑定的是不支持 `additionalDirectories` 的 ACP Agent 且存在关联目录，在 Popover 顶部显示一条紧凑 Ayu Amber 提示（`Info` 图标 + `当前 Agent 不支持自动目录放行，仍可能触发路径审批`）。

### 6.5 权限拦截卡片与沙箱报错闭环（`PermissionRequestCard.tsx`）

在 [`PermissionRequestCard.tsx`](../../frontend/src/components/NormalizedConversation/conversation/PermissionRequestCard.tsx#L145-L230) 的现有 Capsule 结构内扩展，**不新增第二套审批弹窗**：

1. **路径识别**：解析 `request.details` 中的 `blockedPath` / `primaryPath`；若该路径落在当前 `cwd` 之外，匹配是否命中某个已导入 `Project.root_path`（命中则展示目标项目名，未命中则展示其父目录名）。
2. **展开抽屉增强（`permission-capsule-drawer`）**：
   - 在路径信息下方呈现一条紧凑提示行：`目标位于当前工作区之外 · 属于项目 <项目名>`（未导入时显示目录路径）。
   - 在既有「仅本次允许 / 本会话允许」动作旁，追加两个清晰次级动作（`.raised-control`，`h-7 text-xs`）：
     - `本会话关联此项目` → 先调用 `add_session_extra_directory(persist_to_project: false)`，再提交本次 `allow_once` 审批。
     - `永久关联到当前项目` → 先调用 `add_session_extra_directory(persist_to_project: true)`，再提交本次 `allow_once` 审批。
3. **Codex `auto` 模式静默拒绝恢复提示**：当检测到 `CrossDirectorySandboxBlocked` 事件时，在时间线错误条（沿用现有 `LiveFeedbackBar` / 错误卡片）附加单行恢复动作：`将 <项目名/目录> 关联到本会话并重试`。

### 6.6 双语文案规范（i18n 键值）

| 命名空间与键 | `zh-CN` | `en` |
| :--- | :--- | :--- |
| `settings:nav.projects` | 项目与关联 | Projects & Links |
| `settings:projects.linkedTitle` | 关联项目与目录 | Linked Projects & Folders |
| `settings:projects.linkedDesc` | 允许当前项目的会话直接访问关联目录。 | Allow sessions in this project to access linked folders directly. |
| `settings:projects.linkExisting` | 关联已有项目 | Link Project |
| `settings:projects.addFolder` | 添加外部文件夹 | Add Folder |
| `settings:projects.pathMissing` | 路径不存在 | Path Missing |
| `settings:projects.emptyLinked` | 暂无关联项目 | No linked projects yet |
| `tasks:projectForm.linkedSection` | 关联项目与目录（可选） | Linked Projects & Folders (Optional) |
| `tasks:projectForm.crossLinkChildren` | 为选中的子项目互相建立关联 | Link selected child projects with each other |
| `conversation:linkedDirs.title` | 关联目录 | Linked Folders |
| `conversation:linkedDirs.fromProject` | 来自项目关联 | From Project |
| `conversation:linkedDirs.sessionOnly` | 仅本次会话 | This Session Only |
| `conversation:linkedDirs.acpUnsupported` | 当前 Agent 不支持自动目录放行，修改外部文件时仍需审批。 | This agent does not support automatic extra-folder access and may still prompt for approval. |
| `conversation:permissionRequestCard.linkForSession` | 本会话关联此项目 | Link for Session |
| `conversation:permissionRequestCard.linkPermanently` | 永久关联到当前项目 | Link to Project |

### 6.7 无障碍与动效

- 所有图标按钮提供 `aria-label`，Popover 支持 `Esc` 关闭与方向键/Tab 遍历。
- 列表展开/收起与 Popover 显隐使用 `120–180ms ease-out`（`prefers-reduced-motion` 下降级为瞬时切换）。
- 中文字体层次通过字号或色阶区分（`text-sm text-foreground` vs `text-xs text-muted-foreground`），不单独依赖 `font-normal` vs `font-medium`（遵循 System-CJK Weight Rule）。

---

## 7. 验收标准与验证清单

### 7.1 后端测试（`cargo test`）

- `crates/db`：`project_links` 与 `session_extra_directories` 的 CRUD、自引用约束、唯一约束、项目/会话删除级联清理。
- `crates/services`：`ProjectLinkService::validate_batch` 一次性返回全部错误；外部路径命中已有项目时自动归一为 `target_project_id`。
- `crates/conversations`：
  - `resolve_workspace_additional_directories` 合并项目关联 + 会话挂载 + symlink 双路径 + Windows `\\?\` 规范化 + 排除 `cwd`；
  - `read_workspace_file_link` 允许已关联项目内文件，仍拒绝未关联外部文件；
  - `<linked_projects>` 上下文注入与 `3,600` bytes 截断单测。
- `crates/agents`：
  - Claude / Codex / Muse 连续两轮 Turn 在中途新增目录后，第二轮请求携带新目录；
  - ACP `session/new`、`session/resume`、`session/load`、`session/fork` 严格按 `session_capabilities.additional_directories` 转发。

### 7.2 前端测试与门禁

- Vitest 单测：`ProjectsSettings.test.tsx`、`ProjectFormDialog.test.tsx`（关联勾选与子项目互相关联）、`PermissionRequestCard.test.tsx`（跨目录识别与一键关联）、会话挂载 Popover 测试。
- 产物与架构门禁：
  - `pnpm run prepare-db`
  - `pnpm run generate-types`
  - `pnpm run remote-protocol-schema:check`
  - `pnpm run arch:check` & `pnpm run plugin:no-privilege`
  - `pnpm run check` & `pnpm run lint`
