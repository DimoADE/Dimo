import type { Config, Environment, JsonValue } from 'shared/types';
import {
  isPortablePreferenceKey,
  readDesktopSharedPreferenceSection,
  writeDesktopSharedPreferenceSection,
} from '@/lib/frontendPreferences';
import type { RouterOverview } from './account';
import type { AccountHostKind } from './hostIdentity';

export const ACCOUNT_HOST_CONFIGS_STORAGE_KEY = 'dimo.account.hostConfigs.v1';
export const DESKTOP_SHARED_HOST_CONFIGS_KEY = '__account_host_configs_v1';
export const ACCOUNT_HOST_CONFIGS_EVENT = 'dimo:account-host-configs-changed';
export const AUTO_SYNC_DEBOUNCE_MS = 800;
/** Leases last 30 days; renewing on a timer keeps the relay up without relying on window focus. */
export const RELAY_LEASE_RENEW_INTERVAL_MS = 6 * 60 * 60 * 1000;
export const RELAY_LEASE_MIN_REMAINING_SECONDS = 900;
/** Minimum interval between automatic lease renewals triggered by `host-tunnel-lease-rejected`. */
export const RELAY_LEASE_REJECTED_COOLDOWN_MS = 60 * 1000;
/** Lease errors that mean the account or host can no longer use the relay; others are transient. */
export const RELAY_LEASE_TERMINAL_ERRORS = new Set([
  'signed_out',
  'account_disabled',
  'host_id_conflict',
  'invalid_host_id',
  'host_revoked',
]);

type NonPortableUserConfigKey =
  | 'config_version'
  | 'disclaimer_acknowledged'
  | 'onboarding_acknowledged'
  | 'workspace_dir'
  | 'last_app_version'
  | 'github';

export type PortableUserConfig = Omit<Config, NonPortableUserConfigKey>;

export type HostAgentEnablementItem = {
  agentId: string;
  displayName: string;
  enabled: boolean;
  position: number;
  builtIn: boolean;
};

export type AccountHostConfigSnapshot = {
  schemaVersion: 1;
  accountKey: string;
  hostId: string;
  hostName: string;
  kind: AccountHostKind;
  osType: string;
  osArch: string;
  updatedAt: string;
  fingerprint: string;
  dimoSettings: {
    userConfig: Partial<PortableUserConfig>;
    frontendPreferences: Record<string, JsonValue>;
  };
  agents: HostAgentEnablementItem[];
};

export type ImportHostConfigOptions = {
  includeSettings: boolean;
  includeAgents: boolean;
};

export type ImportHostConfigResult = {
  appliedSettings: boolean;
  updatedAgentsCount: number;
  skippedMissingAgentIds: string[];
  failedAgentIds: string[];
};

export type AccountHostListEntry = {
  hostId: string;
  hostName: string;
  kind: AccountHostKind;
  osType: string;
  osArch: string;
  updatedAt: string;
  isCurrent: boolean;
  configSynced: boolean;
  snapshot: AccountHostConfigSnapshot | null;
};

export type UnsyncedHostRecord = {
  hostId: string;
  hostName: string;
  kind: AccountHostKind;
  osType: string;
  osArch: string;
  updatedAt: string;
};

export type AccountBucket = {
  hosts: Record<string, AccountHostConfigSnapshot>;
  deleted: Record<string, string>;
};

export type StoredHostConfigsEnvelope = {
  version: 1;
  accounts: Record<string, AccountBucket>;
};

export type AccountHostConfigStoreState = {
  accountKey: string | null;
  currentHostId: string | null;
  hosts: AccountHostConfigSnapshot[];
  unsyncedHosts: UnsyncedHostRecord[];
  isSyncing: boolean;
  isImporting: boolean;
  lastSyncedAt: string | null;
  error: string | null;
};

export const NON_PORTABLE_USER_CONFIG_KEYS = new Set<string>([
  'config_version',
  'disclaimer_acknowledged',
  'onboarding_acknowledged',
  'workspace_dir',
  'last_app_version',
  'github',
]);


export function resolveAccountStorageKey(
  user?: RouterOverview['user'] | null
): string | null {
  if (!user) return null;
  const candidate =
    user.id?.trim() || user.username?.trim() || user.email?.trim() || '';
  return candidate ? candidate.toLowerCase() : null;
}

