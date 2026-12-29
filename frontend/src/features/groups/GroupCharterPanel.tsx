import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { useTranslation } from 'react-i18next';
import { FilePlus, FolderOpen, RefreshCw, Upload, X } from 'lucide-react';
import type { BotHomeFileEntry } from 'shared/types';

import { Button } from '@/components/ui/button';
import {
  MAX_UPLOAD_BYTES,
  readValidatedUtf8TextFile,
  sanitizeUploadedFileName,
} from '@/features/bots/home-files/BotHomeFilesTab';
import { HomeFileEditor } from '@/features/bots/home-files/HomeFileEditor';
import { HomeFileTree } from '@/features/bots/home-files/HomeFileTree';
import { normalizeRelativePath } from '@/features/bots/home-files/homeFileMeta';
import { NewHomeFileDialog } from '@/features/bots/home-files/NewHomeFileDialog';
import '@/features/collaboration/collaboration.css';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';

import {
  useGroupHomeFile,
  useGroupHomeList,
  useSaveGroupHomeFile,
} from './useGlobalGroups';

export interface GroupCharterPanelProps {
  groupId: string;
  groupSlug?: string;
  homePath?: string;
  headerTitle?: ReactNode;
  className?: string;
}

const DEFAULT_GROUP_FILE = 'GROUP.md';

function findDefaultGroupFilePath(entries: BotHomeFileEntry[]): string {
  const files = entries.filter((entry) => !entry.isDir);
  if (files.length === 0) return DEFAULT_GROUP_FILE;
  const preferred = ['GROUP.md', 'MEMORY.md'];
  for (const target of preferred) {
    const match = files.find(
      (entry) => normalizeRelativePath(entry.relativePath) === target
    );
    if (match) return normalizeRelativePath(match.relativePath);
  }
  return normalizeRelativePath(files[0].relativePath);
}

