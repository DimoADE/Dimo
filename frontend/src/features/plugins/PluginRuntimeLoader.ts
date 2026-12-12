import {
  evaluateSingleFileEsmModule,
  hasPluginModuleExports,
  rewriteSharedBareImports,
} from './pluginEsmEvaluator';
import {
  createPluginContext,
  type HostCallTransport,
  type PluginComponent,
  serviceContainer,
  setDefaultHostCallTransport,
  setDefaultWorkerInvokeTransport,
  type ThemeDefinition,
} from '@dimoai/plugin-sdk';
import { createElement } from 'react';

import {
  clearPluginCrashState,
  recordPluginCrash,
  setPluginQuarantineHandler,
} from '@/components/plugins/PluginBoundary';
import {
  PluginSchemaSettingsForm,
  type PluginSettingsJsonSchema,
} from '@/components/plugins/PluginSchemaSettingsForm';
import { toast } from '@/components/ui/toast';
import { createPluginControlApi } from '@/lib/api/plugins';
import { configuredBackendTransport } from '@/lib/backendTransport';
import {
  hasActiveComposerDraftTarget,
  insertIntoActiveComposer,
} from '@/lib/composerDraftTargets';
import {
  activatePluginModuleSync,
  deactivatePluginModule,
} from '@/lib/pluginFederation';

import { loadEsmUrlModule } from './esmUrlLoader';

/**
 * `conversation.draft.insert` without a conversationId targets "the composer
 * the user is working in", which only the frontend knows. Handle it here so
 * the plugin receives the real `inserted` result instead of a blind receipt.
 */
export function handleLocalComposerDraftCall(
  capability: string,
  operation: string,
  input: unknown
):
  | { conversationId: null; available: boolean }
  | { conversationId: null; inserted: boolean }
  | null {
  if (capability !== 'conversation') return null;
  const record =
    input && typeof input === 'object'
      ? (input as Record<string, unknown>)
      : {};
  const conversationId =
    typeof record.conversationId === 'string'
      ? record.conversationId.trim()
      : '';
  if (conversationId) return null;
  if (operation === 'draft.target') {
    return { conversationId: null, available: hasActiveComposerDraftTarget() };
  }
  if (operation !== 'draft.insert') return null;
  const token =
    record.token && typeof record.token === 'object'
      ? (record.token as Record<string, unknown>)
      : {};
  const directText =
    typeof record.text === 'string'
      ? record.text
      : typeof token.text === 'string'
        ? token.text
        : '';
  const inserted = insertIntoActiveComposer({
    label: typeof token.label === 'string' ? token.label : '',
    markdown: typeof token.markdown === 'string' ? token.markdown : '',
    ...(directText ? { text: directText } : {}),
  });
  return { conversationId: null, inserted };
}

const defaultPluginApi = createPluginControlApi(configuredBackendTransport);

const defaultHostTransport: HostCallTransport = async <T>(
  pluginId: string,
  capability: string,
  operation: string,
  input?: unknown
): Promise<T> => {
  const local = handleLocalComposerDraftCall(capability, operation, input);
  if (local) return local as T;
  return await defaultPluginApi.hostCall<T>(
    pluginId,
    capability,
    operation,
    input
  );
};

setDefaultHostCallTransport(defaultHostTransport);
setDefaultWorkerInvokeTransport(
  async <T>(pluginId: string, handler: string, input?: unknown): Promise<T> => {
    return (await defaultPluginApi.invokeContribution(
      pluginId,
      handler,
      input
    )) as T;
  }
);

setPluginQuarantineHandler((pluginId, error) => {
  unloadPluginRuntime(pluginId);
  const reason = error?.message || 'Quarantined after repeated crashes';
  try {
    toast.error(`Plugin "${pluginId}" quarantined: ${reason}`);
  } catch {
    // Ignore toast errors in headless test environments.
  }
  void defaultPluginApi.quarantine(pluginId, reason).catch(() => undefined);
});

export { evaluateSingleFileEsmModule, rewriteSharedBareImports };

export type PluginBundleKind = 'system' | 'official' | 'user';

