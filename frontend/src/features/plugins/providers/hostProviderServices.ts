import {
  type Disposer,
  Registry,
  serviceContainer,
  type DimoPluginContext,
} from '@dimoai/plugin-sdk';
import { attemptsApi, configApi, projectsApi } from '@/lib/api';
import { createPluginControlApi } from '@/lib/api/plugins';
import {
  backendCall,
  configuredBackendTransport,
} from '@/lib/backendTransport';
import type {
  ProviderCatalogListView,
  ProviderCatalogSourceView,
} from '@/pages/settings/providerCatalogTypes';
import type { AgentId, EditorType, PlanUsageResult } from 'shared/types';

import {
  acceptInlineCompletionWithUndoBarrier,
  applyWithUndoStopBarrier,
  computeAdaptiveDebounceMs,
  extractNextLineSlice,
  extractNextWordSlice,
  shouldYieldTabToNativeEditor,
  toHybridDisposer,
  type CodeEditorDocumentSnapshot,
  type CodeEditorPositionLike,
  type CodeEditorProviderService,
  type CustomEditorOpenerRegistration,
  type EditorOpenerProviderService,
  type InlineCompletionContextPayload,
  type InlineCompletionHandlerRegistration,
  type InlineCompletionItemResult,
  type InlineEditActionRegistration,
  type ModelCatalogProviderService,
  type RuntimeModelCatalogSource,
  type UsageProberRegistration,
  type UsageProviderService,
} from './hostProviderCompletionHelpers';

export * from './hostProviderCompletionHelpers';

export const runtimeModelCatalogRegistry =
  new Registry<RuntimeModelCatalogSource>();
export const runtimeUsageProberRegistry =
  new Registry<UsageProberRegistration>();
export const runtimeEditorOpenerRegistry =
  new Registry<CustomEditorOpenerRegistration>();
export const runtimeInlineCompletionRegistry =
  new Registry<InlineCompletionHandlerRegistration>();
export const runtimeInlineEditActionRegistry =
  new Registry<InlineEditActionRegistration>();

function mergeCatalogWithRuntimeSources(
  agentId: string,
  baseView: ProviderCatalogListView
): ProviderCatalogListView {
  const runtimeSources = runtimeModelCatalogRegistry
    .getAll()
    .filter((src) => src.agents.length === 0 || src.agents.includes(agentId));
  if (runtimeSources.length === 0) {
    return baseView;
  }

  const existingTemplateKeys = new Set(
    baseView.templates.map(
      (tpl) => `${tpl.plugin_id}:${tpl.contribution_id}:${tpl.id}`
    )
  );
  const mergedTemplates = [...baseView.templates];
  const mergedSources: ProviderCatalogSourceView[] = [...baseView.sources];

  for (const src of runtimeSources) {
    let addedCount = 0;
    for (const tpl of src.templates) {
      if (tpl.agent_id && tpl.agent_id !== agentId) continue;
      const key = `${src.pluginId}:${src.id}:${tpl.id}`;
      if (existingTemplateKeys.has(key)) continue;
      existingTemplateKeys.add(key);
      mergedTemplates.push({
        ...tpl,
        plugin_id: src.pluginId,
        plugin_label: src.pluginLabel,
        contribution_id: src.id,
        agent_id: tpl.agent_id || agentId,
      });
      addedCount += 1;
    }
    if (
      !mergedSources.some(
        (existing) =>
          existing.plugin_id === src.pluginId &&
          existing.contribution_id === src.id
      )
    ) {
      mergedSources.push({
        plugin_id: src.pluginId,
        contribution_id: src.id,
        label: src.label,
        template_count: addedCount,
      });
    }
  }

  return {
    agent_id: baseView.agent_id || agentId,
    generation: baseView.generation,
    templates: mergedTemplates,
    sources: mergedSources,
  };
}

export const defaultModelCatalogProviderService: ModelCatalogProviderService = {
  async listCatalog(agentId, fallbackFetcher) {
    const fetcher =
      fallbackFetcher ??
      (async (id: string): Promise<ProviderCatalogListView> => {
        try {
          const api = createPluginControlApi(configuredBackendTransport);
          return (await api.providerCatalogList(id)) as ProviderCatalogListView;
        } catch {
          return {
            agent_id: id,
            generation: 0,
            templates: [],
            sources: [],
          };
        }
      });
    const baseView: ProviderCatalogListView = await fetcher(agentId);
    const merged = mergeCatalogWithRuntimeSources(agentId, {
      agent_id:
        typeof baseView?.agent_id === 'string' ? baseView.agent_id : agentId,
      generation:
        typeof baseView?.generation === 'number' ? baseView.generation : 0,
      templates: Array.isArray(baseView?.templates) ? baseView.templates : [],
      sources: Array.isArray(baseView?.sources) ? baseView.sources : [],
    });
    return serviceContainer.runWaterfall(
      'provider.model.catalog:resolve',
      merged,
      async (val) => val
    );
  },

  registerCatalogSource(source) {
    return runtimeModelCatalogRegistry.register(
      `${source.pluginId}:${source.id}`,
      source
    );
  },

  listCatalogSources(agentId) {
    const all = runtimeModelCatalogRegistry.getAll();
    if (!agentId) return all;
    return all.filter(
      (src) => src.agents.length === 0 || src.agents.includes(agentId)
    );
  },

  hasRuntimeSources(agentId) {
    return this.listCatalogSources(agentId).length > 0;
  },
};

