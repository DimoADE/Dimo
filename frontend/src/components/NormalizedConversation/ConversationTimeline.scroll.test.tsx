import { Profiler } from 'react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, waitFor } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { WorkspaceWithSession } from '@/types/attempt';
import {
  ConversationStatusProvider,
  useConversationStatus,
  useOptionalConversationStatusActions,
} from '@/contexts/ConversationStatusContext';
import {
  CONVERSATION_SCROLL_TO_GOAL_EVENT,
  CONVERSATION_SCROLL_TO_QUOTE_EVENT,
  CONVERSATION_SCROLL_TO_TURN_EVENT,
} from '@/lib/conversationScroll';
import { timelineItemsForEntry } from '@/features/conversation/store/selectors';
import { getConversationTimelineView } from '@/features/conversation/conversationTimelineRegistry';
import type { ConversationTimelineTurn } from '@/features/conversation/conversationStore';
import ConversationTimeline from './ConversationTimeline';

const history = vi.hoisted<{
  view: ReturnType<typeof getConversationTimelineView> | null;
}>(() => ({ view: null }));
vi.mock('@/features/conversation/useConversationTimeline', () => ({
  useConversationTimeline: () => history.view,
}));
vi.mock('@/components/ConfigProvider', () => ({
  useUserSystem: () => ({ config: null }),
  useOptionalUserSystem: () => null,
}));
vi.mock('@/components/context-menu', () => ({
  useAppContextMenu: () => ({ open: vi.fn(), openSurfaceMenu: vi.fn() }),
}));

const attempt: WorkspaceWithSession = {
  id: 'scroll-workspace',
  project_id: 'scroll-project',
  task_id: 'scroll-task',
  parent_workspace_id: null,
  container_ref: null,
  branch: 'main',
  use_worktree: false,
  agent_working_dir: null,
  setup_completed_at: null,
  created_at: '2026-11-13T00:00:00Z',
  updated_at: '2026-11-13T00:00:00Z',
  archived: false,
  pinned: false,
  name: 'Scroll test',
  session: {
    id: 'scroll-session',
    workspace_id: 'scroll-workspace',
    task_id: null,
    name: 'Scroll test',
    initial_prompt: null,
    status: 'todo',
    executor: null,
    external_session_id: null,
    agent_id: null,
    provider_instance_id: null,
    parent_session_id: null,
    parent_tool_use_id: null,
    delegation_call_id: null,
    created_at: '2026-11-13T00:00:00Z',
    updated_at: '2026-11-13T00:00:00Z',
  },
};

let viewportHeight = 0;
let viewportWidth = 600;
let rowHeight = 128;
let dynamicLayoutMode = false;
const resizeObservers = new Set<() => void>();
const intersectionObservers = new Set<(isIntersecting: boolean) => void>();
const layoutMocks: { mockRestore: () => void }[] = [];
const scrollToDescriptor = Object.getOwnPropertyDescriptor(
  HTMLElement.prototype,
  'scrollTo'
);
let queryClient: QueryClient;

function historyView(
  count: number
): ReturnType<typeof getConversationTimelineView> {
  const timeline: ConversationTimelineTurn[] = Array.from(
    { length: count },
    (_, index) => ({
      key: `message-${index}`,
      phase: 'persisted',
      revision: 1n,
      turn: {
        id: `turn-${index}:user`,
        role: 'user',
        timestamp: '2026-11-13T00:00:00Z',
        blocks: [{ type: 'text', text: `Message ${index}` }],
      },
    })
  );
  return {
    ...getConversationTimelineView(null),
    timeline,
    items: timeline.map((item) => ({ kind: 'message', revision: 1n, item })),
    loading: false,
  };
}