export interface PluginRuntimeMetadata {
  readonly pluginId: string;
  readonly bundle: PluginBundleKind;
  readonly locked: boolean;
  readonly canUninstallInUi: boolean;
  readonly generation: number;
}

export interface DeclarativePluginSpec {
  id?: string;
  name?: string;
  version?: string;
  bundle?: PluginBundleKind;
  locked?: boolean;
  dependencies?: Array<{
    kind?: 'plugin' | 'runtime';
    id: string;
    publisher?: string;
    versionRange?: string;
    required?: boolean;
  }>;
  providers?: Array<{
    id: string;
    label: string;
    category?: string;
    baseUrl?: string;
    models?: string[];
    metadata?: Record<string, unknown>;
  }>;
  commands?: Array<{
    id: string;
    title: string;
    category?: string;
    icon?: string;
    shortcut?: string;
    handler?: () => void | Promise<void>;
  }>;
  toolbarItems?: Array<{
    id: string;
    label?: string;
    tooltip?: string;
    icon?: string;
    order?: number;
    component?: PluginComponent;
    onActivate?: () => void | Promise<void>;
  }>;
  statusBarItems?: Array<{
    id: string;
    label?: string;
    tooltip?: string;
    icon?: string;
    slot?: 'statusbar.items' | 'status.after-mcp' | string;
    order?: number;
    component?: PluginComponent;
    onActivate?: () => void | Promise<void>;
  }>;
  railSections?: Array<{
    id: string;
    label?: string;
    tooltip?: string;
    icon?: string;
    order?: number;
    panelId?: string;
    onActivate?: () => void | Promise<void>;
  }>;
  panels?: Array<{
    id: string;
    title: string;
    icon?: string;
    zone?: 'left' | 'editor' | 'bottom' | 'session';
    multiInstance?: boolean;
    order?: number;
    component?: PluginComponent;
  }>;
  tabs?: Array<{
    id: string;
    title: string;
    icon?: string;
    order?: number;
    component?: PluginComponent;
  }>;
  kanbanViews?: Array<{
    id: string;
    title: string;
    titleKey?: string;
    icon?: string;
    hidesBottomDock?: boolean;
    order?: number;
    component?: PluginComponent;
  }>;
  settingsPages?: Array<{
    id: string;
    title: string;
    description?: string;
    group?: string;
    icon?: string;
    order?: number;
    schema?: PluginSettingsJsonSchema | Record<string, unknown>;
    component?: PluginComponent;
  }>;
  settingsSections?: Array<{
    id: string;
    title: string;
    description?: string;
    category?: string;
    icon?: string;
    order?: number;
    schema?: PluginSettingsJsonSchema | Record<string, unknown>;
    component?: PluginComponent;
  }>;
  settingsSchema?: PluginSettingsJsonSchema | Record<string, unknown>;
  composerActions?: Array<{
    id: string;
    label?: string;
    title?: string;
    tooltip?: string;
    prompt?: string;
    icon?: string;
    order?: number;
    onActivate?: () => void | Promise<void>;
  }>;
  slashCommands?: Array<{
    id: string;
    name: string;
    title?: string;
    description: string;
    prompt?: string;
    argumentHint?: string;
    execute?: (args: string) => void | string | Promise<void | string>;
  }>;
  themes?: ThemeDefinition[];
  css?: string;
}

const activeStyleNodes = new Map<string, HTMLStyleElement>();
const activeBlobUrls = new Map<string, string>();
const activeDeclarativeDisposers = new Map<string, () => void>();
const activeDependencyWatchers = new Map<string, () => void>();
const activeMarkerDisposers = new Map<string, () => void>();
const activePluginIds = new Set<string>();
const activePluginMetadata = new Map<string, PluginRuntimeMetadata>();
const registeredProfileEntries = new Map<string, PluginProfileEntry>();
const loadGenerationByPluginId = new Map<string, number>();

function bumpPluginLoadGeneration(pluginId: string): number {
  const next = (loadGenerationByPluginId.get(pluginId) ?? 0) + 1;
  loadGenerationByPluginId.set(pluginId, next);
  return next;
}