export const defaultUsageProviderService: UsageProviderService = {
  async probeAgentUsage(agentId, fallbackFetcher) {
    const probers = this.listUsageProbers(String(agentId));
    let current: PlanUsageResult | null = null;
    const fetcher =
      fallbackFetcher ??
      ((id: AgentId) =>
        backendCall<PlanUsageResult>('agent_plan_usage', { agentId: id }));

    try {
      current = await fetcher(agentId as AgentId);
    } catch (err) {
      if (probers.length === 0) {
        throw err;
      }
    }

    for (const prober of probers) {
      try {
        const next = await prober.probe({ agentId, current });
        if (next) {
          current = next;
        }
      } catch (err) {
        console.warn(
          `[UsageProviderService] Prober "${prober.id}" failed:`,
          err
        );
      }
    }

    const baseResult: PlanUsageResult =
      current ??
      ({
        status: 'unavailable',
        reason: 'No usage prober returned data',
      } as unknown as PlanUsageResult);

    return serviceContainer.runWaterfall(
      'provider.usage:resolve',
      baseResult,
      async (val) => val
    );
  },

  registerUsageProber(prober) {
    return runtimeUsageProberRegistry.register(prober.id, prober);
  },

  listUsageProbers(agentId) {
    const all = runtimeUsageProberRegistry.getAll();
    if (!agentId) return all;
    return all.filter(
      (p) => !p.agents || p.agents.length === 0 || p.agents.includes(agentId)
    );
  },
};

export const defaultEditorOpenerProviderService: EditorOpenerProviderService = {
  async openAttemptInEditor(attemptId, options) {
    const editorType = options?.editorType ?? null;
    const filePath = options?.filePath ?? null;

    if (editorType) {
      const custom = runtimeEditorOpenerRegistry.get(String(editorType));
      if (custom?.openAttempt) {
        const res = await custom.openAttempt({
          attemptId,
          editorType,
          filePath,
        });
        return res ?? {};
      }
    }

    const initialAttemptPayload: {
      attemptId: string;
      editorType: EditorType | string | null;
      filePath: string | null;
      handled?: boolean;
      url?: string;
    } = {
      attemptId,
      editorType,
      filePath,
    };
    const intercepted = await serviceContainer.runWaterfall(
      'provider.editor.opener:openAttempt',
      initialAttemptPayload,
      async (val) => val
    );
    if (intercepted?.handled) {
      return { url: intercepted.url };
    }

    const response = await attemptsApi.openEditor(attemptId, {
      editor_type: (editorType as EditorType | null) ?? null,
      file_path: filePath,
    });
    return { url: response.url ?? undefined };
  },

  async openProjectInEditor(projectId, options) {
    const editorType = options?.editorType ?? null;
    const filePath = options?.filePath ?? null;

    if (editorType) {
      const custom = runtimeEditorOpenerRegistry.get(String(editorType));
      if (custom?.openProject) {
        const res = await custom.openProject({
          projectId,
          editorType,
          filePath,
        });
        return res ?? {};
      }
    }

    const initialProjectPayload: {
      projectId: string;
      editorType: EditorType | string | null;
      filePath: string | null;
      handled?: boolean;
      url?: string;
    } = {
      projectId,
      editorType,
      filePath,
    };
    const intercepted = await serviceContainer.runWaterfall(
      'provider.editor.opener:openProject',
      initialProjectPayload,
      async (val) => val
    );
    if (intercepted?.handled) {
      return { url: intercepted.url };
    }

    const response = await projectsApi.openEditor(projectId, {
      editor_type: (editorType as EditorType | null) ?? null,
      file_path: filePath,
    });
    return { url: response.url ?? undefined };
  },

  async checkAvailability(editorType) {
    const custom = runtimeEditorOpenerRegistry.get(String(editorType));
    if (custom?.isAvailable) {
      return Boolean(await custom.isAvailable());
    }
    const result = await configApi.checkEditorAvailability(
      editorType as EditorType
    );
    return Boolean(result.available);
  },

  registerEditorOpener(opener) {
    return runtimeEditorOpenerRegistry.register(opener.id, opener);
  },

  listEditorOpeners() {
    return runtimeEditorOpenerRegistry.getAll();
  },
};


