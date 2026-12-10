import { act, render, screen, waitFor } from '@testing-library/react';
import { safeAtob } from '@/lib/safeDecode';
import { useHostTerminal } from './useHostTerminal';

const originalGetBoundingClientRect =
  HTMLElement.prototype.getBoundingClientRect;

const { backendCall, backendListen, terminalInstances, webglAddonInstances } =
  vi.hoisted(() => ({
    backendCall: vi.fn(),
    backendListen: vi.fn(),
    terminalInstances: [] as Array<{
      emitData: (data: string) => void;
      write: ReturnType<typeof vi.fn>;
      refresh: ReturnType<typeof vi.fn>;
      scrollToBottom: ReturnType<typeof vi.fn>;
      scrollToLine: ReturnType<typeof vi.fn>;
      buffer: { active: { baseY: number; viewportY: number } };
    }>,
    webglAddonInstances: [] as Array<{
      onContextLoss: ReturnType<typeof vi.fn>;
      dispose: ReturnType<typeof vi.fn>;
    }>,
  }));

vi.mock('@xterm/xterm', () => ({
  Terminal: vi.fn(function MockTerminal() {
    const dataListeners = new Set<(data: string) => void>();
    const instance = {
      cols: 80,
      rows: 24,
      element: undefined as HTMLDivElement | undefined,
      buffer: {
        active: {
          baseY: 0,
          viewportY: 0,
        },
      },
      options: {
        fontFamily: 'monospace',
        theme: {},
      },
      loadAddon: vi.fn(),
      open: vi.fn((container: HTMLElement) => {
        instance.element = document.createElement('div');
        container.appendChild(instance.element);
      }),
      dispose: vi.fn(() => instance.element?.remove()),
      refresh: vi.fn(),
      scrollToBottom: vi.fn(),
      scrollToLine: vi.fn(),
      hasSelection: vi.fn(() => false),
      getSelection: vi.fn(() => ''),
      attachCustomKeyEventHandler: vi.fn(),
      onData: vi.fn((listener: (data: string) => void) => {
        dataListeners.add(listener);
        return { dispose: () => dataListeners.delete(listener) };
      }),
      onResize: vi.fn(() => ({ dispose: vi.fn() })),
      write: vi.fn(),
      writeln: vi.fn(),
      emitData: (data: string) => {
        dataListeners.forEach((listener) => listener(data));
      },
    };
    terminalInstances.push(instance);
    return instance;
  }),
}));

vi.mock('@xterm/addon-fit', () => ({
  FitAddon: vi.fn(function MockFitAddon() {
    return { fit: vi.fn() };
  }),
}));

vi.mock('@xterm/addon-web-links', () => ({
  WebLinksAddon: vi.fn(function MockWebLinksAddon() {}),
}));

vi.mock('@xterm/addon-webgl', () => ({
  WebglAddon: vi.fn(function MockWebglAddon() {
    const instance = {
      onContextLoss: vi.fn(),
      dispose: vi.fn(),
    };
    webglAddonInstances.push(instance);
    return instance;
  }),
}));

vi.mock('@/lib/backendTransport', () => ({
  backendCall,
  backendListen,
}));

function TerminalHarness({
  sessionId,
  shell,
  isVisible = true,
}: {
  sessionId?: string;
  shell?: string;
  isVisible?: boolean;
}) {
  const { containerRef, error } = useHostTerminal({
    workspaceId: 'workspace-1',
    tabId: 'terminal-1',
    sessionId,
    shell,
    isVisible,
  });

  return (
    <div ref={containerRef} data-testid="terminal-container">
      {error}
    </div>
  );
}