beforeEach(() => {
  viewportHeight = 0;
  viewportWidth = 600;
  rowHeight = 128;
  dynamicLayoutMode = false;
  history.view = historyView(20);
  queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  queryClient.setQueryData(['attemptRepo', attempt.id], []);
  vi.stubGlobal(
    'ResizeObserver',
    class {
      private targets = new Set<Element>();
      constructor(private callback: (entries: { target: Element }[]) => void) {}
      private notify = () => {
        this.callback(Array.from(this.targets, (target) => ({ target })));
      };
      observe(target: Element) {
        this.targets.add(target);
        resizeObservers.add(this.notify);
      }
      unobserve(target: Element) {
        this.targets.delete(target);
      }
      disconnect() {
        this.targets.clear();
        resizeObservers.delete(this.notify);
      }
    }
  );
  vi.stubGlobal(
    'IntersectionObserver',
    class {
      private targets = new Set<Element>();
      constructor(
        private callback: (
          entries: { target: Element; isIntersecting: boolean }[]
        ) => void
      ) {}
      private notify = (isIntersecting: boolean) => {
        this.callback(
          Array.from(this.targets, (target) => ({ target, isIntersecting }))
        );
      };
      observe(target: Element) {
        this.targets.add(target);
        intersectionObservers.add(this.notify);
      }
      unobserve(target: Element) {
        this.targets.delete(target);
      }
      disconnect() {
        this.targets.clear();
        intersectionObservers.delete(this.notify);
      }
    }
  );
  layoutMocks.push(
    vi
      .spyOn(HTMLElement.prototype, 'clientHeight', 'get')
      .mockImplementation(function (this: HTMLElement) {
        if (!this.isConnected) return 0;
        return this.dataset.panel === 'conversation-logs'
          ? viewportHeight
          : 120;
      }),
    vi
      .spyOn(HTMLElement.prototype, 'clientWidth', 'get')
      .mockImplementation(function (this: HTMLElement) {
        return this.isConnected ? viewportWidth : 0;
      }),
    vi
      .spyOn(HTMLElement.prototype, 'offsetHeight', 'get')
      .mockImplementation(function (this: HTMLElement) {
        if (!this.isConnected) return 0;
        if (!dynamicLayoutMode) return 128;
        if (this.hasAttribute('data-index')) return rowHeight;
        const rows = this.querySelectorAll(':scope > [data-index]');
        if (rows.length > 0) return rows.length * rowHeight;
        return rowHeight;
      }),
    vi
      .spyOn(HTMLElement.prototype, 'scrollHeight', 'get')
      .mockImplementation(function (this: HTMLElement) {
        if (
          !this.isConnected ||
          this.dataset.panel !== 'conversation-logs' ||
          viewportHeight <= 0
        ) {
          return 0;
        }
        if (!dynamicLayoutMode) return 2560;
        const list = this.querySelector<HTMLElement>('[style*="height:"]');
        const parsed = list ? parseFloat(list.style.height) : NaN;
        if (Number.isFinite(parsed) && parsed > 0) return parsed;
        return (history.view?.items.length ?? 20) * rowHeight;
      })
  );
  Object.defineProperty(HTMLElement.prototype, 'scrollTo', {
    configurable: true,
    value: function (this: HTMLElement, options: ScrollToOptions | number) {
      if (typeof options !== 'number') this.scrollTop = options.top ?? 0;
    },
  });
});

afterEach(() => {
  queryClient.clear();
  layoutMocks.splice(0).forEach((mock) => mock.mockRestore());
  vi.unstubAllGlobals();
  resizeObservers.clear();
  intersectionObservers.clear();
  if (scrollToDescriptor) {
    Object.defineProperty(
      HTMLElement.prototype,
      'scrollTo',
      scrollToDescriptor
    );
  } else {
    Reflect.deleteProperty(HTMLElement.prototype, 'scrollTo');
  }
});

function timelineElement(workspace = attempt) {
  return (
    <MemoryRouter
      future={{ v7_startTransition: true, v7_relativeSplatPath: true }}
    >
      <QueryClientProvider client={queryClient}>
        <ConversationTimeline attempt={workspace} task={null} />
      </QueryClientProvider>
    </MemoryRouter>
  );
}

function resizeViewport(height: number) {
  act(() => {
    viewportHeight = height;
    Array.from(resizeObservers).forEach((notify) => notify());
  });
}

function setSurfaceIntersecting(isIntersecting: boolean) {
  act(() => {
    Array.from(intersectionObservers).forEach((notify) =>
      notify(isIntersecting)
    );
  });
}

async function nextFrame() {
  await act(async () => {
    await new Promise((resolve) => requestAnimationFrame(resolve));
  });
}

