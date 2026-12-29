/**
 * Contact groups for the collaboration contact list (left sidebar).
 *
 * Groups live on the backend. This module is a thin client plus pure helpers.
 * Contract (all via `collab('collaboration', method, input)`):
 *   contactGroup.list    { workspaceId }             -> { groups: ContactGroup[] }
 *   contactGroup.create  { workspaceId, name }       -> { group }  (appended last)
 *   contactGroup.rename  { groupId, name }           -> { group }
 *   contactGroup.delete  { groupId }                 -> { groupId, deleted, ungroupedThreadIds }
 *   contactGroup.reorder { workspaceId, groupIds }   -> { groups }  (all ids, once each)
 *   thread.setGroup      { threadId, groupId|null }  -> { threadId, groupId }
 *   thread.listSidebar   items[].group_id: string | null
 *
 * "未分组" is generated here and never stored. Only the collapsed state of
 * sections is local (localStorage).
 */
import type { CollaborationCaller } from './threadApi';

export type ContactGroup = {
  group_id: string;
  workspace_id: string;
  name: string;
  sort_order: number;
  created_at: string;
  updated_at: string;
};

export type DeleteContactGroupResult = {
  groupId: string;
  deleted: true;
  ungroupedThreadIds: string[];
};

/** Section id used for the frontend-only "未分组" section. */
export const UNGROUPED_SECTION_ID = '__ungrouped__';

export type ContactSection<E> = {
  id: string;
  name: string;
  /** True for the generated "未分组" section (not renamable/deletable). */
  ungrouped: boolean;
  entries: E[];
};

export function sortContactGroups(
  groups: readonly ContactGroup[]
): ContactGroup[] {
  return [...groups].sort((a, b) => a.sort_order - b.sort_order);
}

function requireName(name: string): string {
  const trimmed = name.trim();
  if (!trimmed) throw new Error('Contact group name must not be empty');
  return trimmed;
}

/** `contactGroup.list`; null when unavailable (older backend). */
export async function listContactGroups(
  collab: CollaborationCaller,
  workspaceId: string
): Promise<ContactGroup[] | null> {
  try {
    const page = await collab<{ groups?: ContactGroup[] }>(
      'collaboration',
      'contactGroup.list',
      { workspaceId }
    );
    return Array.isArray(page?.groups) ? sortContactGroups(page.groups) : null;
  } catch {
    return null;
  }
}

/** Default name for a newly created group, skipping names already in use. */
export function nextNewContactGroupName(
  existingNames: readonly string[],
  baseName: string
): string {
  const used = new Set(existingNames);
  if (!used.has(baseName)) return baseName;
  for (let index = 2; index < 1000; index += 1) {
    const candidate = `${baseName} ${index}`;
    if (!used.has(candidate)) return candidate;
  }
  return `${baseName} ${Date.now()}`;
}

/** `contactGroup.create`; resolves the created group (throws on failure). */
export async function createContactGroup(
  collab: CollaborationCaller,
  workspaceId: string,
  name: string
): Promise<ContactGroup> {
  const result = await collab<{ group: ContactGroup }>(
    'collaboration',
    'contactGroup.create',
    { workspaceId, name: requireName(name) }
  );
  return result.group;
}

export async function renameContactGroup(
  collab: CollaborationCaller,
  groupId: string,
  name: string
): Promise<ContactGroup> {
  const result = await collab<{ group: ContactGroup }>(
    'collaboration',
    'contactGroup.rename',
    { groupId, name: requireName(name) }
  );
  return result.group;
}

/** Deleting a group moves its contacts back to 未分组 (group_id null). */
export async function deleteContactGroup(
  collab: CollaborationCaller,
  groupId: string
): Promise<DeleteContactGroupResult> {
  const result = await collab<DeleteContactGroupResult>(
    'collaboration',
    'contactGroup.delete',
    { groupId }
  );
  return {
    groupId: result?.groupId ?? groupId,
    deleted: true,
    ungroupedThreadIds: Array.isArray(result?.ungroupedThreadIds)
      ? result.ungroupedThreadIds
      : [],
  };
}

/** `groupIds` must list every group in the workspace exactly once. */
export async function reorderContactGroups(
  collab: CollaborationCaller,
  workspaceId: string,
  groupIds: readonly string[]
): Promise<ContactGroup[]> {
  if (new Set(groupIds).size !== groupIds.length) {
    throw new Error('contactGroup.reorder groupIds must be unique');
  }
  const result = await collab<{ groups: ContactGroup[] }>(
    'collaboration',
    'contactGroup.reorder',
    { workspaceId, groupIds: [...groupIds] }
  );
  return sortContactGroups(result.groups);
}

