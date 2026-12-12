import type { Disposer } from '@dimoai/plugin-sdk';
import type {
  ProviderCatalogListView,
  ProviderCatalogTemplateView,
} from '@/pages/settings/providerCatalogTypes';
import type { AgentId, EditorType, PlanUsageResult } from 'shared/types';

export interface RuntimeModelCatalogSource {
  id: string;
  pluginId: string;
  pluginLabel: string;
  label: string;
  agents: string[];
  description?: string | null;
  templates: Omit<
    ProviderCatalogTemplateView,
    'plugin_id' | 'plugin_label' | 'contribution_id'
  >[];
}

export interface ModelCatalogProviderService {
  listCatalog(
    agentId: string,
    fallbackFetcher?: (agentId: string) => Promise<ProviderCatalogListView>
  ): Promise<ProviderCatalogListView>;
  registerCatalogSource(source: RuntimeModelCatalogSource): () => void;
  listCatalogSources(agentId?: string): readonly RuntimeModelCatalogSource[];
  hasRuntimeSources(agentId?: string): boolean;
}

export interface UsageProberRegistration {
  id: string;
  pluginId?: string;
  label: string;
  agents?: string[];
  probe(input: {
    agentId: AgentId | string;
    current?: PlanUsageResult | null;
  }): Promise<PlanUsageResult | null | undefined>;
}

export interface UsageProviderService {
  probeAgentUsage(
    agentId: AgentId | string,
    fallbackFetcher?: (agentId: AgentId) => Promise<PlanUsageResult>
  ): Promise<PlanUsageResult>;
  registerUsageProber(prober: UsageProberRegistration): () => void;
  listUsageProbers(agentId?: string): readonly UsageProberRegistration[];
}

export interface CustomEditorOpenerRegistration {
  id: string;
  label: string;
  hint: string;
  pluginId?: string;
  isAvailable?: () => Promise<boolean> | boolean;
  openAttempt?: (input: {
    attemptId: string;
    editorType?: EditorType | string | null;
    filePath?: string | null;
  }) => Promise<{ url?: string } | void>;
  openProject?: (input: {
    projectId: string;
    editorType?: EditorType | string | null;
    filePath?: string | null;
  }) => Promise<{ url?: string } | void>;
}

export interface EditorOpenerProviderService {
  openAttemptInEditor(
    attemptId: string,
    options?: {
      editorType?: EditorType | string | null;
      filePath?: string | null;
    }
  ): Promise<{ url?: string }>;
  openProjectInEditor(
    projectId: string,
    options?: {
      editorType?: EditorType | string | null;
      filePath?: string | null;
    }
  ): Promise<{ url?: string }>;
  checkAvailability(editorType: EditorType | string): Promise<boolean>;
  registerEditorOpener(opener: CustomEditorOpenerRegistration): () => void;
  listEditorOpeners(): readonly CustomEditorOpenerRegistration[];
}

export type HybridDisposer = Disposer & {
  dispose: () => void;
};

export interface CodeEditorPositionLike {
  readonly lineNumber: number;
  readonly column: number;
}

export interface CodeEditorRangeLike {
  readonly startLineNumber: number;
  readonly startColumn: number;
  readonly endLineNumber: number;
  readonly endColumn: number;
}

export interface CodeEditorDocumentSnapshot {
  readonly filePath: string;
  readonly displayPath?: string | null;
  readonly languageId: string;
  readonly content: string;
  readonly versionId?: number;
  readonly isActive: boolean;
  readonly lastAccessedAt: number;
}

export interface CodeEditorInstanceMetadata {
  readonly filePath?: string | null;
  readonly displayPath?: string | null;
  readonly languageId?: string | null;
}

export interface InlineCompletionItemResult {
  readonly insertText: string;
  readonly range?: CodeEditorRangeLike;
  readonly command?: {
    readonly id: string;
    readonly title: string;
    readonly arguments?: unknown[];
  };
}

