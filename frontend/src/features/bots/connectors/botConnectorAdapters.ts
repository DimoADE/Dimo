import type {
  BotConnectorBindingRecord,
  JsonValue,
  WhoCanAskConfig,
  WhoCanAskPolicy,
} from 'shared/types';
import type {
  LocalMcpServer,
  McpMarketplaceInstallOption,
  McpMarketplaceInstallParameter,
} from '@/lib/api/config';
import {
  buildChannelConfig,
  parseSenders,
  type ChannelDraft,
} from '@/components/channels/chatChannelModel';
import type { ConnectorCatalogEntry } from '@/components/connectors/connectorCatalog';
import type { UpsertConnectorBindingInput } from './useBotConnectors';

const FORBIDDEN_SECRET_KEYS = new Set([
  'secret',
  'secret_payload',
  'secret_value',
  'secret_key',
  'client_secret',
  'app_secret',
  'signing_secret',
  'webhook_secret',
  'bot_secret',
  'api_key',
  'apikey',
  'x_api_key',
  'access_key',
  'access_key_id',
  'private_key',
  'token',
  'api_token',
  'access_token',
  'refresh_token',
  'bot_token',
  'auth_token',
  'bearer_token',
  'oauth_token',
  'personal_access_token',
  'password',
  'passwd',
  'passphrase',
  'authorization',
  'proxy_authorization',
  'cookie',
  'set_cookie',
  'credential',
  'credentials',
]);

const FORBIDDEN_SECRET_SUFFIXES = [
  '_secret',
  '_password',
  '_passwd',
  '_passphrase',
  '_api_key',
  '_apikey',
  '_access_key',
  '_private_key',
  '_token',
];

type ResolvedMcpTransport = 'stdio' | 'http' | 'sse' | null;

function isForbiddenSecretKey(rawKey: string): boolean {
  const normalized = rawKey.trim().toLowerCase().replace(/-/g, '_');
  if (FORBIDDEN_SECRET_KEYS.has(normalized)) return true;
  return FORBIDDEN_SECRET_SUFFIXES.some((suffix) =>
    normalized.endsWith(suffix)
  );
}

function isLikelyHttpHeaderKey(rawKey: string): boolean {
  const trimmed = rawKey.trim();
  if (!trimmed) return false;
  const lower = trimmed.toLowerCase();
  return (
    lower === 'authorization' ||
    lower === 'proxy-authorization' ||
    lower === 'cookie' ||
    lower.startsWith('x-') ||
    trimmed.includes('-')
  );
}

function asObject(value: unknown): Record<string, JsonValue> {
  if (value && typeof value === 'object' && !Array.isArray(value)) {
    return value as Record<string, JsonValue>;
  }
  return {};
}

function normalizeTransportToken(value: unknown): ResolvedMcpTransport {
  if (typeof value !== 'string') return null;
  const normalized = value.trim().toLowerCase().replace(/-/g, '_');
  if (normalized === 'stdio') return 'stdio';
  if (normalized === 'sse') return 'sse';
  if (normalized === 'http' || normalized === 'streamable_http') return 'http';
  return null;
}

function resolveMcpTransport(
  spec: Record<string, JsonValue>,
  option?: McpMarketplaceInstallOption | null
): ResolvedMcpTransport {
  const fromSpec =
    normalizeTransportToken(spec.transport) ??
    normalizeTransportToken(spec.type);
  if (fromSpec) return fromSpec;

  const hasCommand =
    typeof spec.command === 'string' && spec.command.trim().length > 0;
  const urlCandidate =
    (typeof spec.url === 'string' && spec.url.trim()) ||
    (typeof spec.endpoint === 'string' && spec.endpoint.trim()) ||
    '';

  if (hasCommand && !urlCandidate) return 'stdio';
  if (urlCandidate) {
    try {
      const parsed = new URL(urlCandidate);
      return parsed.pathname.toLowerCase().endsWith('/sse') ? 'sse' : 'http';
    } catch {
      return 'http';
    }
  }

  return normalizeTransportToken(option?.protocol);
}

