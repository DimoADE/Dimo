import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  buildConversationResourceMenuItems,
  findConversationResourceTarget,
  toWebResource,
} from './conversationResourceContextMenu';

const WORKSPACE = 'C:/workspace/project';

const labels = {
  copyRelativePath: '复制相对路径',
  copyAbsolutePath: '复制绝对路径',
  openInNewTab: '在新标签打开',
  openInFolder: '在文件夹打开',
  openInDefaultBrowser: '在默认浏览器打开',
};

function mount(html: string): HTMLElement {
  document.body.innerHTML = html;
  return document.body.firstElementChild as HTMLElement;
}

describe('toWebResource', () => {
  it('keeps http(s) URLs and exposes the path as the relative value', () => {
    expect(toWebResource('https://example.com/docs?q=1#top')).toEqual({
      kind: 'web',
      href: 'https://example.com/docs?q=1#top',
      relativePath: '/docs?q=1#top',
    });
  });

  it('rejects non-web protocols', () => {
    expect(toWebResource('file:///C:/repo/README.md')).toBeNull();
    expect(toWebResource('mailto:hi@example.com')).toBeNull();
  });
});

describe('findConversationResourceTarget', () => {
  afterEach(() => {
    window.getSelection()?.removeAllRanges();
    document.body.innerHTML = '';
  });

  it('reads file metadata from a markdown resource link', () => {
    const link = mount(
      `<a class="conv-resource-link" data-resource-kind="file" data-resource-path="C:/workspace/project/frontend/src/App.tsx" data-resource-display-path="frontend/src/App.tsx">App.tsx</a>`
    );
    expect(findConversationResourceTarget(link, WORKSPACE)).toEqual({
      kind: 'file',
      absolutePath: 'C:/workspace/project/frontend/src/App.tsx',
      relativePath: 'frontend/src/App.tsx',
    });
  });

  it('reads folder metadata from a nested click target', () => {
    mount(
      `<a class="conv-resource-link" data-resource-kind="folder" data-resource-path="C:/workspace/project/frontend/src" data-resource-display-path="frontend/src"><span>src</span></a>`
    );
    const inner = document.querySelector('span');
    expect(findConversationResourceTarget(inner, WORKSPACE)).toEqual({
      kind: 'folder',
      absolutePath: 'C:/workspace/project/frontend/src',
      relativePath: 'frontend/src',
    });
  });

  it('reads web links from data-resource-href', () => {
    const link = mount(
      `<a class="conv-resource-link" data-resource-kind="web" data-resource-href="https://github.com/acme/app" href="https://github.com/acme/app">acme/app</a>`
    );
    expect(findConversationResourceTarget(link, WORKSPACE)).toEqual({
      kind: 'web',
      href: 'https://github.com/acme/app',
      relativePath: '/acme/app',
    });
  });

  it('reads tool-call path chips, resolving relative paths against the workspace', () => {
    mount(
      `<span class="dimo-tool-call-target" data-resource-kind="file" data-resource-path="src/api/route.ts"><button>route.ts</button></span>`
    );
    const button = document.querySelector('button');
    expect(findConversationResourceTarget(button, WORKSPACE)).toEqual({
      kind: 'file',
      absolutePath: 'C:/workspace/project/src/api/route.ts',
      relativePath: 'src/api/route.ts',
    });
  });

  it('treats selected path text as a workspace file when the click is inside the selection', () => {
    const code = mount('<code>frontend/src/App.tsx</code>');
    const range = document.createRange();
    range.selectNodeContents(code);
    const selection = window.getSelection();
    selection?.removeAllRanges();
    selection?.addRange(range);

    expect(findConversationResourceTarget(code, WORKSPACE)).toEqual({
      kind: 'file',
      absolutePath: 'C:/workspace/project/frontend/src/App.tsx',
      relativePath: 'frontend/src/App.tsx',
    });
  });

  it('ignores leftover selection when the click is outside it', () => {
    document.body.innerHTML =
      '<code>frontend/src/App.tsx</code><p>plain text</p>';
    const code = document.querySelector('code')!;
    const plain = document.querySelector('p')!;
    const range = document.createRange();
    range.selectNodeContents(code);
    const selection = window.getSelection();
    selection?.removeAllRanges();
    selection?.addRange(range);

    expect(findConversationResourceTarget(plain, WORKSPACE)).toBeNull();
  });
});

