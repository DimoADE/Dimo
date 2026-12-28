import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { AttentionItemKind, type AttentionItem } from 'shared/types';
import { AttentionInboxBadge } from './AttentionInboxBadge';

const attentionApi = vi.hoisted(() => ({
  list: vi.fn(),
  dismiss: vi.fn(),
}));
const listeners = new Map<string, (payload?: unknown) => void>();

vi.mock('@/lib/api/attention', () => ({ attentionApi }));
vi.mock('@/hooks/useOpenProjectSession', () => ({
  useOpenProjectSession: () => vi.fn(),
}));
vi.mock('@/hooks/usePulseDeckSnapshot', () => ({
  usePulseDeckSnapshot: () => ({
    snapshot: { pendingInteractions: [] },
    invalidateSnapshot: vi.fn(),
  }),
}));
vi.mock('@/lib/backendTransport', async (importOriginal) => ({
  ...(await importOriginal<object>()),
  backendListen: async (
    event: string,
    handler: (payload?: unknown) => void
  ) => {
    listeners.set(event, handler);
    return () => listeners.delete(event);
  },
}));

function item(
  kind: AttentionItemKind,
  sessionId: string,
  happenedAtMs: number | null
): AttentionItem {
  return {
    kind,
    sessionId,
    workspaceId: 'ws-1',
    taskId: 'task-1',
    projectId: 'proj-1',
    projectName: 'Global',
    sessionName: sessionId,
    agentType: null,
    detail: null,
    happenedAtMs,
  };
}

const review = item(AttentionItemKind.IN_REVIEW, 'Review', 1000);
const failed = item(AttentionItemKind.TURN_FAILED, 'Failure', null);
const blocked = item(AttentionItemKind.PENDING_PERMISSION, 'Permission', 3000);
const question = item(AttentionItemKind.PENDING_QUESTION, 'Question', 4000);

function push(kind: string, title: string, sessionId = 'local') {
  act(() => {
    listeners.get('desktop-session-attention')?.({
      kind,
      sessionId,
      title,
      message: 'Details',
      workspaceId: 'ws-1',
      projectId: 'proj-1',
    });
  });
}

function pendingWrite() {
  let resolve!: (value?: null) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<null>((res, rej) => {
    resolve = (value = null) => res(value);
    reject = rej;
  });
  attentionApi.dismiss.mockReturnValueOnce(promise);
  return { resolve, reject };
}

async function openInbox(items: AttentionItem[]) {
  const user = userEvent.setup();
  const blockingCount = items.filter(
    (entry) => entry === blocked || entry === question
  ).length;
  attentionApi.list.mockResolvedValue({ items, blockingCount });
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  render(
    <QueryClientProvider client={queryClient}>
      <AttentionInboxBadge />
    </QueryClientProvider>
  );
  await user.click(screen.getByTestId('attention-inbox-trigger'));
  if (items.length) await screen.findByText(items[0].sessionId);
  return user;
}