function normalizeStringArray(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value
    .map((item) => {
      if (typeof item === 'string') return item;
      if (typeof item === 'number' || typeof item === 'boolean') {
        return String(item);
      }
      return '';
    })
    .filter((item) => item.length > 0);
}

function sanitizeNestedObjectForVault(
  input: Record<string, JsonValue>,
  secrets: Record<string, string>,
  prefix: string,
  options: {
    secretEnvKeys: Set<string>;
    secretHeaderKeys: Set<string>;
    transport: ResolvedMcpTransport;
  }
): Record<string, JsonValue> {
  const out: Record<string, JsonValue> = {};
  for (const [key, value] of Object.entries(input)) {
    const pathKey = prefix ? `${prefix}.${key}` : key;

    if (
      prefix === '' &&
      key === 'env' &&
      value &&
      typeof value === 'object' &&
      !Array.isArray(value)
    ) {
      const cleanEnv: Record<string, JsonValue> = {};
      for (const [envKey, envVal] of Object.entries(
        value as Record<string, JsonValue>
      )) {
        const trimmedKey = envKey.trim();
        if (!trimmedKey) continue;
        if (
          options.secretEnvKeys.has(trimmedKey) ||
          isForbiddenSecretKey(trimmedKey)
        ) {
          if (typeof envVal === 'string' && envVal.trim()) {
            secrets[`env.${trimmedKey}`] = envVal.trim();
          }
          continue;
        }
        cleanEnv[trimmedKey] = envVal;
      }
      if (Object.keys(cleanEnv).length > 0) {
        out.env = cleanEnv;
      }
      continue;
    }

    if (
      prefix === '' &&
      key === 'headers' &&
      value &&
      typeof value === 'object' &&
      !Array.isArray(value)
    ) {
      const cleanHeaders: Record<string, JsonValue> = {};
      for (const [headerKey, headerVal] of Object.entries(
        value as Record<string, JsonValue>
      )) {
        const trimmedKey = headerKey.trim();
        if (!trimmedKey) continue;
        if (
          options.secretHeaderKeys.has(trimmedKey) ||
          isForbiddenSecretKey(trimmedKey)
        ) {
          if (typeof headerVal === 'string' && headerVal.trim()) {
            secrets[`headers.${trimmedKey}`] = headerVal.trim();
          }
          continue;
        }
        cleanHeaders[trimmedKey] = headerVal;
      }
      if (Object.keys(cleanHeaders).length > 0) {
        out.headers = cleanHeaders;
      }
      continue;
    }

    if (isForbiddenSecretKey(key)) {
      if (typeof value === 'string' && value.trim()) {
        if (prefix === '' && options.transport === 'stdio') {
          secrets[`env.${key}`] = value.trim();
        } else if (
          prefix === '' &&
          (options.transport === 'http' || options.transport === 'sse') &&
          isLikelyHttpHeaderKey(key)
        ) {
          secrets[`headers.${key}`] = value.trim();
        } else {
          secrets[pathKey] = value.trim();
        }
      }
      continue;
    }

    if (value && typeof value === 'object' && !Array.isArray(value)) {
      const nested = sanitizeNestedObjectForVault(
        value as Record<string, JsonValue>,
        secrets,
        pathKey,
        options
      );
      if (Object.keys(nested).length > 0) {
        out[key] = nested;
      }
      continue;
    }

    out[key] = value;
  }
  return out;
}

