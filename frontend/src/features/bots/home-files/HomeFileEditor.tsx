import { useEffect, useMemo, useState } from 'react';
import {
  AlertCircle,
  Check,
  FileText,
  Lock,
  RotateCcw,
  Save,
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
} from './homeFileMeta';

export interface HomeFileEditorProps {
  relativePath: string | null;
  file: BotHomeFileContent | undefined;
  isLoading: boolean;
  error: Error | null;
  isSaving: boolean;
  saveError: Error | null;
  onSave: (relativePath: string, content: string) => Promise<void> | void;
  className?: string;
}

const LANGUAGE_LABELS: Record<'markdown' | 'json' | 'text', string> = {
  markdown: 'Markdown',
  json: 'JSON',
  text: 'Plain Text',
};

export function HomeFileEditor({
  relativePath,
  file,
  isLoading,
  error,
  isSaving,
  saveError,
  onSave,
  className,
}: HomeFileEditorProps) {
  const [draft, setDraft] = useState('');
  const [justSavedHash, setJustSavedHash] = useState<string | null>(null);

  useEffect(() => {
    setDraft(file?.content ?? '');
    setJustSavedHash(null);
  }, [file?.relativePath, file?.sha256, file?.content]);

  const language = relativePath ? detectEditorLanguage(relativePath) : 'text';
  const specialMeta = relativePath
    ? getSpecialEntryMeta(relativePath, false)
    : null;
  const isReadOnly = relativePath
    ? isHostManagedFile(relativePath, file?.content)
    : false;
  const isDirty = file != null && !isReadOnly && draft !== file.content;

  const jsonValidationError = useMemo(() => {
    if (language !== 'json' || isReadOnly || !draft.trim()) {
      return null;
    }
    try {
      JSON.parse(draft);
      return null;
    } catch (err) {
      return err instanceof Error ? err.message : 'Invalid JSON syntax';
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
          title="Select a Bot Home file"
          description="Choose SOUL.md, MEMORY.md, connectors.json, or any file from the tree to inspect or edit."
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
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--surface-topbar)] px-3 py-2">
        <div className="flex min-w-0 items-center gap-2">
          <span className="truncate font-mono text-xs font-semibold text-foreground">
            {relativePath}
          </span>
          <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-[10px] font-medium text-muted-foreground">
            {LANGUAGE_LABELS[language]}
          </span>
          {isReadOnly ? (
            <span
              data-testid="host-managed-readonly-badge"
              className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--warning)/0.14)] px-2 py-0.5 text-[10px] font-medium text-[var(--status-warning-text)]"
            >
              <Lock className="size-2.5" />
              Host-managed · Read-only
            </span>
          ) : null}
          {isDirty ? (
            <span
              data-testid="dirty-indicator"
              className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--warning)/0.16)] px-2 py-0.5 text-[10px] font-medium text-[var(--status-warning-text)]"
            >
              <span className="size-1.5 rounded-full bg-[hsl(var(--warning))]" />
              Unsaved changes
            </span>
          ) : null}
          {!isDirty && justSavedHash != null ? (
            <span className="inline-flex items-center gap-1 text-[11px] font-medium text-[var(--status-success-text)]">
              <Check className="size-3" />
              Saved
            </span>
          ) : null}
        </div>

        <div className="flex items-center gap-1.5">
          {!isReadOnly && isDirty ? (
            <Button
              type="button"
              variant="secondary"
              size="sm"
              disabled={isSaving}
              onClick={() => setDraft(file?.content ?? '')}
            >
              <RotateCcw className="size-3.5" />
              Revert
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
              <Save className="size-3.5" />
              Save
            </Button>
          ) : null}
        </div>
      </div>

      {isReadOnly ? (
        <div
          role="note"
          className="flex items-center gap-2 border-b border-[var(--border-subtle)] bg-[hsl(var(--warning)/0.08)] px-3 py-2 text-xs text-[var(--status-warning-text)]"
        >
          <Lock className="size-3.5 shrink-0" />
          <span>
            This file is generated and maintained by Dimo Host (read-only). Edit{' '}
            <span className="font-mono font-medium">SOUL.md</span> or{' '}
            <span className="font-mono font-medium">MEMORY.md</span> to
            customize this Bot.
          </span>
        </div>
      ) : null}

      {jsonValidationError ? (
        <div
          role="alert"
          className="flex items-center gap-2 border-b border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-1.5 text-xs text-[var(--status-danger-text)]"
        >
          <AlertCircle className="size-3.5 shrink-0" />
          <span className="truncate">JSON error: {jsonValidationError}</span>
        </div>
      ) : null}

      {saveError ? (
        <div
          role="alert"
          className="flex items-center gap-2 border-b border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-1.5 text-xs text-[var(--status-danger-text)]"
        >
          <AlertCircle className="size-3.5 shrink-0" />
          <span className="truncate">Save failed: {saveError.message}</span>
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
            title="Could not read file"
            description={error.message}
          />
        ) : (
          <textarea
            aria-label={`Editor for ${relativePath}`}
            value={draft}
            readOnly={isReadOnly}
            aria-readonly={isReadOnly}
            spellCheck={language === 'markdown'}
            onChange={(event) => {
              if (isReadOnly) return;
              setDraft(event.target.value);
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

      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-[var(--border-subtle)] bg-[var(--surface-topbar)] px-3 py-1.5 text-[11px] text-muted-foreground">
        <span>{specialMeta?.description ?? relativePath}</span>
        <div className="flex items-center gap-3 font-mono">
          <span>{lineCount} lines</span>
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
