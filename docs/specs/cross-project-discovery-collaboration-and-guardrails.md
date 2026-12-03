# 跨项目发现、协作空间协同与安全护栏规格（P2）

状态：规划中（可执行规格）  
依赖：[`cross-project-links-and-sandbox-access.md`](cross-project-links-and-sandbox-access.md)（P0）、[`multi-project-worktree-isolation.md`](multi-project-worktree-isolation.md)（P1）。  
范围：`.code-workspace` 安全发现、协作空间（助手 / 群组）与多 Agent 编排跨项目协同、跨平台路径与沙箱安全护栏、审计可观测性与对应设置/UI 规格。

---

## 1. 目标

1. **低摩擦且最小权限的发现**：打开文件夹时自动识别 `.code-workspace` 配置文件中的多目录清单，但所有位于当前目录之外的路径**仅作为默认未勾选的建议项**，须用户显式确认后才授权。
2. **打通协作空间（助手 / 群组）与 `&Agent` 委托**：在「单 Agent 跨目录直改」与「多助手分仓协同」之间提供自然过渡——助手可继承/覆盖项目关联目录，群组支持从项目关联一键组建多仓协作团队，跨项目委托自动解析关联目标。
3. **跨平台安全与稳定性护栏**：落地只读/读写边界强制、敏感目录黑名单（防 `.git/worktrees` 与密钥目录逃逸）、Windows 命令行长度预算保护与协议诚实诊断视图（遵循 ADR-0058）。

---

## 2. 模块一：`.code-workspace` 与目录安全发现

### 2.1 后端解析规范

