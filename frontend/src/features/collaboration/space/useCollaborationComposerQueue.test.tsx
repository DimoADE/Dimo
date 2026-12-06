import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ConversationInputView } from 'shared/types';
import { useCollaborationComposerQueue } from './useCollaborationComposerQueue';

const api = vi.hoisted(() => ({
  listInputs: vi.fn(),
  updateInput: vi.fn(),
  cancelInput: vi.fn(),
  reorderInput: vi.fn(),
}));
vi.mock('@/features/conversation/conversationApi', () => ({
  conversationApi: api,
}));
vi.mock('@/features/conversation/events', () => ({
  listenToConversationEvents: vi.fn(async () => () => {}),
}));
vi.mock('../collaborationApi', () => ({
  listenCollaborationSpaceChanged: vi.fn(async () => () => {}),
}));

function input(
  id: string,
  conversationId = 'conv-a',
  spaceId = 'group-a'
): ConversationInputView {
  return {
    id,
    conversationId,
    operationId: id,
    revision: 3n,
    sortKey: 1024n,
    status: 'queued',
    payload: {
      agentId: 'claude_code',
      workspaceId: 'ws',
      text: '[Message from Person]\noriginal',
      displayText: 'original',
      collaborationOrigin: {
        spaceId,
        threadKind: 'group',
        senderKind: 'user',
        senderNickname: 'Person',
      },
    },
    principal: {},
    claimToken: null,
    claimDeadline: null,
    turnId: null,
    createdAt: '',
    updatedAt: '',
  };
}

const members = [
  { member_id: 'a', nickname: 'Alice', conversation_id: 'conv-a' },
  { member_id: 'b', nickname: 'Bob', conversation_id: 'conv-b' },
];
function wrapper({ children }: { children: ReactNode }) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

describe('useCollaborationComposerQueue', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.listInputs.mockImplementation(async (id: string) => [
      input(id, id),
      input(`foreign-${id}`, id, 'other-group'),
    ]);
    api.updateInput.mockResolvedValue(input('updated'));
    api.cancelInput.mockResolvedValue(input('cancelled'));
    api.reorderInput.mockResolvedValue(input('reordered'));
  });

  it('loads a DM from the ordinary session queue and exposes read failures', async () => {
    api.listInputs.mockResolvedValue([input('dm-input')]);
    const { result } = renderHook(
      () =>
        useCollaborationComposerQueue({
          spaceId: 'direct:a',
          members,
          isPrivateChat: true,
          conversationId: 'conv-a',
          workspaceId: 'ws',
        }),
      { wrapper }
    );
    await waitFor(() =>
      expect(result.current.queuedMessages.map((m) => m.id)).toEqual([
        'dm-input',
      ])
    );
    api.listInputs.mockRejectedValue(new Error('queue unavailable'));
    await act(async () => {
      await result.current.refresh();
    });
    await waitFor(() =>
      expect(result.current.error?.message).toBe('queue unavailable')
    );
  });

  it('clears the editing target when switching threads', async () => {
    const { result, rerender } = renderHook(
      ({ spaceId }) =>
        useCollaborationComposerQueue({
          spaceId,
          members,
          isPrivateChat: false,
          workspaceId: 'ws',
        }),
      { initialProps: { spaceId: 'group-a' }, wrapper }
    );
    await waitFor(() => expect(result.current.queuedMessages).toHaveLength(2));
    act(() => result.current.beginEdit(result.current.queuedMessages[0]));
    rerender({ spaceId: 'group-b' });
    expect(result.current.editingInput).toBeNull();
    rerender({ spaceId: 'group-a' });
    expect(result.current.editingInput).toBeNull();
  });

  it('loads actual member queues and excludes inputs from other groups', async () => {
    const { result } = renderHook(
      () =>
        useCollaborationComposerQueue({
          spaceId: 'group-a',
          members,
          isPrivateChat: false,
          workspaceId: 'ws',
        }),
      { wrapper }
    );
    await waitFor(() => expect(result.current.queuedMessages).toHaveLength(2));
    expect(result.current.queuedMessages.map((m) => m.id)).toEqual([
      'conv-a',
      'conv-b',
    ]);
    expect(result.current.targets.map((m) => m.label)).toEqual([
      'Alice',
      'Bob',
    ]);
  });

  it('updates the edited input with its exact revision and original packed prompt', async () => {
    const { result } = renderHook(
      () =>
        useCollaborationComposerQueue({
          spaceId: 'group-a',
          members,
          isPrivateChat: false,
          workspaceId: 'ws',
        }),
      { wrapper }
    );
    await waitFor(() => expect(result.current.queuedMessages).toHaveLength(2));
    act(() => result.current.beginEdit(result.current.queuedMessages[0]));
    await act(async () => {
      await result.current.saveEdit('changed');
    });
    expect(api.updateInput).toHaveBeenCalledWith({
      conversationId: 'conv-a',
      inputId: 'conv-a',
      expectedRevision: 3,
      payload: {
        ...input('conv-a').payload,
        text: '[Message from Person]\nchanged',
        displayText: 'changed',
      },
    });
    expect(result.current.editingInput).toBeNull();
  });

  it('retains the editing target on conflicts so saving cannot become a new post', async () => {
    api.updateInput.mockRejectedValue(new Error('revision conflict'));
    const { result } = renderHook(
      () =>
        useCollaborationComposerQueue({
          spaceId: 'group-a',
          members,
          isPrivateChat: false,
          workspaceId: 'ws',
        }),
      { wrapper }
    );
    await waitFor(() => expect(result.current.queuedMessages).toHaveLength(2));
    act(() => result.current.beginEdit(result.current.queuedMessages[0]));
    await act(async () => {
      await expect(result.current.saveEdit('changed')).rejects.toThrow(
        'revision conflict'
      );
    });
    expect(result.current.editingInput?.id).toBe('conv-a');
  });

  it('cancels using the recipient conversation and exact revision', async () => {
    const { result } = renderHook(
      () =>
        useCollaborationComposerQueue({
          spaceId: 'group-a',
          members,
          isPrivateChat: false,
          workspaceId: 'ws',
        }),
      { wrapper }
    );
    await waitFor(() => expect(result.current.queuedMessages).toHaveLength(2));
    await act(async () => {
      await result.current.cancel(result.current.queuedMessages[1]);
    });
    expect(api.cancelInput).toHaveBeenCalledWith({
      conversationId: 'conv-b',
      inputId: 'conv-b',
      expectedRevision: 3,
    });
  });
});
