import { describe, expect, it } from 'vitest';
import { extractLiveThoughtLine } from './liveThoughtLine';

describe('extractLiveThoughtLine', () => {
  it('returns empty string for blank or whitespace input', () => {
    expect(extractLiveThoughtLine('')).toBe('');
    expect(extractLiveThoughtLine('   \n\n  ')).toBe('');
  });

  it('prefers the latest standalone bold section heading', () => {
    const thought = [
      '**Inspecting the store**',
      'Checking how liveText is applied.',
      '',
      '**Checking virtual slice keys**',
      'Verifying stable keys during streaming.',
    ].join('\n');

    expect(extractLiveThoughtLine(thought)).toBe('Checking virtual slice keys');
  });

  it('falls back to the first sentence of the latest paragraph for plain multi-paragraph thoughts', () => {
    const thought =
      'Inspecting the renderer. Found two issues.\n\nChecking the next step. Then updating tests.';
    expect(extractLiveThoughtLine(thought)).toBe('Checking the next step.');
  });

  it('handles CJK sentence punctuation without trailing spaces', () => {
    const thought = '正在检查消息流渲染管线。接下来验证虚拟滚动键稳定性。';
    expect(extractLiveThoughtLine(thought)).toBe('正在检查消息流渲染管线。');
  });

  it('strips inline markdown syntax from the preview', () => {
    const thought =
      '### Checking `AstryxMarkdown` and [links](https://example.com) now';
    expect(extractLiveThoughtLine(thought)).toBe(
      'Checking AstryxMarkdown and links now'
    );
  });
});
