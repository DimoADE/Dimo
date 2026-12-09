import { describe, expect, it, vi } from 'vitest';

import { buildMessageBubbleMenuItems } from './messageBubbleMenu';

const labels = (items: ReturnType<typeof buildMessageBubbleMenuItems>) =>
  items.map((item) => {
    if (item.type === 'separator') return '---';
    if (item.type === 'emoji-row') return item.emojis.join('');
    return item.label;
  });

describe('message bubble menu', () => {
  it('lists reply, copy, and forward without emoji reactions or copy request id', () => {
    const onForward = vi.fn();
    const items = buildMessageBubbleMenuItems({
      onReply: vi.fn(),
      onCopy: vi.fn(),
      onForward,
    });
    expect(labels(items)).toEqual(['回复', '复制', '转发至']);
    expect(items.some((item) => item.type === 'emoji-row')).toBe(false);
    expect(items.some((item) => item.id === 'copy-request-id')).toBe(false);

    const forwardItem = items.find((item) => item.id === 'forward');
    expect(forwardItem).toBeDefined();
    if (forwardItem && 'onSelect' in forwardItem && forwardItem.onSelect) {
      forwardItem.onSelect();
    }
    expect(onForward).toHaveBeenCalledOnce();
  });

  it('omits forward when no handler is provided and includes collection/memory actions when provided', () => {
    const items = buildMessageBubbleMenuItems({
      onReply: vi.fn(),
      onCopy: vi.fn(),
      onSaveToCollection: vi.fn(),
      onDistillMemory: vi.fn(),
    });
    expect(labels(items)).toEqual([
      '回复',
      '复制',
      '---',
      '收藏到本空间',
      '提炼为记忆',
    ]);
  });
});
