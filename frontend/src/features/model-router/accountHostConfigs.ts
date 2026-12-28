import {
  useCallback,
  useContext,
  useEffect,
  useRef,
  useSyncExternalStore,
} from 'react';
import { QueryClientContext, type QueryClient } from '@tanstack/react-query';

import { useUserSystem } from '@/components/ConfigProvider';
import { agentManagementApi } from '@/features/agent-management';
import i18n from '@/i18n';
import { useKeyBindingOverridesStore } from '@/keyboard/useKeyBindingOverrides';
import {
  configApi,
  frontendPreferencesApi,
  hostClientApi,
  hostTunnelApi,
} from '@/lib/api';
import { backendListen } from '@/lib/backendTransport';
import {
  SETTINGS_CHANGED_EVENT,
  applyImportedFrontendPreferences,
  collectPortableFrontendPreferences,
  ownsLocalDesktopPreferences,
} from '@/lib/frontendPreferences';
import { initColorThemes } from '@/lib/theme/colorThemeStore';
import { getBackendTransport } from '@/lib/transport';
import { initAccentColor } from '@/lib/uiAccent';
import { initMonoFont } from '@/lib/uiFont';
import { getUiLanguage } from '@/lib/uiLanguage';
import { initUiZoom } from '@/lib/uiZoom';
import { useEditorSettingsStore } from '@/stores/useEditorSettingsStore';

import {
  AccountError,
  DESKTOP_SHARED_ACCOUNT_OWNER_KEY,
  accountApi,
  accountToken,
  writeHostBoundAccount,
  type AccountOwnerSummary,
  type RouterOverview,
} from './account';
import {
  isSameHostId,
  isSyntheticFallbackHostId,
  resetHostIdentityCacheForTests,
  resolveCurrentHostIdentity,
  type AccountHostKind,
} from './hostIdentity';
import { useDimoAccount } from './useDimoAccount';

export { resolveCurrentHostIdentity, type AccountHostKind };

import {
  ACCOUNT_HOST_CONFIGS_STORAGE_KEY,
  ACCOUNT_HOST_CONFIGS_EVENT,
  ACTIVE_TOKEN_FALLBACK_ACCOUNT_KEY,
  AUTO_SYNC_DEBOUNCE_MS,
  RELAY_LEASE_RENEW_INTERVAL_MS,
  RELAY_LEASE_MIN_REMAINING_SECONDS,
  RELAY_LEASE_REJECTED_COOLDOWN_MS,
  RELAY_LEASE_TERMINAL_ERRORS,
  HostAgentEnablementItem,
  AccountHostConfigSnapshot,
  ImportHostConfigOptions,
  ImportHostConfigResult,
  AccountHostListEntry,
  UnsyncedHostRecord,
  AccountBucket,
  StoredHostConfigsEnvelope,
  AccountHostConfigStoreState,
  resolveAccountStorageKey,
  resolveLegacyAccountStorageKeys,
  computeHostConfigFingerprint,
  hasHostSnapshotChanged,
  extractPortableUserConfig,
  mergePortableUserConfigOntoTarget,
  coerceSnapshot,
  compareIsoTimestamps,
  mergeAccountBuckets,
  readCombinedEnvelope,
  persistCombinedEnvelope,
  findPersistedRevokedHostTombstone,
  reconcileRevokedHostsForSync,
  persistRevokedHostTombstone,
  clearPersistedRevokedHostTombstone,
  clearAccountRevokedHostTombstones,
} from './accountHostConfigStorage';

export {
  ACCOUNT_HOST_CONFIGS_STORAGE_KEY,
  DESKTOP_SHARED_HOST_CONFIGS_KEY,
  computeHostConfigFingerprint,
  extractPortableUserConfig,
  mergePortableUserConfigOntoTarget,
  resolveAccountStorageKey,
  resolveLegacyAccountStorageKeys,
  type AccountHostConfigSnapshot,
  type AccountHostListEntry,
  type HostAgentEnablementItem,
  type ImportHostConfigOptions,
  type ImportHostConfigResult,
  type PortableUserConfig,
} from './accountHostConfigStorage';

let storeState: AccountHostConfigStoreState = {
  accountKey: null,
  currentHostId: null,
  hosts: [],
  unsyncedHosts: [],
  isSyncing: false,
  isImporting: false,
  lastSyncedAt: null,
  error: null,
};

let importingDepth = 0;
let activeSyncPromise: Promise<AccountHostConfigSnapshot[]> | null = null;
let activeSyncAccountKey: string | null = null;
let lastIssuedRelayLease: {
  accountKey: string;
  hostId: string;
  expiresAt: number;
} | null = null;
let terminalRelayLeaseFailure: {
  accountKey: string;
  hostId: string;
  code: string;
} | null = null;
let lastLeaseRejectedRenewAt = 0;
const storeListeners = new Set<() => void>();

function emitStore(next: Partial<AccountHostConfigStoreState>): void {
  storeState = { ...storeState, ...next };
  for (const listener of storeListeners) {
    listener();
  }
}

function subscribeStore(listener: () => void): () => void {
  storeListeners.add(listener);
  return () => {
    storeListeners.delete(listener);
  };
}

function getStoreSnapshot(): AccountHostConfigStoreState {
  return storeState;
}