function resolveParameterVaultKey(args: {
  rawKey: string;
  def?: McpMarketplaceInstallParameter;
  entry?: ConnectorCatalogEntry | null;
  transport: ResolvedMcpTransport;
}): string {
  const { rawKey, def, entry, transport } = args;
  const trimmedKey = rawKey.trim();
  if (trimmedKey.startsWith('env.')) {
    return `env.${trimmedKey.slice('env.'.length).trim()}`;
  }
  if (trimmedKey.startsWith('headers.')) {
    return `headers.${trimmedKey.slice('headers.'.length).trim()}`;
  }

  const isApiKeyField = Boolean(
    entry?.requiresApiKey && trimmedKey === entry.requiresApiKey.key
  );
  if (isApiKeyField && entry?.requiresApiKey?.envKey?.trim()) {
    return `env.${entry.requiresApiKey.envKey.trim()}`;
  }
  if (isApiKeyField && entry?.requiresApiKey?.headerKey?.trim()) {
    return `headers.${entry.requiresApiKey.headerKey.trim()}`;
  }

  const location = def?.location?.trim().toLowerCase() ?? '';
  if (location === 'env') {
    return `env.${trimmedKey}`;
  }
  if (location === 'header' || location === 'headers') {
    return `headers.${trimmedKey}`;
  }

  if (transport === 'stdio') {
    return `env.${trimmedKey}`;
  }
  if (
    (transport === 'http' || transport === 'sse') &&
    isLikelyHttpHeaderKey(trimmedKey)
  ) {
    return `headers.${trimmedKey}`;
  }

  return trimmedKey;
}

