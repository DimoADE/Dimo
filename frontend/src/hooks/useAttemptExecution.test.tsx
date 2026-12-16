import { createElement, type ReactNode } from 'react';
import { act, renderHook } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { AgentWorkbenchProvider } from '@/features/agents/useAgentWorkbench';
import type { AgentEventEnvelope } from '@/features/agents/types';

import { useAttemptExecution } from './useAttemptExecution';

const mocks = vi.hoisted(() => ({
  cancelConversation: vi.fn(),
  cancelPrompt: vi.fn(),
  setIsStopping: vi.fn(),
  isStopping: false,
  isAttemptRunningVisible: true,
  snapshot: vi.fn(),
  agentEventListener: null as ((envelope: AgentEventEnvelope) => void) | null,
}));

vi.mock('@tanstack/react-query', () => ({
  useQueries: () => [],
}));

vi.mock('@/features/conversation/conversationApi', () => ({
  conversationApi: {
    cancel: mocks.cancelConversation,
  },
}));

vi.mock('@/features/agents/api', () => ({
  agentsApi: {
    snapshot: mocks.snapshot,
    connect: vi.fn(),
    newSession: vi.fn(),
    sendPrompt: vi.fn(),
    cancelPrompt: mocks.cancelPrompt,
    respondPermission: vi.fn(),
  },
}));

vi.mock('@/features/agents/events', () => ({
  listenToAgentEvents: vi.fn(
    async (listener: (envelope: AgentEventEnvelope) => void) => {
      mocks.agentEventListener = listener;
      return () => {
        if (mocks.agentEventListener === listener) {
          mocks.agentEventListener = null;
        }
      };
    }
  ),
}));

vi.mock('@/contexts/ExecutionProcessesContext', () => ({
  useExecutionProcessesContext: () => ({
    executionProcessesVisible: [],
    isAttemptRunningVisible: mocks.isAttemptRunningVisible,
    isLoading: false,
  }),
}));

vi.mock('@/stores/useTaskDetailsUiStore', () => ({
  useTaskStopping: () => ({
    isStopping: mocks.isStopping,
    setIsStopping: mocks.setIsStopping,
  }),
  useStopToastSuppression: () => ({
    markStopToastSuppressed: vi.fn(),
    clearStopToastSuppression: vi.fn(),
  }),
}));

vi.mock('@/lib/api', () => ({
  attemptsApi: { stop: vi.fn() },
  executionProcessesApi: { getDetails: vi.fn() },
}));

