import { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  AlertCircle,
  Check,
  Copy,
  KeyRound,
  Loader2,
  RefreshCw,
  Shield,
  Terminal,
  Trash2,
} from 'lucide-react';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Skeleton } from '@/components/ui/skeleton';
import {
  getExternalMcpEndpointUrl,
  listMcpOAuthGrants,
  revokeMcpOAuthGrant,
  type McpOAuthGrantSummary,
  type McpOAuthScope,
} from '@/lib/api/mcpOAuth';
import { cn } from '@/lib/utils';

function formatTimestamp(iso: string | null): string | null {
  if (!iso) return null;
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, '0');
  const day = String(date.getDate()).padStart(2, '0');
  const hours = String(date.getHours()).padStart(2, '0');
  const minutes = String(date.getMinutes()).padStart(2, '0');
  return `${year}-${month}-${day} ${hours}:${minutes}`;
}

function scopeBadgeClass(scope: McpOAuthScope): string {
  switch (scope) {
    case 'mcp:full':
      return 'border-destructive/30 bg-destructive/10 text-destructive';
    case 'mcp:operate':
      return 'border-warning/40 bg-warning/15 text-foreground';
    case 'mcp:read':
    default:
      return 'border-border bg-[var(--surface-control)] text-muted-foreground';
  }
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

async function copyText(text: string): Promise<boolean> {
  if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // Fall through to execCommand fallback.
    }
  }
  if (typeof document !== 'undefined') {
    const textarea = document.createElement('textarea');
    textarea.value = text;
    textarea.setAttribute('readonly', 'true');
    textarea.style.position = 'fixed';
    textarea.style.opacity = '0';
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
  return false;
}

export interface ExternalMcpOAuthSectionProps {
  origin?: string;
}

