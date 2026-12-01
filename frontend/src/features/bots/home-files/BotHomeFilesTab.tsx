import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  FilePlus,
  FolderGit2,
  FolderOpen,
  RefreshCw,
  Upload,
} from 'lucide-react';
import type { BotRecord } from 'shared/types';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';
import { BundleTransferBar } from './BundleTransferBar';
import { HomeFileEditor } from './HomeFileEditor';
import { HomeFileTree } from './HomeFileTree';
import { findDefaultFilePath, normalizeRelativePath } from './homeFileMeta';
import { NewHomeFileDialog } from './NewHomeFileDialog';
import {
  useBotHomeFileContent,
  useBotHomeFileList,
  useDeleteBotHomeFile,
  useSaveBotHomeFile,
} from './useBotHomeFiles';

const MAX_UPLOAD_BYTES = 2 * 1024 * 1024;

function sanitizeUploadedFileName(rawName: string): string {
  const leaf = rawName.replaceAll('\\', '/').split('/').pop() ?? rawName;
  const cleaned = leaf.replace(/^\.+/, '').trim();
  return cleaned || `upload-${Date.now()}.txt`;
}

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
  const { t } = useTranslation('bots');
  const transport = useBackendTransport();
  const uploadInputRef = useRef<HTMLInputElement | null>(null);

  const [uncontrolledPath, setUncontrolledPath] = useState<string | null>(
    initialSelectedPath ? normalizeRelativePath(initialSelectedPath) : null
  );
  const [editorDirty, setEditorDirty] = useState(false);
  const [pendingSwitchPath, setPendingSwitchPath] = useState<string | null>(
    null
  );
  const [pendingDeletePath, setPendingDeletePath] = useState<string | null>(
    null
  );
  const [newFileOpen, setNewFileOpen] = useState(false);
  const [openFolderError, setOpenFolderError] = useState<string | null>(null);
  const [isDraggingFiles, setIsDraggingFiles] = useState(false);
  const [isUploading, setIsUploading] = useState(false);
  const [uploadStatus, setUploadStatus] = useState<string | null>(null);
  const [uploadError, setUploadError] = useState<string | null>(null);

  const selectedPath =
    controlledSelectedPath !== undefined
      ? controlledSelectedPath
      : uncontrolledPath;

  const commitSelectedPath = useCallback(
    (nextPath: string | null) => {
      const normalized = nextPath ? normalizeRelativePath(nextPath) : null;
      if (controlledSelectedPath === undefined) {
        setUncontrolledPath(normalized);
      }
      if (normalized) {
        onSelectPath?.(normalized);
      }
    },
    [controlledSelectedPath, onSelectPath]
  );

  const requestSelectPath = useCallback(
    (nextPath: string) => {
      const normalized = normalizeRelativePath(nextPath);
      if (normalized === selectedPath) return;
      if (editorDirty) {
        setPendingSwitchPath(normalized);
        return;
      }
      commitSelectedPath(normalized);
    },
    [commitSelectedPath, editorDirty, selectedPath]
  );

  useEffect(() => {
    setEditorDirty(false);
    setPendingSwitchPath(null);
    setPendingDeletePath(null);
    setOpenFolderError(null);
    setUploadStatus(null);
    setUploadError(null);
  }, [botId]);

  useEffect(() => {
    if (initialSelectedPath && controlledSelectedPath === undefined) {
      setUncontrolledPath(normalizeRelativePath(initialSelectedPath));
    }
  }, [initialSelectedPath, controlledSelectedPath]);

  const fileListQuery = useBotHomeFileList(botId);
  const fileContentQuery = useBotHomeFileContent(botId, selectedPath);
  const saveMutation = useSaveBotHomeFile(botId);
  const deleteMutation = useDeleteBotHomeFile(botId);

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
      commitSelectedPath(defaultPath);
    }
  }, [commitSelectedPath, fileListQuery.data, selectedPath]);

  const displayHomePath =
    homePath ??
    (botSlug ? `~/.dimo/bots/${botSlug}/` : `~/.dimo/bots/${botId}/`);

  const handleRefresh = () => {
    void fileListQuery.refetch();
    if (selectedPath) {
      void fileContentQuery.refetch();
    }
  };

  const handleOpenFolder = async () => {
    setOpenFolderError(null);
    try {
      await transport.call('reveal_in_file_manager', {
        path: homePath ?? displayHomePath,
      });
    } catch (error) {
      setOpenFolderError(
        error instanceof Error ? error.message : t('homeFiles.openFolderError')
      );
    }
  };

  const handleSaveFile = async (relativePath: string, content: string) => {
    await saveMutation.mutateAsync({ relativePath, content });
  };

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
            setUploadError(
              t('homeFiles.uploadTooLarge', { name: file.name })
            );
            continue;
          }
          const content = await file.text();
          const relativePath = `collection/${sanitizeUploadedFileName(file.name)}`;
          await saveMutation.mutateAsync({ relativePath, content });
          uploadedCount += 1;
          lastPath = relativePath;
        }
        if (uploadedCount > 0) {
          setUploadStatus(
            t('homeFiles.uploadSuccess', { count: uploadedCount })
          );
          if (lastPath && !editorDirty) {
            commitSelectedPath(lastPath);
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
    [commitSelectedPath, editorDirty, saveMutation, t]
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

  const handleDiscardAndSwitch = () => {
    if (pendingSwitchPath) {
      setEditorDirty(false);
      commitSelectedPath(pendingSwitchPath);
    }
    setPendingSwitchPath(null);
  };

  return (
    <section
      aria-label={t('homeFiles.title')}
      className={cn(
        'settings-surface flex h-full min-h-[460px] flex-col gap-3 rounded-lg p-3 text-foreground',
        className
      )}
    >
      <div className="flex flex-wrap items-start justify-between gap-2 pb-1">
        <div className="flex min-w-0 items-center gap-2">
          <span className="grid size-7 shrink-0 place-items-center rounded-md bg-[var(--surface-control)] text-muted-foreground">
            <FolderGit2 className="size-4" aria-hidden="true" />
          </span>
          <div className="min-w-0">
            <h2 className="text-sm font-semibold text-foreground">
              {t('homeFiles.title')}
            </h2>
            <p className="truncate font-mono text-2xs text-muted-foreground">
              {displayHomePath}
            </p>
          </div>
        </div>

        <div className="flex flex-wrap items-start justify-end gap-1.5">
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
            size="sm"
            onClick={() => setNewFileOpen(true)}
          >
            <FilePlus className="size-3.5" aria-hidden="true" />
            {t('homeFiles.newFile')}
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={isUploading}
            isLoading={isUploading}
            onClick={() => uploadInputRef.current?.click()}
          >
            <Upload className="size-3.5" aria-hidden="true" />
            {isUploading ? t('homeFiles.uploading') : t('homeFiles.uploadFiles')}
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={() => void handleOpenFolder()}
          >
            <FolderOpen className="size-3.5" aria-hidden="true" />
            {t('homeFiles.openFolder')}
          </Button>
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
              aria-hidden="true"
            />
            {t('common.refresh')}
          </Button>
          <BundleTransferBar
            botId={botId}
            botSlug={botSlug}
            onImportedBot={onImportedBot}
          />
        </div>
      </div>

      {openFolderError ? (
        <div
          role="alert"
          className="rounded-md border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          {openFolderError}
        </div>
      ) : null}

      {uploadError ? (
        <div
          role="alert"
          className="rounded-md border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          {uploadError}
        </div>
      ) : null}

      {uploadStatus ? (
        <div
          role="status"
          className="rounded-md border border-[var(--border-subtle)] bg-[hsl(var(--primary)/0.08)] px-3 py-1.5 text-xs text-foreground"
        >
          {uploadStatus}
        </div>
      ) : null}

      {fileListQuery.error ? (
        <div
          role="alert"
          className="rounded-md border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          {t('homeFiles.loadError')}: {fileListQuery.error.message}
        </div>
      ) : null}

      <div
        data-testid="home-files-dropzone"
        onDragOver={handleDragOver}
        onDragLeave={handleDragLeave}
        onDrop={handleDrop}
        className={cn(
          'relative grid min-h-0 flex-1 grid-cols-1 gap-3 rounded-lg transition-colors md:grid-cols-[260px_minmax(0,1fr)]',
          isDraggingFiles &&
            'ring-2 ring-[var(--color-accent)] ring-offset-2 ring-offset-[var(--surface-content)]'
        )}
      >
        {isDraggingFiles ? (
          <div className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded-lg border-2 border-dashed border-[var(--color-accent)] bg-[hsl(var(--primary)/0.06)] text-xs font-medium text-foreground">
            {t('homeFiles.uploadDropHint')}
          </div>
        ) : null}

        <aside className="min-h-[220px] rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-sidebar)] p-2">
          <HomeFileTree
            entries={fileListQuery.data ?? []}
            selectedPath={selectedPath}
            onSelectFile={requestSelectPath}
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
            isDeleting={deleteMutation.isPending}
            deleteError={deleteMutation.error}
            onRequestDelete={(path) => setPendingDeletePath(path)}
            onDirtyChange={setEditorDirty}
          />
        </div>
      </div>

      <NewHomeFileDialog
        botId={botId}
        open={newFileOpen}
        onOpenChange={setNewFileOpen}
        onCreated={(createdPath) => {
          setEditorDirty(false);
          commitSelectedPath(createdPath);
        }}
      />

      <Dialog
        open={pendingSwitchPath !== null}
        onOpenChange={(open) => {
          if (!open) setPendingSwitchPath(null);
        }}
      >
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>{t('homeFiles.unsavedTitle')}</DialogTitle>
            <DialogDescription>
              {t('homeFiles.unsavedDescription', { path: selectedPath ?? '' })}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button type="button" variant="secondary" size="sm" onClick={() => setPendingSwitchPath(null)}>
              {t('homeFiles.unsavedStay')}
            </Button>
            <Button type="button" variant="destructive" size="sm" onClick={handleDiscardAndSwitch}>
              {t('homeFiles.unsavedDiscard')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog
        open={pendingDeletePath !== null}
        onOpenChange={(open) => {
          if (!open && !deleteMutation.isPending) {
            setPendingDeletePath(null);
          }
        }}
      >
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>{t('homeFiles.deleteTitle')}</DialogTitle>
            <DialogDescription>
              {t('homeFiles.deleteDescription', {
                path: pendingDeletePath ?? '',
              })}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              type="button"
              variant="secondary"
              size="sm"
              disabled={deleteMutation.isPending}
              onClick={() => setPendingDeletePath(null)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="button"
              variant="destructive"
              size="sm"
              data-testid="home-file-delete-confirm-btn"
              isLoading={deleteMutation.isPending}
              disabled={deleteMutation.isPending}
              onClick={() => {
                const targetPath = pendingDeletePath;
                if (!targetPath) return;
                void (async () => {
                  try {
                    await deleteMutation.mutateAsync({
                      relativePath: targetPath,
                    });
                    setEditorDirty(false);
                    setPendingDeletePath(null);
                    if (selectedPath === targetPath) {
                      const remaining = (fileListQuery.data ?? []).filter(
                        (entry) =>
                          !entry.isDir &&
                          normalizeRelativePath(entry.relativePath) !==
                            targetPath
                      );
                      const fallback =
                        remaining.length > 0
                          ? findDefaultFilePath(remaining)
                          : null;
                      commitSelectedPath(fallback);
                    }
                  } catch {
                    setPendingDeletePath(null);
                  }
                })();
              }}
            >
              {deleteMutation.isPending
                ? t('homeFiles.deleting')
                : t('homeFiles.deleteConfirm')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </section>
  );
}