export function resolveLegacyAccountStorageKeys(
  user?: RouterOverview['user'] | null
): string[] {
  if (!user?.id?.trim()) return [];
  const primary = resolveAccountStorageKey(user);
  if (!primary) return [];
  const candidates = [user.username?.trim(), user.email?.trim()]
    .filter((value): value is string => Boolean(value))
    .map((value) => value.toLowerCase());
  return [...new Set(candidates)].filter((key) => key !== primary);
}

function stableStringify(value: unknown): string {
  if (value === null || typeof value !== 'object') {
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) {
    return `[${value.map((item) => stableStringify(item)).join(',')}]`;
  }
  const entries = Object.entries(value as Record<string, unknown>)
    .filter(([, entryValue]) => entryValue !== undefined)
    .sort(([left], [right]) => left.localeCompare(right));
  return `{${entries
    .map(
      ([key, entryValue]) =>
        `${JSON.stringify(key)}:${stableStringify(entryValue)}`
    )
    .join(',')}}`;
}

function hashFingerprint(input: string): string {
  let hash = 2166136261;
  for (let index = 0; index < input.length; index += 1) {
    hash ^= input.charCodeAt(index);
    hash = Math.imul(hash, 16777619);
  }
  return `v1_${(hash >>> 0).toString(16).padStart(8, '0')}_${input.length}`;
}

export function computeHostConfigFingerprint(payload: {
  hostName: string;
  kind: AccountHostKind;
  osType: string;
  osArch: string;
  dimoSettings: AccountHostConfigSnapshot['dimoSettings'];
  agents: HostAgentEnablementItem[];
}): string {
  return hashFingerprint(stableStringify(payload));
}

function snapshotConfigContentHash(
  snapshot: Pick<
    AccountHostConfigSnapshot,
    'hostName' | 'kind' | 'osType' | 'osArch' | 'dimoSettings' | 'agents'
  >
): string {
  return computeHostConfigFingerprint({
    hostName: snapshot.hostName,
    kind: snapshot.kind,
    osType: snapshot.osType,
    osArch: snapshot.osArch,
    dimoSettings: snapshot.dimoSettings,
    agents: snapshot.agents,
  });
}

export function hasHostSnapshotChanged(
  existing: AccountHostConfigSnapshot,
  next: AccountHostConfigSnapshot
): boolean {
  return (
    existing.fingerprint !== next.fingerprint ||
    snapshotConfigContentHash(existing) !== snapshotConfigContentHash(next)
  );
}

export function extractPortableUserConfig(
  config: Config
): Partial<PortableUserConfig> {
  const portable: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(config)) {
    if (NON_PORTABLE_USER_CONFIG_KEYS.has(key) || value === undefined) {
      continue;
    }
    portable[key] = value;
  }
  return portable as Partial<PortableUserConfig>;
}

export function mergePortableUserConfigOntoTarget(params: {
  targetConfig: Config;
  targetEnvironment: Environment | null;
  sourceUserConfig: Partial<PortableUserConfig>;
  sourceOsType: string;
}): Config {
  const { targetConfig, targetEnvironment, sourceUserConfig, sourceOsType } =
    params;
  const sameOs =
    Boolean(sourceOsType) &&
    Boolean(targetEnvironment?.os_type) &&
    sourceOsType.trim().toLowerCase() ===
      targetEnvironment!.os_type.trim().toLowerCase();

  const sanitizedUpdates: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(sourceUserConfig)) {
    if (NON_PORTABLE_USER_CONFIG_KEYS.has(key) || value === undefined) {
      continue;
    }
    if (key === 'default_terminal_shell' && !sameOs) {
      continue;
    }
    if (
      key === 'editor' &&
      !sameOs &&
      value &&
      typeof value === 'object' &&
      'custom_command' in (value as Record<string, unknown>)
    ) {
      sanitizedUpdates[key] = {
        ...(value as Record<string, unknown>),
        custom_command: targetConfig.editor.custom_command,
      };
      continue;
    }
    sanitizedUpdates[key] = value;
  }

  return {
    ...targetConfig,
    ...(sanitizedUpdates as Partial<Config>),
    config_version: targetConfig.config_version,
    disclaimer_acknowledged: targetConfig.disclaimer_acknowledged,
    onboarding_acknowledged: targetConfig.onboarding_acknowledged,
    workspace_dir: targetConfig.workspace_dir,
    last_app_version: targetConfig.last_app_version,
    github: targetConfig.github,
  };
}