async function captureCurrentHostSnapshotWithMeta(accountKey: string): Promise<{
  snapshot: AccountHostConfigSnapshot;
  agentsLoaded: boolean;
}> {
  agentManagementApi.invalidateBarCache?.();
  let agentsLoaded = true;
  const [identity, systemInfo, frontendPreferences, agentRows] =
    await Promise.all([
      resolveCurrentHostIdentity(),
      configApi.getConfig(),
      collectPortableFrontendPreferences(),
      agentManagementApi.bar().catch(() => {
        agentsLoaded = false;
        return [];
      }),
    ]);

  const userConfig = extractPortableUserConfig(systemInfo.config);
  const agents: HostAgentEnablementItem[] = [...agentRows]
    .sort((left, right) => left.position - right.position)
    .map((agent, index) => ({
      agentId: agent.agent_id,
      displayName: agent.display_name || agent.agent_id,
      enabled: Boolean(agent.enabled),
      position: typeof agent.position === 'number' ? agent.position : index,
      builtIn: Boolean(agent.built_in),
    }));

  const osType = systemInfo.environment?.os_type ?? '';
  const osArch = systemInfo.environment?.os_architecture ?? '';
  const dimoSettings = {
    userConfig,
    frontendPreferences,
  };
  const fingerprint =
    identity.fingerprint?.trim() ||
    computeHostConfigFingerprint({
      hostName: identity.hostName,
      kind: identity.kind,
      osType,
      osArch,
      dimoSettings,
      agents,
    });

  return {
    agentsLoaded,
    snapshot: {
      schemaVersion: 1,
      accountKey,
      hostId: identity.hostId,
      hostName: identity.hostName,
      kind: identity.kind,
      osType,
      osArch,
      updatedAt: new Date().toISOString(),
      fingerprint,
      dimoSettings,
      agents,
    },
  };
}

export async function captureCurrentHostSnapshot(
  accountKey: string
): Promise<AccountHostConfigSnapshot> {
  const { snapshot } = await captureCurrentHostSnapshotWithMeta(accountKey);
  return snapshot;
}

function sortHostSnapshots(
  hosts: Iterable<AccountHostConfigSnapshot>,
  currentHostId: string | null
): AccountHostConfigSnapshot[] {
  return [...hosts].sort((left, right) => {
    const leftCurrent = left.hostId === currentHostId;
    const rightCurrent = right.hostId === currentHostId;
    if (leftCurrent !== rightCurrent) {
      return leftCurrent ? -1 : 1;
    }
    return compareIsoTimestamps(right.updatedAt, left.updatedAt);
  });
}

function isIgnorableCloudSyncError(cause: unknown): boolean {
  return (
    cause instanceof AccountError &&
    (cause.code === 'unsupported' || cause.code === 'network')
  );
}

function parseAccountOwnerSummary(raw: unknown): AccountOwnerSummary | null {
  let candidate = raw;
  if (typeof candidate === 'string' && candidate.trim().startsWith('{')) {
    try {
      candidate = JSON.parse(candidate);
    } catch {
      return null;
    }
  }
  if (!candidate || typeof candidate !== 'object') return null;
  const obj = candidate as Record<string, unknown>;
  const username = typeof obj.username === 'string' ? obj.username.trim() : '';
  if (!username) return null;
  const displayName =
    typeof obj.displayName === 'string' && obj.displayName.trim()
      ? obj.displayName.trim()
      : username;
  const avatarUrl =
    typeof obj.avatarUrl === 'string' && obj.avatarUrl.trim()
      ? obj.avatarUrl.trim()
      : null;
  return { username, displayName, avatarUrl };
}

type RemoteHostProfileSummary = {
  id?: string | null;
  host_id?: string | null;
  origin?: string | null;
};

let ownerRefresh = 0;

export async function reconcileRemoteHostAccount(
  requested?: RemoteHostProfileSummary
): Promise<void> {
  const transport = getBackendTransport();
  if (transport.environment !== 'remote-desktop') return;
  const status = await hostClientApi.status().catch(() => null);
  const profile = status?.profile;
  if (!status?.connected || !profile || getBackendTransport() !== transport)
    return;
  if (requested?.id && requested.id !== profile.id) return;
  if (requested?.host_id && requested.host_id !== profile.host_id) return;

  const refresh = ++ownerRefresh;
  const preferences = await frontendPreferencesApi.get().catch(() => null);
  if (
    !preferences ||
    refresh !== ownerRefresh ||
    getBackendTransport() !== transport
  )
    return;

  const hostId = profile.host_id?.trim().replace(/^host:/, '');
  const origin = profile.origin.trim().replace(/\/+$/, '');
  const owner = parseAccountOwnerSummary(
    preferences[DESKTOP_SHARED_ACCOUNT_OWNER_KEY]
  );
  writeHostBoundAccount(
    [
      profile.id,
      `profile:${profile.id}`,
      hostId,
      hostId ? `host:${hostId}` : null,
      origin,
      origin ? `origin:${origin}` : null,
    ],
    owner
  );
}

function isRemoteAccountWindow(): boolean {
  const { environment } = getBackendTransport();
  return environment !== 'web' && !ownsLocalDesktopPreferences(environment);
}

function hasFreshIssuedRelayLease(
  accountKey: string | null,
  hostId: string
): boolean {
  if (!accountKey || !lastIssuedRelayLease) return false;
  const accountMatches =
    lastIssuedRelayLease.accountKey === accountKey ||
    lastIssuedRelayLease.accountKey === ACTIVE_TOKEN_FALLBACK_ACCOUNT_KEY;
  if (!accountMatches || !isSameHostId(lastIssuedRelayLease.hostId, hostId)) {
    return false;
  }
  if (lastIssuedRelayLease.accountKey === ACTIVE_TOKEN_FALLBACK_ACCOUNT_KEY) {
    lastIssuedRelayLease = { ...lastIssuedRelayLease, accountKey };
  }
  const nowSec = Math.floor(Date.now() / 1000);
  return (
    lastIssuedRelayLease.expiresAt - nowSec > RELAY_LEASE_MIN_REMAINING_SECONDS
  );
}

function hasTerminalRelayLeaseFailure(
  accountKey: string | null,
  hostId: string
): boolean {
  if (!accountKey || !terminalRelayLeaseFailure) return false;
  const accountMatches =
    terminalRelayLeaseFailure.accountKey === accountKey ||
    terminalRelayLeaseFailure.accountKey === ACTIVE_TOKEN_FALLBACK_ACCOUNT_KEY ||
    accountKey === ACTIVE_TOKEN_FALLBACK_ACCOUNT_KEY;
  if (!accountMatches) return false;
  return (
    terminalRelayLeaseFailure.hostId === '*' ||
    isSameHostId(terminalRelayLeaseFailure.hostId, hostId)
  );
}

