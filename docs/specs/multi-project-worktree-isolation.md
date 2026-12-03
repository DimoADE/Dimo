# 跨项目联合 Worktree 隔离与多仓 Review 规格（P1）

状态：规划中（可执行规格）  
依赖：[`cross-project-links-and-sandbox-access.md`](cross-project-links-and-sandbox-access.md)（P0 项目关联模型与 `additional_directories` 热更新管道）。  
范围：多项目联合 Worktree 编排、崩溃安全生命周期、严格隔离安全边界、多仓 Diff / Git / Checkpoint 交互与 Worktree 设置 UI。

---

## 1. 目标与核心决策

### 1.1 目标

1. **多仓同分支隔离**：在已关联多个 Git 项目的主项目上新建 Worktree 会话时，允许用户勾选需要同步改动的关联项目，在统一任务根目录下为每个选中仓库创建**同名分支的独立 Worktree**。
2. **零主分支污染**：Worktree 会话默认只授权本次任务创建的成员 Worktree 路径，**绝不隐式泄露原始主 checkout**。
3. **运行期动态扩容**：会话启动后若发现还需改动另一个已关联的 Git 项目，可一键将其拉入当前联合 Worktree 并热更新 Agent 沙箱根目录。
4. **完整多仓 Review 与 Git 闭环**：在 Diff 面板、Git 面板、文件树和 Worktree 管理页中支持多仓库切换、分仓提交/PR 与整体崩溃安全清理。

### 1.2 核心架构决策

