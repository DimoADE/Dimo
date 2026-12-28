import { act, renderHook, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { beforeEach, describe, expect, it, vi } from 'vitest';

const { createMock, sendTurnMock, listInputsMock, cancelInputMock } =
  vi.hoisted(() => ({
    createMock: vi.fn(),
    sendTurnMock: vi.fn(),
    listInputsMock: vi.fn(),
    cancelInputMock: vi.fn(),
  }));

vi.mock('@/lib/api', () => ({
  sessionsApi: { create: createMock },
}));

vi.mock('@/features/agents/sendAgentRuntimeTurn', () => ({
  sendAgentRuntimeTurn: sendTurnMock,
}));

vi.mock('@/features/conversation/conversationApi', () => ({
  conversationApi: {
    listInputs: listInputsMock,
    cancelInput: cancelInputMock,
  },
}));

import { useFollowUpSend } from './useFollowUpSend';
import {
  subscribeToOptimisticConversationTurns,
  type OptimisticConversationTurnEvent,
} from '@/features/conversation/optimisticTurnEvents';
import { formatSessionComposerCommand } from '@/components/tasks/follow-up/sessionComposerStructuredTokens';

function renderFollowUpSend() {
  const queryClient = new QueryClient();
  const wrapper = ({ children }: { children: React.ReactNode }) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );

  return renderHook(
    () =>
      useFollowUpSend({
        sessionId: undefined,
        workspaceId: 'ws-1',
        isNewSessionMode: true,
        message: '你好',
        executorProfileId: { executor: 'codex' as const } as never,
        conflictMarkdown: null,
        reviewMarkdown: '',
        clearComments: vi.fn(),
        onAfterSendCleanup: vi.fn(),
        onSelectSession: vi.fn(),
        onSessionCreated: vi.fn(),
      }),
    { wrapper }
  );
}