export function ExternalMcpOAuthSection({
  origin,
}: ExternalMcpOAuthSectionProps) {
  const { t } = useTranslation('settings');
  const endpointUrl = useMemo(
    () => getExternalMcpEndpointUrl(origin),
    [origin]
  );
  const snippets = useMemo(
    () => [
      {
        id: 'claude-code',
        label: t('mcp.externalOAuth.claudeCode'),
        command: `claude mcp add --transport http dimo ${endpointUrl}\nclaude mcp login dimo`,
      },
      {
        id: 'codex',
        label: t('mcp.externalOAuth.codex'),
        command: `codex mcp add dimo --url ${endpointUrl}\ncodex mcp login dimo`,
      },
    ],
    [endpointUrl, t]
  );

  const [grants, setGrants] = useState<McpOAuthGrantSummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [revokingId, setRevokingId] = useState<string | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);

  const loadGrants = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const list = await listMcpOAuthGrants();
      setGrants(list.filter((grant) => grant.active && !grant.revoked_at));
    } catch (cause) {
      setError(
        t('mcp.externalOAuth.loadFailed', { message: errorMessage(cause) })
      );
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    void loadGrants();
  }, [loadGrants]);

  useEffect(() => {
    if (!copiedId) return undefined;
    const timer = window.setTimeout(() => setCopiedId(null), 1_800);
    return () => window.clearTimeout(timer);
  }, [copiedId]);

  const handleCopy = async (id: string, text: string) => {
    const ok = await copyText(text);
    if (ok) {
      setCopiedId(id);
    }
  };

  const handleRevoke = async (grantId: string) => {
    setRevokingId(grantId);
    setError(null);
    try {
      await revokeMcpOAuthGrant(grantId);
      setGrants((current) =>
        current.filter((grant) => grant.grant_id !== grantId)
      );
    } catch (cause) {
      setError(
        t('mcp.externalOAuth.revokeFailed', { message: errorMessage(cause) })
      );
    } finally {
      setRevokingId(null);
    }
  };

  return (
    <div
      data-testid="external-mcp-oauth-section"
      className="flex flex-col gap-4 pb-6"
    >
      {/* Endpoint & Client Setup */}
      <section className="settings-surface rounded-xl border border-border bg-card p-4">
        <div className="flex items-center gap-2">
          <KeyRound
            className="h-4 w-4 text-muted-foreground"
            aria-hidden="true"
          />
          <h3 className="text-sm font-semibold text-foreground">
            {t('mcp.externalOAuth.title')}
          </h3>
        </div>

        <div className="mt-3 space-y-3">
          <div className="space-y-1.5">
            <div className="text-xs font-medium text-muted-foreground">
              {t('mcp.externalOAuth.endpointLabel')}
            </div>
            <div className="flex items-center gap-2 rounded-lg border border-border bg-[var(--surface-control)] px-3 py-2">
              <code
                data-testid="external-mcp-endpoint-url"
                className="min-w-0 flex-1 truncate font-mono text-xs text-foreground"
              >
                {endpointUrl}
              </code>
              <Button
                type="button"
                size="sm"
                variant="outline"
                className="h-7 shrink-0 gap-1.5 px-2.5 text-xs"
                aria-label={`${t('mcp.externalOAuth.copy')} ${t('mcp.externalOAuth.endpointLabel')}`}
                onClick={() => void handleCopy('endpoint', endpointUrl)}
              >
                {copiedId === 'endpoint' ? (
                  <>
                    <Check className="h-3.5 w-3.5 text-[hsl(var(--success))]" />
                    {t('mcp.externalOAuth.copied')}
                  </>
                ) : (
                  <>
                    <Copy className="h-3.5 w-3.5" />
                    {t('mcp.externalOAuth.copy')}
                  </>
                )}
              </Button>
            </div>
          </div>

          <div className="space-y-2">
            <div className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
              <Terminal className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{t('mcp.externalOAuth.setupTitle')}</span>
            </div>
            <div className="grid grid-cols-1 gap-2.5 lg:grid-cols-2">
              {snippets.map((snippet) => (
                <div
                  key={snippet.id}
                  data-testid={`external-mcp-snippet-${snippet.id}`}
                  className="flex flex-col gap-2 rounded-lg border border-border bg-[var(--surface-control)] p-3"
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-xs font-medium text-foreground">
                      {snippet.label}
                    </span>
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      className="h-6 gap-1 px-2 text-[11px]"
                      aria-label={`${t('mcp.externalOAuth.copy')} ${snippet.label}`}
                      onClick={() =>
                        void handleCopy(snippet.id, snippet.command)
                      }
                    >
                      {copiedId === snippet.id ? (
                        <>
                          <Check className="h-3 w-3 text-[hsl(var(--success))]" />
                          {t('mcp.externalOAuth.copied')}
                        </>
                      ) : (
                        <>
                          <Copy className="h-3 w-3" />
                          {t('mcp.externalOAuth.copy')}
                        </>
                      )}
                    </Button>
                  </div>
                  <pre className="overflow-x-auto whitespace-pre-wrap break-all rounded-md bg-background/80 px-2.5 py-2 font-mono text-[11px] leading-5 text-foreground">
                    {snippet.command}
                  </pre>
                </div>
              ))}
            </div>
          </div>
        </div>
      </section>

      {/* Active Grants */}
      <section className="settings-surface rounded-xl border border-border bg-card p-4">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Shield
              className="h-4 w-4 text-muted-foreground"
              aria-hidden="true"
            />
            <h3 className="text-sm font-semibold text-foreground">
              {t('mcp.externalOAuth.clientsTitle')}
            </h3>
            <Badge
              variant="secondary"
              data-testid="external-mcp-grants-count"
              className="h-5 px-1.5 text-[11px] tabular-nums"
            >
              {grants.length}
            </Badge>
          </div>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="h-7 gap-1.5 px-2 text-xs"
            disabled={loading}
            onClick={() => void loadGrants()}
          >
            <RefreshCw
              className={cn('h-3.5 w-3.5', loading && 'animate-spin')}
              aria-hidden="true"
            />
            {t('mcp.externalOAuth.refresh')}
          </Button>
        </div>

        {error ? (
          <div className="mt-3">
            <Alert variant="destructive">
              <AlertCircle className="h-4 w-4" />
              <AlertDescription>{error}</AlertDescription>
            </Alert>
          </div>
        ) : null}

        <div className="mt-3">
          {loading ? (
            <div
              role="status"
              aria-busy="true"
              aria-label={t('mcp.externalOAuth.loading')}
              className="space-y-2"
            >
              <Skeleton className="h-12 w-full rounded-lg" />
              <Skeleton className="h-12 w-full rounded-lg" />
            </div>
          ) : grants.length === 0 ? (
            <p className="py-6 text-center text-xs text-muted-foreground">
              {t('mcp.externalOAuth.empty')}
            </p>
          ) : (
            <div className="divide-y divide-border rounded-lg border border-border">
              {grants.map((grant) => {
                const isRevoking = revokingId === grant.grant_id;
                const createdLabel = formatTimestamp(grant.created_at);
                const lastUsedLabel = formatTimestamp(grant.last_used_at);
                return (
                  <div
                    key={grant.grant_id}
                    data-testid={`external-mcp-grant-${grant.grant_id}`}
                    className="flex items-center justify-between gap-3 px-3 py-2.5"
                  >
                    <div className="min-w-0 flex-1 space-y-1">
                      <div className="flex items-center gap-2">
                        <span className="truncate text-xs font-medium text-foreground">
                          {grant.client_name}
                        </span>
                        <span
                          data-testid={`external-mcp-grant-scope-${grant.grant_id}`}
                          className={cn(
                            'inline-flex shrink-0 items-center rounded-full border px-2 py-0.5 font-mono text-[10px] font-medium',
                            scopeBadgeClass(grant.scope)
                          )}
                        >
                          {grant.scope}
                        </span>
                      </div>
                      <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5 text-[11px] text-muted-foreground">
                        <span className="tabular-nums">
                          {t('mcp.externalOAuth.createdAt')}: {createdLabel}
                        </span>
                        <span className="tabular-nums">
                          {t('mcp.externalOAuth.lastUsedAt')}:{' '}
                          {lastUsedLabel ?? t('mcp.externalOAuth.neverUsed')}
                        </span>
                      </div>
                    </div>
                    <Button
                      type="button"
                      size="sm"
                      variant="destructive"
                      className="h-7 shrink-0 gap-1.5 px-2.5 text-xs"
                      disabled={isRevoking}
                      onClick={() => void handleRevoke(grant.grant_id)}
                    >
                      {isRevoking ? (
                        <Loader2 className="h-3.5 w-3.5 animate-spin" />
                      ) : (
                        <Trash2 className="h-3.5 w-3.5" />
                      )}
                      {isRevoking
                        ? t('mcp.externalOAuth.revoking')
                        : t('mcp.externalOAuth.revoke')}
                    </Button>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </section>
    </div>
  );
}
