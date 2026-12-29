import {
  AppWindow,
  ChevronDown,
  Clock,
  Eye,
  Hand,
  Layers,
  Monitor,
  ShieldAlert,
  X,
} from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { toast } from '@/components/ui/toast';
import type {
  ComputerAccessConfirmMetadata,
  PendingPluginConfirm,
} from '@/lib/api/plugins';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';
import { usePluginConfirmStore } from '@/stores/usePluginConfirmStore';

function isComputerAccessMetadata(
  value: unknown
): value is ComputerAccessConfirmMetadata {
  return Boolean(
    value &&
      typeof value === 'object' &&
      !Array.isArray(value) &&
      (value as Record<string, unknown>).kind === 'computer_access'
  );
}

function useRemainingSeconds(expiresAtMs?: number): number | null {
  const [remaining, setRemaining] = useState<number | null>(() =>
    typeof expiresAtMs === 'number'
      ? Math.max(0, Math.ceil((expiresAtMs - Date.now()) / 1000))
      : null
  );

  useEffect(() => {
    if (typeof expiresAtMs !== 'number') {
      setRemaining(null);
      return;
    }
    const tick = () => {
      setRemaining(Math.max(0, Math.ceil((expiresAtMs - Date.now()) / 1000)));
    };
    tick();
    const timer = window.setInterval(tick, 1000);
    return () => window.clearInterval(timer);
  }, [expiresAtMs]);

  return remaining;
}

export interface PluginConfirmCardProps {
  request: PendingPluginConfirm;
  resolving?: boolean;
  onResolve: (
    requestId: string,
    approved: boolean,
    choice?: string | null
  ) => void;
  className?: string;
}

/**
 * Interactive in-conversation authorization card for `ui.confirm` requests.
 * Renders a rich visual window/app/screen preview card for computer-access
 * prompts (with optional live thumbnail, target metadata, and Read vs Control
 * choice buttons) and a clean generic confirmation card for other plugins.
 */