async function recordRevokedHostFromEvent(
  accountKey: string,
  knownHostId: string | null,
  reason: string
): Promise<void> {
  const hostId =
    knownHostId && !isSyntheticFallbackHostId(knownHostId)
      ? knownHostId
      : ((await resolveCurrentHostIdentity().catch(() => null))?.hostId ??
        null);
  if (!hostId || isSyntheticFallbackHostId(hostId)) {
    return;
  }
  if (
    terminalRelayLeaseFailure &&
    terminalRelayLeaseFailure.accountKey === accountKey &&
    terminalRelayLeaseFailure.code === reason &&
    terminalRelayLeaseFailure.hostId === '*'
  ) {
    terminalRelayLeaseFailure = {
      accountKey,
      hostId,
      code: reason,
    };
  }
  await persistRevokedHostTombstone(accountKey, hostId, reason);
}

async function issueAndApplyLocalRelayLease(
  input: {
    hostId: string;
    hostName?: string;
    osType?: string;
    osArch?: string;
  },
  accountKey?: string | null
): Promise<boolean> {
  const explicitAccountKey = accountKey ?? storeState.accountKey ?? null;
  const resolvedAccountKey =
    explicitAccountKey ?? ACTIVE_TOKEN_FALLBACK_ACCOUNT_KEY;
  try {
    const lease = await accountApi.issueRelayLease(input);
    terminalRelayLeaseFailure = null;
    await clearPersistedRevokedHostTombstone(explicitAccountKey, input.hostId);
    if (Number.isFinite(lease.expiresAt)) {
      lastIssuedRelayLease = {
        accountKey: resolvedAccountKey,
        hostId: input.hostId,
        expiresAt: lease.expiresAt,
      };
    }
    await hostTunnelApi
      .setAccountLease({
        lease_token: lease.leaseToken,
        expires_at: lease.expiresAt,
        relay_host: lease.relayHost,
        relay_port: lease.relayPort,
        tenant_origin: lease.tenantOrigin,
        host_id: lease.hostId,
        lease_version: lease.leaseVersion,
        server_id: lease.serverId ?? null,
        server_name: lease.serverName ?? null,
      })
      .catch(() => undefined);
    if (typeof window !== 'undefined') {
      window.dispatchEvent(new Event('dimo:host-tunnel-updated'));
    }
    return true;
  } catch (cause) {
    // A network blip must not tear down a working relay; the stored lease stays valid.
    if (
      cause instanceof AccountError &&
      RELAY_LEASE_TERMINAL_ERRORS.has(cause.code)
    ) {
      lastIssuedRelayLease = null;
      terminalRelayLeaseFailure = {
        accountKey: resolvedAccountKey,
        hostId: input.hostId,
        code: cause.code,
      };
      if (cause.code === 'host_revoked') {
        await persistRevokedHostTombstone(
          explicitAccountKey,
          input.hostId,
          'host_revoked'
        );
      }
      await hostTunnelApi.setAccountLease(null).catch(() => undefined);
    }
    return false;
  }
}

export async function syncCurrentHostRelayLease(options?: {
  force?: boolean;
  automatic?: boolean;
  accountKey?: string | null;
}): Promise<boolean> {
  if (
    !ownsLocalDesktopPreferences(getBackendTransport().environment) ||
    !accountToken()
  )
    return false;
  const identity = await resolveCurrentHostIdentity().catch(() => null);
  if (
    !identity ||
    identity.kind !== 'local' ||
    isSyntheticFallbackHostId(identity.hostId)
  ) {
    return false;
  }
  const explicitAccountKey =
    options?.accountKey ?? storeState.accountKey ?? null;
  const resolvedAccountKey =
    explicitAccountKey ?? ACTIVE_TOKEN_FALLBACK_ACCOUNT_KEY;
  const automatic = options?.automatic ?? false;
  if (automatic) {
    if (hasTerminalRelayLeaseFailure(resolvedAccountKey, identity.hostId)) {
      return false;
    }
    const envelope = await readCombinedEnvelope();
    const persistedTombstone = findPersistedRevokedHostTombstone(
      envelope,
      explicitAccountKey,
      identity.hostId
    );
    if (persistedTombstone) {
      terminalRelayLeaseFailure = {
        accountKey: resolvedAccountKey,
        hostId: identity.hostId,
        code: persistedTombstone.reason,
      };
      return false;
    }
  }
  const force = options?.force ?? true;
  if (
    !force &&
    hasFreshIssuedRelayLease(resolvedAccountKey, identity.hostId)
  ) {
    return true;
  }
  const cachedHost = storeState.hosts.find((item) =>
    isSameHostId(item.hostId, identity.hostId)
  );
  let osType = cachedHost?.osType?.trim() || '';
  let osArch = cachedHost?.osArch?.trim() || '';
  if (!osType || !osArch) {
    const systemInfo = await configApi.getConfig().catch(() => null);
    osType = osType || systemInfo?.environment?.os_type?.trim() || '';
    osArch = osArch || systemInfo?.environment?.os_architecture?.trim() || '';
  }
  return issueAndApplyLocalRelayLease(
    {
      hostId: identity.hostId,
      hostName: identity.hostName,
      osType: osType || undefined,
      osArch: osArch || undefined,
    },
    explicitAccountKey
  );
}

