import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  AlertCircle,
  Check,
  Eye,
  FileText,
  Lock,
  Pencil,
  RotateCcw,
  Save,
  Trash2,
} from 'lucide-react';
import type { BotHomeFileContent } from 'shared/types';

import { AstryxMarkdown } from '@/components/NormalizedConversation/AstryxMarkdown';
import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { cn } from '@/lib/utils';

import {
  detectEditorLanguage,
  formatBytes,
  getSpecialEntryMeta,
  isDeletableHomeFile,
  isHostManagedFile,
} from './homeFileMeta';

export interface HomeFileEditorProps {
  relativePath: string | null;
  file: BotHomeFileContent | undefined;
  isLoading: boolean;
  error: Error | null;
  isSaving: boolean;
  saveError: Error | null;
  onSave: (relativePath: string, content: string) => Promise<void> | void;
  isDeleting?: boolean;
  deleteError?: Error | null;
  onRequestDelete?: (relativePath: string) => void;
  onDirtyChange?: (isDirty: boolean) => void;
  className?: string;
}

const LANGUAGE_LABEL_KEYS: Record<'markdown' | 'json' | 'text', string> = {
  markdown: 'homeFiles.editor.langMarkdown',
  json: 'homeFiles.editor.langJson',
  text: 'homeFiles.editor.langText',
};

