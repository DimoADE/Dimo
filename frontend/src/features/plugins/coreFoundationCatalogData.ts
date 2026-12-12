import React, { lazy, Suspense } from 'react';

import {
  MAX_INTERNAL_PROMPT_CONTRIBUTIONS_BYTES,
  serviceContainer,
  settingsPageRegistry,
  slashCommandRegistry,
  type DimoPluginContext,
} from '@dimoai/plugin-sdk';

import { registerBuiltinPanels } from '@/components/layout/panels/PanelRegistry';
import { clearPluginCrashState } from '@/components/plugins/PluginBoundary';
import { registerBuiltinCommands } from '@/components/search/SearchPalette';
import { conversationApi } from '@/features/conversation/conversationApi';
import { BrowserEvalConfirm } from '@/features/host-browser/BrowserEvalConfirm';
import i18n from '@/i18n';
import { COLLABORATION_WORKSPACE_TAB } from '@/lib/hostSurfaceIds';
import { registerBuiltinKanbanViews } from '@/lib/kanbanViewCatalog';
import { registerBuiltinSettingsPages } from '@/pages/settings/SettingsLayout';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import {
  defaultEditorOpenerProviderService,
  defaultModelCatalogProviderService,
  defaultUsageProviderService,
  registerBuiltinHostProviderServices,
} from './providers/hostProviderServices';
import {
  isPluginLocked,
  isPluginRuntimeActive,
  isSystemBundlePlugin,
  loadPluginRuntime,
  pluginRuntimeLoader,
} from './PluginRuntimeLoader';
import { createExecutionAndWebUiCoreDescriptors } from './coreFoundationCatalogExecutionAndUi';

const LazyCollaborationSpacePage = lazy(async () => {
  const mod = await import('@/features/collaboration/CollaborationSpacePage');
  return { default: mod.CollaborationSpacePage };
});

const CollaborationSpaceSurface: React.ComponentType<{
  workspaceId?: string | null;
  projectId?: string | null;
}> = ({ workspaceId }) =>
  React.createElement(
    Suspense,
    { fallback: null },
    // projectId is accepted for the SDK tab contract; CollaborationSpacePage
    // only needs the workspace.
    React.createElement(LazyCollaborationSpacePage, {
      workspaceId: workspaceId ?? null,
    })
  );

export type CorePluginPlane = 'boot' | 'agent' | 'execution' | 'webui';

export type CoreFoundationArtworkKey =
  | 'corePluginManager'
  | 'coreHmr'
  | 'coreSettings'
  | 'coreCredentials'
  | 'coreAgentRuntime'
  | 'coreSession'
  | 'coreLlmProviders'
  | 'coreSkills'
  | 'coreMcp'
  | 'coreDelegation'
  | 'coreCompaction'
  | 'coreApproval'
  | 'coreShell'
  | 'coreWorkspaceGit'
  | 'coreFilesystem'
  | 'coreAutomation'
  | 'coreChannels'
  | 'webuiLayout'
  | 'webuiConversation'
  | 'webuiKanban'
  | 'webuiCommands'
  | 'webuiTheme';

export interface CorePluginPartDescriptor {
  readonly id: string;
  readonly moduleName: string;
  readonly kind:
    | 'service'
    | 'ui-surface'
    | 'tool'
    | 'hook'
    | 'command'
    | 'skill'
    | 'mcp'
    | 'worker';
  readonly titleZh: string;
  readonly titleEn: string;
  readonly summaryZh: string;
  readonly summaryEn: string;
}

export interface CoreFoundationPluginDescriptor {
  readonly id: string;
  readonly packageName: string;
  readonly plane: CorePluginPlane;
  readonly version: string;
  readonly bundle: 'system';
  readonly locked: true;
  readonly artworkKey: string;
  readonly titleZh: string;
  readonly titleEn: string;
  readonly summaryZh: string;
  readonly summaryEn: string;
  readonly provides: readonly string[];
  readonly injects: readonly string[];
  readonly settingsPath?: string;
  readonly parts: readonly CorePluginPartDescriptor[];
  readonly onActivate: (ctx: DimoPluginContext) => void;
}

export interface CorePluginPlaneMetadata {
  readonly id: CorePluginPlane;
  readonly titleZh: string;
  readonly titleEn: string;
  readonly descriptionZh: string;
  readonly descriptionEn: string;
}

export interface CoreFoundationServiceBase {
  readonly pluginId: string;
  readonly packageName: string;
  readonly plane: CorePluginPlane;
  readonly version: string;
  readonly bundle: 'system';
  readonly locked: true;
  readonly active: boolean;
  isDependencyGraphReady(): boolean;
  getResolvedDependencies(): Readonly<Record<string, unknown>>;
}

function dispatchHostCustomEvent(
  eventName: string,
  detail?: Record<string, unknown>
): void {
  if (typeof window !== 'undefined') {
    window.dispatchEvent(
      new CustomEvent(eventName, detail ? { detail } : undefined)
    );
  }
}