export interface InlineCompletionContextPayload {
  readonly filePath: string;
  readonly languageId: string;
  readonly prefix: string;
  readonly suffix: string;
  readonly linePrefix: string;
  readonly lineSuffix: string;
  readonly position: CodeEditorPositionLike;
  readonly triggerKind: 'automatic' | 'explicit';
  readonly manual: boolean;
  readonly signal: AbortSignal;
  readonly openDocuments: readonly CodeEditorDocumentSnapshot[];
}

export interface MonacoInlineCompletionProviderLike {
  provideInlineCompletions(
    model: unknown,
    position: unknown,
    context: unknown,
    token: unknown
  ): Promise<
    | { items: InlineCompletionItemResult[] }
    | InlineCompletionItemResult[]
    | null
    | undefined
  >;
  freeInlineCompletions?(completions: unknown): void;
  disposeInlineCompletions?(completions: unknown, reason?: unknown): void;
  handleItemDidShow?(
    completions: unknown,
    item: unknown,
    updatedInsertText: string
  ): void;
}

export interface InlineCompletionHandlerRegistration {
  readonly id: string;
  readonly pluginId?: string;
  readonly languages?: readonly string[] | '*';
  provideInlineCompletions(
    context: InlineCompletionContextPayload,
    rawMonacoArgs?: {
      model: unknown;
      position: unknown;
      completionContext: unknown;
      token: unknown;
    }
  ): Promise<
    | { items: InlineCompletionItemResult[] }
    | InlineCompletionItemResult[]
    | null
    | undefined
  >;
  freeInlineCompletions?(completions: unknown): void;
  handleItemDidShow?(
    completions: unknown,
    item: unknown,
    updatedInsertText: string
  ): void;
}

export interface InlineEditActionRegistration {
  readonly id: string;
  readonly label: string;
  readonly keybindings?: readonly number[];
  readonly precondition?: string;
  readonly contextMenuGroupId?: string;
  readonly contextMenuOrder?: number;
  run(editor: unknown, ...args: unknown[]): void | Promise<void>;
}

export interface TabYieldContext {
  readonly suggestWidgetVisible?: boolean;
  readonly inSnippetMode?: boolean;
  readonly inlineSuggestionVisible?: boolean;
  readonly linePrefix?: string;
  readonly lineSuffix?: string;
}

export interface CodeEditorProviderService {
  setMonacoInstance(monaco: unknown): void;
  getMonacoInstance(): unknown;
  registerEditorInstance(
    editor: unknown,
    metadata?: CodeEditorInstanceMetadata
  ): HybridDisposer;
  getActiveEditor(): unknown;
  getActiveDocument(): CodeEditorDocumentSnapshot | null;
  getOpenDocuments(options?: {
    excludeActive?: boolean;
    maxDocuments?: number;
  }): Promise<CodeEditorDocumentSnapshot[]>;
  getOpenDocumentsSnapshot(options?: {
    excludeActive?: boolean;
    maxDocuments?: number;
  }): CodeEditorDocumentSnapshot[];
  onDidChangeActiveEditor(listener: (editor: unknown) => void): HybridDisposer;
  onDidActiveEditorChange(listener: (editor: unknown) => void): HybridDisposer;
  registerInlineCompletionHandler(
    registration: InlineCompletionHandlerRegistration
  ): HybridDisposer;
  registerInlineCompletionProvider(
    selectorOrRegistration:
      | string
      | readonly string[]
      | InlineCompletionHandlerRegistration,
    provider?: MonacoInlineCompletionProviderLike
  ): HybridDisposer;
  registerInlineCompletionsProvider(
    selectorOrRegistration:
      | string
      | readonly string[]
      | InlineCompletionHandlerRegistration,
    provider?: MonacoInlineCompletionProviderLike
  ): HybridDisposer;
  listInlineCompletionHandlers(
    languageId?: string
  ): readonly InlineCompletionHandlerRegistration[];
  registerInlineEditAction(
    action: InlineEditActionRegistration
  ): HybridDisposer;
  registerEditorAction(action: InlineEditActionRegistration): HybridDisposer;
  listInlineEditActions(): readonly InlineEditActionRegistration[];
  triggerInlineCompletion(editor?: unknown): Promise<void>;
  computeAdaptiveDebounceMs(prefix: string, manual?: boolean): number;
  applyWithUndoStopBarrier<T>(editor: unknown, callback: () => T): T;
  acceptInlineCompletion(
    editor: unknown,
    insertText: string,
    range?: CodeEditorRangeLike
  ): boolean;
  acceptNextCompletionWord(
    editor: unknown,
    remainingText: string,
    range?: CodeEditorRangeLike
  ): { acceptedText: string; remainingText: string };
  acceptNextCompletionLine(
    editor: unknown,
    remainingText: string,
    range?: CodeEditorRangeLike
  ): { acceptedText: string; remainingText: string };
  shouldYieldTabToNativeEditor(
    editor: unknown,
    context?: TabYieldContext
  ): boolean;
}


