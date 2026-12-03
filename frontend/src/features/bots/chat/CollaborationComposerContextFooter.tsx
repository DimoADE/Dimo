import { Check, Folder, Laptop, Server, Shield, ShieldOff } from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  resolveComposerPermissionControl,
  type ResolvedComposerPermissionControl,
} from '@/components/tasks/follow-up/ComposerContextFooter';
import { ComposerContextUsageRing } from '@/components/tasks/follow-up/ComposerContextUsageRing';
import type { ComposerContextUsageSummary } from '@/components/tasks/follow-up/composerContextUsage';
import { isDangerousPermissionsMode } from '@/components/tasks/follow-up/SessionModeSelector';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { copyText } from '@/features/bots/lib/botUiUtils';
import { hostClientApi, type HostClientProfile } from '@/lib/api';
import {
  getLastActiveWebHostId,
  listSavedWebHosts,
  subscribeWebHostStore,
  type SavedWebHost,
} from '@/lib/connectivity';
import { isTauriClient } from '@/lib/desktopShell';
import { getBackendTransport, WebTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';
import { savedHostAddress } from '@/pages/settings/savedHostAddress';
import type { BotV2SessionControlsState } from './BotV2SessionSettings';

interface ActiveHostSummary {
  label: string;
  isRemote: boolean;
}

function useReadonlyActiveHost(localFallback: string): ActiveHostSummary {
  const isDesktop = isTauriClient();
  const [connectedProfile, setConnectedProfile] =
    useState<HostClientProfile | null>(null);
  const [webHosts, setWebHosts] = useState<SavedWebHost[]>([]);
  const [activeWebHostId, setActiveWebHostId] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    let stopDesktopListener: (() => void) | undefined;

    const loadDesktop = async () => {
      try {
        const status = await hostClientApi.status();
        if (cancelled) return;
        const connected =
          (status.profiles ?? []).find((profile) => profile.connected) ?? null;
        setConnectedProfile(connected);
      } catch {
        if (!cancelled) setConnectedProfile(null);
      }
    };

    const loadWeb = async () => {
      try {
        const [saved, activeId] = await Promise.all([
          listSavedWebHosts(),
          getLastActiveWebHostId(),
        ]);
        if (cancelled) return;
        setWebHosts(saved);
        setActiveWebHostId(activeId);
      } catch {
        if (!cancelled) {
          setWebHosts([]);
          setActiveWebHostId(null);
        }
      }
    };

    if (isDesktop) {
      void loadDesktop();
      const listenPromise = getBackendTransport().listen?.(
        'host-client-changed',
        () => {
          if (!cancelled) void loadDesktop();
        }
      );
      void listenPromise
        ?.then((unlisten) => {
          if (cancelled) {
            unlisten();
            return;
          }
          stopDesktopListener = unlisten;
        })
        .catch(() => undefined);
      return () => {
        cancelled = true;
        stopDesktopListener?.();
      };
    }

    void loadWeb();
    const unsubscribe = subscribeWebHostStore(() => {
      if (!cancelled) void loadWeb();
    });
    return () => {
      cancelled = true;
      unsubscribe();
    };
  }, [isDesktop]);

  return useMemo(() => {
    if (isDesktop) {
      if (connectedProfile) {
        return {
          label: connectedProfile.name || savedHostAddress(connectedProfile),
          isRemote: true,
        };
      }
      return {
        label: localFallback,
        isRemote: false,
      };
    }

    const transport = getBackendTransport();
    const currentOrigin =
      transport instanceof WebTransport
        ? transport.origin.replace(/\/+$/, '')
        : '';
    const matched =
      (activeWebHostId
        ? webHosts.find((host) => host.id === activeWebHostId)
        : null) ??
      (currentOrigin
        ? webHosts.find(
            (host) =>
              host.origin.replace(/\/+$/, '') === currentOrigin ||
              host.lastGoodOrigin?.replace(/\/+$/, '') === currentOrigin
          )
        : null) ??
      null;

    if (matched) {
      return {
        label: matched.name || matched.origin.replace(/^https?:\/\//, ''),
        isRemote: true,
      };
    }
    if (currentOrigin) {
      return {
        label: currentOrigin.replace(/^https?:\/\//, ''),
        isRemote: true,
      };
    }
    return {
      label: localFallback,
      isRemote: false,
    };
  }, [activeWebHostId, connectedProfile, isDesktop, localFallback, webHosts]);
}

export interface CollaborationComposerContextFooterProps {
  directoryName: string;
  homePath?: string | null;
  contextUsage?: ComposerContextUsageSummary | null;
  showPermission: boolean;
  sessionControls?: BotV2SessionControlsState | null;
  disabled?: boolean;
  testId?: string;
}

export function CollaborationComposerContextFooter({
  directoryName,
  homePath = null,
  contextUsage = null,
  showPermission,
  sessionControls = null,
  disabled = false,
  testId = 'collaboration-composer-context-footer',
}: CollaborationComposerContextFooterProps) {
  const { t } = useTranslation(['bots', 'conversation', 'tasks']);
  const host = useReadonlyActiveHost(
    t('bots:chat.contextFooter.localHost', { defaultValue: 'Local Host' })
  );

  const [copied, setCopied] = useState(false);
  const copiedTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copiedTimerRef.current !== null) {
        window.clearTimeout(copiedTimerRef.current);
      }
    };
  }, []);

  const trimmedHomePath = homePath?.trim() ?? '';
  const trimmedDirName = directoryName.trim();

  const handleCopyPath = useCallback(() => {
    if (!trimmedHomePath) return;
    void copyText(trimmedHomePath).then(() => {
      setCopied(true);
      if (copiedTimerRef.current !== null) {
        window.clearTimeout(copiedTimerRef.current);
      }
      copiedTimerRef.current = window.setTimeout(() => {
        setCopied(false);
        copiedTimerRef.current = null;
      }, 1500);
    });
  }, [trimmedHomePath]);

  const activeModeId =
    sessionControls?.selectedMode ??
    sessionControls?.displaySessionModes.current ??
    null;

  const [dangerousOperationsAllowed, setDangerousOperationsAllowed] = useState(
    () => isDangerousPermissionsMode(activeModeId)
  );

  useEffect(() => {
    if (isDangerousPermissionsMode(activeModeId)) {
      setDangerousOperationsAllowed(true);
    }
  }, [activeModeId]);

  const permissionControl =
    useMemo<ResolvedComposerPermissionControl | null>(() => {
      if (!showPermission || !sessionControls) return null;
      return resolveComposerPermissionControl({
        sessionModes: sessionControls.displaySessionModes,
        selectedMode: sessionControls.selectedMode,
        sessionConfigOptions: sessionControls.displaySessionConfigOptions,
        selectedConfigValues: sessionControls.effectiveConfigOverrides,
        dangerousOperationsAllowed,
        defaultTitle: t('tasks:sessionModeSelector.label', {
          defaultValue: 'Mode',
        }),
      });
    }, [dangerousOperationsAllowed, sessionControls, showPermission, t]);

  const canSelectPermission = Boolean(
    permissionControl &&
      !disabled &&
      sessionControls &&
      permissionControl.choices.length > 1 &&
      (permissionControl.source === 'mode' ||
        Boolean(permissionControl.optionKey))
  );

  const handleSelectPermission = useCallback(
    (value: string) => {
      if (!permissionControl || !sessionControls) return;
      if (permissionControl.source === 'mode') {
        sessionControls.onSelectMode(value);
        return;
      }
      if (permissionControl.optionKey) {
        sessionControls.onSelectConfigOption(permissionControl.optionKey, value);
      }
    },
    [permissionControl, sessionControls]
  );

  const PermissionIcon = permissionControl?.unrestricted ? ShieldOff : Shield;
  const HostIcon = host.isRemote ? Server : Laptop;

  const copyTitle = trimmedHomePath
    ? copied
      ? t('bots:chat.contextFooter.copiedPathTitle', {
          path: trimmedHomePath,
          defaultValue: `Copied: ${trimmedHomePath}`,
        })
      : t('bots:chat.contextFooter.copyPathTitle', {
          path: trimmedHomePath,
          defaultValue: `Click to copy absolute path: ${trimmedHomePath}`,
        })
    : trimmedDirName;

  return (
    <div className="composer-cockpit-footer" data-testid={testId}>
      <div className="composer-cockpit-footer-left">
        <span
          className="composer-cockpit-footer-item"
          data-testid="composer-footer-host"
          title={t('bots:chat.contextFooter.hostReadonlyTitle', {
            host: host.label,
            defaultValue: `Current host (read-only): ${host.label}`,
          })}
        >
          <HostIcon
            className="h-3.5 w-3.5 shrink-0 opacity-80"
            aria-hidden="true"
          />
          <span className="truncate">{host.label}</span>
        </span>

        {trimmedDirName ? (
          trimmedHomePath ? (
            <button
              type="button"
              className="composer-cockpit-footer-trigger composer-cockpit-footer-directory"
              data-testid="composer-footer-directory"
              data-copied={copied ? 'true' : undefined}
              onClick={handleCopyPath}
              title={copyTitle}
              aria-label={t('bots:chat.contextFooter.copyPathAria', {
                name: trimmedDirName,
                defaultValue: `Copy directory path for ${trimmedDirName}`,
              })}
            >
              {copied ? (
                <Check
                  className="h-3.5 w-3.5 shrink-0 text-[var(--status-success-text)]"
                  aria-hidden="true"
                />
              ) : (
                <Folder
                  className="h-3.5 w-3.5 shrink-0 opacity-80"
                  aria-hidden="true"
                />
              )}
              <span className="truncate">{trimmedDirName}</span>
            </button>
          ) : (
            <span
              className="composer-cockpit-footer-item composer-cockpit-footer-directory"
              data-testid="composer-footer-directory"
              title={trimmedDirName}
            >
              <Folder
                className="h-3.5 w-3.5 shrink-0 opacity-80"
                aria-hidden="true"
              />
              <span className="truncate">{trimmedDirName}</span>
            </span>
          )
        ) : null}
      </div>

      {contextUsage || permissionControl ? (
        <div className="composer-cockpit-footer-right">
          {contextUsage ? (
            <ComposerContextUsageRing summary={contextUsage} />
          ) : null}
          {permissionControl ? (
            canSelectPermission ? (
              <DropdownMenu modal={false}>
                <DropdownMenuTrigger asChild>
                  <button
                    type="button"
                    className="composer-cockpit-footer-trigger"
                    data-testid="composer-footer-permission"
                    data-permission-unrestricted={
                      permissionControl.unrestricted ? 'true' : undefined
                    }
                    aria-label={t(
                      'conversation:composerContext.permissionLabel',
                      {
                        mode: permissionControl.activeLabel,
                        defaultValue: `Permission: ${permissionControl.activeLabel}`,
                      }
                    )}
                    title={t('conversation:composerContext.permissionLabel', {
                      mode: permissionControl.activeLabel,
                      defaultValue: `Permission: ${permissionControl.activeLabel}`,
                    })}
                  >
                    <PermissionIcon
                      className="h-3.5 w-3.5 shrink-0 opacity-80"
                      aria-hidden="true"
                    />
                    <span className="truncate">
                      {permissionControl.activeLabel}
                    </span>
                  </button>
                </DropdownMenuTrigger>
                <DropdownMenuContent
                  side="top"
                  align="end"
                  sideOffset={8}
                  className="min-w-[13rem] max-w-[18rem]"
                >
                  <DropdownMenuLabel className="px-2.5 py-1.5 text-[11px] font-semibold uppercase tracking-[0.08em] text-muted-foreground">
                    {permissionControl.title}
                  </DropdownMenuLabel>
                  {permissionControl.choices.map((choice) => {
                    const isActive =
                      choice.value === permissionControl.activeValue;
                    return (
                      <DropdownMenuItem
                        key={choice.value}
                        onSelect={() => handleSelectPermission(choice.value)}
                        title={choice.description ?? undefined}
                      >
                        <span className="min-w-0 flex-1 truncate">
                          {choice.label}
                        </span>
                        {isActive ? (
                          <Check
                            className="h-4 w-4 shrink-0"
                            aria-hidden="true"
                          />
                        ) : null}
                      </DropdownMenuItem>
                    );
                  })}
                  {permissionControl.source === 'mode' &&
                  permissionControl.hasDangerousMode ? (
                    <DropdownMenuItem
                      onSelect={(event) => {
                        event.preventDefault();
                        setDangerousOperationsAllowed((prev) => !prev);
                      }}
                      className="mt-1 border-t border-border/60"
                    >
                      <span className="min-w-0 flex-1 text-muted-foreground">
                        {t(
                          'tasks:sessionModeSelector.allowDangerousOperations',
                          { defaultValue: 'Allow dangerous operations' }
                        )}
                      </span>
                      <span
                        className={cn(
                          'rounded-full px-2 py-0.5 text-[11px] font-semibold',
                          dangerousOperationsAllowed
                            ? 'bg-primary/12 text-primary'
                            : 'bg-muted text-muted-foreground'
                        )}
                      >
                        {dangerousOperationsAllowed
                          ? t('tasks:sessionSettings.on', {
                              defaultValue: 'On',
                            })
                          : t('tasks:sessionSettings.off', {
                              defaultValue: 'Off',
                            })}
                      </span>
                    </DropdownMenuItem>
                  ) : null}
                </DropdownMenuContent>
              </DropdownMenu>
            ) : (
              <span
                className="composer-cockpit-footer-item"
                data-testid="composer-footer-permission"
                data-permission-unrestricted={
                  permissionControl.unrestricted ? 'true' : undefined
                }
                title={t('bots:chat.contextFooter.permissionReadonlyTitle', {
                  mode: permissionControl.activeLabel,
                  defaultValue: `Session permission: ${permissionControl.activeLabel}`,
                })}
              >
                <PermissionIcon
                  className="h-3.5 w-3.5 shrink-0 opacity-80"
                  aria-hidden="true"
                />
                <span className="truncate">
                  {permissionControl.activeLabel}
                </span>
              </span>
            )
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
