import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AppWindow, Maximize2, Minimize2, RotateCw } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import { toast } from '@/components/ui/toast';
import { sessionMcpApi, type SanitizedMcpAppCsp } from '@/lib/api/sessionMcp';
import { cn } from '@/lib/utils';
import {
  buildMcpAppHostContext,
  clampMcpAppHeight,
  isAllowedExternalUrl,
  MCP_APP_DEFAULT_HEIGHT_PX,
  MCP_APP_PROTOCOL_VERSION,
  sanitizeMcpAppHtml,
  type McpAppDescriptor,
} from './mcpAppHost';

export interface McpAppFrameProps {
  descriptor: McpAppDescriptor;
  conversationId?: string | null;
  onSendMessage?: (text: string) => void;
  className?: string;
}

export function McpAppFrame({
  descriptor,
  conversationId,
  onSendMessage,
  className,
}: McpAppFrameProps) {
  const { t } = useTranslation(['conversation', 'common']);
  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const [rawHtml, setRawHtml] = useState<string | null>(
    descriptor.inlineHtml ?? null
  );
  const [csp, setCsp] = useState<SanitizedMcpAppCsp | null>(null);
  const [title, setTitle] = useState<string>(
    descriptor.title || descriptor.resourceUri
  );
  const [loading, setLoading] = useState<boolean>(!descriptor.inlineHtml);
  const [error, setError] = useState<string | null>(null);
  const [heightPx, setHeightPx] = useState<number>(MCP_APP_DEFAULT_HEIGHT_PX);
  const [expanded, setExpanded] = useState<boolean>(false);
  const [reloadNonce, setReloadNonce] = useState<number>(0);

  const loadResource = useCallback(async () => {
    if (descriptor.inlineHtml && reloadNonce === 0) {
      setRawHtml(descriptor.inlineHtml);
      setLoading(false);
      setError(null);
      return;
    }
    if (!descriptor.serverName) {
      if (descriptor.inlineHtml) {
        setRawHtml(descriptor.inlineHtml);
        setLoading(false);
        setError(null);
        return;
      }
      setError(
        t('mcpApp.missingServer', {
          defaultValue: '无法确定 MCP App 所属服务器',
        })
      );
      setLoading(false);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const resource = await sessionMcpApi.readResource({
        serverName: descriptor.serverName,
        resourceUri: descriptor.resourceUri,
        conversationId,
      });
      setRawHtml(resource.html);
      setCsp(resource.csp);
      if (resource.title) {
        setTitle(resource.title);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [
    conversationId,
    descriptor.inlineHtml,
    descriptor.resourceUri,
    descriptor.serverName,
    reloadNonce,
    t,
  ]);

  useEffect(() => {
    void loadResource();
  }, [loadResource]);

  const sanitizedSrcDoc = useMemo(
    () => (rawHtml ? sanitizeMcpAppHtml(rawHtml, csp) : null),
    [csp, rawHtml]
  );

  // JSON-RPC 2.0 postMessage host bridge for MCP Apps (`@modelcontextprotocol/ext-apps`).
  useEffect(() => {
    const handleMessage = (event: MessageEvent) => {
      const targetWindow = iframeRef.current?.contentWindow;
      if (!targetWindow || event.source !== targetWindow) {
        return;
      }
      const msg = event.data;
      if (!msg || typeof msg !== 'object' || msg.jsonrpc !== '2.0') {
        return;
      }
      const method = typeof msg.method === 'string' ? msg.method : null;
      const id = 'id' in msg ? msg.id : undefined;

      const reply = (result: unknown) => {
        if (id === undefined) return;
        targetWindow.postMessage({ jsonrpc: '2.0', id, result }, '*');
      };
      const replyError = (code: number, message: string) => {
        if (id === undefined) return;
        targetWindow.postMessage(
          { jsonrpc: '2.0', id, error: { code, message } },
          '*'
        );
      };

      if (method === 'ui/initialize') {
        reply({
          protocolVersion: MCP_APP_PROTOCOL_VERSION,
          hostInfo: { name: 'Dimo', version: '1.0.0' },
          hostCapabilities: {
            openLinks: {},
            message: onSendMessage ? {} : undefined,
          },
          hostContext: buildMcpAppHostContext(),
        });
        return;
      }

      if (method === 'ui/notifications/initialized') {
        if (descriptor.toolInput !== undefined) {
          targetWindow.postMessage(
            {
              jsonrpc: '2.0',
              method: 'ui/notifications/tool-input',
              params: { arguments: descriptor.toolInput },
            },
            '*'
          );
        }
        if (descriptor.toolResult !== undefined) {
          targetWindow.postMessage(
            {
              jsonrpc: '2.0',
              method: 'ui/notifications/tool-result',
              params: descriptor.toolResult,
            },
            '*'
          );
        }
        return;
      }

      if (method === 'ui/notifications/size-changed') {
        const nextHeight = (msg.params as { height?: unknown } | undefined)
          ?.height;
        if (nextHeight !== undefined) {
          setHeightPx(clampMcpAppHeight(nextHeight));
        }
        return;
      }

      if (method === 'ui/open-link') {
        const url = (msg.params as { url?: unknown } | undefined)?.url;
        if (typeof url === 'string' && isAllowedExternalUrl(url)) {
          window.open(url, '_blank', 'noopener,noreferrer');
          reply({ ok: true });
        } else {
          replyError(-32602, 'Only http:// and https:// links are allowed');
        }
        return;
      }

      if (method === 'ui/message') {
        const content = (msg.params as { content?: unknown } | undefined)
          ?.content;
        const text =
          typeof content === 'string'
            ? content
            : Array.isArray(content)
              ? content
                  .map((c) =>
                    c && typeof c === 'object' && 'text' in c
                      ? String((c as { text: unknown }).text)
                      : ''
                  )
                  .filter(Boolean)
                  .join('\n')
              : '';
        if (text.trim() && onSendMessage) {
          onSendMessage(text.trim());
          reply({ ok: true });
        } else if (text.trim()) {
          toast.info(text.trim());
          reply({ ok: true });
        } else {
          replyError(-32602, 'Empty message payload');
        }
        return;
      }

      if (id !== undefined) {
        replyError(
          -32601,
          `Unsupported MCP App method: ${method ?? 'unknown'}`
        );
      }
    };

    window.addEventListener('message', handleMessage);
    return () => window.removeEventListener('message', handleMessage);
  }, [descriptor.toolInput, descriptor.toolResult, onSendMessage]);

  // Propagate Dimo theme changes into the running MCP App iframe.
  useEffect(() => {
    if (typeof MutationObserver === 'undefined') return;
    const observer = new MutationObserver(() => {
      const targetWindow = iframeRef.current?.contentWindow;
      if (!targetWindow) return;
      targetWindow.postMessage(
        {
          jsonrpc: '2.0',
          method: 'ui/notifications/host-context-changed',
          params: buildMcpAppHostContext(),
        },
        '*'
      );
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['class', 'data-theme'],
    });
    return () => observer.disconnect();
  }, []);

  return (
    <div
      data-testid="mcp-app-frame"
      className={cn(
        'mt-2 overflow-hidden rounded-lg bg-card/80',
        descriptor.prefersBorder && 'border border-border/70',
        expanded && 'fixed inset-6 z-50 flex flex-col bg-card shadow-2xl',
        className
      )}
    >
      <div className="flex items-center justify-between gap-2 border-b border-border/60 bg-muted/30 px-2.5 py-1.5">
        <div className="flex min-w-0 items-center gap-1.5">
          <AppWindow className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
          <span className="truncate text-[12px] font-medium text-foreground">
            {title}
          </span>
          {descriptor.serverName ? (
            <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
              {descriptor.serverName}
            </span>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-1">
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="h-6 w-6"
            title={t('common:buttons.refresh', { defaultValue: '刷新' })}
            onClick={() => setReloadNonce((n) => n + 1)}
          >
            <RotateCw className={cn('h-3 w-3', loading && 'animate-spin')} />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="h-6 w-6"
            title={expanded ? '收起' : '全屏展开'}
            onClick={() => setExpanded((prev) => !prev)}
          >
            {expanded ? (
              <Minimize2 className="h-3 w-3" />
            ) : (
              <Maximize2 className="h-3 w-3" />
            )}
          </Button>
        </div>
      </div>

      {loading ? (
        <div className="flex h-28 items-center justify-center text-xs text-muted-foreground">
          {t('mcpApp.loading', { defaultValue: '正在加载 MCP App 交互视图…' })}
        </div>
      ) : error ? (
        <div className="px-3 py-2.5 text-xs text-destructive">{error}</div>
      ) : sanitizedSrcDoc ? (
        <iframe
          ref={iframeRef}
          title={title}
          sandbox="allow-scripts"
          srcDoc={sanitizedSrcDoc}
          style={{ height: expanded ? '100%' : `${heightPx}px` }}
          className={cn(
            'w-full border-0 bg-background',
            expanded && 'min-h-0 flex-1'
          )}
        />
      ) : null}
    </div>
  );
}
