import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useConversationTimeline } from './useConversationTimeline';
import {
  beginConversationEngineHandoff,
  cancelConversationEngineHandoff,
  completeConversationEngineHandoff,
  resetConversationTimelineRegistryForTests,
  retainConversationTimeline,
  streamFlushDelayMs,
} from './conversationTimelineRegistry';
import { TIMELINE_OLDER_PAGE_SIZE } from './timelinePaging';
import { resetConversationKeepaliveForTests } from './conversationKeepalive';
import { publishOptimisticConversationTurn } from './optimisticTurnEvents';
import { mountBackendTransport } from '@/lib/transport/transportRegistry';
import type { BackendTransport } from '@/lib/transport/backendTransport';
import type {
  ConversationRowOp,
  ConversationRowOpBatch,
  ContentBlock,
  DbConversationDetail,
  MessageTurn,
  TimelineRow,
} from 'shared/types';

const CONVERSATION_ID = 'conversation-1';

const {
  detailMock,
  ensureSessionControlsMock,
  rebindSessionMock,
  touchMock,
  eventsSinceMock,
  timelinePageMock,
  listenMock,
  listenToAgentEventsMock,
  listeners,
  agentEventListeners,
} = vi.hoisted(() => {
  const listeners = [] as Array<(batch: ConversationRowOpBatch) => void>;
  const agentEventListeners = [] as Array<
    (envelope: {
      session_id?: string | null;
      sequence?: number;
      connection_id?: string;
      event: {
        kind: string;
        acp_session_id?: string;
        snapshot?: { status: string };
      };
    }) => void
  >;
  return {
    listeners,
    agentEventListeners,
    detailMock: vi.fn(),
    ensureSessionControlsMock: vi.fn(),
    rebindSessionMock: vi.fn(),
    touchMock: vi.fn(),
    eventsSinceMock: vi.fn(),
    timelinePageMock: vi.fn(),
    listenMock: vi.fn((handler: (batch: ConversationRowOpBatch) => void) => {
      listeners.push(handler);
      return Promise.resolve(() => {});
    }),
    listenToAgentEventsMock: vi.fn(
      (
        handler: (envelope: {
          session_id?: string | null;
          sequence?: number;
          connection_id?: string;
          event: {
            kind: string;
            acp_session_id?: string;
            snapshot?: { status: string };
          };
        }) => void
      ) => {
        agentEventListeners.push(handler);
        return Promise.resolve(() => {});
      }
    ),
  };
});

vi.mock('./conversationApi', () => ({
  conversationApi: {
    detail: detailMock,
    ensureSessionControls: ensureSessionControlsMock,
    rebindSession: rebindSessionMock,
    touch: touchMock,
    eventsSince: eventsSinceMock,
    timelinePage: timelinePageMock,
    cancel: vi.fn(),
    respondPermission: vi.fn(),
  },
}));

vi.mock('./events', () => ({
  listenToConversationEvents: listenMock,
}));

vi.mock('@/features/agents/events', () => ({
  listenToAgentEvents: listenToAgentEventsMock,
}));

function detail(): DbConversationDetail {
  return {
    summary: {
      id: CONVERSATION_ID,
      workspace_id: 'workspace-1',
      task_id: null,
      title: 'Conversation',
      title_locked: false,
      status: 'inprogress',
      agent_id: 'codex' as const,
      provider_instance_id: null,
      model: null,
      external_session_id: null,
      message_count: 0n,
      pinned_at: null,
      parent_session_id: null,
      parent_tool_use_id: null,
      delegation_call_id: null,
      created_at: '2026-07-03T00:00:00.000Z',
      updated_at: '2026-07-03T00:00:00.000Z',
    },
    turns: [],
    timeline: {
      conversation_id: CONVERSATION_ID,
      projection_version: 2,
      last_sequence: 0n,
      rows: [],
      truncated_from_start: false,
      older_cursor: null,
    },
    turns_offset: 0,
    turns_total: 0,
    user_turns_before_offset: 0,
    projection_version: 2,
    session_config_options: [],
  };
}

function messageTurn(
  id: string,
  role: 'user' | 'assistant',
  blocks: ContentBlock[]
): MessageTurn {
  return { id, role, blocks, timestamp: '2026-07-03T00:00:00.000Z' };
}

function userRow(turnId: string, text: string, revision: bigint): TimelineRow {
  return {
    row_id: `${turnId}:user`,
    revision,
    row: {
      kind: 'message_turn',
      phase: 'persisted',
      turn: messageTurn(`${turnId}:user`, 'user', [{ type: 'text', text }]),
    },
  };
}

function assistantRow(
  turnId: string,
  text: string,
  revision: bigint
): TimelineRow {
  return {
    row_id: `${turnId}:assistant`,
    revision,
    row: {
      kind: 'message_turn',
      phase: 'settled',
      turn: messageTurn(`${turnId}:assistant`, 'assistant', [
        { type: 'text', text },
      ]),
    },
  };
}

function batch(
  ops: ConversationRowOp[],
  lastSequence: bigint
): ConversationRowOpBatch {
  return {
    conversation_id: CONVERSATION_ID,
    last_sequence: lastSequence,
    ops,
    session_modes: null,
    session_config_options: null,
  };
}

function rowPage(rows: TimelineRow[], lastSequence: bigint) {
  return {
    conversation_id: CONVERSATION_ID,
    after_sequence: 0n,
    last_sequence: lastSequence,
    rows,
  };
}