export function coerceSnapshot(
  raw: unknown,
  expectedAccountKey?: string
): AccountHostConfigSnapshot | null {
  if (!raw || typeof raw !== 'object') return null;
  const candidate = raw as Partial<AccountHostConfigSnapshot>;
  if (
    typeof candidate.hostId !== 'string' ||
    !candidate.hostId.trim() ||
    typeof candidate.hostName !== 'string' ||
    !candidate.hostName.trim()
  ) {
    return null;
  }
  const accountKey =
    typeof candidate.accountKey === 'string' && candidate.accountKey.trim()
      ? candidate.accountKey.trim().toLowerCase()
      : (expectedAccountKey ?? '');
  if (!accountKey) return null;
  if (expectedAccountKey && accountKey !== expectedAccountKey) {
    return null;
  }
  const kind: AccountHostKind =
    candidate.kind === 'local' ||
    candidate.kind === 'ssh' ||
    candidate.kind === 'remote' ||
    candidate.kind === 'web'
      ? candidate.kind
      : 'remote';
  const userConfig =
    candidate.dimoSettings?.userConfig &&
    typeof candidate.dimoSettings.userConfig === 'object'
      ? candidate.dimoSettings.userConfig
      : {};
  const rawPrefs =
    candidate.dimoSettings?.frontendPreferences &&
    typeof candidate.dimoSettings.frontendPreferences === 'object'
      ? candidate.dimoSettings.frontendPreferences
      : {};
  const frontendPreferences = Object.fromEntries(
    Object.entries(rawPrefs).filter(
      ([key, value]) => value !== undefined && isPortablePreferenceKey(key)
    )
  );
  const agents: HostAgentEnablementItem[] = Array.isArray(candidate.agents)
    ? candidate.agents
        .filter(
          (item): item is HostAgentEnablementItem =>
            Boolean(item) &&
            typeof item === 'object' &&
            typeof item.agentId === 'string' &&
            Boolean(item.agentId.trim())
        )
        .map((item, idx) => ({
          agentId: item.agentId,
          displayName:
            typeof item.displayName === 'string' && item.displayName.trim()
              ? item.displayName
              : item.agentId,
          enabled: Boolean(item.enabled),
          position: typeof item.position === 'number' ? item.position : idx,
          builtIn: Boolean(item.builtIn),
        }))
    : [];

  const osType = typeof candidate.osType === 'string' ? candidate.osType : '';
  const osArch = typeof candidate.osArch === 'string' ? candidate.osArch : '';
  const updatedAt =
    typeof candidate.updatedAt === 'string' && candidate.updatedAt.trim()
      ? candidate.updatedAt
      : new Date(0).toISOString();
  const dimoSettings = {
    userConfig,
    frontendPreferences,
  };
  const fingerprint =
    typeof candidate.fingerprint === 'string' && candidate.fingerprint
      ? candidate.fingerprint
      : computeHostConfigFingerprint({
          hostName: candidate.hostName.trim(),
          kind,
          osType,
          osArch,
          dimoSettings,
          agents,
        });

  return {
    schemaVersion: 1,
    accountKey,
    hostId: candidate.hostId.trim(),
    hostName: candidate.hostName.trim(),
    kind,
    osType,
    osArch,
    updatedAt,
    fingerprint,
    dimoSettings,
    agents,
  };
}

function emptyEnvelope(): StoredHostConfigsEnvelope {
  return { version: 1, accounts: {} };
}

function parseEnvelope(raw: unknown): StoredHostConfigsEnvelope {
  if (!raw || typeof raw !== 'object') return emptyEnvelope();
  const obj = raw as Partial<StoredHostConfigsEnvelope>;
  if (!obj.accounts || typeof obj.accounts !== 'object') {
    return emptyEnvelope();
  }
  const accounts: Record<string, AccountBucket> = {};
  for (const [rawKey, rawBucket] of Object.entries(obj.accounts)) {
    const accountKey = rawKey.trim().toLowerCase();
    if (!accountKey || !rawBucket || typeof rawBucket !== 'object') continue;
    const bucketObj = rawBucket as Partial<AccountBucket>;
    const hosts: Record<string, AccountHostConfigSnapshot> = {};
    if (bucketObj.hosts && typeof bucketObj.hosts === 'object') {
      for (const value of Object.values(bucketObj.hosts)) {
        const parsed = coerceSnapshot(value, accountKey);
        if (parsed) {
          hosts[parsed.hostId] = parsed;
        }
      }
    }
    const deleted: Record<string, string> = {};
    if (bucketObj.deleted && typeof bucketObj.deleted === 'object') {
      for (const [hostId, deletedAt] of Object.entries(bucketObj.deleted)) {
        if (
          hostId.trim() &&
          typeof deletedAt === 'string' &&
          deletedAt.trim()
        ) {
          deleted[hostId.trim()] = deletedAt;
        }
      }
    }
    accounts[accountKey] = { hosts, deleted };
  }
  return { version: 1, accounts };
}

