import { useCallback, useEffect, useState } from 'react';
import { ChevronDown, ChevronRight, Plug, RotateCw, X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';
import {
  sessionMcpApi,
  type SessionMcpServerView,
  type SessionMcpStatusReport,
} from '@/lib/api/sessionMcp';
import { cn } from '@/lib/utils';

export interface SessionMcpTrayProps {
  open: boolean;
  sessionId: string | null | undefined;
  onClose: () => void;
}

function statusDotClass(status: string): string {
  switch (status) {
    case 'connected':
      return 'bg-success';
    case 'needs_auth':
    case 'stopped':
      return 'bg-warning';
    case 'failed':
      return 'bg-destructive';
    default:
      return 'bg-muted-foreground/40';
  }
}

const STATUS_LABEL_KEYS = {
  connected: 'mcpTray.status.connected',
  needs_auth: 'mcpTray.status.needsAuth',
  failed: 'mcpTray.status.failed',
  stopped: 'mcpTray.status.stopped',
  disabled: 'mcpTray.status.disabled',
} as const;

export function SessionMcpTray({
  open,
  sessionId,
  onClose,
}: SessionMcpTrayProps) {
  const { t } = useTranslation(['tasks', 'common']);
  const [report, setReport] = useState<SessionMcpStatusReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pendingKey, setPendingKey] = useState<string | null>(null);
  const [expandedServer, setExpandedServer] = useState<string | null>(null);

  // Auto-close when switching conversations (matching Orca's `/mcp` tray contract).
  useEffect(() => {
    onClose();
  }, [sessionId, onClose]);

  const refresh = useCallback(async () => {
    if (!sessionId) return;
    setLoading(true);
    setError(null);
    try {
      const next = await sessionMcpApi.getStatus(sessionId);
      setReport(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [sessionId]);

  useEffect(() => {
    if (open && sessionId) {
      void refresh();
    }
  }, [open, refresh, sessionId]);

  const handleToggle = useCallback(
    async (server: SessionMcpServerView, enabled: boolean) => {
      if (!sessionId) return;
      setPendingKey(server.name);
      try {
        const next = await sessionMcpApi.toggleServer({
          conversationId: sessionId,
          serverName: server.name,
          enabled,
          pluginId: server.pluginId ?? null,
        });
        setReport(next);
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setPendingKey(null);
      }
    },
    [sessionId]
  );

  const handleReconnect = useCallback(
    async (server: SessionMcpServerView) => {
      if (!sessionId) return;
      setPendingKey(server.name);
      try {
        const next = await sessionMcpApi.reconnectServer({
          conversationId: sessionId,
          serverName: server.name,
          source: server.source,
        });
        setReport(next);
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setPendingKey(null);
      }
    },
    [sessionId]
  );

  if (!open || !sessionId) {
    return null;
  }

  const servers = report?.servers ?? [];

  return (
    <div
      data-testid="session-mcp-tray"
      className="mb-2 overflow-hidden rounded-xl border border-border/80 bg-card/95 shadow-sm backdrop-blur"
    >
      <div className="flex items-center justify-between gap-2 border-b border-border/60 px-3 py-2">
        <div className="flex items-center gap-2">
          <Plug className="h-3.5 w-3.5 text-muted-foreground" />
          <span className="text-xs font-medium text-foreground">
            {t('mcpTray.title')}
          </span>
          {report ? (
            <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] tabular-nums text-muted-foreground">
              {report.connectedCount}/{report.totalCount}
            </span>
          ) : null}
        </div>
        <div className="flex items-center gap-1">
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="h-6 w-6"
            disabled={loading}
            onClick={() => void refresh()}
            title={t('common:buttons.refresh')}
          >
            <RotateCw className={cn('h-3 w-3', loading && 'animate-spin')} />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="h-6 w-6"
            onClick={onClose}
            title={t('common:buttons.close')}
          >
            <X className="h-3.5 w-3.5" />
          </Button>
        </div>
      </div>

      {error ? (
        <div className="px-3 py-2 text-xs text-destructive">{error}</div>
      ) : null}

      {loading && !report ? (
        <div className="px-3 py-4 text-center text-xs text-muted-foreground">
          {t('mcpTray.loading')}
        </div>
      ) : servers.length === 0 ? (
        <div className="px-3 py-4 text-center text-xs text-muted-foreground">
          {t('mcpTray.empty')}
        </div>
      ) : (
        <div className="max-h-56 divide-y divide-border/50 overflow-y-auto">
          {servers.map((server) => {
            const isPending = pendingKey === server.name;
            const isExpanded = expandedServer === server.name;
            const hasTools = server.tools.length > 0;
            return (
              <div
                key={`${server.source}:${server.name}`}
                className="px-3 py-2"
              >
                <div className="flex items-center justify-between gap-2">
                  <button
                    type="button"
                    disabled={!hasTools}
                    onClick={() =>
                      setExpandedServer((cur) =>
                        cur === server.name ? null : server.name
                      )
                    }
                    className="flex min-w-0 flex-1 items-center gap-2 text-left disabled:cursor-default"
                  >
                    <span
                      className={cn(
                        'h-2 w-2 shrink-0 rounded-full',
                        statusDotClass(server.status)
                      )}
                    />
                    <span className="truncate text-xs font-medium text-foreground">
                      {server.displayName}
                    </span>
                    <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                      {server.transport}
                    </span>
                    <span className="shrink-0 text-[11px] text-muted-foreground">
                      {server.status in STATUS_LABEL_KEYS
                        ? t(
                            STATUS_LABEL_KEYS[
                              server.status as keyof typeof STATUS_LABEL_KEYS
                            ]
                          )
                        : server.status}
                    </span>
                    {server.toolCount > 0 ? (
                      <span className="inline-flex shrink-0 items-center gap-0.5 font-mono text-[10px] tabular-nums text-muted-foreground">
                        {isExpanded ? (
                          <ChevronDown className="h-3 w-3" />
                        ) : (
                          <ChevronRight className="h-3 w-3" />
                        )}
                        {server.toolCount} tools
                      </span>
                    ) : null}
                  </button>

                  <div className="flex shrink-0 items-center gap-1.5">
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon"
                      className="h-6 w-6"
                      disabled={isPending}
                      onClick={() => void handleReconnect(server)}
                      title={t('mcpTray.reconnect')}
                    >
                      <RotateCw
                        className={cn('h-3 w-3', isPending && 'animate-spin')}
                      />
                    </Button>
                    <Switch
                      checked={server.enabled}
                      disabled={isPending}
                      onCheckedChange={(checked) =>
                        void handleToggle(server, checked)
                      }
                      aria-label={`Toggle ${server.displayName}`}
                    />
                  </div>
                </div>

                {server.error ? (
                  <p className="mt-1 pl-4 text-[11px] text-destructive">
                    {server.error}
                  </p>
                ) : null}

                {isExpanded && hasTools ? (
                  <div className="mt-1.5 flex flex-wrap gap-1 pl-4">
                    {server.tools.map((tool) => (
                      <span
                        key={tool}
                        className="rounded border border-border/60 bg-muted/50 px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground"
                      >
                        {tool}
                      </span>
                    ))}
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
