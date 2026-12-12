import {
  commandRegistry,
  kanbanViewRegistry,
  panelRegistry,
  slashCommandRegistry,
  themeRegistry,
  type DimoPluginContext,
} from '@dimoai/plugin-sdk';

import { registerBuiltinPanels } from '@/components/layout/panels/PanelRegistry';
import { requestOpenPulseDeck } from '@/components/kanban/pulseDeckEvents';
import { registerBuiltinCommands } from '@/components/search/SearchPalette';
import { registerBuiltinSettingsPages } from '@/pages/settings/SettingsLayout';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import type { EditorOpenerProviderService } from './providers/hostProviderCompletionHelpers';
import type { RegisterBuiltinHostProviderServicesOptions } from './providers/hostProviderServices';
import type {
  CoreFoundationPluginDescriptor,
  CoreFoundationServiceBase,
  CorePluginPlane,
} from './coreFoundationCatalogData';

export interface ExecutionAndWebUiDescriptorHelpers {
  registerBuiltinKanbanViews: (options: { ctx: DimoPluginContext }) => void;
  defaultEditorOpenerProviderService: EditorOpenerProviderService;
  registerBuiltinHostProviderServices: (
    options?: RegisterBuiltinHostProviderServicesOptions
  ) => () => void;
  dispatchHostCustomEvent: (
    eventName: string,
    detail?: Record<string, unknown>
  ) => void;
  bindCoreDomainServices: <T extends Record<string, unknown>>(
    ctx: DimoPluginContext,
    descriptor: {
      readonly id: string;
      readonly packageName: string;
      readonly plane: CorePluginPlane;
      readonly version: string;
      readonly provides: readonly string[];
      readonly injects: readonly string[];
    },
    domainApi: T,
    extraServiceKeys?: readonly string[],
    aliasInjectKeys?: readonly string[]
  ) => T & CoreFoundationServiceBase;
}

