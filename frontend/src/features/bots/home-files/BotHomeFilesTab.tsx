import { useCallback, useEffect, useState } from 'react';
import { FolderGit2, RefreshCw } from 'lucide-react';
import type { BotRecord } from 'shared/types';

import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';

import { BundleTransferBar } from './BundleTransferBar';
import { HomeFileEditor } from './HomeFileEditor';
import { HomeFileTree } from './HomeFileTree';
import { findDefaultFilePath, normalizeRelativePath } from './homeFileMeta';
import {
  useBotHomeFileContent,
  useBotHomeFileList,
  useSaveBotHomeFile,
} from './useBotHomeFiles';

export interface BotHomeFilesTabProps {
  botId: string;
  botSlug?: string;
  homePath?: string;
  initialSelectedPath?: string | null;
  selectedPath?: string | null;
  onSelectPath?: (relativePath: string) => void;
  onImportedBot?: (bot: BotRecord) => void;
  className?: string;
}

export function BotHomeFilesTab({
  botId,
  botSlug,
  homePath,
  initialSelectedPath = null,
  selectedPath: controlledSelectedPath,
  onSelectPath,
  onImportedBot,
  className,
}: BotHomeFilesTabProps) {
  const [uncontrolledPath, setUncontrolledPath] = useState<string | null>(
    initialSelectedPath ? normalizeRelativePath(initialSelectedPath) : null
  );

  const selectedPath =
    controlledSelectedPath !== undefined
      ? controlledSelectedPath
      : uncontrolledPath;

  const setSelectedPath = useCallback(
    (nextPath: string) => {
      const normalized = normalizeRelativePath(nextPath);
      if (controlledSelectedPath === undefined) {
        setUncontrolledPath(normalized);
      }
      onSelectPath?.(normalized);
    },
    [controlledSelectedPath, onSelectPath]
  );

  useEffect(() => {
    if (initialSelectedPath && controlledSelectedPath === undefined) {
      setUncontrolledPath(normalizeRelativePath(initialSelectedPath));
    }
  }, [initialSelectedPath, controlledSelectedPath]);

  const fileListQuery = useBotHomeFileList(botId);
  const fileContentQuery = useBotHomeFileContent(botId, selectedPath);
  const saveMutation = useSaveBotHomeFile(botId);

  useEffect(() => {
    if (
      selectedPath ||
      !fileListQuery.data ||
      fileListQuery.data.length === 0
    ) {
      return;
    }
    const defaultPath = findDefaultFilePath(fileListQuery.data);
    if (defaultPath) {
      setSelectedPath(defaultPath);
    }
  }, [fileListQuery.data, selectedPath, setSelectedPath]);

  const displayHomePath =
    homePath ??
    (botSlug ? `~/.dimo/bots/${botSlug}/` : `~/.dimo/bots/${botId}/`);

  const handleRefresh = () => {
    void fileListQuery.refetch();
    if (selectedPath) {
      void fileContentQuery.refetch();
    }
  };

  const handleSaveFile = async (relativePath: string, content: string) => {
    await saveMutation.mutateAsync({ relativePath, content });
  };

  return (
    <section
      aria-label="Bot Home files browser"
      className={cn(
        'settings-surface flex h-full min-h-[460px] flex-col gap-3 rounded-lg p-3 text-foreground',
        className
      )}
    >
      <div className="flex flex-wrap items-start justify-between gap-2 border-b border-[var(--border-subtle)] pb-2.5">
        <div className="flex min-w-0 items-center gap-2">
          <span className="grid size-7 shrink-0 place-items-center rounded-md bg-[var(--surface-control)] text-muted-foreground">
            <FolderGit2 className="size-4" />
          </span>
          <div className="min-w-0">
            <h2 className="text-sm font-semibold text-foreground">
              Bot Home Files
            </h2>
            <p className="truncate font-mono text-[11px] text-muted-foreground">
              {displayHomePath}
            </p>
          </div>
        </div>

        <div className="flex flex-wrap items-start justify-end gap-1.5">
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={handleRefresh}
            disabled={fileListQuery.isFetching}
          >
            <RefreshCw
              className={cn(
                'size-3.5',
                fileListQuery.isFetching && 'animate-spin'
              )}
            />
            Refresh
          </Button>
          <BundleTransferBar
            botId={botId}
            botSlug={botSlug}
            onImportedBot={onImportedBot}
          />
        </div>
      </div>

      {fileListQuery.error ? (
        <div
          role="alert"
          className="rounded-md border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          Failed to list Bot Home files: {fileListQuery.error.message}
        </div>
      ) : null}

      <div className="grid min-h-0 flex-1 grid-cols-1 gap-3 md:grid-cols-[260px_minmax(0,1fr)]">
        <aside className="min-h-[220px] rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-sidebar)] p-2">
          <HomeFileTree
            entries={fileListQuery.data ?? []}
            selectedPath={selectedPath}
            onSelectFile={setSelectedPath}
            isLoading={fileListQuery.isLoading}
          />
        </aside>

        <div className="min-h-[320px] min-w-0">
          <HomeFileEditor
            relativePath={selectedPath}
            file={fileContentQuery.data}
            isLoading={fileContentQuery.isLoading}
            error={fileContentQuery.error}
            isSaving={saveMutation.isPending}
            saveError={saveMutation.error}
            onSave={handleSaveFile}
          />
        </div>
      </div>
    </section>
  );
}
