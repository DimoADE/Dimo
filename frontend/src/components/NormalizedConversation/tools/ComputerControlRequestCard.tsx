import { AppWindow, Ban, Check, Clock, Layers, Monitor, X } from 'lucide-react';
import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { toast } from '@/components/ui/toast';
import type {
  ComputerAccessConfirmMetadata,
  PendingPluginConfirm,
} from '@/lib/api/plugins';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';
import { usePluginConfirmStore } from '@/stores/usePluginConfirmStore';
import { PluginConfirmCard } from '../conversation/PluginConfirmCard';
import type { ToolResultBlock, ToolUseBlock } from '../messageTurnBlocks';
import {
  extractDimoCliToolCall,
  parseDimoCliEnvelope,
} from './dimoCliCardModel';

export interface ParsedComputerControlRequest {
  scope: 'window' | 'app' | 'screen';
  targetId: string | null;
  app: string | null;
  requestedLevel: 'read' | 'control';
  reason: string | null;
}

export interface ParsedComputerControlResult {
  granted: boolean;
  status:
    | 'granted'
    | 'already_granted'
    | 'denied'
    | 'timeout'
    | 'blocked'
    | 'disabled'
    | 'screen_disabled'
    | 'not_found'
    | 'confirm_unavailable'
    | 'error';
  scope?: 'window' | 'app' | 'screen';
  targetId?: string | null;
  appName?: string | null;
  title?: string | null;
  level?: 'read' | 'control' | null;
  downgradedFrom?: string | null;
  message?: string | null;
}

function isComputerControlCliTarget(
  target: ReturnType<typeof extractDimoCliToolCall>
): boolean {
  if (
    !target ||
    target.domain !== 'x' ||
    target.subcommand !== 'request-control'
  ) {
    return false;
  }
  const pluginTarget = target.pluginTarget;
  if (!pluginTarget) return false;
  const hasAccessTargetFlag =
    Boolean(flagString(target.flags, 'target-id')) ||
    Boolean(flagString(target.flags, 'app')) ||
    target.flags.screen === true;
  return hasAccessTargetFlag;
}

export function isComputerControlRequestTool(
  use: ToolUseBlock | null | undefined
): boolean {
  if (!use) return false;
  return isComputerControlCliTarget(extractDimoCliToolCall(use));
}

function flagString(
  flags: Record<string, string | boolean | string[]>,
  key: string
): string | null {
  const value = flags[key];
  if (typeof value === 'string' && value.trim()) return value.trim();
  if (Array.isArray(value)) {
    const last = value[value.length - 1];
    if (typeof last === 'string' && last.trim()) return last.trim();
  }
  return null;
}

export function parseComputerControlRequestFromToolUse(
  use: ToolUseBlock | null | undefined
): ParsedComputerControlRequest | null {
  if (!use) return null;
  const parsed = extractDimoCliToolCall(use);
  if (!isComputerControlCliTarget(parsed) || !parsed) return null;
  const targetId = flagString(parsed.flags, 'target-id');
  const app = flagString(parsed.flags, 'app');
  const screen = parsed.flags.screen === true;
  const rawLevel = flagString(parsed.flags, 'level')?.toLowerCase();
  const requestedLevel: 'read' | 'control' =
    rawLevel === 'read' ? 'read' : 'control';
  const reason = flagString(parsed.flags, 'reason');

  return {
    scope: screen ? 'screen' : app ? 'app' : 'window',
    targetId,
    app,
    requestedLevel,
    reason,
  };
}