function revokePluginBlobUrl(pluginId: string, expectedUrl?: string): void {
  const tracked = activeBlobUrls.get(pluginId);
  const target = expectedUrl ?? tracked;
  if (!target) return;
  if (tracked === target) activeBlobUrls.delete(pluginId);
  if (typeof URL !== 'undefined' && typeof URL.revokeObjectURL === 'function') {
    URL.revokeObjectURL(target);
  }
}

function resolvePluginMetadata(
  pluginId: string,
  source?: PluginRuntimeSource,
  options?: LoadPluginRuntimeOptions
): PluginRuntimeMetadata {
  const registered = registeredProfileEntries.get(pluginId);
  const spec = source?.spec;
  const bundle: PluginBundleKind =
    options?.bundle ?? spec?.bundle ?? registered?.bundle ?? 'user';
  const locked = Boolean(
    options?.locked ?? spec?.locked ?? registered?.locked ?? bundle === 'system'
  );
  return {
    pluginId,
    bundle,
    locked,
    canUninstallInUi: !locked,
    generation: options?.generation ?? 1,
  };
}

function providePluginActiveMarker(
  pluginId: string,
  metadata: PluginRuntimeMetadata
): () => void {
  activeMarkerDisposers.get(pluginId)?.();
  activePluginMetadata.set(pluginId, metadata);
  const dispose = serviceContainer.provide(
    `plugin.active:${pluginId}`,
    {
      pluginId,
      active: true,
      bundle: metadata.bundle,
      locked: metadata.locked,
      canUninstallInUi: metadata.canUninstallInUi,
      generation: metadata.generation,
    },
    pluginId
  );
  const cleanup = () => {
    dispose();
    if (activeMarkerDisposers.get(pluginId) === cleanup) {
      activeMarkerDisposers.delete(pluginId);
    }
    if (activePluginMetadata.get(pluginId) === metadata) {
      activePluginMetadata.delete(pluginId);
    }
  };
  activeMarkerDisposers.set(pluginId, cleanup);
  return cleanup;
}

function requiredPluginDependencyIds(spec?: DeclarativePluginSpec): string[] {
  if (!spec?.dependencies?.length) return [];
  return spec.dependencies
    .filter(
      (dep) =>
        (dep.kind ?? 'plugin') === 'plugin' &&
        dep.required !== false &&
        dep.id.trim().length > 0
    )
    .map((dep) => dep.id.trim());
}

export function injectPluginCss(pluginId: string, cssText: string): () => void {
  removePluginCss(pluginId);
  if (typeof document === 'undefined' || !cssText.trim()) {
    return () => undefined;
  }
  const style = document.createElement('style');
  style.setAttribute('data-dimo-plugin', pluginId);
  style.textContent = `@layer dimo-plugins {\n${cssText}\n}`;
  document.head.appendChild(style);
  activeStyleNodes.set(pluginId, style);
  return () => removePluginCss(pluginId);
}

export function removePluginCss(pluginId: string): void {
  const existing = activeStyleNodes.get(pluginId);
  if (existing) {
    existing.remove();
    activeStyleNodes.delete(pluginId);
  }
}

function createSchemaSettingsComponent(
  pluginId: string,
  schema: PluginSettingsJsonSchema | Record<string, unknown>,
  title?: string,
  description?: string,
  callHost?: HostCallTransport
): PluginComponent {
  return function DeclarativeSchemaSettingsView() {
    return createElement(PluginSchemaSettingsForm, {
      pluginId,
      schema,
      title,
      description,
      callHost,
    });
  };
}

