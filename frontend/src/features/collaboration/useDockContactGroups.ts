import { useCallback, useMemo, useState, type MouseEvent } from 'react';
import type { TFunction } from 'i18next';
import { FolderInput, FolderPlus, Pencil, Trash2 } from 'lucide-react';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import { dismissCreateSessionOverlays } from '@/lib/requestCreateSession';
import {
  UNGROUPED_SECTION_ID,
  addLocalContactGroup,
  assignLocalContactGroup,
  buildContactSections,
  deleteLocalContactGroup,
  readCollapsedSections,
  readLocalContactGroups,
  renameLocalContactGroup,
  writeCollapsedSections,
  writeLocalContactGroups,
  type ContactSection,
  type LocalContactGroupsState,
} from './contactGroups';
import { DOCK_CHROME_SCOPE, type DockListEntry } from './workspaceBotsDockHelpers';

export function useDockContactGroups(params: {
  t: TFunction<'bots'>;
  onBeforeStartCreate?: () => void;
  setContextMenu: (
    menu: { x: number; y: number; items: ProductContextMenuItem[] } | null
  ) => void;
}) {
  const { t, onBeforeStartCreate, setContextMenu } = params;

  const [state, setState] = useState<LocalContactGroupsState>(() =>
    readLocalContactGroups(DOCK_CHROME_SCOPE)
  );
  const [collapsedSections, setCollapsedSections] = useState<Set<string>>(() =>
    readCollapsedSections(DOCK_CHROME_SCOPE)
  );
  const [creatingFolder, setCreatingFolder] = useState(false);
  const [renamingFolderId, setRenamingFolderId] = useState<string | null>(null);

  const updateState = useCallback(
    (updater: (prev: LocalContactGroupsState) => LocalContactGroupsState) => {
      setState((prev) => {
        const next = updater(prev);
        writeLocalContactGroups(DOCK_CHROME_SCOPE, next);
        return next;
      });
    },
    []
  );

  const startCreateFolder = useCallback(() => {
    dismissCreateSessionOverlays();
    onBeforeStartCreate?.();
    setRenamingFolderId(null);
    setCreatingFolder(true);
  }, [onBeforeStartCreate]);

  const createFolder = useCallback(
    (name: string) => {
      updateState((prev) => addLocalContactGroup(prev, DOCK_CHROME_SCOPE, name));
      setCreatingFolder(false);
    },
    [updateState]
  );

  const renameFolder = useCallback(
    (groupId: string, name: string) => {
      updateState((prev) => renameLocalContactGroup(prev, groupId, name));
      setRenamingFolderId(null);
    },
    [updateState]
  );

  const deleteFolder = useCallback(
    (groupId: string) => {
      updateState((prev) => deleteLocalContactGroup(prev, groupId));
      setCollapsedSections((prev) => {
        if (!prev.has(groupId)) return prev;
        const next = new Set(prev);
        next.delete(groupId);
        writeCollapsedSections(DOCK_CHROME_SCOPE, next);
        return next;
      });
    },
    [updateState]
  );

  const toggleSection = useCallback((sectionId: string) => {
    setCollapsedSections((prev) => {
      const next = new Set(prev);
      if (next.has(sectionId)) next.delete(sectionId);
      else next.add(sectionId);
      writeCollapsedSections(DOCK_CHROME_SCOPE, next);
      return next;
    });
  }, []);

  const moveEntryToSection = useCallback(
    (sectionId: string, entryKey: string) => {
      updateState((prev) => assignLocalContactGroup(prev, entryKey, sectionId));
      setCollapsedSections((prev) => {
        if (!prev.has(sectionId)) return prev;
        const next = new Set(prev);
        next.delete(sectionId);
        writeCollapsedSections(DOCK_CHROME_SCOPE, next);
        return next;
      });
    },
    [updateState]
  );

  const buildSections = useCallback(
    (visibleEntries: readonly DockListEntry[]) =>
      buildContactSections(
        visibleEntries,
        state.groups,
        t('sidebar.ungroupedSection'),
        { alwaysShowUngrouped: true }
      ) ?? [],
    [state.groups, t]
  );

  const buildMoveToFolderMenuItem = useCallback(
    (entry: DockListEntry, isHidden: boolean): ProductContextMenuItem | null => {
      if (state.groups.length === 0 || isHidden) return null;
      const currentSectionId = entry.groupId ?? UNGROUPED_SECTION_ID;
      const moveTargets = [
        ...state.groups.map((folder) => ({
          id: folder.group_id,
          name: folder.name,
        })),
        {
          id: UNGROUPED_SECTION_ID,
          name: t('sidebar.ungroupedSection'),
        },
      ].filter((target) => target.id !== currentSectionId);
      if (moveTargets.length === 0) return null;
      return {
        type: 'submenu',
        id: 'move-to-folder',
        label: t('sidebar.moveToFolder'),
        icon: FolderInput,
        children: moveTargets.map((target) => ({
          id: `move-folder-${target.id}`,
          label: target.name,
          onSelect: () => moveEntryToSection(target.id, entry.key),
        })),
      };
    },
    [moveEntryToSection, state.groups, t]
  );

  const openSectionContextMenu = useCallback(
    (event: MouseEvent, section: ContactSection<DockListEntry>) => {
      event.preventDefault();
      event.stopPropagation();
      const items: ProductContextMenuItem[] = section.ungrouped
        ? [
            {
              id: 'new-folder',
              label: t('sidebar.newFolder'),
              icon: FolderPlus,
              onSelect: startCreateFolder,
            },
          ]
        : [
            {
              id: 'rename-folder',
              label: t('sidebar.renameFolder'),
              icon: Pencil,
              onSelect: () => {
                setCreatingFolder(false);
                setRenamingFolderId(section.id);
              },
            },
            { type: 'separator', id: 'sep-delete-folder' },
            {
              id: 'delete-folder',
              label: t('sidebar.deleteFolder'),
              icon: Trash2,
              danger: true,
              onSelect: () => deleteFolder(section.id),
            },
          ];
      setContextMenu({ x: event.clientX, y: event.clientY, items });
    },
    [deleteFolder, setContextMenu, startCreateFolder, t]
  );

  const resetInlineFolderEditors = useCallback(() => {
    setCreatingFolder(false);
    setRenamingFolderId(null);
  }, []);

  return useMemo(
    () => ({
      groups: state.groups,
      assignments: state.assignments,
      collapsedSections,
      creatingFolder,
      renamingFolderId,
      setCreatingFolder,
      setRenamingFolderId,
      startCreateFolder,
      createFolder,
      renameFolder,
      deleteFolder,
      toggleSection,
      moveEntryToSection,
      buildSections,
      buildMoveToFolderMenuItem,
      openSectionContextMenu,
      resetInlineFolderEditors,
    }),
    [
      buildMoveToFolderMenuItem,
      buildSections,
      collapsedSections,
      createFolder,
      creatingFolder,
      deleteFolder,
      moveEntryToSection,
      openSectionContextMenu,
      renameFolder,
      renamingFolderId,
      resetInlineFolderEditors,
      startCreateFolder,
      state.assignments,
      state.groups,
      toggleSection,
    ]
  );
}
