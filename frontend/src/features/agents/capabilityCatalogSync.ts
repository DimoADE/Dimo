import { useEffect } from 'react';
import { type QueryClient, useQueryClient } from '@tanstack/react-query';
import type { AgentSessionControlsSnapshot } from 'shared/types';
import { backendListen } from '@/lib/backendTransport';
import { agentsApi } from './api';
import {
  invalidateAgentSessionControlsCaches,
  mergeCreateSessionControls,
  normalizeAgentType,
  sessionControlsQueryKey,
  sessionControlsRefreshingQueryKey,
  sessionControlsSchemaQueryKey,
} from './sessionControlsQuery';

export type AgentCapabilityCatalogEventKind =
  | 'updated'
  | 'invalidated'
  | 'refreshing'
  | 'refresh_failed';

export type AgentCapabilityCatalogUpdatedEvent = {
  agentId: string;
  providerInstanceId?: string | null;
  kind?: AgentCapabilityCatalogEventKind;
  refreshing?: boolean;
  controls?: AgentSessionControlsSnapshot | null;
};

function normalizeScopedInstance(
  providerInstanceId?: string | null
): string | null {
  const trimmed = providerInstanceId?.trim() ?? '';
  return trimmed.length > 0 && trimmed.toLowerCase() !== 'local'
    ? trimmed
    : null;
}

export function applyCapabilityCatalogUpdate(
  queryClient: QueryClient,
  event: AgentCapabilityCatalogUpdatedEvent
): void {
  const normalizedAgent = normalizeAgentType(event.agentId);
  if (!normalizedAgent) return;
  const scopedInstance = normalizeScopedInstance(event.providerInstanceId);
  const refreshingKey = sessionControlsRefreshingQueryKey(
    normalizedAgent,
    scopedInstance
  );
  const kind = event.kind ?? 'updated';

  if (kind === 'refreshing') {
    queryClient.setQueryData<boolean>(refreshingKey, true);
    return;
  }

  if (kind === 'refresh_failed') {
    queryClient.setQueryData<boolean>(refreshingKey, false);
    return;
  }

  if (kind === 'invalidated') {
    queryClient.setQueryData<boolean>(refreshingKey, Boolean(event.refreshing));
    queryClient.setQueryData<AgentSessionControlsSnapshot | null>(
      sessionControlsQueryKey(normalizedAgent, null, scopedInstance),
      null
    );
    invalidateAgentSessionControlsCaches(
      queryClient,
      normalizedAgent,
      scopedInstance
    );
    return;
  }

  if (!event.controls) {
    queryClient.setQueryData<boolean>(refreshingKey, false);
    return;
  }

  const controls = event.controls;
  queryClient.setQueryData<boolean>(refreshingKey, false);
  queryClient.setQueryData(
    sessionControlsQueryKey(normalizedAgent, null, scopedInstance),
    controls
  );
  queryClient.setQueriesData<AgentSessionControlsSnapshot | null>(
    {
      predicate: (query) => {
        const key = query.queryKey;
        if (
          key[0] !== 'agent-session-controls-catalog' ||
          key[1] !== normalizedAgent
        ) {
          return false;
        }
        const keyInstance =
          typeof key[3] === 'string' ? normalizeScopedInstance(key[3]) : null;
        return keyInstance === scopedInstance;
      },
    },
    () => controls
  );
  queryClient.setQueryData<AgentSessionControlsSnapshot | null>(
    sessionControlsSchemaQueryKey(normalizedAgent, scopedInstance),
    (existing) => mergeCreateSessionControls([controls, existing]) ?? controls
  );
  void queryClient.invalidateQueries({
    queryKey: ['agentCapabilityCatalogFreshness', normalizedAgent],
  });
  void queryClient.invalidateQueries({
    queryKey: ['agentSessionDefaults', normalizedAgent],
  });
}

/**
 * Hydrates TanStack Query session-controls cache at shell mount via a single
 * 0ms batch snapshot RPC, then keeps entries fresh in-place from
 * `agent-capability-catalog-updated` HostEventBus pushes.
 */
export function useAgentCapabilityCatalogSync(): void {
  const queryClient = useQueryClient();

  useEffect(() => {
    let active = true;
    const receivedPushKeys = new Set<string>();
    const cacheKeyFor = (agentId: string, providerInstanceId?: string | null) =>
      `${normalizeAgentType(agentId)}::${normalizeScopedInstance(providerInstanceId) ?? ''}`;

    let unlisten: (() => void) | undefined;
    void backendListen<AgentCapabilityCatalogUpdatedEvent>(
      'agent-capability-catalog-updated',
      (payload) => {
        if (!active || !payload?.agentId) return;
        const kind = payload.kind ?? 'updated';
        if (kind === 'updated' && !payload.controls) return;
        if (kind === 'updated' || kind === 'invalidated') {
          receivedPushKeys.add(
            cacheKeyFor(payload.agentId, payload.providerInstanceId)
          );
        }
        applyCapabilityCatalogUpdate(queryClient, payload);
      }
    )
      .then((dispose) => {
        if (!active) {
          dispose();
        } else {
          unlisten = dispose;
        }
      })
      .catch(() => undefined);

    void agentsApi
      .capabilityCatalogsSnapshot()
      .then((snapshots) => {
        if (!active || !snapshots) return;
        for (const [agentId, controls] of Object.entries(snapshots)) {
          if (!controls) continue;
          if (receivedPushKeys.has(cacheKeyFor(agentId, null))) continue;
          applyCapabilityCatalogUpdate(queryClient, {
            agentId,
            providerInstanceId: null,
            kind: 'updated',
            refreshing: false,
            controls,
          });
        }
      })
      .catch(() => undefined);

    return () => {
      active = false;
      unlisten?.();
    };
  }, [queryClient]);
}
