import { SessionListAppearanceContext } from '@/lib/sessionListAppearance';
import { WorkspaceSessionRow } from '@/components/workspace-session-list/WorkspaceSessionRow';
import { cn } from '@/lib/utils';

import {
  childSpaceSessions,
  spaceSessionRecord,
  type SpaceSession,
} from './spaceSessions';

export function SpaceSessionList({
  sessions,
  workspaceId,
  onOpen,
  heading,
  includePrimary = false,
  selectedThreadId,
  className,
}: {
  sessions: readonly SpaceSession[];
  workspaceId: string;
  onOpen: (session: SpaceSession) => void;
  heading?: string;
  includePrimary?: boolean;
  selectedThreadId?: string | null;
  className?: string;
}) {
  const visible = includePrimary ? [...sessions] : childSpaceSessions(sessions);
  if (visible.length === 0) return null;

  return (
    <SessionListAppearanceContext.Provider value="compact">
      <div
        className={cn('collaboration-space-session-list', className)}
        data-testid="collaboration-space-session-list"
      >
        {heading ? (
          <h3 className="px-1 pb-1 text-sm font-semibold text-foreground">
            {heading}
          </h3>
        ) : null}
        <ul className="flex flex-col">
          {visible.map((session) => (
            <li key={session.threadId}>
              <WorkspaceSessionRow
                session={spaceSessionRecord(session, workspaceId)}
                isSelected={Boolean(
                  selectedThreadId &&
                    (session.threadId === selectedThreadId ||
                      session.spaceId === selectedThreadId)
                )}
                showMarker
                onClick={() => onOpen(session)}
              />
            </li>
          ))}
        </ul>
      </div>
    </SessionListAppearanceContext.Provider>
  );
}