interface MountedEditorRecord {
  readonly id: string;
  readonly editor: unknown;
  filePath: string;
  displayPath: string | null;
  languageId: string;
  lastAccessedAt: number;
  readonly actionDisposers: Map<string, () => void>;
}

let hostMonacoInstance: unknown = null;
let mountedEditorSeq = 0;
let inlineProviderSeq = 0;
const mountedEditors = new Map<string, MountedEditorRecord>();
let activeEditorId: string | null = null;
const activeEditorListeners = new Set<(editor: unknown) => void>();
const monacoProviderDisposers = new Map<string, () => void>();

function extractSnapshotFromRecord(
  record: MountedEditorRecord,
  isActive: boolean
): CodeEditorDocumentSnapshot {
  const editorLike = record.editor as {
    getValue?: () => string;
    getModel?: () => {
      getValue?: () => string;
      getLanguageId?: () => string;
      getVersionId?: () => number;
      uri?: { fsPath?: string; path?: string; toString?: () => string };
    } | null;
  } | null;

  const model =
    typeof editorLike?.getModel === 'function' ? editorLike.getModel() : null;
  const content =
    (typeof model?.getValue === 'function'
      ? model.getValue()
      : typeof editorLike?.getValue === 'function'
        ? editorLike.getValue()
        : '') ?? '';
  const detectedLang =
    (typeof model?.getLanguageId === 'function'
      ? model.getLanguageId()
      : null) ||
    record.languageId ||
    'plaintext';
  const detectedPath =
    record.filePath ||
    model?.uri?.fsPath ||
    model?.uri?.path ||
    model?.uri?.toString?.() ||
    'untitled';
  const versionId =
    typeof model?.getVersionId === 'function' ? model.getVersionId() : 1;

  return {
    filePath: detectedPath,
    displayPath: record.displayPath ?? detectedPath,
    languageId: detectedLang,
    content,
    versionId,
    isActive,
    lastAccessedAt: record.lastAccessedAt,
  };
}

function buildContextPayloadFromMonaco(
  model: unknown,
  position: unknown,
  completionContext: unknown,
  token: unknown
): InlineCompletionContextPayload {
  const modelLike = model as {
    getValue?: () => string;
    getOffsetAt?: (pos: CodeEditorPositionLike) => number;
    getLineContent?: (lineNumber: number) => string;
    getLanguageId?: () => string;
    uri?: { fsPath?: string; path?: string; toString?: () => string };
    filePath?: string;
    languageId?: string;
  } | null;

  const posLike = (position as Partial<CodeEditorPositionLike> | null) ?? {};
  const lineNumber = Math.max(1, Number(posLike.lineNumber ?? 1));
  const column = Math.max(1, Number(posLike.column ?? 1));

  const fullText =
    (typeof modelLike?.getValue === 'function' ? modelLike.getValue() : '') ??
    '';
  let prefix = '';
  let suffix = '';
  if (typeof modelLike?.getOffsetAt === 'function') {
    const offset = modelLike.getOffsetAt({ lineNumber, column });
    prefix = fullText.slice(0, offset);
    suffix = fullText.slice(offset);
  } else {
    const lines = fullText.split('\n');
    const beforeLines = lines.slice(0, Math.max(0, lineNumber - 1));
    const currentLine = lines[lineNumber - 1] ?? '';
    const afterLines = lines.slice(lineNumber);
    prefix = [
      ...beforeLines,
      currentLine.slice(0, Math.max(0, column - 1)),
    ].join('\n');
    suffix = [currentLine.slice(Math.max(0, column - 1)), ...afterLines].join(
      '\n'
    );
  }

  const linePrefix = prefix.split('\n').pop() ?? '';
  const lineSuffix = suffix.split('\n')[0] ?? '';

  const activeRecord = activeEditorId
    ? mountedEditors.get(activeEditorId)
    : undefined;
  const filePath =
    activeRecord?.filePath ||
    modelLike?.filePath ||
    modelLike?.uri?.fsPath ||
    modelLike?.uri?.path ||
    modelLike?.uri?.toString?.() ||
    'untitled';
  const languageId =
    (typeof modelLike?.getLanguageId === 'function'
      ? modelLike.getLanguageId()
      : null) ||
    modelLike?.languageId ||
    activeRecord?.languageId ||
    'typescript';

  const abortController = new AbortController();
  const tokenLike = token as {
    isCancellationRequested?: boolean;
    aborted?: boolean;
    onCancellationRequested?: (cb: () => void) => void;
    addEventListener?: (
      type: string,
      cb: () => void,
      opts?: { once?: boolean }
    ) => void;
  } | null;

  if (tokenLike?.isCancellationRequested || tokenLike?.aborted) {
    abortController.abort();
  } else if (typeof tokenLike?.onCancellationRequested === 'function') {
    tokenLike.onCancellationRequested(() => abortController.abort());
  } else if (typeof tokenLike?.addEventListener === 'function') {
    tokenLike.addEventListener('abort', () => abortController.abort(), {
      once: true,
    });
  }

  const ctxLike = completionContext as {
    triggerKind?: number | string;
    manual?: boolean;
  } | null;
  const isPendingManual = Date.now() < pendingManualInlineTriggerUntil;
  if (isPendingManual) {
    pendingManualInlineTriggerUntil = 0;
  }
  const manual =
    isPendingManual ||
    Boolean(ctxLike?.manual) ||
    ctxLike?.triggerKind === 1 ||
    ctxLike?.triggerKind === 'explicit';

  return {
    filePath,
    languageId,
    prefix,
    suffix,
    linePrefix,
    lineSuffix,
    position: { lineNumber, column },
    triggerKind: manual ? 'explicit' : 'automatic',
    manual,
    signal: abortController.signal,
    openDocuments: defaultCodeEditorProviderService.getOpenDocumentsSnapshot({
      excludeActive: true,
      maxDocuments: 5,
    }),
  };
}