describe('buildConversationResourceMenuItems', () => {
  it('copies relative and absolute paths and reveals a file in the folder', () => {
    const onCopy = vi.fn();
    const onOpenInNewTab = vi.fn();
    const onOpenInFolder = vi.fn();
    const onOpenInDefaultBrowser = vi.fn();
    const items = buildConversationResourceMenuItems(
      {
        kind: 'file',
        absolutePath: 'C:/workspace/project/src/App.tsx',
        relativePath: 'src/App.tsx',
      },
      labels,
      { onCopy, onOpenInNewTab, onOpenInFolder, onOpenInDefaultBrowser }
    );

    expect(items.map((item) => item.id)).toEqual([
      'copy-relative-path',
      'copy-absolute-path',
      'open-in-new-tab',
      'open-in-folder',
    ]);

    const byId = Object.fromEntries(
      items
        .filter(
          (
            item
          ): item is Extract<
            (typeof items)[number],
            { onSelect: () => void }
          > => item.type !== 'separator' && 'onSelect' in item
        )
        .map((item) => [item.id, item])
    );
    byId['copy-relative-path']?.onSelect();
    byId['copy-absolute-path']?.onSelect();
    byId['open-in-new-tab']?.onSelect();
    byId['open-in-folder']?.onSelect();

    expect(onCopy).toHaveBeenNthCalledWith(1, 'src/App.tsx');
    expect(onCopy).toHaveBeenNthCalledWith(
      2,
      'C:/workspace/project/src/App.tsx'
    );
    expect(onOpenInNewTab).toHaveBeenCalledTimes(1);
    expect(onOpenInFolder).toHaveBeenCalledTimes(1);
    expect(onOpenInDefaultBrowser).not.toHaveBeenCalled();
  });

  it('swaps the last action for opening a URL in the default browser', () => {
    const onCopy = vi.fn();
    const onOpenInNewTab = vi.fn();
    const onOpenInFolder = vi.fn();
    const onOpenInDefaultBrowser = vi.fn();
    const items = buildConversationResourceMenuItems(
      {
        kind: 'web',
        href: 'https://example.com/docs',
        relativePath: '/docs',
      },
      labels,
      { onCopy, onOpenInNewTab, onOpenInFolder, onOpenInDefaultBrowser }
    );

    expect(items.map((item) => item.id)).toEqual([
      'copy-relative-path',
      'copy-absolute-path',
      'open-in-new-tab',
      'open-in-default-browser',
    ]);
    expect(items[3]).toMatchObject({
      id: 'open-in-default-browser',
      label: '在默认浏览器打开',
    });

    const copyAbsolute = items.find((item) => item.id === 'copy-absolute-path');
    const copyRelative = items.find((item) => item.id === 'copy-relative-path');
    const openBrowser = items.find(
      (item) => item.id === 'open-in-default-browser'
    );
    if (copyAbsolute && 'onSelect' in copyAbsolute) copyAbsolute.onSelect?.();
    if (copyRelative && 'onSelect' in copyRelative) copyRelative.onSelect?.();
    if (openBrowser && 'onSelect' in openBrowser) openBrowser.onSelect?.();

    expect(onCopy).toHaveBeenCalledWith('https://example.com/docs');
    expect(onCopy).toHaveBeenCalledWith('/docs');
    expect(onOpenInDefaultBrowser).toHaveBeenCalledTimes(1);
    expect(onOpenInFolder).not.toHaveBeenCalled();
  });
});
