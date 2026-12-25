import { render } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import {
  InlineMarkdownPreview,
  normalizeSingleLineMarkdown,
} from './InlineMarkdownPreview';

describe('InlineMarkdownPreview', () => {
  it('strips heading markers and renders truncated trailing bold cleanly', () => {
    const { container } = render(
      <InlineMarkdownPreview text="### 核心结论 Anthropic 在 **2026 …" />
    );

    expect(container.textContent).toBe('核心结论 Anthropic 在 2026 …');
    const strong = container.querySelector('strong');
    expect(strong).not.toBeNull();
    expect(strong?.textContent).toBe('2026 …');
  });

  it('renders bold, italic, inline code, strikethrough, and links as phrasing elements', () => {
    const { container } = render(
      <InlineMarkdownPreview text="**有的，已经修复**，详见 `space_collab.rs` 与 [发布文档](https://example.com)（~~旧方案~~ *新方案*）" />
    );

    expect(container.textContent).toBe(
      '有的，已经修复，详见 space_collab.rs 与 发布文档（旧方案 新方案）'
    );
    expect(container.querySelector('strong')?.textContent).toBe(
      '有的，已经修复'
    );
    expect(container.querySelector('code')?.textContent).toBe(
      'space_collab.rs'
    );
    expect(container.querySelector('del')?.textContent).toBe('旧方案');
    expect(container.querySelector('em')?.textContent).toBe('新方案');
    expect(container.querySelector('a')).toBeNull();
  });

  it('preserves sender prefix while cleaning block markers after it', () => {
    const { container } = render(
      <InlineMarkdownPreview text="调研专家: ### 结论汇总 > **已完成**" />
    );

    expect(container.textContent).toBe('调研专家: 结论汇总 > 已完成');
    expect(container.querySelector('strong')?.textContent).toBe('已完成');
  });

  it('does not italicize snake_case identifiers', () => {
    const { container } = render(
      <InlineMarkdownPreview text="调用 bot_v2_chat_send 和 group_v2_chat_send 成功" />
    );

    expect(container.querySelector('em')).toBeNull();
    expect(container.textContent).toBe(
      '调用 bot_v2_chat_send 和 group_v2_chat_send 成功'
    );
  });

  it('handles fenced code blocks, list markers, and truncated links without raw syntax', () => {
    expect(normalizeSingleLineMarkdown('- [x] 已修复 `bug`')).toBe(
      '已修复 `bug`'
    );
    const { container } = render(
      <InlineMarkdownPreview text="```rust fn main() {}``` 详见 [完整报告](https://example.com/lo…" />
    );

    expect(container.querySelector('code')?.textContent).toBe('fn main() {}');
    expect(container.textContent).toBe('fn main() {} 详见 完整报告');
  });
});
