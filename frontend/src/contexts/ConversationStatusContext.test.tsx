import { useEffect } from 'react';
import { act, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import {
  ConversationStatusProvider,
  useConversationStatus,
  useOptionalConversationStatusActions,
} from './ConversationStatusContext';

describe('ConversationStatusProvider runtimeKey', () => {
  it('resets status state synchronously on runtimeKey change without unmounting children or wiping child effects', () => {
    const childMountSpy = vi.fn();
    const childUnmountSpy = vi.fn();

    function StatusConsumer({ sessionLabel }: { sessionLabel: string }) {
      const status = useConversationStatus();
      const actions = useOptionalConversationStatusActions();

      useEffect(() => {
        childMountSpy();
        return () => {
          childUnmountSpy();
        };
      }, []);

      useEffect(() => {
        actions?.setChildrenDock({
          conversationId: sessionLabel,
        });
      }, [actions, sessionLabel]);

      return (
        <div>
          <div data-testid="notices-count">{status.notices.length}</div>
          <div data-testid="bind-ready">{String(status.sessionBindReady)}</div>
          <div data-testid="dock-id">
            {status.childrenDock?.conversationId ?? 'none'}
          </div>
          <button
            type="button"
            onClick={() => {
              actions?.setSessionBindReady(true);
              actions?.setNotices([
                {
                  id: 'n-1',
                  kind: 'interrupted-turn',
                },
              ]);
            }}
          >
            populate
          </button>
        </div>
      );
    }

    const { rerender } = render(
      <ConversationStatusProvider runtimeKey="ws-1:no-session" enabled={true}>
        <StatusConsumer sessionLabel="no-session" />
      </ConversationStatusProvider>
    );

    expect(childMountSpy).toHaveBeenCalledTimes(1);
    expect(childUnmountSpy).not.toHaveBeenCalled();
    expect(screen.getByTestId('dock-id')).toHaveTextContent('no-session');

    act(() => {
      screen.getByText('populate').click();
    });
    expect(screen.getByTestId('notices-count')).toHaveTextContent('1');
    expect(screen.getByTestId('bind-ready')).toHaveTextContent('true');

    // Transitioning runtimeKey resets stale notices/bindReady without unmounting
    // children, and preserves values written by the child's effect for the new key.
    rerender(
      <ConversationStatusProvider runtimeKey="ws-1:session-1" enabled={true}>
        <StatusConsumer sessionLabel="session-1" />
      </ConversationStatusProvider>
    );

    expect(childMountSpy).toHaveBeenCalledTimes(1);
    expect(childUnmountSpy).not.toHaveBeenCalled();
    expect(screen.getByTestId('notices-count')).toHaveTextContent('0');
    expect(screen.getByTestId('bind-ready')).toHaveTextContent('false');
    expect(screen.getByTestId('dock-id')).toHaveTextContent('session-1');

    // Switching back to the previous runtimeKey must not resurrect stale state.
    rerender(
      <ConversationStatusProvider runtimeKey="ws-1:no-session" enabled={true}>
        <StatusConsumer sessionLabel="no-session" />
      </ConversationStatusProvider>
    );

    expect(childMountSpy).toHaveBeenCalledTimes(1);
    expect(childUnmountSpy).not.toHaveBeenCalled();
    expect(screen.getByTestId('notices-count')).toHaveTextContent('0');
    expect(screen.getByTestId('bind-ready')).toHaveTextContent('false');
    expect(screen.getByTestId('dock-id')).toHaveTextContent('no-session');
  });
});
