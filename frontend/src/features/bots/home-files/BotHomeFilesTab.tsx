import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { useTranslation } from 'react-i18next';
import {
  Download,
  FilePlus,
  FolderOpen,
  MoreVertical,
  RefreshCw,
  Upload,
  X,
} from 'lucide-react';
import type { BotRecord } from 'shared/types';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import '@/features/collaboration/collaboration.css';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';
import {
  BundleTransferBar,
  type BundleTransferPanel,
} from './BundleTransferBar';
import { HomeFileEditor } from './HomeFileEditor';
import { HomeFileTree } from './HomeFileTree';
import {
  findDefaultFilePath,
  isDeletableHomeFile,
  normalizeRelativePath,
} from './homeFileMeta';
import { NewHomeFileDialog } from './NewHomeFileDialog';
import {
  useBotHomeFileContent,
  useBotHomeFileList,
  useDeleteBotHomeFile,
  useSaveBotHomeFile,
} from './useBotHomeFiles';

export const MAX_UPLOAD_BYTES = 2 * 1024 * 1024;
const BINARY_INSPECTION_SAMPLE_BYTES = 8192;

const BLOCKED_BINARY_EXTENSIONS = new Set([
  '.pdf',
  '.png',
  '.jpg',
  '.jpeg',
  '.gif',
  '.webp',
  '.bmp',
  '.ico',
  '.tif',
  '.tiff',
  '.avif',
  '.heic',
  '.psd',
  '.zip',
  '.gz',
  '.tgz',
  '.tar',
  '.bz2',
  '.xz',
  '.7z',
  '.rar',
  '.zst',
  '.exe',
  '.dll',
  '.so',
  '.dylib',
  '.bin',
  '.dmg',
  '.pkg',
  '.msi',
  '.deb',
  '.rpm',
  '.apk',
  '.app',
  '.wasm',
  '.o',
  '.a',
  '.class',
  '.pyc',
  '.mp4',
  '.mov',
  '.avi',
  '.mkv',
  '.webm',
  '.flv',
  '.wmv',
  '.m4v',
  '.mp3',
  '.wav',
  '.flac',
  '.ogg',
  '.aac',
  '.m4a',
  '.wma',
  '.opus',
  '.doc',
  '.docx',
  '.xls',
  '.xlsx',
  '.ppt',
  '.pptx',
  '.odt',
  '.ods',
  '.odp',
  '.epub',
  '.ttf',
  '.otf',
  '.woff',
  '.woff2',
  '.eot',
  '.sqlite',
  '.sqlite3',
  '.db',
  '.parquet',
  '.arrow',
]);

const ALLOWED_TEXT_EXTENSIONS = new Set([
  '.ts',
  '.tsx',
  '.mts',
  '.cts',
  '.js',
  '.jsx',
  '.mjs',
  '.cjs',
  '.md',
  '.mdx',
  '.txt',
  '.json',
  '.jsonc',
  '.yaml',
  '.yml',
  '.toml',
  '.ini',
  '.conf',
  '.cfg',
  '.env',
  '.xml',
  '.html',
  '.htm',
  '.css',
  '.scss',
  '.less',
  '.svg',
  '.sql',
  '.graphql',
  '.gql',
  '.rs',
  '.py',
  '.go',
  '.java',
  '.kt',
  '.swift',
  '.c',
  '.cc',
  '.cpp',
  '.h',
  '.hpp',
  '.cs',
  '.rb',
  '.php',
  '.sh',
  '.bash',
  '.zsh',
  '.ps1',
  '.bat',
  '.cmd',
  '.csv',
  '.tsv',
  '.log',
  '.gitignore',
  '.dockerignore',
  '.editorconfig',
  '.prettierrc',
  '.eslintrc',
  'dockerfile',
  'makefile',
  'readme',
  'license',
]);

