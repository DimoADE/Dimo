import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';
import {
  ArrowLeft,
  Cloud,
  Loader2,
  Plus,
  RefreshCw,
  Server,
  Terminal,
  Trash2,
} from 'lucide-react';
import { TextInput } from '@astryxdesign/core/TextInput';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Label } from '@/components/ui/label';
import { toast } from '@/components/ui/toast';
import {
  reconcileRemoteHostAccount,
  useDimoAccount,
} from '@/features/model-router';
import {
  hostClientApi,
  type DiscoveredHost,
  type HostClientProfile,
} from '@/lib/api';
import {
  type AccountDirectoryHost,
  type ActiveHostRouteKind,
  exchangeHostAccessGrantOverHttp,
  getWebClientPublicKeyEd25519,
  getWebRememberHosts,
  parsePairingInvitation,
  type ReachabilityEndpoint,
  removeSavedWebHost,
  requestHostAccessGrant,
  type SavedWebHost,
  selectBestEndpoint,
  upsertSavedWebHost,
  useAccountHostDirectory,
} from '@/lib/connectivity';
import { DesktopCapabilityError, isTauriClient } from '@/lib/desktopShell';
import { getErrorMessage } from '@/lib/modals';
import { cn } from '@/lib/utils';
import { looksLikeDimoHost } from '@/pages/settings/hostEndpoints';
import {
  isSshHostProfile,
  provisionKindLabel,
  savedHostAddress,
  savedHostOrigin,
} from '@/pages/settings/savedHostAddress';
import {
  redeemWebPairingToken,
  switchWebHost,
  switchWebSession,
} from '@/WebTransportBootstrap';

export type ConnectDialogSeed = {
  origin: string;
  profileId?: string;
};

export interface ConnectHostDialogProps {
  seed: ConnectDialogSeed;
  profiles: HostClientProfile[];
  localHostId?: string | null;
  discoveredHosts?: DiscoveredHost[];
  webHosts?: SavedWebHost[];
  activeWebHostId?: string | null;
  currentWebSessionHostId?: string | null;
  onClose: () => void;
  onConnected: () => Promise<void>;
}

export function isNeedsTokenError(error: unknown): boolean {
  return getErrorMessage(error).includes('needs_token');
}

export function formatHostConnectError(
  error: unknown,
  fallback: string,
  loginRejected: string
): string {
  const message = getErrorMessage(error);
  if (/permission denied/i.test(message)) return loginRejected;
  const cleaned = message
    .replace(/^(internal error:\s*)+/i, '')
    .replace(/^(worker_request_failed:\s*)+/i, '')
    .replace(/^(worker_failed:\s*)+/i, '')
    .trim();
  return cleaned || fallback;
}

export function routeKindLabel(
  kind: ActiveHostRouteKind,
  t: TFunction
): string {
  switch (kind) {
    case 'lan':
      return t('panels:toolbar.routeLan', '局域网');
    case 'relay':
      return t('panels:toolbar.routeRelay', '云中继');
    case 'ssh':
      return t('panels:toolbar.routeSsh', 'SSH');
    case 'direct':
    default:
      return t('panels:toolbar.routeDirect', '直连');
  }
}

function defaultHostNameFromOrigin(origin: string): string {
  try {
    const parsed = new URL(origin);
    return parsed.host || origin;
  } catch {
    return origin;
  }
}

export async function connectAccountDirectoryHost(options: {
  host: AccountDirectoryHost;
  isDesktop: boolean;
  userId?: string | null;
  t: TFunction;
  onConnected: () => Promise<void>;
}): Promise<{ stoppedHost?: boolean }> {
  const { host, isDesktop, userId, t, onConnected } = options;

  if (isDesktop) {
    if (
      typeof hostClientApi.identity !== 'function' ||
      typeof hostClientApi.connectWithGrant !== 'function'
    ) {
      throw new Error(
        t(
          'panels:toolbar.desktopOnlyHostConnect',
          '请在桌面端应用中连接或切换远程 Host'
        )
      );
    }
    const identity = await hostClientApi.identity();
    const grant = await requestHostAccessGrant({
      hostId: host.hostId,
      clientPublicKeyEd25519: identity.publicKeyEd25519,
      clientKind: 'desktop',
      preset: 'workstation',
    });
    const result = await hostClientApi.connectWithGrant({
      hostId: host.hostId,
      hostIdentityPubkey: host.hostIdentityPubkey ?? undefined,
      name: host.hostName,
      endpoints: host.endpoints,
      grantToken: grant.grantToken,
    });
    if (result.profile?.connected) {
      void reconcileRemoteHostAccount(result.profile);
    }
    await onConnected();
    return { stoppedHost: result.stopped_host };
  }

  if (host.endpoints.length === 0) {
    throw new Error(t('app:webConnect.noReachableEndpoints'));
  }
  const probed = await selectBestEndpoint(host.endpoints, {
    expectedHostId: host.hostId,
  });
  if (!probed) {
    throw new Error(t('app:webConnect.endpointUnreachable'));
  }
  const clientPublicKeyEd25519 = await getWebClientPublicKeyEd25519();
  const grant = await requestHostAccessGrant({
    hostId: host.hostId,
    clientPublicKeyEd25519,
    clientKind: 'web',
    preset: 'workstation',
  });
  const credential = await exchangeHostAccessGrantOverHttp({
    origin: probed.origin,
    hostId: host.hostId,
    grantToken: grant.grantToken,
    deviceName: 'Dimo Web',
    clientKind: 'web',
    preset: 'workstation',
  });
  if (getWebRememberHosts()) {
    const saved = await upsertSavedWebHost({
      id: host.hostId,
      hostId: host.hostId,
      name: host.hostName || probed.name || host.hostId,
      origin: probed.origin,
      endpoints: host.endpoints,
      lastGoodOrigin: probed.origin,
      accessToken: credential.accessToken,
      deviceId: credential.deviceId,
      trustSource: 'account_linked',
      accountUserId: userId ?? undefined,
      lastConnectedAt: new Date().toISOString(),
    });
    switchWebHost(saved.id);
  } else {
    switchWebSession({
      baseUrl: probed.origin,
      token: credential.accessToken,
      hostId: host.hostId,
      name: host.hostName || probed.name || host.hostId,
      trustSource: 'account_linked',
    });
  }
  return {};
}

