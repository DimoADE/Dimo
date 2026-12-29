import { useCallback, useEffect, useRef, useState } from 'react';
import type { RefObject } from 'react';
import { useTranslation } from 'react-i18next';
import type { EditorType } from 'shared/types';
import { toast } from '@/components/ui/toast';
import { ConfirmDialog } from '@/components/dialogs';
import { writeClipboardViaBridge } from '@/vscode/bridge';
import { desktopApi, fileTreeApi } from '../../../lib/api';
import type { FileTreeNode } from '../file-tree-types';
import {
  buildFileTreeDeleteConfirmation,
  buildNewFileTreeItemRelativePath,
  compareFileTreeNames,
  deriveFileTreeKeyboardAction,
  ensureFileTreeParentFolderExpanded,
  getFileTreeAbsoluteClipboardText,
  getFileTreeInlineNewInputConfig,
  getFileTreeRelativeClipboardText,
  isImagePath,
  type FileTreeLazyListing,
} from '../file-tree-utils';
import {
  collectAncestorDirectoryPaths,
  getParentDirectoryPath,
  isInvalidFileTreeItemName,
  isInvalidFileTreeRelativePath,
  remapLazyListingPaths,
  remapPathSet,
} from './fileTreePathHelpers';
import {
  createFileTreeUndoManager,
  type FileTreeUndoManager,
} from './fileTreeUndoRedo';
import type { LoadLazyDirectoryChildrenResult } from './useFileTreeLazyLoading';

const MAX_UNDO_TRASH_TEXT_BYTES = 256 * 1024;

const sharedFileTreeUndoManager = createFileTreeUndoManager(50);
const undoStateListeners = new Set<() => void>();

function notifyUndoStateListeners() {
  undoStateListeners.forEach((listener) => listener());
}

export function getFileTreeUndoManager(): FileTreeUndoManager {
  return sharedFileTreeUndoManager;
}

export function clearFileTreeUndoHistory(workspacePath: string): void {
  sharedFileTreeUndoManager.clear(workspacePath);
  notifyUndoStateListeners();
}

export interface FileTreeBatchTrashItem {
  path: string;
  isFolder: boolean;
}

export function deduplicateFileTreeTrashItems(
  items: readonly FileTreeBatchTrashItem[]
): FileTreeBatchTrashItem[] {
  const byPath = new Map<string, FileTreeBatchTrashItem>();
  for (const item of items) {
    const normalizedPath = item.path.replace(/^\/+|\/+$/g, '');
    if (!normalizedPath) {
      continue;
    }
    const existing = byPath.get(normalizedPath);
    if (!existing) {
      byPath.set(normalizedPath, {
        path: normalizedPath,
        isFolder: item.isFolder,
      });
    } else if (item.isFolder && !existing.isFolder) {
      byPath.set(normalizedPath, {
        path: normalizedPath,
        isFolder: true,
      });
    }
  }

  const sorted = Array.from(byPath.values()).sort((a, b) => {
    const depthDiff = a.path.split('/').length - b.path.split('/').length;
    if (depthDiff !== 0) {
      return depthDiff;
    }
    return compareFileTreeNames(a.path, b.path);
  });

  const kept: FileTreeBatchTrashItem[] = [];
  for (const candidate of sorted) {
    const coveredByAncestor = kept.some(
      (ancestor) =>
        ancestor.isFolder && candidate.path.startsWith(`${ancestor.path}/`)
    );
    if (!coveredByAncestor) {
      kept.push(candidate);
    }
  }

  return kept;
}

function dropPathsFromLazyListing(
  current: FileTreeLazyListing,
  removedPaths: readonly string[]
): FileTreeLazyListing {
  if (removedPaths.length === 0) {
    return current;
  }

  const matchesRemoved = (path: string) =>
    removedPaths.some(
      (removed) => path === removed || path.startsWith(`${removed}/`)
    );

  const drop = (paths: Set<string>) =>
    new Set(Array.from(paths).filter((path) => !matchesRemoved(path)));

  let nextDirectoryPages = current.directoryPages;
  if (current.directoryPages) {
    nextDirectoryPages = {};
    for (const [dirPath, pageInfo] of Object.entries(current.directoryPages)) {
      if (!dirPath || !matchesRemoved(dirPath)) {
        nextDirectoryPages[dirPath] = pageInfo;
      }
    }
  }

  return {
    files: drop(current.files),
    directories: drop(current.directories),
    gitignoredFiles: drop(current.gitignoredFiles),
    gitignoredDirectories: drop(current.gitignoredDirectories),
    loadableDirectories: drop(current.loadableDirectories),
    loadedDirectories: drop(current.loadedDirectories),
    ...(nextDirectoryPages ? { directoryPages: nextDirectoryPages } : {}),
  };
}

function getUtf8ByteLength(value: string): number {
  if (typeof TextEncoder !== 'undefined') {
    return new TextEncoder().encode(value).byteLength;
  }
  return value.length * 2;
}