const ALLOWED_APPLICATION_TEXT_MIMES = new Set([
  'application/json',
  'application/ld+json',
  'application/xml',
  'application/xhtml+xml',
  'application/javascript',
  'application/x-javascript',
  'application/typescript',
  'application/x-typescript',
  'application/yaml',
  'application/x-yaml',
  'application/toml',
  'application/sql',
  'application/graphql',
  'application/x-sh',
  'application/x-shellscript',
  'application/x-httpd-php',
  'application/csv',
]);

function getLowerLeaf(fileName: string): string {
  return (
    fileName.replaceAll('\\', '/').split('/').pop() ?? fileName
  ).toLowerCase();
}

function getLowerExtension(fileName: string): string {
  const leaf = getLowerLeaf(fileName);
  const dotIdx = leaf.lastIndexOf('.');
  if (dotIdx <= 0) return '';
  return leaf.slice(dotIdx);
}

function isAllowedTextFileName(fileName: string): boolean {
  const leaf = getLowerLeaf(fileName);
  if (ALLOWED_TEXT_EXTENSIONS.has(leaf) || leaf.startsWith('.env.')) {
    return true;
  }
  const ext = getLowerExtension(fileName);
  return Boolean(ext && ALLOWED_TEXT_EXTENSIONS.has(ext));
}

function isBlockedBinaryMetadata(file: File): boolean {
  const ext = getLowerExtension(file.name);
  if (ext && BLOCKED_BINARY_EXTENSIONS.has(ext)) {
    return true;
  }

  // Known text extensions/filenames (e.g. .ts misreported as video/mp2t,
  // .toml/.rs/.env reported as application/octet-stream) defer to byte-level
  // NUL + fatal UTF-8 inspection so valid text passes and spoofed binaries fail.
  if (isAllowedTextFileName(file.name)) {
    return false;
  }

  const mime = file.type.trim().toLowerCase().split(';')[0] ?? '';
  if (!mime || mime === 'application/octet-stream') {
    return false;
  }
  if (
    mime.startsWith('text/') ||
    mime === 'image/svg+xml' ||
    mime.endsWith('+json') ||
    mime.endsWith('+xml') ||
    ALLOWED_APPLICATION_TEXT_MIMES.has(mime)
  ) {
    return false;
  }
  if (
    mime.startsWith('image/') ||
    mime.startsWith('audio/') ||
    mime.startsWith('video/') ||
    mime.startsWith('font/') ||
    mime.startsWith('model/') ||
    mime.startsWith('application/')
  ) {
    return true;
  }
  return false;
}

function containsBinaryBytes(bytes: Uint8Array): boolean {
  const sampleLen = Math.min(bytes.length, BINARY_INSPECTION_SAMPLE_BYTES);
  if (sampleLen === 0) return false;
  let suspiciousControlCount = 0;
  for (let i = 0; i < sampleLen; i += 1) {
    const byte = bytes[i];
    if (byte === 0x00) {
      return true;
    }
    if (byte < 0x09 || (byte > 0x0d && byte < 0x20)) {
      suspiciousControlCount += 1;
    }
  }
  return suspiciousControlCount / sampleLen > 0.1;
}

export async function readValidatedUtf8TextFile(
  file: File
): Promise<string | null> {
  if (isBlockedBinaryMetadata(file)) {
    return null;
  }

  if (typeof file.arrayBuffer === 'function') {
    const buffer = await file.arrayBuffer();
    const bytes = new Uint8Array(buffer);
    if (containsBinaryBytes(bytes)) {
      return null;
    }
    try {
      return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    } catch {
      return null;
    }
  }

  const text = await file.text();
  if (text.includes('\u0000')) {
    return null;
  }
  return text;
}

export function sanitizeUploadedFileName(rawName: string): string {
  const leaf = rawName.replaceAll('\\', '/').split('/').pop() ?? rawName;
  const cleaned = leaf.replace(/^\.+/, '').trim();
  return cleaned || `upload-${Date.now()}.txt`;
}