export function parseComputerControlResult(
  result: ToolResultBlock | null | undefined
): ParsedComputerControlResult | null {
  if (!result) return null;
  const raw = result.output_preview ?? '';
  const envelope = parseDimoCliEnvelope(raw);
  let payload: Record<string, unknown> | null = null;
  if (envelope && envelope.ok) {
    const data = envelope.data;
    if (data && typeof data === 'object' && !Array.isArray(data)) {
      const rec = data as Record<string, unknown>;
      if (
        rec.result &&
        typeof rec.result === 'object' &&
        !Array.isArray(rec.result)
      ) {
        payload = rec.result as Record<string, unknown>;
      } else {
        payload = rec;
      }
    }
  } else if (envelope && !envelope.ok) {
    return {
      granted: false,
      status: 'error',
      message: envelope.error.message,
    };
  }

  if (!payload) {
    const trimmed = raw.trim();
    if (trimmed.startsWith('{')) {
      try {
        const parsed: unknown = JSON.parse(trimmed);
        if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
          const rec = parsed as Record<string, unknown>;
          payload =
            rec.result &&
            typeof rec.result === 'object' &&
            !Array.isArray(rec.result)
              ? (rec.result as Record<string, unknown>)
              : rec;
        }
      } catch {
        // Ignore unparseable preview.
      }
    }
  }

  if (!payload) {
    return {
      granted: !result.is_error,
      status: result.is_error ? 'error' : 'granted',
    };
  }

  const rawStatus =
    typeof payload.status === 'string' ? payload.status.toLowerCase() : '';
  const granted = payload.granted === true;
  const knownStatuses = new Set([
    'granted',
    'already_granted',
    'denied',
    'timeout',
    'blocked',
    'disabled',
    'screen_disabled',
    'not_found',
    'confirm_unavailable',
  ]);
  const status = (
    knownStatuses.has(rawStatus)
      ? rawStatus
      : granted
        ? 'granted'
        : result.is_error
          ? 'error'
          : 'denied'
  ) as ParsedComputerControlResult['status'];

  const scope =
    payload.scope === 'screen' ||
    payload.scope === 'app' ||
    payload.scope === 'window'
      ? payload.scope
      : undefined;
  const level =
    payload.level === 'read' || payload.level === 'control'
      ? payload.level
      : null;

  return {
    granted,
    status,
    scope,
    targetId: typeof payload.targetId === 'string' ? payload.targetId : null,
    appName: typeof payload.appName === 'string' ? payload.appName : null,
    title: typeof payload.title === 'string' ? payload.title : null,
    level,
    downgradedFrom:
      typeof payload.downgradedFrom === 'string'
        ? payload.downgradedFrom
        : null,
    message: typeof payload.message === 'string' ? payload.message : null,
  };
}

function matchesPendingConfirm(
  pending: PendingPluginConfirm,
  conversationId: string | null | undefined,
  parsed: ParsedComputerControlRequest | null
): boolean {
  const meta =
    pending.metadata as Partial<ComputerAccessConfirmMetadata> | null;
  if (meta?.kind !== 'computer_access') return false;
  if (
    conversationId &&
    pending.conversationId &&
    pending.conversationId !== conversationId
  ) {
    return false;
  }
  if (!parsed) return true;
  if (parsed.scope === 'screen') return meta.scope === 'screen';
  if (parsed.targetId && meta.targetId) {
    return meta.targetId === parsed.targetId;
  }
  if (parsed.app && meta.appName) {
    return (
      meta.appName.toLowerCase().includes(parsed.app.toLowerCase()) ||
      meta.appId?.toLowerCase() === parsed.app.toLowerCase()
    );
  }
  return true;
}

export interface ComputerControlRequestCardProps {
  use: ToolUseBlock;
  result?: ToolResultBlock | null;
  conversationId?: string | null;
}

/**
 * First-class inline timeline card for `dimo x computer request-control`.
 * - While pending: displays the live visual authorization card directly inline
 *   when no composer dock is mounted, or a compact synced status card when the
 *   interactive card is already docked above the composer (no duplicate buttons).
 * - Once resolved: preserves a permanent, scannable authorization record card
 *   showing target window/app, granted level, reason, and outcome badge.
 */
