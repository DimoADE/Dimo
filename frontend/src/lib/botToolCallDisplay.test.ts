import { beforeEach, describe, expect, it, vi } from 'vitest';

import {
  BOT_TOOL_CALL_DISPLAY_KEY,
  DEFAULT_BOT_TOOL_CALL_DISPLAY_MODE,
  getBotToolCallDisplayMode,
  resetBotToolCallDisplayMode,
  setBotToolCallDisplayMode,
  subscribeBotToolCallDisplayMode,
} from './botToolCallDisplay';

describe('botToolCallDisplay', () => {
  beforeEach(() => {
    localStorage.removeItem(BOT_TOOL_CALL_DISPLAY_KEY);
    resetBotToolCallDisplayMode();
  });

  it('defaults to compact mode and persists full/compact updates', () => {
    expect(getBotToolCallDisplayMode()).toBe(
      DEFAULT_BOT_TOOL_CALL_DISPLAY_MODE
    );

    const listener = vi.fn();
    const unsubscribe = subscribeBotToolCallDisplayMode(listener);

    setBotToolCallDisplayMode('full');
    expect(getBotToolCallDisplayMode()).toBe('full');
    expect(localStorage.getItem(BOT_TOOL_CALL_DISPLAY_KEY)).toBe('full');
    expect(listener).toHaveBeenCalledTimes(1);

    setBotToolCallDisplayMode('compact');
    expect(getBotToolCallDisplayMode()).toBe('compact');
    expect(localStorage.getItem(BOT_TOOL_CALL_DISPLAY_KEY)).toBe('compact');
    expect(listener).toHaveBeenCalledTimes(2);

    unsubscribe();
  });

  it('falls back to compact on unknown stored values', () => {
    localStorage.setItem(BOT_TOOL_CALL_DISPLAY_KEY, 'invalid-mode');
    window.dispatchEvent(
      new StorageEvent('storage', { key: BOT_TOOL_CALL_DISPLAY_KEY })
    );
    expect(getBotToolCallDisplayMode()).toBe('compact');
  });
});
