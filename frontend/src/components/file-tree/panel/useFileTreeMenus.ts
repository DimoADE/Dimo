import {
  createElement,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from 'react';
import type { MouseEvent } from 'react';
import { useTranslation } from 'react-i18next';
import {
  AtSign,
  Check,
  ChevronsDownUp,
  Copy,
  Download,
  ExternalLink,
  FileCode,
  FilePlus,
  FileSearch,
  FileText,
  FolderPlus,
  Minus,
  Plus,
  Search,
  SquareTerminal,
  Trash2,
  Undo2,
} from 'lucide-react';
import type { EditorType } from 'shared/types';
import { IdeIcon, getIdeName } from '@/components/ide/IdeIcon';
import { getEditorOpenerService } from '@/features/plugins/providers/hostProviderServices';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import { writeClipboardViaBridge } from '@/vscode/bridge';
import { useLocalDesktopHost } from '@/lib/desktopShell';
import type { FileTreeNode } from '../file-tree-types';
import { formatFileTreeStructure } from '../fileTreeStructure';
import type { WorkspaceSearchMode } from '../WorkspaceFileSearch';
import { resolveParentFolderForNode } from './fileTreePathHelpers';

export interface FileTreeContextMenuState {
  x: number;
  y: number;
  relativePath: string;
  isFolder: boolean;
}

export interface FileTreeMenuAnchor {
  x: number;
  y: number;
}

export interface UseFileTreeMenusOptions {
  workspacePath: string;
  configuredEditorType: EditorType;
  selectedNodePath: string | null;
  selectedNodeType: 'file' | 'folder' | null;
  nodes: FileTreeNode[];
  showCollapseAll: boolean;
  toggleAllFolders: () => void;
  openFileSearch: (
    mode: WorkspaceSearchMode,
    options?: { scopeFolder?: string | null; initialQuery?: string }
  ) => void;
  openNewFilePrompt: (parentFolder: string) => void;
  openNewFolderPrompt: (parentFolder: string) => void;
  openRenamePrompt: (path: string, isFolder: boolean) => void;
  copyAbsolutePath: (relativePath: string) => Promise<void>;
  copyRelativePath: (relativePath: string) => Promise<void>;
  openInFileManager: (relativePath: string, isFolder: boolean) => Promise<void>;
  openInConfiguredExternalViewer: (relativePath: string) => Promise<void>;
  duplicateItem: (relativePath: string) => Promise<void>;
  trashItem: (relativePath: string, isFolder: boolean) => Promise<void>;
  selectedPaths?: ReadonlySet<string>;
  expandedFolders?: ReadonlySet<string>;
  gitStatusMap?: ReadonlyMap<string, string>;
  compactFolders?: boolean;
  showHiddenFiles?: boolean;
  autoReveal?: boolean;
  showDownloadAction?: boolean;
  onToggleCompactFolders?: () => void;
  onToggleHiddenFiles?: () => void;
  onToggleAutoReveal?: () => void;
  onCollapseFolderSubtree?: (folderPath: string) => void;
  onOpenInTerminal?: (relativePath: string) => void;
  onDownloadFile?: (relativePath: string) => Promise<void>;
  onCopyFile?: (relativePath: string) => Promise<void>;
  onTrashSelected?: (paths: string[]) => Promise<void>;
  onCopySelectedPaths?: (
    paths: string[],
    mode: 'absolute' | 'relative'
  ) => Promise<void>;
  onReferenceSelectedToChat?: (paths: string[]) => void;
  onGitStageFile?: (relativePath: string) => Promise<void>;
  onGitUnstageFile?: (relativePath: string) => Promise<void>;
  onGitDiscardFile?: (relativePath: string) => Promise<void>;
}

export function useFileTreeMenus({
  workspacePath,
  configuredEditorType,
  selectedNodePath,
  selectedNodeType,
  nodes,
  showCollapseAll,
  toggleAllFolders,
  openFileSearch,
  openNewFilePrompt,
  openNewFolderPrompt,
  openRenamePrompt,
  copyAbsolutePath,
  copyRelativePath,
  openInFileManager,
  openInConfiguredExternalViewer,
  duplicateItem,
  trashItem,
  selectedPaths,
  expandedFolders,
  gitStatusMap,
  compactFolders,
  showHiddenFiles,
  autoReveal,
  showDownloadAction,
  onToggleCompactFolders,
  onToggleHiddenFiles,
  onToggleAutoReveal,
  onCollapseFolderSubtree,
  onOpenInTerminal,
  onDownloadFile,
  onCopyFile,
  onTrashSelected,
  onCopySelectedPaths,
  onReferenceSelectedToChat,
  onGitStageFile,
  onGitUnstageFile,
  onGitDiscardFile,
}: UseFileTreeMenusOptions) {
  const { t } = useTranslation(['panels', 'common']);
  const localDesktopHost = useLocalDesktopHost();
  const effectiveShowDownload = showDownloadAction ?? !localDesktopHost;

  const [contextMenu, setContextMenu] =
    useState<FileTreeContextMenuState | null>(null);
  const [moreMenuAnchor, setMoreMenuAnchor] =
    useState<FileTreeMenuAnchor | null>(null);

  useEffect(() => {
    setContextMenu(null);
    setMoreMenuAnchor(null);
  }, [workspacePath]);

  const externalEditorLabel = useMemo(() => {
    const customOpener = getEditorOpenerService()
      .listEditorOpeners()
      .find((entry) => entry.id === String(configuredEditorType));
    if (customOpener?.label) {
      return customOpener.label;
    }
    return getIdeName(configuredEditorType);
  }, [configuredEditorType]);

  const selectedParentFolder = useMemo(
    () => resolveParentFolderForNode(selectedNodePath, selectedNodeType),
    [selectedNodePath, selectedNodeType]
  );

  const contextMenuParentFolder = useMemo(
    () =>
      resolveParentFolderForNode(
        contextMenu?.relativePath ?? '',
        contextMenu?.isFolder ? 'folder' : 'file'
      ),
    [contextMenu?.isFolder, contextMenu?.relativePath]
  );

  const closeContextMenu = useCallback(() => {
    setContextMenu(null);
  }, []);

  const closeMoreMenu = useCallback(() => {
    setMoreMenuAnchor(null);
  }, []);

  const showContextMenu = useCallback(
    (
      event: MouseEvent<HTMLElement>,
      relativePath: string,
      isFolder: boolean
    ) => {
      event.preventDefault();
      event.stopPropagation();
      setMoreMenuAnchor(null);
      setContextMenu({
        x: event.clientX,
        y: event.clientY,
        relativePath,
        isFolder,
      });
    },
    []
  );

  const toggleMoreMenu = useCallback((anchor: FileTreeMenuAnchor) => {
    setContextMenu(null);
    setMoreMenuAnchor((prev) => (prev ? null : anchor));
  }, []);

  const moreMenuTargetPath = selectedNodePath ?? '';

  const moreMenuItems = useMemo<ProductContextMenuItem[]>(() => {
    const items: ProductContextMenuItem[] = [
      {
        id: 'more-new',
        type: 'submenu',
        label: t('fileTreeMenu.new'),
        icon: Plus,
        children: [
          {
            id: 'more-new-folder',
            label: t('fileTreeMenu.newFolder'),
            icon: FolderPlus,
            onSelect: () => {
              openNewFolderPrompt(selectedParentFolder);
            },
          },
          {
            id: 'more-new-file',
            label: t('fileTreeMenu.newFile'),
            icon: FilePlus,
            onSelect: () => {
              openNewFilePrompt(selectedParentFolder);
            },
          },
        ],
      },
      {
        id: 'more-search',
        type: 'submenu',
        label: t('fileTreeMenu.search'),
        icon: Search,
        children: [
          {
            id: 'more-search-file-name',
            label: t('fileTreeMenu.searchFileName'),
            icon: FileSearch,
            onSelect: () => {
              openFileSearch('filename');
            },
          },
          {
            id: 'more-search-file-content',
            label: t('fileTreeMenu.searchFileContent'),
            icon: FileCode,
            onSelect: () => {
              openFileSearch('content');
            },
          },
        ],
      },
      {
        id: 'more-copy',
        type: 'submenu',
        label: t('fileTreeMenu.copy'),
        icon: Copy,
        children: [
          {
            id: 'more-copy-relative-path',
            label: t('fileTreeMenu.copyRelativePath'),
            icon: Copy,
            onSelect: () => {
              void copyRelativePath(moreMenuTargetPath);
            },
          },
          {
            id: 'more-copy-absolute-path',
            label: t('fileTreeMenu.copyAbsolutePath'),
            icon: Copy,
            onSelect: () => {
              void copyAbsolutePath(moreMenuTargetPath);
            },
          },
        ],
      },
      {
        id: 'more-open-in',
        type: 'submenu',
        label: t('fileTreeMenu.openIn'),
        icon: ExternalLink,
        children: [
          {
            id: 'more-open-in-external-viewer',
            label: externalEditorLabel,
            iconNode: createElement(IdeIcon, {
              editorType: configuredEditorType,
              className: 'h-3.5 w-3.5 shrink-0',
            }),
            onSelect: () => {
              void openInConfiguredExternalViewer(moreMenuTargetPath);
            },
          },
        ],
      },
    ];

    const viewToggleItems: ProductContextMenuItem[] = [];
    if (onToggleCompactFolders) {
      viewToggleItems.push({
        id: 'more-toggle-compact-folders',
        label: t('fileTreeMenu.toggleCompactFolders'),
        icon: compactFolders ? Check : undefined,
        onSelect: onToggleCompactFolders,
      });
    }
    if (onToggleHiddenFiles) {
      viewToggleItems.push({
        id: 'more-toggle-hidden-files',
        label: t('fileTreeMenu.toggleHiddenFiles'),
        icon: showHiddenFiles ? Check : undefined,
        onSelect: onToggleHiddenFiles,
      });
    }
    if (onToggleAutoReveal) {
      viewToggleItems.push({
        id: 'more-toggle-auto-reveal',
        label: t('fileTreeMenu.toggleAutoReveal'),
        icon: autoReveal ? Check : undefined,
        onSelect: onToggleAutoReveal,
      });
    }

    if (viewToggleItems.length > 0) {
      items.push(
        {
          id: 'more-view-sep',
          type: 'separator',
        },
        ...viewToggleItems
      );
    }

    return items;
  }, [
    autoReveal,
    compactFolders,
    configuredEditorType,
    copyAbsolutePath,
    copyRelativePath,
    externalEditorLabel,
    moreMenuTargetPath,
    onToggleAutoReveal,
    onToggleCompactFolders,
    onToggleHiddenFiles,
    openFileSearch,
    openInConfiguredExternalViewer,
    openNewFilePrompt,
    openNewFolderPrompt,
    selectedParentFolder,
    showHiddenFiles,
    t,
  ]);

  const fileTreeContextMenuItems = useMemo<ProductContextMenuItem[]>(() => {
    if (!contextMenu) return [];

    const effectiveMultiSelect = Boolean(
      contextMenu.relativePath &&
        selectedPaths &&
        selectedPaths.size > 1 &&
        selectedPaths.has(contextMenu.relativePath)
    );

    if (effectiveMultiSelect && selectedPaths) {
      const batchPaths = Array.from(selectedPaths);
      const count = batchPaths.length;
      const items: ProductContextMenuItem[] = [];

      if (onReferenceSelectedToChat) {
        items.push({
          id: 'reference-selected',
          label: t('fileTreeMenu.referenceSelectedToChat', { count }),
          icon: AtSign,
          onSelect: () => {
            onReferenceSelectedToChat(batchPaths);
          },
        });
      }

      items.push(
        {
          id: 'copy-paths',
          label: t('fileTreeMenu.copyPaths'),
          icon: Copy,
          onSelect: () => {
            if (onCopySelectedPaths) {
              void onCopySelectedPaths(batchPaths, 'absolute');
            } else {
              void copyAbsolutePath(contextMenu.relativePath);
            }
          },
        },
        {
          id: 'copy-relative-paths',
          label: t('fileTreeMenu.copyRelativePaths'),
          icon: Copy,
          onSelect: () => {
            if (onCopySelectedPaths) {
              void onCopySelectedPaths(batchPaths, 'relative');
            } else {
              void copyRelativePath(contextMenu.relativePath);
            }
          },
        },
        {
          id: 'delete-sep',
          type: 'separator',
        },
        {
          id: 'delete-selected',
          label: t('fileTreeMenu.deleteSelected', { count }),
          icon: Trash2,
          danger: true,
          onSelect: () => {
            if (onTrashSelected) {
              void onTrashSelected(batchPaths);
            } else {
              void trashItem(contextMenu.relativePath, contextMenu.isFolder);
            }
          },
        }
      );

      return items;
    }

    const items: ProductContextMenuItem[] = [
      {
        id: 'new-file',
        label: t('fileTreeMenu.newFile'),
        onSelect: () => {
          openNewFilePrompt(contextMenuParentFolder);
        },
      },
      {
        id: 'new-folder',
        label: t('fileTreeMenu.newFolder'),
        onSelect: () => {
          openNewFolderPrompt(contextMenuParentFolder);
        },
      },
    ];

    if (contextMenu.relativePath) {
      items.push({
        id: 'rename',
        label: t('fileTreeMenu.rename'),
        onSelect: () => {
          openRenamePrompt(contextMenu.relativePath, contextMenu.isFolder);
        },
      });
    } else {
      items.push(
        {
          id: showCollapseAll ? 'collapse-all' : 'expand-all',
          label: showCollapseAll
            ? t('common:contextMenu.collapseAll')
            : t('common:contextMenu.expandAll'),
          onSelect: () => {
            toggleAllFolders();
          },
        },
        {
          id: 'copy-tree-structure',
          label: t('common:contextMenu.copyTreeStructure'),
          onSelect: () => {
            void writeClipboardViaBridge(formatFileTreeStructure(nodes));
          },
        },
        {
          id: 'copy-root-path',
          label: t('common:contextMenu.copyRootPath'),
          onSelect: () => {
            void copyAbsolutePath('');
          },
        }
      );
    }

    if (contextMenu.relativePath && contextMenu.isFolder) {
      items.push({
        id: 'find-in-folder',
        label: t('fileTreeMenu.findInFolder'),
        icon: Search,
        onSelect: () => {
          openFileSearch('content', { scopeFolder: contextMenu.relativePath });
        },
      });
      if (
        expandedFolders?.has(contextMenu.relativePath) &&
        onCollapseFolderSubtree
      ) {
        items.push({
          id: 'collapse-subtree',
          label: t('fileTreeMenu.collapseSubtree'),
          icon: ChevronsDownUp,
          onSelect: () => {
            onCollapseFolderSubtree(contextMenu.relativePath);
          },
        });
      }
    }

    const copyChildren: ProductContextMenuItem[] = [];
    if (contextMenu.relativePath && !contextMenu.isFolder) {
      copyChildren.push({
        id: 'duplicate',
        label: t('fileTreeMenu.duplicate'),
        onSelect: () => {
          void duplicateItem(contextMenu.relativePath);
        },
      });
      if (onCopyFile) {
        copyChildren.push({
          id: 'copy-file',
          label: t('fileTreeMenu.copyFile'),
          icon: FileText,
          onSelect: () => {
            void onCopyFile(contextMenu.relativePath);
          },
        });
      }
    }
    copyChildren.push(
      {
        id: 'copy-relative-path',
        label: t('fileTreeMenu.copyRelativePath'),
        onSelect: () => {
          void copyRelativePath(contextMenu.relativePath);
        },
      },
      {
        id: 'copy-absolute-path',
        label: t('fileTreeMenu.copyAbsolutePath'),
        onSelect: () => {
          void copyAbsolutePath(contextMenu.relativePath);
        },
      }
    );

    items.push({
      id: 'copy',
      type: 'submenu',
      label: t('fileTreeMenu.copy'),
      children: copyChildren,
    });

    if (onOpenInTerminal) {
      const terminalPath = contextMenu.isFolder
        ? contextMenu.relativePath
        : contextMenuParentFolder;
      items.push({
        id: 'open-in-terminal',
        label: t('fileTreeMenu.openInTerminal'),
        icon: SquareTerminal,
        onSelect: () => {
          onOpenInTerminal(terminalPath);
        },
      });
    }

    if (localDesktopHost) {
      items.push({
        id: 'open-in-file-manager',
        label: t('fileTreeMenu.openInFileManager'),
        onSelect: () => {
          void openInFileManager(
            contextMenu.relativePath,
            contextMenu.isFolder
          );
        },
      });
    }

    if (
      contextMenu.relativePath &&
      !contextMenu.isFolder &&
      onDownloadFile &&
      effectiveShowDownload
    ) {
      items.push({
        id: 'download-file',
        label: t('fileTreeMenu.download'),
        icon: Download,
        onSelect: () => {
          void onDownloadFile(contextMenu.relativePath);
        },
      });
    }

    const gitStatus =
      contextMenu.relativePath && !contextMenu.isFolder
        ? gitStatusMap?.get(contextMenu.relativePath)
        : undefined;
    if (gitStatus) {
      const gitItems: ProductContextMenuItem[] = [];
      if (onGitStageFile) {
        gitItems.push({
          id: 'git-stage',
          label: t('fileTreeMenu.stageFile'),
          icon: Plus,
          onSelect: () => {
            void onGitStageFile(contextMenu.relativePath);
          },
        });
      }
      if (onGitUnstageFile) {
        gitItems.push({
          id: 'git-unstage',
          label: t('fileTreeMenu.unstageFile'),
          icon: Minus,
          onSelect: () => {
            void onGitUnstageFile(contextMenu.relativePath);
          },
        });
      }
      if (onGitDiscardFile) {
        gitItems.push({
          id: 'git-discard',
          label: t('fileTreeMenu.discardChanges'),
          icon: Undo2,
          danger: true,
          onSelect: () => {
            void onGitDiscardFile(contextMenu.relativePath);
          },
        });
      }
      if (gitItems.length > 0) {
        items.push(
          {
            id: 'git-sep',
            type: 'separator',
          },
          ...gitItems
        );
      }
    }

    if (contextMenu.relativePath) {
      items.push({
        id: 'delete-sep',
        type: 'separator',
      });
      items.push({
        id: 'delete',
        label: t('common:delete'),
        danger: true,
        onSelect: () => {
          void trashItem(contextMenu.relativePath, contextMenu.isFolder);
        },
      });
    }

    return items;
  }, [
    contextMenu,
    contextMenuParentFolder,
    copyAbsolutePath,
    copyRelativePath,
    duplicateItem,
    effectiveShowDownload,
    expandedFolders,
    gitStatusMap,
    localDesktopHost,
    nodes,
    onCollapseFolderSubtree,
    onCopyFile,
    onCopySelectedPaths,
    onDownloadFile,
    onGitDiscardFile,
    onGitStageFile,
    onGitUnstageFile,
    onOpenInTerminal,
    onReferenceSelectedToChat,
    onTrashSelected,
    openFileSearch,
    openInFileManager,
    openNewFilePrompt,
    openNewFolderPrompt,
    openRenamePrompt,
    selectedPaths,
    showCollapseAll,
    t,
    toggleAllFolders,
    trashItem,
  ]);

  return {
    contextMenu,
    fileTreeContextMenuItems,
    moreMenuAnchor,
    moreMenuItems,
    closeContextMenu,
    closeMoreMenu,
    showContextMenu,
    toggleMoreMenu,
  };
}