export async function syncAccountHostConfigs(
  user: RouterOverview['user'] | null | undefined,
  options?: { forceSaveCurrent?: boolean }
): Promise<AccountHostConfigSnapshot[]> {
  if (isRemoteAccountWindow() && !options?.forceSaveCurrent) return [];
  const accountKey = resolveAccountStorageKey(user);
  if (!accountKey) {
    const previousAccountKey = storeState.accountKey;
    lastIssuedRelayLease = null;
    terminalRelayLeaseFailure = null;
    lastLeaseRejectedRenewAt = 0;
    if (previousAccountKey) {
      await clearAccountRevokedHostTombstones(previousAccountKey);
    }
    emitStore({
      accountKey: null,
      currentHostId: null,
      hosts: [],
      unsyncedHosts: [],
      isSyncing: false,
      error: null,
    });
    return [];
  }

  if (storeState.accountKey && storeState.accountKey !== accountKey) {
    const previousAccountKey = storeState.accountKey;
    lastIssuedRelayLease = null;
    terminalRelayLeaseFailure = null;
    lastLeaseRejectedRenewAt = 0;
    await clearAccountRevokedHostTombstones(previousAccountKey);
  }

  if (importingDepth > 0 && !options?.forceSaveCurrent) {
    return storeState.hosts;
  }

  if (
    activeSyncPromise &&
    activeSyncAccountKey === accountKey &&
    !options?.forceSaveCurrent
  ) {
    return activeSyncPromise;
  }

  emitStore({ accountKey, isSyncing: true, error: null });

  let run: Promise<AccountHostConfigSnapshot[]> | null = null;
  run = (async () => {
    try {
      const envelope = await readCombinedEnvelope();
      const legacyKeys = resolveLegacyAccountStorageKeys(user);
      let bucket: AccountBucket = envelope.accounts[accountKey] ?? {
        hosts: {},
        deleted: {},
      };
      for (const legacyKey of legacyKeys) {
        if (envelope.accounts[legacyKey]) {
          bucket = mergeAccountBuckets(bucket, envelope.accounts[legacyKey]);
        }
      }
      const remoteUnsynced: UnsyncedHostRecord[] = [];
      const cloudHosts: Record<string, AccountHostConfigSnapshot> = {};
      let cloudListLoaded = false;

      // Fetch cloud-stored snapshots & historical Host records when available.
      try {
        const remote = await accountApi.listHostConfigs();
        if (Array.isArray(remote?.hosts)) {
          cloudListLoaded = true;
          for (const rawHost of remote.hosts) {
            const parsed = coerceSnapshot(rawHost, accountKey);
            if (parsed) {
              cloudHosts[parsed.hostId] = parsed;
            }
          }
        }
        if (Array.isArray(remote?.records)) {
          for (const rawRecord of remote.records) {
            if (!rawRecord || typeof rawRecord !== 'object') continue;
            const rec = rawRecord as Record<string, unknown>;
            if (rec.configSynced === true) continue;
            const hostId =
              typeof rec.hostId === 'string' ? rec.hostId.trim() : '';
            const hostName =
              typeof rec.hostName === 'string' ? rec.hostName.trim() : '';
            if (!hostId || !hostName) continue;
            const kind: AccountHostKind =
              rec.kind === 'local' ||
              rec.kind === 'ssh' ||
              rec.kind === 'remote' ||
              rec.kind === 'web'
                ? rec.kind
                : 'local';
            remoteUnsynced.push({
              hostId,
              hostName,
              kind,
              osType: typeof rec.osType === 'string' ? rec.osType : '',
              osArch: typeof rec.osArch === 'string' ? rec.osArch : '',
              updatedAt:
                typeof rec.lastSeenAt === 'string' && rec.lastSeenAt.trim()
                  ? rec.lastSeenAt
                  : new Date(0).toISOString(),
            });
          }
        }
      } catch (cloudError) {
        if (!isIgnorableCloudSyncError(cloudError)) {
          // Non-fatal: continue with client-persisted snapshots.
        }
      }

      const { snapshot: rawCaptured, agentsLoaded } =
        await captureCurrentHostSnapshotWithMeta(accountKey);
      const isSyntheticCurrent = isSyntheticFallbackHostId(rawCaptured.hostId);

      const findMatchingHost = (
        map: Record<string, AccountHostConfigSnapshot>,
        targetHostId: string
      ): AccountHostConfigSnapshot | undefined =>
        map[targetHostId] ??
        Object.values(map).find((item) =>
          isSameHostId(item.hostId, targetHostId)
        );

      const localCurrent = findMatchingHost(bucket.hosts, rawCaptured.hostId);
      const cloudCurrent = findMatchingHost(cloudHosts, rawCaptured.hostId);
      const existingCurrent =
        localCurrent && cloudCurrent
          ? compareIsoTimestamps(
              cloudCurrent.updatedAt,
              localCurrent.updatedAt
            ) > 0
            ? cloudCurrent
            : localCurrent
          : (localCurrent ?? cloudCurrent);

      const fallbackAgents = existingCurrent?.agents.length
        ? existingCurrent.agents
        : cloudCurrent?.agents.length
          ? cloudCurrent.agents
          : null;
      const captured: AccountHostConfigSnapshot =
        rawCaptured.agents.length === 0 && fallbackAgents
          ? { ...rawCaptured, agents: fallbackAgents }
          : rawCaptured;

      const shouldUpdateLocalCurrent =
        Boolean(options?.forceSaveCurrent) ||
        !existingCurrent ||
        hasHostSnapshotChanged(existingCurrent, captured);

      const effectiveCurrent =
        shouldUpdateLocalCurrent || !existingCurrent
          ? captured
          : existingCurrent.hostId === captured.hostId
            ? existingCurrent
            : { ...existingCurrent, hostId: captured.hostId };
      const nextDeleted = { ...bucket.deleted };
      delete nextDeleted[captured.hostId];

      // When the cloud list loaded, it is authoritative for non-current hosts:
      // any non-current host absent from the cloud was deleted remotely (or is a
      // stale legacy cache entry) and must be pruned rather than re-uploaded.
      // When offline / unsupported (`cloudListLoaded === false`), keep cached
      // non-current hosts intact locally.
      const nextHosts: Record<string, AccountHostConfigSnapshot> = {};
      if (cloudListLoaded) {
        for (const [hostId, cloudSnapshot] of Object.entries(cloudHosts)) {
          if (isSameHostId(hostId, captured.hostId)) continue;
          const deletedAt = nextDeleted[hostId];
          if (
            deletedAt &&
            compareIsoTimestamps(deletedAt, cloudSnapshot.updatedAt) >= 0
          ) {
            continue;
          }
          nextHosts[hostId] = cloudSnapshot;
        }
      } else {
        for (const [hostId, localSnapshot] of Object.entries(bucket.hosts)) {
          if (isSameHostId(hostId, captured.hostId)) continue;
          nextHosts[hostId] = localSnapshot;
        }
      }
      if (!isSyntheticCurrent) {
        nextHosts[captured.hostId] = effectiveCurrent;
      }

      const currentDeletedOnCloud =
        cloudListLoaded &&
        !cloudCurrent &&
        Boolean(localCurrent) &&
        !shouldUpdateLocalCurrent;

      const { nextRevokedHosts, currentTombstone } =
        reconcileRevokedHostsForSync({
          accountKey,
          bucketRevokedHosts: bucket.revokedHosts,
          hostId: captured.hostId,
          isSyntheticCurrent,
          cloudListLoaded,
          cloudHasCurrent: Boolean(cloudCurrent),
          currentDeletedOnCloud,
          inMemoryHostRevoked:
            hasTerminalRelayLeaseFailure(accountKey, captured.hostId) &&
            terminalRelayLeaseFailure?.code === 'host_revoked',
        });

      if (cloudListLoaded && Boolean(cloudCurrent)) {
        if (
          hasTerminalRelayLeaseFailure(accountKey, captured.hostId) &&
          (terminalRelayLeaseFailure?.code === 'host_revoked' ||
            terminalRelayLeaseFailure?.code === 'deleted_on_cloud')
        ) {
          terminalRelayLeaseFailure = null;
        }
      } else if (currentDeletedOnCloud && !isSyntheticCurrent) {
        lastIssuedRelayLease = null;
        terminalRelayLeaseFailure = {
          accountKey,
          hostId: captured.hostId,
          code: currentTombstone?.reason ?? 'deleted_on_cloud',
        };
      }

      let isCurrentHostRevoked = Boolean(currentTombstone);
      if (
        currentTombstone &&
        !hasTerminalRelayLeaseFailure(accountKey, captured.hostId)
      ) {
        terminalRelayLeaseFailure = {
          accountKey,
          hostId: captured.hostId,
          code: currentTombstone.reason,
        };
      }

      const nextBucket: AccountBucket =
        Object.keys(nextRevokedHosts).length > 0
          ? {
              hosts: nextHosts,
              deleted: nextDeleted,
              revokedHosts: nextRevokedHosts,
            }
          : {
              hosts: nextHosts,
              deleted: nextDeleted,
            };

      const nextAccounts: Record<string, AccountBucket> = {
        ...envelope.accounts,
        [accountKey]: nextBucket,
      };
      for (const legacyKey of legacyKeys) {
        delete nextAccounts[legacyKey];
      }
      const nextEnvelope: StoredHostConfigsEnvelope = {
        version: 1,
        accounts: nextAccounts,
      };
      await persistCombinedEnvelope(nextEnvelope);

      // Only the current host is owned by this client and eligible for cloud push.
      // Non-current hosts are read-only cloud projections and must never be
      // re-uploaded when deleted remotely or out of sync with stale local cache.
      // Background pushes are also suppressed while the current host carries a
      // persisted revocation / cloud-deletion tombstone.
      const allowCloudConfigPush =
        Boolean(options?.forceSaveCurrent) || !isCurrentHostRevoked;
      const snapshotsToPush: AccountHostConfigSnapshot[] = [];
      if (
        !isSyntheticCurrent &&
        allowCloudConfigPush &&
        (agentsLoaded || effectiveCurrent.agents.length > 0) &&
        (shouldUpdateLocalCurrent ||
          (cloudListLoaded &&
            cloudCurrent !== undefined &&
            hasHostSnapshotChanged(cloudCurrent, effectiveCurrent)))
      ) {
        snapshotsToPush.push(effectiveCurrent);
      }

      for (const snapshot of snapshotsToPush) {
        await accountApi.saveHostConfig(snapshot).catch(async (cause) => {
          if (cause instanceof AccountError && cause.code === 'host_revoked') {
            isCurrentHostRevoked = true;
            lastIssuedRelayLease = null;
            terminalRelayLeaseFailure = {
              accountKey,
              hostId: snapshot.hostId,
              code: 'host_revoked',
            };
            await persistRevokedHostTombstone(
              accountKey,
              snapshot.hostId,
              'host_revoked'
            );
            if (
              ownsLocalDesktopPreferences(getBackendTransport().environment) &&
              snapshot.kind === 'local'
            ) {
              await hostTunnelApi.setAccountLease(null).catch(() => undefined);
            }
            return;
          }
          if (!isIgnorableCloudSyncError(cause)) {
            console.warn('Failed to push host config to cloud account:', cause);
          }
        });
      }

      if (
        !isSyntheticCurrent &&
        currentDeletedOnCloud &&
        ownsLocalDesktopPreferences(getBackendTransport().environment) &&
        captured.kind === 'local'
      ) {
        await hostTunnelApi.setAccountLease(null).catch(() => undefined);
      }

      if (
        !isSyntheticCurrent &&
        !isCurrentHostRevoked &&
        ownsLocalDesktopPreferences(getBackendTransport().environment) &&
        captured.kind === 'local' &&
        captured.hostId &&
        !hasTerminalRelayLeaseFailure(accountKey, captured.hostId) &&
        !hasFreshIssuedRelayLease(accountKey, captured.hostId)
      ) {
        await issueAndApplyLocalRelayLease(
          {
            hostId: captured.hostId,
            hostName: captured.hostName,
            osType: captured.osType || undefined,
            osArch: captured.osArch || undefined,
          },
          accountKey
        );
      }

      const orderedHosts = isSyntheticCurrent
        ? [...Object.values(nextBucket.hosts), effectiveCurrent]
        : Object.values(nextBucket.hosts);
      const ordered = sortHostSnapshots(orderedHosts, captured.hostId);
      const filteredUnsynced = remoteUnsynced.filter(
        (item) =>
          !isSameHostId(item.hostId, captured.hostId) &&
          !ordered.some(
            (synced) =>
              isSameHostId(synced.hostId, item.hostId) ||
              synced.hostName.toLowerCase() === item.hostName.toLowerCase()
          )
      );
      emitStore({
        accountKey,
        currentHostId: captured.hostId,
        hosts: ordered,
        unsyncedHosts: filteredUnsynced,
        isSyncing: false,
        lastSyncedAt: effectiveCurrent.updatedAt,
        error: null,
      });
      return ordered;
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      emitStore({
        isSyncing: false,
        error: message,
      });
      return storeState.hosts;
    } finally {
      if (activeSyncPromise === run) {
        activeSyncPromise = null;
        activeSyncAccountKey = null;
      }
    }
  })();

  activeSyncPromise = run;
  activeSyncAccountKey = accountKey;
  return run;
}