export function HomeFileEditor({
  relativePath,
  file,
  isLoading,
  error,
  isSaving,
  saveError,
  onSave,
  isDeleting = false,
  deleteError = null,
  onRequestDelete,
  onDirtyChange,
  className,
}: HomeFileEditorProps) {
  const { t } = useTranslation('bots');
  const currentFileKey = file
    ? `${file.relativePath}::${file.sha256}::${file.content.length}`
    : null;
  const [draftState, setDraftState] = useState<{
    key: string | null;
    text: string;
  }>({ key: currentFileKey, text: file?.content ?? '' });
  const [justSavedHash, setJustSavedHash] = useState<string | null>(null);
  const [viewMode, setViewMode] = useState<'edit' | 'preview'>('edit');

  useEffect(() => {
    setDraftState({ key: currentFileKey, text: file?.content ?? '' });
    setJustSavedHash(null);
  }, [currentFileKey, file?.content]);

  const draft =
    draftState.key === currentFileKey ? draftState.text : (file?.content ?? '');

  const language = relativePath ? detectEditorLanguage(relativePath) : 'text';
  const isPreviewMode = language === 'markdown' && viewMode === 'preview';

  useEffect(() => {
    if (language !== 'markdown') {
      setViewMode('edit');
    }
  }, [language, relativePath]);

  const specialMeta = relativePath
    ? getSpecialEntryMeta(relativePath, false)
    : null;
  const isReadOnly = relativePath
    ? isHostManagedFile(relativePath, file?.content)
    : false;
  const canDelete = Boolean(
    relativePath &&
      onRequestDelete &&
      isDeletableHomeFile(relativePath, file?.content)
  );
  const isDirty =
    file != null &&
    !isReadOnly &&
    draftState.key === currentFileKey &&
    draft !== file.content;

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

  const handleSave = async () => {
    if (!relativePath || isReadOnly || !isDirty || isSaving) return;
    await onSave(relativePath, draft);
    setJustSavedHash(file?.sha256 ?? 'saved');
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's') {
      event.preventDefault();
      void handleSave();
    }
  };

  if (!relativePath) {
    return (
      <div
        className={cn(
          'flex h-full items-center justify-center rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-content)]',
          className
        )}
      >
        <EmptyState
          icon={<FileText />}
          title={t('homeFiles.editor.selectTitle')}
          description={t('homeFiles.selectFilePrompt')}
        />
      </div>
    );
  }

  return (
    <div
      className={cn(
        'flex h-full min-h-0 flex-col overflow-hidden rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-content)]',
        className
      )}
    >
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--surface-panel-subtle)] px-3 py-2">
        <div className="flex min-w-0 items-center gap-2">
          <span className="truncate font-mono text-xs font-semibold text-foreground">
            {relativePath}
          </span>
          <span className="text-2xs text-muted-foreground">
            {t(LANGUAGE_LABEL_KEYS[language] as never)}
          </span>
          {isReadOnly ? (
            <span
              data-testid="host-managed-readonly-badge"
              className="inline-flex items-center gap-1 text-2xs font-medium text-[var(--status-warning-text)]"
            >
              <Lock className="size-2.5" aria-hidden="true" />
              {t('homeFiles.readOnly')}
            </span>
          ) : null}
          {isDirty ? (
            <span
              data-testid="dirty-indicator"
              className="inline-flex items-center gap-1 text-2xs font-medium text-[var(--status-warning-text)]"
            >
              <span className="size-1.5 rounded-full bg-[hsl(var(--warning))]" />
              {t('homeFiles.dirtyBadge')}
            </span>
          ) : null}
          {!isDirty && justSavedHash != null ? (
            <span className="inline-flex items-center gap-1 text-2xs font-medium text-[var(--status-success-text)]">
              <Check className="size-3" aria-hidden="true" />
              {t('homeFiles.saved')}
            </span>
          ) : null}
        </div>

        <div className="flex items-center gap-1.5">
          {language === 'markdown' ? (
            <div
              className="inline-flex items-center rounded-md border border-[var(--border-subtle)] bg-[var(--surface-control)] p-0.5"
              data-testid="home-file-preview-toggle"
            >
              <button
                type="button"
                className={cn(
                  'inline-flex items-center gap-1 rounded px-2 py-1 text-2xs font-medium transition-colors',
                  !isPreviewMode
                    ? 'bg-[var(--surface-content)] text-foreground shadow-xs'
                    : 'text-muted-foreground hover:text-foreground'
                )}
                aria-pressed={!isPreviewMode}
                onClick={() => setViewMode('edit')}
              >
                <Pencil className="size-3" aria-hidden="true" />
                {t('homeFiles.editor.editMode')}
              </button>
              <button
                type="button"
                className={cn(
                  'inline-flex items-center gap-1 rounded px-2 py-1 text-2xs font-medium transition-colors',
                  isPreviewMode
                    ? 'bg-[var(--surface-content)] text-foreground shadow-xs'
                    : 'text-muted-foreground hover:text-foreground'
                )}
                aria-pressed={isPreviewMode}
                onClick={() => setViewMode('preview')}
              >
                <Eye className="size-3" aria-hidden="true" />
                {t('homeFiles.editor.previewMode')}
              </button>
            </div>
          ) : null}
          {!isReadOnly && isDirty ? (
            <Button
              type="button"
              variant="secondary"
              size="sm"
              disabled={isSaving}
              onClick={() =>
                setDraftState({
                  key: currentFileKey,
                  text: file?.content ?? '',
                })
              }
            >
              <RotateCcw className="size-3.5" aria-hidden="true" />
              {t('homeFiles.revert')}
            </Button>
          ) : null}
          {!isReadOnly ? (
            <Button
              type="button"
              variant="primary"
              size="sm"
              disabled={!isDirty || isSaving || jsonValidationError != null}
              isLoading={isSaving}
              onClick={() => void handleSave()}
            >
              <Save className="size-3.5" aria-hidden="true" />
              {isSaving ? t('homeFiles.saving') : t('homeFiles.save')}
            </Button>
          ) : null}
          {canDelete && relativePath ? (
            <Button
              type="button"
              variant="secondary"
              size="sm"
              data-testid="home-file-delete-btn"
              disabled={isDeleting || isSaving}
              isLoading={isDeleting}
              onClick={() => onRequestDelete?.(relativePath)}
            >
              <Trash2 className="size-3.5" aria-hidden="true" />
              {isDeleting ? t('homeFiles.deleting') : t('homeFiles.delete')}
            </Button>
          ) : null}
        </div>
      </div>

      {isReadOnly ? (
        <div
          role="note"
          className="flex items-center gap-2 border-b border-[var(--border-subtle)] bg-[hsl(var(--warning)/0.08)] px-3 py-2 text-xs text-[var(--status-warning-text)]"
        >
          <Lock className="size-3.5 shrink-0" aria-hidden="true" />
          <span>{t('homeFiles.editor.readOnlyBanner')}</span>
        </div>
      ) : null}

      {jsonValidationError ? (
        <div
          role="alert"
          className="flex items-center gap-2 border-b border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-1.5 text-xs text-[var(--status-danger-text)]"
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
          className="flex items-center gap-2 border-b border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-1.5 text-xs text-[var(--status-danger-text)]"
        >
          <AlertCircle className="size-3.5 shrink-0" aria-hidden="true" />
          <span className="truncate">
            {t('homeFiles.saveError')}: {saveError.message}
          </span>
        </div>
      ) : null}

      {deleteError ? (
        <div
          role="alert"
          className="flex items-center gap-2 border-b border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-1.5 text-xs text-[var(--status-danger-text)]"
        >
          <AlertCircle className="size-3.5 shrink-0" aria-hidden="true" />
          <span className="truncate">
            {t('homeFiles.deleteError')}: {deleteError.message}
          </span>
        </div>
      ) : null}

      <div className="min-h-0 flex-1 p-3">
        {isLoading ? (
          <div className="space-y-2">
            <div className="h-4 w-2/3 rounded-sm bg-[var(--surface-control)]" />
            <div className="h-4 w-full rounded-sm bg-[var(--surface-control)]" />
            <div className="h-4 w-5/6 rounded-sm bg-[var(--surface-control)]" />
          </div>
        ) : error ? (
          <EmptyState
            size="compact"
            icon={<AlertCircle />}
            title={t('homeFiles.editor.readErrorTitle')}
            description={error.message}
          />
        ) : isPreviewMode ? (
          <div
            data-testid="home-file-markdown-preview"
            aria-label={t('homeFiles.editor.previewAria', {
              path: relativePath,
            })}
            className="h-full min-h-[280px] overflow-y-auto rounded-md border border-[var(--border-subtle)] bg-[var(--surface-content)] p-4 text-sm leading-relaxed text-foreground"
          >
            {draft.trim() ? (
              <AstryxMarkdown value={draft} stripFrontmatter />
            ) : (
              <p className="text-xs text-muted-foreground">
                {t('homeFiles.editor.previewEmpty')}
              </p>
            )}
          </div>
        ) : (
          <textarea
            aria-label={t('homeFiles.editor.editorAria', { path: relativePath })}
            value={draft}
            readOnly={isReadOnly}
            aria-readonly={isReadOnly}
            spellCheck={language === 'markdown'}
            onChange={(event) => {
              if (isReadOnly) return;
              setDraftState({ key: currentFileKey, text: event.target.value });
              setJustSavedHash(null);
            }}
            onKeyDown={handleKeyDown}
            className={cn(
              'h-full min-h-[280px] w-full resize-none rounded-md border border-[var(--border-subtle)] bg-[var(--surface-raised-control)] p-3 font-mono text-xs leading-relaxed text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]',
              isReadOnly &&
                'cursor-default bg-[var(--surface-control)] text-muted-foreground'
            )}
          />
        )}
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-[var(--border-subtle)] bg-[var(--surface-panel-subtle)] px-3 py-1.5 text-2xs text-muted-foreground">
        <span>
          {specialMeta ? t(specialMeta.descriptionKey as never) : relativePath}
        </span>
        <div className="flex items-center gap-3 font-mono">
          <span>{t('homeFiles.editor.linesCount', { count: lineCount })}</span>
          {file ? <span>{formatBytes(file.sizeBytes)}</span> : null}
          {file?.sha256 ? (
            <span title={`SHA-256: ${file.sha256}`}>
              #{file.sha256.slice(0, 8)}
            </span>
          ) : null}
        </div>
      </div>
    </div>
  );
}
