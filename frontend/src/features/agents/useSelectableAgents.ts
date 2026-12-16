import { useEffect, useState } from 'react';
import type {
  AgentId,
  AgentLifecycleState,
  AgentManagementView,
  AgentSettingsFeature,
} from 'shared/types';

import { agentManagementApi } from '@/features/agent-management';
import { backendListen } from '@/lib/backendTransport';
import { useBackendTransport } from '@/lib/transport/BackendTransportProvider';

export type SelectableAgent = {
  agentId: AgentId;
  displayName: string;
  iconLight: string | null;
  iconDark: string | null;
  iconSvg: string | null;
  enabled: boolean;
  lifecycle: AgentLifecycleState;
  runnable: boolean;
  settingsFeatures: AgentSettingsFeature[];
};

function toSelectableAgent(agent: AgentManagementView): SelectableAgent {
  return {
    agentId: agent.agent_id,
    displayName: agent.display_name,
    iconLight: agent.icon_light,
    iconDark: agent.icon_dark,
    iconSvg: agent.icon_svg,
    enabled: agent.enabled,
    lifecycle: agent.lifecycle,
    runnable:
      agent.enabled &&
      agent.lifecycle === 'ready' &&
      agent.active_operation === null,
    settingsFeatures: agent.settings_features ?? [],
  };
}

/**
 * The management projection is the sole source for session eligibility.
 * It already joins membership, enabled state, verified local Runtime, ACP
 * handshake and active operations, so selectors must not reconstruct those
 * decisions from the public Registry or a closed built-in list.
 */
export function useSelectableAgents(refreshKey?: unknown): SelectableAgent[] {
  const transport = useBackendTransport();
  const [agents, setAgents] = useState<SelectableAgent[]>([]);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    let generation = 0;
    const refresh = () => {
      const current = ++generation;
      void agentManagementApi
        .bar()
        .then((rows) => {
          if (active && current === generation)
            setAgents(rows.map(toSelectableAgent));
        })
        .catch(() => {
          if (active && current === generation && current === 1) setAgents([]);
        });
    };
    const invalidate = () => {
      if (!active) return;
      agentManagementApi.invalidateBarCache?.();
      refresh();
    };
    const stopReconnect = transport.onReconnected?.(invalidate);
    void backendListen('agent-management-snapshot-invalidated', invalidate)
      .then((stop) => {
        if (active) unlisten = stop;
        else stop();
      })
      .catch(() => undefined)
      .then(() => {
        if (active && !generation) refresh();
      });
    return () => {
      active = false;
      stopReconnect?.();
      unlisten?.();
    };
  }, [refreshKey, transport]);

  return agents;
}
