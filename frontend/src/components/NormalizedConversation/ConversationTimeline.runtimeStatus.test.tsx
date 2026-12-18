import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { TimelineRow } from 'shared/types';
import type { WorkspaceWithSession } from '@/types/attempt';
import {
  ConversationStatusProvider,
  useConversationStatus,
} from '@/contexts/ConversationStatusContext';
import { EntriesProvider, useEntries } from '@/contexts/EntriesContext';
import { ConversationStatusDock } from '@/components/tasks/follow-up/ConversationStatusDock';
import { hasPendingToolApproval } from '@/components/tasks/follow-up/sessionComposerSubmit';
import { getConversationTimelineView } from '@/features/conversation/conversationTimelineRegistry';
import type { ConversationTimelineTurn } from '@/features/conversation/conversationStore';
import { AGENT_CONNECTION_RECOVERING_NOTICE_ROW_ID } from '@/features/conversation/sessionNoticeNeedsRebind';
import ConversationTimeline, {
  buildResendTurnPayload,
  timelineToPatchEntries,
} from './ConversationTimeline';

const AGENT_CONNECTION_STATUS_ROW_ID = 'runtime:connection';
const AGENT_REQUEST_STATUS_ROW_ID = 'runtime:request';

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
  id: 'runtime-workspace',
  project_id: 'runtime-project',
  task_id: 'runtime-task',
  parent_workspace_id: null,
  container_ref: null,
  branch: 'main',
  use_worktree: false,
  agent_working_dir: null,
  setup_completed_at: null,
  created_at: '2026-11-15T00:00:00Z',
  updated_at: '2026-11-15T00:00:00Z',
  archived: false,
  pinned: false,
  name: 'Runtime status test',
  session: {
    id: 'runtime-session',
    workspace_id: 'runtime-workspace',
    task_id: null,
    name: 'Runtime status test',
    initial_prompt: null,
    status: 'todo',
    executor: null,
    external_session_id: null,
    agent_id: null,
    provider_instance_id: null,
    parent_session_id: null,
    parent_tool_use_id: null,
    delegation_call_id: null,
    created_at: '2026-11-15T00:00:00Z',
    updated_at: '2026-11-15T00:00:00Z',
  },
};

function DockMirror() {
  const { notices } = useConversationStatus();
  return <ConversationStatusDock notices={notices} />;
}

const layoutMocks: { mockRestore: () => void }[] = [];
const scrollToDescriptor = Object.getOwnPropertyDescriptor(
  HTMLElement.prototype,
  'scrollTo'
);
let queryClient: QueryClient;

function makeView(
  timeline: ConversationTimelineTurn[],
  sideRows: TimelineRow[],
  overrides: Partial<ReturnType<typeof getConversationTimelineView>> = {}
): ReturnType<typeof getConversationTimelineView> {
  return {
    ...getConversationTimelineView(null),
    loading: false,
    timeline,
    sideRows,
    items: [
      ...timeline.map((item) => ({
        kind: 'message' as const,
        revision: item.revision,
        item,
      })),
      ...sideRows.map((row) => ({
        kind: 'side' as const,
        revision: 1n,
        row,
      })),
    ],
    ...overrides,
  };
}

beforeEach(() => {
  queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  queryClient.setQueryData(['attemptRepo', attempt.id], []);
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
  layoutMocks.push(
    vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(600),
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(600),
    vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(120),
    vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockReturnValue(600)
  );
  Object.defineProperty(HTMLElement.prototype, 'scrollTo', {
    configurable: true,
    value: () => {},
  });
});

