import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { SpaceSessionList } from './SpaceSessionList';
import type { SpaceSession } from './spaceSessions';

vi.mock('@/components/workspace-session-list/WorkspaceSessionRow', () => ({
  WorkspaceSessionRow: ({
    session,
    onClick,
  }: {
    session: { id: string; name: string | null };
    onClick: () => void;
  }) => (
    <button type="button" onClick={onClick}>
      {session.name}
    </button>
  ),
}));

const primary: SpaceSession = {
  threadId: 'direct:m1',
  spaceId: 'direct:m1',
  conversationId: 'c1',
  name: '主会话',
  kind: 'dm',
  isPrimary: true,
};

const extra: SpaceSession = {
  threadId: 'direct:m1/s2',
  spaceId: 'direct:m1/s2',
  conversationId: 'c2',
  name: '竞品对比',
  kind: 'dm',
};

describe('SpaceSessionList', () => {
  it('hides when only the primary session exists', () => {
    const { container } = render(
      <SpaceSessionList
        sessions={[primary]}
        workspaceId="ws"
        onOpen={vi.fn()}
      />
    );
    expect(container).toBeEmptyDOMElement();
  });

  it('lists extra sessions and opens the selected Space', async () => {
    const onOpen = vi.fn();
    const user = userEvent.setup();
    render(
      <SpaceSessionList
        sessions={[primary, extra]}
        workspaceId="ws"
        heading="历史记录"
        includePrimary
        selectedThreadId={extra.threadId}
        onOpen={onOpen}
      />
    );
    expect(screen.getByText('历史记录')).toBeInTheDocument();
    expect(screen.getByText('主会话')).toBeInTheDocument();
    await user.click(screen.getByText('竞品对比'));
    expect(onOpen).toHaveBeenCalledWith(extra);
  });
});