let pendingManualInlineTriggerUntil = 0;

function attachInlineCompletionToMonaco(
  id: string,
  registration: InlineCompletionHandlerRegistration
): void {
  const existingDispose = monacoProviderDisposers.get(id);
  existingDispose?.();
  monacoProviderDisposers.delete(id);

  const monacoLike = hostMonacoInstance as {
    languages?: {
      registerInlineCompletionsProvider?: (
        selector: unknown,
        provider: {
          provideInlineCompletions: (
            model: unknown,
            position: unknown,
            context: unknown,
            token: unknown
          ) => Promise<{ items: InlineCompletionItemResult[] }>;
          freeInlineCompletions: (completions: unknown) => void;
          disposeInlineCompletions: (completions: unknown) => void;
          handleItemDidShow?: (
            completions: unknown,
            item: unknown,
            updatedInsertText: string
          ) => void;
        }
      ) => { dispose?: () => void } | (() => void);
    };
  } | null;

  const registerFn = monacoLike?.languages?.registerInlineCompletionsProvider;
  if (typeof registerFn !== 'function') {
    return;
  }

  const selector =
    !registration.languages || registration.languages === '*'
      ? '*'
      : registration.languages;

  const disposable = registerFn(selector, {
    async provideInlineCompletions(model, position, completionContext, token) {
      const payload = buildContextPayloadFromMonaco(
        model,
        position,
        completionContext,
        token
      );
      const result = await registration.provideInlineCompletions(payload, {
        model,
        position,
        completionContext,
        token,
      });
      if (!result) {
        return { items: [] };
      }
      const items = Array.isArray(result)
        ? result
        : Array.isArray(result.items)
          ? result.items
          : [];
      return { items };
    },
    freeInlineCompletions(completions) {
      registration.freeInlineCompletions?.(completions);
    },
    disposeInlineCompletions(completions) {
      registration.freeInlineCompletions?.(completions);
    },
    handleItemDidShow(completions, item, updatedInsertText) {
      registration.handleItemDidShow?.(completions, item, updatedInsertText);
    },
  });

  const disposeMonaco = () => {
    if (typeof disposable === 'function') {
      disposable();
    } else if (disposable && typeof disposable.dispose === 'function') {
      disposable.dispose();
    }
  };
  monacoProviderDisposers.set(id, disposeMonaco);
}

function attachActionToEditorRecord(
  record: MountedEditorRecord,
  action: InlineEditActionRegistration
): void {
  const prevDispose = record.actionDisposers.get(action.id);
  prevDispose?.();
  record.actionDisposers.delete(action.id);

  const editorLike = record.editor as {
    addAction?: (descriptor: {
      id: string;
      label: string;
      keybindings?: number[];
      precondition?: string;
      contextMenuGroupId?: string;
      contextMenuOrder?: number;
      run: (ed: unknown, ...args: unknown[]) => void | Promise<void>;
    }) => { dispose?: () => void } | (() => void) | void;
  } | null;

  if (typeof editorLike?.addAction !== 'function') {
    return;
  }

  const disposable = editorLike.addAction({
    id: action.id,
    label: action.label,
    keybindings: action.keybindings ? [...action.keybindings] : undefined,
    precondition: action.precondition,
    contextMenuGroupId: action.contextMenuGroupId,
    contextMenuOrder: action.contextMenuOrder,
    run: (ed, ...args) => action.run(ed ?? record.editor, ...args),
  });

  record.actionDisposers.set(action.id, () => {
    if (typeof disposable === 'function') {
      disposable();
    } else if (disposable && typeof disposable.dispose === 'function') {
      disposable.dispose();
    }
  });
}

