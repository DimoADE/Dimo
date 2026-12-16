import { describe, expect, it, vi } from 'vitest';
import {
  bindConversationSummaryMarquee,
  conversationSummaryLabel,
  measureSummaryOverflow,
  summaryMarqueeDurationMs,
} from './conversationSummaryMarquee';

describe('conversation summary marquee', () => {
  it('scrolls long summaries slowly enough to read and snaps short ones', () => {
    expect(summaryMarqueeDurationMs(0)).toBe(0);
    expect(summaryMarqueeDurationMs(18)).toBe(800);
    expect(summaryMarqueeDurationMs(36)).toBe(1000);
    expect(summaryMarqueeDurationMs(36 * 20)).toBe(8000);
  });

  it('measures overflow without mutating document.body', () => {
    const label = document.createElement('span');
    label.textContent = 'Long tool summary label';
    Object.defineProperty(label, 'clientWidth', { value: 120 });
    Object.defineProperty(label, 'scrollWidth', { value: 210 });
    const initialBodyChildren = document.body.childElementCount;

    expect(measureSummaryOverflow(label)).toBe(90);
    expect(document.body.childElementCount).toBe(initialBodyChildren);
  });

  it('finds the grouped tool summary and the mixed activity summary', () => {
    const root = document.createElement('div');
    root.innerHTML = [
      '<div class="dimo-tool-call-batch">',
      '<div role="button">',
      '<span>wrench</span>',
      '<span>已读 10 个文件、完成 1 次搜索、1 次其他工具调用</span>',
      '<span></span>',
      '<span>chevron</span>',
      '</div>',
      '</div>',
      '<button type="button" class="conv-activity-header">',
      '<svg></svg>',
      '<span>已读 2 个文件、运行 1 个命令</span>',
      '</button>',
    ].join('');

    const batchLabel = root.querySelector(
      '.dimo-tool-call-batch [role="button"] span'
    );
    const activityIcon = root.querySelector('.conv-activity-header svg');

    expect(conversationSummaryLabel(batchLabel)?.textContent).toBe(
      '已读 10 个文件、完成 1 次搜索、1 次其他工具调用'
    );
    expect(conversationSummaryLabel(activityIcon)?.textContent).toBe(
      '已读 2 个文件、运行 1 个命令'
    );
    expect(conversationSummaryLabel(root)).toBeNull();
  });

  it('batches all DOM width reads before classList writes during scan', () => {
    const events: string[] = [];
    const root = document.createElement('div');
    Object.defineProperty(root, 'clientWidth', { value: 400 });
    Object.defineProperty(root, 'clientHeight', { value: 300 });
    root.innerHTML = [
      '<button type="button" class="conv-activity-header"><span>First summary</span></button>',
      '<button type="button" class="conv-activity-header"><span>Second summary</span></button>',
      '<button type="button" class="conv-activity-header"><span>Third summary</span></button>',
    ].join('');
    document.body.appendChild(root);

    const labels = Array.from(
      root.querySelectorAll<HTMLElement>('.conv-activity-header > span')
    );
    labels.forEach((label, index) => {
      Object.defineProperty(label, 'clientWidth', {
        get: () => {
          events.push(`read:${index}`);
          return 100;
        },
      });
      Object.defineProperty(label, 'scrollWidth', {
        get: () => 180,
      });
      const origToggle = label.classList.toggle.bind(label.classList);
      label.classList.toggle = ((token: string, force?: boolean) => {
        events.push(`write:${index}`);
        return origToggle(token, force);
      }) as typeof label.classList.toggle;
    });

    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      }
    );
    try {
      const cleanup = bindConversationSummaryMarquee(root);
      cleanup();
    } finally {
      vi.unstubAllGlobals();
      root.remove();
    }

    expect(events).toEqual([
      'read:0',
      'read:1',
      'read:2',
      'write:0',
      'write:1',
      'write:2',
    ]);
  });
});