export function ComputerControlRequestCard({
  use,
  result = null,
  conversationId = null,
}: ComputerControlRequestCardProps) {
  const { t } = useTranslation(['conversation', 'dialogs']);
  const transport = useBackendTransport();
  const parsedReq = useMemo(
    () => parseComputerControlRequestFromToolUse(use),
    [use]
  );
  const parsedRes = useMemo(() => parseComputerControlResult(result), [result]);

  const pendingById = usePluginConfirmStore((state) => state.pendingById);
  const resolvingById = usePluginConfirmStore((state) => state.resolvingById);
  const surfaceCounts = usePluginConfirmStore((state) => state.surfaceCounts);
  const resolveConfirm = usePluginConfirmStore((state) => state.resolveConfirm);

  const matchingPending = useMemo(() => {
    if (parsedRes) return null;
    return (
      Object.values(pendingById).find((item) =>
        matchesPendingConfirm(item, conversationId, parsedReq)
      ) ?? null
    );
  }, [conversationId, parsedReq, parsedRes, pendingById]);

  const hasComposerDock = Boolean(
    conversationId && (surfaceCounts[conversationId.trim()] ?? 0) > 0
  );

  // If this turn is rendered outside a composer-docked shell (e.g. worker viewer
  // or standalone timeline) and there is a live pending request, render the full
  // interactive visual window authorization card right inline.
  if (matchingPending && !hasComposerDock) {
    return (
      <PluginConfirmCard
        request={matchingPending}
        resolving={Boolean(resolvingById[matchingPending.requestId])}
        onResolve={(requestId, approved, choice) => {
          void resolveConfirm(transport, requestId, approved, choice)
            .then((accepted) => {
              if (approved && !accepted) {
                toast.error(t('dialogs:pluginConfirm.expired'));
              }
            })
            .catch((error) => {
              toast.error(
                error instanceof Error ? error.message : String(error)
              );
            });
        }}
      />
    );
  }

  const scope = parsedRes?.scope ?? parsedReq?.scope ?? 'window';
  const targetId = parsedRes?.targetId ?? parsedReq?.targetId ?? null;
  const appName = parsedRes?.appName ?? parsedReq?.app ?? null;
  const windowTitle = parsedRes?.title ?? null;
  const effectiveLevel =
    parsedRes?.level ?? parsedReq?.requestedLevel ?? 'control';
  const status = parsedRes ? parsedRes.status : 'pending';

  const targetPrimary =
    scope === 'screen'
      ? t('conversation:computerControlRequest.wholeScreenTitle')
      : appName ||
        windowTitle ||
        targetId ||
        t('conversation:computerControlRequest.title');
  const targetSecondary =
    scope !== 'screen' && appName && windowTitle && windowTitle !== appName
      ? windowTitle
      : null;

  const isGranted = status === 'granted' || status === 'already_granted';
  const isBlocked =
    status === 'blocked' ||
    status === 'disabled' ||
    status === 'screen_disabled' ||
    status === 'not_found' ||
    status === 'confirm_unavailable' ||
    status === 'error';

  const levelText =
    effectiveLevel === 'control'
      ? t('conversation:computerControlRequest.level.control')
      : t('conversation:computerControlRequest.level.read');

  const statusText =
    status === 'pending'
      ? t('conversation:computerControlRequest.status.pending')
      : status === 'granted'
        ? effectiveLevel === 'read'
          ? t('conversation:computerControlRequest.status.grantedRead')
          : t('conversation:computerControlRequest.status.grantedControl')
        : status === 'already_granted'
          ? t('conversation:computerControlRequest.status.alreadyGranted')
          : status === 'denied'
            ? t('conversation:computerControlRequest.status.denied')
            : status === 'timeout'
              ? t('conversation:computerControlRequest.status.timeout')
              : status === 'blocked'
                ? t('conversation:computerControlRequest.status.blocked')
                : status === 'disabled' || status === 'screen_disabled'
                  ? t('conversation:computerControlRequest.status.disabled')
                  : t('conversation:computerControlRequest.status.failed');

  return (
    <div
      role="group"
      aria-label={t('conversation:computerControlRequest.title')}
      data-testid="computer-control-request-card"
      data-status={status}
      className="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--surface-card)] text-card-foreground shadow-2xs"
    >
      <div className="flex items-start gap-3.5 px-4 py-3.5">
        <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border border-[var(--border-subtle)] bg-background text-foreground shadow-2xs">
          {scope === 'screen' ? (
            <Monitor className="h-5 w-5" aria-hidden="true" />
          ) : scope === 'app' ? (
            <Layers className="h-5 w-5" aria-hidden="true" />
          ) : (
            <AppWindow className="h-5 w-5" aria-hidden="true" />
          )}
        </div>

        <div className="min-w-0 flex-1">
          <div className="flex items-center justify-between gap-2">
            <span className="truncate text-xs text-muted-foreground">
              {t('conversation:computerControlRequest.title')} · {levelText}
            </span>

            <span
              data-testid="computer-control-request-status"
              className={cn(
                'inline-flex shrink-0 items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium',
                isGranted
                  ? 'bg-success/15 text-success'
                  : isBlocked
                    ? 'bg-destructive/10 text-destructive'
                    : 'bg-muted text-muted-foreground'
              )}
            >
              {isGranted ? (
                <Check className="h-3 w-3" aria-hidden="true" />
              ) : status === 'pending' || status === 'timeout' ? (
                <Clock className="h-3 w-3" aria-hidden="true" />
              ) : isBlocked ? (
                <Ban className="h-3 w-3" aria-hidden="true" />
              ) : (
                <X className="h-3 w-3" aria-hidden="true" />
              )}
              <span>{statusText}</span>
            </span>
          </div>

          <div className="mt-0.5 truncate text-sm font-semibold text-foreground">
            {targetPrimary}
            {targetSecondary ? (
              <span className="ml-1.5 font-normal text-muted-foreground">
                · {targetSecondary}
              </span>
            ) : null}
          </div>

          {status === 'pending' && hasComposerDock ? (
            <p className="mt-1.5 text-[11px] text-muted-foreground">
              {t('conversation:computerControlRequest.confirmBelowHint')}
            </p>
          ) : null}

          {parsedRes?.message && isBlocked ? (
            <p className="mt-1 text-[11px] text-destructive/90">
              {parsedRes.message}
            </p>
          ) : null}
        </div>
      </div>
    </div>
  );
}
