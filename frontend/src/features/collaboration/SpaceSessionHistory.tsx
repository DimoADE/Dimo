import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { collaborationCall } from './collaborationApi';
import { openCollaborationSessionFromList } from './sessionCollaboration';
import { SpaceSessionList } from './SpaceSessionList';
import {
  parseSpaceSessions,
  type SidebarSessionPayload,
  type SpaceSession,
} from './spaceSessions';

export function openSpaceSessionFromHistory(
  session: SpaceSession,
  member?: { memberId?: string | null; memberName?: string | null }
) {
  openCollaborationSessionFromList({
    conversationId: session.conversationId || session.threadId,
    collaboration: {
      memberId: member?.memberId || session.conversationId || session.threadId,
      memberName: member?.memberName || session.name,
      threadId: session.threadId,
      threadKind: session.kind === 'group' ? 'group' : 'direct',
      threadName: session.name,
      threadMembers: [],
    },
  });
}

export function SpaceSessionHistory({
  workspaceId,
  threadId,
  memberId,
  memberName,
}: {
  workspaceId?: string | null;
  threadId?: string | null;
  memberId?: string | null;
  memberName?: string | null;
}) {
  const { t } = useTranslation('panels');
  const [sessions, setSessions] = useState<SpaceSession[]>([]);

  useEffect(() => {
    const workspace = workspaceId?.trim() || '';
    const thread = threadId?.trim() || '';
    if (!workspace || !thread) {
      setSessions([]);
      return;
    }
    let active = true;
    void collaborationCall<{ sessions?: SidebarSessionPayload[] }>(
      'collaboration',
      'thread.listSessions',
      { workspaceId: workspace, threadId: thread }
    )
      .then((page) => {
        if (active) setSessions(parseSpaceSessions(page.sessions));
      })
      .catch(() => {
        if (active) setSessions([]);
      });
    return () => {
      active = false;
    };
  }, [threadId, workspaceId]);

  if (!workspaceId?.trim() || sessions.length === 0) return null;

  return (
    <section
      className="flex flex-col gap-2 rounded-[var(--radius)] border border-[var(--border-subtle)] bg-[var(--surface-card)] p-3 shadow-none [--workspace-session-row-bg:var(--surface-card)]"
      data-testid="session-history-card"
    >
      <SpaceSessionList
        sessions={sessions}
        workspaceId={workspaceId}
        includePrimary
        selectedThreadId={threadId}
        heading={t('sessionDetails.history')}
        onOpen={(session) =>
          openSpaceSessionFromHistory(session, { memberId, memberName })
        }
      />
    </section>
  );
}