function readLocalStorageEnvelope(): StoredHostConfigsEnvelope {
  if (typeof window === 'undefined') return emptyEnvelope();
  try {
    const raw = window.localStorage.getItem(ACCOUNT_HOST_CONFIGS_STORAGE_KEY);
    if (!raw) return emptyEnvelope();
    return parseEnvelope(JSON.parse(raw));
  } catch {
    return emptyEnvelope();
  }
}

function writeLocalStorageEnvelope(envelope: StoredHostConfigsEnvelope): void {
  if (typeof window === 'undefined') return;
  const encoded = JSON.stringify(envelope);
  if (
    window.localStorage.getItem(ACCOUNT_HOST_CONFIGS_STORAGE_KEY) === encoded
  ) {
    return;
  }
  window.localStorage.setItem(ACCOUNT_HOST_CONFIGS_STORAGE_KEY, encoded);
  window.dispatchEvent(new Event(ACCOUNT_HOST_CONFIGS_EVENT));
}

export function compareIsoTimestamps(left: string, right: string): number {
  const leftTime = Date.parse(left);
  const rightTime = Date.parse(right);
  if (Number.isFinite(leftTime) && Number.isFinite(rightTime)) {
    return leftTime - rightTime;
  }
  return left.localeCompare(right);
}

export function mergeAccountBuckets(
  left: AccountBucket | undefined,
  right: AccountBucket | undefined
): AccountBucket {
  const deleted: Record<string, string> = { ...(left?.deleted ?? {}) };
  for (const [hostId, deletedAt] of Object.entries(right?.deleted ?? {})) {
    const prev = deleted[hostId];
    if (!prev || compareIsoTimestamps(deletedAt, prev) > 0) {
      deleted[hostId] = deletedAt;
    }
  }

  const hosts: Record<string, AccountHostConfigSnapshot> = {};
  for (const source of [left?.hosts ?? {}, right?.hosts ?? {}]) {
    for (const [hostId, snapshot] of Object.entries(source)) {
      const deletedAt = deleted[hostId];
      if (
        deletedAt &&
        compareIsoTimestamps(deletedAt, snapshot.updatedAt) >= 0
      ) {
        continue;
      }
      const existing = hosts[hostId];
      if (
        !existing ||
        compareIsoTimestamps(snapshot.updatedAt, existing.updatedAt) > 0
      ) {
        hosts[hostId] = snapshot;
      }
    }
  }

  return { hosts, deleted };
}

function mergeEnvelopes(
  left: StoredHostConfigsEnvelope,
  right: StoredHostConfigsEnvelope
): StoredHostConfigsEnvelope {
  const keys = new Set<string>([
    ...Object.keys(left.accounts),
    ...Object.keys(right.accounts),
  ]);
  const accounts: Record<string, AccountBucket> = {};
  for (const key of keys) {
    accounts[key] = mergeAccountBuckets(
      left.accounts[key],
      right.accounts[key]
    );
  }
  return { version: 1, accounts };
}

export async function readCombinedEnvelope(): Promise<StoredHostConfigsEnvelope> {
  const local = readLocalStorageEnvelope();
  const desktopSharedRaw = await readDesktopSharedPreferenceSection<unknown>(
    DESKTOP_SHARED_HOST_CONFIGS_KEY
  );
  if (!desktopSharedRaw) {
    return local;
  }
  return mergeEnvelopes(local, parseEnvelope(desktopSharedRaw));
}

export async function persistCombinedEnvelope(
  envelope: StoredHostConfigsEnvelope
): Promise<void> {
  writeLocalStorageEnvelope(envelope);
  await writeDesktopSharedPreferenceSection(
    DESKTOP_SHARED_HOST_CONFIGS_KEY,
    envelope as unknown as JsonValue
  );
}