export function prepareBotMcpBindingPayload(input: {
  serverId: string;
  spec: Record<string, JsonValue>;
  entry?: ConnectorCatalogEntry | null;
  option?: McpMarketplaceInstallOption | null;
  parameterValues?: Record<string, JsonValue>;
}): {
  bindingId: string;
  configJson: Record<string, JsonValue>;
  secretPayload: Record<string, string> | null;
} {
  const optionSpec = asObject(input.option?.spec);
  const mergedSpec: Record<string, JsonValue> = {
    ...optionSpec,
    ...input.spec,
  };
  const transport = resolveMcpTransport(mergedSpec, input.option);

  const paramDefs = new Map(
    (input.option?.parameters ?? []).map((param) => [param.key, param])
  );
  const secretEnvKeys = new Set<string>();
  const secretHeaderKeys = new Set<string>();

  if (input.entry?.requiresApiKey?.envKey?.trim()) {
    secretEnvKeys.add(input.entry.requiresApiKey.envKey.trim());
  }
  if (input.entry?.requiresApiKey?.headerKey?.trim()) {
    secretHeaderKeys.add(input.entry.requiresApiKey.headerKey.trim());
  }
  if (
    input.entry?.requiresApiKey?.key?.trim() &&
    !input.entry.requiresApiKey.envKey &&
    !input.entry.requiresApiKey.headerKey
  ) {
    if (transport === 'stdio') {
      secretEnvKeys.add(input.entry.requiresApiKey.key.trim());
    } else if (isLikelyHttpHeaderKey(input.entry.requiresApiKey.key)) {
      secretHeaderKeys.add(input.entry.requiresApiKey.key.trim());
    }
  }

  for (const param of input.option?.parameters ?? []) {
    const trimmed = param.key.trim();
    const bare = trimmed.startsWith('env.')
      ? trimmed.slice('env.'.length).trim()
      : trimmed.startsWith('headers.')
        ? trimmed.slice('headers.'.length).trim()
        : trimmed;
    const isSecretParam =
      param.secret || isForbiddenSecretKey(bare) || isForbiddenSecretKey(trimmed);
    if (!isSecretParam || !bare) continue;

    const location = param.location?.trim().toLowerCase() ?? '';
    if (trimmed.startsWith('env.') || location === 'env') {
      secretEnvKeys.add(bare);
    } else if (
      trimmed.startsWith('headers.') ||
      location === 'header' ||
      location === 'headers'
    ) {
      secretHeaderKeys.add(bare);
    } else if (transport === 'stdio') {
      secretEnvKeys.add(bare);
    } else if (
      (transport === 'http' || transport === 'sse') &&
      isLikelyHttpHeaderKey(bare)
    ) {
      secretHeaderKeys.add(bare);
    }
  }

  const secrets: Record<string, string> = {};
  const cleanSpec = sanitizeNestedObjectForVault(mergedSpec, secrets, '', {
    secretEnvKeys,
    secretHeaderKeys,
    transport,
  });

  const configJson: Record<string, JsonValue> = {
    ...cleanSpec,
  };

  if (transport === 'stdio') {
    configJson.transport = 'stdio';
    configJson.type = 'stdio';
    if (typeof mergedSpec.command === 'string' && mergedSpec.command.trim()) {
      configJson.command = mergedSpec.command.trim();
    }
    configJson.args = normalizeStringArray(mergedSpec.args);
    if (typeof mergedSpec.cwd === 'string' && mergedSpec.cwd.trim()) {
      configJson.cwd = mergedSpec.cwd.trim();
    } else {
      delete configJson.cwd;
    }
  } else if (transport === 'http' || transport === 'sse') {
    configJson.transport = transport;
    configJson.type = transport;
  }

  const nonSecretParams: Record<string, JsonValue> = {};
  for (const [rawKey, val] of Object.entries(input.parameterValues ?? {})) {
    const def = paramDefs.get(rawKey);
    const trimmedKey = rawKey.trim();
    const isEnvPrefixed = trimmedKey.startsWith('env.');
    const isHeaderPrefixed = trimmedKey.startsWith('headers.');
    const bareKey = isEnvPrefixed
      ? trimmedKey.slice('env.'.length).trim()
      : isHeaderPrefixed
        ? trimmedKey.slice('headers.'.length).trim()
        : trimmedKey;
    const isApiKeyField = Boolean(
      input.entry?.requiresApiKey &&
        trimmedKey === input.entry.requiresApiKey.key
    );
    const isSecret =
      Boolean(def?.secret) ||
      isApiKeyField ||
      isForbiddenSecretKey(bareKey) ||
      isForbiddenSecretKey(trimmedKey);

    if (isSecret) {
      if (typeof val === 'string' && val.trim()) {
        const vaultKey = resolveParameterVaultKey({
          rawKey: trimmedKey,
          def,
          entry: input.entry,
          transport,
        });
        secrets[vaultKey] = val.trim();
      }
      continue;
    }

    if (val === '' || val === null || val === undefined) {
      continue;
    }

    const location = def?.location?.trim().toLowerCase() ?? '';
    if ((isEnvPrefixed || location === 'env') && bareKey) {
      const existingEnv = asObject(configJson.env);
      configJson.env = {
        ...existingEnv,
        [bareKey]: val,
      };
      continue;
    }
    if (
      (isHeaderPrefixed || location === 'header' || location === 'headers') &&
      bareKey
    ) {
      const existingHeaders = asObject(configJson.headers);
      configJson.headers = {
        ...existingHeaders,
        [bareKey]: val,
      };
      continue;
    }

    nonSecretParams[trimmedKey] = val;
  }

  if (input.entry) {
    configJson.displayName = input.entry.name;
    configJson.marketplaceServerId = input.entry.serverId;
    if (input.entry.providerId) {
      configJson.marketplaceProviderId = input.entry.providerId;
    }
  }
  if (input.option?.id) {
    configJson.installOptionId = input.option.id;
  }
  if (Object.keys(nonSecretParams).length > 0) {
    configJson.parameters = nonSecretParams;
  }

  return {
    bindingId: input.serverId.trim(),
    configJson,
    secretPayload: Object.keys(secrets).length > 0 ? secrets : null,
  };
}

export function readMcpTransportLabel(
  configJson: JsonValue | undefined
): string | null {
  const cfg = asObject(configJson);
  const rawTransport =
    typeof cfg.transport === 'string'
      ? cfg.transport.trim().toLowerCase()
      : '';
  if (
    rawTransport === 'builtin_provider' ||
    rawTransport === 'native_provider' ||
    rawTransport === 'builtin'
  ) {
    return 'native';
  }
  return resolveMcpTransport(cfg, null);
}

export function normalizeAllowedTools(tools: readonly string[]): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of tools) {
    const trimmed = raw.trim();
    if (!trimmed || seen.has(trimmed)) continue;
    seen.add(trimmed);
    out.push(trimmed);
  }
  return out;
}