扩展 [`ProjectService::preview_import`](../../crates/services/src/services/project.rs#L380-L420)，在原有深度 1 子 Git 仓库扫描之外，检测选中目录下（或用户直接选取）的 `*.code-workspace` 文件，新增返回字段 `workspace_suggestions: Vec<WorkspaceSuggestion>`：

```rust
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct WorkspaceSuggestion {
    pub source_file: String,
    pub name: String,
    pub path: String,
    pub is_git: bool,
    pub is_outside_root: bool,
    pub existing_project_id: Option<Uuid>,
    pub blocked_reason: Option<String>,
}
```

解析规则（实现于 `crates/services/src/services/workspace_discovery.rs`）：

1. 兼容 VS Code JSONC 语法（允许 `//`、`/* */` 注释与尾逗号），单文件体积上限 `256 KB`。
2. `folders[].path` 若为相对路径，相对于 `.code-workspace` 所在目录解析并规范化；忽略指向主目录自身或磁盘不存在的条目。
3. 每个条目均经过第 4 节「安全路径策略引擎」校验：命中黑名单的条目仍返回给 UI 展示（置 `blocked_reason`）但禁止勾选，不静默丢弃。
4. **安全铁律**：后端与前端均不得在导入时自动勾选 `is_outside_root == true` 的建议项，必须由用户显式点击勾选。

---

## 3. 模块二：协作空间（助手 / 群组）与多 Agent 编排协同

### 3.1 协同模式边界

| 场景 | 推荐模式 | 机制 |
| :--- | :--- | :--- |
| 1–3 个关联仓库的紧密联动（改协议 + 改前后端） | **单会话直改（P0 / P1）** | 同一 Agent 通过 `additional_directories` 或联合 Worktree 直接跨仓修改。 |
| 大型跨仓并行任务（各仓上下文庞大、独立构建/测试链路） | **协作空间分仓协同（P2）** | 每个关联项目配置独立 **助手（Bot）**，组成 **群组（Group）** 并行推进与消息协调。 |

### 3.2 数据与运行时集成

1. **助手（Bot）跨项目目录策略**
   - 扩展 Bot 配置模型（`crates/conversations/src/collaboration/`）：
     - `inherit_project_links: bool`（默认 `true`）：当助手绑定某个主项目时，自动继承该项目的 `project_links` 进入其 `additional_directories`。
     - `extra_linked_project_ids: Vec<Uuid>`：允许为特定助手额外指定跨项目目录（或关闭继承后仅保留最小权限目录）。
2. **群组（Group）从关联项目一键编排**
   - 新增 `DomainCommand::CollaborationCreateGroupFromProjectLinks`（`create_group_from_project_links`）：
     - 输入：`{ primary_project_id, selected_project_ids, group_name, default_agent_id }`。
     - 原子创建群组，并为每个选中项目复用或创建对应项目的助手（默认开启 `inherit_project_links: false`，各自聚焦本仓库，按需开启跨仓只读参考），并写入群组系统上下文告知各助手彼此负责的项目边界。
3. **`&Agent` 委托与 `thread_launch` 集成**
   - 参考 [`agent-orchestration-and-delegation.md`](agent-orchestration-and-delegation.md)：当主会话发起跨项目 `thread_launch` 或 `&Agent` 委托时，目标项目选择器优先置顶当前项目的关联项目列表；通过 MCP `project_list` 暴露 `linked_project_ids` 关系，让编排 Agent 能准确识别关联仓库而无需盲猜磁盘路径。

---

## 4. 模块三：跨平台安全护栏与可观测性

在 `crates/agents/src/sandbox_guard.rs` 建立统一的路径准入与降级决策模块，由 `ProjectLinkService` 与 `resolve_workspace_additional_directories` 共同调用：

### 4.1 强制黑名单与禁止写入区

无论用户或配置如何传入，以下路径**强制拒绝进入 `additional_directories` 与 `writableRoots`**（返回结构化原因，支持非 fail-fast 收集全部违规项）：

1. **Git 元数据目录**：路径等于或位于任何 `.git`、`.git/worktrees`、`.git/modules` 目录内部（防止通过修改 `.git/config` / `hooks` 逃逸沙箱）。
2. **文件系统根目录**：`/`、Windows 盘符根（`C:\` 等）及用户主目录根（`$HOME` / `%USERPROFILE%`），防止过度授权整个磁盘。
3. **敏感凭据目录**：`~/.ssh`、`~/.aws`、`~/.gnupg`、`~/.kube`、`~/.dimo`（尤其保护 `0600` 的 `~/.dimo/.env` IM 密钥，参见 ADR-0004）。
4. **用户自定义保护黑名单**：持久化在全局设置 `cross_project_security.blocked_paths: Vec<String>`（子路径一并拒绝）。

### 4.2 只读（`read_only`）强制语义

P0 数据库已预留 `access_mode: 'read_write' | 'read_only'`，P2 在全引擎落实差异化执行：

| 引擎 | `read_write` 目录 | `read_only` 目录 |
| :--- | :--- | :--- |
| **Codex Native** | 加入 `sandboxPolicy.writableRoots` + `<linked_projects>` 标明 `rw` | **绝不加入 `writableRoots`**；仅在 `<linked_projects>` 标明 `read-only`（OS 沙箱天然允许读或受只读策略约束，禁止写入）。 |
| **Claude Code Native** | 传入 `additionalDirectories` + `<linked_projects>` 标明 `rw` | 在 `claude-native-driver.mjs` 的 `canUseTool` 回调中拦截针对 `read_only` 目录的写工具（`Write` / `Edit` / `MultiEdit` / `NotebookEdit`）并拒绝，读取工具（`Read` / `Grep` / `Glob`）放行。 |
| **Muse Native / ACP** | 加入 `workspaceRoots` / `additionalDirectories` | 仅当引擎支持按目录读写分离时按只读传参；不支持按目录只读的引擎不在写白名单放行，并在诊断面板诚实标明 `仅提示词约束（引擎不支持只读沙箱粒度）`（ADR-0058）。 |

### 4.3 数量上限与 Windows 命令行长度预算

- **默认上限**：单会话生效额外目录上限默认 `32`（可在设置调整，硬上限 `64`）。
- **Windows `cmd.exe` 8191 字符预算保护**：
  - 针对 [`scripts/claude-native-cli.mjs`](../../scripts/claude-native-cli.mjs#L222-L229) 等可能经由 `cmd.exe` 启动的路径，估算最终命令行长度；
  - 设定安全阈值 `6,000` 字符：优先走 Node 直调（`unwrapClaudeCliExecutable` 绕过 `.cmd` 包装）；若仍必须经 `.cmd` 且超出阈值，按优先级（会话临时挂载 > 项目关联顺序）截断尾部目录，**严禁静默截断**——立即发射 `AgentEvent::DirectoryGrantDegraded { dropped_paths, reason: "windows_command_line_limit" }` 推送至 UI 提示条与诊断面板。

### 4.4 协议诚实审计记录

每次会话绑定或目录热更新后，向 `conversation_events` 写入一条轻量诊断事实事件 `workspace_directories_resolved`：

- `effective_writable_roots`: 实际下发至沙箱的可写目录列表
- `effective_readonly_roots`: 实际生效的只读目录列表
- `dropped_entries`: 被黑名单 / 缺失 / 上限 / 引擎不支持而过滤的条目及精确原因
- `engine_enforcement`: `'os_sandbox' | 'tool_gate' | 'acp_negotiated' | 'prompt_only'`

遵循 ADR-0058：UI 只展示协议与运行时的真实记录，从不伪造“已受沙箱保护”。

---

## 5. 设置与 UI 设计规格

严格遵循 [`DESIGN.md`](../../DESIGN.md)（尤其 §6 Collaboration Space Contact List）、[`frontend/CLAUDE.md`](../../frontend/CLAUDE.md) 与 `maiden-skill`。

### 5.1 导入弹窗 `.code-workspace` 建议区（`ProjectFormDialog.tsx`）

当 `preview_import` 返回非空 `workspace_suggestions` 时，在 [`ProjectFormDialog.tsx`](../../frontend/src/components/dialogs/projects/ProjectFormDialog.tsx) 的导入预览区中新增独立小节：

- **小节标题**：`从工作区文件发现的目录`（副标题展示 `font-mono text-xs text-muted-foreground` 文件名，如 `monorepo.code-workspace`）。
- **安全提示**：一行紧凑 `Caption`（`Info` 图标 + `外部目录默认不勾选，仅为您勾选的目录开启访问权限。`）。
- **列表项**（`rounded-lg border border-border p-1.5 max-h-36 overflow-y-auto`）：
  - 每行显示：名称 + `font-mono text-xs` 路径 + 类型标识（`FolderGit2` / `Folder`）+ 右侧 `Checkbox`（**初始全部未勾选**）。
  - 若 `blocked_reason != null`：`Checkbox` 置为 `disabled`，行尾展示 Ayu Amber / Error Red 简短原因标签（如 `受保护目录`）。
  - 若 `existing_project_id != null`：行内小标签 `已导入`（`text-2xs text-muted-foreground`），勾选后以 `target_project_id` 关联而非重复建项目。

### 5.2 设置页扩展：「设置 → 项目与关联」（`/settings/projects`）

在 P0 已建立的 `ProjectsSettings.tsx` 中扩展两项能力，并注册新搜索条目到 [`settingsSearchCatalog.ts`](../../frontend/src/pages/settings/settingsSearchCatalog.ts)：

1. **单条关联目录的权限切换（升级 P0 关联列表行）**
   - 在每条关联项目右侧「移除」按钮前，新增紧凑访问模式 `Select`（`.raised-control`，`h-8 w-24`）：
     - `可读写`（`read_write`）
     - `只读`（`read_only`）
   - 切换即时保存并触发对应项目活跃会话热更新。
2. **新增分组：`安全护栏`（`SettingsSection`，图标 `ShieldCheck`）**
   - 说明：`限制跨项目目录授权范围，防止误授系统目录或敏感路径。`
   - `.settings-card` 内设置行（仅靠间距分隔，无内部分隔线）：
     1. **新关联默认权限**：`Select`（`可读写` / `只读`，`.raised-control`，`!w-32`）。
     2. **单会话最大关联目录数**：数字 `Input`（`h-8 w-24 tabular-nums`，范围 `1–64`，默认 `32`，超范围显示 Error Red 行内校验文字）。
     3. **受保护目录黑名单**：
        - 固定内置保护说明（单行只读展示：`始终阻止磁盘根目录、用户主目录、.git 元数据及密钥目录`——明确边界，不放无意义的不可关假开关）。
        - 用户自定义阻止列表：紧凑路径行 + 右侧移除按钮，以及 `添加受保护目录` 按钮（调用 `FolderPickerDialog`）。

### 5.3 会话目录诊断抽屉（复用会话关联 Popover）

在 P0 会话「关联目录」Popover 底部新增轻量入口 `查看沙箱生效状态`（点击就地展开或打开轻量诊断抽屉，使用 `--surface-popover` / `--surface-dialog`）：

- 按真实 `workspace_directories_resolved` 事实分区列出：
  - **可写目录**（Ayu Green 状态点 + 文字 `可写` + `font-mono` 路径）
  - **只读目录**（中性色状态点 + 文字 `只读` + 实际执行级别标签：`沙箱限制` / `工具拦截` / `仅提示词`）
  - **已忽略或降级**（Ayu Amber 状态点 + 路径 + 精确原因，如 `超出 Windows 命令行长度上限` / `命中受保护目录`）
- 当存在 `dropped_entries` 时，Composer 关联按钮旁展示一个紧凑 Ayu Amber 告警圆点（带 `aria-label`，不靠纯色，悬浮 tooltip 写出被忽略条目数）。

### 5.4 协作空间（助手 / 群组）跨项目 UI

严格遵守 [`DESIGN.md`](../../DESIGN.md#L368-L376) 协作空间设计约束（中文称 **助手 / 群组**、英文称 **Bot / Group**；联系人列表保持扁平双行、无卡片边框；群组内打开的助手标签页标题维持 `群组名 · 助手名`）：

1. **助手设置面板（Bot Configuration）**
   - 在现有主项目选择行下方新增两项（遵循 `.settings-row` 间距，无内部分隔线）：
     - **继承项目关联目录**：`Switch`（默认开启）。
     - **额外关联目录**：仅当需要覆盖/追加时展开紧凑列表，复用 P0 的关联项目选择 Popover 与只读/读写切换。
2. **从关联项目创建协作群组**
   - 入口 1：在「设置 → 项目与关联」页面右上角（当关联项目 ≥ 1 且协作空间已启用时），提供次级按钮 `组建协作群组`（`.raised-control`）。
   - 入口 2：在单会话 Composer 溢出菜单中（当会话已挂载 ≥ 1 个关联项目且协作空间已启用时），提供 `转入协作空间并行处理`。
   - **创建弹窗（`--surface-dialog`、`rounded-lg`）**：
     - 群组名称输入框（`h-8 rounded-md`，默认 `<主项目名> 协作组`）；
     - 成员项目复选列表（主项目默认勾选 + 关联项目列表，每行展示：复选框 + 项目名 + 默认助手名称预览 + Agent 选择下拉 `.raised-control` `h-8`）；
     - 底部 `取消` / `创建群组`（主按钮 `--primary`）。创建后直接跳转到新群组会话，联系人列表遵循既有扁平双行与 `群组名 (N)` 规范。
3. **跨项目委托提示（`&Agent` / `thread_launch`）**
   - 在 Composer `&` 提及菜单或委托确认卡片中选择目标项目时，优先以 `关联项目` 分组置顶展示主项目的关联项目，再显示其余项目，减少长列表查找成本。

### 5.5 双语文案规范（i18n 键值）

| 命名空间与键 | `zh-CN` | `en` |
| :--- | :--- | :--- |
| `tasks:projectForm.workspaceSuggestions` | 从工作区文件发现的目录 | Folders Found in Workspace File |
| `tasks:projectForm.workspaceSuggestionsHint` | 外部目录默认不勾选，仅为您勾选的目录开启访问权限。 | External folders are unchecked by default. Only checked folders are granted access. |
| `tasks:projectForm.blockedFolder` | 受保护目录 | Protected Folder |
| `settings:projects.accessReadWrite` | 可读写 | Read & Write |
| `settings:projects.accessReadOnly` | 只读 | Read Only |
| `settings:projects.guardrailsTitle` | 安全护栏 | Security Guardrails |
| `settings:projects.defaultAccessMode` | 新关联默认权限 | Default Access Mode |
| `settings:projects.maxLinkedDirs` | 单会话最大关联目录数 | Max Linked Folders per Session |
| `settings:projects.blockedPathsTitle` | 受保护目录黑名单 | Blocked Folders |
| `settings:projects.createCollabGroup` | 组建协作群组 | Create Collaboration Group |
| `conversation:linkedDirs.sandboxStatus` | 查看沙箱生效状态 | View Effective Access |
| `conversation:linkedDirs.degradedWarning` | 有 {{count}} 个关联目录未生效，点击查看原因。 | {{count}} linked folders were not applied. View details. |
| `collaboration:bot.inheritProjectLinks` | 继承项目关联目录 | Inherit Project Links |
| `collaboration:group.createFromLinksTitle` | 从关联项目组建群组 | Create Group from Linked Projects |
| `collaboration:group.splitToCollab` | 转入协作空间并行处理 | Split into Collaboration Group |

---

## 6. P0 → P1 → P2 演进依赖关系

```mermaid
flowchart TD
  P0["P0: 跨项目关联与沙箱放行\nproject_links + session_extra_directories\n全引擎 additional_directories 热更新\n<linked_projects> + 权限卡片闭环"]
  P1["P1: 跨项目联合 Worktree 隔离\n直接子目录 Bundle + 崩溃自愈\n默认收敛主 checkout 泄露\n多仓 Git / Diff / Checkpoint"]
  P2["P2: 发现、协作与安全护栏\n.code-workspace 最小权限建议\n协作空间助手/群组编排\n只读粒度 + 黑名单 + Win 长度预算"]

  P0 --> P1
  P0 --> P2
  P1 -. "可选协同：群组助手独立 Worktree" .-> P2
```

---

## 7. 验收标准与安全回归清单

### 7.1 后端测试

- `workspace_discovery`：JSONC 注释/尾逗号解析、相对路径解析、越界大文件拒绝、缺失目录过滤、`is_outside_root` 准确标记。
- `sandbox_guard`：
  - 一次性返回全部违规项（非 fail-fast）；
  - 拦截 `.git`、`.git/worktrees/<name>`、`/`、`C:\`、`$HOME`、`~/.ssh`、`~/.dimo/.env` 及自定义黑名单子路径（含符号链接绕过检测）；
  - Windows 命令行长度估算超过 `6,000` 字符时按优先级截断并发出 `DirectoryGrantDegraded` 事件；
  - `read_only` 目录绝不出现在 Codex `writableRoots`，且在 Claude `canUseTool` 中拒绝写工具、放行读工具。
- 协作空间：`inherit_project_links` 开关生效验证、`create_group_from_project_links` 事务一致性与助手/群组身份完整性。

### 7.2 前端测试与门禁

- Vitest 单测：`.code-workspace` 建议区（外部目录默认未勾选、受保护目录禁用）、`ProjectsSettings` 安全护栏与只读切换、会话沙箱诊断抽屉（协议诚实展示）、从关联项目组建协作群组弹窗。
- 全量门禁：`pnpm run prepare-db`、`pnpm run generate-types`、`pnpm run remote-protocol-schema:check`、`pnpm run arch:check`、`pnpm run plugin:no-privilege`、`pnpm run check`、`pnpm run lint`。
