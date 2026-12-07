import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { RotateCcw, ShieldAlert } from 'lucide-react';
import { useOpenImagePreview } from '@/hooks/useOpenImagePreview';
import { openExternalUrl } from '@/lib/desktopShell';
import {
  newVisualToken,
  type VisualCspMode,
} from '@/lib/conversation-rendering/visuals/visualCsp';
import {
  VISUAL_DEFAULT_HEIGHT_PX,
  VisualHeightGovernor,
  visualHeightCache,
} from '@/lib/conversation-rendering/visuals/visualHeightGovernor';
import {
  VISUAL_FRAME_NAME_PREFIX,
  VISUAL_SANDBOX_FLAGS,
  buildVisualDocument,
  newVisualChannel,
  parseVisualFrameMessage,
  type VisualThemeTokens,
} from '@/lib/conversation-rendering/visuals/visualShell';

const LINK_OPEN_COOLDOWN_MS = 5000;
const PING_TIMEOUT_MS = 400;

export type VisualSandboxFrameProps = {
  html: string;
  title: string;
  cacheKey: string;
  cspMode: VisualCspMode;
  staticAllowedLinks?: ReadonlySet<string>;
  theme: VisualThemeTokens;
  fullscreen?: boolean;
  onReloadRequest?: () => void;
};

function hasRecentUserActivation(): boolean {
  if (typeof navigator === 'undefined') return true;
  const activation = (
    navigator as Navigator & {
      userActivation?: { isActive?: boolean; hasBeenActive?: boolean };
    }
  ).userActivation;
  if (!activation) return true;
  return Boolean(activation.isActive || activation.hasBeenActive);
}

/**
 * Hardened sandboxed `<iframe>` host for chat visuals:
 * - `sandbox="allow-scripts allow-forms"` (never `allow-same-origin` or `allow-popups`)
 * - `referrerPolicy="no-referrer"`
 * - `name="dimo-chat-visual:<128-bit-channel>"` (paired with Electron main-process navigation guard)
 * - Strict `event.source === iframe.contentWindow` + cryptographic channel validation
 * - `VisualHeightGovernor` + LRU remembered height
 * - Load-tripwire (`ping`/`pong` verification on 2nd+ load) that retires hijacked frames
 * - Live theme hot-sync via `postMessage` without reloading `srcDoc`
 * - Mediated external link opening (focus + activation + cooldown + isolated allowlist)
 *   and image click forwarding to Dimo's image preview lightbox
 */