- **真实直接子目录 Worktree（禁止符号链接拼接）**：借鉴 T3Code `TaskFolders` 与 Orca PR #9491 `Mission`，联合 Worktree 根目录下的每个成员仓库均为真实 `git worktree add` 检出的直接子目录。避免 Windows 非管理员创建 symlink 的 `EPERM` 错误以及 Codex/OS 沙箱拒绝跨符号链接写入的问题。
- **复用既有 `workspace_repos` 多对多表**：Dimo 的 [`workspaces`](../../crates/db/src/models/workspace.rs) 与 [`workspace_repos`](../../crates/db/src/models/workspace_repo.rs) 结构本身即为 N:M 关系，本规格将其重新激活用于「联合 Worktree 成员仓库」，无需推翻单目录项目模型。
- **收敛主 Checkout 默认泄露**：现状 [`resolve_workspace_additional_directories`](../../crates/conversations/src/host.rs#L828-L834) 在 `workspace.use_worktree == true` 时会自动把原始 `repo.path` 塞进 `additional_directories`。P1 将默认关闭该行为，改为仅在用户在设置中显式开启时生效。

---

## 2. 目录布局与崩溃安全编排

### 2.1 物理目录布局

沿用 `config.workspace_dir`（默认 `~/.dimo/worktrees/`）作为根：

```text
<workspace_dir>/
  <primary-project-slug>/
    <workspace-short-id>/              # workspace.container_ref（任务根目录）
      .dimo-workspace.json             # 所有权标记（workspace_id、成员列表、创建时间）
      <primary-repo-slug>/             # 主项目 git worktree（branch: <prefix>/<task-slug>）
      <linked-repo-a-slug>/            # 关联项目 A git worktree（同名 branch）
      <linked-repo-b-slug>/            # 关联项目 B git worktree（同名 branch）
```

- **目录名冲突消歧**：若两个成员仓库 basename 相同（如 `team-a/api` 与 `team-b/api`），按最短区分父目录生成 slug（`team-a-api`、`team-b-api`），并在 `workspace_repos.member_dir_name` 持久化。
- **Agent `working_dir` 与 `additional_directories`**：
  - `working_dir` = `<container_ref>/<primary-repo-slug>`（主仓库成员 Worktree，确保相对路径命令与主仓习惯一致）。
  - `additional_directories` = 其余成员 Worktree 路径列表（`<container_ref>/<linked-repo-a-slug>`, ...）+ 会话中额外挂载的非隔离只读参考目录。
  - **不包含**任何成员仓库的原始主 checkout（除非设置中显式开启「允许 Worktree 访问主工作区」）。

### 2.2 数据模型扩展

新增迁移：`crates/db/migrations/<YYYYMMDDHHMMSS>_multi_project_worktree_bundle.sql`（执行 `pnpm run prepare-db`）：

```sql
ALTER TABLE workspace_repos ADD COLUMN member_dir_name TEXT;
ALTER TABLE workspace_repos ADD COLUMN source_project_id BLOB REFERENCES projects(id) ON DELETE SET NULL;
ALTER TABLE workspace_repos ADD COLUMN is_primary INTEGER NOT NULL DEFAULT 0;

-- 崩溃安全意图日志：记录联合 Worktree 创建/扩容/删除的原子意图，启动时可回收孤儿目录
CREATE TABLE IF NOT EXISTS workspace_bundle_intents (
    id             BLOB PRIMARY KEY,
    workspace_id   BLOB NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    operation      TEXT NOT NULL CHECK (operation IN ('create', 'add_member', 'delete')),
    status         TEXT NOT NULL CHECK (status IN ('in_progress', 'completed', 'failed', 'rolled_back')),
    manifest_json  TEXT NOT NULL,
    last_error     TEXT,
    created_at     TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at     TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_workspace_bundle_intents_status
    ON workspace_bundle_intents(status, updated_at);
```

### 2.3 崩溃安全生命周期（`WorkspaceBundleOrchestrator`）

在 `crates/services/src/services/workspace_bundle.rs` 实现（保持单文件 ≤ 1,500 行）：

1. **创建前预检（非 Fail-Fast 批量检查）**：
   - 一次性校验全部选中仓库：本地目录存在、有效 Git 仓库、目标基线分支存在、目标新分支名未被其他 Worktree 占用、若勾选 `include_uncommitted` 检查工作区可导出补丁。
   - 任何仓库不通过时一次性返回完整错误列表，前端高亮对应行，不创建半成品目录。
2. **两阶段提交与回滚**：
   - 写入 `workspace_bundle_intents (operation='create', status='in_progress')` 并在 `<container_ref>` 写入 `.dimo-workspace.json` 所有权标记。
   - 按序执行 `git worktree add -b <branch> <member_path> <base_branch>`（若主项目配置了 `copy_files` / `create_command`，按各仓库自身的 Worktree 设置分别执行）。
   - 任一成员失败：按逆序执行已创建成员的 `git worktree remove --force` + 删除分支（仅限本次新创建的分支）+ 移除空 `<container_ref>`，更新意图为 `rolled_back` 并返回结构化失败原因。
3. **启动自愈**：`dimo-server` 启动后后台扫描 `status = 'in_progress'` 的过期意图，核对 `.dimo-workspace.json` 所有权后自动回收未完成的孤儿 Worktree；对 `operation = 'delete'` 中断的意图继续完成清理。
4. **运行中动态拉入（`WorkspaceAddLinkedRepo`）**：
   - 校验关联项目尚未在当前 `workspace_repos` 中；
   - 使用当前 Workspace 的同名分支 `workspace.branch` 在 `<container_ref>/<member_slug>` 创建成员 Worktree；
   - 写入 `workspace_repos`，通过 `HostEventBus` 推送 `WorkspaceReposChanged`，并触发该会话下一轮热更新 `additional_directories` 与 `<linked_projects>`（注明新成员为隔离 Worktree 路径）。

---

## 3. Host Command Registry 契约

在 [`crates/application/src/domain.rs`](../../crates/application/src/domain.rs) 新增/扩展命令（同步至 `shared/hostCommands.ts` 与 `shared/types.ts`）：

| `DomainCommand` | 命令名 | 能力 | 说明 |
| :--- | :--- | :--- | :--- |
| `SessionCreateProject`（扩展） | `create_project_session` | `application.call` | 新增 `linked_worktree_repos?: Vec<{ project_id, base_branch, include_uncommitted }>`。 |
| `WorkspacePreflightBundle` | `preflight_workspace_bundle` | `application.call` | 创建前批量预检所有勾选关联仓库，返回全量错误/警告列表。 |
| `WorkspaceAddLinkedRepo` | `add_workspace_linked_repo` | `application.call` | 向运行中的 Worktree 会话动态拉入关联 Git 项目并创建成员 Worktree。 |
| `WorkspaceRepoStatuses` | `get_workspace_repo_statuses` | `conversation.read` | 返回联合 Worktree 下全部成员仓库的分支、改动文件数、冲突数、Ahead/Behind 统计。 |
| `WorkspaceBundleDelete` | `delete_workspace_bundle` | `application.call` | 原子清理联合 Worktree 及其全部成员（支持 `force` 与分支保留开关）。 |

---

## 4. 设置与 UI 设计规格

严格遵循 [`DESIGN.md`](../../DESIGN.md) 与 [`frontend/CLAUDE.md`](../../frontend/CLAUDE.md)：双层不透明 Tahoe 材质、`SettingsSection` 外部标题 + `.settings-card` 无内部分隔线、`rounded-lg` 容器 / `rounded-md` 控件 / `32px` 控件高度、`.raised-control`、`tabular-nums` 计数、克制文案（零实现术语）。

### 4.1 设置扩展：「设置 → Worktree」（`/settings/worktrees`）

在 [`WorktreeSettings.tsx`](../../frontend/src/pages/settings/WorktreeSettings.tsx) 新增独立分组（`SettingsSection`，位于全局 Worktree 目录配置之后、单项目生命周期命令之前），并注册至 [`settingsSearchCatalog.ts`](../../frontend/src/pages/settings/settingsSearchCatalog.ts)：

- **分组标题**：`跨项目 Worktree 隔离`（图标 `Layers`）
- **分组说明**：`控制存在关联项目时新建隔离工作区的默认行为与边界。`
- **设置项（`.settings-card` 内 `.settings-row`，以间距分隔，无横向分隔线）**：
  1. **默认勾选关联仓库上限**：
     - 控件：紧凑数字选择 `Select`（`.raised-control`，`!w-32`，`h-8`，选项 `4` / `8（默认）` / `16` / `不自动勾选`）。
     - 说明：`关联 Git 项目数量不超过此值时，新建隔离工作区默认全选；超过时改为手动勾选。`
  2. **允许隔离工作区访问主工作区**：
     - 控件：`Switch`（默认 **关闭**）。
     - 说明：`关闭时，Agent 仅可读写本次隔离创建的成员目录，防止误改主分支代码。`
  3. **清理时保留未合并分支**：
     - 控件：`Switch`（默认 **开启**）。
     - 说明：`删除联合隔离工作区时保留仍有未合并提交的本地分支。`

配置持久化至 `worktree_settings` 全局段（通过现有 `updateAndSaveConfig` / `WorktreeSettings` 通道，遵循 `useLiveSettingsCommit` 即时保存）。

### 4.2 新建 Worktree 会话表单改造（`SessionCreationForm.tsx`）

在 [`SessionCreationForm.tsx`](../../frontend/src/components/sessions/SessionCreationForm.tsx) 中，当 `mode === 'new_workspace'` 且当前主项目存在 ≥ 1 个有效 Git 关联项目时，在现有 `RepoBranchSelector` 下方新增区块 **「参与隔离的关联项目」**：

- **区块头**：左侧标签 `参与隔离的关联项目`（`text-sm font-medium`）+ 已选计数（`tabular-nums text-xs text-muted-foreground`，如 `2 / 3`）；右侧 `全选 / 取消全选` 轻量按钮（`Button variant="ghost" size="sm" className="h-7 px-2 text-xs"`）。
- **默认勾选规则**：关联 Git 项目数 `≤` 设置阈值（默认 8）时默认全选；超过阈值时默认不选。
- **列表容器**（`max-h-44 overflow-y-auto rounded-lg border border-border p-1.5`）：
  - 每行单行紧凑布局（`min-h-9 flex items-center gap-2 rounded-md px-2 py-1 hover:bg-muted/60`）：
    1. `Checkbox`（启用/停用该关联仓参与隔离）；
    2. `FolderGit2` 图标 + 项目名（`text-sm truncate flex-1`）；
    3. 基线分支 `Select`（`.raised-control`，`h-7 w-36 font-mono text-xs`，未勾选时 `disabled` 且降对比度，默认选中该仓库的 `default_target_branch`）。
- **分支共享提示**：列表下方一行 `Caption`（`text-xs text-muted-foreground`）：`所有选中仓库将创建同名隔离分支。`
- **批量预检错误态**：若 `preflight_workspace_bundle` 返回错误，直接在对应仓库行下展示单行 Error Red 说明（`AlertCircle` 图标 + 具体原因，如 `基线分支不存在`），无需关闭表单重试。

### 4.3 运行中会话动态拉入关联项目

复用 P0 的会话「关联目录」Popover（[`ComposerContextFooter.tsx`](../../frontend/src/components/tasks/follow-up/ComposerContextFooter.tsx)）：

- 当当前会话为 Worktree 模式时，Popover 内区分为两节：
  1. **当前隔离成员**：展示所有 `workspace_repos` 成员（含 `GitBranch` 图标 + 项目名 + `font-mono text-xs` 分支名）。
  2. **未加入隔离的关联项目**：列出项目关联中尚未创建 Worktree 的 Git 项目，行尾提供次级按钮 `加入隔离`（`.raised-control`，`h-7 text-xs`）。
- 点击 `加入隔离` 后调用 `add_workspace_linked_repo`：
  - 按钮进入内联 `LoaderCircle` 态（不阻塞聊天输入）；
  - 成功后该条目移入「当前隔离成员」，自动刷新 Git/Diff 面板仓库列表与会话下一轮沙箱目录，并弹出轻量 `toast.success`。

### 4.4 多仓 Git 面板、Diff Review 与文件树

1. **Git 面板（[`GitPanel.tsx`](../../frontend/src/components/panels/git/GitPanel.tsx)）与 Diff Review（[`DockviewDiffsReviewPanel.tsx`](../../frontend/src/components/panels/DockviewDiffsReviewPanel.tsx)）**：
   - 当 `workspace_repos.length === 1` 时保持现有一切布局零变化。
   - 当 `workspace_repos.length > 1` 时，在面板工具栏最左侧展示**成员仓库选择器**（复用 `@astryxdesign/core/Selector` 或 `Select` `.raised-control`，`h-8`）：
     - 选项包含：`全部仓库`（仅在 Diff 汇总视图可用）+ 每个成员仓库（显示仓库名 + 当前改动文件数胶囊 `tabular-nums`，有冲突时带 Error Red `AlertTriangle` 图标）。
     - 切换仓库时同步更新暂存区（`GitStagingArea`）、提交框（`GitCommitBox`）、提交记录（`GitLogView`）与分支/PR 视图，并自动刷新 Diff。
   - **批量操作入口**（放入 `GitPanelToolbar` 溢出菜单，不拥挤工具栏）：
     - `批量推送所有有提交的仓库`
     - `逐仓创建关联 PR`（打开精简确认弹窗，列出有新提交的仓库，逐一执行并展示每仓结果状态，不因单仓失败中断其余仓库）。
2. **文件树面板（[`DockviewFileTreePanel.tsx`](../../frontend/src/components/panels/DockviewFileTreePanel.tsx)）**：
   - 多仓联合 Worktree 下，顶层展示每个成员仓库的可折叠根节点（`FolderGit2` 图标 + 仓库名 + `font-mono text-xs` 分支名），主仓库排首位且默认展开，关联仓库默认折叠以保持界面安静。
3. **Checkpoint 回滚**：
   - 会话 Checkpoint 记录按 `repo_id` 保存每个成员仓库的 `commit_sha / tree_ref`；回滚确认弹窗列出受影响的仓库清单与各自变更文件数（`tabular-nums`），支持一键全仓回滚或勾选单仓回滚。

### 4.5 Worktree 管理与清理详情（`WorktreeProjectDetails.tsx`）

在 [`WorktreeProjectDetails.tsx`](../../frontend/src/pages/settings/WorktreeProjectDetails.tsx) 中：

- 联合 Worktree 条目在名称旁展示成员数量标签（如 `3 个仓库`，`text-2xs tabular-nums`），可展开查看各成员仓库路径、分支与状态（语义色 + 文字：`正常` / `有未提交改动` / `存在冲突` / `缺失`）。
- 删除确认对话框明确列出**所有将被移除的成员 Worktree**，对存在未提交改动或未推送提交的仓库逐条标出 Ayu Amber 警告，并附带 `强制删除未提交改动` 复选框（默认不勾选）。

### 4.6 双语文案规范（i18n 键值）

| 命名空间与键 | `zh-CN` | `en` |
| :--- | :--- | :--- |
| `settings:worktrees.multiRepoSection` | 跨项目 Worktree 隔离 | Multi-Project Worktree Isolation |
| `settings:worktrees.autoSelectLimit` | 默认勾选关联仓库上限 | Auto-Select Linked Repo Limit |
| `settings:worktrees.allowPrimaryCheckout` | 允许隔离工作区访问主工作区 | Allow Worktree Access to Primary Checkout |
| `settings:worktrees.keepUnmergedBranch` | 清理时保留未合并分支 | Keep Unmerged Branches on Cleanup |
| `tasks:sessionCreation.linkedReposTitle` | 参与隔离的关联项目 | Linked Projects to Isolate |
| `tasks:sessionCreation.sharedBranchHint` | 所有选中仓库将创建同名隔离分支。 | Selected repositories will share the same isolated branch name. |
| `conversation:linkedDirs.isolatedMembers` | 当前隔离成员 | Isolated Members |
| `conversation:linkedDirs.joinIsolation` | 加入隔离 | Add to Worktree |
| `git:repoSelector.allRepos` | 全部仓库 | All Repositories |
| `git:bundle.pushAll` | 推送全部有提交的仓库 | Push All Committed Repositories |
| `git:bundle.deleteSummary` | 将同时移除以下 {{count}} 个成员工作区： | The following {{count}} member worktrees will be removed: |

---

## 5. 验收标准与验证清单

### 5.1 后端测试

- `WorkspaceBundleOrchestrator` 集成测试：
  - 3 个本地临时 Git 仓库并发/顺序创建同名分支联合 Worktree，验证均落在同一 `<container_ref>` 下且无 symlink；
  - 第 2 个仓库失败时第 1 个仓库自动回滚且不残留孤儿目录与分支；
  - 模拟崩溃遗留 `in_progress` 意图后重启自愈回收；
  - `WorkspaceAddLinkedRepo` 动态追加第 3 个仓库并验证下一轮 `additional_directories` 立即更新。
- 隔离安全测试：默认设置下，单仓与联合 Worktree 的 `additional_directories` **均不包含**任何成员仓库的原始主 checkout 路径；显式开启设置后才包含。
- 批量预检测试：2 个仓库同时出错时一次调用返回全部 2 条错误（非 fail-fast）。

### 5.2 前端测试与门禁

- Vitest 单测：`SessionCreationForm.test.tsx`（≤ 阈值自动全选 / > 阈值不选 / 预检行内错误）、`GitPanel.test.tsx`（多仓切换器与单仓隐藏）、`WorktreeSettings.test.tsx`、`WorktreeProjectDetails.test.tsx`（多成员删除风险清单）。
- 全量检查：`pnpm run prepare-db`、`pnpm run generate-types`、`pnpm run remote-protocol-schema:check`、`pnpm run arch:check`、`pnpm run check`、`pnpm run lint`。