function bindCoreDomainServices<T extends Record<string, unknown>>(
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
  extraServiceKeys: readonly string[] = [],
  aliasInjectKeys: readonly string[] = []
): T & CoreFoundationServiceBase {
  let resolvedDeps: Record<string, unknown> = {};
  let depsReady = descriptor.injects.length === 0;

  const serviceInstance: T & CoreFoundationServiceBase = {
    ...domainApi,
    pluginId: descriptor.id,
    packageName: descriptor.packageName,
    plane: descriptor.plane,
    version: descriptor.version,
    bundle: 'system',
    locked: true,
    active: true,
    isDependencyGraphReady() {
      if (descriptor.injects.length === 0) {
        return true;
      }
      return (
        depsReady &&
        descriptor.injects.every((depKey) => serviceContainer.has(depKey))
      );
    },
    getResolvedDependencies() {
      return { ...resolvedDeps };
    },
  };

  const allKeys = new Set<string>([
    descriptor.id,
    ...descriptor.provides,
    ...extraServiceKeys,
  ]);
  for (const key of allKeys) {
    ctx.services.provide(key, serviceInstance);
  }

  if (descriptor.injects.length > 0) {
    ctx.services.inject(
      descriptor.injects,
      (resolved: Record<string, unknown>) => {
        resolvedDeps = { ...resolved };
        depsReady = true;
        ctx.services.provide(`dimo.dep-graph:${descriptor.id}`, {
          pluginId: descriptor.id,
          dependencies: descriptor.injects,
          ready: true,
          resolvedKeys: Object.keys(resolved),
        });
        return () => {
          depsReady = false;
          resolvedDeps = {};
        };
      }
    );
  }

  if (aliasInjectKeys.length > 0) {
    ctx.services.inject(
      aliasInjectKeys,
      (resolved: Record<string, unknown>) => {
        resolvedDeps = { ...resolvedDeps, ...resolved };
        depsReady = true;
        return () => {
          for (const key of aliasInjectKeys) {
            delete resolvedDeps[key];
          }
        };
      }
    );
  }

  return serviceInstance;
}

export const CORE_PLUGIN_PLANES: readonly CorePluginPlaneMetadata[] = [
  {
    id: 'webui',
    titleZh: 'WebUI 工作台与界面层 (Client WebUI Plane)',
    titleEn: 'Client WebUI Plane',
    descriptionZh:
      '对标 DSH @deepseek-ai/dsh-client-ui-*，将工作台 Dockview 布局、侧边栏、对话流、看板画布、全局命令面板与主题系统全部拆解为独立插件。',
    descriptionEn:
      'Decomposes the Workbench layout, sidebars, conversation stream, Kanban views, command palette, and theme engine into independent plugins.',
  },
  {
    id: 'agent',
    titleZh: 'Agent 运行时与会话层 (Agent & Session Plane)',
    titleEn: 'Agent & Session Plane',
    descriptionZh:
      '对标 DSH agent / agent-loop / session / skill-filesystem / delegation / compaction，提供多智能体会话循环、JSONL 持久化、Skill 与 MCP 生命周期管理。',
    descriptionEn:
      'Provides the multi-agent turn loop, durable JSONL session projection, Skill discovery, MCP supervision, delegation, and context compaction.',
  },
  {
    id: 'execution',
    titleZh: '环境、终端与执行层 (Environment & Execution Plane)',
    titleEn: 'Environment & Execution Plane',
    descriptionZh:
      '对标 DSH terminal / workspace-changes / fs-local / tool-schedule / workflow-ptc，将 Shell 终端、Git Worktree、文件系统、外部渠道与定时工作流全部插件化。',
    descriptionEn:
      'Pluginizes PTY shell terminals, Git worktrees & diff engine, local filesystem & editor openers, chat channels, and DAG workflow scheduling.',
  },
  {
    id: 'boot',
    titleZh: '内核与底座层 (Kernel & Boot Plane)',
    titleEn: 'Kernel & Boot Plane',
    descriptionZh:
      '对标 DSH dsh-base 内核底座，负责 Cordis 风格服务容器、HMR 副作用隔离、设置中心注册表与凭据额度探测。',
    descriptionEn:
      'Cordis-inspired service container, HMR fiber effect isolation, settings schema registry, and credential/usage probing.',
  },
] as const;