export const VisualSandboxFrame = memo(function VisualSandboxFrame({
  html,
  title,
  cacheKey,
  cspMode,
  staticAllowedLinks,
  theme,
  fullscreen = false,
  onReloadRequest,
}: VisualSandboxFrameProps) {
  const openImagePreview = useOpenImagePreview();
  const iframeRef = useRef<HTMLIFrameElement | null>(null);

  const [reloadNonce, setReloadNonce] = useState(0);
  const [retired, setRetired] = useState(false);

  // Fresh 128-bit channel per document revision or manual reload.
  const channel = useMemo(() => {
    void html;
    void cspMode;
    void reloadNonce;
    return newVisualChannel();
  }, [html, cspMode, reloadNonce]);

  // Snapshot the theme at srcDoc creation time so subsequent theme flips hot-sync
  // via postMessage instead of reloading the iframe and wiping interactive state.
  const latestThemeRef = useRef(theme);
  latestThemeRef.current = theme;

  const srcDoc = useMemo(
    () =>
      buildVisualDocument({
        html,
        channel,
        cspMode,
        theme: latestThemeRef.current,
      }),
    [html, channel, cspMode]
  );

  const initialHeight =
    visualHeightCache.get(cacheKey) ?? VISUAL_DEFAULT_HEIGHT_PX;
  const governorRef = useRef<VisualHeightGovernor>(
    new VisualHeightGovernor(initialHeight)
  );
  const [height, setHeight] = useState<number>(initialHeight);

  const loadCountRef = useRef(0);
  const pendingPingNonceRef = useRef<string | null>(null);
  const pingTimerRef = useRef<number | null>(null);
  const lastLinkOpenAtRef = useRef(0);

  // Reset per-document state whenever channel/srcDoc changes.
  useEffect(() => {
    loadCountRef.current = 0;
    pendingPingNonceRef.current = null;
    if (pingTimerRef.current !== null) {
      window.clearTimeout(pingTimerRef.current);
      pingTimerRef.current = null;
    }
    setRetired(false);
    const cached = visualHeightCache.get(cacheKey) ?? VISUAL_DEFAULT_HEIGHT_PX;
    governorRef.current.reset(cached);
    setHeight(cached);
  }, [cacheKey, channel]);

  // Live theme hot-sync into the already-mounted iframe.
  useEffect(() => {
    const win = iframeRef.current?.contentWindow;
    if (!win || retired) return;
    try {
      win.postMessage(
        {
          type: 'dimo-visual:theme',
          channel,
          theme,
        },
        '*'
      );
    } catch {
      // Ignore detached window errors during teardown.
    }
  }, [channel, retired, theme]);

  // Listen to strictly authenticated messages from THIS iframe only.
  // Attached in useLayoutEffect so fast srcDoc bootstrap messages never race passive effects.
  useLayoutEffect(() => {
    const handleMessage = (event: MessageEvent) => {
      const frameWindow = iframeRef.current?.contentWindow;
      if (!frameWindow || event.source !== frameWindow) {
        return;
      }

      const parsed = parseVisualFrameMessage(event.data, channel);
      if (!parsed) return;

      switch (parsed.type) {
        case 'height': {
          const accepted = governorRef.current.accept(parsed.height);
          if (accepted !== null) {
            visualHeightCache.set(cacheKey, accepted);
            setHeight((prev) => (prev === accepted ? prev : accepted));
          }
          break;
        }
        case 'pong': {
          if (
            pendingPingNonceRef.current &&
            parsed.nonce === pendingPingNonceRef.current
          ) {
            pendingPingNonceRef.current = null;
            if (pingTimerRef.current !== null) {
              window.clearTimeout(pingTimerRef.current);
              pingTimerRef.current = null;
            }
          }
          break;
        }
        case 'open-link': {
          const now = Date.now();
          if (now - lastLinkOpenAtRef.current < LINK_OPEN_COOLDOWN_MS) {
            return;
          }
          if (typeof document !== 'undefined' && !document.hasFocus()) {
            return;
          }
          if (!hasRecentUserActivation()) {
            return;
          }
          if (
            cspMode === 'isolated' &&
            (!staticAllowedLinks || !staticAllowedLinks.has(parsed.href))
          ) {
            return;
          }
          lastLinkOpenAtRef.current = now;
          void openExternalUrl(parsed.href);
          break;
        }
        case 'open-image': {
          openImagePreview({
            imageUrl: parsed.src,
            altText: parsed.alt || title,
          });
          break;
        }
      }
    };

    window.addEventListener('message', handleMessage);
    return () => window.removeEventListener('message', handleMessage);
  }, [cacheKey, channel, cspMode, openImagePreview, staticAllowedLinks, title]);

  // Clean up any pending ping timer on unmount.
  useEffect(() => {
    return () => {
      if (pingTimerRef.current !== null) {
        window.clearTimeout(pingTimerRef.current);
        pingTimerRef.current = null;
      }
    };
  }, []);

  // Load-tripwire: if an unexpected 2nd load occurs (indicating an attempted
  // frame navigation), challenge the frame with a nonce ping; retire if silent.
  const handleIframeLoad = useCallback(() => {
    loadCountRef.current += 1;
    if (loadCountRef.current <= 1) {
      // Push latest theme immediately after initial load in case theme changed
      // between render and load completion.
      try {
        iframeRef.current?.contentWindow?.postMessage(
          {
            type: 'dimo-visual:theme',
            channel,
            theme: latestThemeRef.current,
          },
          '*'
        );
      } catch {
        // Ignore
      }
      return;
    }

    const nonce = newVisualToken();
    pendingPingNonceRef.current = nonce;
    try {
      iframeRef.current?.contentWindow?.postMessage(
        { type: 'dimo-visual:ping', channel, nonce },
        '*'
      );
    } catch {
      setRetired(true);
      return;
    }

    if (pingTimerRef.current !== null) {
      window.clearTimeout(pingTimerRef.current);
    }
    pingTimerRef.current = window.setTimeout(() => {
      if (pendingPingNonceRef.current === nonce) {
        pendingPingNonceRef.current = null;
        setRetired(true);
      }
    }, PING_TIMEOUT_MS);
  }, [channel]);

  const handleManualReload = useCallback(() => {
    setRetired(false);
    setReloadNonce((n) => n + 1);
    onReloadRequest?.();
  }, [onReloadRequest]);

  if (retired) {
    return (
      <div
        className="conv-visual-retired"
        role="alert"
        data-testid="visual-frame-retired"
      >
        <ShieldAlert className="h-4 w-4 shrink-0" aria-hidden="true" />
        <span>检测到异常导航，已暂停该视图渲染</span>
        <button
          type="button"
          className="conv-visual-action-btn"
          onClick={handleManualReload}
        >
          <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
          <span>重新加载</span>
        </button>
      </div>
    );
  }

  return (
    <iframe
      key={channel}
      ref={iframeRef}
      title={title}
      name={`${VISUAL_FRAME_NAME_PREFIX}${channel}`}
      sandbox={VISUAL_SANDBOX_FLAGS}
      referrerPolicy="no-referrer"
      srcDoc={srcDoc}
      onLoad={handleIframeLoad}
      style={fullscreen ? undefined : { height: `${height}px` }}
      className={`conv-visual-frame${fullscreen ? ' is-fullscreen' : ''}`}
      data-testid="visual-sandbox-iframe"
      data-csp-mode={cspMode}
    />
  );
});
