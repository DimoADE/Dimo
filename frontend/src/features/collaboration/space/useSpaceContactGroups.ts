import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from 'react';
import type { TFunction } from 'i18next';

import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import { toast } from '@/components/ui/toast';
import { getErrorMessage } from '@/lib/modals';
import { collaborationCall } from '../collaborationApi';
import {
  readContactChrome,
  writeContactChrome,
  type ContactChromeState,
} from '../contactChrome';
import {
  createContactGroup,
  deleteContactGroup,
  listContactGroups,
  nextNewContactGroupName,
  readCollapsedSections,
  renameContactGroup,
  setThreadGroup,
  sortContactGroups,
  UNGROUPED_SECTION_ID,
  withThreadGroup,
  writeCollapsedSections,
  type ContactGroup,
} from '../contactGroups';
import {
  COPY,
  VIRTUAL_DEFAULT_SPACE_ID,
  type SidebarItem,
  type SpaceMember,
} from '../spaceModel';
import {
  attachSidebarIdentityIds,
  loadSidebarPage,
  markThreadRead,
} from '../threadApi';
import {
  collabQueryKeys,
  useCollaborationContactGroupsQuery,
  useCollaborationSidebarQuery,
  useQueryDataSetter,
} from './queries';
import type {
  ContextMenuState,
  SupervisorOverrideState,
} from './spaceRuntimeHelpers';

export interface UseSpaceContactGroupsParams {
  workspace: string;
  workspaceRef: MutableRefObject<string>;
  t: TFunction;
  selectedIdRef: MutableRefObject<string>;
  directThreadRef: MutableRefObject<string | null>;
  followThreadBottomRef: MutableRefObject<boolean>;
  viewedThreadIdsRef: MutableRefObject<Set<string>>;
  setMembersBySpace: Dispatch<SetStateAction<Record<string, SpaceMember[]>>>;
}