export interface UseFileTreeItemActionsOptions {
  workspacePath: string;
  configuredEditorType: EditorType;
  panelRef: RefObject<HTMLElement | null>;
  selectedNodePath: string | null;
  selectedNodeType: 'file' | 'folder' | null;
  setSelectedNodePath: (path: string | null) => void;
  setSelectedNodeType: (type: 'file' | 'folder' | null) => void;
  resolvePath: (relativePath: string) => string;
  setExpandedFolders: (
    update: Set<string> | ((previous: Set<string>) => Set<string>)
  ) => void;
  setLazyListing: (
    update:
      | FileTreeLazyListing
      | ((previous: FileTreeLazyListing) => FileTreeLazyListing)
  ) => void;
  loadLazyDirectoryChildren: (
    path: string,
    options?: { force?: boolean }
  ) => Promise<LoadLazyDirectoryChildrenResult>;
  closePreview: () => void;
  onRefreshFiles?: () => void;
  onRenamePath?: (oldPath: string, newPath: string) => void;
  onOpenInExternalEditor?: (
    relativePath: string,
    editorType: EditorType
  ) => void | Promise<void>;
  selectedPaths?: ReadonlySet<string>;
  onClearSelection?: () => void;
  onOpenInTerminal?: (relativePath: string) => void;
  onGitStageFile?: (relativePath: string) => Promise<void>;
  onGitUnstageFile?: (relativePath: string) => Promise<void>;
  onGitDiscardFile?: (relativePath: string) => Promise<void>;
  gitStatusMap?: ReadonlyMap<string, string>;
}

interface WorkspaceUndoBindings {
  resolvePath: (relativePath: string) => string;
  setExpandedFolders: UseFileTreeItemActionsOptions['setExpandedFolders'];
  setLazyListing: UseFileTreeItemActionsOptions['setLazyListing'];
  setSelectedNodePath: (path: string | null) => void;
  setSelectedNodeType: (type: 'file' | 'folder' | null) => void;
  loadLazyDirectoryChildren: UseFileTreeItemActionsOptions['loadLazyDirectoryChildren'];
  closePreview: () => void;
  onRefreshFiles?: () => void;
  onRenamePath?: (oldPath: string, newPath: string) => void;
  onClearSelection?: () => void;
}

const latestWorkspaceUndoBindings = new Map<string, WorkspaceUndoBindings>();