export const CORE_FOUNDATION_PLUGIN_DESCRIPTORS: readonly CoreFoundationPluginDescriptor[] =
  [
    // ---------------------------------------------------------------------------
    // 1. Kernel & Boot Plane (`boot`)
    // ---------------------------------------------------------------------------
    {
      id: 'dimo.core.plugin-manager',
      packageName: '@dimo/core-plugin-manager',
      plane: 'boot',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'corePluginManager',
      titleZh: '插件控制面与市场管理',
      titleEn: 'Plugin Manager & Market',
      summaryZh:
        '负责 V2 插件包生命周期调度、依赖图解析、离线内置插件目录与插件市场发现。',
      summaryEn:
        'Coordinates V2 plugin lifecycles, dependency graph resolution, monorepo bundles, and marketplace discovery.',
      provides: ['dimo.plugin-manager', 'dimo.plugin-market'],
      injects: [],
      settingsPath: '/plugins',
      onActivate: (ctx) => {
        registerBuiltinSettingsPages({ ctx, paths: ['/plugins'] });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.plugin-manager',
            packageName: '@dimo/core-plugin-manager',
            plane: 'boot',
            version: '2.0.0',
            provides: ['dimo.plugin-manager', 'dimo.plugin-market'],
            injects: [],
          },
          {
            listSystemBundleDescriptors: () =>
              CORE_FOUNDATION_PLUGIN_DESCRIPTORS,
            isSystemBundle: (pluginId: string) =>
              isSystemBundlePlugin(pluginId),
            isLocked: (pluginId: string) => isPluginLocked(pluginId),
            isActive: (pluginId: string) => isPluginRuntimeActive(pluginId),
            openPluginManager: () =>
              dispatchHostCustomEvent('dimo:open-settings', {
                section: 'plugins',
              }),
          }
        );
      },
      parts: [
        {
          id: 'plugin-control-plane',
          moduleName: 'PluginControlPlaneService',
          kind: 'service',
          titleZh: '插件控制面协调器',
          titleEn: 'Plugin Control Plane Coordinator',
          summaryZh:
            '管理插件安装、启用、停用、卸载与代次 (Generation) 原子切换。',
          summaryEn:
            'Manages plugin installation, activation generations, and atomic teardown.',
        },
        {
          id: 'plugin-dependency-graph',
          moduleName: 'DependencyFiberWatcher',
          kind: 'hook',
          titleZh: '跨插件依赖纤维监听器',
          titleEn: 'Cross-Plugin Dependency Watcher',
          summaryZh: '基于 ctx.services.inject 自动挂起与恢复下游依赖插件。',
          summaryEn:
            'Automatically suspends and resumes downstream plugins when upstream services change.',
        },
        {
          id: 'ui-plugin-manager-page',
          moduleName: 'PluginCatalogPage',
          kind: 'ui-surface',
          titleZh: 'DSH 风格插件管理视图',
          titleEn: 'DSH-Style Plugin Manager View',
          summaryZh: '提供已安装、发现市场与核心底座插件清单的统一管理界面。',
          summaryEn:
            'Unified management UI for installed packages, marketplace discovery, and core inventory.',
        },
      ],
    },
    {
      id: 'dimo.core.hmr',
      packageName: '@dimo/core-hmr',
      plane: 'boot',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreHmr',
      titleZh: '热重载与副作用隔离引擎',
      titleEn: 'HMR & Fiber Effect Isolation',
      summaryZh:
        '基于 EffectScope 追踪每个插件纤维的全部注册项与 DOM 样式，支持毫秒级热替换与异常熔断隔离。',
      summaryEn:
        'Tracks all disposers and CSS layers per plugin fiber via EffectScope for sub-frame HMR and crash quarantine.',
      provides: ['dimo.hmr', 'dimo.boundary'],
      injects: ['dimo.plugin-manager'],
      settingsPath: '/settings/logs',
      onActivate: (ctx) => {
        registerBuiltinSettingsPages({ ctx, paths: ['/settings/logs'] });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.hmr',
            packageName: '@dimo/core-hmr',
            plane: 'boot',
            version: '2.0.0',
            provides: ['dimo.hmr', 'dimo.boundary'],
            injects: ['dimo.plugin-manager'],
          },
          {
            clearCrashState: (pluginId?: string) =>
              clearPluginCrashState(pluginId),
            reloadPlugin: async (pluginId: string) =>
              await loadPluginRuntime(pluginId),
            unloadPlugin: (pluginId: string) =>
              pluginRuntimeLoader.deactivate(pluginId),
          },
          [],
          ['dimo.core.plugin-manager']
        );
      },
      parts: [
        {
          id: 'effect-scope-disposer',
          moduleName: 'EffectScopeKernel',
          kind: 'service',
          titleZh: 'LIFO 副作用自动回收栈',
          titleEn: 'LIFO EffectScope Disposer',
          summaryZh:
            '插件停用或重载时按后进先出顺序同帧清理全部 UI 槽位与拦截器。',
          summaryEn:
            'Cleans up all UI slots, commands, and interceptors in LIFO order on unload.',
        },
        {
          id: 'plugin-crash-boundary',
          moduleName: 'PluginErrorBoundary',
          kind: 'ui-surface',
          titleZh: '组件级错误边界与自动熔断',
          titleEn: 'Component Error Boundary & Quarantine',
          summaryZh: '捕获渲染异常并自动隔离崩溃插件，保护宿主工作台不白屏。',
          summaryEn:
            'Isolates component rendering crashes and quarantines failing plugins.',
        },
      ],
    },
    {
      id: 'dimo.core.settings',
      packageName: '@dimo/core-settings',
      plane: 'boot',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreSettings',
      titleZh: '设置中心与 Schema 配置引擎',
      titleEn: 'Settings & Config Schema Engine',
      summaryZh:
        '统一托管系统设置导航路由，并为声明式插件提供零 UI JSON Schema 配置表单自动生成。',
      summaryEn:
        'Manages host settings navigation and auto-generates zero-UI JSON Schema configuration forms.',
      provides: ['dimo.settings', 'dimo.config-schema'],
      injects: [],
      settingsPath: '/settings/general',
      onActivate: (ctx) => {
        registerBuiltinSettingsPages({
          ctx,
          paths: ['/settings/general', '/settings/system'],
        });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.settings',
            packageName: '@dimo/core-settings',
            plane: 'boot',
            version: '2.0.0',
            provides: ['dimo.settings', 'dimo.config-schema'],
            injects: [],
          },
          {
            listSettingsPages: () => settingsPageRegistry.getAll(),
            getSettingsPage: (id: string) => settingsPageRegistry.get(id),
            openSettings: (section?: string) =>
              dispatchHostCustomEvent(
                'dimo:open-settings',
                section ? { section } : undefined
              ),
          }
        );
      },
      parts: [
        {
          id: 'settings-page-registry',
          moduleName: 'SettingsPageRegistry',
          kind: 'ui-surface',
          titleZh: '设置路由与分组注册表',
          titleEn: 'Settings Route & Section Registry',
          summaryZh:
            '将通用、Agent、模型、MCP、Skill、渠道与自动化页面注册到设置树。',
          summaryEn:
            'Registers built-in and plugin settings pages into the unified navigation rail.',
        },
        {
          id: 'schema-settings-renderer',
          moduleName: 'PluginSchemaSettingsForm',
          kind: 'ui-surface',
          titleZh: 'JSON Schema 零代码表单引擎',
          titleEn: 'JSON Schema Form Renderer',
          summaryZh:
            '自动解析 plugin.json 中的 config.schema 渲染交互式设置表单。',
          summaryEn:
            'Renders interactive settings controls directly from declarative JSON Schema.',
        },
      ],
    },
    {
      id: 'dimo.core.credentials',
      packageName: '@dimo/core-credentials',
      plane: 'boot',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreCredentials',
      titleZh: '凭据存储与订阅用量探针',
      titleEn: 'Credentials & Usage Prober',
      summaryZh:
        '管理本地 API 密钥、OAuth 登录态，并通过可插拔探针实时采集各 Agent 订阅额度与用量。',
      summaryEn:
        'Manages local credentials and probes real-time subscription quotas across agents.',
      provides: ['dimo.credentials', 'dimo.usage', 'provider.usage'],
      injects: ['dimo.settings'],
      settingsPath: '/settings/agents',
      onActivate: (ctx) => {
        registerBuiltinHostProviderServices({ ctx });
        registerBuiltinSettingsPages({
          ctx,
          paths: [],
          extraPages: [
            {
              id: 'builtin:/settings/credentials',
              title: 'credentials',
              titleKey: 'credentials',
              group: 'For SI',
              path: '/settings/credentials',
              builtin: true,
              order: 165,
            },
          ],
        });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.credentials',
            packageName: '@dimo/core-credentials',
            plane: 'boot',
            version: '2.0.0',
            provides: ['dimo.credentials', 'dimo.usage', 'provider.usage'],
            injects: ['dimo.settings'],
          },
          {
            probeAgentUsage: defaultUsageProviderService.probeAgentUsage.bind(
              defaultUsageProviderService
            ),
            registerUsageProber:
              defaultUsageProviderService.registerUsageProber.bind(
                defaultUsageProviderService
              ),
            listUsageProbers: defaultUsageProviderService.listUsageProbers.bind(
              defaultUsageProviderService
            ),
          },
          ['dimo.provider.usage'],
          ['dimo.core.settings']
        );
      },
      parts: [
        {
          id: 'usage-provider-service',
          moduleName: 'UsageProviderService',
          kind: 'service',
          titleZh: '多智能体订阅用量探测服务',
          titleEn: 'Agent Subscription Usage Service',
          summaryZh:
            '支持通过 registerUsageProber 与瀑布流拦截器扩展套餐余量检测。',
          summaryEn:
            'Extensible usage prober pipeline with waterfall interception.',
        },
        {
          id: 'credential-auth-probe',
          moduleName: 'AgentAuthProbe',
          kind: 'service',
          titleZh: '本地凭据与鉴权状态中心',
          titleEn: 'Credential & Auth Status Probe',
          summaryZh:
            '统一检测 Claude Code、Codex、DSH、OpenCode 等 CLI 鉴权状态。',
          summaryEn:
            'Verifies authentication status across local CLI and API providers.',
        },
      ],
    },

    // ---------------------------------------------------------------------------
    // 2. Agent & Session Runtime Plane (`agent`)
    // ---------------------------------------------------------------------------
    {
      id: 'dimo.core.agent-runtime',
      packageName: '@dimo/core-agent-runtime',
      plane: 'agent',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreAgentRuntime',
      titleZh: 'Agent 运行时与对话循环',
      titleEn: 'Agent Runtime & Turn Loop',
      summaryZh:
        '驱动 ACP v1/v2 对话轮次状态机、beforeTurn/afterTurn 洋葱拦截器链以及流式内部元数据侧信道。',
      summaryEn:
        'Drives the ACP v1/v2 conversation turn loop, beforeTurn/afterTurn waterfall hooks, and side-channel capture.',
      provides: ['dimo.agent-runtime', 'dimo.agent-loop', 'dimo.turn-hooks'],
      injects: ['dimo.session', 'dimo.llm-providers'],
      settingsPath: '/settings/agents',
      onActivate: (ctx) => {
        registerBuiltinSettingsPages({ ctx, paths: ['/settings/agents'] });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.agent-runtime',
            packageName: '@dimo/core-agent-runtime',
            plane: 'agent',
            version: '2.0.0',
            provides: [
              'dimo.agent-runtime',
              'dimo.agent-loop',
              'dimo.turn-hooks',
            ],
            injects: ['dimo.session', 'dimo.llm-providers'],
          },
          {
            runBeforeTurnHooks: async <T>(payload: T) =>
              await serviceContainer.runWaterfall(
                'conversation.beforeTurn',
                payload
              ),
            runAfterTurnHooks: async <T>(payload: T) =>
              await serviceContainer.runWaterfall(
                'conversation.afterTurn',
                payload
              ),
            emitRuntimeEvent: async <T>(payload: T) =>
              await serviceContainer.runWaterfall('runtime.event', payload),
            hasTurnInterceptors: () =>
              serviceContainer.hasInterceptors('conversation.beforeTurn') ||
              serviceContainer.hasInterceptors('conversation.afterTurn'),
          },
          [],
          ['dimo.core.session', 'dimo.core.llm-providers']
        );
      },
      parts: [
        {
          id: 'acp-session-driver',
          moduleName: 'AcpTurnLoopDriver',
          kind: 'service',
          titleZh: 'ACP 统一会话轮次驱动器',
          titleEn: 'ACP Unified Turn Driver',
          summaryZh:
            '协调 Claude Code、Codex、DeepSeek Harness、Gemini、OpenCode 等执行器。',
          summaryEn:
            'Coordinates turn execution across Claude Code, Codex, DSH, Gemini, and OpenCode.',
        },
        {
          id: 'turn-lifecycle-waterfall',
          moduleName: 'TurnHookWaterfall',
          kind: 'hook',
          titleZh: 'beforeTurn / afterTurn 洋葱拦截器链',
          titleEn: 'beforeTurn / afterTurn Onion Waterfall',
          summaryZh: '支持隐式上下文注入、草稿重写、超时降级与轮次完成回调。',
          summaryEn:
            'Supports implicit prompt injection, draft rewriting, per-hook timeouts, and after-turn callbacks.',
        },
        {
          id: 'internal-sidechannel-parser',
          moduleName: 'InternalMessageCapture',
          kind: 'hook',
          titleZh: '流式内部元数据侧信道解析器',
          titleEn: 'Streaming Internal Side-Channel Parser',
          summaryZh:
            '跨流式分片实时剥离 <dimo-internal-meta> 标签并路由至插件处理器。',
          summaryEn:
            'Strips internal metadata frames across streaming chunks and dispatches validated payloads.',
        },
      ],
    },
    {
      id: 'dimo.core.session',
      packageName: '@dimo/core-session',
      plane: 'agent',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreSession',
      titleZh: '会话持久化与时间线投影',
      titleEn: 'Session Persistence & Projection',
      summaryZh:
        '提供 JSONL 增量会话落盘、SQLite 索引查询以及高性能分页对话时间线投影。',
      summaryEn:
        'Provides durable JSONL transcript persistence, SQLite indexing, and paginated timeline projection.',
      provides: [
        'dimo.session',
        'dimo.session-projection',
        'dimo.session-persistence',
      ],
      injects: [],
      settingsPath: '/settings/web-service',
      onActivate: (ctx) => {
        registerBuiltinPanels({
          ctx,
          panelIds: [PANEL_IDS.SESSION_LIST],
        });
        registerBuiltinSettingsPages({
          ctx,
          paths: ['/settings/web-service'],
        });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.session',
            packageName: '@dimo/core-session',
            plane: 'agent',
            version: '2.0.0',
            provides: [
              'dimo.session',
              'dimo.session-projection',
              'dimo.session-persistence',
            ],
            injects: [],
          },
          {
            searchConversations: async (
              query: string,
              workspaceId: string | null = null,
              limit = 20
            ) => await conversationApi.search(query, workspaceId, limit),
            getSessionListPanelId: () => PANEL_IDS.SESSION_LIST,
            getStorageFormat: () => 'jsonl+sqlite' as const,
          }
        );
      },
      parts: [
        {
          id: 'session-jsonl-store',
          moduleName: 'SessionPersistenceJsonl',
          kind: 'service',
          titleZh: 'JSONL 增量会话存储引擎',
          titleEn: 'JSONL Incremental Transcript Store',
          summaryZh: '按轮次与事件序号持久化原始对话流与工具调用快照。',
          summaryEn:
            'Persists raw conversation events and tool call snapshots in append-only JSONL.',
        },
        {
          id: 'session-timeline-projector',
          moduleName: 'ConversationTimelineProjector',
          kind: 'service',
          titleZh: '对话时间线聚合投影器',
          titleEn: 'Conversation Timeline Projector',
          summaryZh: '将细粒度流式增量合并为结构化消息块、思考链与工具轨迹组。',
          summaryEn:
            'Folds streaming deltas into structured message blocks, reasoning chains, and tool groups.',
        },
      ],
    },
    {
      id: 'dimo.core.llm-providers',
      packageName: '@dimo/core-llm-providers',
      plane: 'agent',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreLlmProviders',
      titleZh: 'LLM 模型与供应商目录服务',
      titleEn: 'LLM Model & Provider Catalog',
      summaryZh:
        '聚合官方、合作伙伴与插件注册的模型供应商模板，支持一键切换与端点健康探测。',
      summaryEn:
        'Aggregates built-in and plugin-contributed model provider templates with endpoint probing.',
      provides: [
        'dimo.llm-providers',
        'dimo.model-catalog',
        'provider.model.catalog',
      ],
      injects: ['dimo.credentials'],
      settingsPath: '/settings/models',
      onActivate: (ctx) => {
        registerBuiltinHostProviderServices({ ctx });
        registerBuiltinSettingsPages({
          ctx,
          paths: [],
          extraPages: [
            {
              id: 'builtin:/settings/models',
              title: 'models',
              titleKey: 'models',
              group: 'For SI',
              path: '/settings/models',
              builtin: true,
              order: 170,
            },
          ],
        });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.llm-providers',
            packageName: '@dimo/core-llm-providers',
            plane: 'agent',
            version: '2.0.0',
            provides: [
              'dimo.llm-providers',
              'dimo.model-catalog',
              'provider.model.catalog',
            ],
            injects: ['dimo.credentials'],
          },
          {
            listCatalog: defaultModelCatalogProviderService.listCatalog.bind(
              defaultModelCatalogProviderService
            ),
            registerCatalogSource:
              defaultModelCatalogProviderService.registerCatalogSource.bind(
                defaultModelCatalogProviderService
              ),
            listCatalogSources:
              defaultModelCatalogProviderService.listCatalogSources.bind(
                defaultModelCatalogProviderService
              ),
            hasRuntimeSources:
              defaultModelCatalogProviderService.hasRuntimeSources.bind(
                defaultModelCatalogProviderService
              ),
          },
          ['dimo.provider.model-catalog'],
          ['dimo.core.credentials']
        );
      },
      parts: [
        {
          id: 'model-catalog-registry',
          moduleName: 'ModelCatalogProviderService',
          kind: 'service',
          titleZh: '动态供应商模板注册表',
          titleEn: 'Dynamic Provider Template Registry',
          summaryZh: '合并静态目录与运行时插件注入的供应商配置模板。',
          summaryEn:
            'Merges static provider catalogs with runtime plugin catalog sources.',
        },
        {
          id: 'model-selection-ui',
          moduleName: 'ModelSelectorSurface',
          kind: 'ui-surface',
          titleZh: '输入框模型与推理强度选择器',
          titleEn: 'Composer Model & Effort Selector',
          summaryZh: '在会话输入框内快速切换模型、推理等级与供应商预设。',
          summaryEn:
            'Inline model, reasoning effort, and provider preset selector in the composer.',
        },
      ],
    },
    {
      id: 'dimo.core.skills',
      packageName: '@dimo/core-skills',
      plane: 'agent',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreSkills',
      titleZh: 'Skill 技能管理器',
      titleEn: 'Skill Manager & Filesystem',
      summaryZh:
        '自动扫描工作区、全局与插件内置的 SKILL.md 技能包，向全量 Agent 同步投影并注入 / 技能命令。',
      summaryEn:
        'Discovers workspace, global, and plugin SKILL.md packages, projecting them across agents and `/` commands.',
      provides: ['dimo.skills', 'dimo.skill-filesystem', 'dimo.tool-skill'],
      injects: ['dimo.filesystem'],
      settingsPath: '/settings/skills',
      onActivate: (ctx) => {
        registerBuiltinSettingsPages({ ctx, paths: ['/settings/skills'] });
        registerBuiltinCommands({ ctx });
        ctx.ui.registerSlashCommand({
          id: 'dimo.core.skills:skills',
          name: 'skills',
          title: 'Manage Agent Skills',
          description: 'Inspect and manage active SKILL.md packages',
          execute: () => {
            dispatchHostCustomEvent('dimo:open-settings', {
              section: 'skills',
            });
          },
        });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.skills',
            packageName: '@dimo/core-skills',
            plane: 'agent',
            version: '2.0.0',
            provides: [
              'dimo.skills',
              'dimo.skill-filesystem',
              'dimo.tool-skill',
            ],
            injects: ['dimo.filesystem'],
          },
          {
            getSettingsPath: () => '/settings/skills',
            listSlashSkills: () => slashCommandRegistry.getAll(),
            openSkillsSettings: () =>
              dispatchHostCustomEvent('dimo:open-settings', {
                section: 'skills',
              }),
          },
          [],
          ['dimo.core.filesystem']
        );
      },
      parts: [
        {
          id: 'skill-filesystem-scanner',
          moduleName: 'SkillFilesystemScanner',
          kind: 'service',
          titleZh: '多级 SKILL.md 文件系统扫描器',
          titleEn: 'Multi-Root SKILL.md Scanner',
          summaryZh:
            '解析 YAML Frontmatter、脚本与参考文档，构建统一技能索引。',
          summaryEn:
            'Parses SKILL.md frontmatter, scripts, and references across roots.',
        },
        {
          id: 'skill-cross-agent-projector',
          moduleName: 'SkillAgentProjector',
          kind: 'service',
          titleZh: '跨 Agent 技能目录同步投影器',
          titleEn: 'Cross-Agent Skill Projector',
          summaryZh:
            '将启用的插件技能自动投影至 Claude、Codex、DSH 等 Agent 技能目录。',
          summaryEn:
            'Projects enabled skills into Claude, Codex, DSH, and OpenCode skill directories.',
        },
        {
          id: 'ui-settings-skills',
          moduleName: 'SkillsSettingsPage',
          kind: 'ui-surface',
          titleZh: '设置 → 技能管理面板',
          titleEn: 'Settings → Skills Management Panel',
          summaryZh: '可视化查看、编辑、启停与导入导出全部 Agent 技能。',
          summaryEn:
            'Visual manager for inspecting, toggling, and editing skills.',
        },
      ],
    },
    {
      id: 'dimo.core.mcp',
      packageName: '@dimo/core-mcp',
      plane: 'agent',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreMcp',
      titleZh: 'MCP 协议服务管理器',
      titleEn: 'MCP Server Lifecycle Manager',
      summaryZh:
        '管理 Stdio、SSE 与 Worker HTTP 模式的 MCP 服务器进程池、工具清单缓存与多 Agent 绑定。',
      summaryEn:
        'Supervises Stdio, SSE, and Worker-HTTP MCP servers, tool schema caching, and multi-agent bindings.',
      provides: ['dimo.mcp', 'dimo.mcp-lifecycle'],
      injects: ['dimo.settings'],
      settingsPath: '/settings/mcp',
      onActivate: (ctx) => {
        registerBuiltinSettingsPages({ ctx, paths: ['/settings/mcp'] });
        registerBuiltinCommands({ ctx });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.mcp',
            packageName: '@dimo/core-mcp',
            plane: 'agent',
            version: '2.0.0',
            provides: ['dimo.mcp', 'dimo.mcp-lifecycle'],
            injects: ['dimo.settings'],
          },
          {
            getSettingsPath: () => '/settings/mcp',
            getSupportedTransports: () =>
              ['stdio', 'sse', 'worker-http'] as const,
            openMcpSettings: () =>
              dispatchHostCustomEvent('dimo:open-settings', {
                section: 'mcp',
              }),
          },
          [],
          ['dimo.core.settings']
        );
      },
      parts: [
        {
          id: 'mcp-process-supervisor',
          moduleName: 'McpRuntimeSupervisor',
          kind: 'service',
          titleZh: '托管 MCP 运行时监管器',
          titleEn: 'Managed MCP Runtime Supervisor',
          summaryZh: '按需拉起插件内置 Node/二进制 MCP 服务并维护健康心跳。',
          summaryEn:
            'Spawns and health-checks plugin-bundled Node and native MCP servers.',
        },
        {
          id: 'mcp-agent-config-sync',
          moduleName: 'McpAgentConfigBinder',
          kind: 'service',
          titleZh: '全量 Agent MCP 配置同步器',
          titleEn: 'Multi-Agent MCP Config Synchronizer',
          summaryZh: '一键将 MCP 服务器写入各兼容 Agent 的配置文件。',
          summaryEn:
            'Synchronizes MCP server registrations across all compatible agents.',
        },
      ],
    },
    {
      id: 'dimo.core.delegation',
      packageName: '@dimo/core-delegation',
      plane: 'agent',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreDelegation',
      titleZh: '多智能体协同与角色委派',
      titleEn: 'Multi-Agent Delegation & Teams',
      summaryZh:
        '内置多智能体协作空间、角色定义、团队编排与 & 子智能体任务并发委派引擎。',
      summaryEn:
        'Built-in multi-agent collaboration spaces, role definitions, team orchestration, and `&` subagent delegation.',
      provides: [
        'dimo.delegation',
        'dimo.subagent',
        'dimo.collaboration-space',
      ],
      injects: ['dimo.agent-runtime', 'dimo.session'],
      settingsPath: '/settings/subagents',
      onActivate: (ctx) => {
        registerBuiltinSettingsPages({
          ctx,
          paths: [],
          extraPages: [
            {
              id: 'builtin:/settings/subagents',
              title: 'subagents',
              titleKey: 'subagents',
              group: 'For SI',
              path: '/settings/subagents',
              builtin: true,
              order: 175,
            },
          ],
        });
        registerBuiltinCommands({ ctx });
        ctx.ui.registerView({
          id: COLLABORATION_WORKSPACE_TAB,
          title: i18n.t('panels:toolbar.collaboration'),
          kind: 'tab',
          slot: 'tab.main',
          component: CollaborationSpaceSurface,
        });
        ctx.ui.registerSlashCommand({
          id: 'dimo.core.delegation:delegate',
          name: 'delegate',
          title: 'Delegate to Subagent',
          description: 'Delegate a task to a specialized subagent (`&`)',
          argumentHint: '<role> <task>',
          execute: (args: string) =>
            args ? `&${args.trim()}` : 'Delegate task to subagent',
        });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.delegation',
            packageName: '@dimo/core-delegation',
            plane: 'agent',
            version: '2.0.0',
            provides: [
              'dimo.delegation',
              'dimo.subagent',
              'dimo.collaboration-space',
            ],
            injects: ['dimo.agent-runtime', 'dimo.session'],
          },
          {
            getSettingsPath: () => '/settings/subagents',
            getTriggerPrefix: () => '&' as const,
            openSubagentsSettings: () =>
              dispatchHostCustomEvent('dimo:open-settings', {
                section: 'subagents',
              }),
          },
          [],
          ['dimo.core.agent-runtime', 'dimo.core.session']
        );
      },
      parts: [
        {
          id: 'subagent-delegation-mcp',
          moduleName: 'DelegationMcpBridge',
          kind: 'mcp',
          titleZh: '多智能体编排与跨项目调度工具',
          titleEn: 'Agent Orchestration & Delegation Tools',
          summaryZh:
            '提供能力发现、子代理委派、跨项目/Worktree 线程启动、状态追踪与权限桥接的统一 MCP 工具集。',
          summaryEn:
            'Provides unified MCP tools for capability discovery, subagent delegation, cross-project/worktree thread launching, and pending-request bridging.',
        },
        {
          id: 'collaboration-space-ui',
          moduleName: 'CollaborationSpacesView',
          kind: 'ui-surface',
          titleZh: '多智能体协同空间与角色工作台',
          titleEn: 'Multi-Agent Collaboration Space UI',
          summaryZh: '可视化编排智能体角色、团队分工与跨会话协作消息流。',
          summaryEn:
            'Visual workspace for orchestrating agent roles, teams, and shared tasks.',
        },
      ],
    },
    {
      id: 'dimo.core.compaction',
      packageName: '@dimo/core-compaction',
      plane: 'agent',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreCompaction',
      titleZh: '上下文压缩与结果修剪',
      titleEn: 'Context Compaction & Pruning',
      summaryZh:
        '监测 Token 窗口水位，支持 /compact 摘要压缩与大体积工具输出自动裁剪。',
      summaryEn:
        'Monitors token window utilization, providing `/compact` summarization and large tool output pruning.',
      provides: ['dimo.compaction', 'dimo.tool-result-pruner'],
      injects: ['dimo.session'],
      settingsPath: '/settings/compaction',
      onActivate: (ctx) => {
        registerBuiltinSettingsPages({
          ctx,
          paths: [],
          extraPages: [
            {
              id: 'builtin:/settings/compaction',
              title: 'compaction',
              titleKey: 'compaction',
              group: 'For SI',
              path: '/settings/compaction',
              builtin: true,
              order: 180,
            },
          ],
        });
        registerBuiltinCommands({ ctx });
        ctx.ui.registerSlashCommand({
          id: 'dimo.core.compaction:compact',
          name: 'compact',
          title: 'Compact Context',
          description:
            'Summarize and compact the current conversation context window',
          execute: () => {
            dispatchHostCustomEvent('dimo:compact-session');
          },
        });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.compaction',
            packageName: '@dimo/core-compaction',
            plane: 'agent',
            version: '2.0.0',
            provides: ['dimo.compaction', 'dimo.tool-result-pruner'],
            injects: ['dimo.session'],
          },
          {
            getMaxPromptContributionBytes: () =>
              MAX_INTERNAL_PROMPT_CONTRIBUTIONS_BYTES,
            requestCompaction: (conversationId?: string) =>
              dispatchHostCustomEvent(
                'dimo:compact-session',
                conversationId ? { conversationId } : undefined
              ),
          },
          [],
          ['dimo.core.session']
        );
      },
      parts: [
        {
          id: 'session-compactor',
          moduleName: 'SessionContextCompactor',
          kind: 'service',
          titleZh: '长对话结构化摘要压缩器',
          titleEn: 'Structured Transcript Compactor',
          summaryZh: '保留关键架构决策与文件变更轨迹，释放上下文窗口空间。',
          summaryEn:
            'Summarizes long transcripts while preserving architectural decisions and file state.',
        },
      ],
    },
    {
      id: 'dimo.core.approval',
      packageName: '@dimo/core-approval',
      plane: 'agent',
      version: '2.0.0',
      bundle: 'system',
      locked: true,
      artworkKey: 'coreApproval',
      titleZh: '工具审批与结构化提问',
      titleEn: 'Tool Approval & User Questions',
      summaryZh:
        '拦截高风险命令与文件修改请求进行交互式审批，并渲染多选澄清问题卡片。',
      summaryEn:
        'Gates sensitive tool executions behind interactive approvals and renders structured user question cards.',
      provides: ['dimo.approval', 'dimo.ask-user'],
      injects: ['dimo.agent-runtime'],
      settingsPath: '/settings/approval',
      onActivate: (ctx) => {
        registerBuiltinSettingsPages({
          ctx,
          paths: [],
          extraPages: [
            {
              id: 'builtin:/settings/approval',
              title: 'approval',
              titleKey: 'approval',
              group: 'For SI',
              path: '/settings/approval',
              builtin: true,
              order: 185,
            },
          ],
        });
        registerBuiltinCommands({ ctx });
        ctx.ui.registerOverlay({
          id: 'browser-eval-confirm',
          title: 'Browser Eval Confirmation',
          component: BrowserEvalConfirm,
          order: 10,
        });
        bindCoreDomainServices(
          ctx,
          {
            id: 'dimo.core.approval',
            packageName: '@dimo/core-approval',
            plane: 'agent',
            version: '2.0.0',
            provides: ['dimo.approval', 'dimo.ask-user'],
            injects: ['dimo.agent-runtime'],
          },
          {
            getApprovalPolicies: () =>
              ['interactive', 'auto-read', 'strict'] as const,
            openApprovalSettings: () =>
              dispatchHostCustomEvent('dimo:open-settings', {
                section: 'approval',
              }),
          },
          [],
          ['dimo.core.agent-runtime']
        );
      },
      parts: [
        {
          id: 'tool-approval-gate',
          moduleName: 'ApprovalGateController',
          kind: 'ui-surface',
          titleZh: '分级权限审批门禁卡片',
          titleEn: 'Tiered Tool Approval Card',
          summaryZh:
            '在时间线内联展示待审批命令参数、Diff 预览与允许/拒绝操作。',
          summaryEn:
            'Inline approval card for reviewing command arguments and file diffs.',
        },
        {
          id: 'user-questions-modal',
          moduleName: 'UserQuestionCardHost',
          kind: 'ui-surface',
          titleZh: '交互式需求澄清提问器',
          titleEn: 'Interactive Clarification Question Host',
          summaryZh: '渲染单选/多选与自定义填写的需求确认表单并回传给 Agent。',
          summaryEn:
            'Renders single/multi-select clarification questions from the agent.',
        },
      ],
    },
    ...createExecutionAndWebUiCoreDescriptors({
      registerBuiltinKanbanViews,
      defaultEditorOpenerProviderService,
      registerBuiltinHostProviderServices,
      dispatchHostCustomEvent,
      bindCoreDomainServices,
    }),
  ];