export async function removeSavedAccountHostConfig(params: {
  user: RouterOverview['user'] | null | undefined;
  hostId: string;
}): Promise<void> {
  const accountKey = resolveAccountStorageKey(params.user);
  if (!accountKey) return;
  const targetHostId = params.hostId.trim();
  if (!targetHostId || targetHostId === storeState.currentHostId) return;

  const envelope = await readCombinedEnvelope();
  const existing = envelope.accounts[accountKey] ?? { hosts: {}, deleted: {} };
  const nextHosts = { ...existing.hosts };
  delete nextHosts[targetHostId];
  const nextBucket: AccountBucket =
    existing.revokedHosts && Object.keys(existing.revokedHosts).length > 0
      ? {
          hosts: nextHosts,
          deleted: {
            ...existing.deleted,
            [targetHostId]: new Date().toISOString(),
          },
          revokedHosts: existing.revokedHosts,
        }
      : {
          hosts: nextHosts,
          deleted: {
            ...existing.deleted,
            [targetHostId]: new Date().toISOString(),
          },
        };
  await persistCombinedEnvelope({
    version: 1,
    accounts: {
      ...envelope.accounts,
      [accountKey]: nextBucket,
    },
  });

  await accountApi.deleteHostConfig(targetHostId).catch(() => undefined);

  emitStore({
    hosts: sortHostSnapshots(
      Object.values(nextBucket.hosts),
      storeState.currentHostId
    ),
  });
}