describe('useFollowUpSend', () => {
  beforeEach(() => {
    createMock.mockReset();
    sendTurnMock.mockReset();
    listInputsMock.mockReset();
    cancelInputMock.mockReset();
    listInputsMock.mockResolvedValue([]);
    cancelInputMock.mockResolvedValue({});
  });

  it('sends the newly selected history policy after a rerender', async () => {
    sendTurnMock.mockResolvedValue({});
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const clearComments = vi.fn();
    const onAfterSendCleanup = vi.fn();
    const executorProfileId = { executor: 'codex' };
    const images: string[] = [];
    const { result, rerender } = renderHook(
      ({ policy }: { policy: 'portable' | 'fresh' }) =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: 'continue',
          executorProfileId,
          images,
          continuationPolicy: policy,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments,
          onAfterSendCleanup,
        }),
      { wrapper, initialProps: { policy: 'portable' } }
    );
    rerender({ policy: 'fresh' });
    await act(async () => {
      await result.current.onSendFollowUp();
    });
    expect(sendTurnMock).toHaveBeenCalledWith(
      expect.objectContaining({
        continuationPolicy: 'fresh',
      })
    );
  });

  it('continues with another Agent in the same conversation with the selected history policy', async () => {
    sendTurnMock.mockResolvedValue({});
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          sessionExecutor: 'claude_code',
          workspaceId: 'ws-1',
          message: 'continue',
          executorProfileId: { executor: 'codex' },
          continuationPolicy: 'portable',
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper }
    );
    await act(async () => {
      await result.current.onSendFollowUp();
    });
    expect(createMock).not.toHaveBeenCalled();
    expect(sendTurnMock).toHaveBeenCalledWith(
      expect.objectContaining({
        sessionId: 'conversation-1',
        executorProfileId: { executor: 'codex' },
        continuationPolicy: 'portable',
      })
    );
  });

  it('creates a session and sends the turn exactly once for one message', async () => {
    let resolveCreate: (value: {
      id: string;
      workspace_id: string;
    }) => void = () => {};
    createMock.mockReturnValue(
      new Promise((resolve) => {
        resolveCreate = resolve;
      })
    );
    sendTurnMock.mockResolvedValue({});

    const { result } = renderFollowUpSend();

    // The first invocation is awaiting `sessionsApi.create`; a re-entrant
    // callback at the same acceptance boundary must be a no-op.
    await act(async () => {
      void result.current.onSendFollowUp();
      void result.current.onSendFollowUp();
      await Promise.resolve();
    });

    expect(createMock).toHaveBeenCalledTimes(1);

    await act(async () => {
      resolveCreate({ id: 'sess-1', workspace_id: 'ws-1' });
      await Promise.resolve();
    });

    await waitFor(() => expect(sendTurnMock).toHaveBeenCalledTimes(1));
  });

  it('publishes the optimistic user turn before the runtime request settles', async () => {
    sendTurnMock.mockReturnValue(new Promise(() => {}));
    const onBeforeSend = vi.fn();
    const events: OptimisticConversationTurnEvent[] = [];
    const unsubscribe = subscribeToOptimisticConversationTurns((event) =>
      events.push(event)
    );
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: '立即显示等待状态',
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
          onBeforeSend,
        }),
      { wrapper }
    );

    try {
      act(() => {
        void result.current.onSendFollowUp();
      });

      expect(events).toEqual([
        expect.objectContaining({
          type: 'add',
          conversationId: 'conversation-1',
          turn: expect.objectContaining({
            role: 'user',
            blocks: [{ type: 'text', text: '立即显示等待状态' }],
          }),
        }),
      ]);
      expect(onBeforeSend).toHaveBeenCalledOnce();
    } finally {
      unsubscribe();
    }
  });

  it('includes attached images in the payload and optimistic user turn', async () => {
    sendTurnMock.mockReturnValue(new Promise(() => {}));
    const events: OptimisticConversationTurnEvent[] = [];
    const unsubscribe = subscribeToOptimisticConversationTurns((event) =>
      events.push(event)
    );
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: 'Please inspect this.',
          images: ['.vibe-images/screen.png'],
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper }
    );

    try {
      act(() => {
        void result.current.onSendFollowUp();
      });

      expect(events).toEqual([
        expect.objectContaining({
          type: 'add',
          conversationId: 'conversation-1',
          turn: expect.objectContaining({
            role: 'user',
            blocks: [
              { type: 'text', text: 'Please inspect this.' },
              {
                type: 'image',
                data: '',
                mime_type: 'image/png',
                uri: '.vibe-images/screen.png',
              },
            ],
          }),
        }),
      ]);
      expect(sendTurnMock).toHaveBeenCalledWith(
        expect.objectContaining({
          text: 'Please inspect this.',
          displayText: 'Please inspect this.',
          images: ['.vibe-images/screen.png'],
        })
      );
    } finally {
      unsubscribe();
    }
  });

  it('invalidates the existing session list after its first turn starts', async () => {
    sendTurnMock.mockResolvedValue({});
    const queryClient = new QueryClient();
    const summariesKey = ['workspaceSessions', 'ws-1', 'summaries'];
    queryClient.setQueryData(summariesKey, [
      {
        id: 'conversation-1',
        first_prompt: null,
        display_name: '新会话',
      },
    ]);
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: '修复会话标题功能',
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper }
    );

    await act(async () => {
      await result.current.onSendFollowUp();
    });

    expect(queryClient.getQueryState(summariesKey)?.isInvalidated).toBe(true);
  });

  it('exposes the in-flight submit operation so the queue can hide it', async () => {
    let resolveSend: (value: unknown) => void = () => {};
    sendTurnMock.mockReturnValue(
      new Promise((resolve) => {
        resolveSend = resolve;
      })
    );
    const onPendingOperationIdChange = vi.fn();
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: 'hello',
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
          onPendingOperationIdChange,
        }),
      { wrapper }
    );

    await act(async () => {
      void result.current.onSubmitFollowUp('hello');
      await Promise.resolve();
    });

    expect(onPendingOperationIdChange).toHaveBeenCalledWith(expect.any(String));
    const operationId = onPendingOperationIdChange.mock.calls[0]?.[0];
    expect(operationId).toEqual(expect.any(String));

    await act(async () => {
      resolveSend({});
      await Promise.resolve();
    });

    expect(onPendingOperationIdChange).toHaveBeenLastCalledWith(null);
  });

  it('sends the composer value supplied by the Enter submission frame', async () => {
    sendTurnMock.mockResolvedValue({});
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: 'stale draft',
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper }
    );

    await act(async () => {
      await result.current.onSubmitFollowUp('current composer text');
    });

    expect(sendTurnMock).toHaveBeenCalledWith(
      expect.objectContaining({
        text: 'current composer text',
        displayText: 'current composer text',
      })
    );
  });

  it('sends a skill token as the invocation name while preserving its structured display text', async () => {
    sendTurnMock.mockResolvedValue({});
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const tokenizedMessage = `${formatSessionComposerCommand({
      type: '/',
      key: 'skill:/Users/mac/.codex/skills/drawio/drawio:drawio',
      value: '/skill:/Users/mac/.codex/skills/drawio/drawio:drawio',
    })} draw the architecture`;
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: tokenizedMessage,
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper }
    );

    await act(async () => {
      await result.current.onSendFollowUp();
    });

    expect(sendTurnMock).toHaveBeenCalledWith(
      expect.objectContaining({
        text: '/drawio draw the architecture',
        displayText: tokenizedMessage,
      })
    );
  });

  it('restores the accepted draft when the runtime rejects the turn', async () => {
    sendTurnMock.mockRejectedValue(new Error('runtime unavailable'));
    const onBeforeSend = vi.fn();
    const onSendFailure = vi.fn();
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: 'keep this draft',
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onBeforeSend,
          onSendFailure,
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper }
    );

    await act(async () => {
      await result.current.onSendFollowUp();
    });

    expect(onBeforeSend).toHaveBeenCalledOnce();
    expect(onSendFailure).toHaveBeenCalledWith('keep this draft');
  });

  it('cleans up after send when the input was accepted even if the runtime call fails', async () => {
    const onAfterSendCleanup = vi.fn();
    const onPendingOperationIdChange = vi.fn();
    sendTurnMock.mockRejectedValue(new Error('runtime unavailable'));
    listInputsMock.mockImplementation(async () => {
      const operationId = onPendingOperationIdChange.mock.calls[0]?.[0];
      return [
        {
          id: 'input-1',
          status: 'queued',
          operationId,
          revision: 1,
        },
      ];
    });
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: 'keep this draft',
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup,
          onPendingOperationIdChange,
        }),
      { wrapper }
    );

    await act(async () => {
      await result.current.onSendFollowUp();
    });

    expect(onAfterSendCleanup).toHaveBeenCalledOnce();
  });

  it('sends stable agent mention URIs unchanged to the parent agent', async () => {
    sendTurnMock.mockResolvedValue({});
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const message =
      'Compare [&Codex](dimo://agent/codex) and [&Claude Code](dimo://agent/claude_code)';
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message,
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper }
    );

    await act(async () => {
      await result.current.onSendFollowUp();
    });

    expect(sendTurnMock).toHaveBeenCalledWith(
      expect.objectContaining({ text: message })
    );
  });

  it('reuses the same operation id when the first submit times out', async () => {
    sendTurnMock
      .mockRejectedValueOnce(new Error('timeout'))
      .mockResolvedValueOnce({});
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: 'retry this send',
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper }
    );

    await act(async () => {
      await result.current.onSendFollowUp();
    });
    await act(async () => {
      await result.current.onSendFollowUp();
    });

    expect(sendTurnMock).toHaveBeenCalledTimes(2);
    const firstOperationId = sendTurnMock.mock.calls[0]?.[0]?.operationId;
    const secondOperationId = sendTurnMock.mock.calls[1]?.[0]?.operationId;
    expect(firstOperationId).toEqual(expect.any(String));
    expect(secondOperationId).toBe(firstOperationId);
  });

  it('sends PluginAction identity with its editable prompt text', async () => {
    sendTurnMock.mockResolvedValue({});
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const action = formatSessionComposerCommand({
      type: '!',
      key: 'dimo.office/create-presentation|创建 PPT',
      value: '',
    });
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: `${action}请把重点改成季度复盘`,
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper }
    );

    await act(async () => {
      await result.current.onSendFollowUp();
    });

    expect(sendTurnMock).toHaveBeenCalledWith(
      expect.objectContaining({
        text: '请把重点改成季度复盘',
        workflowRefs: [
          {
            pluginId: 'dimo.office',
            workflowId: 'create-presentation',
          },
        ],
      })
    );
  });

  it('cancels a leftover queued input when the user sends a different message', async () => {
    sendTurnMock
      .mockRejectedValueOnce(new Error('timeout'))
      .mockResolvedValueOnce({});
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result, rerender } = renderHook(
      ({ message }) =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message,
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper, initialProps: { message: 'old leftover' } }
    );

    await act(async () => {
      await result.current.onSendFollowUp();
    });
    const abandonedId = sendTurnMock.mock.calls[0]?.[0]?.operationId as string;
    listInputsMock.mockResolvedValueOnce([
      {
        id: 'input-1',
        operationId: abandonedId,
        status: 'queued',
        revision: 1,
      },
    ]);
    rerender({ message: 'brand new prompt' });
    await act(async () => {
      await result.current.onSendFollowUp();
    });

    expect(cancelInputMock).toHaveBeenCalledWith({
      conversationId: 'conversation-1',
      inputId: 'input-1',
      expectedRevision: 1,
    });
    expect(sendTurnMock.mock.calls[1]?.[0]?.operationId).not.toBe(abandonedId);
  });

  it('does not restore the draft when submit already accepted the durable input', async () => {
    sendTurnMock.mockRejectedValue(new Error('transport dropped'));
    listInputsMock.mockImplementation(async () => {
      const operationId = sendTurnMock.mock.calls[0]?.[0]?.operationId;
      return [
        {
          id: 'input-accepted',
          operationId,
          status: 'queued',
          revision: 1,
        },
      ];
    });
    const onSendFailure = vi.fn();
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: 'already queued',
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onSendFailure,
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper }
    );

    await act(async () => {
      await result.current.onSendFollowUp();
    });

    expect(listInputsMock).toHaveBeenCalled();
    expect(onSendFailure).not.toHaveBeenCalled();
  });

  it('validates missing workspaceId before calling onBeforeSend so drafts and attachments are never wiped without recovery', async () => {
    const onBeforeSend = vi.fn();
    const onSendFailure = vi.fn();
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: undefined,
          workspaceId: undefined,
          isNewSessionMode: true,
          message: 'preserve me',
          images: ['.vibe-images/keep.png'],
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onBeforeSend,
          onSendFailure,
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper }
    );

    await act(async () => {
      await result.current.onSendFollowUp();
    });

    expect(onBeforeSend).not.toHaveBeenCalled();
    expect(createMock).not.toHaveBeenCalled();
    expect(sendTurnMock).not.toHaveBeenCalled();
    expect(onSendFailure).toHaveBeenCalledWith('preserve me');
  });

  it('removes the optimistic turn immediately when submitInput queues behind a concurrent turn (turn == null)', async () => {
    sendTurnMock.mockResolvedValue({
      input: { id: 'input-queued-1', status: 'queued' },
      turn: null,
    });
    const events: OptimisticConversationTurnEvent[] = [];
    const unsubscribe = subscribeToOptimisticConversationTurns((event) =>
      events.push(event)
    );
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: 'queued behind concurrent turn',
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper }
    );

    try {
      await act(async () => {
        await result.current.onSendFollowUp();
      });

      expect(events).toHaveLength(2);
      expect(events[0]).toMatchObject({
        type: 'add',
        conversationId: 'conversation-1',
      });
      const addedTurnId =
        events[0]?.type === 'add' ? events[0].turn.id : undefined;
      expect(events[1]).toEqual({
        type: 'remove',
        conversationId: 'conversation-1',
        turnId: addedTurnId,
      });
    } finally {
      unsubscribe();
    }
  });

  it('includes standalone fileRefs as resource blocks in buildOptimisticUserTurnBlocks', async () => {
    const { buildOptimisticUserTurnBlocks } = await import('./useFollowUpSend');
    expect(
      buildOptimisticUserTurnBlocks({
        displayText: 'Check this file',
        images: [],
        fileRefs: [{ path: 'src/Main.tsx', startLine: 10, endLine: 25 }],
      })
    ).toEqual([
      { type: 'text', text: 'Check this file' },
      {
        type: 'resource',
        uri: 'src/Main.tsx:10-25',
        title: 'Main.tsx',
      },
    ]);
  });

  it('forwards providerInstanceId to sendAgentRuntimeTurn', async () => {
    sendTurnMock.mockResolvedValue({
      input: { id: 'in-1', status: 'dispatched' },
    });
    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: 'conversation-1',
          workspaceId: 'ws-1',
          message: 'hello provider',
          executorProfileId: { executor: 'codex' as const } as never,
          providerInstanceId: 'inst-custom-9',
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
        }),
      { wrapper }
    );

    await act(async () => {
      await result.current.onSendFollowUp();
    });

    expect(sendTurnMock).toHaveBeenCalledWith(
      expect.objectContaining({
        providerInstanceId: 'inst-custom-9',
      })
    );
  });

  it('preserves operationId for idempotent retry when creating a new session transitions sessionId to the created session', async () => {
    createMock.mockResolvedValue({ id: 'sess-new', workspace_id: 'ws-1' });
    sendTurnMock
      .mockRejectedValueOnce(new Error('network timeout'))
      .mockResolvedValueOnce({});

    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const onSendFailure = vi.fn();
    const onAfterSendCleanup = vi.fn();
    const clearComments = vi.fn();

    const { result, rerender } = renderHook(
      ({
        sessionId,
        isNewSessionMode,
      }: {
        sessionId?: string;
        isNewSessionMode: boolean;
      }) =>
        useFollowUpSend({
          sessionId,
          workspaceId: 'ws-1',
          isNewSessionMode,
          message: 'first turn on new session',
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments,
          onSendFailure,
          onAfterSendCleanup,
          onSelectSession: (nextId) => {
            rerender({ sessionId: nextId, isNewSessionMode: false });
          },
        }),
      {
        wrapper,
        initialProps: {
          sessionId: undefined as string | undefined,
          isNewSessionMode: true,
        },
      }
    );

    await act(async () => {
      await result.current.onSendFollowUp();
    });

    expect(onSendFailure).toHaveBeenCalledWith('first turn on new session');
    expect(onAfterSendCleanup).not.toHaveBeenCalled();

    // Retry on the newly created session — must reuse the exact same operationId
    await act(async () => {
      await result.current.onSendFollowUp();
    });

    expect(sendTurnMock).toHaveBeenCalledTimes(2);
    const firstOpId = sendTurnMock.mock.calls[0]?.[0]?.operationId;
    const secondOpId = sendTurnMock.mock.calls[1]?.[0]?.operationId;
    expect(firstOpId).toEqual(expect.any(String));
    expect(secondOpId).toBe(firstOpId);
    expect(onAfterSendCleanup).toHaveBeenCalledTimes(1);
    expect(clearComments).toHaveBeenCalledTimes(1);
  });

  it('does not clear or overwrite another session draft when user switches sessions while a new-session send is in flight', async () => {
    createMock.mockResolvedValue({ id: 'sess-new', workspace_id: 'ws-1' });
    let resolveTurn: (value: unknown) => void = () => {};
    sendTurnMock.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveTurn = resolve;
        })
    );

    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
    const clearComments = vi.fn();
    const onAfterSendCleanup = vi.fn();
    const onSendFailure = vi.fn();

    const { result, rerender } = renderHook(
      ({
        sessionId,
        isNewSessionMode,
      }: {
        sessionId?: string;
        isNewSessionMode: boolean;
      }) =>
        useFollowUpSend({
          sessionId,
          workspaceId: 'ws-1',
          isNewSessionMode,
          message: 'created session prompt',
          executorProfileId: { executor: 'codex' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments,
          onSendFailure,
          onAfterSendCleanup,
          onSelectSession: (nextId) => {
            rerender({ sessionId: nextId, isNewSessionMode: false });
          },
        }),
      {
        wrapper,
        initialProps: {
          sessionId: undefined as string | undefined,
          isNewSessionMode: true,
        },
      }
    );

    let sendPromise!: Promise<void>;
    await act(async () => {
      sendPromise = result.current.onSendFollowUp();
      await Promise.resolve();
      await Promise.resolve();
    });

    // User switches away to another session before the runtime turn resolves
    rerender({ sessionId: 'sess-other', isNewSessionMode: false });

    await act(async () => {
      resolveTurn({});
      await sendPromise;
    });

    expect(clearComments).not.toHaveBeenCalled();
    expect(onAfterSendCleanup).not.toHaveBeenCalled();
    expect(onSendFailure).not.toHaveBeenCalled();

    // Also verify failure rollback & acceptedInput recovery do not contaminate sess-other
    let rejectTurn: (error: Error) => void = () => {};
    sendTurnMock.mockImplementationOnce(
      () =>
        new Promise((_resolve, reject) => {
          rejectTurn = reject;
        })
    );
    rerender({ sessionId: undefined, isNewSessionMode: true });

    await act(async () => {
      sendPromise = result.current.onSendFollowUp();
      await Promise.resolve();
      await Promise.resolve();
    });

    rerender({ sessionId: 'sess-other', isNewSessionMode: false });

    await act(async () => {
      rejectTurn(new Error('network error'));
      await sendPromise;
    });

    expect(onSendFailure).not.toHaveBeenCalled();
    expect(onAfterSendCleanup).not.toHaveBeenCalled();
    expect(result.current.followUpError).toBeNull();
  });

  it('publishes the optimistic user turn before onSelectSession and onSessionCreated on first send (Issue #150)', async () => {
    createMock.mockResolvedValue({ id: 'sess-first', workspace_id: 'ws-1' });
    sendTurnMock.mockResolvedValue({});

    const callOrder: string[] = [];
    const unsubscribe = subscribeToOptimisticConversationTurns((event) => {
      if (event.type === 'add') {
        callOrder.push(`optimistic:${event.conversationId}`);
      }
    });

    const queryClient = new QueryClient();
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );

    const { result } = renderHook(
      () =>
        useFollowUpSend({
          sessionId: undefined,
          workspaceId: 'ws-1',
          isNewSessionMode: true,
          message: 'hello pi',
          executorProfileId: { executor: 'pi' as const } as never,
          conflictMarkdown: null,
          reviewMarkdown: '',
          clearComments: vi.fn(),
          onAfterSendCleanup: vi.fn(),
          onSelectSession: (id) => {
            callOrder.push(`select:${id}`);
          },
          onSessionCreated: ({ sessionId }) => {
            callOrder.push(`created:${sessionId}`);
          },
        }),
      { wrapper }
    );

    try {
      await act(async () => {
        await result.current.onSendFollowUp();
      });

      expect(callOrder).toEqual([
        'optimistic:sess-first',
        'select:sess-first',
        'created:sess-first',
      ]);
      expect(listInputsMock).not.toHaveBeenCalled();
    } finally {
      unsubscribe();
    }
  });
});