export function PluginConfirmCard({
  request,
  resolving = false,
  onResolve,
  className,
}: PluginConfirmCardProps) {
  const { t } = useTranslation(['conversation', 'dialogs']);
  const remainingSecs = useRemainingSeconds(request.expiresAtMs);
  const computerMeta = isComputerAccessMetadata(request.metadata)
    ? request.metadata
    : null;
  const actionOptions =
    Array.isArray(request.options) && request.options.length > 0
      ? request.options
      : null;

  const scopeLabel = computerMeta
    ? computerMeta.scope === 'screen'
      ? t('conversation:computerControlRequest.scope.screen')
      : computerMeta.scope === 'app'
        ? t('conversation:computerControlRequest.scope.app', {
            count: computerMeta.windowCount ?? 1,
          })
        : t('conversation:computerControlRequest.scope.window')
    : null;

  const isControlRequest = computerMeta?.requestedLevel === 'control';

  const targetPrimary = computerMeta
    ? computerMeta.scope === 'screen'
      ? t('conversation:computerControlRequest.wholeScreenTitle')
      : computerMeta.appName ||
        computerMeta.windowTitle ||
        computerMeta.targetId ||
        request.title
    : null;
  const targetSecondary =
    computerMeta &&
    computerMeta.scope !== 'screen' &&
    computerMeta.appName &&
    computerMeta.windowTitle &&
    computerMeta.windowTitle !== computerMeta.appName
      ? computerMeta.windowTitle
      : null;

  const primaryOption = actionOptions
    ? (actionOptions.find((option) => option.style === 'primary') ??
      actionOptions[actionOptions.length - 1])
    : null;
  const secondaryOptions = actionOptions
    ? actionOptions.filter((option) => option.id !== primaryOption?.id)
    : [];
  const primaryLabel =
    primaryOption?.label ||
    request.confirmLabel ||
    t('dialogs:pluginConfirm.allow');
  const denyLabel = request.cancelLabel || t('dialogs:pluginConfirm.deny');

  return (
    <div
      role="region"
      aria-label={request.title}
      data-testid="plugin-confirm-card"
      data-kind={computerMeta ? 'computer_access' : 'generic'}
      data-request-id={request.requestId}
      className={cn(
        'overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--surface-card)] text-card-foreground shadow-2xs',
        className
      )}
    >
      <div className="flex items-center gap-3.5 px-4 py-3">
        {computerMeta?.thumbnailDataUrl ? (
          <img
            src={computerMeta.thumbnailDataUrl}
            alt={targetSecondary || targetPrimary || request.title}
            data-testid="computer-confirm-thumbnail"
            className="h-11 w-16 shrink-0 rounded-lg border border-[var(--border-subtle)] bg-background object-cover shadow-2xs"
          />
        ) : (
          <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border border-[var(--border-subtle)] bg-background text-foreground shadow-2xs">
            {computerMeta ? (
              computerMeta.scope === 'screen' ? (
                <Monitor className="h-5 w-5" aria-hidden="true" />
              ) : computerMeta.scope === 'app' ? (
                <Layers className="h-5 w-5" aria-hidden="true" />
              ) : (
                <AppWindow className="h-5 w-5" aria-hidden="true" />
              )
            ) : (
              <ShieldAlert className="h-5 w-5" aria-hidden="true" />
            )}
          </div>
        )}

        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="truncate text-xs text-muted-foreground">
              {request.title}
            </span>
            {computerMeta?.requestedLevel ? (
              <span
                data-testid="computer-confirm-level-badge"
                className={cn(
                  'inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium',
                  isControlRequest
                    ? 'bg-primary/10 text-primary'
                    : 'bg-muted text-muted-foreground'
                )}
              >
                {isControlRequest ? (
                  <Hand className="h-3 w-3" aria-hidden="true" />
                ) : (
                  <Eye className="h-3 w-3" aria-hidden="true" />
                )}
                {isControlRequest
                  ? t('conversation:computerControlRequest.level.control')
                  : t('conversation:computerControlRequest.level.read')}
              </span>
            ) : null}
            {remainingSecs !== null ? (
              <span className="inline-flex items-center gap-1 rounded-full bg-muted px-2 py-0.5 font-mono text-[11px] tabular-nums text-muted-foreground">
                <Clock className="h-3 w-3" aria-hidden="true" />
                {remainingSecs}s
              </span>
            ) : null}
          </div>

          {computerMeta ? (
            <div className="mt-0.5 flex flex-wrap items-center gap-1.5">
              <span
                data-testid="computer-confirm-target-name"
                className="truncate text-sm font-semibold text-foreground"
              >
                {targetPrimary}
              </span>
              {targetSecondary ? (
                <span
                  title={targetSecondary}
                  className="truncate text-sm font-normal text-muted-foreground"
                >
                  · {targetSecondary}
                </span>
              ) : null}
              {scopeLabel ? (
                <span className="shrink-0 rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                  {scopeLabel}
                </span>
              ) : null}
            </div>
          ) : (
            <>
              <div className="mt-0.5 truncate text-sm font-semibold text-foreground">
                {request.pluginName || request.pluginId}
              </div>
              {request.description ? (
                <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
                  {request.description}
                </p>
              ) : null}
              {request.detail ? (
                <div className="mt-1.5 whitespace-pre-wrap rounded-lg border border-[var(--border-subtle)] bg-muted/30 p-2 font-mono text-[11px] text-foreground">
                  {request.detail}
                </div>
              ) : null}
            </>
          )}
        </div>

        {/* Unified split action button */}
        <div
          className="inline-flex shrink-0 items-stretch"
          role="group"
          aria-label={t('conversation:permissionRequestCard.allowActions')}
        >
          <Button
            type="button"
            size="sm"
            disabled={resolving}
            onClick={() =>
              onResolve(
                request.requestId,
                true,
                primaryOption ? primaryOption.id : null
              )
            }
            className="h-8 rounded-l-full rounded-r-none bg-foreground pl-3.5 pr-3 text-xs font-medium text-background hover:bg-foreground/90"
          >
            {primaryLabel}
          </Button>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button
                type="button"
                size="sm"
                disabled={resolving}
                aria-label={t('conversation:permissionRequestCard.expandAllow')}
                className="h-8 w-8 rounded-l-none rounded-r-full border-l border-l-background/20 bg-foreground px-0 text-background hover:bg-foreground/90"
              >
                <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent
              align="end"
              side="top"
              className="min-w-[144px] p-1"
            >
              {secondaryOptions.map((option) => (
                <DropdownMenuItem
                  key={option.id}
                  disabled={resolving}
                  className="gap-2 px-2.5 py-1.5 text-xs"
                  onSelect={() => onResolve(request.requestId, true, option.id)}
                >
                  <Eye
                    className="h-3.5 w-3.5 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <span>{option.label}</span>
                </DropdownMenuItem>
              ))}
              {secondaryOptions.length > 0 ? <DropdownMenuSeparator /> : null}
              <DropdownMenuItem
                disabled={resolving}
                className="gap-2 px-2.5 py-1.5 text-xs text-destructive focus:text-destructive"
                onSelect={() => onResolve(request.requestId, false, null)}
              >
                <X className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{denyLabel}</span>
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      </div>
    </div>
  );
}

