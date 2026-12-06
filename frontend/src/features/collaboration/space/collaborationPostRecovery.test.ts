import { describe, expect, it, vi } from 'vitest';
import {
  prepareCollaborationPostAttempt,
  type CollaborationPostAttempt,
} from './collaborationPostRecovery';

const request = {
  spaceId: 'group-1',
  content: 'Original',
  to: [],
  deliveryMode: 'guide' as const,
};
const failed = {
  conversation_id: 'conv-failed',
  delivered: 'failed',
  error_code: 'delivery_mode_failed',
};
const previous: CollaborationPostAttempt = {
  operationId: 'old-op',
  request,
  result: { messageId: 'persisted', deliveries: [failed] },
};

describe('collaboration POST recovery', () => {
  it('creates a new operation only for an explicit retry of a persisted failure', () => {
    const next = prepareCollaborationPostAttempt(
      previous,
      { ...request, content: 'Edited', deliveryMode: 'queue' },
      () => 'new-op'
    );
    expect(next).toEqual({
      operationId: 'new-op',
      request: {
        ...request,
        content: 'Edited',
        deliveryMode: 'queue',
        to: ['conv-failed'],
      },
    });
  });

  it('blocks partial delivery without allocating an operation, including broadcast mentions', () => {
    const create = vi.fn(() => 'new-op');
    expect(() =>
      prepareCollaborationPostAttempt(
        {
          ...previous,
          result: {
            message_id: 'persisted',
            receipts: [
              {
                conversation_id: 'conv-failed',
                delivered: 'failed',
                state: 'failed',
              },
              {
                conversation_id: 'conv-queued',
                delivered: 'queued',
                input_id: 'input',
              },
              { conversation_id: 'conv-unknown', delivered: 'failed' },
            ],
            deliveries: [failed],
          },
        },
        { ...request, content: '@all Edited' },
        create
      )
    ).toThrow('unsafe_delivery_retry');
    expect(create).not.toHaveBeenCalled();
  });

  it.each([
    { deliveries: [failed] },
    { messageId: 'persisted', deliveries: [{ ...failed, input_id: 'input' }] },
    {
      messageId: 'persisted',
      deliveries: [{ ...failed, conversation_id: undefined }],
    },
    {
      messageId: 'persisted',
      deliveries: [failed, { ...failed, delivered: 'queued' }],
    },
  ])('does not allocate an operation for unsafe recovery %j', (result) => {
    const create = vi.fn(() => 'new-op');
    expect(() =>
      prepareCollaborationPostAttempt(
        { ...previous, result },
        { ...request, content: 'Edited' },
        create
      )
    ).toThrow('unsafe_delivery_retry');
    expect(create).not.toHaveBeenCalled();
  });

  it('reuses the exact narrowed request after a network-unknown result', () => {
    const unknown = {
      operationId: 'retry-op',
      request: { ...request, to: ['conv-failed'] },
    };
    const create = vi.fn(() => 'new-op');
    expect(prepareCollaborationPostAttempt(unknown, request, create)).toBe(
      unknown
    );
    expect(create).not.toHaveBeenCalled();
    expect(() =>
      prepareCollaborationPostAttempt(
        unknown,
        { ...request, content: 'Edited' },
        create
      )
    ).toThrow('unknown_delivery_result');
    expect(() =>
      prepareCollaborationPostAttempt(
        unknown,
        { ...request, deliveryMode: 'queue' },
        create
      )
    ).toThrow('unknown_delivery_result');
    expect(create).not.toHaveBeenCalled();
  });

  it('allows failed single-recipient DM recovery but not unobservable mention fanout', () => {
    const directRequest = { ...request, spaceId: 'direct:member-1' };
    expect(
      prepareCollaborationPostAttempt(
        { ...previous, request: directRequest },
        directRequest,
        () => 'new-op'
      ).request.to
    ).toEqual([]);
    expect(() =>
      prepareCollaborationPostAttempt(
        { ...previous, request: { ...directRequest, to: ['Other'] } },
        { ...directRequest, content: 'Edited' },
        () => 'new-op'
      )
    ).toThrow('unsafe_delivery_retry');
  });
});
