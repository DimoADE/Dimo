import {
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from 'react';
import { UNSAFE_NavigationContext } from 'react-router-dom';
import { useTranslation } from 'react-i18next';
import {
  Check,
  ChevronDown,
  Laptop,
  Link2,
  Loader2,
  LogOut,
  RefreshCw,
  Server,
  Settings,
  Terminal,
} from 'lucide-react';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import { toast } from '@/components/ui/toast';
import { SshHostConnectPanel } from '@/components/remote/SshHostConnectPanel';
import { extractSshTargetFromProfile } from '@/components/remote/sshHostModel';
import {
  readHostBoundAccounts,
  reconcileRemoteHostAccount,
  resolveProfileBoundAccount,
  subscribeHostBoundAccounts,
  useDimoAccount,
} from '@/features/model-router';
import {
  hostClientApi,
  openSettingsSurface,
  type DiscoveredHost,
  type HostClientProfile,
  type SshTargetInput,
} from '@/lib/api';
import { createPluginControlApi } from '@/lib/api/plugins';
import { backendListen } from '@/lib/backendTransport';
import {
  type AccountDirectoryHost,
  getLastActiveWebHostId,
  inferActiveHostRouteKind,
  listSavedWebHosts,
  requestHostAccessGrant,
  type SavedWebHost,
  subscribeWebHostStore,
  useAccountHostDirectory,
} from '@/lib/connectivity';
import { isTauriClient } from '@/lib/desktopShell';
import {
  getBackendTransport,
  getLocalDesktopTransport,
  WebTransport,
} from '@/lib/transport';
import { cn } from '@/lib/utils';
import {
  localProvisionerSurfaces,
  provisionedHostPayload,
  provisionerForKind,
} from '@/pages/settings/localProvisionerSurfaces';
import {
  savedHostAddress,
  savedHostOrigin,
  savedHostSource,
} from '@/pages/settings/savedHostAddress';
import {
  disconnectWebSession,
  getCurrentWebSessionHostId,
  switchWebHost,
} from '@/WebTransportBootstrap';
import {
  connectAccountDirectoryHost,
  ConnectHostDialog,
  formatHostConnectError,
  isNeedsTokenError,
  routeKindLabel,
  type ConnectDialogSeed,
} from './ConnectHostDialog';

const REMOTE_CLIENT_SETTINGS_PATH = '/settings/web-service?role=client';

function useSafeNavigate(): (path: string) => void {
  const navContext = useContext(UNSAFE_NavigationContext);
  return useCallback(
    (path: string) => {
      if (navContext?.navigator) {
        navContext.navigator.push(path);
      } else if (typeof window !== 'undefined') {
        window.location.assign(path);
      }
    },
    [navContext]
  );
}

function NewSshHostDialog({
  prefill,
  onClose,
  onConnected,
}: {
  prefill?: Partial<SshTargetInput> | null;
  onClose: () => void;
  onConnected: () => Promise<void>;
}) {
  const { t } = useTranslation(['panels', 'common']);

  return (
    <Dialog
      open
      onOpenChange={(nextOpen) => {
        if (!nextOpen) onClose();
      }}
    >
      <DialogContent data-testid="new-ssh-host-dialog" className="max-w-2xl">
        <DialogHeader>
          <DialogTitle>
            {t('toolbar.newSshHostDialogTitle', '新建 SSH Host')}
          </DialogTitle>
          <DialogDescription>
            {t(
              'toolbar.newSshHostDialogDescription',
              '通过 SSH 自动部署并连接到远程主机上的服务。'
            )}
          </DialogDescription>
        </DialogHeader>

        <div className="min-w-0">
          <SshHostConnectPanel
            prefill={prefill}
            onConnected={() => {
              void onConnected();
              onClose();
            }}
          />
        </div>
      </DialogContent>
    </Dialog>
  );
}

export function HostSelector() {
  const { t } = useTranslation(['panels', 'settings', 'common', 'app']);
  const { isSignedIn, user } = useDimoAccount();
  const isDesktop = isTauriClient();
  const boundAccounts = useSyncExternalStore(
    subscribeHostBoundAccounts,
    readHostBoundAccounts,
    readHostBoundAccounts
  );
  const navigate = useSafeNavigate();
  const [open, setOpen] = useState(false);
  const [profiles, setProfiles] = useState<HostClientProfile[]>([]);
  const [localHostId, setLocalHostId] = useState<string | null>(null);
  const [webHosts, setWebHosts] = useState<SavedWebHost[]>([]);
  const [activeWebHostId, setActiveWebHostId] = useState<string | null>(null);
  const [discovered, setDiscovered] = useState<DiscoveredHost[]>([]);
  const [scanning, setScanning] = useState(false);
  const [switchingKey, setSwitchingKey] = useState<string | null>(null);
  const [connectDialogSeed, setConnectDialogSeed] =
    useState<ConnectDialogSeed | null>(null);
  const [sshDialogOpen, setSshDialogOpen] = useState(false);
  const [sshPrefill, setSshPrefill] = useState<Partial<SshTargetInput> | null>(
    null
  );

  const accountDir = useAccountHostDirectory({ enabled: open && isSignedIn });

  const connectedProfile =
    profiles.find((profile) => profile.connected) ?? null;

  useEffect(() => {
    if (!connectedProfile?.connected) return;
    void reconcileRemoteHostAccount(connectedProfile);
  }, [connectedProfile]);

  const loadStatus = useCallback(async () => {
    if (!isTauriClient()) {
      const [saved, activeId] = await Promise.all([
        listSavedWebHosts(),
        getLastActiveWebHostId(),
      ]);
      setWebHosts(saved);
      setActiveWebHostId(activeId);
      return;
    }
    try {
      const status = await hostClientApi.status();
      setProfiles(status.profiles ?? []);
      setLocalHostId(status.local_host_id ?? null);
    } catch {
      // Ignore in web / non-desktop contexts.
    }
  }, []);

  const scanHosts = useCallback(async () => {
    if (!isTauriClient()) return;
    setScanning(true);
    try {
      const list = await hostClientApi.discover();
      setDiscovered(list ?? []);
    } catch {
      // Ignore discovery errors in selector.
    } finally {
      setScanning(false);
    }
  }, []);

  useEffect(() => {
    void loadStatus();
    if (!isTauriClient()) {
      return subscribeWebHostStore(() => {
        void loadStatus();
      });
    }
    let stop: (() => void) | undefined;
    let cancelled = false;
    void backendListen('host-client-changed', () => {
      if (!cancelled) void loadStatus();
    })
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
          return;
        }
        stop = unlisten;
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      stop?.();
    };
  }, [loadStatus]);

  useEffect(() => {
    if (!open) return;
    void loadStatus();
    void scanHosts();
  }, [loadStatus, open, scanHosts]);

  const handleSelectLocal = async () => {
    if (!connectedProfile) {
      setOpen(false);
      return;
    }
    setSwitchingKey('local');
    try {
      await hostClientApi.disconnect();
      await loadStatus();
      setOpen(false);
    } catch (error) {
      toast.error(
        error instanceof Error
          ? error.message
          : t('settings:webService.clientStatusFailed', '切换主机失败')
      );
    } finally {
      setSwitchingKey(null);
    }
  };

  const resolveProvisionerForProfile = useCallback(
    async (profile: HostClientProfile) => {
      const pluginApi = createPluginControlApi(getLocalDesktopTransport());
      const [catalog, contributions] = await Promise.all([
        pluginApi.catalog(),
        pluginApi.contributionCatalog(),
      ]);
      const panels = localProvisionerSurfaces(catalog, contributions);
      const provisioner = provisionerForKind(panels, profile.provision_kind);
      return { pluginApi, provisioner };
    },
    []
  );

  const handleSelectProfile = async (profile: HostClientProfile) => {
    if (profile.connected) {
      setOpen(false);
      return;
    }

    const source = savedHostSource(profile.provision_kind);
    const durableOrigin = savedHostOrigin(profile) || profile.origin;

    if (source !== 'ssh' && source !== 'other') {
      const matchingOnlineAccountHost =
        isSignedIn && profile.host_id
          ? (accountDir.hosts.find(
              (host) =>
                host.hostId === profile.host_id &&
                host.online &&
                host.endpoints.length > 0
            ) ?? null)
          : null;

      const tryReconnectWithAccountGrant = async (): Promise<boolean> => {
        if (
          !matchingOnlineAccountHost ||
          typeof hostClientApi.identity !== 'function' ||
          typeof hostClientApi.connectWithGrant !== 'function'
        ) {
          return false;
        }
        try {
          const identity = await hostClientApi.identity();
          const grant = await requestHostAccessGrant({
            hostId: matchingOnlineAccountHost.hostId,
            clientPublicKeyEd25519: identity.publicKeyEd25519,
            clientKind: 'desktop',
            preset: 'workstation',
          });
          const result = await hostClientApi.connectWithGrant({
            hostId: matchingOnlineAccountHost.hostId,
            hostIdentityPubkey:
              matchingOnlineAccountHost.hostIdentityPubkey ?? undefined,
            name: matchingOnlineAccountHost.hostName || profile.name,
            endpoints: matchingOnlineAccountHost.endpoints,
            grantToken: grant.grantToken,
          });
          if (result.profile?.connected) {
            void reconcileRemoteHostAccount(result.profile);
          }
          await loadStatus();
          setOpen(false);
          return true;
        } catch {
          return false;
        }
      };

      if (profile.needs_token || !profile.has_credential) {
        if (matchingOnlineAccountHost) {
          setSwitchingKey(profile.id);
          try {
            if (await tryReconnectWithAccountGrant()) {
              return;
            }
          } finally {
            setSwitchingKey(null);
          }
        }
        setOpen(false);
        setConnectDialogSeed({
          origin: durableOrigin,
          profileId: profile.id,
        });
        return;
      }

      setSwitchingKey(profile.id);
      try {
        const result = await hostClientApi.connect({
          profile_id: profile.id,
          origin: durableOrigin || undefined,
          ...(matchingOnlineAccountHost
            ? { endpoints: matchingOnlineAccountHost.endpoints }
            : {}),
        });
        if (result.profile?.connected) {
          void reconcileRemoteHostAccount(result.profile);
        }
        await loadStatus();
        setOpen(false);
      } catch (error) {
        if (
          isNeedsTokenError(error) &&
          (await tryReconnectWithAccountGrant())
        ) {
          return;
        }
        setOpen(false);
        if (isNeedsTokenError(error)) {
          setConnectDialogSeed({
            origin: durableOrigin,
            profileId: profile.id,
          });
        } else {
          toast.error(
            formatHostConnectError(
              error,
              t('settings:webService.clientConnectFailed', '连接失败'),
              t(
                'settings:webService.sshLoginRejected',
                'SSH 拒绝登录。核对用户名、密码或密钥。'
              )
            )
          );
          openSettingsSurface(navigate, REMOTE_CLIENT_SETTINGS_PATH);
        }
      } finally {
        setSwitchingKey(null);
      }
      return;
    }

    setSwitchingKey(profile.id);
    try {
      let origin = durableOrigin;
      if (source === 'ssh') {
        const ensured = await hostClientApi.sshEnsure({
          profileId: profile.id,
        });
        const ensuredOrigin = ensured?.origin?.trim() || '';
        if (ensuredOrigin) {
          origin = ensuredOrigin;
        }
      } else {
        const { pluginApi, provisioner } =
          await resolveProvisionerForProfile(profile);
        if (provisioner?.handler) {
          if (!provisioner.plugin.enabled) {
            await pluginApi.setEnabled(provisioner.plugin.id, true);
          }
          const ensured = (await pluginApi.invokeContribution(
            provisioner.plugin.id,
            provisioner.handler,
            { profile: provisionedHostPayload(profile) },
            provisioner.timeoutSeconds
          )) as { origin?: unknown };
          const ensuredOrigin =
            typeof ensured?.origin === 'string' ? ensured.origin.trim() : '';
          if (ensuredOrigin) {
            origin = ensuredOrigin;
          }
        }
      }

      const result = await hostClientApi.connect({
        profile_id: profile.id,
        origin: origin || undefined,
      });
      if (result.profile?.connected) {
        void reconcileRemoteHostAccount(result.profile);
      }
      await loadStatus();
      setOpen(false);
    } catch (error) {
      setOpen(false);
      if (source === 'ssh') {
        setSshPrefill(extractSshTargetFromProfile(profile));
        if (!isNeedsTokenError(error)) {
          toast.error(
            formatHostConnectError(
              error,
              t('settings:webService.clientConnectFailed', '连接失败'),
              t(
                'settings:webService.sshLoginRejected',
                'SSH 拒绝登录。核对用户名、密码或密钥。'
              )
            )
          );
        }
        setSshDialogOpen(true);
      } else if (isNeedsTokenError(error)) {
        setConnectDialogSeed({
          origin: durableOrigin,
          profileId: profile.id,
        });
      } else {
        openSettingsSurface(navigate, REMOTE_CLIENT_SETTINGS_PATH);
      }
    } finally {
      setSwitchingKey(null);
    }
  };

  const handleSelectDiscovered = async (host: DiscoveredHost) => {
    const key = host.host_id || host.origin;
    setSwitchingKey(key);
    try {
      const result = await hostClientApi.connect({ origin: host.origin });
      if (result.profile?.connected) {
        void reconcileRemoteHostAccount(result.profile);
      }
      await loadStatus();
      setOpen(false);
    } catch (error) {
      setOpen(false);
      if (isNeedsTokenError(error)) {
        setConnectDialogSeed({ origin: host.origin });
      } else {
        openSettingsSurface(navigate, REMOTE_CLIENT_SETTINGS_PATH);
      }
    } finally {
      setSwitchingKey(null);
    }
  };

  const handleConnectAccountHost = async (host: AccountDirectoryHost) => {
    const key = `account:${host.hostId}`;
    setSwitchingKey(key);
    try {
      await connectAccountDirectoryHost({
        host,
        isDesktop,
        userId: user?.id,
        t,
        onConnected: loadStatus,
      });
      if (isDesktop) {
        toast.success(t('settings:webService.clientConnected', '已连接'));
      }
      setOpen(false);
    } catch (error) {
      toast.error(
        formatHostConnectError(
          error,
          t('settings:webService.clientConnectFailed', '连接失败'),
          t(
            'settings:webService.sshLoginRejected',
            'SSH 拒绝登录。核对用户名、密码或密钥。'
          )
        )
      );
    } finally {
      setSwitchingKey(null);
    }
  };

  const handleOpenConnectHost = () => {
    setOpen(false);
    setConnectDialogSeed({ origin: '' });
  };

  const handleOpenNewSshHost = () => {
    setOpen(false);
    setSshPrefill(null);
    setSshDialogOpen(true);
  };

  const handleManageRemoteConnections = () => {
    setOpen(false);
    openSettingsSurface(
      navigate,
      isDesktop ? REMOTE_CLIENT_SETTINGS_PATH : '/settings/web-service'
    );
  };

  const unsavedDiscovered = discovered.filter(
    (host) =>
      !profiles.some(
        (profile) =>
          (host.host_id && profile.host_id === host.host_id) ||
          savedHostOrigin(profile) === host.origin ||
          profile.origin === host.origin
      )
  );

  const activeWebTransport = !isDesktop ? getBackendTransport() : null;
  const currentWebOrigin =
    activeWebTransport instanceof WebTransport ? activeWebTransport.origin : '';
  const currentWebSessionHostId = !isDesktop
    ? getCurrentWebSessionHostId()
    : null;

  const activeWebHost = useMemo(() => {
    if (isDesktop) return null;
    if (activeWebHostId) {
      const byId = webHosts.find((h) => h.id === activeWebHostId);
      if (byId) return byId;
    }
    if (currentWebOrigin) {
      const clean = currentWebOrigin.replace(/\/+$/, '');
      return (
        webHosts.find(
          (h) =>
            h.origin.replace(/\/+$/, '') === clean ||
            h.lastGoodOrigin?.replace(/\/+$/, '') === clean
        ) ?? null
      );
    }
    return null;
  }, [activeWebHostId, currentWebOrigin, isDesktop, webHosts]);

  const activeRemoteRouteKind = useMemo(() => {
    if (isDesktop) {
      if (!connectedProfile) return null;
      return inferActiveHostRouteKind({
        origin: connectedProfile.origin,
        lastGoodOrigin: connectedProfile.last_good_origin,
        provisionKind: connectedProfile.provision_kind,
        endpoints: connectedProfile.endpoints,
      });
    }
    if (!activeWebHost && !currentWebOrigin) return null;
    return inferActiveHostRouteKind({
      origin: activeWebHost?.origin ?? currentWebOrigin,
      lastGoodOrigin: activeWebHost?.lastGoodOrigin,
      endpoints: activeWebHost?.endpoints,
    });
  }, [activeWebHost, connectedProfile, currentWebOrigin, isDesktop]);

  const unconnectedAccountHosts = accountDir.hosts.filter((host) =>
    isDesktop
      ? (!localHostId || host.hostId !== localHostId) &&
        !profiles.some((profile) => profile.host_id === host.hostId)
      : host.hostId !== currentWebSessionHostId &&
        host.hostId !== activeWebHost?.hostId &&
        host.hostId !== activeWebHost?.id &&
        !webHosts.some(
          (saved) => saved.hostId === host.hostId || saved.id === host.hostId
        )
  );

  const showAccountSection =
    isSignedIn || accountDir.isLoading || accountDir.status === 'error';

  const currentLabel = isDesktop
    ? connectedProfile
      ? connectedProfile.name || savedHostAddress(connectedProfile)
      : t('toolbar.localHost', 'Local Host')
    : activeWebHost?.name ||
      currentWebOrigin.replace(/^https?:\/\//, '') ||
      t('toolbar.webHost', 'Web Host');

  return (
    <>
      <Popover open={open} onOpenChange={setOpen}>
        <PopoverTrigger asChild>
          <button
            type="button"
            data-testid="toolbar-host-selector"
            data-basic-guide="toolbar-host-selector"
            aria-label={t('toolbar.selectHost', '切换运行主机')}
            aria-expanded={open}
            className={cn(
              'workspace-toolbar-button flex h-7 items-center gap-1.5 rounded-md px-2 text-xs font-medium transition-colors',
              'hover:bg-foreground/[0.06] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring'
            )}
          >
            <span className="relative flex h-3.5 w-3.5 shrink-0 items-center justify-center">
              {connectedProfile || !isDesktop ? (
                <Server className="h-3.5 w-3.5 text-primary" />
              ) : (
                <Laptop className="h-3.5 w-3.5 opacity-80" />
              )}
              <span className="-bottom-0.5 -right-0.5 absolute h-1.5 w-1.5 rounded-full bg-success" />
            </span>
            <span className="max-w-32 truncate">{currentLabel}</span>
            {activeRemoteRouteKind ? (
              <span
                data-testid="host-selector-active-route-badge"
                className="inline-flex shrink-0 items-center rounded bg-foreground/[0.08] px-1.5 py-0.5 text-2xs font-medium leading-none text-muted-foreground"
              >
                {routeKindLabel(activeRemoteRouteKind, t)}
              </span>
            ) : null}
            <ChevronDown className="h-3 w-3 shrink-0 opacity-60" />
          </button>
        </PopoverTrigger>

        <PopoverContent
          align="start"
          sideOffset={6}
          data-testid="host-selector-popover"
          className="w-[372px] max-w-[calc(100vw-1.5rem)] overflow-hidden rounded-lg border border-border/80 p-0 shadow-xl"
        >
          <div
            data-testid="host-selector-actions"
            className="flex items-center gap-1 border-b border-border/60 p-1.5"
          >
            <button
              type="button"
              data-testid="host-selector-connect-host"
              onClick={handleOpenConnectHost}
              className="flex h-7 min-w-0 flex-1 cursor-pointer items-center justify-center gap-1.5 whitespace-nowrap rounded-md px-2 text-xs font-medium text-foreground/80 transition-colors hover:bg-foreground/[0.06] hover:text-foreground active:bg-foreground/[0.1] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
            >
              <Link2 className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
              <span className="truncate">
                {t('toolbar.connectHost', '连接 Host')}
              </span>
            </button>

            {isDesktop ? (
              <button
                type="button"
                data-testid="host-selector-new-ssh-host"
                onClick={handleOpenNewSshHost}
                className="flex h-7 min-w-0 flex-1 cursor-pointer items-center justify-center gap-1.5 whitespace-nowrap rounded-md px-2 text-xs font-medium text-foreground/80 transition-colors hover:bg-foreground/[0.06] hover:text-foreground active:bg-foreground/[0.1] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
              >
                <Terminal className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                <span className="truncate">
                  {t('toolbar.newSshHost', '新建 SSH Host')}
                </span>
              </button>
            ) : (
              <button
                type="button"
                data-testid="host-selector-disconnect-web"
                onClick={() => {
                  setOpen(false);
                  disconnectWebSession();
                }}
                className="flex h-7 min-w-0 flex-1 cursor-pointer items-center justify-center gap-1.5 whitespace-nowrap rounded-md px-2 text-xs font-medium text-foreground/80 transition-colors hover:bg-destructive/10 hover:text-destructive active:bg-destructive/15 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
              >
                <LogOut className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                <span className="truncate">
                  {t('toolbar.disconnectHost', '断开连接')}
                </span>
              </button>
            )}

            <button
              type="button"
              data-testid="host-selector-manage-remote"
              onClick={handleManageRemoteConnections}
              className="flex h-7 min-w-0 flex-1 cursor-pointer items-center justify-center gap-1.5 whitespace-nowrap rounded-md px-2 text-xs font-medium text-foreground/80 transition-colors hover:bg-foreground/[0.06] hover:text-foreground active:bg-foreground/[0.1] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
            >
              <Settings className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
              <span className="truncate">
                {t('toolbar.manageRemoteConnections', '管理远程连接')}
              </span>
            </button>
          </div>

          <div className="max-h-[min(360px,calc(100vh-8rem))] space-y-0.5 overflow-y-auto p-1.5">
            <div className="flex items-center justify-between px-2 py-1 text-xs font-medium text-muted-foreground">
              <span>{t('toolbar.hostSectionTitle', '运行主机 (Host)')}</span>
              {isDesktop || isSignedIn ? (
                <button
                  type="button"
                  data-testid="host-selector-refresh"
                  onClick={(event) => {
                    event.preventDefault();
                    event.stopPropagation();
                    void scanHosts();
                    if (isSignedIn) void accountDir.refresh();
                  }}
                  className="cursor-pointer rounded p-0.5 text-muted-foreground transition-colors hover:bg-foreground/[0.08] hover:text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
                  aria-label={t('toolbar.refreshHosts')}
                  title={t('toolbar.refreshHosts')}
                >
                  <RefreshCw
                    className={cn(
                      'h-3 w-3',
                      (scanning || accountDir.isLoading) && 'animate-spin'
                    )}
                  />
                </button>
              ) : null}
            </div>

            {isDesktop ? (
              <>
                <button
                  type="button"
                  data-testid="host-selector-item-local"
                  onClick={() => void handleSelectLocal()}
                  className={cn(
                    'flex w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors',
                    !connectedProfile
                      ? 'bg-foreground/[0.05] text-foreground'
                      : 'text-foreground/90 hover:bg-foreground/[0.06]'
                  )}
                >
                  <div className="flex min-w-0 items-center gap-2.5">
                    <Laptop className="h-3.5 w-3.5 shrink-0 text-success" />
                    <div className="min-w-0">
                      <div className="flex min-w-0 items-center gap-1.5">
                        <span className="truncate font-medium">
                          {t('toolbar.localHost', 'Local Host')}
                        </span>
                        <span
                          data-testid="host-selector-local-badge"
                          className="inline-flex shrink-0 items-center rounded bg-foreground/[0.08] px-1.5 py-0.5 text-2xs font-medium leading-none text-muted-foreground"
                        >
                          {t('toolbar.localBadge', '本地')}
                        </span>
                      </div>
                      <div className="truncate font-mono text-2xs text-muted-foreground">
                        127.0.0.1
                      </div>
                    </div>
                  </div>
                  {switchingKey === 'local' ? (
                    <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-muted-foreground" />
                  ) : !connectedProfile ? (
                    <Check className="h-3.5 w-3.5 shrink-0 text-primary" />
                  ) : null}
                </button>

                {profiles.map((profile) => {
                  const boundAccount = resolveProfileBoundAccount(
                    profile,
                    boundAccounts
                  );
                  const isDifferentAccountOwner = Boolean(
                    boundAccount?.username &&
                      (!user?.username ||
                        boundAccount.username.toLowerCase() !==
                          user.username.toLowerCase())
                  );
                  const profileRouteKind = profile.connected
                    ? inferActiveHostRouteKind({
                        origin: profile.origin,
                        lastGoodOrigin: profile.last_good_origin,
                        provisionKind: profile.provision_kind,
                        endpoints: profile.endpoints,
                      })
                    : null;
                  return (
                    <button
                      key={profile.id}
                      type="button"
                      data-testid={`host-selector-item-${profile.id}`}
                      onClick={() => void handleSelectProfile(profile)}
                      className={cn(
                        'flex w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors',
                        profile.connected
                          ? 'bg-foreground/[0.05] text-foreground'
                          : 'text-foreground/90 hover:bg-foreground/[0.06]'
                      )}
                    >
                      <div className="flex min-w-0 items-center gap-2.5">
                        {savedHostSource(profile.provision_kind) === 'ssh' ? (
                          <Terminal className="h-3.5 w-3.5 shrink-0 text-primary" />
                        ) : (
                          <Server className="h-3.5 w-3.5 shrink-0 text-primary" />
                        )}
                        <div className="min-w-0">
                          <div className="flex min-w-0 items-center gap-1.5">
                            <span className="truncate font-medium">
                              {profile.name || savedHostAddress(profile)}
                            </span>
                            {profileRouteKind ? (
                              <span
                                data-testid={`host-selector-profile-route-${profile.id}`}
                                className="inline-flex shrink-0 items-center rounded bg-foreground/[0.08] px-1.5 py-0.5 text-2xs font-medium leading-none text-muted-foreground"
                              >
                                {routeKindLabel(profileRouteKind, t)}
                              </span>
                            ) : null}
                            {isDifferentAccountOwner && boundAccount ? (
                              <span
                                data-testid={`host-selector-bound-account-${profile.id}`}
                                className="inline-flex shrink-0 items-center gap-1 rounded-full border border-border/80 bg-muted/70 px-1.5 py-0.5 text-2xs font-medium text-foreground/90"
                                title={`${boundAccount.displayName || boundAccount.username} (@${boundAccount.username})`}
                              >
                                {boundAccount.avatarUrl ? (
                                  <img
                                    src={boundAccount.avatarUrl}
                                    alt={
                                      boundAccount.displayName ||
                                      boundAccount.username
                                    }
                                    className="h-3.5 w-3.5 rounded-full object-cover"
                                  />
                                ) : (
                                  <span className="inline-flex h-3.5 w-3.5 items-center justify-center rounded-full bg-primary/15 text-2xs font-semibold text-primary">
                                    {(
                                      boundAccount.displayName ||
                                      boundAccount.username
                                    )
                                      .slice(0, 1)
                                      .toUpperCase()}
                                  </span>
                                )}
                                <span className="max-w-[5.5rem] truncate">
                                  {boundAccount.displayName ||
                                    boundAccount.username}
                                </span>
                              </span>
                            ) : null}
                          </div>
                          <div className="truncate font-mono text-2xs text-muted-foreground">
                            {savedHostAddress(profile)}
                          </div>
                        </div>
                      </div>
                      {switchingKey === profile.id ? (
                        <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-muted-foreground" />
                      ) : profile.connected ? (
                        <Check className="h-3.5 w-3.5 shrink-0 text-primary" />
                      ) : null}
                    </button>
                  );
                })}
              </>
            ) : (
              <>
                {!activeWebHost && currentWebOrigin ? (
                  <div
                    data-testid="host-selector-web-current-session"
                    className="flex w-full items-center justify-between gap-2 rounded-md bg-foreground/[0.05] px-2 py-1.5 text-left text-xs text-foreground"
                  >
                    <div className="flex min-w-0 items-center gap-2.5">
                      <Server className="h-3.5 w-3.5 shrink-0 text-primary" />
                      <div className="min-w-0">
                        <div className="flex min-w-0 items-center gap-1.5">
                          <span className="truncate font-medium">
                            {currentLabel}
                          </span>
                          <span className="inline-flex shrink-0 items-center rounded bg-foreground/[0.08] px-1.5 py-0.5 text-2xs font-medium leading-none text-muted-foreground">
                            {t('toolbar.currentSession')}
                          </span>
                        </div>
                        <div className="truncate font-mono text-2xs text-muted-foreground">
                          {currentWebOrigin}
                        </div>
                      </div>
                    </div>
                    <Check className="h-3.5 w-3.5 shrink-0 text-primary" />
                  </div>
                ) : null}
                {webHosts.map((host) => {
                  const isActive = activeWebHost?.id === host.id;
                  const hostRouteKind = isActive
                    ? inferActiveHostRouteKind({
                        origin: host.origin,
                        lastGoodOrigin: host.lastGoodOrigin,
                        endpoints: host.endpoints,
                      })
                    : null;
                  return (
                    <button
                      key={host.id}
                      type="button"
                      data-testid={`host-selector-web-item-${host.id}`}
                      onClick={() => {
                        setOpen(false);
                        if (!isActive) switchWebHost(host.id);
                      }}
                      className={cn(
                        'flex w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors',
                        isActive
                          ? 'bg-foreground/[0.05] text-foreground'
                          : 'text-foreground/90 hover:bg-foreground/[0.06]'
                      )}
                    >
                      <div className="flex min-w-0 items-center gap-2.5">
                        <Server className="h-3.5 w-3.5 shrink-0 text-primary" />
                        <div className="min-w-0">
                          <div className="flex min-w-0 items-center gap-1.5">
                            <span className="truncate font-medium">
                              {host.name}
                            </span>
                            {hostRouteKind ? (
                              <span
                                data-testid={`host-selector-web-route-${host.id}`}
                                className="inline-flex shrink-0 items-center rounded bg-foreground/[0.08] px-1.5 py-0.5 text-2xs font-medium leading-none text-muted-foreground"
                              >
                                {routeKindLabel(hostRouteKind, t)}
                              </span>
                            ) : null}
                          </div>
                          <div className="truncate font-mono text-2xs text-muted-foreground">
                            {host.lastGoodOrigin || host.origin}
                          </div>
                        </div>
                      </div>
                      {isActive ? (
                        <Check className="h-3.5 w-3.5 shrink-0 text-primary" />
                      ) : null}
                    </button>
                  );
                })}
              </>
            )}

            {showAccountSection ? (
              <>
                <div className="my-1 h-px bg-border/60" />
                <div className="px-2 py-1 text-xs font-medium text-muted-foreground">
                  {t('toolbar.accountHosts', '我的账号主机')}
                </div>
                {accountDir.status === 'loading' ||
                (accountDir.isLoading &&
                  unconnectedAccountHosts.length === 0) ? (
                  <div
                    data-testid="host-selector-account-loading"
                    className="flex items-center gap-2 px-2 py-1.5 text-xs text-muted-foreground"
                  >
                    <Loader2 className="h-3 w-3 shrink-0 animate-spin" />
                    <span>
                      {t('toolbar.accountHostsLoading', '正在加载账号主机…')}
                    </span>
                  </div>
                ) : accountDir.status === 'error' ? (
                  <div
                    data-testid="host-selector-account-error"
                    className="flex items-center justify-between gap-2 px-2 py-1.5 text-xs"
                  >
                    <span className="min-w-0 truncate text-destructive">
                      {t('toolbar.accountHostsError', '账号主机列表加载失败')}
                    </span>
                    <button
                      type="button"
                      data-testid="host-selector-account-retry"
                      onClick={(event) => {
                        event.preventDefault();
                        event.stopPropagation();
                        void accountDir.refresh();
                      }}
                      className="shrink-0 cursor-pointer rounded px-1.5 py-0.5 text-2xs font-medium text-primary hover:bg-foreground/[0.06]"
                    >
                      {t('toolbar.accountHostsRetry', '重试')}
                    </button>
                  </div>
                ) : accountDir.status === 'unsupported' ? (
                  <div
                    data-testid="host-selector-account-unsupported"
                    className="px-2 py-1.5 text-xs text-muted-foreground"
                  >
                    {t(
                      'toolbar.accountHostsUnsupported',
                      '当前账号服务未启用主机目录。'
                    )}
                  </div>
                ) : unconnectedAccountHosts.length === 0 ? (
                  <div
                    data-testid="host-selector-account-empty"
                    className="px-2 py-1.5 text-xs text-muted-foreground"
                  >
                    {t(
                      'toolbar.accountHostsEmpty',
                      '暂无其他账号主机。在其他设备登录并开启远程服务后将显示于此。'
                    )}
                  </div>
                ) : (
                  unconnectedAccountHosts.map((host) => {
                    const key = `account:${host.hostId}`;
                    const canConnect = host.online && host.endpoints.length > 0;
                    return (
                      <button
                        key={host.hostId}
                        type="button"
                        data-testid={`host-selector-account-${host.hostId}`}
                        disabled={!canConnect || switchingKey !== null}
                        onClick={() => void handleConnectAccountHost(host)}
                        className="flex w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground/90 transition-colors hover:bg-foreground/[0.06] disabled:cursor-not-allowed disabled:opacity-50"
                      >
                        <div className="flex min-w-0 items-center gap-2.5">
                          <span
                            className={cn(
                              'h-2 w-2 shrink-0 rounded-full',
                              host.online
                                ? 'bg-success'
                                : 'bg-muted-foreground/40'
                            )}
                          />
                          <div className="min-w-0">
                            <div className="flex min-w-0 items-center gap-1.5">
                              <span className="truncate font-medium">
                                {host.hostName}
                              </span>
                              {host.routeBadges.map((badge) => (
                                <span
                                  key={badge}
                                  className="inline-flex shrink-0 items-center rounded bg-foreground/[0.08] px-1 py-0.5 text-2xs leading-none text-muted-foreground"
                                >
                                  {routeKindLabel(badge, t)}
                                </span>
                              ))}
                            </div>
                            <div className="truncate font-mono text-2xs text-muted-foreground">
                              {host.endpoints[0]?.origin || host.hostId}
                            </div>
                          </div>
                        </div>
                        {switchingKey === key ? (
                          <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-muted-foreground" />
                        ) : canConnect ? (
                          <span className="shrink-0 text-2xs font-medium text-primary">
                            {t('toolbar.oneClickConnect', '连接')}
                          </span>
                        ) : (
                          <span className="shrink-0 text-2xs text-muted-foreground">
                            {t('toolbar.offline')}
                          </span>
                        )}
                      </button>
                    );
                  })
                )}
              </>
            ) : null}

            {isDesktop && unsavedDiscovered.length > 0 ? (
              <>
                <div className="my-1 h-px bg-border/60" />
                <div className="px-2 py-1 text-xs font-medium text-muted-foreground">
                  {t('toolbar.discoveredHosts', '局域网发现的主机')}
                </div>
                {unsavedDiscovered.map((host) => {
                  const key = host.host_id || host.origin;
                  return (
                    <button
                      key={key}
                      type="button"
                      data-testid={`host-selector-discovered-${key}`}
                      onClick={() => void handleSelectDiscovered(host)}
                      className="flex w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground/90 transition-colors hover:bg-foreground/[0.06]"
                    >
                      <div className="flex min-w-0 items-center gap-2.5">
                        <Server className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
                        <div className="min-w-0">
                          <div className="truncate font-medium">
                            {host.name || host.origin}
                          </div>
                          <div className="truncate font-mono text-2xs text-muted-foreground">
                            {host.origin}
                          </div>
                        </div>
                      </div>
                      {switchingKey === key ? (
                        <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-muted-foreground" />
                      ) : null}
                    </button>
                  );
                })}
              </>
            ) : null}
          </div>
        </PopoverContent>
      </Popover>

      {connectDialogSeed ? (
        <ConnectHostDialog
          seed={connectDialogSeed}
          profiles={profiles}
          localHostId={localHostId}
          discoveredHosts={discovered}
          webHosts={webHosts}
          activeWebHostId={activeWebHostId}
          currentWebSessionHostId={currentWebSessionHostId}
          onClose={() => setConnectDialogSeed(null)}
          onConnected={loadStatus}
        />
      ) : null}

      {sshDialogOpen ? (
        <NewSshHostDialog
          prefill={sshPrefill}
          onClose={() => {
            setSshDialogOpen(false);
            setSshPrefill(null);
          }}
          onConnected={loadStatus}
        />
      ) : null}
    </>
  );
}