async function refreshLiveFrontendSingletons(): Promise<void> {
  initUiZoom();
  initColorThemes();
  initAccentColor();
  initMonoFont();
  const language = getUiLanguage();
  await Promise.all([
    language === i18n.language
      ? Promise.resolve()
      : i18n.changeLanguage(language),
    useEditorSettingsStore.persist.rehydrate(),
    useKeyBindingOverridesStore.persist.rehydrate(),
  ]);
}

export async function importHostConfigToCurrentHost(params: {
  user: RouterOverview['user'] | null | undefined;
  source: AccountHostConfigSnapshot;
  options: ImportHostConfigOptions;
  queryClient?: QueryClient;
}): Promise<ImportHostConfigResult> {
  const { user, source, options, queryClient } = params;
  importingDepth += 1;
  emitStore({ isImporting: true, error: null });

  let appliedSettings = false;
  let updatedAgentsCount = 0;
  const skippedMissingAgentIds: string[] = [];
  const failedAgentIds: string[] = [];

  try {
    if (options.includeSettings) {
      const currentSystem = await configApi.getConfig();
      const mergedConfig = mergePortableUserConfigOntoTarget({
        targetConfig: currentSystem.config,
        targetEnvironment: currentSystem.environment ?? null,
        sourceUserConfig: source.dimoSettings.userConfig,
        sourceOsType: source.osType,
      });
      const savedConfig = await configApi.saveConfig(mergedConfig);
      if (queryClient) {
        queryClient.setQueryData(['user-system'], {
          ...currentSystem,
          config: savedConfig,
        });
      }
      await applyImportedFrontendPreferences(
        source.dimoSettings.frontendPreferences
      );
      await refreshLiveFrontendSingletons();
      appliedSettings = true;
    }

    if (options.includeAgents) {
      const targetAgents = await agentManagementApi.bar();
      const targetById = new Map(
        targetAgents.map((agent) => [agent.agent_id, agent])
      );

      for (const sourceAgent of source.agents) {
        const targetAgent = targetById.get(sourceAgent.agentId);
        if (!targetAgent) {
          skippedMissingAgentIds.push(sourceAgent.agentId);
          continue;
        }
        if (Boolean(targetAgent.enabled) === Boolean(sourceAgent.enabled)) {
          continue;
        }
        try {
          await agentManagementApi.setEnabled(
            sourceAgent.agentId,
            sourceAgent.enabled
          );
          updatedAgentsCount += 1;
        } catch {
          failedAgentIds.push(sourceAgent.agentId);
        }
      }

      const sourceOrderIds = [...source.agents]
        .sort((left, right) => left.position - right.position)
        .map((item) => item.agentId)
        .filter((agentId) => targetById.has(agentId));
      const seen = new Set(sourceOrderIds);
      const remainingTargetIds = [...targetAgents]
        .sort((left, right) => left.position - right.position)
        .map((agent) => agent.agent_id)
        .filter((agentId) => !seen.has(agentId));
      const desiredOrder = [...sourceOrderIds, ...remainingTargetIds];
      const currentOrder = [...targetAgents]
        .sort((left, right) => left.position - right.position)
        .map((agent) => agent.agent_id);
      const orderChanged =
        desiredOrder.length === currentOrder.length &&
        desiredOrder.some((id, index) => id !== currentOrder[index]);
      if (orderChanged) {
        await agentManagementApi.reorder(desiredOrder).catch(() => undefined);
      }
    }

    if (queryClient) {
      await queryClient.invalidateQueries({ queryKey: ['user-system'] });
    }
  } finally {
    importingDepth = Math.max(0, importingDepth - 1);
    emitStore({ isImporting: false });
  }

  await syncAccountHostConfigs(user, { forceSaveCurrent: true });

  return {
    appliedSettings,
    updatedAgentsCount,
    skippedMissingAgentIds,
    failedAgentIds,
  };
}

export function resetAccountHostConfigsForTests(): void {
  resetHostIdentityCacheForTests();
  importingDepth = 0;
  activeSyncPromise = null;
  activeSyncAccountKey = null;
  lastIssuedRelayLease = null;
  terminalRelayLeaseFailure = null;
  lastLeaseRejectedRenewAt = 0;
  emitStore({
    accountKey: null,
    currentHostId: null,
    hosts: [],
    unsyncedHosts: [],
    isSyncing: false,
    isImporting: false,
    lastSyncedAt: null,
    error: null,
  });
}