export function applyDeclarativePlugin(
  pluginId: string,
  spec: DeclarativePluginSpec,
  options?: { callHost?: HostCallTransport; generation?: number }
): () => void {
  activeDeclarativeDisposers.get(pluginId)?.();
  const callHost = options?.callHost ?? defaultHostTransport;
  const ctx = createPluginContext({
    pluginId,
    generation: options?.generation,
    callHost,
  });

  if (spec.css) {
    injectPluginCss(pluginId, spec.css);
  }

  for (const provider of spec.providers ?? []) {
    ctx.registerProvider({
      id: provider.id,
      label: provider.label,
      category: provider.category,
      baseUrl: provider.baseUrl,
      models: provider.models,
      metadata: provider.metadata,
    });
  }

  for (const command of spec.commands ?? []) {
    ctx.ui.registerCommand({
      id: command.id,
      title: command.title,
      category: command.category,
      icon: command.icon,
      shortcut: command.shortcut,
      handler:
        command.handler ??
        (async () => {
          await defaultPluginApi.invokeContribution(pluginId, command.id);
        }),
    });
  }

  for (const item of spec.toolbarItems ?? []) {
    ctx.ui.registerToolbarItem({
      id: item.id,
      label: item.label,
      tooltip: item.tooltip,
      icon: item.icon,
      order: item.order,
      component: item.component,
      onActivate:
        item.onActivate ??
        (async () => {
          await defaultPluginApi.invokeContribution(pluginId, item.id);
        }),
    });
  }

  for (const item of spec.statusBarItems ?? []) {
    ctx.ui.registerStatusBarItem({
      id: item.id,
      label: item.label,
      tooltip: item.tooltip,
      icon: item.icon,
      slot: item.slot,
      order: item.order,
      component: item.component,
      onActivate:
        item.onActivate ??
        (async () => {
          await defaultPluginApi.invokeContribution(pluginId, item.id);
        }),
    });
  }

  for (const rail of spec.railSections ?? []) {
    ctx.ui.registerRailSection({
      id: rail.id,
      label: rail.label,
      tooltip: rail.tooltip,
      icon: rail.icon,
      order: rail.order,
      metadata: rail.panelId
        ? { opens: { kind: 'panel', id: rail.panelId } }
        : undefined,
      onActivate: rail.onActivate,
    });
  }

  for (const panel of spec.panels ?? []) {
    ctx.ui.registerPanel({
      id: panel.id,
      title: panel.title,
      icon: panel.icon,
      zone: panel.zone,
      multiInstance: panel.multiInstance,
      order: panel.order,
      component: panel.component,
    });
  }

  for (const tab of spec.tabs ?? []) {
    ctx.ui.registerTab({
      id: tab.id,
      title: tab.title,
      icon: tab.icon,
      order: tab.order,
      component: tab.component,
    });
  }

  for (const view of spec.kanbanViews ?? []) {
    ctx.ui.registerKanbanView({
      id: view.id,
      title: view.title,
      titleKey: view.titleKey,
      icon: view.icon,
      hidesBottomDock: view.hidesBottomDock,
      order: view.order,
      component: view.component,
    });
  }

  for (const page of spec.settingsPages ?? []) {
    const component =
      page.component ??
      (page.schema
        ? createSchemaSettingsComponent(
            pluginId,
            page.schema,
            page.title,
            page.description,
            callHost
          )
        : undefined);
    ctx.ui.registerSettingsPage({
      id: page.id,
      title: page.title,
      description: page.description,
      group: page.group,
      icon: page.icon,
      order: page.order,
      schema: page.schema,
      component,
    });
  }

  for (const section of spec.settingsSections ?? []) {
    const component =
      section.component ??
      (section.schema
        ? createSchemaSettingsComponent(
            pluginId,
            section.schema,
            section.title,
            section.description,
            callHost
          )
        : undefined);
    ctx.ui.registerSettingsSection({
      id: section.id,
      title: section.title,
      description: section.description,
      category: section.category,
      icon: section.icon,
      order: section.order,
      component,
    });
  }

  if (
    spec.settingsSchema &&
    (spec.settingsPages?.length ?? 0) === 0 &&
    (spec.settingsSections?.length ?? 0) === 0
  ) {
    const schemaTitle =
      typeof (spec.settingsSchema as PluginSettingsJsonSchema).title ===
      'string'
        ? (spec.settingsSchema as PluginSettingsJsonSchema).title!
        : pluginId;
    const schemaDescription =
      typeof (spec.settingsSchema as PluginSettingsJsonSchema).description ===
      'string'
        ? (spec.settingsSchema as PluginSettingsJsonSchema).description
        : undefined;
    const component = createSchemaSettingsComponent(
      pluginId,
      spec.settingsSchema,
      schemaTitle,
      schemaDescription,
      callHost
    );
    ctx.ui.registerSettingsSection({
      id: 'settings',
      title: schemaTitle,
      description: schemaDescription,
      component,
    });
    ctx.ui.registerSettingsPage({
      id: 'settings',
      title: schemaTitle,
      description: schemaDescription,
      schema: spec.settingsSchema,
      component,
    });
  }

  for (const action of spec.composerActions ?? []) {
    ctx.ui.registerComposerAction({
      id: action.id,
      label: action.label ?? action.title ?? action.id,
      tooltip: action.tooltip,
      icon: action.icon,
      order: action.order,
      metadata: {
        ...(action.title ? { title: action.title } : {}),
        ...(action.prompt ? { prompt: action.prompt } : {}),
      },
      onActivate: action.onActivate,
    });
  }

  for (const slash of spec.slashCommands ?? []) {
    ctx.ui.registerComposerSlash({
      id: slash.id,
      name: slash.name,
      title: slash.title,
      description: slash.description,
      prompt: slash.prompt,
      argumentHint: slash.argumentHint,
      execute:
        slash.execute ??
        (slash.prompt
          ? () => slash.prompt!
          : async (args: string) => {
              await defaultPluginApi.invokeContribution(pluginId, slash.id, {
                args,
              });
            }),
    });
  }

  for (const theme of spec.themes ?? []) {
    try {
      ctx.registerTheme(theme);
    } catch (error) {
      console.error(`[plugins] Skipped theme ${theme.id}`, error);
    }
  }

  const dispose = () => {
    if (activeDeclarativeDisposers.get(pluginId) === dispose) {
      activeDeclarativeDisposers.delete(pluginId);
      removePluginCss(pluginId);
    }
    ctx.dispose();
  };
  activeDeclarativeDisposers.set(pluginId, dispose);
  return dispose;
}

