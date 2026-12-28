import { useCallback, useEffect, useState } from 'react';
import type { RefObject } from 'react';
import { useTranslation } from 'react-i18next';
import type { EditorType } from 'shared/types';
import { toast } from '@/components/ui/toast';
import { ConfirmDialog } from '@/components/dialogs';
import { desktopApi, fileTreeApi } from '../../../lib/api';
import type { FileTreeNode } from '../file-tree-types';
import {
  buildFileTreeDeleteConfirmation,
  buildNewFileTreeItemRelativePath,
  deriveFileTreeKeyboardAction,
  ensureFileTreeParentFolderExpanded,
  getFileTreeAbsoluteClipboardText,
  getFileTreeInlineNewInputConfig,
  getFileTreeRelativeClipboardText,
  type FileTreeLazyListing,
} from '../file-tree-utils';
import {
  getParentDirectoryPath,
  isInvalidFileTreeItemName,
  remapLazyListingPaths,
  remapPathSet,
} from './fileTreePathHelpers';
import type { LoadLazyDirectoryChildrenResult } from './useFileTreeLazyLoading';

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
}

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
}: UseFileTreeItemActionsOptions) {
  const { t } = useTranslation(['panels', 'common']);

  const [newFileParent, setNewFileParent] = useState<string | null>(null);
  const [newFileName, setNewFileName] = useState('');
  const [newFolderParent, setNewFolderParent] = useState<string | null>(null);
  const [newFolderName, setNewFolderName] = useState('');
  const [renameTarget, setRenameTarget] = useState<FileTreeNode | null>(null);
  const [renameName, setRenameName] = useState('');
  const [renameError, setRenameError] = useState<string | null>(null);

  useEffect(() => {
    setNewFileParent(null);
    setNewFileName('');
    setNewFolderParent(null);
    setNewFolderName('');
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
        await fileTreeApi.trashItem(absolutePath);
        setLazyListing((current) => {
          const drop = (paths: Set<string>) =>
            new Set(
              Array.from(paths).filter(
                (path) =>
                  path !== relativePath && !path.startsWith(`${relativePath}/`)
              )
            );
          return {
            files: drop(current.files),
            directories: drop(current.directories),
            gitignoredFiles: drop(current.gitignoredFiles),
            gitignoredDirectories: drop(current.gitignoredDirectories),
            loadableDirectories: drop(current.loadableDirectories),
            loadedDirectories: drop(current.loadedDirectories),
          };
        });
        if (selectedNodePath === relativePath) {
          setSelectedNodePath(null);
          setSelectedNodeType(null);
        }
        const parent = getParentDirectoryPath(relativePath);
        if (parent) {
          void loadLazyDirectoryChildren(parent, { force: true });
        }
        onRefreshFiles?.();
      } catch (e) {
        console.error('Failed to trash item:', e);
        toast.error(t('fileTreeMenu.deleteFailed'));
      }
    },
    [
      loadLazyDirectoryChildren,
      resolvePath,
      onRefreshFiles,
      selectedNodePath,
      setLazyListing,
      setSelectedNodePath,
      setSelectedNodeType,
      t,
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
      setNewFolderParent(null);
      setNewFolderName('');
      setNewFileParent(parentFolder);
      setNewFileName('');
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
    const relativePath = buildNewFileTreeItemRelativePath(
      newFileParent,
      newFileName,
      getFileTreeInlineNewInputConfig('file').fallbackName
    );
    try {
      const absolutePath = resolvePath(relativePath);
      await fileTreeApi.saveFile(absolutePath, '');
      setLazyListing((current) => {
        const files = new Set(current.files);
        files.add(relativePath);
        return { ...current, files };
      });
      if (newFileParent) {
        void loadLazyDirectoryChildren(newFileParent, { force: true });
      }
      onRefreshFiles?.();
    } catch (e) {
      console.error('Failed to create file:', e);
      toast.error(t('fileTreeMenu.createFileFailed'));
    }
    setNewFileParent(null);
    setNewFileName('');
  }, [
    loadLazyDirectoryChildren,
    newFileName,
    newFileParent,
    onRefreshFiles,
    resolvePath,
    setLazyListing,
    t,
  ]);

  const cancelNewFile = useCallback(() => {
    setNewFileParent(null);
    setNewFileName('');
  }, []);

  const openNewFolderPrompt = useCallback(
    (parentFolder: string) => {
      setRenameTarget(null);
      setNewFileParent(null);
      setNewFileName('');
      setNewFolderParent(parentFolder);
      setNewFolderName('');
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
    const relativePath = buildNewFileTreeItemRelativePath(
      newFolderParent,
      newFolderName,
      getFileTreeInlineNewInputConfig('folder').fallbackName
    );
    try {
      const absolutePath = resolvePath(relativePath);
      await fileTreeApi.createDirectory(absolutePath);
      setLazyListing((current) => {
        const directories = new Set(current.directories);
        const loadableDirectories = new Set(current.loadableDirectories);
        directories.add(relativePath);
        loadableDirectories.add(relativePath);
        return { ...current, directories, loadableDirectories };
      });
      if (newFolderParent) {
        void loadLazyDirectoryChildren(newFolderParent, { force: true });
      }
      onRefreshFiles?.();
    } catch (e) {
      console.error('Failed to create folder:', e);
      toast.error(t('fileTreeMenu.createFolderFailed'));
    }
    setNewFolderParent(null);
    setNewFolderName('');
  }, [
    loadLazyDirectoryChildren,
    newFolderName,
    newFolderParent,
    onRefreshFiles,
    resolvePath,
    setLazyListing,
    t,
  ]);

  const cancelNewFolder = useCallback(() => {
    setNewFolderParent(null);
    setNewFolderName('');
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
    const parent = getParentDirectoryPath(renameTarget.path);
    const nextPath = parent ? `${parent}/${name}` : name;
    try {
      await fileTreeApi.moveItem(
        resolvePath(renameTarget.path),
        resolvePath(nextPath)
      );
      setLazyListing((current) =>
        remapLazyListingPaths(current, renameTarget.path, nextPath)
      );
      setExpandedFolders((prev) =>
        remapPathSet(prev, renameTarget.path, nextPath)
      );
      setSelectedNodePath(nextPath);
      setSelectedNodeType(renameTarget.type);
      closePreview();
      onRenamePath?.(renameTarget.path, nextPath);
      cancelRename();
      void loadLazyDirectoryChildren(parent, { force: true });
      onRefreshFiles?.();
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

      if (action?.type === 'delete') {
        event.preventDefault();
        void trashItem(selectedNodePath, selectedNodeType === 'folder');
        return;
      }

      if (action?.type === 'copyAbsolutePath') {
        event.preventDefault();
        void copyAbsolutePath(selectedNodePath);
      }
    };

    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [
    selectedNodePath,
    selectedNodeType,
    trashItem,
    copyAbsolutePath,
    panelRef,
  ]);

  return {
    newFileParent,
    newFileName,
    setNewFileName,
    newFolderParent,
    newFolderName,
    setNewFolderName,
    renameTarget,
    renameName,
    setRenameName,
    renameError,
    setRenameError,
    copyAbsolutePath,
    copyRelativePath,
    openInFileManager,
    openInConfiguredExternalViewer,
    trashItem,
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
  };
}