export const NORMAL_COMPLETION_DEBOUNCE_MS = 180;
export const FAST_TRIGGER_COMPLETION_DEBOUNCE_MS = 60;

const STRUCTURAL_TRIGGER_CHARS = new Set([
  '.',
  '(',
  '{',
  '[',
  ':',
  '=',
  ',',
  '/',
  '\n',
]);

export function toHybridDisposer(disposeFn: () => void): HybridDisposer {
  let disposed = false;
  const run = () => {
    if (disposed) return;
    disposed = true;
    disposeFn();
  };
  return Object.assign(run, { dispose: run });
}

/**
 * Two-tier adaptive debounce for inline code completion:
 * - `0ms` for explicit manual trigger (`Alt + \`).
 * - `60ms` after structural trigger characters (`.`, `(`, `{`, `[`, `:`, `=`, `,`, `/`, `\n`, `=>`, `->`, or indented newline).
 * - `180ms` for continuous normal typing.
 */
export function computeAdaptiveDebounceMs(
  prefix: string,
  manual = false
): number {
  if (manual) return 0;
  if (!prefix) return NORMAL_COMPLETION_DEBOUNCE_MS;
  const lastChar = prefix[prefix.length - 1] ?? '';
  if (STRUCTURAL_TRIGGER_CHARS.has(lastChar)) {
    return FAST_TRIGGER_COMPLETION_DEBOUNCE_MS;
  }
  const currentLine = prefix.split('\n').pop() ?? '';
  const trimmedLine = currentLine.trimEnd();
  const lastNonSpaceChar = trimmedLine[trimmedLine.length - 1] ?? '';
  if (
    STRUCTURAL_TRIGGER_CHARS.has(lastNonSpaceChar) ||
    trimmedLine.endsWith('=>') ||
    trimmedLine.endsWith('->') ||
    /\n[ \t]+$/.test(prefix)
  ) {
    return FAST_TRIGGER_COMPLETION_DEBOUNCE_MS;
  }
  return NORMAL_COMPLETION_DEBOUNCE_MS;
}

/**
 * Forward-Typing Prefix Cache (`0ms` local slicing when user continues typing characters
 * that match the prefix of the last returned inline completion on the same line & suffix).
 */
export class PrefixCompletionCache {
  private readonly maxEntries: number;
  private readonly entries = new Map<
    string,
    {
      linePrefix: string;
      suffix: string;
      insertText: string;
      timestamp: number;
    }
  >();

  constructor(maxEntries = 32) {
    this.maxEntries = maxEntries;
  }

  private buildKey(filePath: string, lineNumber: number): string {
    return `${filePath || 'untitled'}::${lineNumber || 1}`;
  }

  store(
    filePath: string,
    lineNumber: number,
    linePrefix: string,
    suffix: string,
    insertText: string
  ): void {
    if (!insertText) return;
    const key = this.buildKey(filePath, lineNumber);
    if (this.entries.size >= this.maxEntries && !this.entries.has(key)) {
      const oldestKey = this.entries.keys().next().value;
      if (oldestKey !== undefined) {
        this.entries.delete(oldestKey);
      }
    }
    this.entries.set(key, {
      linePrefix: String(linePrefix ?? ''),
      suffix: String(suffix ?? ''),
      insertText: String(insertText),
      timestamp: Date.now(),
    });
  }

