import { describe, expect, it } from 'vitest';

import { isValidHostCommandName } from './ipcContract';

describe('isValidHostCommandName', () => {
  it('accepts flat snake_case and dot-namespaced host command names', () => {
    expect(isValidHostCommandName('list_projects')).toBe(true);
    expect(isValidHostCommandName('bot_v2.list')).toBe(true);
    expect(isValidHostCommandName('group_v2.items_list')).toBe(true);
    expect(isValidHostCommandName('bot_v2.memory.tidy_up')).toBe(true);
    expect(isValidHostCommandName('a1.b2_c3')).toBe(true);
  });

  it('rejects leading, trailing, or consecutive dots and unsafe characters', () => {
    const invalid: unknown[] = [
      '',
      '.',
      '..',
      '.bot',
      'bot.',
      'bot_v2..list',
      'bot/list',
      'bot\\list',
      'bot?x=1',
      'bot#frag',
      'bot list',
      'bot\tlist',
      'Bot_v2.list',
      'bot-v2.list',
      'bot_v2.list%2e',
      null,
      undefined,
      123,
      {},
    ];

    for (const candidate of invalid) {
      expect(isValidHostCommandName(candidate)).toBe(false);
    }
  });
});
