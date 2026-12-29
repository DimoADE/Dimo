import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from 'react';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import { WebLinksAddon } from '@xterm/addon-web-links';
import { WebglAddon } from '@xterm/addon-webgl';
import '@xterm/xterm/css/xterm.css';
import { backendCall, backendListen } from '@/lib/backendTransport';
import { safeBase64ToBytes, tryDecodeURIComponent } from '@/lib/safeDecode';
import { attachTerminalInput } from '@/utils/terminalInputAdapter';
import { getTerminalTheme } from '@/utils/terminalTheme';
import { COLOR_THEME_CHANGED_EVENT } from '@/lib/theme/colorThemeStore';
import type { TerminalBusyEvent } from '@/lib/workspaceTerminalTabs';
import { createWriteQueue, type WriteQueue } from '@/lib/terminal/writeQueue';
import { parseTerminalOutputPayload } from '@/lib/terminal/outputPayload';
import {
  resolveTerminalFitBox,
  terminalGridForBox,
  type TerminalFitMeasurements,
} from '@/hooks/terminalFitBox';
type UnlistenFn = () => void;

const sharedTextEncoder = new TextEncoder();
const sharedTextDecoder = new TextDecoder();

function isTerminalCopyShortcut(
  event: Pick<
    KeyboardEvent,
    'key' | 'ctrlKey' | 'metaKey' | 'shiftKey' | 'altKey'
  >,
  platform = navigator.platform
): boolean {
  const isMac = platform.toUpperCase().includes('MAC');

  return (
    (isMac ? event.metaKey : event.ctrlKey) &&
    !event.shiftKey &&
    !event.altKey &&
    event.key.toLowerCase() === 'c'
  );
}

function shouldCopyTerminalSelection(
  event: Pick<
    KeyboardEvent,
    'key' | 'ctrlKey' | 'metaKey' | 'shiftKey' | 'altKey'
  >,
  hasSelection: boolean,
  platform = navigator.platform
): boolean {
  return hasSelection && isTerminalCopyShortcut(event, platform);
}

async function writeTextToClipboard(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const textarea = document.createElement('textarea');
    textarea.value = text;
    textarea.setAttribute('readonly', 'true');
    textarea.style.position = 'fixed';
    textarea.style.opacity = '0';
    textarea.style.pointerEvents = 'none';
    document.body.appendChild(textarea);
    textarea.select();

    try {
      return document.execCommand('copy');
    } catch {
      return false;
    } finally {
      document.body.removeChild(textarea);
    }
  }
}

function encodeBase64(str: string): string {
  const bytes = sharedTextEncoder.encode(str);
  const binString = Array.from(bytes, (byte) =>
    String.fromCodePoint(byte)
  ).join('');
  return btoa(binString);
}

export function decodeBase64ToBytes(base64: string): Uint8Array | null {
  return safeBase64ToBytes(base64);
}

export const MAX_ACTIVE_WEBGL_TERMINALS = 2;

const MAX_REPLAY_BUFFER_CHUNKS = 2_000;
const MAX_REPLAY_BUFFER_BYTES = 2 * 1024 * 1024;

interface PooledWebglAddon {
  addon: WebglAddon;
  touch: () => void;
  dispose: () => void;
}

interface WebglPoolEntry {
  id: symbol;
  isVisible: () => boolean;
  onEvict: () => void;
  dispose: () => void;
}

const activeWebglPool = new Map<symbol, WebglPoolEntry>();

export function getActiveWebglTerminalCount(): number {
  return activeWebglPool.size;
}

function selectLruWebglVictim(): WebglPoolEntry | undefined {
  let oldestOverall: WebglPoolEntry | undefined;
  for (const entry of activeWebglPool.values()) {
    if (!oldestOverall) {
      oldestOverall = entry;
    }
    if (!entry.isVisible()) {
      return entry;
    }
  }
  return oldestOverall;
}

function acquirePooledWebglAddon(options: {
  isVisible: () => boolean;
  onLost: () => void;
}): PooledWebglAddon {
  while (activeWebglPool.size >= MAX_ACTIVE_WEBGL_TERMINALS) {
    const victim = selectLruWebglVictim();
    if (!victim) break;
    victim.dispose();
    victim.onEvict();
  }

  const id = Symbol('webgl-terminal');
  const addon = new WebglAddon();
  let released = false;

  const release = () => {
    if (released) return;
    released = true;
    activeWebglPool.delete(id);
  };

  const dispose = () => {
    release();
    try {
      addon.dispose();
    } catch {
      // Addon may already be disposed by context loss or terminal disposal.
    }
  };

  const entry: WebglPoolEntry = {
    id,
    isVisible: options.isVisible,
    onEvict: options.onLost,
    dispose,
  };
  activeWebglPool.set(id, entry);

  const touch = () => {
    if (released || !activeWebglPool.has(id)) return;
    activeWebglPool.delete(id);
    activeWebglPool.set(id, entry);
  };

  addon.onContextLoss(() => {
    options.onLost();
    dispose();
  });

  return { addon, touch, dispose };
}