  lookup(
    filePath: string,
    lineNumber: number,
    currentLinePrefix: string,
    currentSuffix: string
  ): string | null {
    const key = this.buildKey(filePath, lineNumber);
    const entry = this.entries.get(key);
    if (!entry) return null;
    if (entry.suffix !== String(currentSuffix ?? '')) {
      return null;
    }
    const prefixStr = String(currentLinePrefix ?? '');
    if (!prefixStr.startsWith(entry.linePrefix)) {
      return null;
    }
    const typedDelta = prefixStr.slice(entry.linePrefix.length);
    if (typedDelta.length === 0) {
      return entry.insertText;
    }
    if (entry.insertText.startsWith(typedDelta)) {
      const sliced = entry.insertText.slice(typedDelta.length);
      return sliced.length > 0 ? sliced : null;
    }
    return null;
  }

  clear(): void {
    this.entries.clear();
  }
}

/**
 * Wrap an inline completion edit inside a Monaco Undo Stop Barrier
 * (`editor.pushUndoStop()` + `model.pushStackElement()` before and after `executeEdits`)
 * so that a single `Ctrl/Cmd + Z` atomically reverts the entire accepted completion block.
 */
export function applyWithUndoStopBarrier<T>(
  editor: unknown,
  callback: () => T
): T {
  const editorLike = editor as {
    pushUndoStop?: () => void;
    getModel?: () => { pushStackElement?: () => void } | null;
  } | null;

  const model =
    typeof editorLike?.getModel === 'function' ? editorLike.getModel() : null;

  editorLike?.pushUndoStop?.();
  model?.pushStackElement?.();
  try {
    return callback();
  } finally {
    model?.pushStackElement?.();
    editorLike?.pushUndoStop?.();
  }
}

function resolveEditorInsertionRange(
  editor: unknown,
  explicitRange?: CodeEditorRangeLike
): CodeEditorRangeLike {
  if (explicitRange) {
    return explicitRange;
  }
  const editorLike = editor as {
    getSelection?: () => Partial<CodeEditorRangeLike> | null;
    getPosition?: () => Partial<CodeEditorPositionLike> | null;
  } | null;
  const selection =
    typeof editorLike?.getSelection === 'function'
      ? editorLike.getSelection()
      : null;
  if (
    selection &&
    typeof selection.startLineNumber === 'number' &&
    typeof selection.startColumn === 'number' &&
    typeof selection.endLineNumber === 'number' &&
    typeof selection.endColumn === 'number'
  ) {
    return {
      startLineNumber: selection.startLineNumber,
      startColumn: selection.startColumn,
      endLineNumber: selection.endLineNumber,
      endColumn: selection.endColumn,
    };
  }
  const position =
    typeof editorLike?.getPosition === 'function'
      ? editorLike.getPosition()
      : null;
  const lineNumber = position?.lineNumber ?? 1;
  const column = position?.column ?? 1;
  return {
    startLineNumber: lineNumber,
    startColumn: column,
    endLineNumber: lineNumber,
    endColumn: column,
  };
}

export function acceptInlineCompletionWithUndoBarrier(
  editor: unknown,
  insertText: string,
  range?: CodeEditorRangeLike
): boolean {
  if (!editor || !insertText) return false;
  const editorLike = editor as {
    executeEdits?: (
      source: string,
      edits: Array<{
        range: CodeEditorRangeLike;
        text: string;
        forceMoveMarkers?: boolean;
      }>
    ) => boolean | void;
  };
  if (typeof editorLike.executeEdits !== 'function') {
    return false;
  }
  const targetRange = resolveEditorInsertionRange(editor, range);
  return applyWithUndoStopBarrier(editor, () => {
    const result = editorLike.executeEdits?.('inlineCompletion.accept', [
      {
        range: targetRange,
        text: insertText,
        forceMoveMarkers: true,
      },
    ]);
    return result !== false;
  });
}

