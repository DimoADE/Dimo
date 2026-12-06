import type { CollaborationSendMode } from './collaborationComposerQueue';
import {
  collaborationPostReceipts,
  type CollaborationPostResult,
} from './collaborationPostResult';

type CollaborationPostRequest = {
  spaceId: string;
  content: string;
  to: readonly string[];
  deliveryMode: CollaborationSendMode;
  inReplyTo?: string;
};

export type CollaborationPostAttempt = {
  operationId: string;
  request: CollaborationPostRequest;
  result?: CollaborationPostResult;
};

export class CollaborationPostRecoveryError extends Error {
  constructor(public readonly reason: 'unknownResult' | 'unsafeRetry') {
    super(
      reason === 'unknownResult'
        ? 'unknown_delivery_result'
        : 'unsafe_delivery_retry'
    );
  }
}

function failedModeTargets(result: CollaborationPostResult): string[] {
  if (!(result.messageId || result.message_id)?.trim()) return [];
  const recipients = new Map<
    string,
    { failed: boolean; modeFailure: boolean }
  >();
  for (const receipt of collaborationPostReceipts(result)) {
    const id = receipt.conversation_id?.trim();
    if (!id) return [];
    const previous = recipients.get(id);
    const failed =
      receipt.delivered === 'failed' &&
      !receipt.input_id &&
      (!receipt.state || receipt.state === 'failed');
    recipients.set(id, {
      failed: failed && (previous?.failed ?? true),
      modeFailure:
        receipt.error_code === 'delivery_mode_failed' ||
        (previous?.modeFailure ?? false),
    });
  }
  if (
    [...recipients.values()].some(
      (receipt) => !receipt.failed || !receipt.modeFailure
    )
  )
    return [];
  return [...recipients.keys()];
}

export function prepareCollaborationPostAttempt(
  previous: CollaborationPostAttempt | undefined,
  request: CollaborationPostRequest,
  createOperationId: () => string = () => crypto.randomUUID()
): CollaborationPostAttempt {
  if (!previous) return { operationId: createOperationId(), request };
  const unchanged =
    request.spaceId === previous.request.spaceId &&
    request.content === previous.request.content &&
    request.deliveryMode === previous.request.deliveryMode &&
    request.inReplyTo === previous.request.inReplyTo;
  if (!previous.result) {
    if (!unchanged) throw new CollaborationPostRecoveryError('unknownResult');
    return previous;
  }
  const failedTargets = failedModeTargets(previous.result);
  const isDirect = request.spaceId.startsWith('direct:');
  const receipts = collaborationPostReceipts(previous.result);
  // DM mention fanout is not represented in the primary message's receipts.
  const safeDirectRetry =
    previous.request.to.length === 0 &&
    failedTargets.length === 1 &&
    receipts.every((receipt) => receipt.conversation_id === failedTargets[0]);
  if (!failedTargets.length || (isDirect && !safeDirectRetry)) {
    if (
      !unchanged ||
      receipts.some((receipt) => receipt.error_code === 'delivery_mode_failed')
    )
      throw new CollaborationPostRecoveryError('unsafeRetry');
    return { operationId: previous.operationId, request: previous.request };
  }
  return {
    operationId: createOperationId(),
    request: { ...request, to: isDirect ? [] : failedTargets },
  };
}