function notifyActiveEditorChanged(): void {
  const current = defaultCodeEditorProviderService.getActiveEditor();
  for (const listener of activeEditorListeners) {
    try {
      listener(current);
    } catch (err) {
      console.warn('[CodeEditorProviderService] Listener error:', err);
    }
  }
}

export const defaultCodeEditorProviderService: CodeEditorProviderService = {
  setMonacoInstance(monaco) {
    hostMonacoInstance = monaco;
    for (const id of runtimeInlineCompletionRegistry.getIds()) {
      const reg = runtimeInlineCompletionRegistry.get(id);
      if (reg) {
        attachInlineCompletionToMonaco(id, reg);
      }
    }
    if (activeEditorId) {
      notifyActiveEditorChanged();
    }
  },

  getMonacoInstance() {
    return hostMonacoInstance;
  },

  registerEditorInstance(editor, metadata) {
    mountedEditorSeq += 1;
    const id = `editor-${mountedEditorSeq}`;
    const record: MountedEditorRecord = {
      id,
      editor,
      filePath: metadata?.filePath || 'untitled',
      displayPath: metadata?.displayPath ?? metadata?.filePath ?? null,
      languageId: metadata?.languageId || 'plaintext',
      lastAccessedAt: Date.now(),
      actionDisposers: new Map(),
    };

    mountedEditors.set(id, record);
    activeEditorId = id;

    for (const action of runtimeInlineEditActionRegistry.getAll()) {
      attachActionToEditorRecord(record, action);
    }

    const editorLike = editor as {
      onDidFocusEditorText?: (cb: () => void) => { dispose?: () => void };
      onDidFocusEditorWidget?: (cb: () => void) => { dispose?: () => void };
    } | null;

    const focusDisposers: Array<() => void> = [];
    const handleFocus = () => {
      record.lastAccessedAt = Date.now();
      if (activeEditorId !== id) {
        activeEditorId = id;
        notifyActiveEditorChanged();
      }
    };

    if (typeof editorLike?.onDidFocusEditorText === 'function') {
      const sub = editorLike.onDidFocusEditorText(handleFocus);
      if (sub && typeof sub.dispose === 'function') {
        focusDisposers.push(() => sub.dispose?.());
      }
    }
    if (typeof editorLike?.onDidFocusEditorWidget === 'function') {
      const sub = editorLike.onDidFocusEditorWidget(handleFocus);
      if (sub && typeof sub.dispose === 'function') {
        focusDisposers.push(() => sub.dispose?.());
      }
    }

    notifyActiveEditorChanged();

    return toHybridDisposer(() => {
      for (const disposeFocus of focusDisposers) {
        disposeFocus();
      }
      for (const disposeAction of record.actionDisposers.values()) {
        disposeAction();
      }
      record.actionDisposers.clear();
      mountedEditors.delete(id);

      if (activeEditorId === id) {
        let nextActiveId: string | null = null;
        let latestAccess = -1;
        for (const [candidateId, candidate] of mountedEditors.entries()) {
          if (candidate.lastAccessedAt >= latestAccess) {
            latestAccess = candidate.lastAccessedAt;
            nextActiveId = candidateId;
          }
        }
        activeEditorId = nextActiveId;
        notifyActiveEditorChanged();
      }
    });
  },

  getActiveEditor() {
    if (!activeEditorId) return null;
    return mountedEditors.get(activeEditorId)?.editor ?? null;
  },

  getActiveDocument() {
    if (!activeEditorId) return null;
    const record = mountedEditors.get(activeEditorId);
    if (!record) return null;
    return extractSnapshotFromRecord(record, true);
  },

  getOpenDocumentsSnapshot(options) {
    const excludeActive = Boolean(options?.excludeActive);
    const maxDocuments = options?.maxDocuments ?? 10;
    const snapshots: CodeEditorDocumentSnapshot[] = [];

    for (const [id, record] of mountedEditors.entries()) {
      const isActive = id === activeEditorId;
      if (excludeActive && isActive) continue;
      snapshots.push(extractSnapshotFromRecord(record, isActive));
    }

    snapshots.sort((a, b) => {
      if (a.isActive !== b.isActive) return a.isActive ? -1 : 1;
      return b.lastAccessedAt - a.lastAccessedAt;
    });

    return snapshots.slice(0, Math.max(0, maxDocuments));
  },

  async getOpenDocuments(options) {
    return this.getOpenDocumentsSnapshot(options);
  },

  onDidChangeActiveEditor(listener) {
    activeEditorListeners.add(listener);
    return toHybridDisposer(() => {
      activeEditorListeners.delete(listener);
    });
  },

  onDidActiveEditorChange(listener) {
    return this.onDidChangeActiveEditor(listener);
  },

  registerInlineCompletionHandler(registration) {
    const id =
      registration.id ||
      `${registration.pluginId || 'plugin'}:inline-completion:${++inlineProviderSeq}`;
    const normalized: InlineCompletionHandlerRegistration = {
      ...registration,
      id,
    };
    const unregister = runtimeInlineCompletionRegistry.register(id, normalized);
    attachInlineCompletionToMonaco(id, normalized);

    return toHybridDisposer(() => {
      unregister();
      const disposeMonaco = monacoProviderDisposers.get(id);
      disposeMonaco?.();
      monacoProviderDisposers.delete(id);
    });
  },

  registerInlineCompletionProvider(selectorOrRegistration, provider) {
    if (
      selectorOrRegistration &&
      typeof selectorOrRegistration === 'object' &&
      !Array.isArray(selectorOrRegistration) &&
      'provideInlineCompletions' in selectorOrRegistration
    ) {
      return this.registerInlineCompletionHandler(selectorOrRegistration);
    }

    if (!provider || typeof provider.provideInlineCompletions !== 'function') {
      return toHybridDisposer(() => {});
    }

    const languages: readonly string[] | '*' =
      selectorOrRegistration === '*' || !selectorOrRegistration
        ? '*'
        : Array.isArray(selectorOrRegistration)
          ? selectorOrRegistration
          : [String(selectorOrRegistration)];

    const handlerId = `monaco-inline-provider-${++inlineProviderSeq}`;
    return this.registerInlineCompletionHandler({
      id: handlerId,
      languages,
      provideInlineCompletions: async (context, rawMonacoArgs) => {
        if (rawMonacoArgs) {
          const completionCtx =
            context.manual &&
            rawMonacoArgs.completionContext &&
            typeof rawMonacoArgs.completionContext === 'object'
              ? {
                  ...(rawMonacoArgs.completionContext as Record<
                    string,
                    unknown
                  >),
                  manual: true,
                }
              : rawMonacoArgs.completionContext;
          return provider.provideInlineCompletions(
            rawMonacoArgs.model,
            rawMonacoArgs.position,
            completionCtx,
            rawMonacoArgs.token
          );
        }
        return provider.provideInlineCompletions(
          context,
          context.position,
          {
            triggerKind: context.manual ? 1 : 0,
            manual: context.manual,
          },
          context.signal
        );
      },
      freeInlineCompletions: (completions) => {
        provider.freeInlineCompletions?.(completions);
        provider.disposeInlineCompletions?.(completions);
      },
      handleItemDidShow: (completions, item, updatedInsertText) => {
        provider.handleItemDidShow?.(completions, item, updatedInsertText);
      },
    });
  },

  registerInlineCompletionsProvider(selectorOrRegistration, provider) {
    return this.registerInlineCompletionProvider(
      selectorOrRegistration,
      provider
    );
  },

  listInlineCompletionHandlers(languageId) {
    const all = runtimeInlineCompletionRegistry.getAll();
    if (!languageId) return all;
    return all.filter(
      (item) =>
        !item.languages ||
        item.languages === '*' ||
        item.languages.includes('*') ||
        item.languages.includes(languageId)
    );
  },

  registerInlineEditAction(action) {
    const unregister = runtimeInlineEditActionRegistry.register(
      action.id,
      action
    );
    for (const record of mountedEditors.values()) {
      attachActionToEditorRecord(record, action);
    }
    return toHybridDisposer(() => {
      unregister();
      for (const record of mountedEditors.values()) {
        const disposeAction = record.actionDisposers.get(action.id);
        disposeAction?.();
        record.actionDisposers.delete(action.id);
      }
    });
  },

  registerEditorAction(action) {
    return this.registerInlineEditAction(action);
  },

  listInlineEditActions() {
    return runtimeInlineEditActionRegistry.getAll();
  },

  async triggerInlineCompletion(editor) {
    const targetEditor = editor ?? this.getActiveEditor();
    const editorLike = targetEditor as {
      trigger?: (source: string, handlerId: string, payload?: unknown) => void;
      getContribution?: (id: string) => {
        model?: {
          get?: () => {
            stop?: (reason?: string) => void;
          } | null;
        };
      } | null;
    } | null;
    if (typeof editorLike?.trigger === 'function') {
      pendingManualInlineTriggerUntil = Date.now() + 1500;
      try {
        const controller =
          typeof editorLike.getContribution === 'function'
            ? editorLike.getContribution(
                'editor.contrib.inlineCompletionsController'
              )
            : null;
        controller?.model?.get?.()?.stop?.();
      } catch {
        // ignore
      }
      editorLike.trigger(
        'dimo.code-editor',
        'editor.action.inlineSuggest.trigger',
        {}
      );
    }
  },

  computeAdaptiveDebounceMs(prefix, manual) {
    return computeAdaptiveDebounceMs(prefix, manual);
  },

  applyWithUndoStopBarrier(editor, callback) {
    return applyWithUndoStopBarrier(editor, callback);
  },

  acceptInlineCompletion(editor, insertText, range) {
    return acceptInlineCompletionWithUndoBarrier(editor, insertText, range);
  },

  acceptNextCompletionWord(editor, remainingText, range) {
    const slice = extractNextWordSlice(remainingText);
    if (slice.acceptedText) {
      acceptInlineCompletionWithUndoBarrier(editor, slice.acceptedText, range);
    }
    return slice;
  },

  acceptNextCompletionLine(editor, remainingText, range) {
    const slice = extractNextLineSlice(remainingText);
    if (slice.acceptedText) {
      acceptInlineCompletionWithUndoBarrier(editor, slice.acceptedText, range);
    }
    return slice;
  },

  shouldYieldTabToNativeEditor(editor, context) {
    return shouldYieldTabToNativeEditor(editor, context);
  },
};