export type PluginRuntimeSource =
  | {
      kind: 'module';
      module: unknown;
      css?: string;
      spec?: DeclarativePluginSpec;
    }
  | {
      kind: 'esm-url';
      entryUrl: string;
      css?: string;
      spec?: DeclarativePluginSpec;
    }
  | {
      kind: 'esm-code';
      code: string;
      css?: string;
      spec?: DeclarativePluginSpec;
    }
  | { kind: 'declarative'; spec: DeclarativePluginSpec; css?: string };

export interface LoadPluginRuntimeOptions {
  readonly callHost?: HostCallTransport;
  readonly generation?: number;
  readonly bundle?: PluginBundleKind;
  readonly locked?: boolean;
}

export interface PluginProfileEntry {
  readonly id: string;
  readonly bundle: PluginBundleKind;
  readonly locked: boolean;
  readonly source: PluginRuntimeSource;
}

export function registerSystemBundleProfile(
  entries: readonly PluginProfileEntry[]
): void {
  for (const entry of entries) {
    registeredProfileEntries.set(entry.id, entry);
  }
}

export function getSystemBundleProfileEntry(
  pluginId: string
): PluginProfileEntry | undefined {
  return registeredProfileEntries.get(pluginId);
}

export function getPluginRuntimeMetadata(
  pluginId: string
): PluginRuntimeMetadata | undefined {
  const active = activePluginMetadata.get(pluginId);
  if (active) {
    return active;
  }
  const registered = registeredProfileEntries.get(pluginId);
  if (registered) {
    return {
      pluginId,
      bundle: registered.bundle,
      locked: registered.locked,
      canUninstallInUi: !registered.locked,
      generation: 1,
    };
  }
  return undefined;
}

export function isSystemBundlePlugin(pluginId: string): boolean {
  return getPluginRuntimeMetadata(pluginId)?.bundle === 'system';
}

export function isPluginLocked(pluginId: string): boolean {
  return Boolean(getPluginRuntimeMetadata(pluginId)?.locked);
}

export function isPluginRuntimeActive(pluginId: string): boolean {
  return (
    activePluginIds.has(pluginId) &&
    serviceContainer.has(`plugin.active:${pluginId}`)
  );
}