const ESC = String.fromCharCode(0x1b);
const BEL = String.fromCharCode(0x07);
const OSC_PREFIX = `${ESC}]`;
const OSC9_RE = new RegExp(
  `${ESC}\\]9;9;([^${BEL}${ESC}]+)(?:${BEL}|${ESC}\\\\)`
);
const OSC7_RE = new RegExp(
  `${ESC}\\]7;file:\\/\\/[^/]*(\\/[^${BEL}${ESC}]+)(?:${BEL}|${ESC}\\\\)`
);
const ANSI_ESCAPE_RE = new RegExp(
  `${ESC}\\[[0-9;?]*[ -/]*[@-~]|${ESC}\\][^${BEL}${ESC}]*(?:${BEL}|${ESC}\\\\)`,
  'g'
);

function extractTerminalCwd(rawText: string): string | null {
  if (rawText.includes(OSC_PREFIX)) {
    const osc9Match = rawText.match(OSC9_RE);
    if (osc9Match?.[1]) {
      return osc9Match[1].trim();
    }
    const osc7Match = rawText.match(OSC7_RE);
    if (osc7Match?.[1]) {
      const decoded = tryDecodeURIComponent(osc7Match[1]);
      if (decoded === null) {
        return osc7Match[1];
      }
      if (/^\/[A-Za-z]:\//.test(decoded)) {
        return decoded.slice(1).replace(/\//g, '\\');
      }
      return decoded;
    }
  }
  if (!rawText.includes('>')) {
    return null;
  }
  const stripped = rawText.replace(ANSI_ESCAPE_RE, '');
  const psMatches = [
    ...stripped.matchAll(/(?:^|[\r\n])\s*PS\s+([A-Za-z]:\\[^\r\n>]+)>/g),
  ];
  if (psMatches.length > 0) {
    const last = psMatches[psMatches.length - 1]?.[1]?.trim();
    if (last) return last;
  }
  const cmdMatches = [
    ...stripped.matchAll(/(?:^|[\r\n])\s*([A-Za-z]:\\[^\r\n>]+)>/g),
  ];
  if (cmdMatches.length > 0) {
    const last = cmdMatches[cmdMatches.length - 1]?.[1]?.trim();
    if (last) return last;
  }
  return null;
}

export interface UseHostTerminalOptions {
  /** Workspace UUID to create the PTY in */
  workspaceId: string | undefined;
  /** Frontend terminal tab id */
  tabId: string;
  /** Existing PTY session id to reattach */
  sessionId?: string | null;
  /** Whether the terminal should be active (connected) */
  enabled?: boolean;
  /** Whether the terminal tab/panel is currently visible on screen (controls WebGL addon lifecycle) */
  isVisible?: boolean;
  /** Shell type override (e.g. 'powershell.exe', 'cmd.exe') */
  shell?: string;
  /** Initial working directory override */
  cwd?: string;
  /** Called whenever a PTY session id is attached or created */
  onSessionId?: (sessionId: string) => void;
  /** Called when a terminal link is activated */
  onLinkActivated?: (url: string) => void;
  /** Prevent user input from being written into the terminal */
  readOnly?: boolean;
  /** Terminal input/output for tab busy detection */
  onIo?: (event: TerminalBusyEvent) => void;
  /** Called when terminal output reports a working directory change */
  onCwdChange?: (cwd: string) => void;
}

export interface UseHostTerminalResult {
  /** Ref to attach to the container div element */
  containerRef: React.RefCallback<HTMLDivElement>;
  /** Error message if connection failed */
  error: string | null;
  /** Re-fit the terminal to its container (e.g. after tab becomes visible) */
  refit: () => void;
}

const MIN_TERMINAL_CONTAINER_SIZE = 16;

/** The user-selected monospace font (P3-2), read from the --font-mono token. */
function readMonoFont(): string {
  const value = getComputedStyle(document.documentElement)
    .getPropertyValue('--font-mono')
    .trim();
  return value || 'IBM Plex Mono, Menlo, Monaco, Consolas, monospace';
}

function hasUsableTerminalContainer(element: HTMLElement): boolean {
  if (!element.isConnected) {
    return false;
  }

  const rect = element.getBoundingClientRect();
  if (
    rect.width < MIN_TERMINAL_CONTAINER_SIZE ||
    rect.height < MIN_TERMINAL_CONTAINER_SIZE
  ) {
    return false;
  }

  return getComputedStyle(element).visibility !== 'hidden';
}

function hasLiveTerminalElement(
  terminal: Terminal,
  container: HTMLElement
): boolean {
  const element = terminal.element;
  return !!element && element.isConnected && container.contains(element);
}

function elementBox(element: Element | null): {
  width: number;
  height: number;
} {
  if (!(element instanceof HTMLElement)) {
    return { width: 0, height: 0 };
  }
  return { width: element.clientWidth, height: element.clientHeight };
}

function measureTerminalFit(container: HTMLElement): TerminalFitMeasurements {
  const panel = elementBox(container.closest('[data-panel="terminal"]'));
  const content = elementBox(container.closest('.dv-content-container'));
  const group = elementBox(container.closest('.dv-groupview'));
  return {
    containerWidth: container.clientWidth,
    containerHeight: container.clientHeight,
    panelWidth: panel.width,
    panelHeight: panel.height,
    contentWidth: content.width,
    contentHeight: content.height,
    groupWidth: group.width,
  };
}

function readTerminalCell(
  terminal: Terminal
): { width: number; height: number } | null {
  const cell = (
    terminal as unknown as {
      _core?: {
        _renderService?: {
          dimensions?: { css?: { cell?: { width: number; height: number } } };
        };
      };
    }
  )._core?._renderService?.dimensions?.css?.cell;
  if (!cell || !(cell.width > 0) || !(cell.height > 0)) return null;
  return cell;
}

function syncTerminalGridToMeasuredBox(
  terminal: Terminal,
  container: HTMLElement
): void {
  if (typeof terminal.resize !== 'function') return;
  const cell = readTerminalCell(terminal);
  if (!cell) return;
  const box = resolveTerminalFitBox(measureTerminalFit(container));
  const grid = terminalGridForBox(box, cell);
  if (!grid) return;
  if (grid.cols === terminal.cols && grid.rows === terminal.rows) return;

  const fittedWidth = terminal.cols * cell.width;
  const fittedHeight = terminal.rows * cell.height;
  const grows =
    box.width > fittedWidth + cell.width ||
    box.height > fittedHeight + cell.height;
  const shrinks =
    box.width + cell.width < fittedWidth ||
    box.height + cell.height < fittedHeight;
  if (!grows && !shrinks) return;

  try {
    terminal.resize(grid.cols, grid.rows);
  } catch {
    // The terminal can be disposing while the group is resized.
  }
}

function fitTerminalIfReady(
  fitAddon: FitAddon,
  terminal: Terminal,
  container: HTMLElement
): void {
  if (
    !hasUsableTerminalContainer(container) ||
    !hasLiveTerminalElement(terminal, container)
  ) {
    return;
  }

  try {
    fitAddon.fit();
  } catch {
    // The Dockview panel may be mid-layout or hidden.
    return;
  }

  syncTerminalGridToMeasuredBox(terminal, container);
}

function observeTerminalFit(
  observer: ResizeObserver,
  container: HTMLElement
): void {
  const elements = [
    container,
    container.closest('[data-panel="terminal"]'),
    container.closest('.dv-content-container'),
    container.closest('.dv-groupview'),
  ];
  const seen = new WeakSet<Element>();
  for (const element of elements) {
    if (!element || seen.has(element)) continue;
    seen.add(element);
    observer.observe(element);
  }
}

export function useHostTerminal({
  workspaceId,
  tabId,
  sessionId,
  enabled = true,
  isVisible = true,
  shell,
  cwd,
  onSessionId,
  onLinkActivated,
  onIo,
  onCwdChange,
  readOnly = false,
}: UseHostTerminalOptions): UseHostTerminalResult {
  const terminalRef = useRef<Terminal | null>(null);
  const fitAddonRef = useRef<FitAddon | null>(null);
  const webglAddonRef = useRef<PooledWebglAddon | null>(null);
  const isVisibleRef = useRef(isVisible);
  isVisibleRef.current = isVisible;
  const prevVisibleRef = useRef(isVisible);
  const savedScrollRef = useRef<{
    atBottom: boolean;
    viewportY: number;
  } | null>(null);
  const sessionIdRef = useRef<string | null>(sessionId ?? null);
  const cwdRef = useRef<string | undefined>(cwd);
  const unlistenRef = useRef<UnlistenFn | null>(null);
  const themeUnlistenRef = useRef<UnlistenFn | null>(null);
  const themeObserverRef = useRef<{ disconnect: () => void } | null>(null);
  const containerElRef = useRef<HTMLDivElement | null>(null);
  const resizeObserverRef = useRef<ResizeObserver | null>(null);
  const resizeFitFrameRef = useRef<number | null>(null);
  const onSessionIdRef = useRef(onSessionId);
  const onLinkActivatedRef = useRef(onLinkActivated);
  const onIoRef = useRef(onIo);
  const onCwdChangeRef = useRef(onCwdChange);
  const errorRef = useRef<string | null>(null);
  const [errorState, setErrorState] = useState<string | null>(null);
  const mountedRef = useRef(true);
  const terminalOpenedRef = useRef(false);
  const initializeVersionRef = useRef(0);
  const pendingInitObserverRef = useRef<ResizeObserver | null>(null);
  const pendingInitFrameRef = useRef<number | null>(null);
  const pendingInputRef = useRef('');
  const writeQueueRef = useRef<WriteQueue | null>(null);
  const inputSubscriptionRef = useRef<{ dispose(): void } | null>(null);
  const exitUnlistenRef = useRef<UnlistenFn | null>(null);
  const resizeTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const snapshotSeqFloorRef = useRef(0);

  useEffect(() => {
    onSessionIdRef.current = onSessionId;
  }, [onSessionId]);

  useEffect(() => {
    onLinkActivatedRef.current = onLinkActivated;
  }, [onLinkActivated]);

  useEffect(() => {
    onIoRef.current = onIo;
  }, [onIo]);

  useEffect(() => {
    onCwdChangeRef.current = onCwdChange;
  }, [onCwdChange]);

  useEffect(() => {
    if (cwd) {
      cwdRef.current = cwd;
    }
  }, [cwd]);

  useEffect(() => {
    sessionIdRef.current = sessionId ?? null;
  }, [sessionId]);

  const disposeWebglAddon = useCallback(() => {
    if (webglAddonRef.current) {
      webglAddonRef.current.dispose();
      webglAddonRef.current = null;
    }
  }, []);

  const attachWebglAddon = useCallback((terminal: Terminal) => {
    const container = containerElRef.current;
    if (webglAddonRef.current) {
      webglAddonRef.current.touch();
      return webglAddonRef.current;
    }
    if (
      !isVisibleRef.current ||
      !container ||
      !hasLiveTerminalElement(terminal, container) ||
      !hasUsableTerminalContainer(container) ||
      document.documentElement.dataset.gpuMode === 'software'
    ) {
      return null;
    }
    try {
      let handle: PooledWebglAddon | null = null;
      handle = acquirePooledWebglAddon({
        isVisible: () => isVisibleRef.current,
        onLost: () => {
          if (webglAddonRef.current === handle) {
            webglAddonRef.current = null;
          }
        },
      });
      try {
        terminal.loadAddon(handle.addon);
        webglAddonRef.current = handle;
        return handle;
      } catch {
        handle.dispose();
        return null;
      }
    } catch {
      // Fall back cleanly to xterm's default DOM renderer when WebGL is unavailable.
      return null;
    }
  }, []);

  const restorePendingScroll = useCallback(
    (terminal: Terminal, container: HTMLElement) => {
      const savedScroll = savedScrollRef.current;
      if (!savedScroll || !hasUsableTerminalContainer(container)) {
        return false;
      }
      savedScrollRef.current = null;
      try {
        if (savedScroll.atBottom) {
          terminal.scrollToBottom?.();
        } else {
          terminal.scrollToLine?.(savedScroll.viewportY);
        }
        terminal.refresh(0, Math.max(0, terminal.rows - 1));
      } catch {
        // Terminal may be mid-dispose or hidden.
      }
      return true;
    },
    []
  );

  const disposeView = useCallback(
    (options?: { preserveInput?: boolean }) => {
      initializeVersionRef.current += 1;

      if (pendingInitObserverRef.current) {
        pendingInitObserverRef.current.disconnect();
        pendingInitObserverRef.current = null;
      }
      if (pendingInitFrameRef.current !== null) {
        window.cancelAnimationFrame(pendingInitFrameRef.current);
        pendingInitFrameRef.current = null;
      }
      if (resizeFitFrameRef.current !== null) {
        window.cancelAnimationFrame(resizeFitFrameRef.current);
        resizeFitFrameRef.current = null;
      }

      if (resizeObserverRef.current) {
        resizeObserverRef.current.disconnect();
        resizeObserverRef.current = null;
      }

      if (resizeTimerRef.current !== null) {
        clearTimeout(resizeTimerRef.current);
        resizeTimerRef.current = null;
      }

      if (unlistenRef.current) {
        unlistenRef.current();
        unlistenRef.current = null;
      }

      if (exitUnlistenRef.current) {
        exitUnlistenRef.current();
        exitUnlistenRef.current = null;
      }

      if (themeUnlistenRef.current) {
        themeUnlistenRef.current();
        themeUnlistenRef.current = null;
      }

      if (themeObserverRef.current) {
        themeObserverRef.current.disconnect();
        themeObserverRef.current = null;
      }

      if (inputSubscriptionRef.current) {
        inputSubscriptionRef.current.dispose();
        inputSubscriptionRef.current = null;
      }

      disposeWebglAddon();

      if (terminalRef.current) {
        terminalRef.current.dispose();
        terminalRef.current = null;
      }

      if (!options?.preserveInput) {
        pendingInputRef.current = '';
      }
      writeQueueRef.current?.dispose();
      writeQueueRef.current = null;
      snapshotSeqFloorRef.current = 0;
      savedScrollRef.current = null;
      fitAddonRef.current = null;
      errorRef.current = null;
      terminalOpenedRef.current = false;
    },
    [disposeWebglAddon]
  );

  const enqueueTerminalInput = useCallback((data: string) => {
    if (data === '\x1b[I' || data === '\x1b[O') {
      return;
    }
    webglAddonRef.current?.touch();
    onIoRef.current?.({ type: 'input', data });
    const queue = writeQueueRef.current;
    if (queue && sessionIdRef.current) {
      queue.enqueue(data);
      return;
    }
    pendingInputRef.current += data;
  }, []);

  useLayoutEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      disposeView();
    };
  }, [disposeView]);

  const initialize = useCallback(
    async (container: HTMLDivElement) => {
      if (!workspaceId || !enabled) return;

      disposeView({ preserveInput: true });

      if (!mountedRef.current) return;
      errorRef.current = null;
      setErrorState((current) => (current === null ? current : null));

      const initializeVersion = initializeVersionRef.current + 1;
      initializeVersionRef.current = initializeVersion;

      const terminal = new Terminal({
        cursorBlink: !readOnly,
        fontSize: 13,
        fontFamily: readMonoFont(),
        theme: getTerminalTheme(),
        scrollback: 5000,
        convertEol: true,
        allowProposedApi: true,
        disableStdin: readOnly,
      });
      terminalRef.current = terminal;

      const isCurrentInitialization = () =>
        mountedRef.current &&
        initializeVersionRef.current === initializeVersion &&
        terminalRef.current === terminal &&
        containerElRef.current === container &&
        terminalOpenedRef.current &&
        hasLiveTerminalElement(terminal, container);

      const fitAddon = new FitAddon();
      fitAddonRef.current = fitAddon;
      terminal.loadAddon(fitAddon);
      terminal.loadAddon(
        new WebLinksAddon((event, uri) => {
          event.preventDefault();
          onLinkActivatedRef.current?.(uri);
        })
      );

      terminal.open(container);
      terminalOpenedRef.current = true;

      const localWebglHandle = attachWebglAddon(terminal);

      if (!readOnly) {
        // Capture input as soon as xterm is interactive. PTY creation/reattach
        // can still be in flight at this point; enqueueTerminalInput retains
        // those keystrokes until sessionIdRef is ready instead of dropping the
        // fast typeahead before onData is registered.
        inputSubscriptionRef.current = attachTerminalInput(
          terminal,
          enqueueTerminalInput
        );
      }

      const applyCurrentTheme = () => {
        const term = terminalRef.current;
        const activeContainer = containerElRef.current;
        if (!term || !activeContainer) {
          return;
        }

        // Assigning `options.theme` synchronously drives xterm's
        // onDimensionsChange -> Viewport.syncScrollArea, and refresh() schedules
        // the same on a RAF. Both read RenderService.dimensions, which throws
        // ("Cannot read properties of undefined (reading 'dimensions')") when the
        // terminal sits in the hidden/zero-size Dockview panel (renderer never
        // sized) or is mid-dispose. Only touch it once it is open and on-screen.
        if (
          !terminalOpenedRef.current ||
          !hasUsableTerminalContainer(activeContainer) ||
          !hasLiveTerminalElement(term, activeContainer)
        ) {
          return;
        }

        try {
          term.options.theme = getTerminalTheme();
          // The documentElement style MutationObserver below also fires when the
          // --font-mono token changes (P3-2 picker), so keep the font in sync here.
          const font = readMonoFont();
          const fontChanged = term.options.fontFamily !== font;
          if (fontChanged) {
            term.options.fontFamily = font;
          }
          term.refresh(0, Math.max(0, term.rows - 1));
          // A font swap changes glyph cell metrics; re-fit so cols/rows and the
          // PTY winsize track the new advance width (otherwise columns clip or a
          // gap appears until the next resize).
          if (fontChanged && fitAddonRef.current) {
            fitTerminalIfReady(fitAddonRef.current, term, activeContainer);
          }
        } catch {
          // Panel may be mid-layout, hidden, or disposing.
        }
      };

      applyCurrentTheme();

      let localUnlisten: UnlistenFn | null = null;
      let localExitUnlisten: UnlistenFn | null = null;
      let localThemeUnlisten: UnlistenFn | null = null;

      const cleanupLocalListeners = (includeTheme = false) => {
        if (localUnlisten) {
          const fn = localUnlisten;
          localUnlisten = null;
          fn();
          if (unlistenRef.current === fn) {
            unlistenRef.current = null;
          }
        }
        if (localExitUnlisten) {
          const fn = localExitUnlisten;
          localExitUnlisten = null;
          fn();
          if (exitUnlistenRef.current === fn) {
            exitUnlistenRef.current = null;
          }
        }
        if (includeTheme && localThemeUnlisten) {
          const fn = localThemeUnlisten;
          localThemeUnlisten = null;
          fn();
          if (themeUnlistenRef.current === fn) {
            themeUnlistenRef.current = null;
          }
        }
      };

      backendListen<{ theme: string }>('theme-changed', () => {
        applyCurrentTheme();
      })
        .then((unlisten) => {
          if (!isCurrentInitialization()) {
            unlisten();
            return;
          }
          localThemeUnlisten = unlisten;
          themeUnlistenRef.current = unlisten;
        })
        .catch(() => undefined);

      const themeObserver = new MutationObserver(() => {
        applyCurrentTheme();
      });
      themeObserver.observe(document.documentElement, {
        attributes: true,
        attributeFilter: ['class', 'style'],
      });
      const legacyScope = document.querySelector('.legacy-design');
      if (legacyScope) {
        themeObserver.observe(legacyScope, {
          attributes: true,
          attributeFilter: ['class', 'style'],
        });
      }
      window.addEventListener(COLOR_THEME_CHANGED_EVENT, applyCurrentTheme);
      themeObserverRef.current = {
        disconnect: () => {
          themeObserver.disconnect();
          window.removeEventListener(
            COLOR_THEME_CHANGED_EVENT,
            applyCurrentTheme
          );
        },
      };

      terminal.attachCustomKeyEventHandler((event) => {
        if (!shouldCopyTerminalSelection(event, terminal.hasSelection())) {
          return true;
        }

        const selection = terminal.getSelection();
        if (!selection) {
          return true;
        }

        event.preventDefault();
        event.stopPropagation();
        void writeTextToClipboard(selection);
        return false;
      });

      fitTerminalIfReady(fitAddon, terminal, container);

      type HostTerminalSnapshot = {
        alive: boolean;
        data: string;
        seq: number;
      };

      const writeOutput = (base64: string, seq: number) => {
        if (seq > 0 && seq <= snapshotSeqFloorRef.current) {
          return;
        }
        try {
          const bytes = decodeBase64ToBytes(base64);
          if (!bytes) {
            console.warn('Failed to decode terminal output chunk as base64');
            return;
          }
          terminal.write(bytes);
          const decodedText = sharedTextDecoder.decode(bytes);
          onIoRef.current?.({
            type: 'output',
            data: decodedText,
          });
          const detectedCwd = extractTerminalCwd(decodedText);
          if (detectedCwd && detectedCwd !== cwdRef.current) {
            cwdRef.current = detectedCwd;
            onCwdChangeRef.current?.(detectedCwd);
          }
        } catch (error) {
          console.warn('Failed to write terminal output:', error);
        }
      };

      const attachListener = async (currentSessionId: string) => {
        cleanupLocalListeners(false);
        let replayBuffer: Array<{ data: string; seq: number }> | null = [];
        let replayBufferBytes = 0;
        const unlisten = await backendListen<unknown>(
          `terminal-output:${currentSessionId}`,
          (payload) => {
            if (
              !isCurrentInitialization() ||
              sessionIdRef.current !== currentSessionId
            ) {
              return;
            }
            const event = parseTerminalOutputPayload(payload);
            if (!event) {
              return;
            }
            if (replayBuffer) {
              replayBuffer.push(event);
              replayBufferBytes += event.data.length;
              while (
                replayBuffer.length > MAX_REPLAY_BUFFER_CHUNKS ||
                (replayBufferBytes > MAX_REPLAY_BUFFER_BYTES &&
                  replayBuffer.length > 1)
              ) {
                const dropped = replayBuffer.shift();
                if (dropped) {
                  replayBufferBytes -= dropped.data.length;
                }
              }
              return;
            }
            writeOutput(event.data, event.seq);
          }
        );
        if (!isCurrentInitialization()) {
          unlisten();
          return null;
        }
        localUnlisten = unlisten;
        unlistenRef.current = unlisten;
        const unlistenExit = await backendListen(
          `terminal-exit:${currentSessionId}`,
          () => {
            if (!isCurrentInitialization()) {
              return;
            }
            writeQueueRef.current?.dispose();
            try {
              terminal.write('\r\n\x1b[90m[Process exited]\x1b[0m\r\n');
            } catch {
              // Panel may already be disposing.
            }
          }
        );
        if (!isCurrentInitialization()) {
          unlistenExit();
          cleanupLocalListeners(false);
          return null;
        }
        localExitUnlisten = unlistenExit;
        exitUnlistenRef.current = unlistenExit;
        return {
          flushReplay(snapshotSeq: number | null) {
            const buffered = replayBuffer ?? [];
            replayBuffer = null;
            replayBufferBytes = 0;
            if (!isCurrentInitialization()) {
              return;
            }
            if (
              snapshotSeq != null &&
              snapshotSeq > snapshotSeqFloorRef.current
            ) {
              snapshotSeqFloorRef.current = snapshotSeq;
            }
            for (const event of buffered) {
              writeOutput(event.data, event.seq);
            }
          },
        };
      };

      let spawnedNewSession = false;
      const spawnSession = async (sessionId: string) => {
        if (!isCurrentInitialization()) {
          return false;
        }
        await backendCall<string>('create_terminal', {
          workspaceId,
          cols: terminal.cols,
          rows: terminal.rows,
          shell: shell || null,
          sessionId,
          cwd: cwdRef.current || null,
        });
        spawnedNewSession = true;
        return isCurrentInitialization();
      };

      let resolvedSessionId = sessionIdRef.current;
      let outputPump: Awaited<ReturnType<typeof attachListener>> = null;

      const bailOutStale = () => {
        if (spawnedNewSession && resolvedSessionId) {
          void backendCall('close_terminal', {
            sessionId: resolvedSessionId,
          }).catch(() => {});
        }
        if (terminalRef.current === terminal) {
          disposeView();
        } else {
          cleanupLocalListeners(true);
          localWebglHandle?.dispose();
          try {
            terminal.dispose();
          } catch {
            // Terminal may already be disposed.
          }
        }
      };

      try {
        if (resolvedSessionId) {
          outputPump = await attachListener(resolvedSessionId);
          if (!isCurrentInitialization() || !outputPump) {
            bailOutStale();
            return;
          }
          const snapshot = await backendCall<HostTerminalSnapshot>(
            'terminal_snapshot',
            { sessionId: resolvedSessionId }
          ).catch(() => null);
          if (!isCurrentInitialization()) {
            bailOutStale();
            return;
          }
          if (snapshot?.alive) {
            if (snapshot.data) {
              writeOutput(snapshot.data, 0);
            }
            outputPump.flushReplay(snapshot.seq);
            await backendCall<string>('attach_terminal', {
              sessionId: resolvedSessionId,
            });
            if (!isCurrentInitialization()) {
              bailOutStale();
              return;
            }
          } else {
            try {
              const stillCurrent = await spawnSession(resolvedSessionId);
              if (!stillCurrent) {
                bailOutStale();
                return;
              }
              outputPump.flushReplay(null);
            } catch {
              if (!isCurrentInitialization()) {
                bailOutStale();
                return;
              }
              outputPump.flushReplay(null);
              cleanupLocalListeners(false);
              resolvedSessionId = crypto.randomUUID();
              sessionIdRef.current = resolvedSessionId;
              outputPump = await attachListener(resolvedSessionId);
              if (!isCurrentInitialization() || !outputPump) {
                bailOutStale();
                return;
              }
              const stillCurrent = await spawnSession(resolvedSessionId);
              if (!stillCurrent) {
                bailOutStale();
                return;
              }
              outputPump.flushReplay(null);
            }
          }
        } else {
          if (!isCurrentInitialization()) {
            bailOutStale();
            return;
          }
          resolvedSessionId = crypto.randomUUID();
          sessionIdRef.current = resolvedSessionId;
          outputPump = await attachListener(resolvedSessionId);
          if (!isCurrentInitialization() || !outputPump) {
            bailOutStale();
            return;
          }
          const stillCurrent = await spawnSession(resolvedSessionId);
          if (!stillCurrent) {
            bailOutStale();
            return;
          }
          outputPump.flushReplay(null);
        }
      } catch (err) {
        if (!isCurrentInitialization()) {
          bailOutStale();
          return;
        }
        cleanupLocalListeners(false);

        const message = err instanceof Error ? err.message : String(err);
        errorRef.current = message;
        setErrorState(message);
        terminal.writeln(
          `\r\n\x1b[31mFailed to initialize terminal for ${tabId}: ${message}\x1b[0m`
        );
        return;
      }

      if (!isCurrentInitialization() || !resolvedSessionId) {
        bailOutStale();
        return;
      }

      sessionIdRef.current = resolvedSessionId;
      onSessionIdRef.current?.(resolvedSessionId);

      if (!readOnly) {
        const queue = createWriteQueue(async (data) => {
          const sessionId = sessionIdRef.current;
          if (!sessionId) {
            throw new Error('terminal session is not ready');
          }
          await backendCall('write_terminal', {
            sessionId,
            data: encodeBase64(data),
          });
        });
        writeQueueRef.current = queue;
        if (pendingInputRef.current) {
          queue.enqueue(pendingInputRef.current);
          pendingInputRef.current = '';
        }
      }

      let lastSize: { cols: number; rows: number } | null = null;
      terminal.onResize(({ cols, rows }) => {
        if (
          !isVisibleRef.current ||
          !isCurrentInitialization() ||
          !sessionIdRef.current
        ) {
          return;
        }
        if (lastSize && lastSize.cols === cols && lastSize.rows === rows) {
          return;
        }
        lastSize = { cols, rows };
        if (resizeTimerRef.current !== null) {
          clearTimeout(resizeTimerRef.current);
        }
        resizeTimerRef.current = setTimeout(() => {
          resizeTimerRef.current = null;
          if (!isVisibleRef.current || !isCurrentInitialization()) {
            return;
          }
          const sessionId = sessionIdRef.current;
          if (!sessionId) {
            return;
          }
          backendCall('resize_terminal', {
            sessionId,
            cols,
            rows,
          }).catch((err) => {
            console.error('Failed to resize terminal:', err);
          });
        }, 50);
      });

      const resizeObserver = new ResizeObserver(() => {
        if (!isVisibleRef.current) {
          return;
        }
        if (resizeFitFrameRef.current !== null) {
          return;
        }
        resizeFitFrameRef.current = window.requestAnimationFrame(() => {
          resizeFitFrameRef.current = null;
          if (!isVisibleRef.current) {
            return;
          }
          if (fitAddonRef.current && isCurrentInitialization()) {
            attachWebglAddon(terminal);
            fitTerminalIfReady(fitAddonRef.current, terminal, container);
            restorePendingScroll(terminal, container);
          }
        });
      });
      observeTerminalFit(resizeObserver, container);
      resizeObserverRef.current = resizeObserver;
      errorRef.current = null;
    },
    [
      workspaceId,
      enabled,
      shell,
      tabId,
      readOnly,
      disposeView,
      attachWebglAddon,
      restorePendingScroll,
      enqueueTerminalInput,
    ]
  );

  useLayoutEffect(() => {
    const wasVisible = prevVisibleRef.current;
    prevVisibleRef.current = isVisible;
    isVisibleRef.current = isVisible;
    const terminal = terminalRef.current;
    if (!isVisible) {
      if (resizeFitFrameRef.current !== null) {
        window.cancelAnimationFrame(resizeFitFrameRef.current);
        resizeFitFrameRef.current = null;
      }
      if (resizeTimerRef.current !== null) {
        clearTimeout(resizeTimerRef.current);
        resizeTimerRef.current = null;
      }
      if (wasVisible && terminal && terminalOpenedRef.current) {
        const activeBuffer = terminal.buffer?.active;
        if (activeBuffer) {
          savedScrollRef.current = {
            atBottom: activeBuffer.viewportY >= activeBuffer.baseY,
            viewportY: activeBuffer.viewportY,
          };
        }
      }
      disposeWebglAddon();
      return;
    }
    if (!terminal || !terminalOpenedRef.current) {
      return;
    }
    const container = containerElRef.current;
    if (!container || !hasLiveTerminalElement(terminal, container)) {
      return;
    }
    attachWebglAddon(terminal);
    if (fitAddonRef.current) {
      fitTerminalIfReady(fitAddonRef.current, terminal, container);
    }
    if (!wasVisible) {
      const restored = restorePendingScroll(terminal, container);
      if (!restored && hasUsableTerminalContainer(container)) {
        try {
          terminal.refresh(0, Math.max(0, terminal.rows - 1));
        } catch {
          // Terminal may be mid-dispose or hidden.
        }
      }
    }
  }, [isVisible, attachWebglAddon, disposeWebglAddon, restorePendingScroll]);

  const initializeWhenReady = useCallback(
    (container: HTMLDivElement) => {
      if (!workspaceId || !enabled || !mountedRef.current) {
        return;
      }

      if (hasUsableTerminalContainer(container)) {
        void initialize(container);
        return;
      }

      if (pendingInitObserverRef.current) {
        pendingInitObserverRef.current.disconnect();
        pendingInitObserverRef.current = null;
      }
      if (pendingInitFrameRef.current !== null) {
        window.cancelAnimationFrame(pendingInitFrameRef.current);
        pendingInitFrameRef.current = null;
      }

      const tryInitialize = () => {
        pendingInitFrameRef.current = null;
        if (
          !mountedRef.current ||
          !workspaceId ||
          !enabled ||
          containerElRef.current !== container
        ) {
          pendingInitObserverRef.current?.disconnect();
          pendingInitObserverRef.current = null;
          return;
        }

        if (hasUsableTerminalContainer(container)) {
          pendingInitObserverRef.current?.disconnect();
          pendingInitObserverRef.current = null;
          void initialize(container);
        }
      };

      pendingInitObserverRef.current = new ResizeObserver(tryInitialize);
      pendingInitObserverRef.current.observe(container);
      pendingInitFrameRef.current = window.requestAnimationFrame(tryInitialize);
    },
    [enabled, initialize, workspaceId]
  );

  useLayoutEffect(() => {
    const container = containerElRef.current;
    if (!container || !workspaceId || !enabled) {
      return;
    }

    // The callback ref initializes synchronously during the same commit. Do
    // not start a second PTY from the layout effect while that initialization
    // (or its zero-size readiness observer) is already active.
    if (
      terminalRef.current ||
      pendingInitObserverRef.current ||
      pendingInitFrameRef.current !== null
    ) {
      return;
    }

    initializeWhenReady(container);
  }, [workspaceId, enabled, shell, readOnly, initializeWhenReady]);

  const containerRef = useCallback(
    (element: HTMLDivElement | null) => {
      if (element && element !== containerElRef.current) {
        containerElRef.current = element;
        initializeWhenReady(element);
      } else if (!element && containerElRef.current) {
        containerElRef.current = null;
        disposeView();
      }
    },
    [disposeView, initializeWhenReady]
  );

  const refit = useCallback(() => {
    const terminal = terminalRef.current;
    const fitAddon = fitAddonRef.current;
    const container = containerElRef.current;
    if (terminal && fitAddon && container && terminalOpenedRef.current) {
      if (isVisibleRef.current && hasLiveTerminalElement(terminal, container)) {
        attachWebglAddon(terminal);
      }
      fitTerminalIfReady(fitAddon, terminal, container);
      if (isVisibleRef.current && hasLiveTerminalElement(terminal, container)) {
        restorePendingScroll(terminal, container);
      }
    }
  }, [attachWebglAddon, restorePendingScroll]);

  return {
    containerRef,
    error: errorState,
    refit,
  };
}
