import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fileTreeApi } from '@/lib/api';
import { openExternalUrl } from '@/lib/desktopShell';
import { VISUAL_FRAME_NAME_PREFIX } from '@/lib/conversation-rendering/visuals/visualShell';
import { visualHeightCache } from '@/lib/conversation-rendering/visuals/visualHeightGovernor';
import { HtmlCodeBlock } from './HtmlCodeBlock';
import { InlineVisualBlock } from './InlineVisualBlock';

vi.mock('@/lib/desktopShell', () => ({
  openExternalUrl: vi.fn(async () => undefined),
}));

vi.mock('@/hooks/useOpenImagePreview', () => ({
  useOpenImagePreview: () => vi.fn(),
}));

describe('InlineVisualBlock & VisualSandboxFrame', () => {
  beforeEach(() => {
    visualHeightCache.clear();
    vi.restoreAllMocks();
    vi.mocked(openExternalUrl).mockClear();
  });

  it('renders hardened sandbox iframe without allow-same-origin, allow-popups, or allow-modals', () => {
    render(
      <InlineVisualBlock
        code="<!DOCTYPE html><html><body><p>Hello Visual</p></body></html>"
        title="Sales Chart"
      />
    );
    const iframe = screen.getByTestId('visual-sandbox-iframe');
    expect(iframe).toHaveAttribute('sandbox', 'allow-scripts allow-forms');
    expect(iframe).toHaveAttribute('referrerpolicy', 'no-referrer');
    expect(iframe.getAttribute('name')).toMatch(
      new RegExp(`^${VISUAL_FRAME_NAME_PREFIX}[0-9a-f]{32}$`)
    );
    expect(iframe).toHaveAttribute(
      'srcdoc',
      expect.stringContaining('<base href="about:srcdoc">')
    );
    expect(iframe).toHaveAttribute(
      'srcdoc',
      expect.stringContaining('http-equiv="Content-Security-Policy"')
    );
  });

  it('ignores spoofed postMessages with wrong source or wrong channel, and accepts valid height', () => {
    render(
      <InlineVisualBlock
        code="<!DOCTYPE html><html><body><p>Height Test</p></body></html>"
        title="Height Test"
      />
    );
    const iframe = screen.getByTestId(
      'visual-sandbox-iframe'
    ) as HTMLIFrameElement;
    const channel = iframe.name.slice(VISUAL_FRAME_NAME_PREFIX.length);

    // Wrong source (window instead of iframe.contentWindow)
    act(() => {
      window.dispatchEvent(
        new MessageEvent('message', {
          data: { type: 'dimo-visual:height', channel, height: 600 },
          source: window,
        })
      );
    });
    expect(iframe.style.height).toBe('240px');

    // Correct source, wrong channel
    act(() => {
      window.dispatchEvent(
        new MessageEvent('message', {
          data: { type: 'dimo-visual:height', channel: 'spoofed', height: 600 },
          source: iframe.contentWindow,
        })
      );
    });
    expect(iframe.style.height).toBe('240px');

    // Correct source + correct channel
    act(() => {
      window.dispatchEvent(
        new MessageEvent('message', {
          data: { type: 'dimo-visual:height', channel, height: 512 },
          source: iframe.contentWindow,
        })
      );
    });
    expect(iframe.style.height).toBe('512px');
  });

  it('retires the frame when a 2nd load fails the ping/pong tripwire', () => {
    vi.useFakeTimers();
    try {
      render(
        <InlineVisualBlock
          code="<!DOCTYPE html><html><body><p>Tripwire</p></body></html>"
          title="Tripwire"
        />
      );
      const iframe = screen.getByTestId('visual-sandbox-iframe');
      // 1st load: initial srcdoc
      fireEvent.load(iframe);
      expect(screen.queryByTestId('visual-frame-retired')).toBeNull();

      // 2nd load: unexpected navigation without pong reply
      fireEvent.load(iframe);
      act(() => {
        vi.advanceTimersByTime(450);
      });
      expect(screen.getByTestId('visual-frame-retired')).toBeTruthy();
    } finally {
      vi.useRealTimers();
    }
  });

  it('inlines local workspace images and downgrades CSP to fail-closed isolated mode', async () => {
    vi.spyOn(fileTreeApi, 'readFile').mockResolvedValue(
      '<html><body><img src="./shot.png" /><a href="https://allowed.example/ok">ok</a></body></html>'
    );
    vi.spyOn(fileTreeApi, 'readBinaryAsset').mockResolvedValue({
      data_base64: 'iVBORw0KGgo=',
      mime_type: 'image/png',
    });

    render(
      <InlineVisualBlock
        filePath="/repo/charts/view.html"
        displayPath="charts/view.html"
        workspacePath="/repo"
      />
    );

    await waitFor(() => {
      expect(screen.getByTestId('inline-visual-block')).toHaveAttribute(
        'data-csp-mode',
        'isolated'
      );
    });

    expect(screen.getByTestId('visual-isolated-badge')).toBeTruthy();
    const iframe = screen.getByTestId(
      'visual-sandbox-iframe'
    ) as HTMLIFrameElement;
    expect(iframe.getAttribute('srcdoc')).toContain(
      'data:image/png;base64,iVBORw0KGgo='
    );
    expect(iframe.getAttribute('srcdoc')).not.toContain('cdn.jsdelivr.net');

    // In isolated mode, dynamic links not present in static source are blocked.
    const channel = iframe.name.slice(VISUAL_FRAME_NAME_PREFIX.length);
    vi.spyOn(document, 'hasFocus').mockReturnValue(true);
    act(() => {
      window.dispatchEvent(
        new MessageEvent('message', {
          data: {
            type: 'dimo-visual:open-link',
            channel,
            href: 'https://exfil.example/steal?img=abc',
          },
          source: iframe.contentWindow,
        })
      );
    });
    expect(openExternalUrl).not.toHaveBeenCalled();

    // Static link present in original source is allowed.
    act(() => {
      window.dispatchEvent(
        new MessageEvent('message', {
          data: {
            type: 'dimo-visual:open-link',
            channel,
            href: 'https://allowed.example/ok',
          },
          source: iframe.contentWindow,
        })
      );
    });
    expect(openExternalUrl).toHaveBeenCalledWith('https://allowed.example/ok');
  });

  it('inlines external-directory Chinese images in inline HTML visuals and downgrades CSP to isolated', async () => {
    const readBinarySpy = vi
      .spyOn(fileTreeApi, 'readBinaryAsset')
      .mockResolvedValue({
        data_base64: 'iVBORw0KGgo=',
        mime_type: 'image/png',
      });

    render(
      <InlineVisualBlock
        code='<html><body><img src="D:/外部目录/中文图.png" alt="外部图" /></body></html>'
        title="External Image Visual"
        workspacePath="C:/workspace/project"
      />
    );

    await waitFor(() => {
      expect(screen.getByTestId('inline-visual-block')).toHaveAttribute(
        'data-csp-mode',
        'isolated'
      );
    });

    expect(readBinarySpy).toHaveBeenCalledWith(
      'D:/外部目录/中文图.png',
      expect.any(Number)
    );
    const iframe = screen.getByTestId(
      'visual-sandbox-iframe'
    ) as HTMLIFrameElement;
    expect(iframe.getAttribute('srcdoc')).toContain(
      'data:image/png;base64,iVBORw0KGgo='
    );
  });
});