export function parseAllowedToolsInput(raw: string): string[] {
  return normalizeAllowedTools(raw.split(/[\n,]+/));
}

export function buildMcpPolicyUpsertPayload(
  binding: BotConnectorBindingRecord,
  patch: {
    inheritableByWorkers?: boolean;
    allowedTools?: string[];
  }
): UpsertConnectorBindingInput {
  return {
    ownerKind: binding.ownerKind,
    ownerId: binding.ownerId,
    bindingId: binding.bindingId,
    connectorKind: binding.connectorKind,
    accountId: binding.accountId,
    configJson: binding.configJson,
    allowedTools:
      patch.allowedTools !== undefined
        ? normalizeAllowedTools(patch.allowedTools)
        : binding.allowedTools,
    inheritableByWorkers:
      patch.inheritableByWorkers !== undefined
        ? patch.inheritableByWorkers
        : binding.inheritableByWorkers,
    whoCanAsk: binding.whoCanAsk,
    enabled: binding.enabled,
  };
}

export function mcpBindingsToLocalServers(
  bindings: BotConnectorBindingRecord[]
): LocalMcpServer[] {
  return bindings
    .filter((binding) => binding.connectorKind === 'mcp_server')
    .map((binding) => {
      const cfg = asObject(binding.configJson);
      const displayName =
        typeof cfg.displayName === 'string' && cfg.displayName.trim()
          ? cfg.displayName.trim()
          : binding.bindingId;
      return {
        id: binding.bindingId,
        name: displayName,
        spec: cfg,
        apps: [],
        global: false,
        tools: binding.allowedTools,
      };
    });
}

export interface BotImChannelView {
  binding: BotConnectorBindingRecord;
  name: string;
  kind: string;
  config: Record<string, unknown>;
  enabled: boolean;
  hasToken: boolean;
}

export function bindingToImChannelView(
  binding: BotConnectorBindingRecord
): BotImChannelView {
  const cfg = asObject(binding.configJson) as Record<string, unknown>;
  const rawKind =
    (typeof cfg.kind === 'string' && cfg.kind.trim()) ||
    (typeof cfg.platform === 'string' && cfg.platform.trim()) ||
    'telegram';
  const normalizedKind = rawKind === 'wecom' ? 'weixin' : rawKind;
  const name =
    (typeof cfg.name === 'string' && cfg.name.trim()) || binding.bindingId;

  return {
    binding,
    name,
    kind: normalizedKind,
    config: cfg,
    enabled: binding.enabled,
    hasToken: Boolean(binding.accountId),
  };
}

const IM_OWNER_ID_KEYS = [
  'ownerIds',
  'owner_ids',
  'ownerId',
  'owner_id',
  'ownerSenderIds',
  'owner_sender_ids',
] as const;

export function readImChannelOwnerIds(
  configJson: JsonValue | undefined
): string[] {
  const cfg = asObject(configJson);
  const ids: string[] = [];
  for (const key of IM_OWNER_ID_KEYS) {
    const val = cfg[key];
    if (Array.isArray(val)) {
      for (const item of val) {
        if (typeof item === 'string' || typeof item === 'number') {
          const trimmed = String(item).trim();
          if (trimmed) ids.push(trimmed);
        }
      }
    } else if (typeof val === 'string' || typeof val === 'number') {
      const trimmed = String(val).trim();
      if (trimmed) ids.push(trimmed);
    }
  }
  return Array.from(new Set(ids));
}

export function readImChannelPolicy(binding: BotConnectorBindingRecord): {
  policy: WhoCanAskPolicy;
  ownerIds: string[];
  allowlist: string[];
} {
  return {
    policy: binding.whoCanAsk?.policy ?? 'owner_only',
    ownerIds: readImChannelOwnerIds(binding.configJson),
    allowlist: normalizeAllowedTools(binding.whoCanAsk?.allowlist ?? []),
  };
}