export function useFileTreeItemActions({
  workspacePath,
  configuredEditorType,
  panelRef,
  selectedNodePath,
  selectedNodeType,
  setSelectedNodePath,
  setSelectedNodeType,
  resolvePath,
  setExpandedFolders,
  setLazyListing,
  loadLazyDirectoryChildren,
  closePreview,
  onRefreshFiles,
  onRenamePath,
  onOpenInExternalEditor,
  selectedPaths,
  onClearSelection,
  onOpenInTerminal,
  onGitStageFile,
  onGitUnstageFile,
  onGitDiscardFile,
}: UseFileTreeItemActionsOptions) {
  const { t } = useTranslation(['panels', 'common']);

  const [newFileParent, setNewFileParent] = useState<string | null>(null);
  const [newFileName, setNewFileName] = useState('');
  const [newFileError, setNewFileError] = useState<string | null>(null);
  const [newFolderParent, setNewFolderParent] = useState<string | null>(null);
  const [newFolderName, setNewFolderName] = useState('');
  const [newFolderError, setNewFolderError] = useState<string | null>(null);
  const [renameTarget, setRenameTarget] = useState<FileTreeNode | null>(null);
  const [renameName, setRenameName] = useState('');
  const [renameError, setRenameError] = useState<string | null>(null);
  const [, setUndoRevision] = useState(0);

  const latestBindingsRef = useRef<WorkspaceUndoBindings>({
    resolvePath,
    setExpandedFolders,
    setLazyListing,
    setSelectedNodePath,
    setSelectedNodeType,
    loadLazyDirectoryChildren,
    closePreview,
    onRefreshFiles,
    onRenamePath,
    onClearSelection,
  });

  latestBindingsRef.current = {
    resolvePath,
    setExpandedFolders,
    setLazyListing,
    setSelectedNodePath,
    setSelectedNodeType,
    loadLazyDirectoryChildren,
    closePreview,
    onRefreshFiles,
    onRenamePath,
    onClearSelection,
  };

  useEffect(() => {
    if (!workspacePath) {
      return;
    }
    const bindings = latestBindingsRef.current;
    latestWorkspaceUndoBindings.set(workspacePath, bindings);
    return () => {
      if (latestWorkspaceUndoBindings.get(workspacePath) === bindings) {
        latestWorkspaceUndoBindings.delete(workspacePath);
      }
    };
  });

  useEffect(() => {
    const listener = () => {
      setUndoRevision((value) => value + 1);
    };
    undoStateListeners.add(listener);
    return () => {
      undoStateListeners.delete(listener);
    };
  }, []);

  const getActiveBindings = useCallback((): WorkspaceUndoBindings => {
    return (
      latestWorkspaceUndoBindings.get(workspacePath) ??
      latestBindingsRef.current
    );
  }, [workspacePath]);

  const canUndo = sharedFileTreeUndoManager.canUndo(workspacePath);
  const canRedo = sharedFileTreeUndoManager.canRedo(workspacePath);

  useEffect(() => {
    setNewFileParent(null);
    setNewFileName('');
    setNewFileError(null);
    setNewFolderParent(null);
    setNewFolderName('');
    setNewFolderError(null);
    setRenameTarget(null);
    setRenameName('');
    setRenameError(null);
  }, [workspacePath]);

  const copyAbsolutePath = useCallback(
    async (relativePath: string) => {
      try {
        await navigator.clipboard.writeText(
          getFileTreeAbsoluteClipboardText(
            relativePath,
            relativePath ? resolvePath(relativePath) : workspacePath,
            workspacePath
          )
        );
      } catch {
        // clipboard write is not critical
      }
    },
    [resolvePath, workspacePath]
  );

  const copyRelativePath = useCallback(async (relativePath: string) => {
    try {
      await navigator.clipboard.writeText(
        getFileTreeRelativeClipboardText(relativePath)
      );
    } catch {
      // clipboard write is not critical
    }
  }, []);

  const copyMultiplePaths = useCallback(
    async (relativePaths: string[], mode: 'absolute' | 'relative') => {
      const uniqueSorted = Array.from(
        new Set(relativePaths.filter((path) => typeof path === 'string'))
      ).sort(compareFileTreeNames);
      if (uniqueSorted.length === 0) {
        return;
      }

      const formatted = uniqueSorted.map((relativePath) =>
        mode === 'absolute'
          ? getFileTreeAbsoluteClipboardText(
              relativePath,
              relativePath ? resolvePath(relativePath) : workspacePath,
              workspacePath
            )
          : getFileTreeRelativeClipboardText(relativePath)
      );

      try {
        await navigator.clipboard.writeText(formatted.join('\n'));
      } catch {
        // clipboard write is not critical
      }
    },
    [resolvePath, workspacePath]
  );

  const copyFileToClipboard = useCallback(
    async (relativePath: string) => {
      if (!relativePath) {
        return;
      }

      const absolutePath = resolvePath(relativePath);
      let textToCopy = absolutePath;

      if (
        !isImagePath(relativePath) &&
        typeof fileTreeApi.readFile === 'function'
      ) {
        try {
          const content = await fileTreeApi.readFile(absolutePath);
          if (typeof content === 'string' && !content.includes('\0')) {
            textToCopy = content;
          }
        } catch {
          textToCopy = absolutePath;
        }
      }

      try {
        if (
          typeof navigator !== 'undefined' &&
          navigator.clipboard &&
          typeof navigator.clipboard.writeText === 'function'
        ) {
          await navigator.clipboard.writeText(textToCopy);
        } else {
          await writeClipboardViaBridge(textToCopy);
        }
        toast.success(t('common:contextMenu.copied'));
      } catch (error) {
        console.error('Failed to copy file to clipboard:', error);
        toast.error(
          t('common:contextMenu.copyFailed', {
            error: error instanceof Error ? error.message : String(error),
          })
        );
      }
    },
    [resolvePath, t]
  );

  const downloadFile = useCallback(
    async (relativePath: string) => {
      if (!relativePath) {
        return;
      }
      try {
        const absolutePath = resolvePath(relativePath);
        const asset = await fileTreeApi.readBinaryAsset(absolutePath);
        if (asset.too_large || typeof asset.data_base64 !== 'string') {
          throw new Error('Asset is unavailable or too large to download');
        }
        const binaryString = atob(asset.data_base64);
        const bytes = new Uint8Array(binaryString.length);
        for (let index = 0; index < binaryString.length; index += 1) {
          bytes[index] = binaryString.charCodeAt(index);
        }
        const blob = new Blob([bytes], {
          type: asset.mime_type || 'application/octet-stream',
        });
        const objectUrl = URL.createObjectURL(blob);
        const fileName = relativePath.split('/').pop() || 'download';
        const anchor = document.createElement('a');
        anchor.href = objectUrl;
        anchor.download = fileName;
        anchor.style.display = 'none';
        document.body.appendChild(anchor);
        try {
          anchor.click();
        } finally {
          anchor.remove();
          URL.revokeObjectURL(objectUrl);
        }
      } catch (error) {
        console.error('Failed to download file:', error);
        toast.error(t('fileTreeMenu.downloadFailed'));
      }
    },
    [resolvePath, t]
  );

  const openInFileManager = useCallback(
    async (relativePath: string, _isFolder: boolean) => {
      try {
        const absolutePath = relativePath
          ? resolvePath(relativePath)
          : workspacePath;
        await desktopApi.revealInFileManager(absolutePath);
      } catch (error) {
        console.error('Failed to reveal path in file manager:', error);
      }
    },
    [resolvePath, workspacePath]
  );

  const openInTerminal = useCallback(
    (relativePath: string, isFolder = true) => {
      if (!onOpenInTerminal) {
        return;
      }
      const targetFolder = isFolder
        ? relativePath
        : getParentDirectoryPath(relativePath);
      onOpenInTerminal(targetFolder);
    },
    [onOpenInTerminal]
  );

  const openInConfiguredExternalViewer = useCallback(
    async (relativePath: string) => {
      try {
        if (onOpenInExternalEditor) {
          await onOpenInExternalEditor(relativePath, configuredEditorType);
          return;
        }
        const absolutePath = relativePath
          ? resolvePath(relativePath)
          : workspacePath;
        await desktopApi.revealInFileManager(absolutePath);
      } catch (error) {
        console.error('Failed to open path in external viewer:', error);
      }
    },
    [configuredEditorType, onOpenInExternalEditor, resolvePath, workspacePath]
  );

  const stageGitFile = useCallback(
    async (relativePath: string) => {
      if (!onGitStageFile || !relativePath) {
        return;
      }
      try {
        await onGitStageFile(relativePath);
        onRefreshFiles?.();
      } catch (error) {
        console.error('Failed to stage file:', error);
        toast.error(t('fileTreeMenu.gitActionFailed'));
      }
    },
    [onGitStageFile, onRefreshFiles, t]
  );

  const unstageGitFile = useCallback(
    async (relativePath: string) => {
      if (!onGitUnstageFile || !relativePath) {
        return;
      }
      try {
        await onGitUnstageFile(relativePath);
        onRefreshFiles?.();
      } catch (error) {
        console.error('Failed to unstage file:', error);
        toast.error(t('fileTreeMenu.gitActionFailed'));
      }
    },
    [onGitUnstageFile, onRefreshFiles, t]
  );

  const discardGitFile = useCallback(
    async (relativePath: string) => {
      if (!onGitDiscardFile || !relativePath) {
        return;
      }
      const name = relativePath.split('/').pop() ?? relativePath;
      const confirmed = await ConfirmDialog.show({
        title: t('fileTreeMenu.discardConfirmTitle'),
        message: t('fileTreeMenu.discardConfirmMessage', { name }),
        confirmText: t('fileTreeMenu.discardChanges'),
        cancelText: t('common:cancel'),
        variant: 'destructive',
      });
      if (confirmed !== 'confirmed') {
        return;
      }
      try {
        await onGitDiscardFile(relativePath);
        onRefreshFiles?.();
      } catch (error) {
        console.error('Failed to discard file changes:', error);
        toast.error(t('fileTreeMenu.gitActionFailed'));
      }
    },
    [onGitDiscardFile, onRefreshFiles, t]
  );

  const recordMoveUndo = useCallback(
    (sourceRel: string, destRel: string) => {
      if (!sourceRel || !destRel || sourceRel === destRel) {
        return;
      }
      const sourceParent = getParentDirectoryPath(sourceRel);
      const destParent = getParentDirectoryPath(destRel);
      const leafName = sourceRel.split('/').pop() ?? sourceRel;

      sharedFileTreeUndoManager.push(workspacePath, {
        label: leafName,
        undo: async () => {
          const bindings = getActiveBindings();
          await fileTreeApi.moveItem(
            bindings.resolvePath(destRel),
            bindings.resolvePath(sourceRel)
          );
          bindings.setLazyListing((current) =>
            remapLazyListingPaths(current, destRel, sourceRel)
          );
          bindings.setExpandedFolders((prev) => {
            const next = remapPathSet(prev, destRel, sourceRel);
            if (sourceParent) {
              next.add(sourceParent);
            }
            return next;
          });
          bindings.setSelectedNodePath(sourceRel);
          bindings.closePreview();
          bindings.onRenamePath?.(destRel, sourceRel);
          void bindings.loadLazyDirectoryChildren(destParent, { force: true });
          if (sourceParent !== destParent) {
            void bindings.loadLazyDirectoryChildren(sourceParent, {
              force: true,
            });
          }
          bindings.onRefreshFiles?.();
        },
        redo: async () => {
          const bindings = getActiveBindings();
          await fileTreeApi.moveItem(
            bindings.resolvePath(sourceRel),
            bindings.resolvePath(destRel)
          );
          bindings.setLazyListing((current) =>
            remapLazyListingPaths(current, sourceRel, destRel)
          );
          bindings.setExpandedFolders((prev) => {
            const next = remapPathSet(prev, sourceRel, destRel);
            if (destParent) {
              next.add(destParent);
            }
            return next;
          });
          bindings.setSelectedNodePath(destRel);
          bindings.closePreview();
          bindings.onRenamePath?.(sourceRel, destRel);
          void bindings.loadLazyDirectoryChildren(sourceParent, {
            force: true,
          });
          if (destParent !== sourceParent) {
            void bindings.loadLazyDirectoryChildren(destParent, {
              force: true,
            });
          }
          bindings.onRefreshFiles?.();
        },
      });
      notifyUndoStateListeners();
    },
    [getActiveBindings, workspacePath]
  );

  const performUndo = useCallback(async () => {
    try {
      const entry = await sharedFileTreeUndoManager.undo(workspacePath);
      notifyUndoStateListeners();
      if (entry) {
        toast.success(t('fileTreeMenu.undoApplied', { action: entry.label }));
      }
    } catch (error) {
      notifyUndoStateListeners();
      console.error('Failed to undo file tree action:', error);
      toast.error(t('fileTreeMenu.undoFailed'));
    }
  }, [t, workspacePath]);

  const performRedo = useCallback(async () => {
    try {
      const entry = await sharedFileTreeUndoManager.redo(workspacePath);
      notifyUndoStateListeners();
      if (entry) {
        toast.success(t('fileTreeMenu.redoApplied', { action: entry.label }));
      }
    } catch (error) {
      notifyUndoStateListeners();
      console.error('Failed to redo file tree action:', error);
      toast.error(t('fileTreeMenu.redoFailed'));
    }
  }, [t, workspacePath]);

  const trashItem = useCallback(
    async (relativePath: string, isFolder: boolean) => {
      const confirmed = await ConfirmDialog.show(
        buildFileTreeDeleteConfirmation(relativePath, isFolder)
      );

      if (confirmed !== 'confirmed') {
        return;
      }

      try {
        const absolutePath = resolvePath(relativePath);
        let restorableTextContent: string | null = null;

        if (
          !isFolder &&
          !isImagePath(relativePath) &&
          typeof fileTreeApi.readFile === 'function'
        ) {
          try {
            const content = await fileTreeApi.readFile(absolutePath);
            if (
              typeof content === 'string' &&
              !content.includes('\0') &&
              getUtf8ByteLength(content) <= MAX_UNDO_TRASH_TEXT_BYTES
            ) {
              restorableTextContent = content;
            }
          } catch {
            // Binary, inaccessible, or unreadable files are trashed normally without undo snapshot.
          }
        }

        await fileTreeApi.trashItem(absolutePath);
        setLazyListing((current) =>
          dropPathsFromLazyListing(current, [relativePath])
        );
        if (
          selectedNodePath === relativePath ||
          selectedNodePath?.startsWith(`${relativePath}/`)
        ) {
          setSelectedNodePath(null);
          setSelectedNodeType(null);
        }
        if (selectedPaths?.has(relativePath)) {
          onClearSelection?.();
        }
        const parent = getParentDirectoryPath(relativePath);
        if (parent) {
          void loadLazyDirectoryChildren(parent, { force: true });
        }
        onRefreshFiles?.();

        if (restorableTextContent !== null) {
          const snapshot = restorableTextContent;
          const leafName = relativePath.split('/').pop() ?? relativePath;
          sharedFileTreeUndoManager.push(workspacePath, {
            label: `${t('common:delete')} ${leafName}`,
            undo: async () => {
              const bindings = getActiveBindings();
              const targetAbs = bindings.resolvePath(relativePath);
              await fileTreeApi.saveFile(targetAbs, snapshot);
              const ancestorDirs = collectAncestorDirectoryPaths(relativePath);
              bindings.setLazyListing((current) => {
                const files = new Set(current.files);
                const directories = new Set(current.directories);
                const loadableDirectories = new Set(
                  current.loadableDirectories
                );
                files.add(relativePath);
                ancestorDirs.forEach((dir) => {
                  directories.add(dir);
                  loadableDirectories.add(dir);
                });
                return { ...current, files, directories, loadableDirectories };
              });
              bindings.setSelectedNodePath(relativePath);
              bindings.setSelectedNodeType('file');
              if (parent) {
                void bindings.loadLazyDirectoryChildren(parent, {
                  force: true,
                });
              }
              bindings.onRefreshFiles?.();
            },
            redo: async () => {
              const bindings = getActiveBindings();
              const targetAbs = bindings.resolvePath(relativePath);
              await fileTreeApi.trashItem(targetAbs);
              bindings.setLazyListing((current) =>
                dropPathsFromLazyListing(current, [relativePath])
              );
              bindings.setSelectedNodePath(null);
              bindings.setSelectedNodeType(null);
              bindings.onClearSelection?.();
              if (parent) {
                void bindings.loadLazyDirectoryChildren(parent, {
                  force: true,
                });
              }
              bindings.onRefreshFiles?.();
            },
          });
          notifyUndoStateListeners();
        }
      } catch (e) {
        console.error('Failed to trash item:', e);
        toast.error(t('fileTreeMenu.deleteFailed'));
      }
    },
    [
      getActiveBindings,
      loadLazyDirectoryChildren,
      onClearSelection,
      onRefreshFiles,
      resolvePath,
      selectedNodePath,
      selectedPaths,
      setLazyListing,
      setSelectedNodePath,
      setSelectedNodeType,
      t,
      workspacePath,
    ]
  );

  const trashItems = useCallback(
    async (items: Array<{ path: string; isFolder: boolean }>) => {
      const deduped = deduplicateFileTreeTrashItems(items);
      if (deduped.length === 0) {
        return;
      }
      if (deduped.length === 1) {
        const onlyItem = deduped[0]!;
        await trashItem(onlyItem.path, onlyItem.isFolder);
        return;
      }

      const confirmed = await ConfirmDialog.show({
        title: t('common:delete'),
        message: t('fileTreeMenu.deleteSelectedConfirm', {
          count: deduped.length,
        }),
        confirmText: t('common:delete'),
        cancelText: t('common:cancel'),
        variant: 'destructive',
      });

      if (confirmed !== 'confirmed') {
        return;
      }

      const trashedPaths: string[] = [];
      let hadError = false;

      for (const item of deduped) {
        try {
          await fileTreeApi.trashItem(resolvePath(item.path));
          trashedPaths.push(item.path);
        } catch (error) {
          hadError = true;
          console.error('Failed to trash item in batch:', item.path, error);
        }
      }

      if (trashedPaths.length > 0) {
        setLazyListing((current) =>
          dropPathsFromLazyListing(current, trashedPaths)
        );
        if (
          selectedNodePath &&
          trashedPaths.some(
            (removed) =>
              selectedNodePath === removed ||
              selectedNodePath.startsWith(`${removed}/`)
          )
        ) {
          setSelectedNodePath(null);
          setSelectedNodeType(null);
        }
        onClearSelection?.();

        const parentsToRefresh = new Set<string>();
        for (const trashedPath of trashedPaths) {
          const parent = getParentDirectoryPath(trashedPath);
          if (
            parent &&
            !trashedPaths.some(
              (removed) =>
                parent === removed || parent.startsWith(`${removed}/`)
            )
          ) {
            parentsToRefresh.add(parent);
          }
        }
        parentsToRefresh.forEach((parent) => {
          void loadLazyDirectoryChildren(parent, { force: true });
        });
        onRefreshFiles?.();
      }

      if (hadError) {
        toast.error(t('fileTreeMenu.deleteFailed'));
      }
    },
    [
      loadLazyDirectoryChildren,
      onClearSelection,
      onRefreshFiles,
      resolvePath,
      selectedNodePath,
      setLazyListing,
      setSelectedNodePath,
      setSelectedNodeType,
      t,
      trashItem,
    ]
  );

  const duplicateItem = useCallback(
    async (relativePath: string) => {
      try {
        const absolutePath = resolvePath(relativePath);
        await fileTreeApi.copyItem(absolutePath);
        const parent = getParentDirectoryPath(relativePath);
        if (parent) {
          void loadLazyDirectoryChildren(parent, { force: true });
        }
        onRefreshFiles?.();
      } catch (e) {
        console.error('Failed to duplicate item:', e);
        toast.error(t('fileTreeMenu.duplicateFailed'));
      }
    },
    [loadLazyDirectoryChildren, resolvePath, onRefreshFiles, t]
  );

  const openNewFilePrompt = useCallback(
    (parentFolder: string) => {
      setRenameTarget(null);
      setRenameError(null);
      setNewFolderParent(null);
      setNewFolderName('');
      setNewFolderError(null);
      setNewFileParent(parentFolder);
      setNewFileName('');
      setNewFileError(null);
      setExpandedFolders((prev) =>
        ensureFileTreeParentFolderExpanded(prev, parentFolder)
      );
      if (parentFolder) {
        void loadLazyDirectoryChildren(parentFolder);
      }
    },
    [loadLazyDirectoryChildren, setExpandedFolders]
  );

  const confirmNewFile = useCallback(async () => {
    if (newFileParent === null) return;
    const trimmedName = newFileName.trim();
    if (trimmedName && isInvalidFileTreeRelativePath(trimmedName)) {
      setNewFileError(t('fileTreeMenu.invalidPath'));
      return;
    }
    const relativePath = buildNewFileTreeItemRelativePath(
      newFileParent,
      trimmedName,
      getFileTreeInlineNewInputConfig('file').fallbackName
    );
    const parentDir = getParentDirectoryPath(relativePath);
    const createdNestedParent = Boolean(
      parentDir && parentDir !== newFileParent
    );
    const originParent = newFileParent;
    try {
      if (createdNestedParent) {
        await fileTreeApi.createDirectory(resolvePath(parentDir));
      }
      const absolutePath = resolvePath(relativePath);
      await fileTreeApi.saveFile(absolutePath, '');
      const ancestorDirs = collectAncestorDirectoryPaths(relativePath);
      setLazyListing((current) => {
        const files = new Set(current.files);
        const directories = new Set(current.directories);
        const loadableDirectories = new Set(current.loadableDirectories);
        files.add(relativePath);
        ancestorDirs.forEach((dir) => {
          directories.add(dir);
          loadableDirectories.add(dir);
        });
        return { ...current, files, directories, loadableDirectories };
      });
      if (ancestorDirs.length > 0) {
        setExpandedFolders((prev) => {
          const next = new Set(prev);
          ancestorDirs.forEach((dir) => next.add(dir));
          return next;
        });
      }
      setSelectedNodePath(relativePath);
      setSelectedNodeType('file');
      if (originParent) {
        void loadLazyDirectoryChildren(originParent, { force: true });
      }
      onRefreshFiles?.();
      setNewFileParent(null);
      setNewFileName('');
      setNewFileError(null);

      const leafName = relativePath.split('/').pop() ?? relativePath;
      sharedFileTreeUndoManager.push(workspacePath, {
        label: `${t('fileTreeMenu.newFile')} ${leafName}`,
        undo: async () => {
          const bindings = getActiveBindings();
          await fileTreeApi.trashItem(bindings.resolvePath(relativePath));
          bindings.setLazyListing((current) =>
            dropPathsFromLazyListing(current, [relativePath])
          );
          bindings.setSelectedNodePath(null);
          bindings.setSelectedNodeType(null);
          if (parentDir) {
            void bindings.loadLazyDirectoryChildren(parentDir, { force: true });
          }
          if (originParent && originParent !== parentDir) {
            void bindings.loadLazyDirectoryChildren(originParent, {
              force: true,
            });
          }
          bindings.onRefreshFiles?.();
        },
        redo: async () => {
          const bindings = getActiveBindings();
          if (createdNestedParent && parentDir) {
            await fileTreeApi.createDirectory(bindings.resolvePath(parentDir));
          }
          await fileTreeApi.saveFile(bindings.resolvePath(relativePath), '');
          bindings.setLazyListing((current) => {
            const files = new Set(current.files);
            const directories = new Set(current.directories);
            const loadableDirectories = new Set(current.loadableDirectories);
            files.add(relativePath);
            ancestorDirs.forEach((dir) => {
              directories.add(dir);
              loadableDirectories.add(dir);
            });
            return { ...current, files, directories, loadableDirectories };
          });
          if (ancestorDirs.length > 0) {
            bindings.setExpandedFolders((prev) => {
              const next = new Set(prev);
              ancestorDirs.forEach((dir) => next.add(dir));
              return next;
            });
          }
          bindings.setSelectedNodePath(relativePath);
          bindings.setSelectedNodeType('file');
          if (originParent) {
            void bindings.loadLazyDirectoryChildren(originParent, {
              force: true,
            });
          }
          bindings.onRefreshFiles?.();
        },
      });
      notifyUndoStateListeners();
    } catch (e) {
      console.error('Failed to create file:', e);
      setNewFileError(t('fileTreeMenu.createFileFailed'));
      toast.error(t('fileTreeMenu.createFileFailed'));
    }
  }, [
    getActiveBindings,
    loadLazyDirectoryChildren,
    newFileName,
    newFileParent,
    onRefreshFiles,
    resolvePath,
    setExpandedFolders,
    setLazyListing,
    setSelectedNodePath,
    setSelectedNodeType,
    t,
    workspacePath,
  ]);

  const cancelNewFile = useCallback(() => {
    setNewFileParent(null);
    setNewFileName('');
    setNewFileError(null);
  }, []);

  const openNewFolderPrompt = useCallback(
    (parentFolder: string) => {
      setRenameTarget(null);
      setRenameError(null);
      setNewFileParent(null);
      setNewFileName('');
      setNewFileError(null);
      setNewFolderParent(parentFolder);
      setNewFolderName('');
      setNewFolderError(null);
      setExpandedFolders((prev) =>
        ensureFileTreeParentFolderExpanded(prev, parentFolder)
      );
      if (parentFolder) {
        void loadLazyDirectoryChildren(parentFolder);
      }
    },
    [loadLazyDirectoryChildren, setExpandedFolders]
  );

  const confirmNewFolder = useCallback(async () => {
    if (newFolderParent === null) return;
    const trimmedName = newFolderName.trim();
    if (trimmedName && isInvalidFileTreeRelativePath(trimmedName)) {
      setNewFolderError(t('fileTreeMenu.invalidPath'));
      return;
    }
    const relativePath = buildNewFileTreeItemRelativePath(
      newFolderParent,
      trimmedName,
      getFileTreeInlineNewInputConfig('folder').fallbackName
    );
    const originParent = newFolderParent;
    try {
      const absolutePath = resolvePath(relativePath);
      await fileTreeApi.createDirectory(absolutePath);
      const ancestorDirs = collectAncestorDirectoryPaths(relativePath);
      setLazyListing((current) => {
        const directories = new Set(current.directories);
        const loadableDirectories = new Set(current.loadableDirectories);
        ancestorDirs.forEach((dir) => {
          directories.add(dir);
          loadableDirectories.add(dir);
        });
        directories.add(relativePath);
        loadableDirectories.add(relativePath);
        return { ...current, directories, loadableDirectories };
      });
      if (ancestorDirs.length > 0) {
        setExpandedFolders((prev) => {
          const next = new Set(prev);
          ancestorDirs.forEach((dir) => next.add(dir));
          return next;
        });
      }
      setSelectedNodePath(relativePath);
      setSelectedNodeType('folder');
      if (originParent) {
        void loadLazyDirectoryChildren(originParent, { force: true });
      }
      onRefreshFiles?.();
      setNewFolderParent(null);
      setNewFolderName('');
      setNewFolderError(null);

      const leafName = relativePath.split('/').pop() ?? relativePath;
      sharedFileTreeUndoManager.push(workspacePath, {
        label: `${t('fileTreeMenu.newFolder')} ${leafName}`,
        undo: async () => {
          const bindings = getActiveBindings();
          await fileTreeApi.trashItem(bindings.resolvePath(relativePath));
          bindings.setLazyListing((current) =>
            dropPathsFromLazyListing(current, [relativePath])
          );
          bindings.setSelectedNodePath(null);
          bindings.setSelectedNodeType(null);
          if (originParent) {
            void bindings.loadLazyDirectoryChildren(originParent, {
              force: true,
            });
          }
          bindings.onRefreshFiles?.();
        },
        redo: async () => {
          const bindings = getActiveBindings();
          await fileTreeApi.createDirectory(bindings.resolvePath(relativePath));
          bindings.setLazyListing((current) => {
            const directories = new Set(current.directories);
            const loadableDirectories = new Set(current.loadableDirectories);
            ancestorDirs.forEach((dir) => {
              directories.add(dir);
              loadableDirectories.add(dir);
            });
            directories.add(relativePath);
            loadableDirectories.add(relativePath);
            return { ...current, directories, loadableDirectories };
          });
          if (ancestorDirs.length > 0) {
            bindings.setExpandedFolders((prev) => {
              const next = new Set(prev);
              ancestorDirs.forEach((dir) => next.add(dir));
              return next;
            });
          }
          bindings.setSelectedNodePath(relativePath);
          bindings.setSelectedNodeType('folder');
          if (originParent) {
            void bindings.loadLazyDirectoryChildren(originParent, {
              force: true,
            });
          }
          bindings.onRefreshFiles?.();
        },
      });
      notifyUndoStateListeners();
    } catch (e) {
      console.error('Failed to create folder:', e);
      setNewFolderError(t('fileTreeMenu.createFolderFailed'));
      toast.error(t('fileTreeMenu.createFolderFailed'));
    }
  }, [
    getActiveBindings,
    loadLazyDirectoryChildren,
    newFolderName,
    newFolderParent,
    onRefreshFiles,
    resolvePath,
    setExpandedFolders,
    setLazyListing,
    setSelectedNodePath,
    setSelectedNodeType,
    t,
    workspacePath,
  ]);

  const cancelNewFolder = useCallback(() => {
    setNewFolderParent(null);
    setNewFolderName('');
    setNewFolderError(null);
  }, []);

  const cancelRename = useCallback(() => {
    setRenameTarget(null);
    setRenameName('');
    setRenameError(null);
  }, []);

  const openRenamePrompt = useCallback((path: string, isFolder: boolean) => {
    setNewFileParent(null);
    setNewFolderParent(null);
    const name = path.split('/').pop() ?? path;
    setRenameTarget({
      path,
      name,
      type: isFolder ? 'folder' : 'file',
      children: [],
    });
    setRenameName(name);
    setRenameError(null);
  }, []);

  const confirmRename = useCallback(async () => {
    if (!renameTarget) return;
    const name = renameName.trim();
    if (isInvalidFileTreeItemName(name)) {
      setRenameError(t('fileTreeMenu.invalidName'));
      return;
    }
    if (name === renameTarget.name) {
      cancelRename();
      return;
    }
    const oldPath = renameTarget.path;
    const nodeType = renameTarget.type;
    const parent = getParentDirectoryPath(oldPath);
    const nextPath = parent ? `${parent}/${name}` : name;
    try {
      await fileTreeApi.moveItem(resolvePath(oldPath), resolvePath(nextPath));
      setLazyListing((current) =>
        remapLazyListingPaths(current, oldPath, nextPath)
      );
      setExpandedFolders((prev) => remapPathSet(prev, oldPath, nextPath));
      setSelectedNodePath(nextPath);
      setSelectedNodeType(nodeType);
      closePreview();
      onRenamePath?.(oldPath, nextPath);
      cancelRename();
      void loadLazyDirectoryChildren(parent, { force: true });
      onRefreshFiles?.();

      sharedFileTreeUndoManager.push(workspacePath, {
        label: `${t('fileTreeMenu.rename')} ${name}`,
        undo: async () => {
          const bindings = getActiveBindings();
          await fileTreeApi.moveItem(
            bindings.resolvePath(nextPath),
            bindings.resolvePath(oldPath)
          );
          bindings.setLazyListing((current) =>
            remapLazyListingPaths(current, nextPath, oldPath)
          );
          bindings.setExpandedFolders((prev) =>
            remapPathSet(prev, nextPath, oldPath)
          );
          bindings.setSelectedNodePath(oldPath);
          bindings.setSelectedNodeType(nodeType);
          bindings.closePreview();
          bindings.onRenamePath?.(nextPath, oldPath);
          void bindings.loadLazyDirectoryChildren(parent, { force: true });
          bindings.onRefreshFiles?.();
        },
        redo: async () => {
          const bindings = getActiveBindings();
          await fileTreeApi.moveItem(
            bindings.resolvePath(oldPath),
            bindings.resolvePath(nextPath)
          );
          bindings.setLazyListing((current) =>
            remapLazyListingPaths(current, oldPath, nextPath)
          );
          bindings.setExpandedFolders((prev) =>
            remapPathSet(prev, oldPath, nextPath)
          );
          bindings.setSelectedNodePath(nextPath);
          bindings.setSelectedNodeType(nodeType);
          bindings.closePreview();
          bindings.onRenamePath?.(oldPath, nextPath);
          void bindings.loadLazyDirectoryChildren(parent, { force: true });
          bindings.onRefreshFiles?.();
        },
      });
      notifyUndoStateListeners();
    } catch (error) {
      setRenameError(
        t('fileTreeMenu.renameFailed', {
          error: error instanceof Error ? error.message : String(error),
        })
      );
    }
  }, [
    cancelRename,
    closePreview,
    getActiveBindings,
    loadLazyDirectoryChildren,
    onRefreshFiles,
    onRenamePath,
    renameName,
    renameTarget,
    resolvePath,
    setExpandedFolders,
    setLazyListing,
    setSelectedNodePath,
    setSelectedNodeType,
    t,
    workspacePath,
  ]);

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (!selectedNodePath || !selectedNodeType) {
        return;
      }
      const target = event.target as HTMLElement;
      if (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA') {
        return;
      }
      if (panelRef.current && !panelRef.current.contains(target)) {
        return;
      }

      const action = deriveFileTreeKeyboardAction({
        selectedNodePath,
        selectedNodeType,
        isMac: navigator.platform.includes('Mac'),
        key: event.key,
        ctrlKey: event.ctrlKey,
        metaKey: event.metaKey,
        shiftKey: event.shiftKey,
      });

      const hasMultiSelect = Boolean(
        selectedPaths &&
          selectedPaths.size > 1 &&
          selectedPaths.has(selectedNodePath)
      );

      if (action?.type === 'delete') {
        event.preventDefault();
        if (hasMultiSelect && selectedPaths) {
          void trashItems(
            Array.from(selectedPaths).map((path) => ({
              path,
              isFolder:
                path === selectedNodePath
                  ? selectedNodeType === 'folder'
                  : false,
            }))
          );
        } else {
          void trashItem(selectedNodePath, selectedNodeType === 'folder');
        }
        return;
      }

      if (action?.type === 'copyAbsolutePath') {
        event.preventDefault();
        if (hasMultiSelect && selectedPaths) {
          void copyMultiplePaths(Array.from(selectedPaths), 'absolute');
        } else {
          void copyAbsolutePath(selectedNodePath);
        }
      }
    };

    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [
    selectedNodePath,
    selectedNodeType,
    selectedPaths,
    trashItem,
    trashItems,
    copyAbsolutePath,
    copyMultiplePaths,
    panelRef,
  ]);

  return {
    newFileParent,
    newFileName,
    setNewFileName,
    newFileError,
    setNewFileError,
    newFolderParent,
    newFolderName,
    setNewFolderName,
    newFolderError,
    setNewFolderError,
    renameTarget,
    renameName,
    setRenameName,
    renameError,
    setRenameError,
    copyAbsolutePath,
    copyRelativePath,
    copyMultiplePaths,
    copyFileToClipboard,
    downloadFile,
    openInFileManager,
    openInTerminal,
    openInConfiguredExternalViewer,
    stageGitFile,
    unstageGitFile,
    discardGitFile,
    trashItem,
    trashItems,
    duplicateItem,
    openNewFilePrompt,
    confirmNewFile,
    cancelNewFile,
    openNewFolderPrompt,
    confirmNewFolder,
    cancelNewFolder,
    openRenamePrompt,
    confirmRename,
    cancelRename,
    recordMoveUndo,
    performUndo,
    performRedo,
    canUndo,
    canRedo,
  };
}