/** `thread.setGroup` (threadId: spaceId or `direct:<memberId>`); null -> 未分组. */
export async function setThreadGroup(
  collab: CollaborationCaller,
  threadId: string,
  groupId: string | null
): Promise<{ threadId: string; groupId: string | null }> {
  const result = await collab<{ threadId: string; groupId: string | null }>(
    'collaboration',
    'thread.setGroup',
    { threadId, groupId }
  );
  return {
    threadId: result?.threadId ?? threadId,
    groupId: result?.groupId ?? groupId,
  };
}

/**
 * Split the flat chat list into sections. By default returns null when there
 * are no user-defined groups (flat list); pass `{ alwaysShowUngrouped: true }`
 * to always render the default "未分组" section. Entries pointing at unknown
 * groups fall into 未分组, which is always last.
 */
export function buildContactSections<E extends { groupId?: string | null }>(
  entries: readonly E[],
  groups: readonly ContactGroup[] | null | undefined,
  ungroupedName: string,
  options?: { alwaysShowUngrouped?: boolean }
): ContactSection<E>[] | null {
  const normalizedGroups = groups ?? [];
  if (normalizedGroups.length === 0 && !options?.alwaysShowUngrouped) {
    return null;
  }
  const ordered = sortContactGroups(normalizedGroups);
  const byId = new Map<string, ContactSection<E>>();
  const sections: ContactSection<E>[] = ordered.map((group) => {
    const section = {
      id: group.group_id,
      name: group.name,
      ungrouped: false,
      entries: [] as E[],
    };
    byId.set(group.group_id, section);
    return section;
  });
  const ungrouped: ContactSection<E> = {
    id: UNGROUPED_SECTION_ID,
    name: ungroupedName,
    ungrouped: true,
    entries: [],
  };
  for (const entry of entries) {
    const section = entry.groupId ? byId.get(entry.groupId) : undefined;
    (section ?? ungrouped).entries.push(entry);
  }
  return [...sections, ungrouped];
}

/** Apply a local (optimistic) group move to the sidebar item list. */
export function withThreadGroup<
  I extends { thread_id: string; group_id?: string | null },
>(items: readonly I[], threadId: string, groupId: string | null): I[] {
  return items.map((item) =>
    item.thread_id === threadId ? { ...item, group_id: groupId } : item
  );
}

const collapsedKey = (workspaceId: string) =>
  `dimo.collaboration.contactGroups.collapsed.${workspaceId}`;

/** Collapsed section ids (UI state only; the groups themselves are remote). */
export function readCollapsedSections(workspaceId: string): Set<string> {
  try {
    const raw = window.localStorage.getItem(collapsedKey(workspaceId));
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return new Set(
      Array.isArray(parsed)
        ? parsed.filter((id): id is string => typeof id === 'string')
        : []
    );
  } catch {
    return new Set();
  }
}

export function writeCollapsedSections(
  workspaceId: string,
  collapsed: ReadonlySet<string>
): void {
  try {
    window.localStorage.setItem(
      collapsedKey(workspaceId),
      JSON.stringify([...collapsed])
    );
  } catch {
    // Storage unavailable: collapsed state just won't persist.
  }
}

export type LocalContactGroupsState = {
  groups: ContactGroup[];
  assignments: Record<string, string>;
};

export function localContactGroupsStorageKey(scope: string): string {
  return `dimo.collaboration.contactGroups.state.${scope}`;
}

