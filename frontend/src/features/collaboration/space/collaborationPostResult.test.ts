import { describe, expect, it } from 'vitest';
import {
  collaborationPostFailure,
  collaborationPostReceipts,
} from './collaborationPostResult';

describe('collaboration POST results', () => {
  it('detects mode failures in deliveries even when receipts are empty', () => {
    const result = {
      messageId: 'persisted',
      receipts: [],
      deliveries: [{ delivered: 'failed', error_code: 'delivery_mode_failed' }],
    };
    expect(collaborationPostFailure(result, 'Mode failed')).toBe('Mode failed');
    expect(collaborationPostReceipts(result)).toEqual(result.deliveries);
  });
  it('detects failures in per-recipient receipts', () => {
    expect(
      collaborationPostFailure(
        {
          receipts: [
            { delivered: 'failed', error_code: 'delivery_mode_failed' },
          ],
        },
        'Mode failed'
      )
    ).toBe('Mode failed');
  });
  it('accepts a queued input receipt without inventing a failure', () => {
    expect(
      collaborationPostFailure(
        { deliveries: [{ delivered: 'queued', input_id: 'durable' }] },
        'Mode failed'
      )
    ).toBe('');
  });
});