interface BuiltinHostProviderBinding {
  readonly serviceKey: string;
  readonly pluginId: string;
  readonly implementation: unknown;
}

const BUILTIN_HOST_PROVIDER_BINDINGS: readonly BuiltinHostProviderBinding[] = [
  {
    serviceKey: 'dimo.model-catalog',
    pluginId: 'dimo.core.llm-providers',
    implementation: defaultModelCatalogProviderService,
  },
  {
    serviceKey: 'provider.model.catalog',
    pluginId: 'dimo.core.llm-providers',
    implementation: defaultModelCatalogProviderService,
  },
  {
    serviceKey: 'dimo.provider.model-catalog',
    pluginId: 'dimo.core.llm-providers',
    implementation: defaultModelCatalogProviderService,
  },
  {
    serviceKey: 'dimo.usage',
    pluginId: 'dimo.core.credentials',
    implementation: defaultUsageProviderService,
  },
  {
    serviceKey: 'provider.usage',
    pluginId: 'dimo.core.credentials',
    implementation: defaultUsageProviderService,
  },
  {
    serviceKey: 'dimo.provider.usage',
    pluginId: 'dimo.core.credentials',
    implementation: defaultUsageProviderService,
  },
  {
    serviceKey: 'dimo.editor',
    pluginId: 'dimo.core.filesystem',
    implementation: defaultEditorOpenerProviderService,
  },
  {
    serviceKey: 'provider.editor.opener',
    pluginId: 'dimo.core.filesystem',
    implementation: defaultEditorOpenerProviderService,
  },
  {
    serviceKey: 'dimo.provider.editor-opener',
    pluginId: 'dimo.core.filesystem',
    implementation: defaultEditorOpenerProviderService,
  },
  {
    serviceKey: 'dimo.code-editor',
    pluginId: 'dimo.core.filesystem',
    implementation: defaultCodeEditorProviderService,
  },
  {
    serviceKey: 'provider.editor.monaco',
    pluginId: 'dimo.core.filesystem',
    implementation: defaultCodeEditorProviderService,
  },
  {
    serviceKey: 'dimo.provider.code-editor',
    pluginId: 'dimo.core.filesystem',
    implementation: defaultCodeEditorProviderService,
  },
];