describe('useConversationTimeline', () => {
  let rafCallbacks: Array<FrameRequestCallback | null> = [];

  const flushFrames = () => {
    const pending = rafCallbacks;
    rafCallbacks = [];
    pending.forEach((cb) => cb?.(0));
  };

  beforeEach(() => {
    resetConversationTimelineRegistryForTests();
    resetConversationKeepaliveForTests();
    listeners.length = 0;
    agentEventListeners.length = 0;
    detailMock.mockReset();
    ensureSessionControlsMock.mockReset();
    ensureSessionControlsMock.mockResolvedValue({
      modes: [],
      current_mode: null,
      config_options: [],
    });
    touchMock.mockReset();
    touchMock.mockResolvedValue({ ok: true, idleTimeoutSecs: 180 });
    eventsSinceMock.mockReset();
    eventsSinceMock.mockResolvedValue(rowPage([], 0n));
    timelinePageMock.mockReset();
    timelinePageMock.mockResolvedValue({
      conversation_id: CONVERSATION_ID,
      projection_version: 2,
      cursor: null,
      next_cursor: null,
      rows: [],
    });
    rafCallbacks = [];
    vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => {
      rafCallbacks.push(cb);
      return rafCallbacks.length;
    });
    vi.stubGlobal('cancelAnimationFrame', (id: number) => {
      if (id >= 1 && id <= rafCallbacks.length) rafCallbacks[id - 1] = null;
    });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('loads projected detail and applies row-op batches', async () => {
    detailMock.mockResolvedValue(detail());

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(listeners).toHaveLength(1));

    act(() => {
      listeners[0]?.(
        batch(
          [
            { op: 'upsert', row: userRow('t1', 'q', 1n) },
            { op: 'upsert', row: assistantRow('t1', 'hello', 2n) },
          ],
          2n
        )
      );
    });
    act(() => flushFrames());

    await waitFor(() => expect(result.current.timeline).toHaveLength(2));
    expect(result.current.timeline.map((row) => row.turn.role)).toEqual([
      'user',
      'assistant',
    ]);
  });

  it('drops the previous conversation when the session id changes', async () => {
    detailMock.mockImplementation(async (id: string) => ({
      ...detail(),
      summary: { ...detail().summary, id },
    }));

    const { result, rerender } = renderHook(
      ({ id }: { id: string }) => useConversationTimeline(id),
      { initialProps: { id: CONVERSATION_ID } }
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(listeners).toHaveLength(1));

    act(() => {
      listeners[0]?.(
        batch(
          [
            { op: 'upsert', row: userRow('t1', 'q', 1n) },
            { op: 'upsert', row: assistantRow('t1', 'hello', 2n) },
          ],
          2n
        )
      );
    });
    act(() => flushFrames());
    await waitFor(() => expect(result.current.timeline).toHaveLength(2));

    rerender({ id: 'conversation-2' });
    await waitFor(() =>
      expect(detailMock).toHaveBeenCalledWith('conversation-2', undefined)
    );
    await waitFor(() => expect(result.current.timeline).toHaveLength(0));

    rerender({ id: CONVERSATION_ID });
    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.timeline).toHaveLength(0);
  });

  it('keeps persisted turns visible immediately when switching back to a loaded conversation', async () => {
    let resolveReload: ((value: DbConversationDetail) => void) | null = null;
    detailMock.mockImplementation((id: string) => {
      if (id === CONVERSATION_ID && resolveReload) {
        return new Promise<DbConversationDetail>((resolve) => {
          resolveReload = resolve;
        });
      }
      return Promise.resolve({
        ...detail(),
        summary: { ...detail().summary, id },
        timeline: {
          ...detail().timeline,
          conversation_id: id,
          last_sequence: id === CONVERSATION_ID ? 2n : 0n,
          rows:
            id === CONVERSATION_ID
              ? [userRow('t1', 'q', 1n), assistantRow('t1', 'hello', 2n)]
              : [],
        },
      });
    });

    const { result, rerender } = renderHook(
      ({ id }: { id: string }) => useConversationTimeline(id),
      { initialProps: { id: CONVERSATION_ID } }
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.timeline).toHaveLength(2);

    rerender({ id: 'conversation-2' });
    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.timeline).toHaveLength(0);

    resolveReload = () => {};
    rerender({ id: CONVERSATION_ID });

    // Cached turns remain visible on the very first frame while background refresh is pending
    expect(result.current.timeline).toHaveLength(2);
  });

  it('shows the optimistic user turn and loading row in the same send frame', async () => {
    detailMock.mockResolvedValue(detail());

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));

    act(() => {
      publishOptimisticConversationTurn({
        type: 'add',
        conversationId: CONVERSATION_ID,
        turn: messageTurn('optimistic-1', 'user', [
          { type: 'text', text: 'go' },
        ]),
      });
    });

    expect(result.current.timeline.map((row) => row.turn.role)).toEqual([
      'user',
      'assistant',
    ]);
    expect(result.current.timeline.at(-1)?.phase).toBe('streaming');
  });

  it('becomes ready immediately after imported history detail succeeds without auto-binding', async () => {
    detailMock.mockResolvedValue({
      ...detail(),
      summary: {
        ...detail().summary,
        message_count: 12n,
        status: 'done',
        external_session_id: 'imported-claude-1',
      },
      session_modes: null,
      session_config_options: [],
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.sessionBindReady).toBe(true);
    expect(result.current.connecting).toBe(false);
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();
  });

  it('shows each older page when the user asks for it', async () => {
    let resolveFirst: (value: {
      conversation_id: string;
      projection_version: number;
      cursor: string | null;
      next_cursor: string | null;
      rows: TimelineRow[];
    }) => void = () => {};
    let resolveSecond: typeof resolveFirst = () => {};
    timelinePageMock
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveFirst = resolve;
          })
      )
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveSecond = resolve;
          })
      );

    detailMock.mockResolvedValue({
      ...detail(),
      summary: { ...detail().summary, message_count: 8n },
      timeline: {
        ...detail().timeline,
        last_sequence: 80n,
        truncated_from_start: true,
        older_cursor: 'cursor-seq-40-row-mid',
        rows: [assistantRow('t-tail', 'latest', 80n)],
      },
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.timeline.map((row) => row.turn.id)).toEqual([
      't-tail:assistant',
    ]);
    expect(timelinePageMock).not.toHaveBeenCalled();

    let firstPage: Promise<void> = Promise.resolve();
    act(() => {
      firstPage = result.current.loadOlder();
    });
    await waitFor(() => expect(timelinePageMock).toHaveBeenCalledTimes(1));
    expect(timelinePageMock).toHaveBeenCalledWith({
      conversationId: CONVERSATION_ID,
      cursor: 'cursor-seq-40-row-mid',
      limit: TIMELINE_OLDER_PAGE_SIZE,
    });

    await act(async () => {
      resolveFirst({
        conversation_id: CONVERSATION_ID,
        projection_version: 2,
        cursor: 'cursor-seq-40-row-mid',
        next_cursor: 'cursor-seq-1-row-early',
        rows: [userRow('t-mid', 'earlier', 40n)],
      });
      await firstPage;
    });

    await waitFor(() =>
      expect(result.current.timeline.map((row) => row.turn.id)).toEqual([
        't-mid:user',
        't-tail:assistant',
      ])
    );
    expect(timelinePageMock).toHaveBeenCalledTimes(1);
    expect(
      result.current.timeline.some((row) => row.turn.id === 't-early:user')
    ).toBe(false);

    let secondPage: Promise<void> = Promise.resolve();
    act(() => {
      secondPage = result.current.loadOlder();
    });
    await waitFor(() => expect(timelinePageMock).toHaveBeenCalledTimes(2));
    expect(timelinePageMock).toHaveBeenNthCalledWith(2, {
      conversationId: CONVERSATION_ID,
      cursor: 'cursor-seq-1-row-early',
      limit: TIMELINE_OLDER_PAGE_SIZE,
    });

    await act(async () => {
      resolveSecond({
        conversation_id: CONVERSATION_ID,
        projection_version: 2,
        cursor: 'cursor-seq-1-row-early',
        next_cursor: null,
        rows: [userRow('t-early', 'first', 1n)],
      });
      await secondPage;
    });

    await waitFor(() =>
      expect(result.current.timeline.map((row) => row.turn.id)).toEqual([
        't-early:user',
        't-mid:user',
        't-tail:assistant',
      ])
    );
  });

  it('shares one request when loadOlder overlaps an in-flight page', async () => {
    let resolveFirst: (value: {
      conversation_id: string;
      projection_version: number;
      cursor: string | null;
      next_cursor: string | null;
      rows: TimelineRow[];
    }) => void = () => {};
    timelinePageMock.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveFirst = resolve;
        })
    );

    detailMock.mockResolvedValue({
      ...detail(),
      summary: { ...detail().summary, message_count: 8n },
      timeline: {
        ...detail().timeline,
        last_sequence: 80n,
        truncated_from_start: true,
        older_cursor: String(TIMELINE_OLDER_PAGE_SIZE * 2),
        rows: [assistantRow('t-tail', 'latest', 80n)],
      },
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    let firstPage: Promise<void> = Promise.resolve();
    act(() => {
      firstPage = result.current.loadOlder();
      void result.current.loadOlder();
    });
    await waitFor(() => expect(timelinePageMock).toHaveBeenCalledTimes(1));

    await act(async () => {
      resolveFirst({
        conversation_id: CONVERSATION_ID,
        projection_version: 2,
        cursor: String(TIMELINE_OLDER_PAGE_SIZE),
        next_cursor: String(TIMELINE_OLDER_PAGE_SIZE),
        rows: [userRow('t-mid', 'earlier', 40n)],
      });
      await firstPage;
    });

    expect(timelinePageMock).toHaveBeenCalledTimes(1);
    await waitFor(() =>
      expect(result.current.timeline.map((row) => row.turn.id)).toEqual([
        't-mid:user',
        't-tail:assistant',
      ])
    );
  });

  it('refreshes from the loaded window start instead of the open tail', async () => {
    timelinePageMock.mockResolvedValueOnce({
      conversation_id: CONVERSATION_ID,
      projection_version: 2,
      cursor: '0',
      next_cursor: null,
      rows: [userRow('t-early', 'first', 1n), userRow('t-mid', 'earlier', 40n)],
    });

    const openDetail = {
      ...detail(),
      summary: { ...detail().summary, message_count: 8n },
      timeline: {
        ...detail().timeline,
        last_sequence: 80n,
        truncated_from_start: true,
        older_cursor: String(TIMELINE_OLDER_PAGE_SIZE),
        rows: [assistantRow('t-tail', 'latest', 80n)],
      },
    };
    const fullDetail = {
      ...openDetail,
      timeline: {
        ...openDetail.timeline,
        truncated_from_start: false,
        older_cursor: null,
        rows: [
          userRow('t-early', 'first', 1n),
          userRow('t-mid', 'earlier', 40n),
          assistantRow('t-tail', 'latest', 80n),
        ],
      },
    };
    detailMock.mockImplementation(
      async (_conversationId: string, window?: { fromIndex?: number }) =>
        window?.fromIndex === 0 ? fullDetail : openDetail
    );

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    await act(async () => {
      await result.current.loadOlder();
    });
    await waitFor(() =>
      expect(result.current.timeline.map((row) => row.turn.id)).toEqual([
        't-early:user',
        't-mid:user',
        't-tail:assistant',
      ])
    );

    await act(async () => {
      result.current.refresh();
    });
    await waitFor(() => expect(detailMock).toHaveBeenCalledTimes(2));
    expect(detailMock).toHaveBeenLastCalledWith(CONVERSATION_ID, {
      fromIndex: 0,
    });
    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.timeline.map((row) => row.turn.id)).toEqual([
      't-early:user',
      't-mid:user',
      't-tail:assistant',
    ]);
  });

  it('does not backfill the event log after the file window loads', async () => {
    detailMock.mockResolvedValue({
      ...detail(),
      summary: { ...detail().summary, message_count: 8n },
      timeline: {
        ...detail().timeline,
        last_sequence: 80n,
        truncated_from_start: true,
        older_cursor: '80',
        rows: [assistantRow('t80', 'tail', 80n)],
      },
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(eventsSinceMock).not.toHaveBeenCalled();
  });

  it('does not load or connect an inactive conversation surface', async () => {
    detailMock.mockResolvedValue(detail());

    renderHook(() =>
      useConversationTimeline(CONVERSATION_ID, { active: false })
    );

    await act(async () => {
      await Promise.resolve();
    });
    expect(detailMock).not.toHaveBeenCalled();
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();
    expect(touchMock).not.toHaveBeenCalled();
  });

  it('preserves loaded turns when a mounted surface temporarily becomes inactive', async () => {
    detailMock.mockResolvedValue({
      ...detail(),
      timeline: {
        ...detail().timeline,
        last_sequence: 2n,
        rows: [userRow('t1', 'hello', 1n), assistantRow('t1', 'world', 2n)],
      },
    });

    const { result, rerender } = renderHook(
      ({ active }: { active: boolean }) =>
        useConversationTimeline(CONVERSATION_ID, { active }),
      { initialProps: { active: true } }
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.timeline).toHaveLength(2);

    rerender({ active: false });
    expect(result.current.timeline).toHaveLength(2);
    expect(result.current.sessionBindReady).toBe(false);
  });

  it('shares one detail load across panels of the same conversation', async () => {
    detailMock.mockResolvedValue(detail());

    renderHook(() => useConversationTimeline(CONVERSATION_ID));
    renderHook(() => useConversationTimeline(CONVERSATION_ID));

    await waitFor(() => expect(detailMock).toHaveBeenCalledTimes(1));
  });

  it('does not auto-connect while loading or after conversation detail resolves', async () => {
    let resolveDetail: (value: DbConversationDetail) => void = () => {};
    detailMock.mockReturnValue(
      new Promise<DbConversationDetail>((resolve) => {
        resolveDetail = resolve;
      })
    );

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    expect(result.current.loading).toBe(true);
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();

    resolveDetail(detail());
    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.sessionBindReady).toBe(true);
    expect(result.current.connecting).toBe(false);
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();
    expect(touchMock).not.toHaveBeenCalled();
  });

  it('starts keepalive only after a live session_bind_ready event arrives', async () => {
    detailMock.mockResolvedValue({
      ...detail(),
      summary: {
        ...detail().summary,
        agent_id: null,
      },
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(agentEventListeners.length).toBeGreaterThan(0));
    expect(result.current.sessionBindReady).toBe(true);
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();
    expect(touchMock).not.toHaveBeenCalled();

    act(() => {
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        event: { kind: 'session_bind_ready', acp_session_id: 'acp-live-1' },
      });
    });

    await waitFor(() =>
      expect(touchMock).toHaveBeenCalledWith(CONVERSATION_ID, true)
    );
  });

  it('reconnects the agent session before reloading without resetting rows', async () => {
    detailMock.mockResolvedValue({
      ...detail(),
      summary: {
        ...detail().summary,
        message_count: 1n,
      },
      timeline: {
        ...detail().timeline,
        last_sequence: 1n,
        rows: [userRow('t1', 'keep me', 1n)],
      },
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.timeline).toHaveLength(1);
    ensureSessionControlsMock.mockClear();
    detailMock.mockClear();

    await act(async () => {
      await result.current.reconnectAndReload();
    });

    expect(ensureSessionControlsMock).toHaveBeenCalledWith(CONVERSATION_ID, {
      reload: true,
    });
    expect(detailMock).toHaveBeenCalledWith(CONVERSATION_ID, {
      fromIndex: 0,
    });
    expect(result.current.timeline).toHaveLength(1);
  });

  it('keeps projected rows visible when reconnecting fails', async () => {
    detailMock.mockResolvedValue({
      ...detail(),
      summary: { ...detail().summary, message_count: 1n },
      timeline: {
        ...detail().timeline,
        last_sequence: 1n,
        rows: [userRow('t1', 'still visible', 1n)],
      },
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );
    await waitFor(() => expect(result.current.loading).toBe(false));
    ensureSessionControlsMock.mockRejectedValueOnce(
      new Error('ACP connection failed')
    );

    await act(async () => {
      await expect(result.current.reconnectAndReload()).resolves.toBe(false);
    });

    expect(result.current.timeline).toHaveLength(1);
    expect(result.current.error).toBe('ACP connection failed');
  });

  it.each(['refresh', 'reconnectAndReload', 'resetAndReload'] as const)(
    'isolates %s from another mounted conversation',
    async (action) => {
      detailMock.mockImplementation(async (conversationId: string) => ({
        ...detail(),
        summary: { ...detail().summary, id: conversationId, message_count: 1n },
        timeline: {
          ...detail().timeline,
          conversation_id: conversationId,
          last_sequence: 1n,
          rows: [userRow(`${conversationId}-turn`, conversationId, 1n)],
        },
      }));
      const { result } = renderHook(() => ({
        first: useConversationTimeline(CONVERSATION_ID),
        other: useConversationTimeline('conversation-2'),
      }));
      await waitFor(() => {
        expect(result.current.first.loading).toBe(false);
        expect(result.current.other.loading).toBe(false);
      });
      const otherBefore = result.current.other;
      detailMock.mockClear();
      ensureSessionControlsMock.mockClear();

      await act(async () => {
        await result.current.first[action]();
      });

      expect(result.current.other).toBe(otherBefore);
      expect(result.current.other.timeline).toHaveLength(1);
      expect(detailMock).toHaveBeenCalledTimes(1);
      expect(detailMock.mock.calls[0]?.[0]).toBe(CONVERSATION_ID);
      for (const call of ensureSessionControlsMock.mock.calls) {
        expect(call[0]).toBe(CONVERSATION_ID);
      }
    }
  );

  it('keeps a newly created zero-turn conversation ready immediately without spawning ensureSessionControls', async () => {
    detailMock.mockResolvedValue({
      ...detail(),
      summary: {
        ...detail().summary,
        agent_id: 'antigravity',
        message_count: 0n,
      },
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.sessionBindReady).toBe(true);
    expect(result.current.connecting).toBe(false);
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();
  });

  it('restores lazy ready state immediately when a surface is toggled inactive and back active', async () => {
    detailMock.mockResolvedValue(detail());

    const { result, rerender } = renderHook(
      ({ active }: { active: boolean }) =>
        useConversationTimeline(CONVERSATION_ID, { active }),
      { initialProps: { active: true } }
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.sessionBindReady).toBe(true);
    expect(result.current.connecting).toBe(false);

    rerender({ active: false });
    expect(result.current.sessionBindReady).toBe(false);

    rerender({ active: true });
    await waitFor(() => expect(result.current.sessionBindReady).toBe(true));
    expect(result.current.connecting).toBe(false);
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();
  });

  it('marks the session bind-ready from a live SessionBindReady event while reconnecting', async () => {
    detailMock.mockResolvedValue(detail());
    let resolveControls: (value: {
      modes: never[];
      current_mode: null;
      config_options: never[];
    }) => void = () => {};
    ensureSessionControlsMock.mockReturnValue(
      new Promise((resolve) => {
        resolveControls = resolve;
      })
    );

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(agentEventListeners.length).toBeGreaterThan(0));

    act(() => {
      void result.current.reconnectAndReload();
    });
    expect(result.current.connecting).toBe(true);

    act(() => {
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        event: { kind: 'session_bind_ready', acp_session_id: 'acp-1' },
      });
    });

    await waitFor(() => expect(result.current.sessionBindReady).toBe(true));
    expect(result.current.connecting).toBe(false);
    resolveControls({
      modes: [],
      current_mode: null,
      config_options: [],
    });
  });

  it.each(['connecting', 'recovering', 'failed'])(
    'closes the send gate immediately when the ACP connection is %s',
    async (status) => {
      detailMock.mockResolvedValue(detail());
      const { result } = renderHook(() =>
        useConversationTimeline(CONVERSATION_ID)
      );
      await waitFor(() => expect(result.current.loading).toBe(false));
      await waitFor(() => expect(result.current.sessionBindReady).toBe(true));
      act(() => {
        agentEventListeners[0]?.({
          session_id: CONVERSATION_ID,
          event: { kind: 'connection_status_changed', snapshot: { status } },
        });
      });
      expect(result.current.sessionBindReady).toBe(false);
      expect(result.current.connecting).toBe(
        status === 'connecting' || status === 'recovering'
      );
    }
  );

  it.each(['closed', 'disconnected'])(
    'keeps the session ready and silent when an idle connection transitions to %s',
    async (status) => {
      detailMock.mockResolvedValue(detail());
      const { result } = renderHook(() =>
        useConversationTimeline(CONVERSATION_ID)
      );
      await waitFor(() => expect(result.current.loading).toBe(false));
      await waitFor(() =>
        expect(agentEventListeners.length).toBeGreaterThan(0)
      );

      act(() => {
        agentEventListeners[0]?.({
          session_id: CONVERSATION_ID,
          event: {
            kind: 'connection_status_changed',
            snapshot: { status },
          },
        });
      });

      expect(result.current.sessionBindReady).toBe(true);
      expect(result.current.connecting).toBe(false);
      expect(ensureSessionControlsMock).not.toHaveBeenCalled();
    }
  );

  it('does not reopen the send gate when an older reconnect promise resolves after failure', async () => {
    detailMock.mockResolvedValue(detail());
    let resolveControls: (value: {
      modes: never[];
      current_mode: null;
      config_options: never[];
    }) => void = () => {};
    ensureSessionControlsMock.mockReturnValue(
      new Promise((resolve) => {
        resolveControls = resolve;
      })
    );
    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );
    await waitFor(() => expect(result.current.loading).toBe(false));

    let reconnectPromise: Promise<boolean> | undefined;
    act(() => {
      reconnectPromise = result.current.reconnectAndReload();
    });
    await waitFor(() => expect(ensureSessionControlsMock).toHaveBeenCalled());
    act(() =>
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        event: {
          kind: 'connection_status_changed',
          snapshot: { status: 'failed' },
        },
      })
    );
    await act(async () => {
      resolveControls({ modes: [], current_mode: null, config_options: [] });
      await reconnectPromise;
    });
    expect(result.current.sessionBindReady).toBe(false);
    expect(result.current.connecting).toBe(false);
  });

  it('accepts a restarted Host sequence and ignores events from retired connections', async () => {
    detailMock.mockResolvedValue(detail());
    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );
    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(result.current.sessionBindReady).toBe(true));

    act(() => {
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        sequence: 100,
        connection_id: 'connection-old',
        event: {
          kind: 'connection_status_changed',
          snapshot: { status: 'recovering' },
        },
      });
    });
    expect(result.current.sessionBindReady).toBe(false);

    act(() => {
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        sequence: 1,
        connection_id: 'connection-new',
        event: { kind: 'session_bind_ready', acp_session_id: 'acp-2' },
      });
    });
    expect(result.current.sessionBindReady).toBe(true);

    act(() => {
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        sequence: 101,
        connection_id: 'connection-old',
        event: {
          kind: 'connection_status_changed',
          snapshot: { status: 'failed' },
        },
      });
    });
    expect(result.current.sessionBindReady).toBe(true);
  });

  it('does not reopen the send gate when reconnect resolves after recovery starts', async () => {
    detailMock.mockResolvedValue(detail());
    let resolveControls: (value: {
      modes: never[];
      current_mode: null;
      config_options: never[];
    }) => void = () => {};
    ensureSessionControlsMock.mockReturnValue(
      new Promise((resolve) => {
        resolveControls = resolve;
      })
    );
    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );
    await waitFor(() => expect(result.current.loading).toBe(false));

    let reconnectPromise: Promise<boolean> | undefined;
    act(() => {
      reconnectPromise = result.current.reconnectAndReload();
    });
    await waitFor(() => expect(ensureSessionControlsMock).toHaveBeenCalled());

    act(() => {
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        sequence: 1,
        connection_id: 'connection-1',
        event: {
          kind: 'connection_status_changed',
          snapshot: { status: 'recovering' },
        },
      });
    });
    await act(async () => {
      resolveControls({ modes: [], current_mode: null, config_options: [] });
      await reconnectPromise;
    });

    expect(result.current.sessionBindReady).toBe(false);
    expect(result.current.connecting).toBe(true);
  });

  it('ignores a reconnect rejection after a newer bind-ready event', async () => {
    detailMock.mockResolvedValue(detail());
    let rejectControls: (error: Error) => void = () => {};
    ensureSessionControlsMock.mockReturnValue(
      new Promise((_, reject) => {
        rejectControls = reject;
      })
    );
    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );
    await waitFor(() => expect(result.current.loading).toBe(false));

    let reconnectPromise: Promise<boolean> | undefined;
    act(() => {
      reconnectPromise = result.current.reconnectAndReload();
    });
    await waitFor(() => expect(ensureSessionControlsMock).toHaveBeenCalled());

    act(() => {
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        sequence: 1,
        connection_id: 'connection-1',
        event: { kind: 'session_bind_ready', acp_session_id: 'acp-1' },
      });
    });
    expect(result.current.sessionBindReady).toBe(true);

    await act(async () => {
      rejectControls(new Error('stale bind failure'));
      await reconnectPromise;
    });
    expect(result.current.sessionBindReady).toBe(true);
    expect(result.current.error).toBeNull();
  });

  it('completes reconnect when connection recovers to ready before ensureSessionControls resolves without session_bind_ready', async () => {
    detailMock.mockResolvedValue(detail());
    let resolveControls: (value: {
      modes: never[];
      current_mode: null;
      config_options: never[];
    }) => void = () => {};
    ensureSessionControlsMock.mockReturnValue(
      new Promise((resolve) => {
        resolveControls = resolve;
      })
    );

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );
    await waitFor(() => expect(result.current.loading).toBe(false));

    let reconnectPromise: Promise<boolean> | undefined;
    act(() => {
      reconnectPromise = result.current.reconnectAndReload();
    });
    await waitFor(() => expect(ensureSessionControlsMock).toHaveBeenCalled());

    act(() => {
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        sequence: 1,
        connection_id: 'connection-1',
        event: {
          kind: 'connection_status_changed',
          snapshot: { status: 'recovering' },
        },
      });
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        sequence: 2,
        connection_id: 'connection-1',
        event: {
          kind: 'connection_status_changed',
          snapshot: { status: 'ready' },
        },
      });
    });

    await act(async () => {
      resolveControls({
        modes: [],
        current_mode: null,
        config_options: [],
      });
      await reconnectPromise;
    });

    await waitFor(() => expect(result.current.sessionBindReady).toBe(true));
    expect(result.current.connecting).toBe(false);
    expect(result.current.connectingSince).toBeNull();
  });

  it('retires the previous connection during reconnectAndReload so its disconnect event cannot strand connecting', async () => {
    detailMock.mockResolvedValue(detail());
    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );
    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(result.current.sessionBindReady).toBe(true));

    act(() => {
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        sequence: 1,
        connection_id: 'connection-old',
        event: { kind: 'session_bind_ready', acp_session_id: 'acp-old' },
      });
    });

    let resolveReload: (value: {
      modes: never[];
      current_mode: null;
      config_options: never[];
    }) => void = () => {};
    ensureSessionControlsMock.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveReload = resolve;
      })
    );

    let reloadPromise: Promise<boolean> | undefined;
    act(() => {
      reloadPromise = result.current.reconnectAndReload();
    });
    expect(result.current.connecting).toBe(true);
    expect(result.current.connectingSince).not.toBeNull();

    act(() => {
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        sequence: 2,
        connection_id: 'connection-old',
        event: {
          kind: 'connection_status_changed',
          snapshot: { status: 'disconnected' },
        },
      });
    });

    await act(async () => {
      resolveReload({
        modes: [],
        current_mode: null,
        config_options: [],
      });
      await reloadPromise;
    });

    expect(result.current.sessionBindReady).toBe(true);
    expect(result.current.connecting).toBe(false);
    expect(result.current.connectingSince).toBeNull();
  });

  it('keeps projected controls for a zero-message conversation immediately without auto-binding', async () => {
    const projectedFastOption = {
      key: 'fast-mode',
      label: 'Fast mode',
      category: 'model_config',
      value: 'off',
      choices: [
        { value: 'off', label: 'Off' },
        { value: 'on', label: 'On' },
      ],
    };
    detailMock.mockResolvedValue({
      ...detail(),
      summary: {
        ...detail().summary,
        message_count: 0n,
      },
      session_config_options: [projectedFastOption],
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.sessionConfigOptions).toEqual([
      expect.objectContaining({ key: 'fast-mode', value: 'off' }),
    ]);
    expect(result.current.sessionBindReady).toBe(true);
    expect(result.current.connecting).toBe(false);
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();
  });

  it('does not add event-log rows on subscribe', async () => {
    detailMock.mockResolvedValue(detail());
    eventsSinceMock.mockResolvedValue(
      rowPage(
        [userRow('t1', 'sent message', 1n), assistantRow('t1', 'ok', 2n)],
        2n
      )
    );

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(eventsSinceMock).not.toHaveBeenCalled();
    expect(result.current.timeline).toHaveLength(0);
  });

  it('backfills small gaps incrementally with tombstones and falls back to detail on 404', async () => {
    const opened = {
      ...detail(),
      timeline: {
        ...detail().timeline,
        last_sequence: 1n,
        rows: [userRow('t1', 'q', 1n), userRow('t-stale', 'remove-me', 1n)],
      },
    };
    detailMock.mockResolvedValue(opened);
    eventsSinceMock.mockResolvedValueOnce({
      conversation_id: CONVERSATION_ID,
      after_sequence: 1n,
      last_sequence: 6n,
      rows: [assistantRow('t1', 'hello', 6n)],
      deleted_row_ids: ['t-stale:user'],
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(listeners).toHaveLength(1));

    act(() => {
      listeners[0]?.(
        batch(
          [
            {
              op: 'append_text',
              row_id: 't1:assistant',
              revision: 6n,
              stream: 'text',
              delta: 'x',
            },
          ],
          6n
        )
      );
      flushFrames();
    });

    await waitFor(() =>
      expect(eventsSinceMock).toHaveBeenCalledWith({
        conversationId: CONVERSATION_ID,
        afterSequence: 1n,
      })
    );
    expect(detailMock).toHaveBeenCalledTimes(1);
    await waitFor(() =>
      expect(result.current.timeline.map((row) => row.turn.id)).toEqual([
        't1:user',
        't1:assistant',
      ])
    );

    // Terminal settled upsert must NOT trigger loadDetail reload
    act(() => {
      listeners[0]?.(
        batch([{ op: 'upsert', row: assistantRow('t1', 'hello done', 7n) }], 7n)
      );
      flushFrames();
    });
    expect(detailMock).toHaveBeenCalledTimes(1);

    // Next small gap where gap RPC returns 404 falls back cleanly to loadDetail
    eventsSinceMock.mockRejectedValueOnce(
      new Error('404: unknown command conversation_rows_since')
    );
    act(() => {
      listeners[0]?.(
        batch([{ op: 'upsert', row: userRow('t2', 'after-404', 12n) }], 12n)
      );
      flushFrames();
    });
    await waitFor(() => expect(detailMock).toHaveBeenCalledTimes(2));
  });

  it('reloads the detail window on large sequence gaps (> 256) and reset: true batches', async () => {
    const opened = {
      ...detail(),
      timeline: {
        ...detail().timeline,
        last_sequence: 1n,
        rows: [userRow('t1', 'q', 1n), userRow('t2', 'truncated', 2n)],
      },
    };
    const reloadedAfterLargeGap = {
      ...detail(),
      timeline: {
        ...detail().timeline,
        last_sequence: 300n,
        rows: [userRow('t1', 'q', 1n), assistantRow('t1', 'jumped', 300n)],
      },
    };
    const reloadedAfterReset = {
      ...detail(),
      timeline: {
        ...detail().timeline,
        last_sequence: 1n,
        rows: [userRow('t1', 'q', 1n)],
      },
    };
    detailMock
      .mockResolvedValueOnce(opened)
      .mockResolvedValueOnce(reloadedAfterLargeGap)
      .mockResolvedValueOnce(reloadedAfterReset);

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(listeners).toHaveLength(1));

    // Gap of 298 (> 256) triggers full detail reload instead of eventsSince
    act(() => {
      listeners[0]?.(
        batch([{ op: 'upsert', row: assistantRow('t1', 'jumped', 300n) }], 300n)
      );
      flushFrames();
    });
    await waitFor(() => expect(detailMock).toHaveBeenCalledTimes(2));
    expect(eventsSinceMock).not.toHaveBeenCalled();

    // reset: true batch triggers forceReplaceWindow reload and drops truncated rows
    act(() => {
      listeners[0]?.({
        ...batch([{ op: 'upsert', row: userRow('t1', 'q', 1n) }], 1n),
        reset: true,
      } as ConversationRowOpBatch);
      flushFrames();
    });
    await waitFor(() => expect(detailMock).toHaveBeenCalledTimes(3));
    await waitFor(() =>
      expect(result.current.timeline.map((row) => row.turn.id)).toEqual([
        't1:user',
      ])
    );
  });

  it('accumulates streamed text deltas into one assistant bubble', async () => {
    detailMock.mockResolvedValue(detail());

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(listeners).toHaveLength(1));

    act(() => {
      listeners[0]?.(
        batch([{ op: 'upsert', row: userRow('t1', 'go', 1n) }], 1n)
      );
      for (let index = 0; index < 24; index += 1) {
        listeners[0]?.(
          batch(
            [
              {
                op: 'append_text',
                row_id: 't1:assistant',
                revision: BigInt(index + 2),
                stream: 'text',
                delta: 'x',
              },
            ],
            BigInt(index + 2)
          )
        );
      }
    });
    act(() => flushFrames());

    expect(result.current.timeline).toHaveLength(2);
    const assistant = result.current.timeline.find(
      (row) => row.turn.role === 'assistant'
    );
    expect(assistant?.turn.blocks).toEqual([
      { type: 'text', text: 'x'.repeat(24) },
    ]);
  });

  it('surfaces the Host error envelope message instead of [object Object]', async () => {
    detailMock.mockRejectedValue({
      code: 'bad_request',
      message: 'missing field conversationId',
      retryable: false,
      operation_id: 'op-1',
      details: null,
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.error).toBe('missing field conversationId');
  });

  it('ignores a canceled Host command so tab switches do not toast', async () => {
    let rejectDetail: ((error: unknown) => void) | undefined;
    detailMock.mockImplementation(
      () =>
        new Promise<never>((_resolve, reject) => {
          rejectDetail = reject;
        })
    );

    const { result, unmount } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(detailMock).toHaveBeenCalled());
    unmount();
    rejectDetail?.({ message: 'Request cancelled' });

    await act(async () => {
      await Promise.resolve();
    });
    expect(result.current.error).toBeNull();
  });

  it('computes adaptive streamFlushDelayMs from live character count', () => {
    expect(streamFlushDelayMs(0)).toBe(16);
    expect(streamFlushDelayMs(1024)).toBe(16);
    expect(streamFlushDelayMs(16384)).toBe(16);
    expect(streamFlushDelayMs(16385)).toBe(32);
    expect(streamFlushDelayMs(32768)).toBe(32);
    expect(streamFlushDelayMs(32769)).toBe(48);
    expect(streamFlushDelayMs(120000)).toBe(96);
  });

  it('widens the flush window when liveText exceeds 16384 chars and flushes immediately on terminal op', async () => {
    detailMock.mockResolvedValue(detail());

    const scheduledTimeouts: Array<{
      id: number;
      cb: () => void;
      delay: number;
      cancelled: boolean;
    }> = [];
    const originalSetTimeout = window.setTimeout.bind(window);
    const originalClearTimeout = window.clearTimeout.bind(window);
    const setTimeoutSpy = vi.spyOn(window, 'setTimeout').mockImplementation(((
      handler: TimerHandler,
      timeout?: number,
      ...args: unknown[]
    ) => {
      if (typeof handler === 'function' && (timeout ?? 0) >= 16) {
        const entry = {
          id: scheduledTimeouts.length + 1000,
          cb: () => (handler as (...a: unknown[]) => void)(...args),
          delay: timeout ?? 0,
          cancelled: false,
        };
        scheduledTimeouts.push(entry);
        return entry.id as unknown as number;
      }
      return originalSetTimeout(handler, timeout, ...args);
    }) as typeof window.setTimeout);
    const clearTimeoutSpy = vi
      .spyOn(window, 'clearTimeout')
      .mockImplementation(((id?: number) => {
        const match = scheduledTimeouts.find((entry) => entry.id === id);
        if (match) {
          match.cancelled = true;
          return;
        }
        originalClearTimeout(id);
      }) as typeof window.clearTimeout);

    try {
      const { result } = renderHook(() =>
        useConversationTimeline(CONVERSATION_ID)
      );

      await waitFor(() => expect(result.current.loading).toBe(false));
      await waitFor(() => expect(listeners).toHaveLength(1));

      // Seed user turn via normal rAF
      act(() => {
        listeners[0]?.(
          batch([{ op: 'upsert', row: userRow('t1', 'long reply', 1n) }], 1n)
        );
        flushFrames();
      });

      // Stream > 16384 chars of pure append_text: should schedule adaptive setTimeout (32ms)
      const chunk1 = 'a'.repeat(10000);
      const chunk2 = 'b'.repeat(10000);
      act(() => {
        listeners[0]?.(
          batch(
            [
              {
                op: 'append_text',
                row_id: 't1:assistant',
                revision: 2n,
                stream: 'text',
                delta: chunk1,
              },
            ],
            2n
          )
        );
        listeners[0]?.(
          batch(
            [
              {
                op: 'append_text',
                row_id: 't1:assistant',
                revision: 3n,
                stream: 'text',
                delta: chunk2,
              },
            ],
            3n
          )
        );
      });

      const activeTimeouts = scheduledTimeouts.filter((t) => !t.cancelled);
      expect(activeTimeouts).toHaveLength(1);
      expect(activeTimeouts[0]?.delay).toBe(32);

      // Firing the adaptive timer flushes the 20,000-char coalesced overlay
      act(() => {
        activeTimeouts[0]?.cb();
      });

      const assistantAfterTimer = result.current.timeline.find(
        (row) => row.turn.role === 'assistant'
      );
      expect(assistantAfterTimer?.turn.blocks).toEqual([
        { type: 'text', text: chunk1 + chunk2 },
      ]);

      // Next pure append_text while liveText is 20,000 chars arms another adaptive timer,
      // and a terminal upsert immediately cancels that timer and flushes in the same turn.
      const chunk3 = 'c'.repeat(2000);
      act(() => {
        listeners[0]?.(
          batch(
            [
              {
                op: 'append_text',
                row_id: 't1:assistant',
                revision: 4n,
                stream: 'text',
                delta: chunk3,
              },
            ],
            4n
          )
        );
      });

      const secondTimeout = scheduledTimeouts[scheduledTimeouts.length - 1];
      expect(secondTimeout?.cancelled).toBe(false);
      expect(secondTimeout?.delay).toBe(32);

      act(() => {
        listeners[0]?.(
          batch(
            [
              {
                op: 'upsert',
                row: assistantRow('t1', chunk1 + chunk2 + chunk3, 5n),
              },
            ],
            5n
          )
        );
      });

      // Terminal batch must cancel the pending adaptive timer and flush immediately
      expect(secondTimeout?.cancelled).toBe(true);
      const settledAssistant = result.current.timeline.find(
        (row) => row.turn.role === 'assistant'
      );
      expect(settledAssistant?.phase).toBe('settled');
      expect(settledAssistant?.turn.blocks).toEqual([
        { type: 'text', text: chunk1 + chunk2 + chunk3 },
      ]);
    } finally {
      setTimeoutSpy.mockRestore();
      clearTimeoutSpy.mockRestore();
    }
  });

  it('hydrates optimistic turns published right before ConversationTimeline mounts', async () => {
    detailMock.mockReturnValue(new Promise(() => {}));

    publishOptimisticConversationTurn({
      type: 'add',
      conversationId: CONVERSATION_ID,
      turn: messageTurn('pre-mount-opt-1', 'user', [
        { type: 'text', text: 'First prompt in newly created session' },
      ]),
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() =>
      expect(result.current.timeline.map((t) => t.turn.role)).toEqual([
        'user',
        'assistant',
      ])
    );
    expect(result.current.timeline[0]?.turn.blocks).toEqual([
      { type: 'text', text: 'First prompt in newly created session' },
    ]);
  });

  it('subscribes to live row_ops before detail resolves, replays pre-detail batches past cursor, and heals pre-detail gaps', async () => {
    let resolveDetail: (value: DbConversationDetail) => void = () => {};
    detailMock.mockReturnValue(
      new Promise((resolve) => {
        resolveDetail = resolve;
      })
    );

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    // ensureLive is active BEFORE detail resolves
    await waitFor(() => expect(listeners).toHaveLength(1));

    // A TurnCompleted / settled assistant batch arrives at seq=3 (previous_sequence=2) while detail (seq=1) is still in flight
    eventsSinceMock.mockResolvedValueOnce({
      conversation_id: CONVERSATION_ID,
      after_sequence: 1n,
      last_sequence: 3n,
      rows: [assistantRow('t1', 'Completed during open race', 3n)],
    });

    act(() => {
      listeners[0]?.({
        ...batch(
          [
            {
              op: 'upsert',
              row: assistantRow('t1', 'Completed during open race', 3n),
            },
          ],
          3n
        ),
        previous_sequence: 2n,
      });
    });

    await act(async () => {
      resolveDetail({
        ...detail(),
        timeline: {
          ...detail().timeline,
          last_sequence: 1n,
          rows: [userRow('t1', 'question', 1n)],
        },
      });
      await Promise.resolve();
    });

    await waitFor(() =>
      expect(eventsSinceMock).toHaveBeenCalledWith({
        conversationId: CONVERSATION_ID,
        afterSequence: 1n,
      })
    );
    await waitFor(() =>
      expect(
        result.current.timeline.find((r) => r.turn.role === 'assistant')?.phase
      ).toBe('settled')
    );
    expect(
      result.current.timeline.find((r) => r.turn.role === 'assistant')?.turn
        .blocks
    ).toEqual([{ type: 'text', text: 'Completed during open race' }]);
  });

  it('discards stale loadOlder timelinePage responses when loadEpoch advances before resolution', async () => {
    detailMock
      .mockResolvedValueOnce({
        ...detail(),
        timeline: {
          ...detail().timeline,
          last_sequence: 10n,
          rows: [userRow('t10', 'latest', 10n)],
          truncated_from_start: true,
          older_cursor: 'cursor-older-1',
        },
      })
      .mockResolvedValueOnce({
        ...detail(),
        timeline: {
          ...detail().timeline,
          last_sequence: 11n,
          rows: [userRow('t11', 'reloaded window', 11n)],
          truncated_from_start: false,
          older_cursor: null,
        },
      });

    let resolveOlderPage: (value: {
      conversation_id: string;
      projection_version: number;
      cursor: string;
      next_cursor: null;
      rows: TimelineRow[];
    }) => void = () => {};
    timelinePageMock.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveOlderPage = resolve;
      })
    );

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.hasEarlier).toBe(true));

    act(() => {
      void result.current.loadOlder();
    });
    await waitFor(() => expect(timelinePageMock).toHaveBeenCalledTimes(1));

    // Advance loadEpoch via refresh() before timelinePage resolves
    act(() => {
      result.current.refresh();
    });
    await waitFor(() =>
      expect(result.current.timeline.map((r) => r.turn.id)).toEqual([
        't11:user',
      ])
    );

    await act(async () => {
      resolveOlderPage({
        conversation_id: CONVERSATION_ID,
        projection_version: 2,
        cursor: 'cursor-older-1',
        next_cursor: null,
        rows: [userRow('t-stale-epoch', 'stale older row', 1n)],
      });
      await Promise.resolve();
    });

    expect(result.current.timeline.map((r) => r.turn.id)).toEqual(['t11:user']);
  });

  it('blocks stale bind events and detail controls while handoff is pending, and reloads controls lazily on complete or rollback without calling ensureSessionControls', async () => {
    detailMock.mockResolvedValue({
      ...detail(),
      summary: {
        ...detail().summary,
        agent_id: 'codex',
      },
      session_modes: {
        current_mode: 'default',
        modes: [{ id: 'default', name: 'Default' }],
      },
      session_config_options: [
        {
          key: 'model',
          label: 'Model',
          category: 'model',
          value: 'gpt-5',
          choices: [{ value: 'gpt-5', label: 'GPT-5' }],
        },
      ],
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(result.current.sessionBindReady).toBe(true));
    expect(result.current.sessionModes.modes).toHaveLength(1);
    expect(result.current.sessionConfigOptions).toHaveLength(1);
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();

    let handoffToken: number | null = null;
    act(() => {
      handoffToken = beginConversationEngineHandoff(
        CONVERSATION_ID,
        'claude_code'
      );
    });

    expect(handoffToken).not.toBeNull();
    expect(result.current.handoffPending).toBe(true);
    expect(result.current.connecting).toBe(true);
    expect(result.current.sessionBindReady).toBe(false);
    expect(result.current.agentId).toBe('claude_code');
    expect(result.current.controlsAgentId).toBe('claudecode');
    expect(result.current.sessionModes.modes).toEqual([]);
    expect(result.current.sessionConfigOptions).toEqual([]);
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();

    // Stale session_bind_ready event during pending handoff must be ignored
    act(() => {
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        event: { kind: 'session_bind_ready', acp_session_id: 'acp-stale' },
      });
    });
    expect(result.current.sessionBindReady).toBe(false);
    expect(result.current.handoffPending).toBe(true);

    // Detail refresh returning stale codex controls during pending handoff must be stripped
    detailMock.mockResolvedValueOnce({
      ...detail(),
      summary: {
        ...detail().summary,
        agent_id: 'codex',
      },
      session_modes: {
        current_mode: 'default',
        modes: [{ id: 'default', name: 'Default' }],
      },
      session_config_options: [
        {
          key: 'model',
          label: 'Model',
          category: 'model',
          value: 'gpt-5',
          choices: [{ value: 'gpt-5', label: 'GPT-5' }],
        },
      ],
    });
    await act(async () => {
      result.current.refresh();
      await Promise.resolve();
    });
    expect(result.current.agentId).toBe('claude_code');
    expect(result.current.sessionModes.modes).toEqual([]);
    expect(result.current.sessionConfigOptions).toEqual([]);
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();

    // Completing handoff clears handoffPending and restores lazy ready state
    // without spawning a live agent process via ensureSessionControls.
    act(() => {
      completeConversationEngineHandoff(CONVERSATION_ID, handoffToken);
    });

    expect(result.current.sessionBindReady).toBe(true);
    expect(result.current.connecting).toBe(false);
    expect(result.current.handoffPending).toBe(false);
    expect(result.current.agentId).toBe('claude_code');
    expect(result.current.controlsAgentId).toBe('claudecode');
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();

    // Cancelling a subsequent handoff rolls back agentId cleanly without auto-binding
    let cancelToken: number | null = null;
    act(() => {
      cancelToken = beginConversationEngineHandoff(CONVERSATION_ID, 'codex');
    });
    expect(result.current.handoffPending).toBe(true);
    expect(result.current.agentId).toBe('codex');
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();

    act(() => {
      cancelConversationEngineHandoff(
        CONVERSATION_ID,
        'claude_code',
        cancelToken
      );
    });
    expect(result.current.handoffPending).toBe(false);
    expect(result.current.agentId).toBe('claude_code');
    expect(result.current.sessionBindReady).toBe(true);
    expect(result.current.connecting).toBe(false);
    expect(ensureSessionControlsMock).not.toHaveBeenCalled();
  });

  it('replays fresh unpersisted preDetailBatches beyond detail live_sequence without duplicating overlaid text', async () => {
    let resolveDetail!: (value: DbConversationDetail) => void;
    detailMock.mockImplementationOnce(
      () =>
        new Promise<DbConversationDetail>((resolve) => {
          resolveDetail = resolve;
        })
    );

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );

    await waitFor(() => expect(listeners).toHaveLength(1));

    act(() => {
      // Buffered batch already included in detail overlay (live_sequence = 3n)
      listeners[0]?.({
        ...batch(
          [
            {
              op: 'append_text',
              row_id: 't1:assistant',
              revision: 10n,
              stream: 'text',
              delta: 'overlaid ',
            },
          ],
          10n
        ),
        previous_sequence: 10n,
        live_sequence: 3n,
      });
      // Buffered batch emitted after server snapshotted detail (live_sequence = 4n)
      listeners[0]?.({
        ...batch(
          [
            {
              op: 'append_text',
              row_id: 't1:assistant',
              revision: 10n,
              stream: 'text',
              delta: 'fresh-delta',
            },
          ],
          10n
        ),
        previous_sequence: 10n,
        live_sequence: 4n,
      });
    });

    const streamingAssistant = assistantRow('t1', 'overlaid ', 10n);
    if (streamingAssistant.row.kind === 'message_turn') {
      streamingAssistant.row.phase = 'streaming';
    }

    await act(async () => {
      resolveDetail({
        ...detail(),
        timeline: {
          ...detail().timeline,
          last_sequence: 10n,
          live_sequence: 3n,
          rows: [userRow('t1', 'prompt', 9n), streamingAssistant],
        },
      });
    });

    await waitFor(() => expect(result.current.loading).toBe(false));
    const assistant = result.current.timeline.find(
      (row) => row.turn.role === 'assistant'
    );
    const text = assistant?.turn.blocks
      .flatMap((b) => (b.type === 'text' ? [b.text] : []))
      .join('');
    expect(text).toBe('overlaid fresh-delta');
  });

  it('never triggers automatic ensureSessionControls across multiple opened conversations, tab switches, or optimistic sends', async () => {
    detailMock.mockImplementation(async (conversationId: string) => ({
      ...detail(),
      summary: {
        ...detail().summary,
        id: conversationId,
        agent_id: 'antigravity',
      },
      timeline: {
        ...detail().timeline,
        conversation_id: conversationId,
      },
    }));

    const release1 = retainConversationTimeline('conv-1');
    const release2 = retainConversationTimeline('conv-2');
    const release3 = retainConversationTimeline('conv-3');
    const release4 = retainConversationTimeline('conv-4');

    try {
      await waitFor(() => {
        expect(detailMock).toHaveBeenCalledTimes(4);
      });
      publishOptimisticConversationTurn({
        type: 'add',
        conversationId: 'conv-1',
        turn: messageTurn('opt-1', 'user', [{ type: 'text', text: 'hello' }]),
      });
      await new Promise((resolve) => setTimeout(resolve, 60));
      expect(ensureSessionControlsMock).not.toHaveBeenCalled();
      expect(touchMock).not.toHaveBeenCalled();
    } finally {
      release1();
      release2();
      release3();
      release4();
    }
  });

  it('clears stale settled currentTurnId when starting a new optimistic turn', async () => {
    detailMock.mockResolvedValue(detail());

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );
    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(listeners).toHaveLength(1));

    // Simulate live row_ops having tracked turn-1 and settled its assistant row.
    act(() => {
      listeners[0]?.(
        batch(
          [
            { op: 'upsert', row: userRow('turn-1', 'first', 1n) },
            { op: 'upsert', row: assistantRow('turn-1', 'done', 2n) },
          ],
          2n
        )
      );
      flushFrames();
    });
    expect(result.current.currentTurnId).toBe('turn-1');

    act(() => {
      result.current.sendOptimisticTurn(
        messageTurn('opt-2', 'user', [{ type: 'text', text: 'second' }])
      );
    });

    expect(result.current.currentTurnId).toBeNull();
  });

  it('preserves bindReady on idle disconnected and settles connecting plus keepalive on same-connection ready', async () => {
    detailMock.mockResolvedValue(detail());
    touchMock.mockResolvedValue({ ok: true, idleTimeoutSecs: 300 });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );
    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(agentEventListeners.length).toBeGreaterThan(0));

    act(() => {
      for (const listener of agentEventListeners) {
        listener({
          session_id: CONVERSATION_ID,
          connection_id: 'conn-1',
          sequence: 1,
          event: {
            kind: 'connection_status_changed',
            snapshot: { status: 'connecting' },
          },
        });
      }
    });
    expect(result.current.connecting).toBe(true);
    expect(result.current.sessionBindReady).toBe(false);

    // Same connection transitions connecting -> ready.
    act(() => {
      for (const listener of agentEventListeners) {
        listener({
          session_id: CONVERSATION_ID,
          connection_id: 'conn-1',
          sequence: 2,
          event: {
            kind: 'connection_status_changed',
            snapshot: { status: 'ready' },
          },
        });
      }
    });
    expect(result.current.connecting).toBe(false);
    expect(result.current.sessionBindReady).toBe(true);
    await waitFor(() => expect(touchMock).toHaveBeenCalled());

    // Idle sweep disconnects cleanly without marking the conversation unready.
    act(() => {
      for (const listener of agentEventListeners) {
        listener({
          session_id: CONVERSATION_ID,
          connection_id: 'conn-1',
          sequence: 3,
          event: {
            kind: 'connection_status_changed',
            snapshot: { status: 'disconnected' },
          },
        });
      }
    });
    expect(result.current.connecting).toBe(false);
    expect(result.current.sessionBindReady).toBe(true);
  });

  it('restarts keepalive when revisiting a conversation whose detail already has a ready bound connection', async () => {
    touchMock.mockResolvedValue({ ok: true, idleTimeoutSecs: 300 });
    detailMock.mockResolvedValue({
      ...detail(),
      timeline: {
        ...detail().timeline,
        last_sequence: 2n,
        rows: [
          {
            row_id: 'status:agent-connection',
            sort_key: '00000000000000000002:status:agent-connection',
            revision: 2n,
            row: {
              kind: 'session_notice',
              notice: {
                title: 'Agent ready',
                message: null,
                severity: 'info',
                connection_status: {
                  status: 'ready',
                  bound: true,
                  connection_id: 'conn-live',
                  message: null,
                  since: '2026-11-25T00:00:00Z',
                },
                request_status: null,
              },
            },
          },
        ],
      },
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );
    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(touchMock).toHaveBeenCalled());
  });

  it('rebindAndReload calls rebindSession, hydrates returned controls, and restarts keepalive', async () => {
    detailMock.mockResolvedValue(detail());
    touchMock.mockResolvedValue({ ok: true, idleTimeoutSecs: 300 });
    rebindSessionMock.mockReset();
    rebindSessionMock.mockResolvedValue({
      modes: [{ id: 'code', label: 'Code', description: null }],
      current_mode: 'code',
      config_options: [],
    });

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );
    await waitFor(() => expect(result.current.loading).toBe(false));

    await act(async () => {
      await result.current.rebindAndReload();
    });

    expect(rebindSessionMock).toHaveBeenCalledWith(CONVERSATION_ID);
    expect(result.current.sessionModes.current).toBe('code');
    expect(result.current.sessionBindReady).toBe(true);
    expect(result.current.connecting).toBe(false);
    expect(touchMock).toHaveBeenCalled();
  });

  it('recovers from a large sequence gap on subsequent batches after an initial detail reload failure', async () => {
    const initialDetail = {
      ...detail(),
      timeline: {
        ...detail().timeline,
        last_sequence: 1n,
        rows: [userRow('turn-1', 'hello', 1n)],
      },
    };
    const recoveredDetail = {
      ...detail(),
      timeline: {
        ...detail().timeline,
        last_sequence: 302n,
        rows: [
          userRow('turn-1', 'hello', 1n),
          assistantRow('turn-1', 'recovered after large gap', 302n),
        ],
      },
    };

    detailMock
      .mockResolvedValueOnce(initialDetail)
      .mockRejectedValueOnce(new Error('transient detail load failure'))
      .mockResolvedValueOnce(recoveredDetail);

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );
    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(detailMock).toHaveBeenCalledTimes(1);

    // Emit a large-gap batch (gap > SMALL_SEQUENCE_GAP_MAX = 256n)
    act(() => {
      for (const listener of listeners) {
        listener({
          ...batch(
            [
              {
                op: 'upsert',
                row: assistantRow('turn-1', 'gap 1', 301n),
              },
            ],
            301n
          ),
          previous_sequence: 300n,
        });
      }
      flushFrames();
    });

    await waitFor(() => expect(detailMock).toHaveBeenCalledTimes(2));
    await waitFor(() =>
      expect(result.current.error).toContain('transient detail load failure')
    );

    // A subsequent batch while the gap is still open must NOT be permanently locked out
    act(() => {
      for (const listener of listeners) {
        listener({
          ...batch(
            [
              {
                op: 'upsert',
                row: assistantRow('turn-1', 'gap 2', 302n),
              },
            ],
            302n
          ),
          previous_sequence: 301n,
        });
      }
      flushFrames();
    });

    await waitFor(() => expect(detailMock).toHaveBeenCalledTimes(3));
    await waitFor(() => {
      expect(result.current.error).toBeNull();
      expect(result.current.lastSequence).toBe(302n);
      expect(
        result.current.timeline.some(
          (item) =>
            item.turn.blocks[0]?.type === 'text' &&
            item.turn.blocks[0].text === 'recovered after large gap'
        )
      ).toBe(true);
    });
  });

  it('preserves full history and newly sent turn when stop -> error -> resend triggers session_bind_ready truncated detail reload', async () => {
    const initialDetail: DbConversationDetail = {
      ...detail(),
      summary: {
        ...detail().summary,
        agent_id: 'antigravity',
      },
      timeline: {
        ...detail().timeline,
        last_sequence: 4n,
        rows: [
          userRow('turn-1', 'first question', 1n),
          assistantRow('turn-1', 'first answer', 2n),
          userRow('turn-2', 'second question', 3n),
          assistantRow('turn-2', 'second answer', 4n),
        ],
        truncated_from_start: true,
        older_cursor: 'cursor-turn-1',
      },
    };

    const reloadAfterReconnect: DbConversationDetail = {
      ...initialDetail,
      in_flight_user_turn_id: 'turn-5',
      timeline: {
        ...initialDetail.timeline,
        last_sequence: 10n,
        // Truncated tail window (simulating OPEN_TIMELINE_ROW_LIMIT / MAX_WINDOW_BYTES)
        rows: [
          userRow('turn-4', 'stopped immediately', 7n),
          {
            row_id: 'turn-4:assistant',
            revision: 8n,
            row: {
              kind: 'message_turn',
              phase: 'cancelled',
              turn: messageTurn('turn-4:assistant', 'assistant', []),
            },
          },
          userRow('turn-5', 'new turn after error', 10n),
        ],
        truncated_from_start: true,
        older_cursor: 'cursor-turn-4',
      },
    };

    detailMock
      .mockResolvedValueOnce(initialDetail)
      .mockResolvedValueOnce(reloadAfterReconnect);

    const { result } = renderHook(() =>
      useConversationTimeline(CONVERSATION_ID)
    );
    await waitFor(() => expect(result.current.loading).toBe(false));
    await waitFor(() => expect(listeners).toHaveLength(1));
    await waitFor(() => expect(agentEventListeners).toHaveLength(1));

    // Step 0: Active session accumulates turn-3 in liveRows.
    act(() => {
      listeners[0]?.(
        batch(
          [
            { op: 'upsert', row: userRow('turn-3', 'third question', 5n) },
            { op: 'upsert', row: assistantRow('turn-3', 'third answer', 6n) },
          ],
          6n
        )
      );
      flushFrames();
    });

    // Step 1-2: User sends turn-4, immediately clicks Stop -> turn cancelled + connection failed error.
    act(() => {
      listeners[0]?.(
        batch(
          [
            { op: 'upsert', row: userRow('turn-4', 'stopped immediately', 7n) },
            {
              op: 'upsert',
              row: {
                row_id: 'turn-4:assistant',
                revision: 8n,
                row: {
                  kind: 'message_turn',
                  phase: 'cancelled',
                  turn: messageTurn('turn-4:assistant', 'assistant', []),
                },
              },
            },
          ],
          8n
        )
      );
      flushFrames();
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        connection_id: 'conn-1',
        sequence: 1,
        event: {
          kind: 'connection_status_changed',
          snapshot: { status: 'failed' },
        },
      });
    });

    // Step 3: User sends turn-5 (queued in pendingBatches before rAF) and reconnect emits session_bind_ready.
    act(() => {
      listeners[0]?.(
        batch(
          [
            {
              op: 'upsert',
              row: userRow('turn-5', 'new turn after error', 10n),
            },
          ],
          10n
        )
      );
      agentEventListeners[0]?.({
        session_id: CONVERSATION_ID,
        connection_id: 'conn-2',
        sequence: 1,
        event: { kind: 'session_bind_ready', acp_session_id: 'acp-rebound' },
      });
    });

    await waitFor(() => expect(detailMock).toHaveBeenCalledTimes(2));
    act(() => flushFrames());

    expect(result.current.timeline.map((item) => item.turn.id)).toEqual([
      'turn-1:user',
      'turn-1:assistant',
      'turn-2:user',
      'turn-2:assistant',
      'turn-3:user',
      'turn-3:assistant',
      'turn-4:user',
      'turn-4:assistant',
      'turn-5:user',
    ]);
    expect(result.current.hasEarlier).toBe(true);
  });

  it('reconciles an active streaming conversation immediately after WebTransport reconnect so turns finished during disconnect do not spin forever', async () => {
    const reconnectCallbacks = new Set<() => void>();
    const transport: BackendTransport & {
      onReconnected: (listener: () => void) => () => void;
    } = {
      environment: 'web',
      call: vi.fn(),
      onReconnected: (listener) => {
        reconnectCallbacks.add(listener);
        return () => reconnectCallbacks.delete(listener);
      },
    };
    const unmountTransport = mountBackendTransport(transport);
    try {
      const streamingDetail: DbConversationDetail = {
        ...detail(),
        in_flight_user_turn_id: 'turn-1:user',
        timeline: {
          ...detail().timeline,
          last_sequence: 2n,
          rows: [
            userRow('turn-1', 'hello', 1n),
            {
              row_id: 'turn-1:assistant',
              revision: 2n,
              row: {
                kind: 'message_turn',
                phase: 'streaming',
                turn: messageTurn('turn-1:assistant', 'assistant', [
                  { type: 'text', text: 'partial...' },
                ]),
              },
            },
          ],
        },
      };
      const settledDetail: DbConversationDetail = {
        ...detail(),
        in_flight_user_turn_id: null,
        timeline: {
          ...detail().timeline,
          last_sequence: 3n,
          rows: [
            userRow('turn-1', 'hello', 1n),
            assistantRow('turn-1', 'finished while disconnected', 3n),
          ],
        },
      };

      detailMock
        .mockResolvedValueOnce(streamingDetail)
        .mockResolvedValueOnce(settledDetail);

      const { result, unmount } = renderHook(() =>
        useConversationTimeline(CONVERSATION_ID)
      );

      await waitFor(() => expect(detailMock).toHaveBeenCalledTimes(1));
      await waitFor(() =>
        expect(result.current.timeline[1]?.phase).toBe('streaming')
      );

      // Simulate WebSocket reconnect after the turn finished during disconnect.
      act(() => {
        for (const cb of reconnectCallbacks) cb();
      });

      await waitFor(() => expect(detailMock).toHaveBeenCalledTimes(2));
      await waitFor(() =>
        expect(result.current.timeline[1]?.phase).toBe('settled')
      );
      expect(result.current.timeline[1]?.turn.blocks).toEqual([
        { type: 'text', text: 'finished while disconnected' },
      ]);
      expect(result.current.lastSequence).toBe(3n);

      unmount();
      expect(reconnectCallbacks.size).toBe(0);
    } finally {
      unmountTransport();
    }
  });
});