export function useAccountHostConfigs() {
  const { isSignedIn, user } = useDimoAccount();
  const queryClient = useContext(QueryClientContext);
  const state = useSyncExternalStore(
    subscribeStore,
    getStoreSnapshot,
    getStoreSnapshot
  );

  const accountKey = isSignedIn ? resolveAccountStorageKey(user) : null;

  useEffect(() => {
    if (!accountKey || !user) return;
    if (state.accountKey !== accountKey) {
      void syncAccountHostConfigs(user);
    }
  }, [accountKey, state.accountKey, user]);

  useEffect(() => {
    if (typeof window === 'undefined' || !accountKey || !user) return;
    const reloadFromStorage = (event: Event) => {
      if (
        event instanceof StorageEvent &&
        event.key !== null &&
        event.key !== ACCOUNT_HOST_CONFIGS_STORAGE_KEY
      ) {
        return;
      }
      void syncAccountHostConfigs(user);
    };
    window.addEventListener('storage', reloadFromStorage);
    window.addEventListener(ACCOUNT_HOST_CONFIGS_EVENT, reloadFromStorage);
    return () => {
      window.removeEventListener('storage', reloadFromStorage);
      window.removeEventListener(ACCOUNT_HOST_CONFIGS_EVENT, reloadFromStorage);
    };
  }, [accountKey, user]);

  const hosts =
    accountKey && state.accountKey === accountKey ? state.hosts : [];
  const unsyncedHosts =
    accountKey && state.accountKey === accountKey ? state.unsyncedHosts : [];
  const currentHostId =
    accountKey && state.accountKey === accountKey ? state.currentHostId : null;
  const currentHost =
    hosts.find((item) => item.hostId === currentHostId) ?? null;
  const otherHosts = hosts.filter((item) => item.hostId !== currentHostId);

  const hostEntries: AccountHostListEntry[] = [
    ...hosts.map((item) => ({
      hostId: item.hostId,
      hostName: item.hostName,
      kind: item.kind,
      osType: item.osType,
      osArch: item.osArch,
      updatedAt: item.updatedAt,
      isCurrent: item.hostId === currentHostId,
      configSynced: true,
      snapshot: item,
    })),
    ...unsyncedHosts.map((item) => ({
      hostId: item.hostId,
      hostName: item.hostName,
      kind: item.kind,
      osType: item.osType,
      osArch: item.osArch,
      updatedAt: item.updatedAt,
      isCurrent: false,
      configSynced: false,
      snapshot: null,
    })),
  ];

  const syncNow = useCallback(async () => {
    if (!user) return [];
    return syncAccountHostConfigs(user, { forceSaveCurrent: true });
  }, [user]);

  const importFromHost = useCallback(
    async (
      source: AccountHostConfigSnapshot,
      options: ImportHostConfigOptions
    ) => {
      return importHostConfigToCurrentHost({
        user,
        source,
        options,
        queryClient,
      });
    },
    [queryClient, user]
  );

  const removeHost = useCallback(
    async (hostId: string) => {
      await removeSavedAccountHostConfig({ user, hostId });
    },
    [user]
  );

  return {
    accountKey,
    hosts,
    hostEntries,
    currentHost,
    otherHosts,
    isSyncing: Boolean(accountKey) && state.isSyncing,
    isImporting: state.isImporting,
    lastSyncedAt:
      accountKey && state.accountKey === accountKey ? state.lastSyncedAt : null,
    error: accountKey && state.accountKey === accountKey ? state.error : null,
    syncNow,
    importFromHost,
    removeHost,
  };
}