let builtinsRegistered = false;
let disposeBuiltins: Array<() => void> = [];

export interface RegisterBuiltinHostProviderServicesOptions {
  readonly ctx?: DimoPluginContext;
  readonly serviceKeys?: readonly string[];
  readonly pluginId?: string;
}

export function registerBuiltinHostProviderServices(
  options?: RegisterBuiltinHostProviderServicesOptions
): Disposer {
  builtinsRegistered = true;
  const allowedKeys = options?.serviceKeys
    ? new Set(options.serviceKeys)
    : null;
  const filterPluginId = options?.ctx?.pluginId ?? options?.pluginId;
  const targetBindings = allowedKeys
    ? BUILTIN_HOST_PROVIDER_BINDINGS.filter((b) =>
        allowedKeys.has(b.serviceKey)
      )
    : filterPluginId
      ? BUILTIN_HOST_PROVIDER_BINDINGS.filter(
          (b) => b.pluginId === filterPluginId
        )
      : BUILTIN_HOST_PROVIDER_BINDINGS;

  const disposers: Disposer[] = [];
  for (const binding of targetBindings) {
    if (options?.ctx) {
      disposers.push(
        options.ctx.services.provide(binding.serviceKey, binding.implementation)
      );
    } else if (!serviceContainer.has(binding.serviceKey)) {
      const dispose = serviceContainer.provide(
        binding.serviceKey,
        binding.implementation,
        binding.pluginId
      );
      disposers.push(dispose);
      disposeBuiltins.push(dispose);
    }
  }

  const cleanup: Disposer = () => {
    for (let i = disposers.length - 1; i >= 0; i -= 1) {
      disposers[i]?.();
    }
  };

  if (options?.ctx) {
    options.ctx.effect(() => cleanup);
  }

  return cleanup;
}