export function loadPluginRuntimeSync(
  pluginId: string,
  source?: PluginRuntimeSource,
  options?: LoadPluginRuntimeOptions
): (() => void) | Promise<() => void> {
  const resolvedSource =
    source ?? registeredProfileEntries.get(pluginId)?.source;
  if (!resolvedSource) {
    throw new Error(`No runtime source provided for plugin "${pluginId}"`);
  }

  activePluginIds.add(pluginId);
  activeDependencyWatchers.get(pluginId)?.();
  activeDependencyWatchers.delete(pluginId);

  const requiredDeps = requiredPluginDependencyIds(resolvedSource.spec);
  if (requiredDeps.length > 0) {
    const depServiceKeys = requiredDeps.map((id) => `plugin.active:${id}`);
    let currentInstanceDispose: (() => void) | undefined;
    let initialActivationPromise: Promise<void> | undefined;
    let cancelled = false;
    const stopWatch = serviceContainer.inject(depServiceKeys, () => {
      let active = true;
      try {
        const res = loadPluginRuntimeImmediateSync(
          pluginId,
          resolvedSource,
          options
        );
        if (res && typeof (res as Promise<unknown>).then === 'function') {
          const p = (res as Promise<() => void>)
            .then((dispose) => {
              if (!active || cancelled) {
                dispose();
              } else {
                currentInstanceDispose = dispose;
              }
            })
            .catch(() => undefined);
          if (!initialActivationPromise) {
            initialActivationPromise = p;
          }
        } else {
          const dispose = res as () => void;
          if (!active || cancelled) {
            dispose();
          } else {
            currentInstanceDispose = dispose;
          }
        }
      } catch {
        // Ignore dependency-triggered activation errors.
      }
      return () => {
        active = false;
        if (currentInstanceDispose) {
          const prev = currentInstanceDispose;
          currentInstanceDispose = undefined;
          prev();
        } else {
          unloadPluginRuntimeImmediate(pluginId);
        }
      };
    });
    const fullDispose = () => {
      cancelled = true;
      activeDependencyWatchers.delete(pluginId);
      activePluginIds.delete(pluginId);
      stopWatch();
    };
    activeDependencyWatchers.set(pluginId, fullDispose);
    if (initialActivationPromise) {
      return initialActivationPromise.then(() => fullDispose);
    }
    return fullDispose;
  }

  return loadPluginRuntimeImmediateSync(pluginId, resolvedSource, options);
}

export async function loadPluginRuntime(
  pluginId: string,
  source?: PluginRuntimeSource,
  options?: LoadPluginRuntimeOptions
): Promise<() => void> {
  return await loadPluginRuntimeSync(pluginId, source, options);
}

function finalizeModuleActivation(
  pluginId: string,
  disposeModule: () => void,
  disposeDeclarative: (() => void) | undefined,
  metadata: PluginRuntimeMetadata
): () => void {
  clearPluginCrashState(pluginId);
  const disposeMarker = providePluginActiveMarker(pluginId, metadata);
  return () => {
    disposeMarker();
    disposeDeclarative?.();
    disposeModule();
    removePluginCss(pluginId);
    revokePluginBlobUrl(pluginId);
  };
}

function handleLoadRuntimeError(
  pluginId: string,
  error: unknown,
  disposeDeclarative?: () => void
): never {
  disposeDeclarative?.();
  removePluginCss(pluginId);
  revokePluginBlobUrl(pluginId);
  const normalized =
    error instanceof Error ? error : new Error(String(error ?? 'Load error'));
  recordPluginCrash(pluginId, normalized);
  throw normalized;
}