describe('opening a conversation', () => {
  it('opens at the latest message when a hidden panel acquires its size', async () => {
    const { container } = render(timelineElement());
    const viewport = container.querySelector<HTMLElement>(
      '[data-panel="conversation-logs"]'
    );
    expect(viewport).not.toBeNull();
    await nextFrame();
    resizeViewport(400);
    await waitFor(() =>
      expect(viewport?.scrollTop).toBeGreaterThanOrEqual(2000)
    );
  });

  it('keeps the reading position on resize after the user scrolls up', async () => {
    viewportHeight = 400;
    const { container } = render(timelineElement());
    const viewport = container.querySelector<HTMLElement>(
      '[data-panel="conversation-logs"]'
    );
    if (!viewport) throw new Error('Conversation viewport was not rendered');
    await waitFor(() =>
      expect(viewport.scrollTop).toBeGreaterThanOrEqual(2000)
    );
    fireEvent.wheel(viewport, { deltaY: -100 });
    viewport.scrollTop = 1000;
    fireEvent.scroll(viewport);

    resizeViewport(0);
    resizeViewport(500);
    await nextFrame();

    expect(viewport.scrollTop).toBe(1000);
  });

  it('pins asynchronously loaded history when its panel becomes visible', async () => {
    history.view = { ...historyView(0), loading: true };
    const { container, rerender } = render(timelineElement());
    await nextFrame();

    history.view = historyView(20);
    rerender(timelineElement());
    await nextFrame();
    resizeViewport(400);

    const viewport = container.querySelector<HTMLElement>(
      '[data-panel="conversation-logs"]'
    );
    await waitFor(() =>
      expect(viewport?.scrollTop).toBeGreaterThanOrEqual(2000)
    );
  });

  it('opens another session at the bottom after reading older messages', async () => {
    viewportHeight = 400;
    const { container, rerender } = render(timelineElement());
    const viewport = container.querySelector<HTMLElement>(
      '[data-panel="conversation-logs"]'
    );
    if (!viewport) throw new Error('Conversation viewport was not rendered');
    await nextFrame();
    fireEvent.wheel(viewport, { deltaY: -100 });
    viewport.scrollTop = 1000;
    fireEvent.scroll(viewport);

    if (!attempt.session) throw new Error('Missing test session');
    rerender(
      timelineElement({
        ...attempt,
        session: { ...attempt.session, id: 'another-scroll-session' },
      })
    );
    await nextFrame();

    expect(viewport.scrollTop).toBeGreaterThanOrEqual(2000);
  });

  it('does not jump to the top when scrolling up one wheel notch from the bottom', async () => {
    viewportHeight = 400;
    const { container } = render(timelineElement());
    const viewport = container.querySelector<HTMLElement>(
      '[data-panel="conversation-logs"]'
    );
    if (!viewport) throw new Error('Conversation viewport was not rendered');
    await waitFor(() =>
      expect(viewport.scrollTop).toBeGreaterThanOrEqual(2000)
    );

    const beforeScrollTop = viewport.scrollTop;
    fireEvent.wheel(viewport, { deltaY: -100 });
    viewport.scrollTop = beforeScrollTop - 100;
    fireEvent.scroll(viewport);
    await nextFrame();
    await nextFrame();

    // TanStack Virtual may apply a positive scroll-anchoring delta when newly
    // mounted rows above the viewport measure taller than the 72px estimate,
    // keeping the read item stationary; scrollTop must never snap back to 0.
    expect(viewport.scrollTop).toBeGreaterThan(1500);

    // Subsequent upward scroll across already-measured rows moves upward smoothly.
    const settledScrollTop = viewport.scrollTop;
    fireEvent.wheel(viewport, { deltaY: -120 });
    viewport.scrollTop = settledScrollTop - 120;
    fireEvent.scroll(viewport);
    await nextFrame();
    expect(viewport.scrollTop).toBeGreaterThan(1300);
    expect(viewport.scrollTop).toBeLessThanOrEqual(settledScrollTop);
  });

  it('scrolls to an earlier hidden turn when clicking its piano-key tick instead of snapping back down', async () => {
    viewportHeight = 400;
    history.view = historyView(40);
    const { container, getByRole } = render(timelineElement());
    const viewport = container.querySelector<HTMLElement>(
      '[data-panel="conversation-logs"]'
    );
    if (!viewport) throw new Error('Conversation viewport was not rendered');
    await waitFor(() =>
      expect(viewport.scrollTop).toBeGreaterThanOrEqual(2000)
    );

    const firstTick = getByRole('button', { name: '跳转到第 1 条消息' });
    fireEvent.click(firstTick);
    await nextFrame();
    await nextFrame();

    expect(viewport.scrollTop).toBeLessThan(200);
  });

  it('synchronously realigns list height, window transform, and scrollTop on rapid narrow-to-wide resize', async () => {
    dynamicLayoutMode = true;
    viewportHeight = 400;
    viewportWidth = 340;
    rowHeight = 240;
    const { container } = render(timelineElement());
    const viewport = container.querySelector<HTMLElement>(
      '[data-panel="conversation-logs"]'
    );
    if (!viewport) throw new Error('Conversation viewport was not rendered');
    await waitFor(() =>
      expect(viewport.scrollTop).toBeGreaterThanOrEqual(4000)
    );
    // Deliver the browser's settled scroll event at the bottom before dragging.
    viewport.scrollTop = Math.max(0, viewport.scrollHeight - viewportHeight);
    fireEvent.scroll(viewport);
    await nextFrame();

    const list = viewport.querySelector<HTMLElement>('[style*="height:"]');
    const virtualWindow = list?.firstElementChild as HTMLElement | null;
    if (!list || !virtualWindow) {
      throw new Error('Virtual list container was not rendered');
    }

    // Simulate rapid sash drag from narrow (tall wrapped rows) to wide (short unwrapped rows)
    // and assert geometry is aligned synchronously before the next animation frame paints.
    act(() => {
      viewportWidth = 960;
      rowHeight = 96;
      Array.from(resizeObservers).forEach((notify) => notify());
    });

    const match = /translateY\((-?\d+(?:\.\d+)?)px\)/.exec(
      virtualWindow.style.transform
    );
    const windowTop = match ? Number(match[1]) : 0;
    const windowBottom = windowTop + virtualWindow.offsetHeight;
    const viewTop = viewport.scrollTop;
    const viewBottom = viewTop + viewportHeight;

    // Viewport must intersect the painted window immediately (zero blank white frame).
    expect(windowBottom).toBeGreaterThan(viewTop + 1);
    expect(windowTop).toBeLessThan(viewBottom - 1);
    expect(parseFloat(list.style.height)).toBeLessThan(3000);
    expect(viewport.scrollTop).toBeLessThanOrEqual(
      Math.max(0, viewport.scrollHeight - viewportHeight) + 1
    );

    // Rebound rapidly from wide back to narrow and confirm the painted window still covers the viewport.
    act(() => {
      viewportWidth = 320;
      rowHeight = 260;
      Array.from(resizeObservers).forEach((notify) => notify());
    });

    const reboundMatch = /translateY\((-?\d+(?:\.\d+)?)px\)/.exec(
      virtualWindow.style.transform
    );
    const reboundTop = reboundMatch ? Number(reboundMatch[1]) : 0;
    const reboundBottom = reboundTop + virtualWindow.offsetHeight;
    expect(reboundBottom).toBeGreaterThan(viewport.scrollTop + 1);
    expect(reboundTop).toBeLessThan(viewport.scrollTop + viewportHeight - 1);
  });

  it('restores the bottom of a long session after Dockview detaches and re-attaches the tab DOM', async () => {
    viewportHeight = 400;
    history.view = historyView(40);
    const { container } = render(timelineElement());
    const viewport = container.querySelector<HTMLElement>(
      '[data-panel="conversation-logs"]'
    );
    if (!viewport) throw new Error('Conversation viewport was not rendered');
    await waitFor(() =>
      expect(viewport.scrollTop).toBeGreaterThanOrEqual(2000)
    );
    setSurfaceIntersecting(true);

    // Simulate Dockview `onlyWhenVisible` switching away from Tab A to Tab B:
    // the DOM subtree is removed from document, Chromium resets scrollTop to 0,
    // and ResizeObserver does not fire a 0px entry for disconnected elements.
    const parent = container.parentElement;
    if (!parent) throw new Error('Expected test container parent');
    parent.removeChild(container);
    viewport.scrollTop = 0;
    setSurfaceIntersecting(false);
    fireEvent.scroll(viewport);
    await nextFrame();

    // Simulate switching back from Tab B to Tab A at the same viewport height.
    parent.appendChild(container);
    expect(viewport.scrollTop).toBe(0);
    setSurfaceIntersecting(true);
    await nextFrame();

    expect(viewport.scrollTop).toBeGreaterThanOrEqual(2000);
  });

  it('restores a mid-conversation reading offset after Dockview detaches and re-attaches the tab DOM', async () => {
    viewportHeight = 400;
    history.view = historyView(40);
    const { container } = render(timelineElement());
    const viewport = container.querySelector<HTMLElement>(
      '[data-panel="conversation-logs"]'
    );
    if (!viewport) throw new Error('Conversation viewport was not rendered');
    await waitFor(() =>
      expect(viewport.scrollTop).toBeGreaterThanOrEqual(2000)
    );
    setSurfaceIntersecting(true);

    // User scrolls up into the middle of the long session.
    fireEvent.wheel(viewport, { deltaY: -120 });
    viewport.scrollTop = 1200;
    fireEvent.scroll(viewport);
    await nextFrame();
    expect(viewport.scrollTop).toBe(1200);

    // Switch away to another tab: Dockview detaches DOM and Chromium zeroes scrollTop.
    const parent = container.parentElement;
    if (!parent) throw new Error('Expected test container parent');
    parent.removeChild(container);
    viewport.scrollTop = 0;
    setSurfaceIntersecting(false);
    await nextFrame();

    // Switch back to the long session: scrollTop must return to 1200, not 0.
    parent.appendChild(container);
    setSurfaceIntersecting(true);
    await nextFrame();

    expect(viewport.scrollTop).toBe(1200);
  });

  it('restores a mid-conversation reading offset when display:none zeroes scrollTop across a 0 -> >0 resize reveal', async () => {
    viewportHeight = 400;
    history.view = historyView(40);
    const { container } = render(timelineElement());
    const viewport = container.querySelector<HTMLElement>(
      '[data-panel="conversation-logs"]'
    );
    if (!viewport) throw new Error('Conversation viewport was not rendered');
    await waitFor(() =>
      expect(viewport.scrollTop).toBeGreaterThanOrEqual(2000)
    );

    fireEvent.wheel(viewport, { deltaY: -120 });
    viewport.scrollTop = 1100;
    fireEvent.scroll(viewport);
    await nextFrame();
    expect(viewport.scrollTop).toBe(1100);

    // Simulate KeepAliveSurface `display: none` resetting scrollTop to 0 and
    // collapsing viewport height to 0 before revealing again.
    viewport.scrollTop = 0;
    resizeViewport(0);
    resizeViewport(500);
    await nextFrame();

    expect(viewport.scrollTop).toBe(1100);
  });

  it('restores mid-conversation reading offset on dimo:conversation-portal-reattached even without hidden-frame observer transitions', async () => {
    viewportHeight = 400;
    history.view = historyView(40);
    const { container } = render(timelineElement());
    const viewport = container.querySelector<HTMLElement>(
      '[data-panel="conversation-logs"]'
    );
    if (!viewport) throw new Error('Conversation viewport was not rendered');
    await waitFor(() =>
      expect(viewport.scrollTop).toBeGreaterThanOrEqual(2000)
    );

    // User scrolls up into the middle of the conversation.
    fireEvent.wheel(viewport, { deltaY: -120 });
    viewport.scrollTop = 1200;
    fireEvent.scroll(viewport);
    await nextFrame();
    expect(viewport.scrollTop).toBe(1200);

    // Simulate Chromium zeroing scrollTop on synchronous portal reparenting
    // without IntersectionObserver or ResizeObserver seeing a hidden frame.
    viewport.scrollTop = 0;
    act(() => {
      viewport.dispatchEvent(
        new CustomEvent('dimo:conversation-portal-reattached', {
          detail: { savedScrollTop: 1200 },
        })
      );
    });
    await nextFrame();

    expect(viewport.scrollTop).toBe(1200);
  });

  it('does not re-render or disturb scroll in conversation A when conversation B toggles a process fold', async () => {
    const { useExpandable } = await import('@/stores/useExpandableStore');
    const { renderHook } = await import('@testing-library/react');
    viewportHeight = 400;
    history.view = historyView(20);

    let onAtBottomCalls = 0;
    const { container } = render(
      <MemoryRouter
        future={{ v7_startTransition: true, v7_relativeSplatPath: true }}
      >
        <QueryClientProvider client={queryClient}>
          <ConversationTimeline
            attempt={attempt}
            task={null}
            onAtBottomChange={() => {
              onAtBottomCalls += 1;
            }}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );
    const viewport = container.querySelector<HTMLElement>(
      '[data-panel="conversation-logs"]'
    );
    if (!viewport) throw new Error('Conversation viewport was not rendered');
    await waitFor(() =>
      expect(viewport.scrollTop).toBeGreaterThanOrEqual(2000)
    );

    // Simulate clicking a local aria-expanded popover/menu in node A that does
    // not write to useExpandableStore (so expansionInViewRef was armed).
    const menuBtn = document.createElement('button');
    menuBtn.setAttribute('aria-expanded', 'false');
    viewport.appendChild(menuBtn);
    fireEvent.click(menuBtn);

    const callsBefore = onAtBottomCalls;
    const scrollBefore = viewport.scrollTop;

    // Sibling node B toggles its own process fold in useExpandableStore.
    const { result } = renderHook(() =>
      useExpandable('process:other-session-turn:0', false)
    );
    act(() => {
      result.current[1](true);
    });
    await nextFrame();

    // Node A must NOT detach from bottom or change scrollTop because of node B's process fold.
    expect(onAtBottomCalls).toBe(callsBefore);
    expect(viewport.scrollTop).toBe(scrollBefore);
  });

  it('keeps ConversationStatusContext setNotices no-op on equal arrays and isolates ConversationTimeline from notice updates', async () => {
    viewportHeight = 400;
    history.view = historyView(5);
    let statusConsumerRenders = 0;
    let timelineRenders = 0;
    let triggerSetNotices:
      | ReturnType<typeof useConversationStatus>['setNotices']
      | null = null;

    function StatusReader() {
      const { notices } = useConversationStatus();
      statusConsumerRenders += 1;
      return <div data-notice-count={notices.length} />;
    }

    function StatusWriter() {
      const actions = useOptionalConversationStatusActions();
      triggerSetNotices = actions?.setNotices ?? null;
      return null;
    }

    render(
      <MemoryRouter
        future={{ v7_startTransition: true, v7_relativeSplatPath: true }}
      >
        <QueryClientProvider client={queryClient}>
          <ConversationStatusProvider enabled>
            <StatusReader />
            <StatusWriter />
            <Profiler
              id="timeline"
              onRender={() => {
                timelineRenders += 1;
              }}
            >
              <ConversationTimeline attempt={attempt} task={null} />
            </Profiler>
          </ConversationStatusProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    await nextFrame();
    const consumerBefore = statusConsumerRenders;
    const timelineBefore = timelineRenders;

    // Setting an empty notices array when already empty is a strict no-op.
    act(() => {
      triggerSetNotices?.([]);
    });
    expect(statusConsumerRenders).toBe(consumerBefore);
    expect(timelineRenders).toBe(timelineBefore);

    // Updating notices re-renders StatusReader once, NOT ConversationTimeline.
    const notice = {
      id: 'notice-1',
      kind: 'interrupted-turn' as const,
    };
    act(() => {
      triggerSetNotices?.([notice]);
    });
    expect(statusConsumerRenders).toBe(consumerBefore + 1);
    expect(timelineRenders).toBe(timelineBefore);

    // Setting a structurally identical array is again a no-op.
    act(() => {
      triggerSetNotices?.([{ id: 'notice-1', kind: 'interrupted-turn' }]);
    });
    expect(statusConsumerRenders).toBe(consumerBefore + 1);
    expect(timelineRenders).toBe(timelineBefore);
  });

  it('preserves wrapper identity for unchanged turns in timelineItemsForEntry across streaming deltas', () => {
    const settledTurn: ConversationTimelineTurn = {
      key: 'conversation-turn-0:assistant',
      phase: 'persisted',
      revision: 1n,
      turn: {
        id: 'turn-0:assistant',
        role: 'assistant',
        timestamp: '2026-11-13T00:00:00Z',
        blocks: [{ type: 'text', text: 'First reply' }],
      },
    };
    const streamingV1: ConversationTimelineTurn = {
      key: 'conversation-turn-1:assistant',
      phase: 'streaming',
      revision: 2n,
      turn: {
        id: 'turn-1:assistant',
        role: 'assistant',
        timestamp: '2026-11-13T00:00:01Z',
        blocks: [{ type: 'text', text: 'Chunk 1' }],
      },
    };
    const streamingV2: ConversationTimelineTurn = {
      key: 'conversation-turn-1:assistant',
      phase: 'streaming',
      revision: 3n,
      turn: {
        id: 'turn-1:assistant',
        role: 'assistant',
        timestamp: '2026-11-13T00:00:01Z',
        blocks: [{ type: 'text', text: 'Chunk 1 + Chunk 2' }],
      },
    };

    const itemsV1 = timelineItemsForEntry(
      null,
      undefined,
      [settledTurn, streamingV1],
      []
    );
    const itemsV2 = timelineItemsForEntry(
      null,
      undefined,
      [settledTurn, streamingV2],
      []
    );

    expect(itemsV2[0]).toBe(itemsV1[0]);
    expect(itemsV2[1]).not.toBe(itemsV1[1]);
  });

  it('does not tear down and re-attach window scroll event listeners across streaming deltas', async () => {
    viewportHeight = 400;
    history.view = historyView(5);
    const addSpy = vi.spyOn(window, 'addEventListener');
    const removeSpy = vi.spyOn(window, 'removeEventListener');
    const externalEvents = new Set<string>([
      CONVERSATION_SCROLL_TO_TURN_EVENT,
      CONVERSATION_SCROLL_TO_GOAL_EVENT,
      CONVERSATION_SCROLL_TO_QUOTE_EVENT,
    ]);
    try {
      const { rerender } = render(timelineElement());
      await nextFrame();

      const countExternal = (spy: typeof addSpy) =>
        spy.mock.calls.filter(([type]) => externalEvents.has(String(type)))
          .length;

      const addedAfterMount = countExternal(addSpy);
      const removedAfterMount = countExternal(removeSpy);
      expect(addedAfterMount).toBe(3);

      // Simulate streaming deltas updating timelineItems multiple times.
      for (let step = 0; step < 3; step += 1) {
        const currentView: ReturnType<
          typeof getConversationTimelineView
        > | null = history.view;
        if (!currentView) throw new Error('Expected test history view');
        const nextTimeline: ConversationTimelineTurn[] = [
          ...currentView.timeline,
        ];
        nextTimeline[nextTimeline.length - 1] = {
          ...nextTimeline[nextTimeline.length - 1]!,
          phase: 'streaming',
          revision: BigInt(step + 2),
          turn: {
            ...nextTimeline[nextTimeline.length - 1]!.turn,
            blocks: [{ type: 'text', text: `Streaming chunk ${step}` }],
          },
        };
        history.view = {
          ...currentView,
          timeline: nextTimeline,
          items: nextTimeline.map((item) => ({
            kind: 'message' as const,
            revision: item.revision,
            item,
          })),
        };
        rerender(timelineElement());
      }

      expect(countExternal(addSpy)).toBe(addedAfterMount);
      expect(countExternal(removeSpy)).toBe(removedAfterMount);
    } finally {
      addSpy.mockRestore();
      removeSpy.mockRestore();
    }
  });

  it('recovers synchronously when Chromium silently resets scrollTop to 0 without firing a scroll or observer event', async () => {
    viewportHeight = 400;
    history.view = historyView(40);
    const { container, rerender } = render(timelineElement());
    const viewport = container.querySelector<HTMLElement>(
      '[data-panel="conversation-logs"]'
    );
    if (!viewport) throw new Error('Conversation viewport was not rendered');
    await waitFor(() =>
      expect(viewport.scrollTop).toBeGreaterThanOrEqual(2000)
    );

    // User scrolls up to read middle of conversation (detached from tail).
    fireEvent.wheel(viewport, { deltaY: -120 });
    viewport.scrollTop = 1200;
    fireEvent.scroll(viewport);
    await nextFrame();
    expect(viewport.scrollTop).toBe(1200);

    // Simulate silent DOM reparenting zeroing scrollTop WITHOUT scroll/IO/RO events,
    // followed by a timeline update.
    viewport.scrollTop = 0;
    const currentView = history.view!;
    const nextTimeline = [...currentView.timeline];
    nextTimeline[nextTimeline.length - 1] = {
      ...nextTimeline[nextTimeline.length - 1]!,
      phase: 'streaming',
      revision: 99n,
      turn: {
        ...nextTimeline[nextTimeline.length - 1]!.turn,
        blocks: [{ type: 'text', text: 'Updated tail' }],
      },
    };
    history.view = {
      ...currentView,
      timeline: nextTimeline,
      items: nextTimeline.map((item) => ({
        kind: 'message' as const,
        revision: item.revision,
        item,
      })),
    };
    rerender(timelineElement());
    await nextFrame();

    expect(viewport.scrollTop).toBe(1200);
  });
});
