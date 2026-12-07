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
  Copy,
  ExternalLink,
  FileCode,
  FilePlus,
  FileSearch,
  FolderPlus,
  Plus,
  Search,
} from 'lucide-react';
import type { EditorType } from 'shared/types';
import { IdeIcon, getIdeName } from '@/components/ide/IdeIcon';
import { getEditorOpenerService } from '@/features/plugins/providers/hostProviderServices';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import { writeClipboardViaBridge } from '@/vscode/bridge';
import { useLocalDesktopHost } from '@/lib/desktopShell';
import type { FileTreeNode } from '../file-tree-types';
import { deriveFileTreeContextMenuHeader } from '../file-tree-utils';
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
  workspaceRootLabel: string;
  configuredEditorType: EditorType;
  selectedNodePath: string | null;
  selectedNodeType: 'file' | 'folder' | null;
  nodes: FileTreeNode[];
  showCollapseAll: boolean;
  toggleAllFolders: () => void;
  openFileSearch: (mode: WorkspaceSearchMode) => void;
  openNewFilePrompt: (parentFolder: string) => void;
  openNewFolderPrompt: (parentFolder: string) => void;
  openRenamePrompt: (path: string, isFolder: boolean) => void;
  copyAbsolutePath: (relativePath: string) => Promise<void>;
  copyRelativePath: (relativePath: string) => Promise<void>;
  openInFileManager: (relativePath: string, isFolder: boolean) => Promise<void>;
  openInConfiguredExternalViewer: (relativePath: string) => Promise<void>;
  duplicateItem: (relativePath: string) => Promise<void>;
  trashItem: (relativePath: string, isFolder: boolean) => Promise<void>;
}

export function useFileTreeMenus({
  workspacePath,
  workspaceRootLabel,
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
}: UseFileTreeMenusOptions) {
  const { t } = useTranslation(['panels', 'common']);
  const localDesktopHost = useLocalDesktopHost();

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

  const contextMenuHeader = useMemo(
    () =>
      contextMenu
        ? deriveFileTreeContextMenuHeader(
            contextMenu.relativePath,
            workspaceRootLabel
          )
        : null,
    [contextMenu, workspaceRootLabel]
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
    return [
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
  }, [
    configuredEditorType,
    copyAbsolutePath,
    copyRelativePath,
    externalEditorLabel,
    moreMenuTargetPath,
    openFileSearch,
    openInConfiguredExternalViewer,
    openNewFilePrompt,
    openNewFolderPrompt,
    selectedParentFolder,
    t,
  ]);

  const fileTreeContextMenuItems = useMemo<ProductContextMenuItem[]>(() => {
    if (!contextMenu) return [];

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

    const copyChildren: ProductContextMenuItem[] = [];
    if (contextMenu.relativePath && !contextMenu.isFolder) {
      copyChildren.push({
        id: 'duplicate',
        label: t('fileTreeMenu.duplicate'),
        onSelect: () => {
          void duplicateItem(contextMenu.relativePath);
        },
      });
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
    localDesktopHost,
    nodes,
    openInFileManager,
    openNewFilePrompt,
    openNewFolderPrompt,
    openRenamePrompt,
    showCollapseAll,
    t,
    toggleAllFolders,
    trashItem,
  ]);

  return {
    contextMenu,
    contextMenuHeader,
    fileTreeContextMenuItems,
    moreMenuAnchor,
    moreMenuItems,
    closeContextMenu,
    closeMoreMenu,
    showContextMenu,
    toggleMoreMenu,
  };
}
