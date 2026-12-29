import type { SessionStatus } from 'shared/types';
import type { KanbanProjectSessionRecord } from '@/hooks/useKanbanProjectSessions';
import type { SidebarItem } from './spaceModel';
import type { BotConversationScope } from '@/lib/api/pulse';

export type SpaceSessionKind = 'dm' | 'group';

export type SpaceSession = {
  threadId: string;
  spaceId: string;
  conversationId: string;
  name: string;
  kind: SpaceSessionKind;
  agentId?: string | null;
  status?: string | null;
  updatedAt?: string | null;
  createdAt?: string | null;
  isPrimary?: boolean;
};

export type SidebarSessionPayload = {
  thread_id?: string;
  space_id?: string;
  conversation_id?: string;
  name?: string;
  kind?: string;
  agent_id?: string | null;
  status?: string | null;
  updated_at?: string | null;
  created_at?: string | null;
  is_primary?: boolean;
};

const SESSION_STATUSES = new Set<SessionStatus>([
  'todo',
  'inprogress',
  'inreview',
  'done',
  'archived',
]);

function asSessionStatus(value: string | null | undefined): SessionStatus {
  const status = (value ?? '').trim() as SessionStatus;
  return SESSION_STATUSES.has(status) ? status : 'todo';
}

export function parseSpaceSession(
  raw: SidebarSessionPayload
): SpaceSession | null {
  const threadId = String(raw.thread_id ?? '').trim();
  const conversationId = String(raw.conversation_id ?? '').trim();
  if (!threadId) return null;
  const kind: SpaceSessionKind = raw.kind === 'group' ? 'group' : 'dm';
  return {
    threadId,
    spaceId: String(raw.space_id ?? threadId).trim() || threadId,
    conversationId,
    name: String(raw.name ?? '').trim() || threadId,
    kind,
    agentId: raw.agent_id ?? null,
    status: raw.status ?? null,
    updatedAt: raw.updated_at ?? null,
    createdAt: raw.created_at ?? null,
    isPrimary: Boolean(raw.is_primary),
  };
}

export function parseSpaceSessions(
  raw: readonly SidebarSessionPayload[] | null | undefined
): SpaceSession[] {
  if (!raw || raw.length === 0) return [];
  return raw
    .map(parseSpaceSession)
    .filter((session): session is SpaceSession => session != null);
}

export function childSpaceSessions(
  sessions: readonly SpaceSession[]
): SpaceSession[] {
  return sessions.filter((session) => !session.isPrimary);
}

export function parseDirectMemberId(threadId: string): string | null {
  if (!threadId.startsWith('direct:')) return null;
  const rest = threadId.slice('direct:'.length).trim();
  if (!rest) return null;
  const memberId = rest.split('/')[0]?.trim() ?? '';
  return memberId || null;
}

export function isExtraDirectThread(threadId: string): boolean {
  return threadId.startsWith('direct:') && threadId.includes('/');
}

export function primaryDirectThreadId(threadId: string): string | null {
  const memberId = parseDirectMemberId(threadId);
  return memberId ? `direct:${memberId}` : null;
}

export function findSidebarIdentityItem(
  items: readonly SidebarItem[] | null | undefined,
  id: string | null | undefined
): SidebarItem | undefined {
  const needle = (id ?? '').trim();
  if (!needle || !items?.length) return undefined;
  for (const item of items) {
    if (item.thread_id === needle || item.space_id === needle) return item;
    const sessions = parseSpaceSessions(item.sessions);
    if (
      sessions.some(
        (session) => session.threadId === needle || session.spaceId === needle
      )
    ) {
      return item;
    }
  }
  const primary = primaryDirectThreadId(needle);
  if (primary && primary !== needle) {
    return items.find((item) => item.thread_id === primary);
  }
  return undefined;
}

/** Family-root thread/space id for assistant/group details opened from any session. */
export function identityDetailsThreadId(
  items: readonly SidebarItem[] | null | undefined,
  id: string | null | undefined
): string {
  const needle = (id ?? '').trim();
  const identity = findSidebarIdentityItem(items, needle);
  return identity?.thread_id || identity?.space_id || needle;
}

export function botRunsInFromOrigin(originThreadId?: string | null): {
  conversationScope: BotConversationScope;
  threadId?: string;
} {
  const origin = (originThreadId ?? '').trim();
  if (origin && isExtraDirectThread(origin)) {
    return { conversationScope: 'bound_thread', threadId: origin };
  }
  return { conversationScope: 'new_session' };
}

export function spaceSessionRecord(
  session: SpaceSession,
  workspaceId: string
): KanbanProjectSessionRecord {
  const stamp = session.updatedAt || session.createdAt || '';
  const title = session.name || session.threadId;
  return {
    id: session.conversationId || session.threadId,
    placement: {
      sessionId: session.conversationId || session.threadId,
      workspaceId,
    },
    workspace: {
      id: workspaceId,
      project_id: '',
      task_id: '',
      parent_workspace_id: null,
      container_ref: null,
      branch: '',
      use_worktree: false,
      agent_working_dir: null,
      setup_completed_at: null,
      created_at: session.createdAt || stamp,
      updated_at: stamp,
      archived: false,
      pinned: false,
      name: null,
    },
    task: null,
    taskId: null,
    name: title,
    status: asSessionStatus(session.status),
    branch: '',
    workspaceName: '',
    workspaceDisplayLabel: '',
    executor: session.agentId ?? null,
    agentId: session.agentId ?? null,
    updatedAt: stamp,
    createdAt: session.createdAt || stamp,
    firstPrompt: null,
    model: null,
    fullName: title,
    shortName: title,
    taskTitle: null,
    isCompleted: session.status === 'done',
    isRunning: session.status === 'inprogress',
    isErrored: false,
    pinnedAt: null,
    collaboration: null,
  };
}
