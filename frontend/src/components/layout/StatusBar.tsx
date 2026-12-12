import { useUserSystem } from '@/components/ConfigProvider';
import { AppVersionMenu } from '@/components/layout/AppVersionMenu';
import { AttentionInboxBadge } from '@/components/layout/AttentionInboxBadge';
import { AccountStatusMenu } from '@/components/layout/AccountStatusMenu';
import { BackgroundProjectStatusStrip } from '@/components/layout/BackgroundProjectStatusStrip';
import { StatusBarMcp } from '@/components/layout/StatusBarMcp';
import { StatusBarConnectorButton } from '@/components/connectors/ConnectorMarketplace';
import { AutomationFailureBadge } from '@/components/layout/AutomationFailureBadge';
import { BackgroundTaskCountBadge } from '@/components/layout/BackgroundTaskCountBadge';
import { UpdateAvailableBadge } from '@/components/layout/UpdateAvailableBadge';
import { AgentStatusMenu } from '@/components/layout/AgentStatusMenu';
import { HistoryImportStatusButton } from '@/components/layout/HistoryImportStatusButton';
import { useActiveSubscriptionPlans } from '@/components/kanban/useActiveSubscriptionPlans';
import {
  openAgentSettings,
  useAgentAcpUpdates,
  useAgentManagement,
} from '@/features/agent-management';
import { PluginUpdateBadge } from './PluginUpdateBadge';
import { PluginStatusItems } from '@/components/plugins/PluginStatusItems';
import { BasicGuideExitButton } from '@/features/basic-guide';

export function StatusBar() {
  const { config } = useUserSystem();
  const { state: agentManagementState } = useAgentManagement();
  const updatableAgentIds = useAgentAcpUpdates(agentManagementState.agents);
  const { planUsagesByAgentId, refreshStale, refreshAll, isRefreshing } =
    useActiveSubscriptionPlans(agentManagementState.agents);

  return (
    <div className="workspace-chrome relative z-50 flex h-9 shrink-0 select-none items-center justify-between gap-2 overflow-visible px-2 text-xs text-secondary-foreground">
      <div className="flex min-w-0 items-center gap-2 overflow-visible">
        <AccountStatusMenu />
        <BasicGuideExitButton />
        <BackgroundProjectStatusStrip />
      </div>
      <div className="ml-auto flex shrink-0 items-center gap-2">
        <PluginStatusItems />
        <AttentionInboxBadge />
        <StatusBarMcp />
        <StatusBarConnectorButton />
        <PluginStatusItems placement="after-mcp" />
        <BackgroundTaskCountBadge />
        <UpdateAvailableBadge />
        <PluginUpdateBadge />
        <AutomationFailureBadge />
        <AppVersionMenu />
        <HistoryImportStatusButton />
        <AgentStatusMenu
          agents={agentManagementState.agents}
          defaultAgentId={config?.executor_profile.executor ?? null}
          updatableAgentIds={updatableAgentIds}
          operations={agentManagementState.operations}
          planUsages={planUsagesByAgentId}
          onMenuOpen={refreshStale}
          onRefreshPlanUsage={refreshAll}
          isRefreshingPlanUsage={isRefreshing}
          onOpenAgentSettings={openAgentSettings}
        />
      </div>
    </div>
  );
}