export function buildImChannelPolicyUpsertPayload(
  binding: BotConnectorBindingRecord,
  next: {
    policy: WhoCanAskPolicy;
    ownerIds: string[];
    allowlist: string[];
  }
): UpsertConnectorBindingInput {
  const existingConfig = asObject(binding.configJson);
  const normalizedOwnerIds = normalizeAllowedTools(next.ownerIds);
  const normalizedAllowlist = normalizeAllowedTools(next.allowlist);

  const nextConfig: Record<string, JsonValue> = {
    ...existingConfig,
  };
  for (const key of IM_OWNER_ID_KEYS) {
    delete nextConfig[key];
  }
  if (normalizedOwnerIds.length > 0) {
    nextConfig.ownerIds = normalizedOwnerIds;
  }

  const isAllowlistPolicy =
    next.policy === 'allowlist' || next.policy === 'allowlist_with_approval';
  if (isAllowlistPolicy) {
    nextConfig.authorized_senders = normalizedAllowlist;
  } else {
    delete nextConfig.authorized_senders;
  }

  const whoCanAsk: WhoCanAskConfig = isAllowlistPolicy
    ? {
        policy: next.policy,
        allowlist: normalizedAllowlist,
      }
    : {
        policy: next.policy,
        allowlist: [],
      };

  return {
    ownerKind: binding.ownerKind,
    ownerId: binding.ownerId,
    bindingId: binding.bindingId,
    connectorKind: binding.connectorKind,
    accountId: binding.accountId,
    configJson: nextConfig,
    allowedTools: binding.allowedTools,
    inheritableByWorkers: binding.inheritableByWorkers,
    whoCanAsk,
    enabled: binding.enabled,
  };
}

export function deriveImChannelBindingId(
  kind: string,
  name: string,
  existingIds: Set<string>
): string {
  const slug = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 32);
  const base = slug ? `${kind}-${slug}` : `${kind}-channel`;
  if (!existingIds.has(base)) return base;
  for (let idx = 2; idx < 1000; idx += 1) {
    const candidate = `${base}-${idx}`;
    if (!existingIds.has(candidate)) return candidate;
  }
  return `${base}-${Date.now()}`;
}

export function buildBotImChannelBindingConfig(
  draft: ChannelDraft,
  existingBinding?: BotConnectorBindingRecord | null
): {
  configJson: Record<string, JsonValue>;
  whoCanAsk: WhoCanAskConfig;
} {
  const platformConfig = buildChannelConfig(draft) as Record<string, JsonValue>;
  const senders = parseSenders(draft.authorized_senders);
  const existingOwnerIds = readImChannelOwnerIds(existingBinding?.configJson);

  const configJson: Record<string, JsonValue> = {
    ...platformConfig,
    name: draft.name.trim(),
    kind: draft.kind,
    platform: draft.kind,
  };
  if (existingOwnerIds.length > 0) {
    configJson.ownerIds = existingOwnerIds;
  }

  const existingPolicy = existingBinding?.whoCanAsk?.policy;
  const existingAllowlist = normalizeAllowedTools(
    existingBinding?.whoCanAsk?.allowlist ?? []
  );

  let whoCanAsk: WhoCanAskConfig;
  if (existingPolicy === 'open' || existingPolicy === 'owner_only') {
    whoCanAsk = {
      policy: existingPolicy,
      allowlist: [],
    };
    delete configJson.authorized_senders;
  } else if (
    existingPolicy === 'allowlist' ||
    existingPolicy === 'allowlist_with_approval'
  ) {
    const effectiveAllowlist =
      senders.length > 0 ? senders : existingAllowlist;
    whoCanAsk = {
      policy: existingPolicy,
      allowlist: effectiveAllowlist,
    };
    configJson.authorized_senders = effectiveAllowlist;
  } else if (senders.length > 0) {
    whoCanAsk = {
      policy: 'allowlist',
      allowlist: senders,
    };
    configJson.authorized_senders = senders;
  } else {
    whoCanAsk = {
      policy: 'owner_only',
      allowlist: [],
    };
    delete configJson.authorized_senders;
  }

  return { configJson, whoCanAsk };
}