function loadPluginRuntimeImmediateSync(
  pluginId: string,
  source: PluginRuntimeSource,
  options?: LoadPluginRuntimeOptions
): (() => void) | Promise<() => void> {
  const gen = bumpPluginLoadGeneration(pluginId);
  const metadata = resolvePluginMetadata(pluginId, source, options);

  if (source.kind === 'declarative') {
    const mergedSpec =
      source.css && !source.spec.css
        ? { ...source.spec, css: source.css }
        : source.spec;
    const disposeDecl = applyDeclarativePlugin(pluginId, mergedSpec, options);
    clearPluginCrashState(pluginId);
    const disposeMarker = providePluginActiveMarker(pluginId, metadata);
    return () => {
      disposeMarker();
      disposeDecl();
    };
  }

  let disposeDeclarative: (() => void) | undefined;
  try {
    if (source.spec) {
      disposeDeclarative = applyDeclarativePlugin(
        pluginId,
        source.spec,
        options
      );
    }
    if (source.css) {
      injectPluginCss(pluginId, source.css);
    }

    if (source.kind === 'module') {
      const maybeDispose = activatePluginModuleSync(pluginId, source.module, {
        callHost: options?.callHost ?? defaultHostTransport,
        generation: metadata.generation,
      });
      if (
        maybeDispose &&
        typeof (maybeDispose as Promise<unknown>).then === 'function'
      ) {
        return (maybeDispose as Promise<() => void>).then(
          (disposeModule) => {
            if (loadGenerationByPluginId.get(pluginId) !== gen) {
              disposeModule();
              disposeDeclarative?.();
              return () => undefined;
            }
            return finalizeModuleActivation(
              pluginId,
              disposeModule,
              disposeDeclarative,
              metadata
            );
          },
          (error) => {
            if (loadGenerationByPluginId.get(pluginId) !== gen) {
              disposeDeclarative?.();
              return () => undefined;
            }
            return handleLoadRuntimeError(pluginId, error, disposeDeclarative);
          }
        );
      }
      return finalizeModuleActivation(
        pluginId,
        maybeDispose as () => void,
        disposeDeclarative,
        metadata
      );
    }

    return loadAsyncModuleSource(
      pluginId,
      source,
      options,
      metadata,
      disposeDeclarative,
      gen
    );
  } catch (error) {
    return handleLoadRuntimeError(pluginId, error, disposeDeclarative);
  }
}

async function loadAsyncModuleSource(
  pluginId: string,
  source: Extract<PluginRuntimeSource, { kind: 'esm-code' | 'esm-url' }>,
  options: LoadPluginRuntimeOptions | undefined,
  metadata: PluginRuntimeMetadata,
  disposeDeclarative: (() => void) | undefined,
  gen: number
): Promise<() => void> {
  const isStale = () => loadGenerationByPluginId.get(pluginId) !== gen;
  let localBlobUrl: string | undefined;
  try {
    let mod: unknown;
    if (source.kind === 'esm-code') {
      revokePluginBlobUrl(pluginId);
      const rewrittenCode = rewriteSharedBareImports(source.code);
      if (
        typeof URL !== 'undefined' &&
        typeof URL.createObjectURL === 'function'
      ) {
        const blobUrl = URL.createObjectURL(
          new Blob([rewrittenCode], { type: 'text/javascript' })
        );
        localBlobUrl = blobUrl;
        activeBlobUrls.set(pluginId, blobUrl);
        try {
          mod = await import(/* @vite-ignore */ blobUrl);
        } catch {
          mod = undefined;
        } finally {
          revokePluginBlobUrl(pluginId, blobUrl);
          if (localBlobUrl === blobUrl) localBlobUrl = undefined;
        }
        if (isStale()) {
          disposeDeclarative?.();
          return () => undefined;
        }
      }
      if (!hasPluginModuleExports(mod)) {
        mod = evaluateSingleFileEsmModule(source.code);
      }
    } else {
      mod = await loadEsmUrlModule(source.entryUrl, {
        rewriteBareImports: rewriteSharedBareImports,
        registerBlobUrl: (blobUrl) => {
          if (isStale()) {
            revokePluginBlobUrl(pluginId, blobUrl);
            return;
          }
          revokePluginBlobUrl(pluginId);
          localBlobUrl = blobUrl;
          activeBlobUrls.set(pluginId, blobUrl);
        },
        revokeBlobUrl: (blobUrl) => {
          revokePluginBlobUrl(pluginId, blobUrl);
          if (localBlobUrl === blobUrl) localBlobUrl = undefined;
        },
      });
      if (isStale()) {
        revokePluginBlobUrl(pluginId, localBlobUrl);
        disposeDeclarative?.();
        return () => undefined;
      }
    }

    if (isStale()) {
      revokePluginBlobUrl(pluginId, localBlobUrl);
      disposeDeclarative?.();
      return () => undefined;
    }

    const disposeModule = await activatePluginModuleSync(pluginId, mod, {
      callHost: options?.callHost ?? defaultHostTransport,
      generation: metadata.generation,
    });
    if (isStale()) {
      disposeModule();
      disposeDeclarative?.();
      return () => undefined;
    }
    return finalizeModuleActivation(
      pluginId,
      disposeModule,
      disposeDeclarative,
      metadata
    );
  } catch (error) {
    revokePluginBlobUrl(pluginId, localBlobUrl);
    if (isStale()) {
      disposeDeclarative?.();
      return () => undefined;
    }
    return handleLoadRuntimeError(pluginId, error, disposeDeclarative);
  }
}