/**
 * Registers `conversationId` as an active conversation surface while mounted
 * and returns whether any plugin confirmations are currently pending for it.
 */
export function useConversationPluginConfirms(
  conversationId?: string | null
): boolean {
  const registerConversationSurface = usePluginConfirmStore(
    (state) => state.registerConversationSurface
  );
  const pendingById = usePluginConfirmStore((state) => state.pendingById);

  useEffect(() => {
    const trimmed = conversationId?.trim();
    if (!trimmed) return undefined;
    return registerConversationSurface(trimmed);
  }, [conversationId, registerConversationSurface]);

  return useMemo(() => {
    const trimmed = conversationId?.trim();
    if (!trimmed) return false;
    return Object.values(pendingById).some(
      (req) => req.conversationId === trimmed
    );
  }, [conversationId, pendingById]);
}

/**
 * Renders pending `ui.confirm` cards scoped to `conversationId`.
 * Also registers `conversationId` as an active surface unless `skipRegister` is set.
 */
export function PluginConfirmStack({
  conversationId,
  skipRegister = false,
  className,
}: {
  conversationId?: string | null;
  skipRegister?: boolean;
  className?: string;
}) {
  const { t } = useTranslation('dialogs');
  const transport = useBackendTransport();
  const pendingById = usePluginConfirmStore((state) => state.pendingById);
  const resolvingById = usePluginConfirmStore((state) => state.resolvingById);
  const registerConversationSurface = usePluginConfirmStore(
    (state) => state.registerConversationSurface
  );
  const resolveConfirm = usePluginConfirmStore((state) => state.resolveConfirm);

  useEffect(() => {
    if (skipRegister) return undefined;
    const trimmed = conversationId?.trim();
    if (!trimmed) return undefined;
    return registerConversationSurface(trimmed);
  }, [conversationId, registerConversationSurface, skipRegister]);

  const matchingRequests = useMemo(() => {
    const trimmed = conversationId?.trim();
    if (!trimmed) return [];
    return Object.values(pendingById)
      .filter((req) => req.conversationId === trimmed)
      .sort((a, b) => (a.createdAtMs ?? 0) - (b.createdAtMs ?? 0));
  }, [conversationId, pendingById]);

  if (matchingRequests.length === 0) return null;

  const handleResolve = (
    requestId: string,
    approved: boolean,
    choice?: string | null
  ) => {
    void resolveConfirm(transport, requestId, approved, choice)
      .then((accepted) => {
        if (approved && !accepted) {
          toast.error(t('pluginConfirm.expired'));
        }
      })
      .catch((error) => {
        toast.error(error instanceof Error ? error.message : String(error));
      });
  };

  return (
    <div
      data-testid="plugin-confirm-stack"
      className={cn('flex flex-col gap-2', className)}
    >
      {matchingRequests.map((request) => (
        <PluginConfirmCard
          key={request.requestId}
          request={request}
          resolving={Boolean(resolvingById[request.requestId])}
          onResolve={handleResolve}
        />
      ))}
    </div>
  );
}
