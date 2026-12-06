import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { AttentionItemKind, type AttentionItem } from 'shared/types';
import { AttentionInboxBadge } from './AttentionInboxBadge';

const attentionApi = vi.hoisted(() => ({
  list: vi.fn(),
  dismiss: vi.fn(),
}));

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
  backendListen: () => Promise.resolve(() => {}),
}));

function item(
  kind: AttentionItemKind,
  sessionId: string,
  happenedAtMs: number
): AttentionItem {
  return {
    kind,
    sessionId,
    workspaceId: 'ws-1',
    taskId: 'task-1',
    projectId: 'proj-1',
    projectName: 'Global',
    sessionName: 'Session',
    agentType: null,
    detail: null,
    happenedAtMs,
  };
}

const reviewA = item(AttentionItemKind.IN_REVIEW, 'sess-a', 1_000);
const reviewB = item(AttentionItemKind.IN_REVIEW, 'sess-b', 2_000);
const blocked = item(AttentionItemKind.PENDING_PERMISSION, 'sess-c', 3_000);

function renderBadge(items: AttentionItem[]) {
  attentionApi.list.mockResolvedValue({ items, blockingCount: 0 });
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={queryClient}>
      <AttentionInboxBadge />
    </QueryClientProvider>
  );
}

async function openInbox() {
  const user = userEvent.setup();
  await user.click(await screen.findByTestId('attention-inbox-trigger'));
  return user;
}

describe('AttentionInboxBadge dismissal', () => {
  beforeEach(() => {
    attentionApi.list.mockReset();
    attentionApi.dismiss.mockReset().mockResolvedValue(null);
  });

  it('dismisses one item with its kind, session and occurrence timestamp', async () => {
    renderBadge([reviewA]);
    const user = await openInbox();

    await user.click(
      (await screen.findAllByTestId('attention-item-dismiss'))[0]!
    );

    expect(attentionApi.dismiss).toHaveBeenCalledWith({
      kind: AttentionItemKind.IN_REVIEW,
      sessionId: 'sess-a',
      happenedAtMs: 1_000,
    });
  });

  it('offers no dismiss affordance for an item blocking an agent', async () => {
    renderBadge([blocked]);
    await openInbox();

    expect(await screen.findByText('Session')).toBeInTheDocument();
    expect(screen.queryByTestId('attention-item-dismiss')).toBeNull();
  });

  it('requires a second click before clearing every visible item', async () => {
    renderBadge([reviewA, reviewB]);
    const user = await openInbox();

    await user.click(await screen.findByTestId('attention-clear-all'));
    expect(attentionApi.dismiss).not.toHaveBeenCalled();

    await user.click(screen.getByTestId('attention-clear-confirm'));

    await waitFor(() => expect(attentionApi.dismiss).toHaveBeenCalledTimes(2));
    expect(attentionApi.dismiss).toHaveBeenCalledWith(
      expect.objectContaining({ sessionId: 'sess-a' })
    );
    expect(attentionApi.dismiss).toHaveBeenCalledWith(
      expect.objectContaining({ sessionId: 'sess-b' })
    );
  });

  it('leaves blocking items out of clear-all', async () => {
    renderBadge([reviewA, blocked]);
    const user = await openInbox();

    await user.click(await screen.findByTestId('attention-clear-all'));
    await user.click(screen.getByTestId('attention-clear-confirm'));

    await waitFor(() => expect(attentionApi.dismiss).toHaveBeenCalledTimes(1));
    expect(attentionApi.dismiss).not.toHaveBeenCalledWith(
      expect.objectContaining({ sessionId: 'sess-c' })
    );
  });

  it('cancelling the confirmation dismisses nothing', async () => {
    renderBadge([reviewA]);
    const user = await openInbox();

    await user.click(await screen.findByTestId('attention-clear-all'));
    await user.click(screen.getByTestId('attention-clear-cancel'));

    expect(attentionApi.dismiss).not.toHaveBeenCalled();
    expect(screen.getByTestId('attention-clear-all')).toBeInTheDocument();
  });

  it('hides clear-all when nothing is dismissible', async () => {
    renderBadge([blocked]);
    await openInbox();

    expect(await screen.findByText('Session')).toBeInTheDocument();
    expect(screen.queryByTestId('attention-clear-all')).toBeNull();
  });
});