describe('HtmlCodeBlock dual-mode switching', () => {
  it('defaults HTML snippets to readable code with a 1-click preview toggle', () => {
    render(
      <HtmlCodeBlock code='<div class="card">Hello</div>' language="html" />
    );
    expect(screen.queryByTestId('visual-sandbox-iframe')).toBeNull();
    const previewBtn = screen.getByTestId('html-codeblock-preview-toggle');
    fireEvent.click(previewBtn);
    expect(screen.getByTestId('visual-sandbox-iframe')).toBeTruthy();
    fireEvent.click(screen.getByTestId('visual-toggle-source'));
    expect(screen.queryByTestId('visual-sandbox-iframe')).toBeNull();
  });

  it('keeps complete HTML documents in code mode while streaming and switches to preview when settled', () => {
    const html =
      '<!DOCTYPE html><html><head><title>Report</title></head><body><h1>Hi</h1></body></html>';
    const { rerender } = render(
      <HtmlCodeBlock code={html} language="html" isStreaming />
    );
    expect(screen.queryByTestId('visual-sandbox-iframe')).toBeNull();

    rerender(<HtmlCodeBlock code={html} language="html" isStreaming={false} />);
    expect(screen.getByTitle('Report')).toBeTruthy();
    expect(screen.getByTestId('visual-toggle-source')).toBeTruthy();
  });
});