export interface BotHomeFilesTabProps {
  botId: string;
  botSlug?: string;
  homePath?: string;
  headerTitle?: ReactNode;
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
  headerTitle,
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
  const [newFileOpen, setNewFileOpen] = useState(false);
  const [bundlePanel, setBundlePanel] = useState<BundleTransferPanel | null>(
    null
  );
  const [openFolderError, setOpenFolderError] = useState<string | null>(null);
  const [isDraggingFiles, setIsDraggingFiles] = useState(false);
  const [isUploading, setIsUploading] = useState(false);
  const [uploadStatus, setUploadStatus] = useState<string | null>(null);
  const [uploadError, setUploadError] = useState<string | null>(null);
  const [pendingDeletePath, setPendingDeletePath] = useState<string | null>(
    null
  );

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

  const fileListQuery = useBotHomeFileList(botId);
  const fileContentQuery = useBotHomeFileContent(botId, selectedPath);
  const saveMutation = useSaveBotHomeFile(botId);
  const deleteMutation = useDeleteBotHomeFile(botId);
  const resetSaveMutation = saveMutation.reset;
  const resetDeleteMutation = deleteMutation.reset;

  const requestSelectPath = useCallback(
    (nextPath: string) => {
      const normalized = normalizeRelativePath(nextPath);
      if (normalized === selectedPath) return;
      resetSaveMutation();
      commitSelectedPath(normalized);
    },
    [commitSelectedPath, resetSaveMutation, selectedPath]
  );

  useEffect(() => {
    setBundlePanel(null);
    setOpenFolderError(null);
    setUploadStatus(null);
    setUploadError(null);
    setPendingDeletePath(null);
    resetSaveMutation();
    resetDeleteMutation();
  }, [botId, resetDeleteMutation, resetSaveMutation]);

