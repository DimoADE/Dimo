import {
  useMutation,
  useQuery,
  useQueryClient,
} from '@tanstack/react-query';
import type {
  BotConnectorBindingRecord,
  ConnectorAccountRecord,
  ConnectorAccountStatus,
  ConnectorAuthKind,
  ConnectorBindingKind,
  ConnectorOwnerKind,
  JsonValue,
  WhoCanAskConfig,
} from 'shared/types';

import { useBackendTransport } from '@/lib/transport';

export interface SaveConnectorAccountInput {
  id?: string | null;
  provider: string;
  label: string;
  authKind: ConnectorAuthKind;
  status?: ConnectorAccountStatus;
  secretPayload?: Record<string, unknown> | null;
}

export interface UpsertConnectorBindingInput {
  ownerKind: ConnectorOwnerKind;
  ownerId: string;
  bindingId: string;
  connectorKind: ConnectorBindingKind;
  accountId?: string | null;
  configJson?: JsonValue;
  allowedTools: string[];
  inheritableByWorkers: boolean;
  whoCanAsk?: WhoCanAskConfig | null;
  enabled: boolean;
}

export interface DeleteConnectorBindingInput {
  ownerKind: ConnectorOwnerKind;
  ownerId: string;
  bindingId: string;
}

export const botConnectorsQueryKeys = {
  allAccounts: () => ['bot_v2', 'connector_accounts'] as const,
  accounts: (provider?: string) =>
    ['bot_v2', 'connector_accounts', provider ?? 'all'] as const,
  bindings: (ownerKind: ConnectorOwnerKind, ownerId: string) =>
    ['bot_v2', 'connector_bindings', ownerKind, ownerId] as const,
};

export const IM_CHANNEL_PLATFORMS = [
  { id: 'feishu', labelKey: 'connectors.platforms.feishu' },
  { id: 'telegram', labelKey: 'connectors.platforms.telegram' },
  { id: 'qq', labelKey: 'connectors.platforms.qq' },
  { id: 'wecom', labelKey: 'connectors.platforms.wecom' },
  { id: 'slack', labelKey: 'connectors.platforms.slack' },
] as const;

export const WHO_CAN_ASK_POLICY_OPTIONS = [
  {
    value: 'owner_only' as const,
    labelKey: 'connectors.whoCanAsk.owner_only.label',
    descriptionKey: 'connectors.whoCanAsk.owner_only.desc',
  },
  {
    value: 'allowlist' as const,
    labelKey: 'connectors.whoCanAsk.allowlist.label',
    descriptionKey: 'connectors.whoCanAsk.allowlist.desc',
  },
  {
    value: 'allowlist_with_approval' as const,
    labelKey: 'connectors.whoCanAsk.allowlist_with_approval.label',
    descriptionKey: 'connectors.whoCanAsk.allowlist_with_approval.desc',
  },
  {
    value: 'open' as const,
    labelKey: 'connectors.whoCanAsk.open.label',
    descriptionKey: 'connectors.whoCanAsk.open.desc',
  },
];

export function useConnectorAccounts(provider?: string) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: botConnectorsQueryKeys.accounts(provider),
    queryFn: async () => {
      const args = provider ? { provider } : {};
      const result = await transport.call(
        'bot_v2.connector_accounts_list',
        args
      );
      return (result ?? []) as ConnectorAccountRecord[];
    },
  });
}

export function useSaveConnectorAccount() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: async (input: SaveConnectorAccountInput) => {
      const payload: Record<string, unknown> = {
        id: input.id ?? null,
        provider: input.provider,
        label: input.label,
        authKind: input.authKind,
        status: input.status ?? 'active',
        secretPayload: input.secretPayload ?? null,
      };
      const result = await transport.call(
        'bot_v2.connector_account_save',
        payload
      );
      return result as ConnectorAccountRecord;
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({
        queryKey: botConnectorsQueryKeys.allAccounts(),
      });
    },
  });
}

export function useBotConnectorBindings(
  ownerId: string,
  ownerKind: ConnectorOwnerKind = 'bot'
) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: botConnectorsQueryKeys.bindings(ownerKind, ownerId),
    enabled: ownerId.trim().length > 0,
    queryFn: async () => {
      const result = await transport.call('bot_v2.connector_bindings_list', {
        ownerKind,
        ownerId,
      });
      return (result ?? []) as BotConnectorBindingRecord[];
    },
  });
}

export function useUpsertConnectorBinding() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: async (input: UpsertConnectorBindingInput) => {
      const payload: Record<string, unknown> = {
        ownerKind: input.ownerKind,
        ownerId: input.ownerId,
        bindingId: input.bindingId,
        connectorKind: input.connectorKind,
        accountId: input.accountId ?? null,
        configJson: input.configJson ?? {},
        allowedTools: input.allowedTools,
        inheritableByWorkers: input.inheritableByWorkers,
        whoCanAsk: input.whoCanAsk ?? null,
        enabled: input.enabled,
      };
      const result = await transport.call(
        'bot_v2.connector_binding_upsert',
        payload
      );
      return result as BotConnectorBindingRecord;
    },
    onSuccess: (_data, variables) => {
      void queryClient.invalidateQueries({
        queryKey: botConnectorsQueryKeys.bindings(
          variables.ownerKind,
          variables.ownerId
        ),
      });
    },
  });
}

export function useDeleteConnectorBinding() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: async (input: DeleteConnectorBindingInput) => {
      const result = await transport.call('bot_v2.connector_binding_delete', {
        ownerKind: input.ownerKind,
        ownerId: input.ownerId,
        bindingId: input.bindingId,
      });
      return Boolean(result);
    },
    onSuccess: (_data, variables) => {
      void queryClient.invalidateQueries({
        queryKey: botConnectorsQueryKeys.bindings(
          variables.ownerKind,
          variables.ownerId
        ),
      });
    },
  });
}

export function parseConnectorTokenList(raw: string): string[] {
  return raw
    .split(/[\n,]/)
    .map((entry) => entry.trim())
    .filter((entry) => entry.length > 0);
}

export function readConnectorConfigField(
  config: JsonValue | undefined,
  key: string
): string {
  if (!config || typeof config !== 'object' || Array.isArray(config)) return '';
  const value = (config as Record<string, JsonValue>)[key];
  return typeof value === 'string' ? value : '';
}

export function buildConnectorConfigJson(
  existing: JsonValue | undefined,
  kind: ConnectorBindingKind,
  platform: string,
  endpoint: string
): JsonValue {
  const base =
    existing && typeof existing === 'object' && !Array.isArray(existing)
      ? { ...(existing as Record<string, JsonValue>) }
      : {};
  const trimmed = endpoint.trim();
  if (kind === 'im_channel') {
    base.platform = platform;
    if (trimmed) base.channelId = trimmed;
  } else if (kind === 'mcp_server' && trimmed) {
    base.endpoint = trimmed;
  } else if (trimmed) {
    base.webhookPath = trimmed;
  }
  return base;
}
