import {
  memo,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { QueryClientContext } from '@tanstack/react-query';
import {
  Check,
  Code2,
  Copy,
  ExternalLink,
  Maximize2,
  Minimize2,
  RotateCcw,
  ShieldCheck,
} from 'lucide-react';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import { fileContentKeys } from '@/hooks/useFileContent';
import { useTemporaryFlag } from '@/hooks/useTemporaryFlag';
import { fileTreeApi } from '@/lib/api';
import { buildGeneratedVisualPath } from '@/lib/conversation-rendering/visuals/splitMessageVisualSegments';
import type { VisualCspMode } from '@/lib/conversation-rendering/visuals/visualCsp';
import { inlineLocalVisualImages } from '@/lib/conversation-rendering/visuals/visualImages';
import { buildVisualDocument } from '@/lib/conversation-rendering/visuals/visualShell';
import { writeClipboardViaBridge } from '@/vscode/bridge';
import { useVisualTheme } from './useVisualTheme';
import { VisualSandboxFrame } from './VisualSandboxFrame';

export type InlineVisualBlockProps = {
  code?: string;
  filePath?: string;
  displayPath?: string;
  title?: string;
  workspacePath?: string | null;
  standalone?: boolean;
  onShowSource?: () => void;
};

type PreparedVisualState = {
  html: string;
  cspMode: VisualCspMode;
  staticAllowedLinks: ReadonlySet<string>;
};

type PopoverCapableElement = HTMLElement & {
  showPopover?: () => void;
  hidePopover?: () => void;
};

/**
 * Full-width inline chat visual container:
 * - Lazy-mounts the sandboxed iframe when near the viewport (`IntersectionObserver`)
 *   and keeps it mounted once visible so interactive state survives scrolling.
 * - Reads workspace `.html` files on demand and live-reloads when React Query
 *   invalidates `fileContentKeys`.
 * - Inlines local workspace images as `data:` URIs and automatically switches
 *   CSP to fail-closed `isolated` mode whenever local images are present.
 * - Exposes a hover/focus floating toolbar positioned above the visual frame
 *   (never occluding content) and uses native HTML Popover API (`popover="auto"`)
 *   for zero-reload fullscreen expansion.
 */
export const InlineVisualBlock = memo(function InlineVisualBlock({
  code: suppliedCode,
  filePath: suppliedFilePath,
  displayPath: suppliedDisplayPath,
  title: suppliedTitle,
  workspacePath,
  standalone = true,
  onShowSource,
}: InlineVisualBlockProps) {
  const panelActions = useOptionalPanelActionsContext();
  const queryClient = useContext(QueryClientContext);
  const theme = useVisualTheme();

  const shellRef = useRef<HTMLElement | null>(null);
  const persistedInlineKeyRef = useRef<string | null>(null);
  const [copied, triggerCopied] = useTemporaryFlag(1200);
  const [fullscreen, setFullscreen] = useState(false);
  const [reloadTick, setReloadTick] = useState(0);

  // Lazy mount on scroll-into-view; mount immediately when already within the
  // viewport buffer (or in layout-less test environments), and stay mounted
  // once ever visible so interactive state survives scrolling.
  const [hasBeenVisible, setHasBeenVisible] = useState<boolean>(
    () => typeof IntersectionObserver === 'undefined'
  );

  useEffect(() => {
    if (hasBeenVisible) return;
    const node = shellRef.current;
    if (!node || typeof IntersectionObserver === 'undefined') {
      setHasBeenVisible(true);
      return;
    }

    const rect = node.getBoundingClientRect();
    const viewportHeight = window.innerHeight || 800;
    const isLayoutless =
      rect.width === 0 &&
      rect.height === 0 &&
      rect.top === 0 &&
      rect.bottom === 0;
    const isNearViewport =
      rect.top <= viewportHeight + 240 && rect.bottom >= -240;

    if (isLayoutless || isNearViewport) {
      setHasBeenVisible(true);
      return;
    }

    try {
      const observer = new IntersectionObserver(
        (entries) => {
          if (entries.some((entry) => entry.isIntersecting)) {
            setHasBeenVisible(true);
            observer.disconnect();
          }
        },
        { rootMargin: '240px 0px' }
      );
      if (typeof observer.observe !== 'function') {
        setHasBeenVisible(true);
        return;
      }
      observer.observe(node);
      return () => {
        if (typeof observer.disconnect === 'function') {
          observer.disconnect();
        }
      };
    } catch {
      setHasBeenVisible(true);
      return undefined;
    }
  }, [hasBeenVisible]);

  // Subscribe to React Query fileContentKeys invalidations so edits to a
  // workspace visual `.html` file live-reload automatically.
  useEffect(() => {
    if (!queryClient || !suppliedFilePath || suppliedCode !== undefined) {
      return;
    }
    const targetKey = fileContentKeys.byPath(suppliedFilePath);
    const unsubscribe = queryClient.getQueryCache().subscribe((event) => {
      if (event.type !== 'updated') return;
      const key = event.query.queryKey;
      if (
        Array.isArray(key) &&
        key[0] === targetKey[0] &&
        (key[1] === targetKey[1] || key.length === 1)
      ) {
        setReloadTick((tick) => tick + 1);
      }
    });
    return unsubscribe;
  }, [queryClient, suppliedCode, suppliedFilePath]);

  const resolvedMeta = useMemo(() => {
    if (suppliedFilePath) {
      const display = suppliedDisplayPath ?? suppliedFilePath;
      const fileName = display.split(/[\\/]/).pop() ?? display;
      return {
        filePath: suppliedFilePath,
        displayPath: display,
        title: suppliedTitle ?? fileName,
      };
    }
    const generated = buildGeneratedVisualPath(suppliedCode ?? '', workspacePath);
    return {
      ...generated,
      title: suppliedTitle?.trim() || generated.title,
    };
  }, [
    suppliedCode,
    suppliedDisplayPath,
    suppliedFilePath,
    suppliedTitle,
    workspacePath,
  ]);

  const [loadedFileCode, setLoadedFileCode] = useState<string | null>(null);
  const [fileLoadState, setFileLoadState] = useState<
    'idle' | 'loading' | 'ready' | 'error'
  >(suppliedCode !== undefined ? 'ready' : 'idle');

  useEffect(() => {
    if (suppliedCode !== undefined) {
      setLoadedFileCode(null);
      setFileLoadState('ready');
      return;
    }
    if (!suppliedFilePath || !hasBeenVisible) {
      return;
    }
    let cancelled = false;
    setFileLoadState('loading');
    void fileTreeApi
      .readFile(suppliedFilePath)
      .then((content) => {
        if (!cancelled) {
          setLoadedFileCode(content);
          setFileLoadState('ready');
        }
      })
      .catch(() => {
        if (!cancelled) {
          setFileLoadState('error');
        }
      });
    return () => {
      cancelled = true;
    };
  }, [hasBeenVisible, reloadTick, suppliedCode, suppliedFilePath]);

  const rawHtml = suppliedCode ?? loadedFileCode ?? '';

  // Inline local workspace images (if any) and determine fail-closed CSP mode.
  const [prepared, setPrepared] = useState<PreparedVisualState>(() => ({
    html: rawHtml,
    cspMode: 'standard',
    staticAllowedLinks: new Set<string>(),
  }));

  useEffect(() => {
    if (!hasBeenVisible || !rawHtml || !suppliedFilePath) {
      setPrepared((prev) => {
        if (
          prev.html === rawHtml &&
          prev.cspMode === 'standard' &&
          prev.staticAllowedLinks.size === 0
        ) {
          return prev;
        }
        return {
          html: rawHtml,
          cspMode: 'standard',
          staticAllowedLinks: new Set<string>(),
        };
      });
      return;
    }

    let cancelled = false;
    void inlineLocalVisualImages({
      html: rawHtml,
      htmlFilePath: suppliedFilePath,
      workspacePath,
      loadAsset: (path, maxBytes) => fileTreeApi.readBinaryAsset(path, maxBytes),
    }).then((result) => {
      if (cancelled) return;
      setPrepared({
        html: result.html,
        cspMode: result.hasInlinedLocalImages ? 'isolated' : 'standard',
        staticAllowedLinks: result.staticAllowedLinks,
      });
    });

    return () => {
      cancelled = true;
    };
  }, [hasBeenVisible, rawHtml, suppliedFilePath, workspacePath]);

  // Sync native Popover toggle events (e.g. Escape key closes top-layer popover).
  useEffect(() => {
    const node = shellRef.current;
    if (!node) return;
    const handleToggle = (event: Event) => {
      const nextState = (event as Event & { newState?: string }).newState;
      if (nextState === 'open') {
        setFullscreen(true);
      } else if (nextState === 'closed') {
        setFullscreen(false);
      }
    };
    node.addEventListener('toggle', handleToggle);
    return () => node.removeEventListener('toggle', handleToggle);
  }, []);

  const handleToggleFullscreen = useCallback(() => {
    const node = shellRef.current as PopoverCapableElement | null;
    if (
      node &&
      typeof node.showPopover === 'function' &&
      typeof node.hidePopover === 'function'
    ) {
      try {
        if (fullscreen) {
          node.hidePopover();
          setFullscreen(false);
        } else {
          node.showPopover();
          setFullscreen(true);
        }
        return;
      } catch {
        // Fall through to CSS expanded mode if Popover API rejects.
      }
    }
    setFullscreen((prev) => !prev);
  }, [fullscreen]);

  const ensureInlineFilePersisted = useCallback(async () => {
    const targetPath = resolvedMeta.filePath;
    if (!targetPath) return '';
    if (suppliedCode !== undefined && !suppliedFilePath) {
      const persistenceKey = `${targetPath}\0${suppliedCode}`;
      if (persistedInlineKeyRef.current !== persistenceKey) {
        try {
          const persistedHtml = suppliedCode.trim().startsWith('<')
            ? suppliedCode
            : buildVisualDocument({
                html: suppliedCode,
                channel: 'static',
                cspMode: 'standard',
                theme,
              });
          await fileTreeApi.saveFile(targetPath, persistedHtml);
          persistedInlineKeyRef.current = persistenceKey;
        } catch {
          // Proceed even if persistence is unavailable in mocked/test environments.
        }
      }
    }
    return targetPath;
  }, [resolvedMeta.filePath, suppliedCode, suppliedFilePath, theme]);

  const handleOpenInTab = useCallback(async () => {
    const targetPath = await ensureInlineFilePersisted();
    if (!targetPath) return;
    panelActions?.openFilePreview(targetPath, {
      displayPath: resolvedMeta.displayPath,
      title: resolvedMeta.displayPath,
    });
  }, [ensureInlineFilePersisted, panelActions, resolvedMeta.displayPath]);

  const handleCopyPath = useCallback(async () => {
    const targetPath = await ensureInlineFilePersisted();
    if (!targetPath) return;
    await writeClipboardViaBridge(targetPath);
    triggerCopied();
  }, [ensureInlineFilePersisted, triggerCopied]);

  const handleReload = useCallback(() => {
    setReloadTick((tick) => tick + 1);
  }, []);

  const cacheKey = useMemo(() => {
    const base = suppliedFilePath || resolvedMeta.filePath || resolvedMeta.title;
    return `${base}:${rawHtml.length}`;
  }, [rawHtml.length, resolvedMeta.filePath, resolvedMeta.title, suppliedFilePath]);

  if (fileLoadState === 'error' && !rawHtml.trim()) {
    return (
      <figure
        ref={shellRef}
        className={`conv-visual-shell${standalone ? ' is-standalone' : ''}`}
        data-testid="inline-visual-block"
        data-file-path={resolvedMeta.filePath}
      >
        <div className="conv-visual-status" role="status">
          <span>无法读取视图文件：{resolvedMeta.displayPath}</span>
          <button
            type="button"
            className="conv-visual-action-btn"
            onClick={handleReload}
          >
            <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
            <span>重试</span>
          </button>
        </div>
      </figure>
    );
  }

  return (
    <figure
      ref={shellRef}
      popover="auto"
      className={`conv-visual-shell${standalone ? ' is-standalone' : ''}${fullscreen ? ' is-fullscreen' : ''}`}
      data-testid="inline-visual-block"
      data-file-path={resolvedMeta.filePath}
      data-expanded={fullscreen ? 'true' : 'false'}
      data-csp-mode={prepared.cspMode}
    >
      <div
        className="conv-visual-toolbar"
        role="toolbar"
        aria-label="视图操作栏"
        data-testid="visual-toolbar"
      >
        <div className="conv-visual-toolbar-meta">
          <span className="conv-visual-toolbar-title" title={resolvedMeta.displayPath}>
            {resolvedMeta.title}
          </span>
          {prepared.cspMode === 'isolated' ? (
            <span
              className="conv-visual-isolated-badge"
              title="已内联本地图片，启用严格隔离模式"
              data-testid="visual-isolated-badge"
            >
              <ShieldCheck className="h-3 w-3" aria-hidden="true" />
              <span>隔离</span>
            </span>
          ) : null}
        </div>
        <div className="conv-visual-toolbar-actions">
          {onShowSource ? (
            <button
              type="button"
              className="conv-visual-action-btn"
              onClick={onShowSource}
              title="查看源码"
              aria-label="查看源码"
              data-testid="visual-toggle-source"
            >
              <Code2 className="h-3.5 w-3.5" aria-hidden="true" />
              <span>源码</span>
            </button>
          ) : null}
          {suppliedFilePath ? (
            <button
              type="button"
              className="conv-visual-action-btn"
              onClick={handleReload}
              title="刷新视图"
              aria-label="刷新视图"
              data-testid="visual-reload"
            >
              <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
            </button>
          ) : null}
          <button
            type="button"
            className="conv-visual-action-btn"
            onClick={() => void handleOpenInTab()}
            title="在标签页打开"
            aria-label="在标签页打开"
            data-testid="visual-open-tab"
          >
            <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
          <button
            type="button"
            className={`conv-visual-action-btn${copied ? ' is-active' : ''}`}
            onClick={() => void handleCopyPath()}
            title={copied ? '已复制路径' : '复制绝对路径'}
            aria-label={copied ? '已复制路径' : '复制绝对路径'}
            data-testid="visual-copy-path"
          >
            {copied ? (
              <Check className="h-3.5 w-3.5" aria-hidden="true" />
            ) : (
              <Copy className="h-3.5 w-3.5" aria-hidden="true" />
            )}
          </button>
          <button
            type="button"
            className={`conv-visual-action-btn${fullscreen ? ' is-active' : ''}`}
            onClick={handleToggleFullscreen}
            title={fullscreen ? '退出全屏' : '全屏展开'}
            aria-label={fullscreen ? '退出全屏' : '全屏展开'}
            aria-pressed={fullscreen}
            data-testid="visual-toggle-fullscreen"
          >
            {fullscreen ? (
              <Minimize2 className="h-3.5 w-3.5" aria-hidden="true" />
            ) : (
              <Maximize2 className="h-3.5 w-3.5" aria-hidden="true" />
            )}
          </button>
        </div>
      </div>

      <div className="conv-visual-canvas">
        {!hasBeenVisible || (fileLoadState === 'loading' && !rawHtml) ? (
          <div className="conv-visual-status" role="status">
            正在加载视图...
          </div>
        ) : (
          <VisualSandboxFrame
            html={prepared.html}
            title={resolvedMeta.title || 'HTML 视图'}
            cacheKey={cacheKey}
            cspMode={prepared.cspMode}
            staticAllowedLinks={prepared.staticAllowedLinks}
            theme={theme}
            fullscreen={fullscreen}
            onReloadRequest={suppliedFilePath ? handleReload : undefined}
          />
        )}
      </div>
    </figure>
  );
});