export function readLocalContactGroups(
  scope: string,
  storage: Pick<Storage, 'getItem'> | undefined = typeof window !== 'undefined'
    ? window.localStorage
    : undefined
): LocalContactGroupsState {
  if (!storage || !scope) return { groups: [], assignments: {} };
  try {
    const raw = storage.getItem(localContactGroupsStorageKey(scope));
    if (!raw) return { groups: [], assignments: {} };
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return { groups: [], assignments: {} };
    }
    const record = parsed as Record<string, unknown>;
    const rawGroups = Array.isArray(record.groups) ? record.groups : [];
    const seenIds = new Set<string>();
    const groups: ContactGroup[] = [];
    for (const candidate of rawGroups) {
      if (
        !candidate ||
        typeof candidate !== 'object' ||
        Array.isArray(candidate)
      ) {
        continue;
      }
      const g = candidate as Record<string, unknown>;
      const groupId = typeof g.group_id === 'string' ? g.group_id.trim() : '';
      const name = typeof g.name === 'string' ? g.name.trim() : '';
      if (!groupId || !name || seenIds.has(groupId)) continue;
      seenIds.add(groupId);
      groups.push({
        group_id: groupId,
        workspace_id:
          typeof g.workspace_id === 'string' ? g.workspace_id : scope,
        name,
        sort_order:
          typeof g.sort_order === 'number' && Number.isFinite(g.sort_order)
            ? g.sort_order
            : groups.length,
        created_at:
          typeof g.created_at === 'string'
            ? g.created_at
            : new Date(0).toISOString(),
        updated_at:
          typeof g.updated_at === 'string'
            ? g.updated_at
            : new Date(0).toISOString(),
      });
    }
    const sorted = sortContactGroups(groups);
    const validIds = new Set(sorted.map((item) => item.group_id));
    const assignments: Record<string, string> = {};
    if (
      record.assignments &&
      typeof record.assignments === 'object' &&
      !Array.isArray(record.assignments)
    ) {
      for (const [entryKey, groupId] of Object.entries(
        record.assignments as Record<string, unknown>
      )) {
        if (
          typeof groupId === 'string' &&
          entryKey.trim() &&
          validIds.has(groupId)
        ) {
          assignments[entryKey] = groupId;
        }
      }
    }
    return { groups: sorted, assignments };
  } catch {
    return { groups: [], assignments: {} };
  }
}

export function writeLocalContactGroups(
  scope: string,
  state: LocalContactGroupsState,
  storage: Pick<Storage, 'setItem'> | undefined = typeof window !== 'undefined'
    ? window.localStorage
    : undefined
): void {
  if (!storage || !scope) return;
  try {
    storage.setItem(
      localContactGroupsStorageKey(scope),
      JSON.stringify({
        groups: sortContactGroups(state.groups),
        assignments: state.assignments,
      })
    );
  } catch {
    // Storage quota: local folders will not persist.
  }
}

export function generateLocalContactGroupId(): string {
  return typeof crypto !== 'undefined' &&
    typeof crypto.randomUUID === 'function'
    ? `folder-${crypto.randomUUID()}`
    : `folder-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
}

export function addLocalContactGroup(
  state: LocalContactGroupsState,
  scope: string,
  name: string,
  explicitGroupId?: string
): LocalContactGroupsState {
  const trimmed = name.trim();
  if (!trimmed) return state;
  const now = new Date().toISOString();
  const nextOrder =
    state.groups.reduce(
      (maxOrder, item) => Math.max(maxOrder, item.sort_order),
      -1
    ) + 1;
  const id = explicitGroupId?.trim() || generateLocalContactGroupId();
  return {
    ...state,
    groups: [
      ...state.groups,
      {
        group_id: id,
        workspace_id: scope,
        name: trimmed,
        sort_order: nextOrder,
        created_at: now,
        updated_at: now,
      },
    ],
  };
}

export function renameLocalContactGroup(
  state: LocalContactGroupsState,
  groupId: string,
  name: string
): LocalContactGroupsState {
  const trimmed = name.trim();
  if (!trimmed) return state;
  const now = new Date().toISOString();
  return {
    ...state,
    groups: state.groups.map((item) =>
      item.group_id === groupId
        ? { ...item, name: trimmed, updated_at: now }
        : item
    ),
  };
}

export function deleteLocalContactGroup(
  state: LocalContactGroupsState,
  groupId: string
): LocalContactGroupsState {
  const groups = state.groups.filter((item) => item.group_id !== groupId);
  const assignments: Record<string, string> = {};
  for (const [entryKey, assignedId] of Object.entries(state.assignments)) {
    if (assignedId !== groupId) {
      assignments[entryKey] = assignedId;
    }
  }
  return { groups, assignments };
}

export function assignLocalContactGroup(
  state: LocalContactGroupsState,
  entryKey: string,
  sectionId: string | null
): LocalContactGroupsState {
  const key = entryKey.trim();
  if (!key) return state;
  const nextAssignments = { ...state.assignments };
  if (!sectionId || sectionId === UNGROUPED_SECTION_ID) {
    delete nextAssignments[key];
    return { ...state, assignments: nextAssignments };
  }
  if (!state.groups.some((item) => item.group_id === sectionId)) {
    return state;
  }
  nextAssignments[key] = sectionId;
  return { ...state, assignments: nextAssignments };
}
