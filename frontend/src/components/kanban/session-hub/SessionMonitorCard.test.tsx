import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import { createPortal } from 'react-dom';
import { describe, expect, it, vi } from 'vitest';
import type { KanbanProjectSessionRecord } from '@/hooks/useKanbanProjectSessions';
import { TooltipProvider } from '@/components/ui/tooltip';
import { sessionsApi } from '@/lib/api';
import { SessionMonitorCard } from './SessionMonitorCard';

vi.mock('@/components/kanban/KanbanSessionConversationView', () => ({
  KanbanSessionConversationView: ({
    interactive,
    markViewed,
  }: {
    interactive?: boolean;
    markViewed?: boolean;
  }) => (
    <div
      data-testid="session-conversation"
      data-interactive={String(!!interactive)}
      data-mark-viewed={String(Boolean(markViewed))}
    >
      <button type="button" data-testid="conversation-focus-target">
        focus
      </button>
    </div>
  ),
}));

function createSession(): KanbanProjectSessionRecord {
  return {
    id: 'session-1',
    fullName: '技术重构可行性',
    updatedAt: '2026-08-08T08:00:00.000Z',
    isErrored: false,
    workspace: { id: 'workspace-1' },
  } as KanbanProjectSessionRecord;
}

describe('SessionMonitorCard', () => {
  it('keeps the execution-area action on the monitor variant', () => {
    const onMoveToExecution = vi.fn();
    const session = createSession();

    render(
      <TooltipProvider>
        <SessionMonitorCard
          session={session}
          variant="monitor"
          canUseRightPanelForSessions
          onMoveToExecution={onMoveToExecution}
          onClose={vi.fn()}
        />
      </TooltipProvider>
    );

    fireEvent.click(screen.getByRole('button', { name: '移入执行区' }));
    expect(onMoveToExecution).toHaveBeenCalledWith(session);
    expect(screen.getByTestId('session-conversation')).toHaveAttribute(
      'data-interactive',
      'false'
    );
  });

  it('separates collapse and remove actions and enables input on canvas', () => {
    const onCollapse = vi.fn();
    const onClose = vi.fn();
    const session = createSession();

    const { container } = render(
      <TooltipProvider>
        <SessionMonitorCard
          session={session}
          variant="canvas"
          onCollapse={onCollapse}
          onClose={onClose}
        />
      </TooltipProvider>
    );

    expect(
      screen.queryByRole('button', { name: '移入执行区' })
    ).not.toBeInTheDocument();
    const collapse = screen.getByRole('button', { name: '收起会话' });
    expect(collapse).not.toHaveClass('raised-control');
    expect(collapse).toHaveAttribute('data-variant', 'ghost');
    expect(collapse).toHaveAttribute('data-icon-only', '');
    expect(collapse.querySelector('.lucide-minimize-2')).not.toBeNull();
    expect(collapse).not.toHaveClass(
      'text-[var(--primary-control-foreground)]'
    );
    expect(container.firstElementChild).toHaveClass('canvas-session-window');
    expect(container.querySelector('.nowheel')).toHaveClass(
      'canvas-session-thread',
      'w-full',
      'rounded-t-xl'
    );
    expect(container.querySelector('.nowheel')).not.toHaveClass('mb-2');
    expect(container.querySelector('.nowheel')).not.toHaveClass('mx-2');
    expect(container.firstElementChild).not.toHaveClass('is-selected');
    expect(container.firstElementChild).not.toHaveClass('ring-2');
    expect(container.firstElementChild).not.toHaveClass('border-transparent');
    fireEvent.click(collapse);
    expect(onCollapse).toHaveBeenCalledWith(session);
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '从画布移除' }));
    expect(onClose).toHaveBeenCalledWith(session);
    expect(screen.getByTestId('session-conversation')).toHaveAttribute(
      'data-interactive',
      'true'
    );
  });

  it('marks a selected canvas window so its border can change', () => {
    const { container } = render(
      <TooltipProvider>
        <SessionMonitorCard
          session={createSession()}
          variant="canvas"
          selected
          onClose={vi.fn()}
        />
      </TooltipProvider>
    );
    expect(container.firstElementChild).toHaveClass('is-selected');
  });

  it('marks a running canvas window for the breathing border', () => {
    const { container } = render(
      <TooltipProvider>
        <SessionMonitorCard
          session={{ ...createSession(), isRunning: true }}
          variant="canvas"
          onClose={vi.fn()}
        />
      </TooltipProvider>
    );
    expect(container.firstElementChild).toHaveClass('is-running');
  });

  it('marks a blocked permission window for review instead of running', () => {
    const { container } = render(
      <TooltipProvider>
        <SessionMonitorCard
          session={{
            ...createSession(),
            isRunning: true,
            status: 'inreview',
          }}
          variant="canvas"
          onClose={vi.fn()}
        />
      </TooltipProvider>
    );
    expect(container.firstElementChild).toHaveClass('is-reviewing');
    expect(container.firstElementChild).not.toHaveClass('is-running');
  });

  it('marks an unviewed finished canvas window for review breathing', () => {
    const { container } = render(
      <TooltipProvider>
        <SessionMonitorCard
          session={{
            ...createSession(),
            isRunning: false,
            status: 'inreview',
          }}
          variant="canvas"
          onClose={vi.fn()}
        />
      </TooltipProvider>
    );
    expect(container.firstElementChild).toHaveClass('is-reviewing');
    expect(container.firstElementChild).not.toHaveClass('is-running');
  });

  it('applies the monitor slot color with the same hue as the session list marker', () => {
    const { container } = render(
      <TooltipProvider>
        <SessionMonitorCard
          session={createSession()}
          variant="monitor"
          slotIndex={1}
          onClose={vi.fn()}
        />
      </TooltipProvider>
    );

    expect(container.firstElementChild).toHaveClass('session-monitor-slotted');
    expect(container.firstElementChild).toHaveAttribute(
      'style',
      expect.stringContaining('--monitor-window-slot: var(--session-slot-2)')
    );
    expect(container.firstElementChild).not.toHaveClass(
      'canvas-window-slotted'
    );
  });

  it('does not apply monitor slot styling to canvas windows', () => {
    const { container } = render(
      <TooltipProvider>
        <SessionMonitorCard
          session={createSession()}
          variant="canvas"
          slotIndex={1}
          onClose={vi.fn()}
        />
      </TooltipProvider>
    );

    expect(container.firstElementChild).toHaveClass('canvas-window-slotted');
    expect(container.firstElementChild).not.toHaveClass(
      'session-monitor-slotted'
    );
    expect(container.firstElementChild).not.toHaveAttribute(
      'style',
      expect.stringContaining('--monitor-window-slot')
    );
  });

  it('applies the canvas window slot color to the shell', () => {
    const { container } = render(
      <TooltipProvider>
        <SessionMonitorCard
          session={createSession()}
          variant="canvas"
          slotIndex={1}
          onClose={vi.fn()}
        />
      </TooltipProvider>
    );
    expect(container.firstElementChild).toHaveClass('canvas-window-slotted');
    expect(container.firstElementChild).toHaveAttribute(
      'style',
      expect.stringContaining('--canvas-window-slot: var(--session-slot-2)')
    );
    expect(container.firstElementChild).toHaveAttribute(
      'style',
      expect.stringContaining('background-color')
    );
  });

  it('collapses from a double-click on the canvas title bar without removing the card', () => {
    const onCollapse = vi.fn();
    const onClose = vi.fn();
    const { container } = render(
      <TooltipProvider>
        <SessionMonitorCard
          session={createSession()}
          variant="canvas"
          onCollapse={onCollapse}
          onClose={onClose}
        />
      </TooltipProvider>
    );
    fireEvent.doubleClick(
      container.querySelector('.canvas-card-drag-handle') as HTMLElement
    );
    expect(onCollapse).toHaveBeenCalledTimes(1);
    expect(onClose).not.toHaveBeenCalled();
  });

  it('enables markViewed on focus within an unselected canvas card and marks review-ready sessions viewed on pointer down', async () => {
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const markViewedSpy = vi
      .spyOn(sessionsApi, 'markViewed')
      .mockResolvedValue({} as never);

    try {
      render(
        <QueryClientProvider client={queryClient}>
          <TooltipProvider>
            <SessionMonitorCard
              session={{
                ...createSession(),
                status: 'inreview',
                isRunning: false,
              }}
              variant="canvas"
              selected={false}
              onClose={vi.fn()}
            />
          </TooltipProvider>
        </QueryClientProvider>
      );

      const conversation = screen.getByTestId('session-conversation');
      const focusTarget = screen.getByTestId('conversation-focus-target');

      expect(conversation).toHaveAttribute('data-mark-viewed', 'false');

      fireEvent.focus(focusTarget);
      expect(conversation).toHaveAttribute('data-mark-viewed', 'true');

      fireEvent.blur(focusTarget, { relatedTarget: null });
      expect(conversation).toHaveAttribute('data-mark-viewed', 'false');

      fireEvent.pointerDown(focusTarget);
      await waitFor(() => {
        expect(markViewedSpy).toHaveBeenCalledWith('session-1');
      });
    } finally {
      markViewedSpy.mockRestore();
    }
  });

  it('tracks focus within a composer portaled from an ancestor above the canvas card', () => {
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const portalHost = document.createElement('div');

    render(
      <QueryClientProvider client={queryClient}>
        <TooltipProvider>
          <SessionMonitorCard
            session={createSession()}
            variant="canvas"
            selected={false}
            onClose={vi.fn()}
          />
          {createPortal(
            <input data-testid="portaled-card-composer" />,
            portalHost
          )}
        </TooltipProvider>
      </QueryClientProvider>
    );

    const conversation = screen.getByTestId('session-conversation');
    conversation.appendChild(portalHost);

    const composer = screen.getByTestId('portaled-card-composer');
    expect(conversation).toHaveAttribute('data-mark-viewed', 'false');

    act(() => {
      composer.focus();
    });
    expect(conversation).toHaveAttribute('data-mark-viewed', 'true');

    act(() => {
      composer.blur();
    });
    expect(conversation).toHaveAttribute('data-mark-viewed', 'false');
  });
});