export function AccountHostConfigSyncBridge(): null {
  const { isSignedIn, user } = useDimoAccount();
  const { config, loading } = useUserSystem();
  const remote = isRemoteAccountWindow();
  const accountKey =
    isSignedIn && !remote ? resolveAccountStorageKey(user) : null;
  useEffect(() => {
    const transport = getBackendTransport();
    if (transport.environment !== 'remote-desktop') return;
    const refresh = () => void reconcileRemoteHostAccount();
    refresh();
    window.addEventListener('focus', refresh);
    window.addEventListener(SETTINGS_CHANGED_EVENT, refresh);
    const stop = transport.onReconnected?.(refresh);
    return () => {
      stop?.();
      window.removeEventListener('focus', refresh);
      window.removeEventListener(SETTINGS_CHANGED_EVENT, refresh);
    };
  }, [remote]);
  const debounceTimerRef = useRef<number | null>(null);
  const userRef = useRef(user);
  userRef.current = user;

  const scheduleAutoSync = useCallback(() => {
    if (!userRef.current) return;
    if (debounceTimerRef.current !== null) {
      window.clearTimeout(debounceTimerRef.current);
    }
    debounceTimerRef.current = window.setTimeout(() => {
      debounceTimerRef.current = null;
      if (userRef.current) {
        void syncAccountHostConfigs(userRef.current);
      }
    }, AUTO_SYNC_DEBOUNCE_MS);
  }, []);

  // Immediate sync upon login / account identity resolution, and debounced sync when Config changes.
  const hasInitialSyncForAccountRef = useRef<string | null>(null);
  const lastSignedInAccountKeyRef = useRef<string | null>(null);
  useEffect(() => {
    if (remote) return;
    if (!isSignedIn) {
      const previousAccountKey =
        lastSignedInAccountKeyRef.current ?? storeState.accountKey;
      lastSignedInAccountKeyRef.current = null;
      hasInitialSyncForAccountRef.current = null;
      resetStoreOnSignOut(previousAccountKey);
      return;
    }
    if (accountKey) {
      lastSignedInAccountKeyRef.current = accountKey;
    }
    // While the account profile is still loading the relay lease stays in place.
    if (!accountKey || !user || loading || !config) return;
    if (hasInitialSyncForAccountRef.current !== accountKey) {
      hasInitialSyncForAccountRef.current = accountKey;
      void syncAccountHostConfigs(user);
      return;
    }
    scheduleAutoSync();
  }, [accountKey, config, isSignedIn, loading, remote, scheduleAutoSync, user]);

  useEffect(() => {
    if (
      !accountKey ||
      !ownsLocalDesktopPreferences(getBackendTransport().environment)
    )
      return;
    let disposed = false;
    let unlistenLeaseRejected: (() => void) | undefined;
    let unlistenPowerResumed: (() => void) | undefined;

    const checkFreshnessTimer = window.setInterval(
      () => {
        void syncCurrentHostRelayLease({
          force: false,
          automatic: true,
          accountKey,
        });
      },
      15 * 60 * 1000
    );
    const forceRenewTimer = window.setInterval(() => {
      void syncCurrentHostRelayLease({
        force: true,
        automatic: true,
        accountKey,
      });
    }, RELAY_LEASE_RENEW_INTERVAL_MS);

    const handleOnline = () => {
      void syncCurrentHostRelayLease({
        force: false,
        automatic: true,
        accountKey,
      });
    };
    const handleVisibilityChange = () => {
      if (document.visibilityState === 'visible') {
        void syncCurrentHostRelayLease({
          force: false,
          automatic: true,
          accountKey,
        });
      }
    };

    window.addEventListener('online', handleOnline);
    document.addEventListener('visibilitychange', handleVisibilityChange);

    void backendListen<{ reason?: string } | undefined>(
      'host-tunnel-lease-rejected',
      (payload) => {
        if (disposed) return;
        const reason =
          typeof payload?.reason === 'string' ? payload.reason.trim() : '';
        lastIssuedRelayLease = null;
        if (reason === 'host_revoked') {
          const knownHostId =
            storeState.currentHostId &&
            !isSyntheticFallbackHostId(storeState.currentHostId)
              ? storeState.currentHostId
              : null;
          terminalRelayLeaseFailure = {
            accountKey,
            hostId: knownHostId ?? '*',
            code: 'host_revoked',
          };
          void recordRevokedHostFromEvent(
            accountKey,
            knownHostId,
            'host_revoked'
          );
          return;
        }
        const now = Date.now();
        if (now - lastLeaseRejectedRenewAt < RELAY_LEASE_REJECTED_COOLDOWN_MS) {
          return;
        }
        lastLeaseRejectedRenewAt = now;
        void syncCurrentHostRelayLease({
          force: true,
          automatic: true,
          accountKey,
        });
      }
    )
      .then((stop) => {
        if (disposed) stop();
        else unlistenLeaseRejected = stop;
      })
      .catch(() => undefined);

    void backendListen<void>('system-power-resumed', () => {
      if (!disposed) {
        void syncCurrentHostRelayLease({
          force: true,
          automatic: true,
          accountKey,
        });
      }
    })
      .then((stop) => {
        if (disposed) stop();
        else unlistenPowerResumed = stop;
      })
      .catch(() => undefined);

    return () => {
      disposed = true;
      window.clearInterval(checkFreshnessTimer);
      window.clearInterval(forceRenewTimer);
      window.removeEventListener('online', handleOnline);
      document.removeEventListener('visibilitychange', handleVisibilityChange);
      unlistenLeaseRejected?.();
      unlistenPowerResumed?.();
    };
  }, [accountKey]);

  // Listen for frontend preference changes & Agent enablement/reorder events on the current Host.
  useEffect(() => {
    if (!accountKey || !user) return;
    let disposed = false;
    let unlistenAgents: (() => void) | undefined;
    let unlistenHostClient: (() => void) | undefined;

    const handlePreferenceStorage = (event: StorageEvent) => {
      if (
        event.key === ACCOUNT_HOST_CONFIGS_STORAGE_KEY ||
        event.key === 'dimo.account.token'
      ) {
        return;
      }
      scheduleAutoSync();
    };
    const handleSettingsChanged = () => {
      scheduleAutoSync();
    };

    window.addEventListener('storage', handlePreferenceStorage);
    window.addEventListener(SETTINGS_CHANGED_EVENT, handleSettingsChanged);
    window.addEventListener('host-client-changed', handleSettingsChanged);
    window.addEventListener('focus', handleSettingsChanged);

    void backendListen<void>('agent-management-snapshot-invalidated', () => {
      if (!disposed) {
        agentManagementApi.invalidateBarCache?.();
        scheduleAutoSync();
      }
    })
      .then((stop) => {
        if (disposed) stop();
        else unlistenAgents = stop;
      })
      .catch(() => undefined);

    void backendListen<void>('host-client-changed', () => {
      if (!disposed) {
        scheduleAutoSync();
      }
    })
      .then((stop) => {
        if (disposed) stop();
        else unlistenHostClient = stop;
      })
      .catch(() => undefined);

    return () => {
      disposed = true;
      unlistenAgents?.();
      unlistenHostClient?.();
      window.removeEventListener('storage', handlePreferenceStorage);
      window.removeEventListener(SETTINGS_CHANGED_EVENT, handleSettingsChanged);
      window.removeEventListener('host-client-changed', handleSettingsChanged);
      window.removeEventListener('focus', handleSettingsChanged);
      if (debounceTimerRef.current !== null) {
        window.clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }
    };
  }, [accountKey, scheduleAutoSync, user]);

  return null;
}

function resetStoreOnSignOut(previousAccountKey?: string | null): void {
  const accountKeyToClear = previousAccountKey ?? storeState.accountKey;
  lastIssuedRelayLease = null;
  terminalRelayLeaseFailure = null;
  lastLeaseRejectedRenewAt = 0;
  if (accountKeyToClear) {
    void clearAccountRevokedHostTombstones(accountKeyToClear);
  }
  if (ownsLocalDesktopPreferences(getBackendTransport().environment)) {
    void hostTunnelApi.setAccountLease(null).catch(() => undefined);
  }
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new Event('dimo:host-tunnel-updated'));
  }
  if (
    storeState.accountKey !== null ||
    storeState.hosts.length > 0 ||
    storeState.unsyncedHosts.length > 0 ||
    storeState.currentHostId !== null
  ) {
    emitStore({
      accountKey: null,
      currentHostId: null,
      hosts: [],
      unsyncedHosts: [],
      isSyncing: false,
      lastSyncedAt: null,
      error: null,
    });
  }
}