export function ensureHostProviderServicesRegistered(): Disposer {
  return registerBuiltinHostProviderServices();
}

export function resetHostProviderServicesForTest(): void {
  for (const dispose of disposeBuiltins) {
    dispose();
  }
  disposeBuiltins = [];
  builtinsRegistered = false;
  for (const id of runtimeModelCatalogRegistry.getIds()) {
    runtimeModelCatalogRegistry.unregister(id);
  }
  for (const id of runtimeUsageProberRegistry.getIds()) {
    runtimeUsageProberRegistry.unregister(id);
  }
  for (const id of runtimeEditorOpenerRegistry.getIds()) {
    runtimeEditorOpenerRegistry.unregister(id);
  }
  for (const id of runtimeInlineCompletionRegistry.getIds()) {
    runtimeInlineCompletionRegistry.unregister(id);
  }
  for (const id of runtimeInlineEditActionRegistry.getIds()) {
    runtimeInlineEditActionRegistry.unregister(id);
  }
  for (const disposeMonaco of monacoProviderDisposers.values()) {
    disposeMonaco();
  }
  monacoProviderDisposers.clear();
  for (const record of mountedEditors.values()) {
    for (const disposeAction of record.actionDisposers.values()) {
      disposeAction();
    }
    record.actionDisposers.clear();
  }
  mountedEditors.clear();
  activeEditorId = null;
  activeEditorListeners.clear();
  hostMonacoInstance = null;
  ensureHostProviderServicesRegistered();
}

export function getModelCatalogService(): ModelCatalogProviderService {
  if (!builtinsRegistered) {
    ensureHostProviderServicesRegistered();
  }
  return (
    serviceContainer.get<ModelCatalogProviderService>('dimo.model-catalog') ??
    serviceContainer.get<ModelCatalogProviderService>(
      'provider.model.catalog'
    ) ??
    serviceContainer.get<ModelCatalogProviderService>(
      'dimo.provider.model-catalog'
    ) ??
    defaultModelCatalogProviderService
  );
}

export function getUsageProviderService(): UsageProviderService {
  if (!builtinsRegistered) {
    ensureHostProviderServicesRegistered();
  }
  return (
    serviceContainer.get<UsageProviderService>('dimo.usage') ??
    serviceContainer.get<UsageProviderService>('provider.usage') ??
    serviceContainer.get<UsageProviderService>('dimo.provider.usage') ??
    defaultUsageProviderService
  );
}

export function getEditorOpenerService(): EditorOpenerProviderService {
  if (!builtinsRegistered) {
    ensureHostProviderServicesRegistered();
  }
  return (
    serviceContainer.get<EditorOpenerProviderService>('dimo.editor') ??
    serviceContainer.get<EditorOpenerProviderService>(
      'provider.editor.opener'
    ) ??
    serviceContainer.get<EditorOpenerProviderService>(
      'dimo.provider.editor-opener'
    ) ??
    defaultEditorOpenerProviderService
  );
}

export function getCodeEditorService(): CodeEditorProviderService {
  if (!builtinsRegistered) {
    ensureHostProviderServicesRegistered();
  }
  return (
    serviceContainer.get<CodeEditorProviderService>('dimo.code-editor') ??
    serviceContainer.get<CodeEditorProviderService>('provider.editor.monaco') ??
    serviceContainer.get<CodeEditorProviderService>(
      'dimo.provider.code-editor'
    ) ??
    defaultCodeEditorProviderService
  );
}