  useEffect(() => {
    resetSaveMutation();
  }, [selectedPath, resetSaveMutation]);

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
    if (initialSelectedPath && controlledSelectedPath === undefined) {
      setUncontrolledPath(normalizeRelativePath(initialSelectedPath));
    }
  }, [initialSelectedPath, controlledSelectedPath]);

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

  const resolvedHomePath = homePath?.trim() ?? '';

  const handleRefresh = () => {
    void fileListQuery.refetch();
    if (selectedPath) {
      void fileContentQuery.refetch();
    }
  };

  const handleOpenFolder = async () => {
    if (!resolvedHomePath) {
      setOpenFolderError(t('homeFiles.openFolderError'));
      return;
    }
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
      await saveMutation.mutateAsync({ relativePath, content });
    },
    [saveMutation]
  );

  const canDeleteSelected = Boolean(
    selectedPath &&
      isDeletableHomeFile(selectedPath, fileContentQuery.data?.content)
  );

  const handleConfirmDelete = async () => {
    if (!pendingDeletePath) return;
    const targetPath = pendingDeletePath;
    try {
      await deleteMutation.mutateAsync({ relativePath: targetPath });
      setPendingDeletePath(null);
      if (selectedPath === targetPath) {
        const remaining = (fileListQuery.data ?? []).filter(
          (entry) => normalizeRelativePath(entry.relativePath) !== targetPath
        );
        commitSelectedPath(findDefaultFilePath(remaining));
      }
    } catch {
      // Mutation error renders inline inside the confirmation dialog.
    }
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
          await saveMutation.mutateAsync({ relativePath, content });
          uploadedCount += 1;
          lastPath = relativePath;
        }
        if (uploadedCount > 0) {
          setUploadStatus(
            t('homeFiles.uploadSuccess', { count: uploadedCount })
          );
          if (lastPath) {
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
    [commitSelectedPath, saveMutation, t]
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
      aria-label={t('homeFiles.title')}
      className={cn(
        'flex h-full min-h-0 flex-1 flex-col gap-2.5 text-foreground',
        className
      )}
    >
      <div
        data-testid="bot-files-header"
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
            disabled={fileListQuery.isFetching}
          >
            <RefreshCw
              className={cn(
                'size-3',
                fileListQuery.isFetching && 'animate-spin'
              )}
              aria-hidden="true"
            />
          </Button>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button
                type="button"
                variant="secondary"
                size="xs"
                aria-label={t('homeFiles.moreActions')}
                title={t('homeFiles.moreActions')}
                data-testid="home-files-more-actions"
              >
                <MoreVertical className="size-3" aria-hidden="true" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuItem
                disabled={!resolvedHomePath}
                onSelect={() => void handleOpenFolder()}
              >
                <FolderOpen className="size-3.5" aria-hidden="true" />
                {t('homeFiles.openFolder')}
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem onSelect={() => setBundlePanel('import')}>
                <Upload className="size-3.5" aria-hidden="true" />
                {t('homeFiles.bundle.importTrigger')}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => setBundlePanel('export')}>
                <Download className="size-3.5" aria-hidden="true" />
                {t('homeFiles.bundle.exportTrigger')}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      </div>

      <BundleTransferBar
        botId={botId}
        botSlug={botSlug}
        activePanel={bundlePanel}
        onClose={() => setBundlePanel(null)}
        onImportedBot={onImportedBot}
      />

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
            data-testid="upload-status-dismiss"
            aria-label={t('common.dismiss')}
            onClick={() => setUploadStatus(null)}
            className="shrink-0 rounded-sm p-0.5 text-muted-foreground hover:bg-[var(--surface-control-hover)] hover:text-foreground"
          >
            <X className="size-3.5" aria-hidden="true" />
          </button>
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

      <div className="bot-home-files-grid-host flex min-h-0 flex-1 flex-col">
        <div
          data-testid="home-files-dropzone"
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
            data-testid="home-files-tree-pane"
            className="bot-home-files-tree-pane h-full min-h-0 overflow-hidden py-2 pr-2"
          >
            <HomeFileTree
              entries={fileListQuery.data ?? []}
              selectedPath={selectedPath}
              onSelectFile={requestSelectPath}
              isLoading={fileListQuery.isLoading}
            />
          </aside>

          <div className="flex h-full min-h-0 min-w-0 flex-col">
            <HomeFileEditor
              relativePath={selectedPath}
              workspacePath={homePath ?? null}
              file={fileContentQuery.data}
              isLoading={fileContentQuery.isLoading}
              error={fileContentQuery.error}
              isSaving={saveMutation.isPending}
              saveError={saveMutation.error}
              onSave={handleSaveFile}
              canDelete={canDeleteSelected}
              isDeleting={deleteMutation.isPending}
              onRequestDelete={() => {
                if (!selectedPath) return;
                resetDeleteMutation();
                setPendingDeletePath(selectedPath);
              }}
            />
          </div>
        </div>
      </div>

      <NewHomeFileDialog
        botId={botId}
        open={newFileOpen}
        onOpenChange={setNewFileOpen}
        onCreated={(createdPath) => {
          commitSelectedPath(createdPath);
        }}
      />

      <Dialog
        open={Boolean(pendingDeletePath)}
        onOpenChange={(open) => {
          if (!open && !deleteMutation.isPending) {
            setPendingDeletePath(null);
            resetDeleteMutation();
          }
        }}
      >
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>{t('homeFiles.deleteTitle')}</DialogTitle>
            <DialogDescription>
              {t('homeFiles.deleteDescription', {
                path: pendingDeletePath ?? '',
              })}
            </DialogDescription>
          </DialogHeader>
          {deleteMutation.error ? (
            <p
              role="alert"
              className="rounded-md bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
            >
              {t('homeFiles.deleteError')}: {deleteMutation.error.message}
            </p>
          ) : null}
          <DialogFooter>
            <Button
              type="button"
              variant="secondary"
              size="sm"
              disabled={deleteMutation.isPending}
              onClick={() => {
                setPendingDeletePath(null);
                resetDeleteMutation();
              }}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="button"
              variant="destructive"
              size="sm"
              data-testid="home-file-delete-confirm"
              isLoading={deleteMutation.isPending}
              onClick={() => void handleConfirmDelete()}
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
