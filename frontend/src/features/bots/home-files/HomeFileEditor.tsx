import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { useTranslation } from 'react-i18next';
import {
  AlertCircle,
  Check,
  ChevronRight,
  FileText,
  Lock,
  RotateCw,
  Trash2,
} from 'lucide-react';
import type { BotHomeFileContent } from 'shared/types';

import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { cn } from '@/lib/utils';

import {
  detectEditorLanguage,
  formatBytes,
  getSpecialEntryMeta,
  isHostManagedFile,
  normalizeRelativePath,
} from './homeFileMeta';

const LazyMarkdownRichTextEditor = lazy(
  () => import('@/components/previews/MarkdownRichTextEditor')
);

const AUTO_SAVE_DELAY_MS = 600;

export interface HomeFileEditorProps {
  relativePath: string | null;
  workspacePath?: string | null;
  file: BotHomeFileContent | undefined;
  isLoading: boolean;
  error: Error | null;
  isSaving: boolean;
  saveError: Error | null;
  onSave: (relativePath: string, content: string) => Promise<void> | void;
  onDirtyChange?: (isDirty: boolean) => void;
  canDelete?: boolean;
  isDeleting?: boolean;
  onRequestDelete?: () => void;
  className?: string;
}

export function HomeFileEditor({
  relativePath,
  workspacePath = null,
  file,
  isLoading,
  error,
  isSaving,
  saveError,
  onSave,
  onDirtyChange,
  canDelete = false,
  isDeleting = false,
  onRequestDelete,
  className,
}: HomeFileEditorProps) {
  const { t } = useTranslation('bots');
  const normalizedPath = relativePath
    ? normalizeRelativePath(relativePath)
    : null;
  const matchingFile =
    file &&
    normalizedPath &&
    normalizeRelativePath(file.relativePath) === normalizedPath
      ? file
      : undefined;

  const [draftState, setDraftState] = useState<{
    path: string | null;
    text: string;
    initialized: boolean;
  }>({
    path: normalizedPath,
    text: matchingFile?.content ?? '',
    initialized: matchingFile != null,
  });
  const [savedIndicator, setSavedIndicator] = useState<{
    path: string;
    content: string;
  } | null>(null);
  const [failedAttempt, setFailedAttempt] = useState<{
    path: string;
    content: string;
  } | null>(null);

  const onSaveRef = useRef(onSave);
  onSaveRef.current = onSave;
  const pendingSaveRef = useRef<{ path: string; content: string } | null>(null);
  const saveTimerRef = useRef<number | null>(null);
  const lastServerContentRef = useRef<string | null>(
    matchingFile?.content ?? null
  );
  const lastSavedContentRef = useRef<string | null>(null);

  const clearPendingTimer = useCallback(() => {
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
  }, []);

  const flushPendingSave = useCallback(() => {
    clearPendingTimer();
    const pending = pendingSaveRef.current;
    if (!pending) return;
    pendingSaveRef.current = null;
    lastSavedContentRef.current = pending.content;
    void Promise.resolve(
      onSaveRef.current(pending.path, pending.content)
    ).catch(() => {
      // Error banner is handled by mutation state.
    });
  }, [clearPendingTimer]);

  // Flush any pending auto-save when switching files or unmounting.
  useEffect(() => {
    return () => {
      flushPendingSave();
    };
  }, [normalizedPath, flushPendingSave]);

  // Reset local editor state when the selected file path changes.
  useEffect(() => {
    setDraftState({
      path: normalizedPath,
      text: '',
      initialized: false,
    });
    setSavedIndicator(null);
    setFailedAttempt(null);
    lastServerContentRef.current = null;
    lastSavedContentRef.current = null;
  }, [normalizedPath]);

  // Sync server content when the file finishes loading or changes externally,
  // without clobbering newer keystrokes typed while an auto-save was in flight.
  useEffect(() => {
    if (!matchingFile || !normalizedPath) return;
    const serverContent = matchingFile.content;
    const prevServerContent = lastServerContentRef.current;
    lastServerContentRef.current = serverContent;

    setDraftState((prev) => {
      if (prev.path !== normalizedPath || !prev.initialized) {
        return { path: normalizedPath, text: serverContent, initialized: true };
      }
      if (serverContent === prevServerContent) {
        return prev;
      }
      const userStillMatchesServerOrSaved =
        prev.text === prevServerContent ||
        prev.text === lastSavedContentRef.current;
      if (userStillMatchesServerOrSaved) {
        return { path: normalizedPath, text: serverContent, initialized: true };
      }
      return prev;
    });
  }, [matchingFile, normalizedPath]);

  const draft =
    draftState.path === normalizedPath && draftState.initialized
      ? draftState.text
      : (matchingFile?.content ?? '');

  const language = normalizedPath
    ? detectEditorLanguage(normalizedPath)
    : 'text';
  const isMarkdown = language === 'markdown';

  const specialMeta = normalizedPath
    ? getSpecialEntryMeta(normalizedPath, false)
    : null;
  const isReadOnly = normalizedPath
    ? isHostManagedFile(normalizedPath, matchingFile?.content)
    : false;
  const isDirty =
    matchingFile != null &&
    !isReadOnly &&
    draftState.path === normalizedPath &&
    draftState.initialized &&
    draft !== matchingFile.content;

  useEffect(() => {
    onDirtyChange?.(isDirty);
  }, [isDirty, onDirtyChange]);

  const jsonValidationError = useMemo(() => {
    if (language !== 'json' || isReadOnly || !draft.trim()) {
      return null;
    }
    try {
      JSON.parse(draft);
      return null;
    } catch (err) {
      return err instanceof Error ? err.message : 'Invalid JSON';
    }
  }, [draft, isReadOnly, language]);

  const lineCount = useMemo(() => {
    if (!draft) return 0;
    return draft.split(/\r?\n/).length;
  }, [draft]);

  const breadcrumbSegments = useMemo(
    () => (normalizedPath ? normalizedPath.split('/').filter(Boolean) : []),
    [normalizedPath]
  );

  const runSave = useCallback(
    async (targetPath: string, targetContent: string) => {
      clearPendingTimer();
      if (
        pendingSaveRef.current?.path === targetPath &&
        pendingSaveRef.current?.content === targetContent
      ) {
        pendingSaveRef.current = null;
      }
      lastSavedContentRef.current = targetContent;
      setFailedAttempt(null);
      try {
        await onSaveRef.current(targetPath, targetContent);
        setSavedIndicator({ path: targetPath, content: targetContent });
      } catch {
        setFailedAttempt({ path: targetPath, content: targetContent });
      }
    },
    [clearPendingTimer]
  );

  // Debounced auto-save for editable files with valid content.
  useEffect(() => {
    clearPendingTimer();
    if (
      !normalizedPath ||
      isReadOnly ||
      !isDirty ||
      jsonValidationError != null
    ) {
      pendingSaveRef.current = null;
      return;
    }

    if (
      failedAttempt &&
      failedAttempt.path === normalizedPath &&
      failedAttempt.content === draft
    ) {
      pendingSaveRef.current = null;
      return;
    }

    pendingSaveRef.current = { path: normalizedPath, content: draft };

    if (isSaving) {
      return;
    }

    saveTimerRef.current = window.setTimeout(() => {
      saveTimerRef.current = null;
      void runSave(normalizedPath, draft);
    }, AUTO_SAVE_DELAY_MS);

    return () => {
      clearPendingTimer();
    };
  }, [
    clearPendingTimer,
    draft,
    failedAttempt,
    isDirty,
    isReadOnly,
    isSaving,
    jsonValidationError,
    normalizedPath,
    runSave,
  ]);

  const handleDraftChange = useCallback(
    (nextText: string) => {
      if (!normalizedPath || isReadOnly) return;
      setDraftState({
        path: normalizedPath,
        text: nextText,
        initialized: true,
      });
      setFailedAttempt(null);
    },
    [isReadOnly, normalizedPath]
  );

  const handleImmediateSave = useCallback(() => {
    if (
      !normalizedPath ||
      isReadOnly ||
      !isDirty ||
      isSaving ||
      jsonValidationError != null
    ) {
      return;
    }
    void runSave(normalizedPath, draft);
  }, [
    draft,
    isDirty,
    isReadOnly,
    isSaving,
    jsonValidationError,
    normalizedPath,
    runSave,
  ]);

  const handleRetrySave = useCallback(() => {
    if (
      !normalizedPath ||
      isReadOnly ||
      isSaving ||
      jsonValidationError != null
    ) {
      return;
    }
    const contentToSave =
      failedAttempt?.path === normalizedPath ? failedAttempt.content : draft;
    void runSave(normalizedPath, contentToSave);
  }, [
    draft,
    failedAttempt,
    isReadOnly,
    isSaving,
    jsonValidationError,
    normalizedPath,
    runSave,
  ]);

  const handleKeyDown = (event: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's') {
      event.preventDefault();
      handleImmediateSave();
    }
  };

  const showSavedStatus =
    !isReadOnly &&
    !isSaving &&
    !isDirty &&
    savedIndicator != null &&
    savedIndicator.path === normalizedPath &&
    savedIndicator.content === draft;

  if (!normalizedPath) {
    return (
      <div className={cn('flex h-full items-center justify-center', className)}>
        <EmptyState
          icon={<FileText />}
          title={t('homeFiles.editor.selectTitle')}
          description={t('homeFiles.selectFilePrompt')}
        />
      </div>
    );
  }

  return (
    <div className={cn('flex h-full min-h-0 flex-col', className)}>
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border-subtle)] px-4 py-2">
        <nav
          aria-label={normalizedPath}
          data-testid="home-file-breadcrumb"
          className="flex min-w-0 items-center gap-1 text-2xs text-muted-foreground"
        >
          {breadcrumbSegments.map((segment, index) => {
            const isLeaf = index === breadcrumbSegments.length - 1;
            return (
              <span
                key={`${segment}-${index}`}
                className="flex min-w-0 items-center gap-1"
              >
                {index > 0 ? (
                  <ChevronRight
                    className="size-3 shrink-0 opacity-60"
                    aria-hidden="true"
                  />
                ) : null}
                <span
                  className={cn(
                    'truncate font-mono',
                    isLeaf
                      ? 'font-medium text-foreground'
                      : 'text-muted-foreground'
                  )}
                >
                  {segment}
                </span>
              </span>
            );
          })}
        </nav>

        <div className="flex shrink-0 items-center gap-2 text-2xs">
          {isReadOnly ? (
            <span
              data-testid="host-managed-readonly-badge"
              className="inline-flex items-center gap-1 font-medium text-[var(--status-warning-text)]"
            >
              <Lock className="size-2.5" aria-hidden="true" />
              {t('homeFiles.readOnly')}
            </span>
          ) : isSaving ? (
            <span
              data-testid="autosave-status-saving"
              className="text-muted-foreground"
            >
              {t('homeFiles.saving')}
            </span>
          ) : isDirty ? (
            <span
              data-testid="home-file-dirty-badge"
              className="inline-flex items-center gap-1 font-medium text-[var(--status-warning-text)]"
            >
              <span
                className="size-1.5 rounded-full bg-[hsl(var(--warning))]"
                aria-hidden="true"
              />
              {t('homeFiles.dirtyBadge')}
            </span>
          ) : showSavedStatus ? (
            <span
              data-testid="autosave-status-saved"
              className="inline-flex items-center gap-1 font-medium text-[var(--status-success-text)]"
            >
              <Check className="size-3" aria-hidden="true" />
              {t('homeFiles.saved')}
            </span>
          ) : null}

          {canDelete && onRequestDelete ? (
            <button
              type="button"
              data-testid="home-file-delete-btn"
              aria-label={t('homeFiles.deleteFileAria', {
                path: normalizedPath,
              })}
              title={t('homeFiles.deleteFileAria', { path: normalizedPath })}
              disabled={isDeleting || isSaving}
              onClick={onRequestDelete}
              className="rounded-md p-1 text-muted-foreground transition-colors hover:bg-[var(--surface-control-hover)] hover:text-[var(--status-danger-text)] disabled:opacity-50"
            >
              <Trash2 className="size-3.5" aria-hidden="true" />
            </button>
          ) : null}
        </div>
      </div>

      {isReadOnly ? (
        <div
          role="note"
          className="flex items-center gap-2 border-b border-[var(--border-subtle)] bg-[hsl(var(--warning)/0.08)] px-4 py-2 text-xs text-[var(--status-warning-text)]"
        >
          <Lock className="size-3.5 shrink-0" aria-hidden="true" />
          <span>{t('homeFiles.editor.readOnlyBanner')}</span>
        </div>
      ) : null}

      {jsonValidationError ? (
        <div
          role="alert"
          className="flex items-center gap-2 border-b border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-4 py-1.5 text-xs text-[var(--status-danger-text)]"
        >
          <AlertCircle className="size-3.5 shrink-0" aria-hidden="true" />
          <span className="truncate">
            {t('homeFiles.editor.jsonError', { message: jsonValidationError })}
          </span>
        </div>
      ) : null}

      {saveError ? (
        <div
          role="alert"
          className="flex items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-4 py-1.5 text-xs text-[var(--status-danger-text)]"
        >
          <div className="flex min-w-0 items-center gap-2">
            <AlertCircle className="size-3.5 shrink-0" aria-hidden="true" />
            <span className="truncate">
              {t('homeFiles.saveError')}: {saveError.message}
            </span>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="xs"
            data-testid="home-file-save-retry"
            disabled={isSaving || isReadOnly || jsonValidationError != null}
            onClick={handleRetrySave}
            className="shrink-0 text-[var(--status-danger-text)] hover:bg-[hsl(var(--destructive)/0.12)]"
          >
            <RotateCw className="size-3" aria-hidden="true" />
            {t('common.retry')}
          </Button>
        </div>
      ) : null}

      <div className="flex min-h-0 flex-1 flex-col">
        {isLoading ? (
          <div className="space-y-2 px-4 py-3">
            <div className="h-4 w-2/3 rounded-sm bg-[var(--surface-control)]" />
            <div className="h-4 w-full rounded-sm bg-[var(--surface-control)]" />
            <div className="h-4 w-5/6 rounded-sm bg-[var(--surface-control)]" />
          </div>
        ) : error ? (
          <div className="p-4">
            <EmptyState
              size="compact"
              icon={<AlertCircle />}
              title={t('homeFiles.editor.readErrorTitle')}
              description={error.message}
            />
          </div>
        ) : isMarkdown ? (
          <div
            data-testid="home-file-markdown-preview"
            aria-label={t('homeFiles.editor.previewAria', {
              path: normalizedPath,
            })}
            className="flex h-full min-h-0 flex-1 flex-col overflow-hidden bg-transparent [&_.markdown-rich-text-editor]:bg-transparent"
          >
            {isReadOnly && !draft.trim() ? (
              <p className="px-4 py-3 text-xs text-muted-foreground">
                {t('homeFiles.editor.previewEmpty')}
              </p>
            ) : (
              <Suspense
                fallback={
                  <div className="space-y-2 px-4 py-3">
                    <div className="h-4 w-2/3 rounded-sm bg-[var(--surface-control)]" />
                    <div className="h-4 w-full rounded-sm bg-[var(--surface-control)]" />
                    <div className="h-4 w-5/6 rounded-sm bg-[var(--surface-control)]" />
                  </div>
                }
              >
                <div className="flex h-full min-h-0 flex-1 flex-col">
                  <LazyMarkdownRichTextEditor
                    key={normalizedPath}
                    markdown={draft}
                    label={t('homeFiles.editor.editorAria', {
                      path: normalizedPath,
                    })}
                    workspacePath={workspacePath}
                    isReadOnly={isReadOnly}
                    onMarkdownChange={handleDraftChange}
                    onSave={handleImmediateSave}
                  />
                </div>
              </Suspense>
            )}
          </div>
        ) : (
          <textarea
            aria-label={t('homeFiles.editor.editorAria', {
              path: normalizedPath,
            })}
            value={draft}
            readOnly={isReadOnly}
            aria-readonly={isReadOnly}
            spellCheck={false}
            onChange={(event) => handleDraftChange(event.target.value)}
            onKeyDown={handleKeyDown}
            className={cn(
              'h-full min-h-0 w-full flex-1 resize-none border-0 bg-transparent px-4 py-3 font-mono text-xs leading-relaxed text-foreground focus-visible:outline-none',
              isReadOnly && 'cursor-default text-muted-foreground'
            )}
          />
        )}
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-[var(--border-subtle)] px-4 py-2 text-2xs text-muted-foreground">
        <span>
          {specialMeta
            ? t(specialMeta.descriptionKey as never)
            : normalizedPath}
        </span>
        <div className="flex items-center gap-3 font-mono tabular-nums">
          <span>{t('homeFiles.editor.linesCount', { count: lineCount })}</span>
          {matchingFile ? (
            <span>{formatBytes(matchingFile.sizeBytes)}</span>
          ) : null}
          {matchingFile?.sha256 ? (
            <span title={`SHA-256: ${matchingFile.sha256}`}>
              #{matchingFile.sha256.slice(0, 8)}
            </span>
          ) : null}
        </div>
      </div>
    </div>
  );
}