export function GroupCharterPanel({
  groupId,
  groupSlug,
  homePath,
  headerTitle,
  className,
}: GroupCharterPanelProps) {
  const { t } = useTranslation('bots');
  const transport = useBackendTransport();
  const uploadInputRef = useRef<HTMLInputElement | null>(null);

  const [selectedPath, setSelectedPath] = useState<string>(DEFAULT_GROUP_FILE);
  const [newFileOpen, setNewFileOpen] = useState(false);
  const [openFolderError, setOpenFolderError] = useState<string | null>(null);
  const [isDraggingFiles, setIsDraggingFiles] = useState(false);
  const [isUploading, setIsUploading] = useState(false);
  const [uploadStatus, setUploadStatus] = useState<string | null>(null);
  const [uploadError, setUploadError] = useState<string | null>(null);

  const listQuery = useGroupHomeList(groupId);
  const fileQuery = useGroupHomeFile(groupId, selectedPath);
  const saveFile = useSaveGroupHomeFile();
  const resetSaveFile = saveFile.reset;

  useEffect(() => {
    setSelectedPath(DEFAULT_GROUP_FILE);
    setOpenFolderError(null);
    setUploadStatus(null);
    setUploadError(null);
    resetSaveFile();
  }, [groupId, resetSaveFile]);

  useEffect(() => {
    resetSaveFile();
  }, [selectedPath, resetSaveFile]);

  useEffect(() => {
    if (!uploadStatus) return;
    const timer = window.setTimeout(() => {
      setUploadStatus(null);
    }, 5000);
    return () => {
      window.clearTimeout(timer);
    };
  }, [uploadStatus]);

  useEffect(() => {
    if (!listQuery.data || listQuery.data.length === 0) return;
    const hasSelected = listQuery.data.some(
      (entry) =>
        !entry.isDir &&
        normalizeRelativePath(entry.relativePath) === selectedPath
    );
    if (!hasSelected && selectedPath !== DEFAULT_GROUP_FILE) {
      setSelectedPath(findDefaultGroupFilePath(listQuery.data));
    }
  }, [listQuery.data, selectedPath]);

  const resolvedHomePath =
    homePath ??
    (groupSlug ? `~/.dimo/groups/${groupSlug}/` : `~/.dimo/groups/${groupId}/`);

  const handleSelectFile = useCallback(
    (relativePath: string) => {
      const normalized = normalizeRelativePath(relativePath);
      if (normalized === selectedPath) return;
      resetSaveFile();
      setSelectedPath(normalized);
    },
    [resetSaveFile, selectedPath]
  );

  const handleRefresh = () => {
    void listQuery.refetch();
    if (selectedPath) {
      void fileQuery.refetch();
    }
  };

  const handleOpenFolder = async () => {
    setOpenFolderError(null);
    try {
      await transport.call('reveal_in_file_manager', {
        path: resolvedHomePath,
      });
    } catch (error) {
      setOpenFolderError(
        error instanceof Error ? error.message : t('homeFiles.openFolderError')
      );
    }
  };

  const handleSaveFile = useCallback(
    async (relativePath: string, content: string) => {
      const normalized = normalizeRelativePath(relativePath);
      const isCurrentFile =
        fileQuery.data &&
        normalizeRelativePath(fileQuery.data.relativePath) === normalized;
      await saveFile.mutateAsync({
        groupId,
        path: normalized,
        content,
        expectedSha256: isCurrentFile ? fileQuery.data?.sha256 || null : null,
        preferCharterFallback: Boolean(
          isCurrentFile && fileQuery.data?.loadedViaCharterFallback
        ),
      });
    },
    [fileQuery.data, groupId, saveFile]
  );

  const handleCreateFile = useCallback(
    async ({
      relativePath,
      content,
    }: {
      relativePath: string;
      content: string;
    }) => {
      const saved = await saveFile.mutateAsync({
        groupId,
        path: relativePath,
        content,
      });
      return { relativePath: saved.relativePath || relativePath };
    },
    [groupId, saveFile]
  );

  const handleUploadFiles = useCallback(
    async (files: FileList | File[]) => {
      const list = Array.from(files);
      if (list.length === 0) return;
      setUploadError(null);
      setUploadStatus(null);
      setIsUploading(true);
      let uploadedCount = 0;
      let lastPath: string | null = null;
      try {
        for (const file of list) {
          if (file.size > MAX_UPLOAD_BYTES) {
            setUploadError(t('homeFiles.uploadTooLarge', { name: file.name }));
            continue;
          }
          const content = await readValidatedUtf8TextFile(file);
          if (content === null) {
            setUploadError(
              t('homeFiles.uploadBinaryUnsupported', { name: file.name })
            );
            continue;
          }
          const relativePath = `collection/${sanitizeUploadedFileName(file.name)}`;
          await saveFile.mutateAsync({
            groupId,
            path: relativePath,
            content,
          });
          uploadedCount += 1;
          lastPath = relativePath;
        }
        if (uploadedCount > 0) {
          setUploadStatus(
            t('homeFiles.uploadSuccess', { count: uploadedCount })
          );
          if (lastPath) {
            setSelectedPath(normalizeRelativePath(lastPath));
          }
        }
      } catch (error) {
        setUploadError(
          error instanceof Error ? error.message : t('homeFiles.uploadError')
        );
      } finally {
        setIsUploading(false);
      }
    },
    [groupId, saveFile, t]
  );

  const handleDragOver = (event: React.DragEvent<HTMLDivElement>) => {
    if (!Array.from(event.dataTransfer.types).includes('Files')) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = 'copy';
    if (!isDraggingFiles) setIsDraggingFiles(true);
  };

  const handleDragLeave = (event: React.DragEvent<HTMLDivElement>) => {
    if (event.currentTarget.contains(event.relatedTarget as Node | null)) {
      return;
    }
    setIsDraggingFiles(false);
  };

  const handleDrop = (event: React.DragEvent<HTMLDivElement>) => {
    event.preventDefault();
    setIsDraggingFiles(false);
    if (event.dataTransfer.files?.length) {
      void handleUploadFiles(event.dataTransfer.files);
    }
  };

  return (
    <section
      aria-label={t('groups.files.treeAria')}
      data-testid="group-charter-panel"
      className={cn(
        'flex h-full min-h-0 flex-1 flex-col gap-2.5 text-foreground',
        className
      )}
    >
      <div
        data-testid="group-files-header"
        className={cn(
          'flex flex-wrap items-center gap-2',
          headerTitle ? 'justify-between' : 'justify-end'
        )}
      >
        {headerTitle ? <div className="min-w-0">{headerTitle}</div> : null}

        <div className="flex flex-wrap items-center justify-end gap-1.5">
          <input
            ref={uploadInputRef}
            type="file"
            multiple
            className="hidden"
            aria-label={t('homeFiles.uploadInputAria')}
            onChange={(event) => {
              if (event.target.files?.length) {
                void handleUploadFiles(event.target.files);
                event.target.value = '';
              }
            }}
          />
          <Button
            type="button"
            variant="secondary"
            size="xs"
            onClick={() => setNewFileOpen(true)}
          >
            <FilePlus className="size-3" aria-hidden="true" />
            {t('homeFiles.newFile')}
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="xs"
            disabled={isUploading}
            isLoading={isUploading}
            onClick={() => uploadInputRef.current?.click()}
          >
            <Upload className="size-3" aria-hidden="true" />
            {isUploading
              ? t('homeFiles.uploading')
              : t('homeFiles.uploadFiles')}
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="xs"
            aria-label={t('common.refresh')}
            title={t('common.refresh')}
            onClick={handleRefresh}
            disabled={listQuery.isFetching}
          >
            <RefreshCw
              className={cn('size-3', listQuery.isFetching && 'animate-spin')}
              aria-hidden="true"
            />
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="xs"
            aria-label={t('homeFiles.openFolder')}
            title={t('homeFiles.openFolder')}
            onClick={() => void handleOpenFolder()}
          >
            <FolderOpen className="size-3" aria-hidden="true" />
          </Button>
        </div>
      </div>

      {openFolderError ? (
        <div
          role="alert"
          className="flex items-center justify-between gap-2 rounded-md border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          <span className="min-w-0 truncate">{openFolderError}</span>
          <button
            type="button"
            aria-label={t('common.dismiss')}
            onClick={() => setOpenFolderError(null)}
            className="shrink-0 rounded-sm p-0.5 text-[var(--status-danger-text)]/80 hover:bg-[hsl(var(--destructive)/0.12)] hover:text-[var(--status-danger-text)]"
          >
            <X className="size-3.5" aria-hidden="true" />
          </button>
        </div>
      ) : null}

      {uploadError ? (
        <div
          role="alert"
          className="flex items-center justify-between gap-2 rounded-md border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          <span className="min-w-0 truncate">{uploadError}</span>
          <button
            type="button"
            aria-label={t('common.dismiss')}
            onClick={() => setUploadError(null)}
            className="shrink-0 rounded-sm p-0.5 text-[var(--status-danger-text)]/80 hover:bg-[hsl(var(--destructive)/0.12)] hover:text-[var(--status-danger-text)]"
          >
            <X className="size-3.5" aria-hidden="true" />
          </button>
        </div>
      ) : null}

      {uploadStatus ? (
        <div
          role="status"
          className="flex items-center justify-between gap-2 rounded-md border border-[var(--border-subtle)] bg-[hsl(var(--primary)/0.08)] px-3 py-1.5 text-xs text-foreground"
        >
          <span className="min-w-0 truncate">{uploadStatus}</span>
          <button
            type="button"
            data-testid="group-upload-status-dismiss"
            aria-label={t('common.dismiss')}
            onClick={() => setUploadStatus(null)}
            className="shrink-0 rounded-sm p-0.5 text-muted-foreground hover:bg-[var(--surface-control-hover)] hover:text-foreground"
          >
            <X className="size-3.5" aria-hidden="true" />
          </button>
        </div>
      ) : null}

      {listQuery.error ? (
        <div
          role="alert"
          className="rounded-md border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          {t('homeFiles.loadError')}:{' '}
          {listQuery.error instanceof Error
            ? listQuery.error.message
            : String(listQuery.error)}
        </div>
      ) : null}

      <div className="bot-home-files-grid-host flex min-h-0 flex-1 flex-col">
        <div
          data-testid="group-home-files-dropzone"
          onDragOver={handleDragOver}
          onDragLeave={handleDragLeave}
          onDrop={handleDrop}
          className={cn(
            'bot-home-files-grid relative min-h-0 flex-1 border-t border-[var(--border-subtle)] transition-colors',
            isDraggingFiles &&
              'rounded-lg ring-2 ring-[var(--color-accent)] ring-offset-2 ring-offset-[var(--surface-content)]'
          )}
        >
          {isDraggingFiles ? (
            <div className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded-lg border-2 border-dashed border-[var(--color-accent)] bg-[hsl(var(--primary)/0.06)] text-xs font-medium text-foreground">
              {t('homeFiles.uploadDropHint')}
            </div>
          ) : null}

          <aside
            data-testid="group-home-file-tree"
            aria-label={t('groups.files.treeAria')}
            className="bot-home-files-tree-pane h-full min-h-0 overflow-hidden py-2 pr-2"
          >
            <HomeFileTree
              entries={listQuery.data ?? []}
              selectedPath={selectedPath}
              onSelectFile={handleSelectFile}
              isLoading={listQuery.isLoading}
            />
          </aside>

          <div className="flex h-full min-h-0 min-w-0 flex-col">
            <HomeFileEditor
              relativePath={selectedPath}
              workspacePath={homePath ?? null}
              file={fileQuery.data}
              isLoading={fileQuery.isLoading}
              error={fileQuery.error instanceof Error ? fileQuery.error : null}
              isSaving={saveFile.isPending}
              saveError={
                saveFile.error instanceof Error ? saveFile.error : null
              }
              onSave={handleSaveFile}
              canDelete={false}
            />
          </div>
        </div>
      </div>

      <NewHomeFileDialog
        botId={groupId}
        open={newFileOpen}
        onOpenChange={setNewFileOpen}
        onSaveFile={handleCreateFile}
        isSaving={saveFile.isPending}
        onCreated={(createdPath) => {
          setSelectedPath(normalizeRelativePath(createdPath));
        }}
      />
    </section>
  );
}