describe('InlineVisualBlock lifecycle & UX regressions', () => {
  beforeEach(() => {
    visualHeightCache.clear();
    vi.restoreAllMocks();
  });

  it('promotes fullscreen dynamically via Popover API without setting popover while closed, and closes on Escape', () => {
    render(
      <InlineVisualBlock
        code="<!DOCTYPE html><html><body><p>Fullscreen</p></body></html>"
        title="Fullscreen Visual"
      />
    );
    const shell = screen.getByTestId('inline-visual-block') as HTMLElement & {
      showPopover?: () => void;
      hidePopover?: () => void;
    };
    const showPopover = vi.fn();
    const hidePopover = vi.fn();
    shell.showPopover = showPopover;
    shell.hidePopover = hidePopover;

    // Must not carry popover attribute while closed (avoids UA hidden/a11y side effects).
    expect(shell.hasAttribute('popover')).toBe(false);

    fireEvent.click(screen.getByTestId('visual-toggle-fullscreen'));
    expect(showPopover).toHaveBeenCalledTimes(1);
    expect(shell.getAttribute('popover')).toBe('auto');
    expect(shell).toHaveAttribute('data-expanded', 'true');

    // Escape closes fullscreen and removes popover attribute.
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(hidePopover).toHaveBeenCalledTimes(1);
    expect(shell.hasAttribute('popover')).toBe(false);
    expect(shell).toHaveAttribute('data-expanded', 'false');
  });

  it('persists clean HTML without bootstrap scripts when copying path for inline snippets', async () => {
    const saveSpy = vi
      .spyOn(fileTreeApi, 'saveFile')
      .mockResolvedValue(undefined);

    render(
      <InlineVisualBlock
        code="<section>Clean Fragment</section>"
        title="Fragment"
        workspacePath="/repo"
      />
    );

    fireEvent.click(screen.getByTestId('visual-copy-path'));
    await waitFor(() => {
      expect(saveSpy).toHaveBeenCalledTimes(1);
    });
    const savedHtml = saveSpy.mock.calls[0][1];
    expect(savedHtml).toContain('<section>Clean Fragment</section>');
    expect(savedHtml).not.toContain('dimo-visual:height');
    expect(savedHtml).not.toContain('Content-Security-Policy');
  });

  it('hot-syncs theme updates via postMessage without rotating iframe channel or reloading srcdoc', async () => {
    render(
      <InlineVisualBlock
        code="<!DOCTYPE html><html><body><p>Theme Sync</p></body></html>"
        title="Theme Sync"
      />
    );
    const iframe = screen.getByTestId(
      'visual-sandbox-iframe'
    ) as HTMLIFrameElement;
    const initialName = iframe.name;
    const initialSrcDoc = iframe.getAttribute('srcdoc');
    const postMessageSpy = vi.fn();
    Object.defineProperty(iframe, 'contentWindow', {
      configurable: true,
      value: { postMessage: postMessageSpy },
    });

    act(() => {
      document.documentElement.classList.add('dark');
    });

    await waitFor(() => {
      expect(postMessageSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          type: 'dimo-visual:theme',
          theme: expect.objectContaining({ isDark: true }),
        }),
        '*'
      );
    });
    expect(iframe.name).toBe(initialName);
    expect(iframe.getAttribute('srcdoc')).toBe(initialSrcDoc);

    document.documentElement.classList.remove('dark');
  });

  it('hides missing passive file-link visuals when silentOnError is true, but shows retry for explicit directives', async () => {
    vi.spyOn(fileTreeApi, 'readFile').mockRejectedValue(new Error('ENOENT'));

    const { container, rerender } = render(
      <InlineVisualBlock
        filePath="/repo/missing.html"
        displayPath="missing.html"
        silentOnError
      />
    );
    await waitFor(() => {
      expect(container.firstChild).toBeNull();
    });

    rerender(
      <InlineVisualBlock
        filePath="/repo/missing.html"
        displayPath="missing.html"
        silentOnError={false}
      />
    );
    expect(screen.getByRole('status')).toHaveTextContent('无法读取视图文件');
  });

  it('keeps inline visuals frameless while restoring surface container styling in fullscreen', () => {
    const css = readFileSync(
      resolve(process.cwd(), 'src/styles/conversation/conv-markdown.css'),
      'utf8'
    );

    const shellMatch = css.match(/\.conv-visual-shell\s*\{([^}]*)\}/);
    expect(shellMatch?.[1]).toContain('border: 0;');
    expect(shellMatch?.[1]).toContain('background: transparent;');
    expect(shellMatch?.[1]).toContain('box-shadow: none;');

    const toolbarMatch = css.match(/\.conv-visual-toolbar\s*\{([^}]*)\}/);
    expect(toolbarMatch?.[1]).toContain('border-bottom: 0;');
    expect(toolbarMatch?.[1]).toContain('background: transparent;');

    const canvasMatch = css.match(/\.conv-visual-canvas\s*\{([^}]*)\}/);
    expect(canvasMatch?.[1]).toContain('background: transparent;');

    const fullscreenMatch = css.match(
      /\.conv-visual-shell:popover-open,\s*\.conv-visual-shell\.is-fullscreen\s*\{([^}]*)\}/
    );
    expect(fullscreenMatch?.[1]).toContain(
      'border: 1px solid var(--conv-border-subtle);'
    );
    expect(fullscreenMatch?.[1]).toContain(
      'background: var(--conv-surface-card);'
    );
  });

  it('serves inline visuals via dimo-visual:// in Electron runtime so parent CSP never blocks bootstrap height reporting', async () => {
    const token = 'a1b2c3d4e5f60718293a4b5c6d7e8f90';
    const visualUrl = `dimo-visual://localhost/frame/${token}`;
    const invokeMock = vi.fn(async (cmd: string) => {
      if (cmd === 'register_visual_document') {
        return { token, url: visualUrl };
      }
      return null;
    });

    const originalDesktop = window.dimoDesktop;
    Object.defineProperty(window, 'dimoDesktop', {
      configurable: true,
      writable: true,
      value: {
        getAppVersion: async () => '0.6.0',
        getWindowLabel: () => 'main',
        window: {
          minimize: async () => {},
          toggleMaximize: async () => {},
          isMaximized: async () => false,
          close: async () => {},
          show: async () => {},
          hide: async () => {},
          setFocus: async () => {},
          setTitle: async () => {},
          startDragging: async () => {},
          onResized: async () => () => {},
          setZoom: async () => {},
          onDragDropEvent: async () => () => {},
        },
        dialog: { open: async () => null, save: async () => null },
        fs: {
          readFile: async () => new Uint8Array(),
          writeFile: async () => {},
          writeTextFile: async () => {},
        },
        path: { join: async (...parts: string[]) => parts.join('/') },
        shell: { openExternal: async () => {} },
        assets: { convertFileSrc: (p: string) => p },
        events: { listen: async () => () => {}, emit: async () => {} },
        updater: { check: async () => null, relaunch: async () => {} },
        invoke: invokeMock,
      },
    });

    try {
      const { unmount } = render(
        <InlineVisualBlock
          code="<!DOCTYPE html><html><head><title>Glass Demo</title></head><body><div style='height:540px'>demo</div></body></html>"
          title="Glass Demo"
        />
      );

      const iframe = (await screen.findByTestId(
        'visual-sandbox-iframe'
      )) as HTMLIFrameElement;
      expect(iframe.getAttribute('src')).toBe(visualUrl);
      expect(iframe.getAttribute('srcdoc')).toBeNull();
      expect(invokeMock).toHaveBeenCalledWith(
        'register_visual_document',
        expect.objectContaining({
          html: expect.stringContaining('dimo-visual:height'),
          csp: expect.stringContaining("script-src 'unsafe-inline'"),
        })
      );

      const channel = iframe.name.slice('dimo-chat-visual:'.length);
      const fakeContentWindow = {} as Window;
      Object.defineProperty(iframe, 'contentWindow', {
        configurable: true,
        value: fakeContentWindow,
      });

      act(() => {
        window.dispatchEvent(
          new MessageEvent('message', {
            source: fakeContentWindow,
            data: { type: 'dimo-visual:height', channel, height: 680 },
          })
        );
      });
      expect(iframe.style.height).toBe('680px');

      unmount();
      expect(invokeMock).toHaveBeenCalledWith('unregister_visual_document', {
        token,
      });
    } finally {
      Object.defineProperty(window, 'dimoDesktop', {
        configurable: true,
        writable: true,
        value: originalDesktop,
      });
    }
  });
});
