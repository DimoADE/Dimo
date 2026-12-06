import { deliveryFailureCopy, type DeliveryReceipt } from '../spaceModel';

export type CollaborationPostResult = {
  seq?: number;
  messageId?: string;
  message_id?: string;
  receipts?: DeliveryReceipt[];
  deliveries?: DeliveryReceipt[];
};

export function collaborationPostReceipts(
  result: CollaborationPostResult
): DeliveryReceipt[] {
  return [...(result.receipts ?? []), ...(result.deliveries ?? [])];
}

export function collaborationPostFailure(
  result: CollaborationPostResult,
  modeFailureLabel: string
): string {
  const receipts = collaborationPostReceipts(result);
  if (receipts.some((receipt) => receipt.error_code === 'delivery_mode_failed'))
    return modeFailureLabel;
  return deliveryFailureCopy(receipts);
}