afterEach(() => {
  queryClient.clear();
  layoutMocks.splice(0).forEach((mock) => mock.mockRestore());
  vi.unstubAllGlobals();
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

function renderTimelineWithDock() {
  return render(
    <MemoryRouter
      future={{ v7_startTransition: true, v7_relativeSplatPath: true }}
    >
      <QueryClientProvider client={queryClient}>
        <ConversationStatusProvider>
          <ConversationTimeline attempt={attempt} task={null} />
          <DockMirror />
        </ConversationStatusProvider>
      </QueryClientProvider>
    </MemoryRouter>
  );
}

describe('ConversationTimeline runtime status placement & localization', () => {
  it('places pre-send connection status in the composer dock and not at the top of the message stream', () => {
    history.view = makeView(
      [],
      [
        {
          row_id: AGENT_CONNECTION_STATUS_ROW_ID,
          revision: 1n,
          row: {
            kind: 'session_notice',
            notice: {
              title: 'Agent connection',
              severity: 'warning',
              connection_status: {
                status: 'recovering',
                bound: false,
                connection_id: 'conn-1',
                message: null,
                since: '2026-11-15T00:00:00Z',
              },
            },
          },
        },
        {
          row_id: AGENT_CONNECTION_RECOVERING_NOTICE_ROW_ID,
          revision: 1n,
          row: {
            kind: 'session_notice',
            notice: {
              title: '会话加载异常，正在重连 3/10 次…',
              message: null,
              severity: 'warning',
            },
          },
        },
      ],
      { connecting: true }
    );

    const { container } = renderTimelineWithDock();

    const logsArea = container.querySelector(
      '[data-panel="conversation-logs"]'
    ) as HTMLElement;
    expect(
      within(logsArea).queryByTestId('agent-connection-status')
    ).toBeNull();

    const dock = screen.getByTestId('conversation-status-dock');
    expect(dock).toHaveAttribute('data-expanded', 'true');
    expect(
      within(dock).getByTestId('agent-connection-status')
    ).toHaveTextContent('连接中断，正在自动重连（3/10）');
  });

  it('renders lightweight connecting/retry text in the stream after send and suppresses Driving placeholder', () => {
    history.view = makeView(
      [
        {
          key: 'u1',
          phase: 'streaming',
          revision: 1n,
          turn: {
            id: 'turn-1:user',
            role: 'user',
            timestamp: '2026-11-15T00:00:00Z',
            blocks: [{ type: 'text', text: 'hello' }],
          },
        },
        {
          key: 'a1',
          phase: 'streaming',
          revision: 2n,
          turn: {
            id: 'turn-1:assistant',
            role: 'assistant',
            timestamp: '2026-11-15T00:00:01Z',
            blocks: [],
          },
        },
      ],
      [
        {
          row_id: AGENT_REQUEST_STATUS_ROW_ID,
          revision: 1n,
          row: {
            kind: 'session_notice',
            notice: {
              title: 'Agent request',
              severity: 'info',
              request_status: {
                turn_id: 'turn-1',
                prompt_id: 'prompt-1',
                connection_id: 'conn-1',
                since: '2026-11-15T00:00:01Z',
                activity: {
                  phase: 'retrying',
                  retry: {
                    attempt: 2,
                    max_attempts: 5,
                    delay_ms: 2000n,
                    reason: 'busy',
                    code: null,
                  },
                },
              },
            },
          },
        },
      ]
    );

    const { container } = renderTimelineWithDock();

    const logsArea = container.querySelector(
      '[data-panel="conversation-logs"]'
    ) as HTMLElement;
    const streamStatus = within(logsArea).getByTestId('agent-request-status');
    expect(streamStatus).toHaveClass('conv-thinking-placeholder');
    expect(streamStatus).not.toHaveClass('rounded-lg');
    expect(streamStatus).toHaveTextContent('连接中... 正在重试 2/5 次');

    expect(within(logsArea).getAllByRole('status')).toHaveLength(1);
    expect(container.textContent).not.toContain('runtime.request.');
    expect(screen.queryByTestId('conversation-status-dock')).toBeNull();
  });

  it('shows 连接中... before assistant blocks arrive and localized LiveTurnStats status once streaming starts', () => {
    history.view = makeView(
      [
        {
          key: 'u1',
          phase: 'streaming',
          revision: 1n,
          turn: {
            id: 'turn-1:user',
            role: 'user',
            timestamp: '2026-11-15T00:00:00Z',
            blocks: [{ type: 'text', text: 'hello' }],
          },
        },
        {
          key: 'a1',
          phase: 'streaming',
          revision: 2n,
          turn: {
            id: 'turn-1:assistant',
            role: 'assistant',
            timestamp: '2026-11-15T00:00:01Z',
            blocks: [],
          },
        },
      ],
      [
        {
          row_id: AGENT_REQUEST_STATUS_ROW_ID,
          revision: 1n,
          row: {
            kind: 'session_notice',
            notice: {
              title: 'Agent request',
              severity: 'info',
              request_status: {
                turn_id: 'turn-1',
                prompt_id: 'prompt-1',
                connection_id: 'conn-1',
                since: '2026-11-15T00:00:01Z',
                activity: {
                  phase: 'waiting_agent',
                  retry: null,
                },
              },
            },
          },
        },
      ]
    );

    const { container, rerender } = renderTimelineWithDock();
    const logsArea = container.querySelector(
      '[data-panel="conversation-logs"]'
    ) as HTMLElement;
    expect(
      within(logsArea).getByTestId('agent-request-status')
    ).toHaveTextContent('连接中...');
    expect(within(logsArea).getAllByRole('status')).toHaveLength(1);
    expect(container.textContent).not.toContain(
      'runtime.request.waiting_agent'
    );

    history.view = makeView(
      [
        {
          key: 'u1',
          phase: 'streaming',
          revision: 1n,
          turn: {
            id: 'turn-1:user',
            role: 'user',
            timestamp: '2026-11-15T00:00:00Z',
            blocks: [{ type: 'text', text: 'hello' }],
          },
        },
        {
          key: 'a1',
          phase: 'streaming',
          revision: 3n,
          turn: {
            id: 'turn-1:assistant',
            role: 'assistant',
            timestamp: '2026-11-15T00:00:01Z',
            blocks: [{ type: 'text', text: 'Partial reply' }],
          },
        },
      ],
      history.view.sideRows
    );

    rerender(
      <MemoryRouter
        future={{ v7_startTransition: true, v7_relativeSplatPath: true }}
      >
        <QueryClientProvider client={queryClient}>
          <ConversationStatusProvider>
            <ConversationTimeline attempt={attempt} task={null} />
            <DockMirror />
          </ConversationStatusProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(container.textContent).not.toContain(
      'runtime.request.waiting_agent'
    );
    expect(container.textContent).toContain('等待 Agent 响应');
  });

  it('places stream connecting/retry status above the Token row', () => {
    history.view = makeView(
      [
        {
          key: 'u1',
          phase: 'streaming',
          revision: 1n,
          turn: {
            id: 'turn-1:user',
            role: 'user',
            timestamp: '2026-11-15T00:00:00Z',
            blocks: [{ type: 'text', text: 'hello' }],
          },
        },
        {
          key: 'a1',
          phase: 'streaming',
          revision: 2n,
          turn: {
            id: 'turn-1:assistant',
            role: 'assistant',
            timestamp: '2026-11-15T00:00:01Z',
            blocks: [{ type: 'text', text: 'Partial reply' }],
            usage: {
              input_tokens: 400n,
              output_tokens: 80n,
              cache_creation_input_tokens: 0n,
              cache_read_input_tokens: 0n,
              context_used: 18500n,
              context_window_max: 200000n,
            },
          },
        },
      ],
      [
        {
          row_id: AGENT_REQUEST_STATUS_ROW_ID,
          revision: 1n,
          row: {
            kind: 'session_notice',
            notice: {
              title: 'Agent request',
              severity: 'info',
              request_status: {
                turn_id: 'turn-1',
                prompt_id: 'prompt-1',
                connection_id: 'conn-1',
                since: '2026-11-15T00:00:01Z',
                activity: {
                  phase: 'retrying',
                  retry: {
                    attempt: 2,
                    max_attempts: 5,
                    delay_ms: 2000n,
                    reason: 'busy',
                    code: null,
                  },
                },
              },
            },
          },
        },
      ]
    );

    const { container } = renderTimelineWithDock();
    const logsArea = container.querySelector(
      '[data-panel="conversation-logs"]'
    ) as HTMLElement;
    const streamStatus = within(logsArea).getByTestId('agent-request-status');
    const token = within(logsArea).getByText('Token');
    expect(streamStatus.compareDocumentPosition(token)).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING
    );
  });

  it('does not show connecting-retry while assistant tools are still running', () => {
    history.view = makeView(
      [
        {
          key: 'u1',
          phase: 'streaming',
          revision: 1n,
          turn: {
            id: 'turn-1:user',
            role: 'user',
            timestamp: '2026-11-15T00:00:00Z',
            blocks: [{ type: 'text', text: 'hello' }],
          },
        },
        {
          key: 'a1',
          phase: 'streaming',
          revision: 2n,
          turn: {
            id: 'turn-1:assistant',
            role: 'assistant',
            timestamp: '2026-11-15T00:00:01Z',
            blocks: [
              {
                type: 'tool_use',
                tool_use_id: 'read-1',
                tool_name: 'Read',
                status: 'in_progress',
                input_preview: JSON.stringify({ path: 'a.ts' }),
              },
            ],
          },
        },
      ],
      [
        {
          row_id: AGENT_CONNECTION_STATUS_ROW_ID,
          revision: 1n,
          row: {
            kind: 'session_notice',
            notice: {
              title: 'Agent connection',
              severity: 'info',
              connection_status: {
                status: 'recovering',
                bound: false,
                connection_id: 'conn-1',
                message: null,
                since: '2026-11-15T00:00:01Z',
              },
            },
          },
        },
        {
          row_id: AGENT_CONNECTION_RECOVERING_NOTICE_ROW_ID,
          revision: 1n,
          row: {
            kind: 'session_notice',
            notice: {
              title: '正在连接 Agent…',
              message: null,
              severity: 'info',
            },
          },
        },
      ],
      { connecting: true }
    );

    const { container } = renderTimelineWithDock();
    const logsArea = container.querySelector(
      '[data-panel="conversation-logs"]'
    ) as HTMLElement;
    expect(
      within(logsArea).queryByTestId('agent-connection-status')
    ).toBeNull();
    expect(within(logsArea).queryByText(/连接中/)).toBeNull();
  });

  it('populates EntriesContext.entries from ConversationTimeline including pending tool approvals', () => {
    function EntriesMirror() {
      const { entries } = useEntries();
      return (
        <div
          data-testid="entries-mirror"
          data-count={entries.length}
          data-pending-approval={String(hasPendingToolApproval(entries))}
        />
      );
    }

    history.view = makeView(
      [
        {
          key: 'u1',
          phase: 'settled',
          revision: 1n,
          turn: {
            id: 'turn-1:user',
            role: 'user',
            timestamp: '2026-11-15T00:00:00Z',
            blocks: [{ type: 'text', text: 'Run tests' }],
          },
        },
        {
          key: 'a1',
          phase: 'streaming',
          revision: 2n,
          turn: {
            id: 'turn-1:assistant',
            role: 'assistant',
            timestamp: '2026-11-15T00:00:01Z',
            blocks: [
              {
                type: 'tool_use',
                tool_use_id: 'call-1',
                tool_name: 'Bash',
                input_preview: JSON.stringify({ command: 'pnpm test' }),
              },
            ],
          },
        },
      ],
      [
        {
          row_id: 'perm-row-1',
          revision: 1n,
          row: {
            kind: 'permission_request',
            request: {
              permission_id: 'perm-1',
              title: 'Run pnpm test',
              status: 'pending',
              details: {
                toolCallId: 'call-1',
                toolName: 'Bash',
              },
              options: [],
            },
          },
        },
      ]
    );

    render(
      <MemoryRouter
        future={{ v7_startTransition: true, v7_relativeSplatPath: true }}
      >
        <QueryClientProvider client={queryClient}>
          <EntriesProvider>
            <ConversationStatusProvider>
              <ConversationTimeline attempt={attempt} task={null} />
              <EntriesMirror />
            </ConversationStatusProvider>
          </EntriesProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    const mirror = screen.getByTestId('entries-mirror');
    expect(Number(mirror.getAttribute('data-count'))).toBe(2);
    expect(mirror).toHaveAttribute('data-pending-approval', 'true');

    expect(
      timelineToPatchEntries(history.view.timeline, history.view.sideRows, [])
    ).toHaveLength(2);
  });

  it('preserves images, fileRefs, workflowRefs, modeOverride, and configOverrides in buildResendTurnPayload', () => {
    const payload = buildResendTurnPayload({
      turn: {
        id: 'turn-retry:user',
        role: 'user',
        timestamp: '2026-11-15T00:00:00Z',
        blocks: [
          {
            type: 'text',
            text: 'Check [@:App.tsx](src/App.tsx) [!:vibex.office/create-presentation|PPT]()',
          },
          {
            type: 'image',
            data: '',
            mime_type: 'image/png',
            uri: '.vibe-images/mock.png',
          },
        ],
      },
      sessionModes: {
        current: 'architect',
        modes: [{ id: 'architect', label: 'Architect', description: null }],
      },
      sessionConfigOptions: [
        {
          key: 'model',
          label: 'Model',
          value: 'gpt-5.4',
        },
        {
          key: 'reasoning_effort',
          label: 'Reasoning',
          value: 'high',
        },
      ],
    });

    expect(payload).toEqual({
      text: 'Check src/App.tsx',
      displayText:
        'Check [@:App.tsx](src/App.tsx) [!:vibex.office/create-presentation|PPT]()',
      images: ['.vibe-images/mock.png'],
      fileRefs: [{ path: 'src/App.tsx' }],
      workflowRefs: [
        {
          pluginId: 'vibex.office',
          workflowId: 'create-presentation',
        },
      ],
      modeOverride: 'architect',
      configOverrides: [
        { key: 'model', value: 'gpt-5.4' },
        { key: 'reasoning_effort', value: 'high' },
      ],
    });
  });

  it('prompts rollback confirmation with previewUnavailable: true and skips truncation when dismissed after preview failure', async () => {
    const { fireEvent, waitFor } = await import('@testing-library/react');
    const { conversationApi } = await import(
      '@/features/conversation/conversationApi'
    );
    const { ResendCheckpointDialog } = await import('@/components/dialogs');

    const previewSpy = vi
      .spyOn(conversationApi, 'previewCheckpointFileChanges')
      .mockRejectedValue(new Error('preview timeout'));
    const safetySpy = vi
      .spyOn(conversationApi, 'checkRollbackSafety')
      .mockResolvedValue({
        status: 'safe',
        engineSupportsRevert: true,
        reason: '',
      } as never);
    const truncateSpy = vi
      .spyOn(conversationApi, 'truncateToTurn')
      .mockResolvedValue(undefined as never);
    const dialogSpy = vi
      .spyOn(ResendCheckpointDialog, 'show')
      .mockResolvedValue('dismissed');
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});

    try {
      history.view = makeView(
        [
          {
            key: 'u1',
            phase: 'settled',
            revision: 1n,
            turn: {
              id: 'turn-1:user',
              role: 'user',
              timestamp: '2026-11-15T00:00:00Z',
              blocks: [{ type: 'text', text: 'Retry me' }],
            },
          },
          {
            key: 'a1',
            phase: 'settled',
            revision: 2n,
            turn: {
              id: 'turn-1:assistant',
              role: 'assistant',
              timestamp: '2026-11-15T00:00:01Z',
              blocks: [{ type: 'text', text: 'Done' }],
            },
          },
        ],
        []
      );

      const attemptWithExecutor: WorkspaceWithSession = {
        ...attempt,
        session: {
          ...attempt.session!,
          executor: 'codex',
        },
      };

      render(
        <MemoryRouter
          future={{ v7_startTransition: true, v7_relativeSplatPath: true }}
        >
          <QueryClientProvider client={queryClient}>
            <ConversationStatusProvider>
              <ConversationTimeline attempt={attemptWithExecutor} task={null} />
            </ConversationStatusProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );

      const resendButtons = screen.getAllByRole('button').filter((button) => {
        const label = button.getAttribute('aria-label') ?? '';
        return /重发|resend/i.test(label);
      });
      expect(resendButtons.length).toBeGreaterThan(0);

      fireEvent.click(resendButtons[0]!);

      await waitFor(() => {
        expect(dialogSpy).toHaveBeenCalledWith(
          expect.objectContaining({
            files: [],
            previewUnavailable: true,
          })
        );
      });
      expect(truncateSpy).not.toHaveBeenCalled();
    } finally {
      previewSpy.mockRestore();
      safetySpy.mockRestore();
      truncateSpy.mockRestore();
      dialogSpy.mockRestore();
      warnSpy.mockRestore();
    }
  });

  it('restores dirty worktrees with forceWhenDirty=true, passes portable continuation on ordinal > 0, and aborts before truncation when restore fails', async () => {
    const { fireEvent, waitFor } = await import('@testing-library/react');
    const { conversationApi } = await import(
      '@/features/conversation/conversationApi'
    );
    const { agentsApi } = await import('@/features/agents/api');
    const sendModule = await import('@/features/agents/sendAgentRuntimeTurn');
    const { ResendCheckpointDialog } = await import('@/components/dialogs');

    const previewSpy = vi
      .spyOn(conversationApi, 'previewCheckpointFileChanges')
      .mockResolvedValue({
        source: 'checkpoint_preview',
        files: [
          {
            path: 'src/app.ts',
            change_kind: 'modified',
            additions: 1n,
            deletions: 0n,
          },
        ],
        summary: '1 file(s) changed',
      } as never);
    const safetySpy = vi
      .spyOn(conversationApi, 'checkRollbackSafety')
      .mockResolvedValue({
        status: 'degraded',
        reason: 'ACP engine does not support native revert',
      } as never);
    const resetSpy = vi
      .spyOn(agentsApi, 'resetToCheckpoint')
      .mockResolvedValueOnce(undefined)
      .mockRejectedValueOnce(new Error('file locked'));
    const truncateSpy = vi
      .spyOn(conversationApi, 'truncateToTurn')
      .mockResolvedValue(undefined as never);
    const sendSpy = vi
      .spyOn(sendModule, 'sendAgentRuntimeTurn')
      .mockResolvedValue({} as never);
    const dialogSpy = vi
      .spyOn(ResendCheckpointDialog, 'show')
      .mockResolvedValue('restore');

    try {
      history.view = makeView(
        [
          {
            key: 'u1',
            phase: 'settled',
            revision: 1n,
            turn: {
              id: 'turn-1:user',
              role: 'user',
              timestamp: '2026-11-15T00:00:00Z',
              blocks: [{ type: 'text', text: 'First turn' }],
            },
          },
          {
            key: 'a1',
            phase: 'settled',
            revision: 2n,
            turn: {
              id: 'turn-1:assistant',
              role: 'assistant',
              timestamp: '2026-11-15T00:00:01Z',
              blocks: [{ type: 'text', text: 'First reply' }],
            },
          },
          {
            key: 'u2',
            phase: 'settled',
            revision: 3n,
            turn: {
              id: 'turn-2:user',
              role: 'user',
              timestamp: '2026-11-15T00:00:02Z',
              blocks: [{ type: 'text', text: 'Second turn' }],
            },
          },
          {
            key: 'a2',
            phase: 'settled',
            revision: 4n,
            turn: {
              id: 'turn-2:assistant',
              role: 'assistant',
              timestamp: '2026-11-15T00:00:03Z',
              blocks: [{ type: 'text', text: 'Second reply' }],
            },
          },
        ],
        []
      );

      const attemptWithExecutor: WorkspaceWithSession = {
        ...attempt,
        session: {
          ...attempt.session!,
          executor: 'antigravity',
        },
      };

      render(
        <MemoryRouter
          future={{ v7_startTransition: true, v7_relativeSplatPath: true }}
        >
          <QueryClientProvider client={queryClient}>
            <ConversationStatusProvider>
              <ConversationTimeline attempt={attemptWithExecutor} task={null} />
            </ConversationStatusProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );

      const resendButtons = screen.getAllByRole('button').filter((button) => {
        const label = button.getAttribute('aria-label') ?? '';
        return /重发|resend/i.test(label);
      });
      expect(resendButtons.length).toBeGreaterThanOrEqual(2);

      // 1. Successful restore & resend on ordinal=1 passes forceWhenDirty=true and continuationPolicy='portable'.
      fireEvent.click(resendButtons[1]!);

      await waitFor(() => {
        expect(sendSpy).toHaveBeenCalledTimes(1);
      });
      expect(resetSpy).toHaveBeenCalledWith(attempt.session!.id, 1, true, true);
      expect(truncateSpy).toHaveBeenCalledWith({
        conversationId: attempt.session!.id,
        ordinal: 1,
      });
      expect(sendSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          sessionId: attempt.session!.id,
          text: 'Second turn',
          continuationPolicy: 'portable',
        })
      );

      // 2. When checkpoint restore fails, truncateToTurn must NOT be called.
      truncateSpy.mockClear();
      sendSpy.mockClear();
      fireEvent.click(resendButtons[1]!);

      await waitFor(() => {
        expect(resetSpy).toHaveBeenCalledTimes(2);
      });
      expect(truncateSpy).not.toHaveBeenCalled();
      expect(sendSpy).not.toHaveBeenCalled();
    } finally {
      previewSpy.mockRestore();
      safetySpy.mockRestore();
      resetSpy.mockRestore();
      truncateSpy.mockRestore();
      sendSpy.mockRestore();
      dialogSpy.mockRestore();
    }
  });
});