export function loadSystemBundleProfile(options?: {
  force?: boolean;
  onlyIds?: readonly string[];
  callHost?: HostCallTransport;
}): Map<string, () => void> {
  const allowedIds = options?.onlyIds ? new Set(options.onlyIds) : null;
  const disposers = new Map<string, () => void>();
  for (const [pluginId, entry] of registeredProfileEntries.entries()) {
    if (allowedIds && !allowedIds.has(pluginId)) {
      continue;
    }
    if (!options?.force && isPluginRuntimeActive(pluginId)) {
      continue;
    }
    const res = loadPluginRuntimeSync(pluginId, entry.source, {
      bundle: entry.bundle,
      locked: entry.locked,
      callHost: options?.callHost,
    });
    if (typeof res === 'function') {
      disposers.set(pluginId, res);
    }
  }
  return disposers;
}

function unloadPluginRuntimeImmediate(pluginId: string): void {
  bumpPluginLoadGeneration(pluginId);
  activeMarkerDisposers.get(pluginId)?.();
  activeDeclarativeDisposers.get(pluginId)?.();
  activePluginMetadata.delete(pluginId);
  deactivatePluginModule(pluginId);
  removePluginCss(pluginId);
  revokePluginBlobUrl(pluginId);
}

export function unloadPluginRuntime(pluginId: string): void {
  activePluginIds.delete(pluginId);
  activeDependencyWatchers.get(pluginId)?.();
  activeDependencyWatchers.delete(pluginId);
  unloadPluginRuntimeImmediate(pluginId);
}

export function unloadAllPluginRuntimes(): void {
  const allIds = new Set<string>([
    ...activePluginIds,
    ...activeDependencyWatchers.keys(),
    ...activeDeclarativeDisposers.keys(),
    ...activeMarkerDisposers.keys(),
    ...activeBlobUrls.keys(),
    ...activeStyleNodes.keys(),
    ...loadGenerationByPluginId.keys(),
  ]);
  for (const pluginId of allIds) {
    unloadPluginRuntime(pluginId);
  }
}

export const pluginRuntimeLoader = {
  async activateModule(
    pluginId: string,
    module: unknown,
    options?: {
      spec?: DeclarativePluginSpec;
      css?: string;
      callHost?: HostCallTransport;
      generation?: number;
      bundle?: PluginBundleKind;
      locked?: boolean;
    }
  ): Promise<() => void> {
    return await loadPluginRuntime(
      pluginId,
      {
        kind: 'module',
        module,
        spec: options?.spec,
        css: options?.css,
      },
      options
    );
  },
  loadProfile(
    entries: readonly PluginProfileEntry[],
    options?: { force?: boolean; onlyIds?: readonly string[] }
  ): Map<string, () => void> {
    registerSystemBundleProfile(entries);
    return loadSystemBundleProfile({
      ...options,
      force: options?.force ?? true,
    });
  },
  loadSystemBundle(options?: {
    force?: boolean;
    onlyIds?: readonly string[];
  }): Map<string, () => void> {
    return loadSystemBundleProfile(options);
  },
  getMetadata(pluginId: string): PluginRuntimeMetadata | undefined {
    return getPluginRuntimeMetadata(pluginId);
  },
  isSystemBundle(pluginId: string): boolean {
    return isSystemBundlePlugin(pluginId);
  },
  isLocked(pluginId: string): boolean {
    return isPluginLocked(pluginId);
  },
  isActive(pluginId: string): boolean {
    return isPluginRuntimeActive(pluginId);
  },
  deactivate(pluginId: string): void {
    unloadPluginRuntime(pluginId);
  },
  deactivateAll(): void {
    unloadAllPluginRuntimes();
  },
};