export function ConnectHostDialog({
  seed,
  profiles,
  localHostId = null,
  discoveredHosts = [],
  webHosts = [],
  activeWebHostId = null,
  currentWebSessionHostId = null,
  onClose,
  onConnected,
}: ConnectHostDialogProps) {
  const { t } = useTranslation(['panels', 'settings', 'common', 'app']);
  const { user } = useDimoAccount();
  const isDesktop = isTauriClient();
  const accountDir = useAccountHostDirectory({ enabled: true });

  const [origin, setOrigin] = useState(seed.origin);
  const [code, setCode] = useState('');
  const [activeProfileId, setActiveProfileId] = useState<string | undefined>(
    seed.profileId
  );
  const [reauthTargetName, setReauthTargetName] = useState<string | null>(
    () => {
      if (!seed.profileId) return null;
      return profiles.find((item) => item.id === seed.profileId)?.name ?? null;
    }
  );
  const [viewMode, setViewMode] = useState<'records' | 'create'>(() =>
    seed.origin || seed.profileId ? 'create' : 'records'
  );
  const [submitting, setSubmitting] = useState(false);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const originInputRef = useRef<HTMLInputElement>(null);
  const codeInputRef = useRef<HTMLInputElement>(null);

  const isBusy = submitting || busyKey !== null;

  const parsedFromCode = useMemo(() => parsePairingInvitation(code), [code]);
  const parsedFromOrigin = useMemo(
    () => parsePairingInvitation(origin),
    [origin]
  );
  const parsedInvitation = parsedFromCode ?? parsedFromOrigin;
  const hasEmbeddedEndpoints = Boolean(
    parsedInvitation && parsedInvitation.endpoints.length > 0
  );

  const matchedProfile =
    (activeProfileId
      ? profiles.find((item) => item.id === activeProfileId)
      : undefined) ??
    profiles.find(
      (item) =>
        item.origin === origin.trim() || savedHostOrigin(item) === origin.trim()
    );

  const visibleAccountHosts = useMemo(
    () =>
      accountDir.hosts.filter(
        (host) => !localHostId || host.hostId !== localHostId
      ),
    [accountDir.hosts, localHostId]
  );

  const accountHostIds = useMemo(
    () => new Set(visibleAccountHosts.map((host) => host.hostId)),
    [visibleAccountHosts]
  );

  const localDesktopRecords = useMemo(() => {
    if (!isDesktop) return [];
    return profiles.filter(
      (profile) => !profile.host_id || !accountHostIds.has(profile.host_id)
    );
  }, [accountHostIds, isDesktop, profiles]);

  const localWebRecords = useMemo(() => {
    if (isDesktop) return [];
    return webHosts.filter(
      (host) =>
        !(host.hostId && accountHostIds.has(host.hostId)) &&
        !accountHostIds.has(host.id)
    );
  }, [accountHostIds, isDesktop, webHosts]);

  const unsavedDiscovered = useMemo(() => {
    if (!isDesktop) return [];
    return discoveredHosts.filter(
      (host) =>
        !profiles.some(
          (profile) =>
            (host.host_id && profile.host_id === host.host_id) ||
            savedHostOrigin(profile) === host.origin ||
            profile.origin === host.origin
        )
    );
  }, [discoveredHosts, isDesktop, profiles]);

  const localRecordCount = isDesktop
    ? localDesktopRecords.length
    : localWebRecords.length;
  const hasRecords = visibleAccountHosts.length > 0 || localRecordCount > 0;
  const isAccountLoading =
    accountDir.status === 'loading' ||
    (accountDir.isLoading && visibleAccountHosts.length === 0);
  const hasAccountError = accountDir.status === 'error';
  const canShowRecordsView = hasRecords || isAccountLoading || hasAccountError;
  const effectiveView: 'records' | 'create' =
    viewMode === 'create' || !canShowRecordsView ? 'create' : 'records';
  const canGoBack = canShowRecordsView;

  useEffect(() => {
    if (effectiveView !== 'create') return;
    const frame = window.requestAnimationFrame(() => {
      if (origin.trim()) {
        codeInputRef.current?.focus();
      } else {
        originInputRef.current?.focus();
      }
    });
    return () => window.cancelAnimationFrame(frame);
  }, [effectiveView, origin]);

  const handleOpenCreate = () => {
    setOrigin('');
    setCode('');
    setActiveProfileId(undefined);
    setReauthTargetName(null);
    setViewMode('create');
  };

  const handleBackToRecords = () => {
    if (!canGoBack) return;
    setReauthTargetName(null);
    setViewMode('records');
  };

  const handleConnectAccountHost = async (host: AccountDirectoryHost) => {
    const key = `account:${host.hostId}`;
    setBusyKey(key);
    try {
      const { stoppedHost } = await connectAccountDirectoryHost({
        host,
        isDesktop,
        userId: user?.id,
        t,
        onConnected,
      });
      if (isDesktop) {
        toast.success(t('settings:webService.clientConnected', '已连接'));
      }
      if (stoppedHost) {
        toast.success(
          t(
            'settings:webService.stoppedHostForClient',
            '已停止本机远程连接服务'
          )
        );
      }
      onClose();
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
      setBusyKey(null);
    }
  };

  const handleConnectLocalDesktop = async (profile: HostClientProfile) => {
    const targetOrigin = savedHostOrigin(profile);
    if (profile.needs_token || !profile.has_credential) {
      setOrigin(targetOrigin);
      setCode('');
      setActiveProfileId(profile.id);
      setReauthTargetName(profile.name);
      setViewMode('create');
      return;
    }

    const key = `local:${profile.id}`;
    setBusyKey(key);
    try {
      let connectOrigin = targetOrigin;
      if (isSshHostProfile(profile)) {
        const ensured = await hostClientApi.sshEnsure({
          profileId: profile.id,
        });
        const ensuredOrigin = ensured?.origin?.trim() || '';
        if (!ensuredOrigin) {
          throw new Error(
            t('settings:webService.clientConnectFailed', '连接失败')
          );
        }
        connectOrigin = ensuredOrigin;
      }
      const endpoints =
        profile.endpoints && profile.endpoints.length > 0
          ? profile.endpoints
          : undefined;
      const result = await hostClientApi.connect({
        profile_id: profile.id,
        origin: connectOrigin,
        ...(endpoints ? { endpoints } : {}),
      });
      if (result.profile?.connected) {
        void reconcileRemoteHostAccount(result.profile);
      }
      await onConnected();
      if (result.profile.connected) {
        toast.success(t('settings:webService.clientConnected', '已连接'));
      }
      if (result.stopped_host) {
        toast.success(
          t(
            'settings:webService.stoppedHostForClient',
            '已停止本机远程连接服务'
          )
        );
      }
      onClose();
    } catch (error) {
      if (isNeedsTokenError(error)) {
        setOrigin(targetOrigin);
        setCode('');
        setActiveProfileId(profile.id);
        setReauthTargetName(profile.name);
        setViewMode('create');
        toast.error(t('settings:webService.clientNeedsCode', '请输入连接码'));
        return;
      }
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
      setBusyKey(null);
    }
  };

  const handleDeleteLocalDesktop = async (profile: HostClientProfile) => {
    const key = `delete:${profile.id}`;
    setBusyKey(key);
    try {
      await hostClientApi.delete(profile.id);
      await onConnected();
      toast.success(t('settings:webService.clientHostDeleted', '已删除'));
    } catch (error) {
      toast.error(
        formatHostConnectError(
          error,
          t('settings:webService.clientDeleteFailed', '删除失败'),
          t(
            'settings:webService.sshLoginRejected',
            'SSH 拒绝登录。核对用户名、密码或密钥。'
          )
        )
      );
    } finally {
      setBusyKey(null);
    }
  };

  const handleConnectLocalWeb = (host: SavedWebHost) => {
    switchWebHost(host.id);
    onClose();
  };

  const handleDeleteLocalWeb = async (host: SavedWebHost) => {
    const key = `delete:${host.id}`;
    setBusyKey(key);
    try {
      await removeSavedWebHost(host.id);
      await onConnected();
      toast.success(t('settings:webService.clientHostDeleted', '已删除'));
    } catch (error) {
      toast.error(
        formatHostConnectError(
          error,
          t('settings:webService.clientDeleteFailed', '删除失败'),
          t(
            'settings:webService.sshLoginRejected',
            'SSH 拒绝登录。核对用户名、密码或密钥。'
          )
        )
      );
    } finally {
      setBusyKey(null);
    }
  };

  const handleConnectDiscoveredHost = async (host: DiscoveredHost) => {
    const key = `lan:${host.host_id || host.origin}`;
    setBusyKey(key);
    try {
      const result = await hostClientApi.connect({ origin: host.origin });
      if (result.profile?.connected) {
        void reconcileRemoteHostAccount(result.profile);
      }
      await onConnected();
      if (result.profile.connected) {
        toast.success(t('settings:webService.clientConnected', '已连接'));
      }
      onClose();
    } catch (error) {
      if (isNeedsTokenError(error)) {
        setOrigin(host.origin);
        setCode('');
        setActiveProfileId(undefined);
        setReauthTargetName(host.name || null);
        setViewMode('create');
        toast.error(t('settings:webService.clientNeedsCode', '请输入连接码'));
        return;
      }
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
      setBusyKey(null);
    }
  };

  const handleSubmit = async (event?: React.FormEvent) => {
    event?.preventDefault();
    const effectiveCode = (
      code.trim() || (parsedFromOrigin ? origin.trim() : '')
    ).trim();
    const trimmedOrigin =
      (parsedFromOrigin ? '' : origin.trim()) ||
      parsedInvitation?.endpoints[0]?.origin ||
      '';

    if (!trimmedOrigin) {
      toast.error(
        t('settings:webService.clientOriginRequired', '请输入 Host 地址')
      );
      return;
    }

    if (
      !effectiveCode &&
      (!isDesktop ||
        !matchedProfile?.has_credential ||
        matchedProfile.needs_token)
    ) {
      toast.error(t('settings:webService.clientNeedsCode', '请输入连接码'));
      return;
    }

    setSubmitting(true);
    try {
      if (!isDesktop) {
        const invitationEndpoints: ReachabilityEndpoint[] =
          parsedInvitation?.endpoints ?? [];
        let targetOrigin = trimmedOrigin.replace(/\/+$/, '');
        let discoveredHostId = parsedInvitation?.hostId;
        let discoveredHostName: string | undefined;

        if (invitationEndpoints.length > 0) {
          const candidates: ReachabilityEndpoint[] =
            !parsedFromOrigin && origin.trim()
              ? [{ origin: targetOrigin }, ...invitationEndpoints]
              : invitationEndpoints;
          const probed = await selectBestEndpoint(candidates, {
            expectedHostId: parsedInvitation?.hostId,
            lastGoodOrigin: targetOrigin || undefined,
          });
          if (!probed) {
            throw new Error(t('app:webConnect.notAHost'));
          }
          targetOrigin = probed.origin;
          discoveredHostId = probed.hostId ?? discoveredHostId;
          discoveredHostName = probed.name;
        } else if (!(await looksLikeDimoHost(targetOrigin))) {
          throw new Error(t('app:webConnect.notAHost'));
        }

        let accessToken = effectiveCode;
        let deviceId: string | undefined;
        if (parsedInvitation) {
          const redeemed = await redeemWebPairingToken(
            targetOrigin,
            parsedInvitation.pairingToken,
            t('app:webConnect.authFailed'),
            (reason) => t('app:webConnect.e2eeRequired', { reason })
          );
          accessToken = redeemed.accessToken;
          deviceId = redeemed.deviceId;
        }

        if (getWebRememberHosts()) {
          const saved = await upsertSavedWebHost({
            id: discoveredHostId || targetOrigin,
            hostId: discoveredHostId,
            name: discoveredHostName || defaultHostNameFromOrigin(targetOrigin),
            origin: targetOrigin,
            endpoints:
              invitationEndpoints.length > 0
                ? [{ origin: targetOrigin }, ...invitationEndpoints]
                : [{ origin: targetOrigin }],
            lastGoodOrigin: targetOrigin,
            accessToken,
            deviceId,
            trustSource: 'paired',
            lastConnectedAt: new Date().toISOString(),
          });
          switchWebHost(saved.id);
        } else {
          switchWebSession({
            baseUrl: targetOrigin,
            token: accessToken,
            hostId: discoveredHostId,
            name: discoveredHostName || defaultHostNameFromOrigin(targetOrigin),
            trustSource: 'paired',
          });
        }
        onClose();
        return;
      }

      const result = await hostClientApi.connect({
        origin: trimmedOrigin,
        token: effectiveCode || undefined,
        profile_id: matchedProfile?.id,
        ...(parsedInvitation && parsedInvitation.endpoints.length > 0
          ? { endpoints: parsedInvitation.endpoints }
          : {}),
      });
      if (result.profile?.connected) {
        void reconcileRemoteHostAccount(result.profile);
      }
      await onConnected();
      if (result.profile.connected) {
        toast.success(t('settings:webService.clientConnected', '已连接'));
      }
      if (result.stopped_host) {
        toast.success(
          t(
            'settings:webService.stoppedHostForClient',
            '已停止本机远程连接服务'
          )
        );
      }
      onClose();
    } catch (error) {
      if (error instanceof DesktopCapabilityError) {
        toast.error(
          t(
            'toolbar.desktopOnlyHostConnect',
            '请在桌面端应用中连接或切换远程 Host'
          )
        );
        return;
      }
      if (isNeedsTokenError(error)) {
        toast.error(t('settings:webService.clientNeedsCode', '请输入连接码'));
        codeInputRef.current?.focus();
        return;
      }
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
      setSubmitting(false);
    }
  };

  const showAccountSection =
    effectiveView === 'records' &&
    (visibleAccountHosts.length > 0 ||
      isAccountLoading ||
      hasAccountError ||
      accountDir.status === 'signed_out' ||
      accountDir.status === 'unsupported');

  const createTitle = reauthTargetName
    ? t('toolbar.reconnectTargetTitle', '重新连接 · {{name}}', {
        name: reauthTargetName,
      })
    : canGoBack
      ? t('toolbar.newConnection', '新建连接')
      : t('toolbar.connectHostDialogTitle', '连接远程 Host');

  return (
    <Dialog
      open
      onOpenChange={(nextOpen) => {
        if (!nextOpen && !isBusy) onClose();
      }}
    >
      <DialogContent
        data-testid="connect-host-dialog"
        className="sm:max-w-[460px]"
      >
        <DialogHeader className="text-left">
          <div className="flex min-h-8 items-center justify-between gap-2 pr-10">
            <div className="flex min-w-0 items-center gap-1.5">
              {effectiveView === 'create' && canGoBack ? (
                <button
                  type="button"
                  data-testid="connect-host-back-button"
                  onClick={handleBackToRecords}
                  disabled={isBusy}
                  aria-label={t('toolbar.backToRecords', '返回连接记录')}
                  title={t('toolbar.backToRecords', '返回连接记录')}
                  className="-ml-1 inline-flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-foreground/[0.06] hover:text-foreground disabled:cursor-not-allowed disabled:opacity-50"
                >
                  <ArrowLeft className="h-4 w-4" />
                </button>
              ) : null}
              <DialogTitle className="truncate">
                {effectiveView === 'records'
                  ? t('toolbar.connectHostDialogTitle', '连接远程 Host')
                  : createTitle}
              </DialogTitle>
            </div>

            {effectiveView === 'records' ? (
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="connect-host-new-button"
                className="h-7 shrink-0 gap-1 px-2.5 text-xs"
                disabled={isBusy}
                onClick={handleOpenCreate}
              >
                <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                {t('toolbar.newConnection', '新建连接')}
              </Button>
            ) : null}
          </div>
          <DialogDescription>
            {effectiveView === 'records'
              ? t(
                  'toolbar.connectHostRecordsDescription',
                  '选择已有连接记录一键连接，或点击右上角新建连接。'
                )
              : t(
                  'toolbar.connectHostDialogDescription',
                  '输入目标 Host 的服务地址与连接码以建立加密连接。'
                )}
          </DialogDescription>
        </DialogHeader>

        {effectiveView === 'records' ? (
          <div data-testid="connect-host-records-view" className="space-y-3.5">
            {showAccountSection ? (
              <section
                data-testid="connect-host-account-section"
                className="space-y-1.5"
              >
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5 text-xs font-medium text-foreground">
                    <Cloud
                      className="h-3.5 w-3.5 text-muted-foreground"
                      aria-hidden="true"
                    />
                    <span>{t('toolbar.accountSyncTitle', '账号同步')}</span>
                    {accountDir.status === 'ok' &&
                    visibleAccountHosts.length > 0 ? (
                      <span className="tabular-nums text-2xs text-muted-foreground">
                        ({visibleAccountHosts.length})
                      </span>
                    ) : null}
                  </div>
                  {accountDir.status !== 'signed_out' ? (
                    <button
                      type="button"
                      data-testid="connect-host-account-refresh"
                      onClick={() => void accountDir.refresh()}
                      disabled={accountDir.isLoading}
                      className="cursor-pointer rounded p-1 text-muted-foreground transition-colors hover:bg-foreground/[0.08] hover:text-foreground disabled:cursor-not-allowed disabled:opacity-50"
                      aria-label={t('toolbar.refreshHosts', '刷新主机列表')}
                      title={t('toolbar.refreshHosts', '刷新主机列表')}
                    >
                      <RefreshCw
                        className={cn(
                          'h-3 w-3',
                          accountDir.isLoading && 'animate-spin'
                        )}
                      />
                    </button>
                  ) : null}
                </div>

                <div className="overflow-hidden rounded-lg border border-border/80 bg-background/50">
                  {isAccountLoading ? (
                    <div
                      data-testid="connect-host-account-loading"
                      className="flex items-center gap-2 px-3 py-2.5 text-xs text-muted-foreground"
                    >
                      <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin" />
                      <span>
                        {t('toolbar.accountHostsLoading', '正在加载账号主机…')}
                      </span>
                    </div>
                  ) : accountDir.status === 'signed_out' ? (
                    <p
                      data-testid="connect-host-account-signed-out"
                      className="px-3 py-2.5 text-xs text-muted-foreground"
                    >
                      {t(
                        'toolbar.accountHostsSignedOut',
                        '登录 Dimo 账号后可一键连接你的其他主机。'
                      )}
                    </p>
                  ) : accountDir.status === 'unsupported' ? (
                    <p
                      data-testid="connect-host-account-unsupported"
                      className="px-3 py-2.5 text-xs text-muted-foreground"
                    >
                      {t(
                        'toolbar.accountHostsUnsupported',
                        '当前账号服务未启用主机目录。'
                      )}
                    </p>
                  ) : hasAccountError ? (
                    <div
                      data-testid="connect-host-account-error"
                      className="flex items-center justify-between gap-2 px-3 py-2.5 text-xs"
                    >
                      <span className="min-w-0 truncate text-destructive">
                        {t('toolbar.accountHostsError', '账号主机列表加载失败')}
                      </span>
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        data-testid="connect-host-account-retry"
                        className="h-6 shrink-0 px-2 text-2xs"
                        onClick={() => void accountDir.refresh()}
                      >
                        {t('toolbar.accountHostsRetry', '重试')}
                      </Button>
                    </div>
                  ) : (
                    <div className="max-h-44 divide-y divide-border/60 overflow-y-auto">
                      {visibleAccountHosts.map((host) => {
                        const key = `account:${host.hostId}`;
                        const connecting = busyKey === key;
                        const isConnected = isDesktop
                          ? profiles.some(
                              (profile) =>
                                profile.connected &&
                                profile.host_id === host.hostId
                            )
                          : host.hostId === currentWebSessionHostId ||
                            (activeWebHostId !== null &&
                              webHosts.some(
                                (saved) =>
                                  saved.id === activeWebHostId &&
                                  (saved.hostId === host.hostId ||
                                    saved.id === host.hostId)
                              ));
                        const isSaved = isDesktop
                          ? profiles.some(
                              (profile) => profile.host_id === host.hostId
                            )
                          : webHosts.some(
                              (saved) =>
                                saved.hostId === host.hostId ||
                                saved.id === host.hostId
                            );
                        const canConnect =
                          !isConnected &&
                          host.online &&
                          host.endpoints.length > 0;
                        return (
                          <div
                            key={host.hostId}
                            data-testid={`connect-host-account-item-${host.hostId}`}
                            className="flex items-center justify-between gap-2.5 px-3 py-2 transition-colors hover:bg-foreground/[0.03]"
                          >
                            <div className="min-w-0 flex-1">
                              <div className="flex min-w-0 items-center gap-1.5">
                                <span
                                  className={cn(
                                    'h-2 w-2 shrink-0 rounded-full',
                                    host.online
                                      ? 'bg-success'
                                      : 'bg-muted-foreground/40'
                                  )}
                                />
                                <span className="truncate text-xs font-medium text-foreground">
                                  {host.hostName}
                                </span>
                                {isConnected ? (
                                  <span className="shrink-0 rounded bg-success/15 px-1.5 py-0.5 text-2xs font-medium leading-none text-success">
                                    {t('toolbar.connectedBadge', '已连接')}
                                  </span>
                                ) : isSaved ? (
                                  <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-2xs font-medium leading-none text-muted-foreground">
                                    {t('toolbar.savedBadge', '已保存')}
                                  </span>
                                ) : null}
                              </div>
                              {host.routeBadges.length > 0 ? (
                                <div className="mt-1 flex flex-wrap items-center gap-1 pl-3.5">
                                  {host.routeBadges.map((badge) => (
                                    <span
                                      key={badge}
                                      data-testid={`connect-host-route-badge-${host.hostId}-${badge}`}
                                      className="rounded bg-muted px-1.5 py-0.5 text-2xs leading-none text-muted-foreground"
                                    >
                                      {routeKindLabel(badge, t)}
                                    </span>
                                  ))}
                                </div>
                              ) : null}
                            </div>
                            <Button
                              type="button"
                              size="sm"
                              variant={canConnect ? 'default' : 'outline'}
                              data-testid={`connect-host-account-connect-${host.hostId}`}
                              className="h-7 shrink-0 px-2.5 text-xs"
                              disabled={!canConnect || isBusy}
                              onClick={() =>
                                void handleConnectAccountHost(host)
                              }
                            >
                              {connecting ? (
                                <Loader2 className="mr-1 h-3 w-3 animate-spin" />
                              ) : null}
                              {isConnected
                                ? t('toolbar.connectedBadge', '已连接')
                                : host.online
                                  ? t('toolbar.oneClickConnect', '连接')
                                  : t('toolbar.offline', '离线')}
                            </Button>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>
              </section>
            ) : null}

            {localRecordCount > 0 ? (
              <section
                data-testid="connect-host-local-section"
                className="space-y-1.5"
              >
                <div className="flex items-center gap-1.5 text-xs font-medium text-foreground">
                  <Server
                    className="h-3.5 w-3.5 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <span>{t('toolbar.localRecordsTitle', '本地记录')}</span>
                  <span className="tabular-nums text-2xs text-muted-foreground">
                    ({localRecordCount})
                  </span>
                </div>

                <div className="overflow-hidden rounded-lg border border-border/80 bg-background/50">
                  <div className="max-h-44 divide-y divide-border/60 overflow-y-auto">
                    {isDesktop
                      ? localDesktopRecords.map((profile) => {
                          const key = `local:${profile.id}`;
                          const deleteKey = `delete:${profile.id}`;
                          const connecting = busyKey === key;
                          const deleting = busyKey === deleteKey;
                          const isSsh = isSshHostProfile(profile);
                          const otherKindLabel = isSsh
                            ? null
                            : provisionKindLabel(profile.provision_kind);
                          const needsCode =
                            !profile.connected &&
                            (profile.needs_token || !profile.has_credential);
                          return (
                            <div
                              key={profile.id}
                              data-testid={`connect-host-local-item-${profile.id}`}
                              className="group flex items-center justify-between gap-2.5 px-3 py-2 transition-colors hover:bg-foreground/[0.03]"
                            >
                              <div className="min-w-0 flex-1">
                                <div className="flex min-w-0 items-center gap-1.5">
                                  <span
                                    className={cn(
                                      'h-2 w-2 shrink-0 rounded-full',
                                      profile.connected
                                        ? 'bg-success'
                                        : needsCode
                                          ? 'bg-warning'
                                          : 'bg-muted-foreground/40'
                                    )}
                                  />
                                  <span className="truncate text-xs font-medium text-foreground">
                                    {profile.name}
                                  </span>
                                  {profile.connected ? (
                                    <span className="shrink-0 rounded bg-success/15 px-1.5 py-0.5 text-2xs font-medium leading-none text-success">
                                      {t('toolbar.connectedBadge', '已连接')}
                                    </span>
                                  ) : needsCode ? (
                                    <span className="shrink-0 rounded bg-warning/15 px-1.5 py-0.5 text-2xs font-medium leading-none text-warning">
                                      {t('toolbar.needsCodeBadge', '需连接码')}
                                    </span>
                                  ) : null}
                                  {isSsh ? (
                                    <span
                                      data-testid={`connect-host-local-ssh-badge-${profile.id}`}
                                      className="inline-flex shrink-0 items-center gap-0.5 rounded bg-foreground/[0.08] px-1.5 py-0.5 text-2xs font-medium leading-none text-foreground/80"
                                    >
                                      <Terminal
                                        className="h-2.5 w-2.5"
                                        aria-hidden="true"
                                      />
                                      SSH
                                    </span>
                                  ) : otherKindLabel ? (
                                    <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-2xs font-medium leading-none text-muted-foreground">
                                      {otherKindLabel}
                                    </span>
                                  ) : null}
                                </div>
                                <div className="mt-0.5 truncate pl-3.5 font-mono text-2xs text-muted-foreground">
                                  {savedHostAddress(profile)}
                                </div>
                              </div>
                              <div className="flex shrink-0 items-center gap-1">
                                <button
                                  type="button"
                                  data-testid={`connect-host-local-delete-${profile.id}`}
                                  onClick={() =>
                                    void handleDeleteLocalDesktop(profile)
                                  }
                                  disabled={isBusy}
                                  aria-label={t(
                                    'toolbar.deleteLocalRecord',
                                    '移除记录'
                                  )}
                                  title={t(
                                    'toolbar.deleteLocalRecord',
                                    '移除记录'
                                  )}
                                  className="inline-flex h-6 w-6 cursor-pointer items-center justify-center rounded text-muted-foreground opacity-0 transition-opacity hover:bg-destructive/10 hover:text-destructive focus-visible:opacity-100 group-hover:opacity-100 disabled:cursor-not-allowed disabled:opacity-30"
                                >
                                  {deleting ? (
                                    <Loader2 className="h-3 w-3 animate-spin" />
                                  ) : (
                                    <Trash2 className="h-3 w-3" />
                                  )}
                                </button>
                                <Button
                                  type="button"
                                  size="sm"
                                  variant={
                                    profile.connected ? 'outline' : 'default'
                                  }
                                  data-testid={`connect-host-local-connect-${profile.id}`}
                                  className="h-7 shrink-0 px-2.5 text-xs"
                                  disabled={profile.connected || isBusy}
                                  onClick={() =>
                                    void handleConnectLocalDesktop(profile)
                                  }
                                >
                                  {connecting ? (
                                    <Loader2 className="mr-1 h-3 w-3 animate-spin" />
                                  ) : null}
                                  {profile.connected
                                    ? t('toolbar.connectedBadge', '已连接')
                                    : needsCode
                                      ? t('toolbar.reconnectHost', '重连')
                                      : t('toolbar.oneClickConnect', '连接')}
                                </Button>
                              </div>
                            </div>
                          );
                        })
                      : localWebRecords.map((host) => {
                          const deleteKey = `delete:${host.id}`;
                          const deleting = busyKey === deleteKey;
                          const isConnected =
                            activeWebHostId === host.id ||
                            (Boolean(host.hostId) &&
                              host.hostId === currentWebSessionHostId);
                          return (
                            <div
                              key={host.id}
                              data-testid={`connect-host-local-item-${host.id}`}
                              className="group flex items-center justify-between gap-2.5 px-3 py-2 transition-colors hover:bg-foreground/[0.03]"
                            >
                              <div className="min-w-0 flex-1">
                                <div className="flex min-w-0 items-center gap-1.5">
                                  <span
                                    className={cn(
                                      'h-2 w-2 shrink-0 rounded-full',
                                      isConnected
                                        ? 'bg-success'
                                        : 'bg-muted-foreground/40'
                                    )}
                                  />
                                  <span className="truncate text-xs font-medium text-foreground">
                                    {host.name}
                                  </span>
                                  {isConnected ? (
                                    <span className="shrink-0 rounded bg-success/15 px-1.5 py-0.5 text-2xs font-medium leading-none text-success">
                                      {t('toolbar.connectedBadge', '已连接')}
                                    </span>
                                  ) : null}
                                </div>
                                <div className="mt-0.5 truncate pl-3.5 font-mono text-2xs text-muted-foreground">
                                  {host.lastGoodOrigin || host.origin}
                                </div>
                              </div>
                              <div className="flex shrink-0 items-center gap-1">
                                <button
                                  type="button"
                                  data-testid={`connect-host-local-delete-${host.id}`}
                                  onClick={() =>
                                    void handleDeleteLocalWeb(host)
                                  }
                                  disabled={isBusy}
                                  aria-label={t(
                                    'toolbar.deleteLocalRecord',
                                    '移除记录'
                                  )}
                                  title={t(
                                    'toolbar.deleteLocalRecord',
                                    '移除记录'
                                  )}
                                  className="inline-flex h-6 w-6 cursor-pointer items-center justify-center rounded text-muted-foreground opacity-0 transition-opacity hover:bg-destructive/10 hover:text-destructive focus-visible:opacity-100 group-hover:opacity-100 disabled:cursor-not-allowed disabled:opacity-30"
                                >
                                  {deleting ? (
                                    <Loader2 className="h-3 w-3 animate-spin" />
                                  ) : (
                                    <Trash2 className="h-3 w-3" />
                                  )}
                                </button>
                                <Button
                                  type="button"
                                  size="sm"
                                  variant={isConnected ? 'outline' : 'default'}
                                  data-testid={`connect-host-local-connect-${host.id}`}
                                  className="h-7 shrink-0 px-2.5 text-xs"
                                  disabled={isConnected || isBusy}
                                  onClick={() => handleConnectLocalWeb(host)}
                                >
                                  {isConnected
                                    ? t('toolbar.connectedBadge', '已连接')
                                    : t('toolbar.oneClickConnect', '连接')}
                                </Button>
                              </div>
                            </div>
                          );
                        })}
                  </div>
                </div>
              </section>
            ) : null}

            {unsavedDiscovered.length > 0 ? (
              <section
                data-testid="connect-host-lan-section"
                className="space-y-1.5"
              >
                <div className="flex items-center gap-1.5 text-xs font-medium text-foreground">
                  <Server
                    className="h-3.5 w-3.5 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <span>
                    {t('toolbar.discoveredHosts', '局域网发现的主机')}
                  </span>
                </div>
                <div className="max-h-32 divide-y divide-border/60 overflow-y-auto rounded-lg border border-border/80 bg-background/50">
                  {unsavedDiscovered.map((host) => {
                    const id = host.host_id || host.origin;
                    const key = `lan:${id}`;
                    const connecting = busyKey === key;
                    return (
                      <div
                        key={id}
                        data-testid={`connect-host-lan-item-${id}`}
                        className="flex items-center justify-between gap-2.5 px-3 py-2"
                      >
                        <div className="min-w-0 flex-1">
                          <div className="truncate text-xs font-medium text-foreground">
                            {host.name || host.origin}
                          </div>
                          <div className="truncate font-mono text-2xs text-muted-foreground">
                            {host.origin}
                          </div>
                        </div>
                        <Button
                          type="button"
                          size="sm"
                          variant="outline"
                          className="h-7 shrink-0 px-2.5 text-xs"
                          disabled={isBusy}
                          onClick={() => void handleConnectDiscoveredHost(host)}
                        >
                          {connecting ? (
                            <Loader2 className="mr-1 h-3 w-3 animate-spin" />
                          ) : null}
                          {t('toolbar.oneClickConnect', '连接')}
                        </Button>
                      </div>
                    );
                  })}
                </div>
              </section>
            ) : null}
          </div>
        ) : (
          <form
            data-testid="connect-host-create-form"
            onSubmit={(event) => void handleSubmit(event)}
            className="space-y-3.5"
          >
            <div className="space-y-1.5">
              <Label htmlFor="connect-host-origin">
                {t('settings:webService.manualOriginLabel', 'Host 地址')}
              </Label>
              <TextInput
                id="connect-host-origin"
                ref={originInputRef}
                label={t('settings:webService.manualOriginLabel', 'Host 地址')}
                isLabelHidden
                value={origin}
                onChange={setOrigin}
                placeholder={t(
                  'settings:webService.manualOriginPlaceholder',
                  '192.168.1.10:17891'
                )}
                width="100%"
                className="[&_input]:font-mono [&_input]:text-sm"
              />
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="connect-host-code">
                {t('settings:webService.clientCodeLabel', '连接码')}
              </Label>
              <TextInput
                id="connect-host-code"
                ref={codeInputRef}
                label={t('settings:webService.clientCodeLabel', '连接码')}
                isLabelHidden
                value={code}
                onChange={setCode}
                placeholder={t('toolbar.connectCodePlaceholder')}
                width="100%"
                className="[&_input]:font-mono [&_input]:text-sm"
              />
              {hasEmbeddedEndpoints ? (
                <p className="text-xs text-success">
                  {t('toolbar.pairingDetected')}
                </p>
              ) : null}
            </div>

            <DialogFooter className="pt-1">
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={canGoBack ? handleBackToRecords : onClose}
                disabled={isBusy}
              >
                {canGoBack
                  ? t('common:buttons.back', '返回')
                  : t('common:cancel', '取消')}
              </Button>
              <Button
                type="submit"
                size="sm"
                data-dialog-primary="true"
                disabled={isBusy}
              >
                {submitting ? (
                  <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
                ) : null}
                {t('settings:webService.clientConnect', '连接')}
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}