export function createExecutionAndWebUiCoreDescriptors(
  helpers: ExecutionAndWebUiDescriptorHelpers
): readonly CoreFoundationPluginDescriptor[] {
  const {
    registerBuiltinKanbanViews,
    defaultEditorOpenerProviderService,
    registerBuiltinHostProviderServices,
    dispatchHostCustomEvent,
    bindCoreDomainServices,
  } = helpers;
  return [
    // ---------------------------------------------------------------------------
    // 3. Environment & Execution Plane (`execution`)
    // ---------------------------------------------------------------------------
    {
      id: 'dimo.core.shell',
      packageName: '@dimo/core-shell',
      plane: 'execution',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreShell',
      titleZh: 'Shell 终端与子进程执行器',
      titleEn: 'Shell & PTY Terminal Host',
      summaryZh:
        '提供跨平台持久化 PTY 终端池、PowerShell / Bash 命令执行器以及 Agent 后台长任务终端复用。',
      summaryEn:
        'Provides persistent cross-platform PTY terminals, Bash/PowerShell execution, and background process multiplexing.',
      provides: ['dimo.shell', 'dimo.terminal', 'dimo.subprocess'],
      injects: ['dimo.workspace-git'],
      onActivate: (ctx) => {
        registerBuiltinPanels({
          ctx,
          panelIds: [PANEL_IDS.TERMINAL, PANEL_IDS.PROCESSES],
        });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.shell',
            packageName: '@dimo/core-shell',
            plane: 'execution',
            version: '2.0.0',
            provides: ['dimo.shell', 'dimo.terminal', 'dimo.subprocess'],
            injects: ['dimo.workspace-git'],
          },
          {
            getTerminalPanelId: () => PANEL_IDS.TERMINAL,
            getProcessesPanelId: () => PANEL_IDS.PROCESSES,
            openNewTerminal: () => dispatchHostCustomEvent('dimo:new-terminal'),
            exec: async (input: {
              program: string;
              args?: readonly string[];
              cwd?: string;
            }) => await ctx.host.exec.run(input),
          },
          [],
          ['dimo.core.workspace-git']
        );
      },
      parts: [
        {
          id: 'pty-session-manager',
          moduleName: 'PtyTerminalSessionPool',
          kind: 'service',
          titleZh: '持久化 PTY 终端会话池',
          titleEn: 'Persistent PTY Session Pool',
          summaryZh: '管理工作区多标签终端、工作目录继承与环境变量注入。',
          summaryEn:
            'Manages multi-tab PTY sessions with working directory and env inheritance.',
        },
        {
          id: 'ui-terminal-dock-panel',
          moduleName: 'TerminalDockPanel',
          kind: 'ui-surface',
          titleZh: 'Xterm.js 终端停靠面板',
          titleEn: 'Xterm.js Terminal Dock Panel',
          summaryZh:
            '支持 WebGL 加速渲染、链接点击拦截与 Agent 实时输出流查看。',
          summaryEn:
            'WebGL-accelerated terminal view with link interception and live agent output.',
        },
      ],
    },
    {
      id: 'dimo.core.workspace-git',
      packageName: '@dimo/core-workspace-git',
      plane: 'execution',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreWorkspaceGit',
      titleZh: '工作区与 Git 版本控制引擎',
      titleEn: 'Workspace & Git VCS Engine',
      summaryZh:
        '管理项目根目录、Git Worktree 并行分支隔离、实时文件变更集监控与统一 Diff 对比视图。',
      summaryEn:
        'Manages project workspaces, isolated Git worktrees, live change tracking, and side-by-side diff previews.',
      provides: ['dimo.workspace-git', 'dimo.worktree', 'dimo.diff-engine'],
      injects: ['dimo.filesystem'],
      settingsPath: '/settings/version-control',
      onActivate: (ctx) => {
        registerBuiltinPanels({
          ctx,
          panelIds: [PANEL_IDS.GIT, PANEL_IDS.DIFFS, PANEL_IDS.MERGE],
        });
        registerBuiltinSettingsPages({
          ctx,
          paths: ['/settings/version-control', '/settings/projects'],
        });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.workspace-git',
            packageName: '@dimo/core-workspace-git',
            plane: 'execution',
            version: '2.0.0',
            provides: [
              'dimo.workspace-git',
              'dimo.worktree',
              'dimo.diff-engine',
            ],
            injects: ['dimo.filesystem'],
          },
          {
            getGitPanelId: () => PANEL_IDS.GIT,
            getDiffsPanelId: () => PANEL_IDS.DIFFS,
            getMergePanelId: () => PANEL_IDS.MERGE,
            openGitPanel: () =>
              dispatchHostCustomEvent('dimo:focus-panel', {
                panelId: PANEL_IDS.GIT,
              }),
            openDiffPreview: () =>
              dispatchHostCustomEvent('dimo:focus-panel', {
                panelId: PANEL_IDS.DIFFS,
              }),
            getWorktreeSettingsPath: () => '/settings/projects',
          },
          [],
          ['dimo.core.filesystem']
        );
      },
      parts: [
        {
          id: 'git-worktree-isolation',
          moduleName: 'GitWorktreeCoordinator',
          kind: 'service',
          titleZh: 'Git Worktree 隔离沙箱协调器',
          titleEn: 'Git Worktree Isolation Coordinator',
          summaryZh:
            '为并行任务自动创建独立 Worktree 分支并支持一键合并或清理。',
          summaryEn:
            'Creates isolated Git worktrees for parallel tasks with merge and cleanup flows.',
        },
        {
          id: 'workspace-changes-diff',
          moduleName: 'WorkspaceDiffViewer',
          kind: 'ui-surface',
          titleZh: '工作区变更集与 Diff 审查面板',
          titleEn: 'Workspace Changes & Diff Panel',
          summaryZh: '实时展示暂存/未暂存文件统计、行级 Diff 对比与提交历史。',
          summaryEn:
            'Displays staged/unstaged file stats, line-by-line diffs, and commit history.',
        },
      ],
    },
    {
      id: 'dimo.core.filesystem',
      packageName: '@dimo/core-filesystem',
      plane: 'execution',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreFilesystem',
      titleZh: '本地文件系统与外部编辑器桥',
      titleEn: 'Filesystem & External Editor Bridge',
      summaryZh:
        '提供工作区文件树监听、@ 文件引用秒级检索、产物预览租约以及外部 IDE 一键跳转。',
      summaryEn:
        'Provides workspace file tree watching, `@` file reference indexing, artifact preview leases, and external IDE openers.',
      provides: [
        'dimo.filesystem',
        'dimo.editor',
        'provider.editor.opener',
        'dimo.code-editor',
        'provider.editor.monaco',
      ],
      injects: [],
      onActivate: (ctx) => {
        registerBuiltinHostProviderServices({ ctx });
        registerBuiltinPanels({
          ctx,
          panelIds: [
            PANEL_IDS.FILE_TREE,
            PANEL_IDS.PREVIEW,
            PANEL_IDS.EXTERNAL_DIRECTORY,
            PANEL_IDS.SEARCH,
          ],
        });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.filesystem',
            packageName: '@dimo/core-filesystem',
            plane: 'execution',
            version: '2.0.0',
            provides: [
              'dimo.filesystem',
              'dimo.editor',
              'provider.editor.opener',
            ],
            injects: [],
          },
          {
            getFileTreePanelId: () => PANEL_IDS.FILE_TREE,
            getPreviewPanelId: () => PANEL_IDS.PREVIEW,
            getSearchPanelId: () => PANEL_IDS.SEARCH,
            openAttemptInEditor:
              defaultEditorOpenerProviderService.openAttemptInEditor.bind(
                defaultEditorOpenerProviderService
              ),
            openProjectInEditor:
              defaultEditorOpenerProviderService.openProjectInEditor.bind(
                defaultEditorOpenerProviderService
              ),
            checkAvailability:
              defaultEditorOpenerProviderService.checkAvailability.bind(
                defaultEditorOpenerProviderService
              ),
            registerEditorOpener:
              defaultEditorOpenerProviderService.registerEditorOpener.bind(
                defaultEditorOpenerProviderService
              ),
            listEditorOpeners:
              defaultEditorOpenerProviderService.listEditorOpeners.bind(
                defaultEditorOpenerProviderService
              ),
          },
          ['dimo.provider.editor-opener']
        );
        registerBuiltinHostProviderServices({
          ctx,
          serviceKeys: [
            'dimo.code-editor',
            'provider.editor.monaco',
            'dimo.provider.code-editor',
          ],
        });
      },
      parts: [
        {
          id: 'fs-workspace-tree',
          moduleName: 'WorkspaceFileTreeService',
          kind: 'service',
          titleZh: '工作区文件树与 @ 引用索引',
          titleEn: 'Workspace File Tree & `@` Indexer',
          summaryZh: '实时监听目录变更并为输入框 @ 引用提供模糊匹配。',
          summaryEn:
            'Watches directory changes and indexes files for `@` composer references.',
        },
        {
          id: 'external-editor-opener',
          moduleName: 'EditorOpenerProviderService',
          kind: 'service',
          titleZh: '外部 IDE 与自定义编辑器打开器',
          titleEn: 'External IDE & Custom Editor Opener',
          summaryZh:
            '支持 VS Code、Cursor、Windsurf、Zed 及插件注册的自定义打开器。',
          summaryEn:
            'Opens projects and files at exact lines in VS Code, Cursor, Zed, or plugin editors.',
        },
      ],
    },
    {
      id: 'dimo.core.automation',
      packageName: '@dimo/core-automation',
      plane: 'execution',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreAutomation',
      titleZh: '定时任务与自动化工作流引擎',
      titleEn: 'Scheduled Automation & Workflow Engine',
      summaryZh:
        '执行 Cron 定时对话轮次、后台周期巡检以及多步骤版本化 DAG 工作流自动化。',
      summaryEn:
        'Executes Cron-scheduled agent turns, recurring background jobs, and versioned multi-step DAG workflows.',
      provides: ['dimo.automation', 'dimo.scheduler', 'dimo.workflow-runner'],
      injects: ['dimo.agent-runtime'],
      onActivate: (ctx) => {
        registerBuiltinCommands({ ctx });
        ctx.ui.registerSlashCommand({
          id: 'dimo.core.automation:schedule',
          name: 'schedule',
          title: 'Schedule Automation',
          description: 'Create or manage a recurring scheduled automation',
          execute: () => {
            requestOpenPulseDeck({ navigateToKanban: true });
          },
        });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.automation',
            packageName: '@dimo/core-automation',
            plane: 'execution',
            version: '2.0.0',
            provides: [
              'dimo.automation',
              'dimo.scheduler',
              'dimo.workflow-runner',
            ],
            injects: ['dimo.agent-runtime'],
          },
          {
            getSettingsPath: () => null,
            getSupportedTriggers: () => ['cron', 'interval', 'manual'] as const,
            openAutomationSettings: () =>
              requestOpenPulseDeck({ navigateToKanban: true }),
          },
          [],
          ['dimo.core.agent-runtime']
        );
      },
      parts: [
        {
          id: 'cron-turn-scheduler',
          moduleName: 'AutomationCronScheduler',
          kind: 'service',
          titleZh: 'Cron 定时唤醒与轮次调度器',
          titleEn: 'Cron Wakeup & Turn Scheduler',
          summaryZh:
            '按 Cron 表达式在指定工作区自动发起 Agent 巡检或汇报任务。',
          summaryEn:
            'Triggers scheduled agent turns across workspaces using Cron expressions.',
        },
        {
          id: 'dag-workflow-runtime',
          moduleName: 'WorkflowRunEngine',
          kind: 'service',
          titleZh: '版本化 DAG 工作流状态机',
          titleEn: 'Versioned DAG Workflow Runner',
          summaryZh: '驱动多节点工作流执行、条件分支跳转与产物传递。',
          summaryEn:
            'Executes multi-node DAG workflows with conditional branching and artifact passing.',
        },
      ],
    },
    {
      id: 'dimo.core.channels',
      packageName: '@dimo/core-channels',
      plane: 'execution',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreChannels',
      titleZh: '外部即时通讯渠道网关',
      titleEn: 'External Chat Channels Gateway',
      summaryZh:
        '将 Telegram Topic、微信 iLink 机器人与企业微信长连接双向桥接至本地 Agent 会话。',
      summaryEn:
        'Bridges Telegram Topics, WeChat iLink bots, and WeCom WebSocket channels bidirectionally to local agent sessions.',
      provides: ['dimo.channels', 'dimo.channel-router'],
      injects: ['dimo.agent-runtime', 'dimo.session'],
      settingsPath: '/settings/chat-channels',
      onActivate: (ctx) => {
        registerBuiltinSettingsPages({
          ctx,
          paths: ['/settings/chat-channels'],
        });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.channels',
            packageName: '@dimo/core-channels',
            plane: 'execution',
            version: '2.0.0',
            provides: ['dimo.channels', 'dimo.channel-router'],
            injects: ['dimo.agent-runtime', 'dimo.session'],
          },
          {
            getSettingsPath: () => '/settings/chat-channels',
            getSupportedAdapters: () =>
              ['telegram-topic', 'wechat-ilink', 'wecom-bot'] as const,
            openChannelsSettings: () =>
              dispatchHostCustomEvent('dimo:open-settings', {
                section: 'chat-channels',
              }),
          },
          [],
          ['dimo.core.agent-runtime', 'dimo.core.session']
        );
      },
      parts: [
        {
          id: 'telegram-topic-adapter',
          moduleName: 'TelegramTopicChannel',
          kind: 'service',
          titleZh: 'Telegram Forum Topic 双向桥',
          titleEn: 'Telegram Forum Topic Bridge',
          summaryZh: '将每个群组话题映射为独立本地会话并实时流式同步回复。',
          summaryEn:
            'Maps Telegram forum topics to local conversations with streaming replies.',
        },
        {
          id: 'wechat-wecom-adapter',
          moduleName: 'WeChatWeComChannel',
          kind: 'service',
          titleZh: '微信 iLink 与企业微信机器人桥',
          titleEn: 'WeChat iLink & WeCom Bot Bridge',
          summaryZh: '支持移动端扫码接入、随时随地远程下发编码指令与审批。',
          summaryEn:
            'Enables mobile remote task dispatch and tool approval via WeChat and WeCom.',
        },
      ],
    },

    // ---------------------------------------------------------------------------
    // 4. Client WebUI Plane (`webui`)
    // ---------------------------------------------------------------------------
    {
      id: 'dimo.webui.layout',
      packageName: '@dimo/webui-layout',
      plane: 'webui',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'webuiLayout',
      titleZh: 'WebUI 工作台与 Dockview 布局',
      titleEn: 'WebUI Workbench & Dockview Layout',
      summaryZh:
        '托管主窗口三栏布局、Dockview 多面板停靠容器、左右侧边栏、状态栏槽位与多窗口协调。',
      summaryEn:
        'Hosts the tri-pane workbench shell, Dockview panel container, left/right sidebars, status bar slots, and multi-window sync.',
      provides: ['dimo.webui.layout', 'dimo.webui.panels'],
      injects: ['dimo.settings'],
      onActivate: (ctx) => {
        registerBuiltinPanels({
          ctx,
          panelIds: [PANEL_IDS.WELCOME, PANEL_IDS.LOGS],
        });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.webui.layout',
            packageName: '@dimo/webui-layout',
            plane: 'webui',
            version: '2.0.0',
            provides: ['dimo.webui.layout', 'dimo.webui.panels'],
            injects: ['dimo.settings'],
          },
          {
            listPanels: () => panelRegistry.getAll(),
            getPanel: (panelId: string) => panelRegistry.get(panelId),
            hasPanel: (panelId: string) => panelRegistry.has(panelId),
          },
          [],
          ['dimo.core.settings']
        );
      },
      parts: [
        {
          id: 'dockview-panel-host',
          moduleName: 'WorkbenchDockviewHost',
          kind: 'ui-surface',
          titleZh: 'Dockview 可拖拽多面板容器',
          titleEn: 'Dockview Multi-Panel Container',
          summaryZh: '将内置面板与插件面板统一挂载到左、中、右、底停靠区域。',
          summaryEn:
            'Mounts built-in and plugin panels across left, center, right, and bottom zones.',
        },
        {
          id: 'sidebar-rail-host',
          moduleName: 'WorkspaceActivityRail',
          kind: 'ui-surface',
          titleZh: '导航栏与右侧工具栏宿主',
          titleEn: 'Navigation Rail & Right Sidebar Host',
          summaryZh:
            '响应式订阅 panelRegistry 与 slotRegistry 动态渲染工具图标。',
          summaryEn:
            'Reactively renders sidebar and statusbar slots from plugin registries.',
        },
      ],
    },
    {
      id: 'dimo.webui.conversation',
      packageName: '@dimo/webui-conversation',
      plane: 'webui',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'webuiConversation',
      titleZh: 'WebUI 对话流与富文本输入器',
      titleEn: 'WebUI Conversation & Composer',
      summaryZh:
        '渲染虚拟化对话时间线、Streamdown 代码高亮与图表管线、以及支持 @ / $ & 触发器的富文本输入框。',
      summaryEn:
        'Renders the virtualized conversation timeline, Streamdown/Shiki/Mermaid markdown pipeline, and `@`/`/`/`$`/`&` trigger composer.',
      provides: [
        'dimo.webui.conversation',
        'dimo.webui.composer',
        'dimo.webui.markdown',
      ],
      injects: ['dimo.agent-runtime', 'dimo.session'],
      settingsPath: '/settings/instructions',
      onActivate: (ctx) => {
        registerBuiltinPanels({
          ctx,
          panelIds: [PANEL_IDS.AI_CHAT, PANEL_IDS.SESSION_DETAILS],
        });
        registerBuiltinSettingsPages({
          ctx,
          paths: ['/settings/instructions'],
        });
        registerBuiltinCommands({ ctx });
        ctx.ui.registerSlashCommand({
          id: 'dimo.webui.conversation:clear',
          name: 'clear',
          title: 'Clear Conversation',
          description: 'Start a fresh conversation context',
          execute: () => {
            dispatchHostCustomEvent('dimo:clear-conversation');
          },
        });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.webui.conversation',
            packageName: '@dimo/webui-conversation',
            plane: 'webui',
            version: '2.0.0',
            provides: [
              'dimo.webui.conversation',
              'dimo.webui.composer',
              'dimo.webui.markdown',
            ],
            injects: ['dimo.agent-runtime', 'dimo.session'],
          },
          {
            getChatPanelId: () => PANEL_IDS.AI_CHAT,
            getSessionDetailsPanelId: () => PANEL_IDS.SESSION_DETAILS,
            listSlashCommands: () => slashCommandRegistry.getAll(),
          },
          [],
          ['dimo.core.agent-runtime', 'dimo.core.session']
        );
      },
      parts: [
        {
          id: 'normalized-timeline-renderer',
          moduleName: 'NormalizedConversationView',
          kind: 'ui-surface',
          titleZh: '标准化对话时间线与工具卡片流',
          titleEn: 'Normalized Timeline & Tool Cards',
          summaryZh:
            '支持对话模式接管 (ConversationMode)、插件时间线卡片与右键菜单。',
          summaryEn:
            'Supports full conversation mode takeover, plugin timeline cards, and context menus.',
        },
        {
          id: 'composer-trigger-engine',
          moduleName: 'FollowUpComposer',
          kind: 'ui-surface',
          titleZh: '多模态触发器输入框 (@ / $ &)',
          titleEn: 'Multi-Trigger Composer (`@` `/` `$` `&`)',
          summaryZh: '聚合文件引用、斜杠技能、插件动作与多智能体委派自动补全。',
          summaryEn:
            'Unifies file references, slash commands, composer actions, and subagent mentions.',
        },
      ],
    },
    {
      id: 'dimo.webui.kanban',
      packageName: '@dimo/webui-kanban',
      plane: 'webui',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'webuiKanban',
      titleZh: 'WebUI 看板矩阵与画布视图',
      titleEn: 'WebUI Kanban, Matrix & Canvas Views',
      summaryZh:
        '将多列任务看板、多会话并行矩阵、无限节点画布与用量仪表盘作为插件化视图注册到工作台。',
      summaryEn:
        'Registers multi-column Kanban boards, parallel session matrices, infinite canvas, and usage dashboards into the workbench.',
      provides: ['dimo.webui.kanban'],
      injects: ['dimo.webui.layout'],
      onActivate: (ctx) => {
        registerBuiltinPanels({
          ctx,
          panelIds: [PANEL_IDS.KANBAN],
        });
        registerBuiltinKanbanViews({ ctx });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.webui.kanban',
            packageName: '@dimo/webui-kanban',
            plane: 'webui',
            version: '2.0.0',
            provides: ['dimo.webui.kanban'],
            injects: ['dimo.webui.layout'],
          },
          {
            getKanbanPanelId: () => PANEL_IDS.KANBAN,
            listKanbanViews: () => kanbanViewRegistry.getAll(),
          }
        );
      },
      parts: [
        {
          id: 'builtin-kanban-views',
          moduleName: 'KanbanViewCatalog',
          kind: 'ui-surface',
          titleZh: '看板、会话矩阵、画布与用量四合一视图',
          titleEn: 'Columns, Sessions, Canvas & Usage Views',
          summaryZh:
            '通过 kanbanViewRegistry 动态组合内置视图与第三方扩展视图。',
          summaryEn:
            'Composes built-in board views and plugin Kanban views via kanbanViewRegistry.',
        },
      ],
    },
    {
      id: 'dimo.webui.commands',
      packageName: '@dimo/webui-commands',
      plane: 'webui',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'webuiCommands',
      titleZh: 'WebUI 全局命令面板与快捷键',
      titleEn: 'WebUI Command Palette & Shortcuts',
      summaryZh:
        '提供 ⌘K 全局命令与文件搜索面板、多键序列追踪器以及插件命令统一分发。',
      summaryEn:
        'Provides the `⌘K` global command and file search palette, key sequence tracker, and plugin command dispatch.',
      provides: ['dimo.webui.commands', 'dimo.webui.shortcuts'],
      injects: ['dimo.webui.layout'],
      settingsPath: '/settings/shortcuts',
      onActivate: (ctx) => {
        registerBuiltinSettingsPages({ ctx, paths: ['/settings/shortcuts'] });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.webui.commands',
            packageName: '@dimo/webui-commands',
            plane: 'webui',
            version: '2.0.0',
            provides: ['dimo.webui.commands', 'dimo.webui.shortcuts'],
            injects: ['dimo.webui.layout'],
          },
          {
            listCommands: () => commandRegistry.getAll(),
            getCommand: (id: string) => commandRegistry.get(id),
            executeCommand: async (id: string, args?: unknown) =>
              await commandRegistry.get(id)?.handler(args),
          }
        );
      },
      parts: [
        {
          id: 'search-command-palette',
          moduleName: 'SearchPalette',
          kind: 'command',
          titleZh: '⌘K 全局命令与文件搜索调色板',
          titleEn: '`⌘K` Global Command & File Palette',
          summaryZh: '实时检索内置操作、插件注册命令与工作区文件。',
          summaryEn:
            'Searches built-in actions, plugin commands, and workspace files.',
        },
        {
          id: 'sequence-keybinding-tracker',
          moduleName: 'SequenceTrackerProvider',
          kind: 'service',
          titleZh: '快捷键与多键序列调度器',
          titleEn: 'Keybinding & Sequence Tracker',
          summaryZh: '管理全局、工作区与看板作用域快捷键绑定。',
          summaryEn:
            'Manages scoped keyboard shortcuts and multi-key chord sequences.',
        },
      ],
    },
    {
      id: 'dimo.webui.theme',
      packageName: '@dimo/webui-theme',
      plane: 'webui',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'webuiTheme',
      titleZh: 'WebUI 主题与视觉设计令牌',
      titleEn: 'WebUI Theme & Design Tokens',
      summaryZh:
        '管理 macOS Tahoe 双模式语义色彩令牌、动态强调色、UI 缩放与插件 CSS @layer 样式隔离。',
      summaryEn:
        'Manages macOS Tahoe dual-mode semantic color tokens, accent colors, UI zoom, and `@layer dimo-plugins` CSS isolation.',
      provides: ['dimo.webui.theme'],
      injects: ['dimo.settings'],
      settingsPath: '/settings/appearance',
      onActivate: (ctx) => {
        registerBuiltinSettingsPages({ ctx, paths: ['/settings/appearance'] });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.webui.theme',
            packageName: '@dimo/webui-theme',
            plane: 'webui',
            version: '2.0.0',
            provides: ['dimo.webui.theme'],
            injects: ['dimo.settings'],
          },
          {
            listThemes: () => themeRegistry.getAll(),
            toggleTheme: () => dispatchHostCustomEvent('dimo:toggle-theme'),
            getAppearanceSettingsPath: () => '/settings/appearance',
          },
          [],
          ['dimo.core.settings']
        );
      },
      parts: [
        {
          id: 'tahoe-design-tokens',
          moduleName: 'ThemeProvider',
          kind: 'service',
          titleZh: 'Tahoe 双模式语义色彩引擎',
          titleEn: 'Tahoe Dual-Mode Token Engine',
          summaryZh: '驱动浅色/深色/跟随系统主题切换与插件自定义主题变量注入。',
          summaryEn:
            'Drives light/dark/system themes and reactive plugin theme CSS variables.',
        },
      ],
    },
  ];
}