describe('useAttemptExecution', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.isStopping = false;
    mocks.isAttemptRunningVisible = true;
    mocks.agentEventListener = null;
    mocks.cancelConversation.mockResolvedValue(undefined);
    mocks.snapshot.mockResolvedValue({
      sequence: 0,
      connections: [],
      sessions: [],
      prompts: [],
      permissions: [],
      events: [],
    });
  });

  it('cancels the in-flight conversation through its public turn API', async () => {
    const { result } = renderHook(() =>
      useAttemptExecution(undefined, 'task-1', 'conversation-1')
    );

    await act(async () => {
      await result.current.stopExecution();
    });

    expect(mocks.cancelConversation).toHaveBeenCalledWith({
      conversationId: 'conversation-1',
      reason: '用户请求停止',
    });
    expect(mocks.cancelPrompt).not.toHaveBeenCalled();
  });

  it('keeps isStopping active during cold-start when only isConversationTurnInFlight is true until the turn settles', () => {
    mocks.isAttemptRunningVisible = false;
    mocks.isStopping = true;

    const { result, rerender } = renderHook(
      ({ turnInFlight }: { turnInFlight: boolean }) =>
        useAttemptExecution(
          undefined,
          'task-1',
          'conversation-1',
          turnInFlight
        ),
      { initialProps: { turnInFlight: true } }
    );

    expect(result.current.isAttemptRunning).toBe(true);
    expect(mocks.setIsStopping).not.toHaveBeenCalledWith(false);

    rerender({ turnInFlight: false });
    expect(result.current.isAttemptRunning).toBe(false);
    expect(mocks.setIsStopping).toHaveBeenCalledWith(false);
  });

  it('does not re-render Session A when workbench events fire for Session B', async () => {
    mocks.isAttemptRunningVisible = false;
    let renderCountA = 0;

    const wrapper = ({ children }: { children: ReactNode }) =>
      createElement(AgentWorkbenchProvider, null, children);

    const { result } = renderHook(
      () => {
        renderCountA += 1;
        return useAttemptExecution('attempt-a', 'task-a', 'session-a');
      },
      { wrapper }
    );

    // Wait for AgentWorkbenchProvider's initial snapshot hydration to settle.
    await act(async () => {
      await Promise.resolve();
    });

    const baselineRenders = renderCountA;
    expect(result.current.isAttemptRunning).toBe(false);
    expect(mocks.agentEventListener).not.toBeNull();

    const now = new Date().toISOString();

    // Emit a burst of workbench events for Session B.
    act(() => {
      mocks.agentEventListener?.({
        sequence: 1,
        workspace_id: 'ws-1',
        connection_id: 'conn-1',
        session_id: 'session-b',
        created_at: now,
        event: {
          kind: 'session_created',
          snapshot: {
            id: 'session-b',
            connection_id: 'conn-1',
            acp_session_id: 'acp-b',
            status: 'ready',
            queued_prompt_ids: [],
            created_at: now,
            updated_at: now,
          },
        },
      });
      mocks.agentEventListener?.({
        sequence: 2,
        workspace_id: 'ws-1',
        connection_id: 'conn-1',
        session_id: 'session-b',
        created_at: now,
        event: {
          kind: 'prompt_started',
          snapshot: {
            id: 'prompt-b',
            session_id: 'session-b',
            status: { kind: 'running' },
            text_preview: 'working on B',
            created_at: now,
            updated_at: now,
          },
        },
      });
      mocks.agentEventListener?.({
        sequence: 3,
        workspace_id: 'ws-1',
        connection_id: 'conn-1',
        session_id: 'session-b',
        created_at: now,
        event: {
          kind: 'usage',
          usage: { used: 512, limit: 4096 },
        },
      });
      mocks.agentEventListener?.({
        sequence: 4,
        workspace_id: 'ws-1',
        connection_id: 'conn-1',
        session_id: 'session-b',
        created_at: now,
        event: {
          kind: 'permission_requested',
          request: {
            id: 'perm-b',
            session_id: 'session-b',
            title: 'Run shell command',
            options: [{ id: 'allow', label: 'Allow' }],
          },
        },
      });
      mocks.agentEventListener?.({
        sequence: 5,
        workspace_id: 'ws-1',
        connection_id: 'conn-1',
        session_id: 'session-b',
        created_at: now,
        event: {
          kind: 'prompt_finished',
          finished: { prompt_id: 'prompt-b', stop_reason: 'end_turn' },
        },
      });
    });

    expect(renderCountA).toBe(baselineRenders);
    expect(result.current.isAttemptRunning).toBe(false);

    // Emit Session A's own prompt start -> must re-render and flip running state.
    act(() => {
      mocks.agentEventListener?.({
        sequence: 6,
        workspace_id: 'ws-1',
        connection_id: 'conn-1',
        session_id: 'session-a',
        created_at: now,
        event: {
          kind: 'session_created',
          snapshot: {
            id: 'session-a',
            connection_id: 'conn-1',
            acp_session_id: 'acp-a',
            status: 'ready',
            queued_prompt_ids: [],
            created_at: now,
            updated_at: now,
          },
        },
      });
      mocks.agentEventListener?.({
        sequence: 7,
        workspace_id: 'ws-1',
        connection_id: 'conn-1',
        session_id: 'session-a',
        created_at: now,
        event: {
          kind: 'prompt_started',
          snapshot: {
            id: 'prompt-a',
            session_id: 'session-a',
            status: { kind: 'running' },
            text_preview: 'working on A',
            created_at: now,
            updated_at: now,
          },
        },
      });
    });

    expect(result.current.isAttemptRunning).toBe(true);
    const rendersAfterStartA = renderCountA;

    // Session A usage event does not change active_prompt_id -> zero extra renders.
    act(() => {
      mocks.agentEventListener?.({
        sequence: 8,
        workspace_id: 'ws-1',
        connection_id: 'conn-1',
        session_id: 'session-a',
        created_at: now,
        event: {
          kind: 'usage',
          usage: { used: 2048, limit: 4096 },
        },
      });
    });

    expect(renderCountA).toBe(rendersAfterStartA);

    // Session A prompt_finished flips isAttemptRunning back to false.
    act(() => {
      mocks.agentEventListener?.({
        sequence: 9,
        workspace_id: 'ws-1',
        connection_id: 'conn-1',
        session_id: 'session-a',
        created_at: now,
        event: {
          kind: 'prompt_finished',
          finished: { prompt_id: 'prompt-a', stop_reason: 'end_turn' },
        },
      });
    });

    expect(result.current.isAttemptRunning).toBe(false);
  });
});