export function useSpaceContactGroups({
  workspace,
  workspaceRef,
  t,
  selectedIdRef,
  directThreadRef,
  followThreadBottomRef,
  viewedThreadIdsRef,
  setMembersBySpace,
}: UseSpaceContactGroupsParams) {
  const [contactChrome, setContactChrome] = useState<ContactChromeState>({
    pinned: [],
    hidden: [],
  });
  const [supervisorOverride, setSupervisorOverride] =
    useState<SupervisorOverrideState>({
      workspace: '',
      active: false,
      memberRef: null,
    });
  // `thread.listSidebar` reports the workspace Supervisor by identity; that field
  // stays authoritative even when an item omits per-member `is_supervisor`.
  const [sidebarSupervisorId, setSidebarSupervisorId] = useState<string | null>(
    null
  );

  // `thread.listSidebar` items; null while unavailable (older backend).
  const sidebarQuery = useCollaborationSidebarQuery(workspace);
  const sidebarItems =
    sidebarQuery.data === undefined ? null : sidebarQuery.data;
  const setSidebarItems = useQueryDataSetter<SidebarItem[] | null>(
    collabQueryKeys.sidebar(workspace),
    null
  );
  const sidebarItemsRef = useRef<SidebarItem[] | null>(null);
  sidebarItemsRef.current = sidebarItems;

  const patchSidebarUnread = useCallback(
    (threadId: string, unreadCount: number) => {
      if (!threadId) return;
      setSidebarItems((items) => {
        if (!items) return items;
        let changed = false;
        const next = items.map((item) => {
          if (item.thread_id === threadId || item.space_id === threadId) {
            if ((item.unread_count ?? 0) === unreadCount) {
              return item;
            }
            changed = true;
            return { ...item, unread_count: unreadCount };
          }
          return item;
        });
        if (changed) {
          sidebarItemsRef.current = next;
          return next;
        }
        return items;
      });
    },
    [setSidebarItems]
  );

  const inFlightSidebarRef = useRef<Promise<void> | null>(null);
  const inFlightSidebarWorkspaceRef = useRef('');
  const refreshSidebar = useCallback(async () => {
    if (!workspace) return;
    if (
      inFlightSidebarRef.current &&
      inFlightSidebarWorkspaceRef.current === workspace
    ) {
      return inFlightSidebarRef.current;
    }
    const requestedWorkspace = workspace;
    const task = (async () => {
      try {
        const sidebarPage = await loadSidebarPage(
          collaborationCall,
          requestedWorkspace
        );
        const rawItems = sidebarPage.items;
        if (workspaceRef.current !== requestedWorkspace) return;
        setSidebarSupervisorId(sidebarPage.supervisorMemberId);
        const activeThreadId = directThreadRef.current || selectedIdRef.current;
        const items =
          rawItems &&
          activeThreadId &&
          activeThreadId !== VIRTUAL_DEFAULT_SPACE_ID &&
          viewedThreadIdsRef.current.has(activeThreadId) &&
          followThreadBottomRef.current
            ? rawItems.map((item) => {
                if (
                  (item.thread_id === activeThreadId ||
                    item.space_id === activeThreadId) &&
                  (item.unread_count ?? 0) > 0
                ) {
                  const seq = item.last_message?.seq;
                  void markThreadRead(
                    collaborationCall,
                    item.thread_id,
                    typeof seq === 'number' ? seq : undefined
                  );
                  return { ...item, unread_count: 0 };
                }
                return item;
              })
            : rawItems;
        sidebarItemsRef.current = items;
        setSidebarItems(items);
        if (
          sidebarPage.supervisorMemberId !== null ||
          items?.some((item) => typeof item.member?.is_supervisor === 'boolean')
        ) {
          setSupervisorOverride((current) =>
            current.active
              ? { workspace: '', active: false, memberRef: null }
              : current
          );
        }
        if (items) {
          setMembersBySpace((current) => {
            const next: Record<string, SpaceMember[]> = {};
            for (const [k, list] of Object.entries(current)) {
              next[k] = attachSidebarIdentityIds(list, items);
            }
            return next;
          });
        }
      } finally {
        if (inFlightSidebarWorkspaceRef.current === requestedWorkspace) {
          inFlightSidebarRef.current = null;
        }
      }
    })();
    inFlightSidebarWorkspaceRef.current = requestedWorkspace;
    inFlightSidebarRef.current = task;
    return task;
  }, [
    directThreadRef,
    followThreadBottomRef,
    selectedIdRef,
    setMembersBySpace,
    setSidebarItems,
    viewedThreadIdsRef,
    workspace,
    workspaceRef,
  ]);

  useEffect(() => {
    void refreshSidebar();
  }, [refreshSidebar]);

  const sidebarAvailable = sidebarItems !== null;

  // Contact groups (backend: contactGroup.*). null = unavailable / not loaded.
  const contactGroupsQuery = useCollaborationContactGroupsQuery(workspace);
  const contactGroups =
    contactGroupsQuery.data === undefined ? null : contactGroupsQuery.data;
  const setContactGroups = useQueryDataSetter<ContactGroup[] | null>(
    collabQueryKeys.contactGroups(workspace),
    null
  );
  const refreshContactGroups = useCallback(async () => {
    if (!workspace) return;
    setContactGroups(await listContactGroups(collaborationCall, workspace));
  }, [setContactGroups, workspace]);

  useEffect(() => {
    void refreshContactGroups();
  }, [refreshContactGroups]);

  // Only the collapsed state is local.
  const [collapsedSections, setCollapsedSections] = useState<Set<string>>(
    () => new Set()
  );
  useEffect(() => {
    setCollapsedSections(
      workspace ? readCollapsedSections(workspace) : new Set()
    );
    setContactChrome(
      workspace ? readContactChrome(workspace) : { pinned: [], hidden: [] }
    );
  }, [workspace]);

  const persistContactChrome = useCallback(
    (next: ContactChromeState) => {
      setContactChrome(next);
      if (workspace) writeContactChrome(workspace, next);
    },
    [workspace]
  );

  const toggleContactSection = useCallback(
    (sectionId: string) => {
      setCollapsedSections((current) => {
        const next = new Set(current);
        if (next.has(sectionId)) next.delete(sectionId);
        else next.add(sectionId);
        if (workspace) writeCollapsedSections(workspace, next);
        return next;
      });
    },
    [workspace]
  );

  const [renamingGroupId, setRenamingGroupId] = useState<string | null>(null);
  const [contactMenu, setContactMenu] =
    useState<ContextMenuState<ProductContextMenuItem>>(null);

  const contactGroupFailed = useCallback(
    (cause?: unknown) => {
      toast.error(
        getErrorMessage(
          cause,
          t('collaborationSpace.contactGroupFailed', '分组操作失败')
        )
      );
    },
    [t]
  );

  const moveContactToSection = useCallback(
    async (threadId: string, sectionId: string) => {
      const groupId = sectionId === UNGROUPED_SECTION_ID ? null : sectionId;
      setSidebarItems((items) =>
        items ? withThreadGroup(items, threadId, groupId) : items
      );
      try {
        await setThreadGroup(collaborationCall, threadId, groupId);
      } catch (cause) {
        contactGroupFailed(cause);
        void refreshSidebar();
      }
    },
    [contactGroupFailed, refreshSidebar, setSidebarItems]
  );

  const createGroup = useCallback(async () => {
    if (!workspace) return;
    const name = nextNewContactGroupName(
      (contactGroups ?? []).map((group) => group.name),
      t(
        'collaborationSpace.contactGroupDefaultName',
        COPY.defaultContactGroupName
      )
    );
    try {
      const group = await createContactGroup(
        collaborationCall,
        workspace,
        name
      );
      setContactGroups((current) =>
        sortContactGroups([
          ...(current ?? []).filter((g) => g.group_id !== group.group_id),
          group,
        ])
      );
      setRenamingGroupId(group.group_id);
    } catch (cause) {
      contactGroupFailed(cause);
    }
  }, [contactGroups, contactGroupFailed, setContactGroups, t, workspace]);

  const renameGroup = useCallback(
    async (groupId: string, name: string) => {
      setContactGroups((current) =>
        current
          ? current.map((group) =>
              group.group_id === groupId ? { ...group, name } : group
            )
          : current
      );
      try {
        const group = await renameContactGroup(
          collaborationCall,
          groupId,
          name
        );
        setContactGroups((current) =>
          current
            ? current.map((g) => (g.group_id === group.group_id ? group : g))
            : current
        );
      } catch (cause) {
        contactGroupFailed(cause);
        void refreshContactGroups();
      }
    },
    [contactGroupFailed, refreshContactGroups, setContactGroups]
  );

  const deleteGroup = useCallback(
    async (groupId: string) => {
      setContactGroups((current) =>
        current
          ? current.filter((group) => group.group_id !== groupId)
          : current
      );
      // Its contacts fall back to 未分组.
      setSidebarItems((items) =>
        items
          ? items.map((item) =>
              item.group_id === groupId ? { ...item, group_id: null } : item
            )
          : items
      );
      try {
        const { ungroupedThreadIds } = await deleteContactGroup(
          collaborationCall,
          groupId
        );
        const ungrouped = new Set(ungroupedThreadIds);
        setSidebarItems((items) =>
          items
            ? items.map((item) =>
                ungrouped.has(item.thread_id)
                  ? { ...item, group_id: null }
                  : item
              )
            : items
        );
      } catch (cause) {
        contactGroupFailed(cause);
        void refreshContactGroups();
        void refreshSidebar();
      }
    },
    [
      contactGroupFailed,
      refreshContactGroups,
      refreshSidebar,
      setContactGroups,
      setSidebarItems,
    ]
  );

  return {
    contactChrome,
    setContactChrome,
    supervisorOverride,
    setSupervisorOverride,
    sidebarSupervisorId,
    setSidebarSupervisorId,
    sidebarItems,
    setSidebarItems,
    sidebarItemsRef,
    patchSidebarUnread,
    inFlightSidebarRef,
    refreshSidebar,
    sidebarAvailable,
    contactGroups,
    setContactGroups,
    refreshContactGroups,
    collapsedSections,
    setCollapsedSections,
    persistContactChrome,
    toggleContactSection,
    renamingGroupId,
    setRenamingGroupId,
    contactMenu,
    setContactMenu,
    contactGroupFailed,
    moveContactToSection,
    createGroup,
    renameGroup,
    deleteGroup,
  };
}
