import { useEffect, useMemo, useRef } from 'react';
import { useTranslation } from 'react-i18next';

import type {
  AgentLifecycleState,
  ExecutorConfig,
  ExecutorProfileId,
} from 'shared/types';
import { AgentIcon } from '@/components/agents/AgentIcon';
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from '@/components/ui/tooltip';
import { cn } from '@/lib/utils';
import { isEnabledInstalledAgent } from '@/features/agents/operationalAgent';
import type { SelectableAgent } from '@/features/agents/useSelectableAgents';
import { canonicalSessionAgentId } from '@/lib/sessionQueryCache';
import { getDefaultProfileForExecutor } from '@/utils/executor';

export function unavailableAgentStatusKey(
  lifecycle: AgentLifecycleState
): string {
  switch (lifecycle) {
    case 'needs_auth':
      return 'agentSelector.needsAuth';
    case 'needs_config':
      return 'agentSelector.needsConfig';
    case 'needs_repair':
      return 'agentSelector.needsRepair';
    case 'platform_unsupported':
      return 'agentSelector.platformUnsupported';
    case 'retired':
      return 'agentSelector.retired';
    case 'queued':
    case 'installing':
    case 'updating':
    case 'repairing':
      return 'agentSelector.inProgress';
    case 'uninstalled':
      return 'agentSelector.notInstalled';
    case 'ready':
      return 'agentSelector.unavailable';
  }
}

export interface AgentRailProps {
  profiles: Record<string, ExecutorConfig> | null;
  effectiveExecutorProfile: ExecutorProfileId | null;
  onChangeExecutorProfile: (profile: ExecutorProfileId) => void;
  disabled?: boolean;
  selectableAgents: SelectableAgent[];
}

export function AgentRail({
  profiles,
  effectiveExecutorProfile,
  onChangeExecutorProfile,
  disabled = false,
  selectableAgents,
}: AgentRailProps) {
  const { t } = useTranslation(['tasks', 'common']);
  const activeButtonRef = useRef<HTMLButtonElement | null>(null);

  const agents = useMemo(
    () =>
      selectableAgents
        .filter(isEnabledInstalledAgent)
        .sort((a, b) => a.displayName.localeCompare(b.displayName)),
    [selectableAgents]
  );

  const selectedAgent = effectiveExecutorProfile?.executor ?? null;
  const canonicalSelectedAgent = selectedAgent
    ? canonicalSessionAgentId(selectedAgent)
    : null;

  useEffect(() => {
    activeButtonRef.current?.scrollIntoView?.({ block: 'nearest' });
  }, [selectedAgent]);

  if (!profiles || agents.length === 0) return null;

  return (
    <TooltipProvider delayDuration={300}>
      <div
        className="flex flex-col gap-0.5"
        role="radiogroup"
        aria-label={t('agentRail.label')}
      >
        {agents.map((agent) => {
          const isActive =
            selectedAgent === agent.agentId ||
            (canonicalSelectedAgent !== null &&
              canonicalSelectedAgent ===
                canonicalSessionAgentId(agent.agentId));
          const clickable = agent.runnable && !disabled;
          const unavailableLabel = !agent.runnable
            ? t(unavailableAgentStatusKey(agent.lifecycle))
            : null;
          const tooltipLabel = unavailableLabel
            ? `${agent.displayName} · ${unavailableLabel}`
            : agent.displayName;

          return (
            <Tooltip key={agent.agentId}>
              <TooltipTrigger asChild>
                <span className="block w-full">
                  <button
                    ref={isActive ? activeButtonRef : undefined}
                    type="button"
                    role="radio"
                    aria-checked={isActive}
                    aria-label={agent.displayName}
                    disabled={!clickable}
                    title={unavailableLabel ?? undefined}
                    onClick={() => {
                      if (!clickable) return;
                      const nextProfile = getDefaultProfileForExecutor(
                        agent.agentId,
                        profiles
                      ) ?? {
                        executor: agent.agentId,
                        variant: null,
                      };
                      onChangeExecutorProfile(nextProfile);
                    }}
                    className={cn(
                      'relative flex h-8 w-full items-center gap-2 rounded-sm px-2 text-left text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]',
                      isActive
                        ? 'bg-popover text-foreground shadow-[var(--shadow-card)] ring-1 ring-border/70'
                        : 'bg-transparent text-muted-foreground hover:bg-accent/70 hover:text-foreground',
                      !clickable &&
                        'cursor-not-allowed opacity-45 hover:bg-transparent hover:text-muted-foreground'
                    )}
                  >
                    <AgentIcon
                      agent={agent.agentId}
                      className="h-4 w-4 shrink-0"
                      iconLight={agent.iconLight}
                      iconDark={agent.iconDark}
                      iconSvg={agent.iconSvg}
                    />
                    <span className="min-w-0 flex-1 truncate">
                      {agent.displayName}
                    </span>
                  </button>
                </span>
              </TooltipTrigger>
              <TooltipContent side="left">{tooltipLabel}</TooltipContent>
            </Tooltip>
          );
        })}
      </div>
    </TooltipProvider>
  );
}