export function extractNextWordSlice(remainingText: string): {
  acceptedText: string;
  remainingText: string;
} {
  if (!remainingText) {
    return { acceptedText: '', remainingText: '' };
  }
  const match = remainingText.match(/^(\s*\S+|\s+)/);
  const acceptedText = match?.[0] ?? remainingText;
  return {
    acceptedText,
    remainingText: remainingText.slice(acceptedText.length),
  };
}

export function extractNextLineSlice(remainingText: string): {
  acceptedText: string;
  remainingText: string;
} {
  if (!remainingText) {
    return { acceptedText: '', remainingText: '' };
  }
  const newlineIndex = remainingText.indexOf('\n');
  if (newlineIndex === -1) {
    return { acceptedText: remainingText, remainingText: '' };
  }
  const acceptedText = remainingText.slice(0, newlineIndex + 1);
  return {
    acceptedText,
    remainingText: remainingText.slice(newlineIndex + 1),
  };
}

/**
 * Determine whether `Tab` must yield to Monaco's native behavior instead of accepting Ghost Text:
 * 1. Native `Suggest Widget` is visible (`suggestWidgetVisible === true`).
 * 2. Native `Snippet` placeholder jump mode is active (`inSnippetMode === true`).
 * 3. Cursor is in leading indentation whitespace before existing code on the same line
 *    (`/^\s*$/` before cursor while `lineSuffix` has code and no inline Ghost Text is explicitly active),
 *    preserving standard code indentation.
 */
export function shouldYieldTabToNativeEditor(
  editor: unknown,
  context?: TabYieldContext
): boolean {
  const editorLike = editor as {
    getContextKeyValue?: (key: string) => unknown;
    _contextKeyService?: { getContextKeyValue?: (key: string) => unknown };
    getModel?: () => {
      getLineContent?: (lineNumber: number) => string;
    } | null;
    getPosition?: () => CodeEditorPositionLike | null;
  } | null;

  const readContextKey = (key: string): boolean | undefined => {
    const direct = editorLike?.getContextKeyValue?.(key);
    if (typeof direct === 'boolean') return direct;
    const nested = editorLike?._contextKeyService?.getContextKeyValue?.(key);
    if (typeof nested === 'boolean') return nested;
    return undefined;
  };

  const suggestVisible =
    context?.suggestWidgetVisible ?? readContextKey('suggestWidgetVisible');
  if (suggestVisible === true) {
    return true;
  }

  const snippetActive =
    context?.inSnippetMode ?? readContextKey('inSnippetMode');
  if (snippetActive === true) {
    return true;
  }

  const inlineVisible =
    context?.inlineSuggestionVisible ??
    readContextKey('inlineSuggestionVisible');
  if (inlineVisible === false) {
    return true;
  }

  let linePrefix = context?.linePrefix;
  let lineSuffix = context?.lineSuffix;
  if (linePrefix === undefined || lineSuffix === undefined) {
    const model =
      typeof editorLike?.getModel === 'function' ? editorLike.getModel() : null;
    const position =
      typeof editorLike?.getPosition === 'function'
        ? editorLike.getPosition()
        : null;
    if (model && typeof model.getLineContent === 'function' && position) {
      const lineContent = model.getLineContent(position.lineNumber) ?? '';
      const splitIdx = Math.max(0, (position.column ?? 1) - 1);
      linePrefix = linePrefix ?? lineContent.slice(0, splitIdx);
      lineSuffix = lineSuffix ?? lineContent.slice(splitIdx);
    }
  }

  if (
    typeof linePrefix === 'string' &&
    typeof lineSuffix === 'string' &&
    /^\s*$/.test(linePrefix) &&
    lineSuffix.trim().length > 0 &&
    inlineVisible !== true
  ) {
    return true;
  }

  return false;
}