describe('AttentionInboxBadge dismissal', () => {
  beforeEach(() => {
    listeners.clear();
    attentionApi.list.mockReset();
    attentionApi.dismiss.mockReset().mockResolvedValue(null);
  });

  it('hides the occurrence before the RPC finishes and refreshes the newly revealed review', async () => {
    const write = pendingWrite();
    const user = await openInbox([failed, blocked]);
    await user.click(screen.getByTestId('attention-item-dismiss'));
    expect(screen.queryByText('Failure')).toBeNull();
    expect(screen.getByTestId('attention-inbox-trigger')).toHaveTextContent(
      '1'
    );
    expect(attentionApi.dismiss).toHaveBeenCalledWith({
      items: [
        { kind: 'TURN_FAILED', sessionId: 'Failure', happenedAtMs: null },
      ],
    });
    attentionApi.list.mockResolvedValue({
      items: [{ ...review, sessionId: failed.sessionId }, blocked],
      blockingCount: 1,
    });
    write.resolve();
    expect(await screen.findByText('Review')).toBeInTheDocument();
  });

  it('offers neither individual nor bulk dismissal for both kinds of blockers', async () => {
    await openInbox([blocked, question]);
    expect(screen.getByText('Question')).toBeInTheDocument();
    expect(screen.queryByTestId('attention-item-dismiss')).toBeNull();
    expect(screen.queryByTestId('attention-clear-all')).toBeNull();
  });

  it('confirms only dismissible rows, sends a single server batch and clears visible overlays locally', async () => {
    const user = await openInbox([review, failed, blocked, question]);
    push('completed', 'Finished');
    await user.click(screen.getByTestId('attention-clear-all'));
    const confirm = screen.getByTestId('attention-clear-confirm');
    expect(confirm).toHaveTextContent('3');
    expect(attentionApi.dismiss).not.toHaveBeenCalled();
    attentionApi.list.mockResolvedValue({
      items: [blocked, question],
      blockingCount: 2,
    });
    await user.click(confirm);
    expect(attentionApi.dismiss).toHaveBeenCalledTimes(1);
    expect(attentionApi.dismiss).toHaveBeenCalledWith({
      items: [
        { kind: 'IN_REVIEW', sessionId: 'Review', happenedAtMs: 1000 },
        { kind: 'TURN_FAILED', sessionId: 'Failure', happenedAtMs: null },
      ],
    });
    expect(screen.queryByText('Finished')).toBeNull();
    expect(screen.getByTestId('attention-inbox-trigger')).toHaveTextContent(
      '2'
    );
    expect(screen.queryByTestId('attention-clear-all')).toBeNull();
  });

  it('leaves notices and completions for one session independent and never persists either', async () => {
    const user = await openInbox([]);
    push('notice', 'Notice');
    push('completed', 'Finished');
    await user.click(screen.getByRole('button', { name: /: Finished$/ }));
    expect(screen.queryByText('Finished')).toBeNull();
    expect(screen.getByText('Notice')).toBeInTheDocument();
    await user.click(screen.getByTestId('attention-clear-all'));
    await user.click(screen.getByTestId('attention-clear-confirm'));
    expect(screen.queryByText('Notice')).toBeNull();
    expect(attentionApi.dismiss).not.toHaveBeenCalled();
  });

  it('preserves an overlay hidden behind a server item when clearing visible rows', async () => {
    const user = await openInbox([review]);
    push('notice', 'Another notice', review.sessionId);
    expect(screen.queryByText('Another notice')).toBeNull();
    await user.click(screen.getByTestId('attention-clear-all'));
    attentionApi.list.mockResolvedValue({ items: [], blockingCount: 0 });
    await user.click(screen.getByTestId('attention-clear-confirm'));
    expect(await screen.findByText('Another notice')).toBeInTheDocument();
  });

  it('rolls back a failed batch, shows the error, and refreshes even if the write fails', async () => {
    const write = pendingWrite();
    const user = await openInbox([review, failed]);
    await user.click(screen.getByTestId('attention-clear-all'));
    await user.click(screen.getByTestId('attention-clear-confirm'));
    expect(screen.queryByText('Review')).toBeNull();
    expect(screen.queryByText('Failure')).toBeNull();
    attentionApi.list.mockRejectedValueOnce(new Error('offline'));
    write.reject(new Error('write failed'));
    expect(await screen.findByRole('alert')).toHaveTextContent('write failed');
    expect(screen.getByText('Review')).toBeInTheDocument();
    expect(screen.getByText('Failure')).toBeInTheDocument();
    await waitFor(() => expect(attentionApi.list).toHaveBeenCalledTimes(2));
  });

  it('keeps newer push data and a concurrent success when another dismissal fails', async () => {
    const write = pendingWrite();
    const user = await openInbox([review, failed]);
    await user.click(screen.getByRole('button', { name: /: Review$/ }));
    const newer = { ...review, happenedAtMs: 2000, sessionName: 'New review' };
    attentionApi.list.mockResolvedValue({ items: [newer], blockingCount: 0 });
    await user.click(screen.getByTestId('attention-item-dismiss'));
    expect(await screen.findByText('New review')).toBeInTheDocument();
    write.reject(new Error('stale'));
    await screen.findByRole('alert');
    expect(screen.queryByText('Failure')).toBeNull();
    expect(screen.queryByText('Review')).toBeNull();
    expect(screen.getByText('New review')).toBeInTheDocument();
  });

  it('refreshes after another window dismisses an item with push active', async () => {
    await openInbox([review]);
    push('permission', 'Waiting');
    attentionApi.list.mockResolvedValue({ items: [blocked], blockingCount: 1 });
    act(() => listeners.get('attention-inbox-changed')?.());
    expect(await screen.findByText('Permission')).toBeInTheDocument();
    expect(screen.queryByText('Review')).toBeNull();
    expect(attentionApi.dismiss).not.toHaveBeenCalled();
  });

  it('cancels confirmation explicitly or when closing the popover', async () => {
    const user = await openInbox([review]);
    await user.click(screen.getByTestId('attention-clear-all'));
    await user.click(screen.getByTestId('attention-clear-cancel'));
    await user.click(screen.getByTestId('attention-clear-all'));
    await user.keyboard('{Escape}');
    await user.click(screen.getByTestId('attention-inbox-trigger'));
    expect(screen.getByTestId('attention-clear-all')).toBeInTheDocument();
    expect(attentionApi.dismiss).not.toHaveBeenCalled();
  });
});