describe('useHostTerminal', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    terminalInstances.length = 0;
    webglAddonInstances.length = 0;
    backendListen.mockResolvedValue(() => {});
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
      configurable: true,
      value: originalGetBoundingClientRect,
    });
  });

  it('does not poll every animation frame while a newly shown panel has no size', () => {
    let nextFrameId = 0;
    const pendingFrames = new Map<number, FrameRequestCallback>();
    const requestFrame = vi.fn((callback: FrameRequestCallback) => {
      nextFrameId += 1;
      pendingFrames.set(nextFrameId, callback);
      return nextFrameId;
    });
    const cancelFrame = vi.fn((frameId: number) => {
      pendingFrames.delete(frameId);
    });

    vi.stubGlobal('requestAnimationFrame', requestFrame);
    vi.stubGlobal('cancelAnimationFrame', cancelFrame);
    Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
      configurable: true,
      value: () => ({
        width: 0,
        height: 0,
        top: 0,
        right: 0,
        bottom: 0,
        left: 0,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }),
    });

    render(<TerminalHarness />);

    expect(pendingFrames).toHaveLength(1);
    const pendingFrame = Array.from(pendingFrames.entries())[0];
    pendingFrames.delete(pendingFrame[0]);

    act(() => pendingFrame[1](0));

    expect(pendingFrames).toHaveLength(0);
  });

  it('preserves rapid input typed while the PTY session is still opening', async () => {
    const finishCreatingTerminals: Array<(sessionId: string) => void> = [];
    backendCall.mockImplementation((command: string) => {
      if (command === 'create_terminal') {
        return new Promise<string>((resolve) => {
          finishCreatingTerminals.push(resolve);
        });
      }
      return Promise.resolve(undefined);
    });
    Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
      configurable: true,
      value: () => ({
        width: 800,
        height: 600,
        top: 0,
        right: 800,
        bottom: 600,
        left: 0,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }),
    });
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        disconnect() {}
      }
    );

    render(<TerminalHarness />);

    await waitFor(() =>
      expect(backendCall).toHaveBeenCalledWith(
        'create_terminal',
        expect.objectContaining({ workspaceId: 'workspace-1' })
      )
    );
    expect(
      backendCall.mock.calls.filter(
        ([command]) => command === 'create_terminal'
      )
    ).toHaveLength(1);

    const activeTerminal = terminalInstances.at(-1)!;
    activeTerminal.emitData('c');
    activeTerminal.emitData('d');
    activeTerminal.emitData(' ');
    activeTerminal.emitData('.');
    activeTerminal.emitData('.');

    await act(async () => {
      finishCreatingTerminals.forEach((finish) => finish('session-1'));
      await Promise.resolve();
    });

    await waitFor(() =>
      expect(backendCall).toHaveBeenCalledWith('write_terminal', {
        sessionId: expect.any(String),
        data: btoa('cd ..'),
      })
    );
  });

  it('creates a new PTY when the previous session is no longer alive', async () => {
    backendCall.mockImplementation((command: string) => {
      if (command === 'terminal_snapshot') {
        return Promise.resolve({ alive: false, data: '', seq: 0 });
      }
      if (command === 'create_terminal') {
        return Promise.resolve('existing-session');
      }
      return Promise.resolve(undefined);
    });
    Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
      configurable: true,
      value: () => ({
        width: 800,
        height: 600,
        top: 0,
        right: 800,
        bottom: 600,
        left: 0,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }),
    });
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        disconnect() {}
      }
    );

    render(<TerminalHarness sessionId="existing-session" />);

    await waitFor(() =>
      expect(backendCall).toHaveBeenCalledWith('terminal_snapshot', {
        sessionId: 'existing-session',
      })
    );
    await waitFor(() =>
      expect(
        backendCall.mock.calls.filter(
          ([command]) => command === 'create_terminal'
        )
      ).toHaveLength(1)
    );
    expect(
      backendCall.mock.calls.some(([command]) => command === 'attach_terminal')
    ).toBe(false);
    expect(screen.queryByText(/PTY session no longer exists/)).toBeNull();
  });

  it('replays a live snapshot instead of spawning when the PTY is still running', async () => {
    backendCall.mockImplementation((command: string) => {
      if (command === 'terminal_snapshot') {
        return Promise.resolve({
          alive: true,
          data: btoa('prompt> '),
          seq: 3,
        });
      }
      if (command === 'attach_terminal') {
        return Promise.resolve('existing-session');
      }
      return Promise.resolve(undefined);
    });
    Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
      configurable: true,
      value: () => ({
        width: 800,
        height: 600,
        top: 0,
        right: 800,
        bottom: 600,
        left: 0,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }),
    });
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        disconnect() {}
      }
    );

    render(<TerminalHarness sessionId="existing-session" />);

    await waitFor(() =>
      expect(backendCall).toHaveBeenCalledWith('attach_terminal', {
        sessionId: 'existing-session',
      })
    );
    expect(
      backendCall.mock.calls.some(([command]) => command === 'create_terminal')
    ).toBe(false);
    await waitFor(() =>
      expect(terminalInstances.at(-1)?.write).toHaveBeenCalled()
    );
  });

  it('serializes rapid input while an earlier PTY write is still pending', async () => {
    let finishFirstWrite: (() => void) | undefined;
    let writeCount = 0;
    backendCall.mockImplementation((command: string) => {
      if (command === 'write_terminal') {
        writeCount += 1;
        if (writeCount === 1) {
          return new Promise<void>((resolve) => {
            finishFirstWrite = resolve;
          });
        }
      }
      return Promise.resolve(undefined);
    });
    Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
      configurable: true,
      value: () => ({
        width: 800,
        height: 600,
        top: 0,
        right: 800,
        bottom: 600,
        left: 0,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }),
    });
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        disconnect() {}
      }
    );

    render(<TerminalHarness />);

    await waitFor(() =>
      expect(backendCall).toHaveBeenCalledWith(
        'create_terminal',
        expect.objectContaining({ workspaceId: 'workspace-1' })
      )
    );

    const activeTerminal = terminalInstances.at(-1)!;
    activeTerminal.emitData('c');
    await waitFor(() =>
      expect(
        backendCall.mock.calls.filter(
          ([command]) => command === 'write_terminal'
        )
      ).toHaveLength(1)
    );

    for (const character of ['d', ' ', '.', '.']) {
      activeTerminal.emitData(character);
      await act(async () => Promise.resolve());
    }

    expect(
      backendCall.mock.calls.filter(([command]) => command === 'write_terminal')
    ).toHaveLength(1);

    await act(async () => {
      finishFirstWrite?.();
      await Promise.resolve();
    });

    await waitFor(() =>
      expect(
        backendCall.mock.calls.filter(
          ([command]) => command === 'write_terminal'
        )
      ).toHaveLength(2)
    );

    const writtenText = backendCall.mock.calls
      .filter(([command]) => command === 'write_terminal')
      .map(([, args]) => safeAtob((args as { data: string }).data) ?? '')
      .join('');
    expect(writtenText).toBe('cd ..');
  });

  it('caps concurrent WebGL terminal contexts at 4 and frees slots on unmount', async () => {
    const { WebglAddon } = await import('@xterm/addon-webgl');
    backendCall.mockResolvedValue(undefined);
    Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
      configurable: true,
      value: () => ({
        width: 800,
        height: 600,
        top: 0,
        right: 800,
        bottom: 600,
        left: 0,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }),
    });
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        disconnect() {}
      }
    );

    const mounted = [
      render(<TerminalHarness />),
      render(<TerminalHarness />),
      render(<TerminalHarness />),
      render(<TerminalHarness />),
      render(<TerminalHarness />),
    ];

    expect(vi.mocked(WebglAddon)).toHaveBeenCalledTimes(4);

    mounted[0].unmount();
    const sixth = render(<TerminalHarness />);
    expect(vi.mocked(WebglAddon)).toHaveBeenCalledTimes(5);

    sixth.unmount();
    mounted.slice(1).forEach((entry) => entry.unmount());
  });

  it('does not clobber newer listeners or spawn a PTY when a stale initialize bails out', async () => {
    const snapshotResolvers: Array<
      (value: { alive: boolean; data: string; seq: number }) => void
    > = [];
    const outputUnlistens: Array<ReturnType<typeof vi.fn>> = [];
    const exitUnlistens: Array<ReturnType<typeof vi.fn>> = [];

    backendListen.mockImplementation((eventName: string) => {
      if (eventName === 'theme-changed') {
        return Promise.reject(new Error('theme listener unavailable'));
      }
      const unlisten = vi.fn();
      if (eventName.startsWith('terminal-output:')) {
        outputUnlistens.push(unlisten);
      } else if (eventName.startsWith('terminal-exit:')) {
        exitUnlistens.push(unlisten);
      }
      return Promise.resolve(unlisten);
    });

    backendCall.mockImplementation((command: string) => {
      if (command === 'terminal_snapshot') {
        return new Promise((resolve) => {
          snapshotResolvers.push(resolve);
        });
      }
      return Promise.resolve(undefined);
    });

    Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
      configurable: true,
      value: () => ({
        width: 800,
        height: 600,
        top: 0,
        right: 800,
        bottom: 600,
        left: 0,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }),
    });
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        disconnect() {}
      }
    );

    const { rerender, unmount } = render(
      <TerminalHarness sessionId="session-1" shell="bash" />
    );

    await waitFor(() => expect(snapshotResolvers).toHaveLength(1));

    // Trigger a second initialization on the same hook instance before snapshot #1 settles.
    rerender(<TerminalHarness sessionId="session-1" shell="zsh" />);
    await waitFor(() => expect(snapshotResolvers).toHaveLength(2));
    expect(outputUnlistens).toHaveLength(2);
    expect(exitUnlistens).toHaveLength(2);

    // Resolve the stale first snapshot; it must bail out without creating a terminal
    // and without calling the newer initialization's unlisten callbacks.
    await act(async () => {
      snapshotResolvers[0]?.({ alive: false, data: '', seq: 0 });
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(
      backendCall.mock.calls.filter(
        ([command]) => command === 'create_terminal'
      )
    ).toHaveLength(0);
    expect(outputUnlistens[1]).not.toHaveBeenCalled();
    expect(exitUnlistens[1]).not.toHaveBeenCalled();

    // Resolving the current initialization's snapshot still attaches cleanly.
    await act(async () => {
      snapshotResolvers[1]?.({ alive: true, data: '', seq: 1 });
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(backendCall).toHaveBeenCalledWith('attach_terminal', {
      sessionId: 'session-1',
    });

    unmount();
  });

  it('disposes WebglAddon immediately when isVisible transitions true -> false and re-attaches when visible again', async () => {
    const { WebglAddon } = await import('@xterm/addon-webgl');
    backendCall.mockResolvedValue(undefined);
    Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
      configurable: true,
      value: () => ({
        width: 800,
        height: 600,
        top: 0,
        right: 800,
        bottom: 600,
        left: 0,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }),
    });
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        disconnect() {}
      }
    );

    const { rerender, unmount } = render(<TerminalHarness isVisible={true} />);

    expect(vi.mocked(WebglAddon)).toHaveBeenCalledTimes(1);
    const firstAddon = webglAddonInstances[0]!;
    expect(firstAddon.dispose).not.toHaveBeenCalled();

    // Hiding the terminal must immediately dispose its WebGL context.
    rerender(<TerminalHarness isVisible={false} />);
    expect(firstAddon.dispose).toHaveBeenCalledTimes(1);

    // Becoming visible again re-attaches a fresh WebglAddon cleanly.
    rerender(<TerminalHarness isVisible={true} />);
    expect(vi.mocked(WebglAddon)).toHaveBeenCalledTimes(2);
    const secondAddon = webglAddonInstances[1]!;
    expect(secondAddon.dispose).not.toHaveBeenCalled();

    unmount();
    expect(secondAddon.dispose).toHaveBeenCalledTimes(1);
  });

  it('saves and restores xterm scroll position across isVisible true -> false -> true transitions', async () => {
    backendCall.mockResolvedValue(undefined);
    Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
      configurable: true,
      value: () => ({
        width: 800,
        height: 600,
        top: 0,
        right: 800,
        bottom: 600,
        left: 0,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }),
    });
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        disconnect() {}
      }
    );

    const { rerender, unmount } = render(<TerminalHarness isVisible={true} />);
    const term = terminalInstances[0]!;

    // Case 1: user is scrolled to the bottom (viewportY >= baseY)
    term.buffer.active.baseY = 120;
    term.buffer.active.viewportY = 120;
    term.refresh.mockClear();

    rerender(<TerminalHarness isVisible={false} />);
    // Simulate Chromium resetting viewportY to 0 while hidden under display: none
    term.buffer.active.viewportY = 0;

    rerender(<TerminalHarness isVisible={true} />);
    expect(term.scrollToBottom).toHaveBeenCalledTimes(1);
    expect(term.scrollToLine).not.toHaveBeenCalled();
    expect(term.refresh).toHaveBeenCalledWith(0, 23);

    // Case 2: user scrolled up to an explicit line in history
    term.scrollToBottom.mockClear();
    term.refresh.mockClear();
    term.buffer.active.baseY = 200;
    term.buffer.active.viewportY = 42;

    rerender(<TerminalHarness isVisible={false} />);
    term.buffer.active.viewportY = 0;

    rerender(<TerminalHarness isVisible={true} />);
    expect(term.scrollToBottom).not.toHaveBeenCalled();
    expect(term.scrollToLine).toHaveBeenCalledWith(42);
    expect(term.refresh).toHaveBeenCalledWith(0, 23);

    unmount();
  });

  it('does not attach WebglAddon onto a 0x0 container when becoming visible', async () => {
    const { WebglAddon } = await import('@xterm/addon-webgl');
    backendCall.mockResolvedValue(undefined);
    let containerSize = { width: 800, height: 600 };
    Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
      configurable: true,
      value: () => ({
        width: containerSize.width,
        height: containerSize.height,
        top: 0,
        right: containerSize.width,
        bottom: containerSize.height,
        left: 0,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }),
    });
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        disconnect() {}
      }
    );

    const { rerender, unmount } = render(<TerminalHarness isVisible={true} />);
    expect(vi.mocked(WebglAddon)).toHaveBeenCalledTimes(1);

    rerender(<TerminalHarness isVisible={false} />);
    expect(webglAddonInstances[0]!.dispose).toHaveBeenCalledTimes(1);

    // Container is temporarily 0x0 (e.g. ancestor still display: none) when isVisible flips true
    containerSize = { width: 0, height: 0 };
    rerender(<TerminalHarness isVisible={true} />);
    expect(vi.mocked(WebglAddon)).toHaveBeenCalledTimes(1);

    unmount();
  });
});
