import { Fragment, useId, useMemo, useRef, useState } from 'react';
import { ProgressBar } from '@astryxdesign/core/ProgressBar';
import { ArrowRight, RefreshCw } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type {
  AgentLifecycleState,
  AgentManagementView,
  AgentPlanUsage,
} from 'shared/types';

import { AgentManagementIcon } from '@/components/agents/AgentManagementIcon';
import { AgentUpdateBadge } from '@/components/agents/AgentUpdateBadge';
import {
  buildPlanQuotaRows,
  clampPercent,
  describeReset,
  describeWindowLabel,
} from '@/components/kanban/planUsageFormat';
import { OnboardingAgentStatusBadge } from '@/components/onboarding/OnboardingAgentStatusBadge';
import type { AgentOperationState } from '@/features/agent-management';
import { isEnabledInstalledAgent } from '@/features/agents/operationalAgent';
import { AstryxStepper, AstryxStepperItem } from '@/features/basic-guide';
import { presentAgentStatusRow } from '@/features/basic-guide/agentStatusPresentation';
import { cn } from '@/lib/utils';

export type AgentStatusMenuProps = {
  agents: AgentManagementView[];
  defaultAgentId: string | null;
  updatableAgentIds?: ReadonlySet<string>;
  operations?: Record<string, AgentOperationState>;
  planUsages?: Partial<Record<string, AgentPlanUsage>>;
  onMenuOpen?: () => void;
  onRefreshPlanUsage?: () => void;
  isRefreshingPlanUsage?: boolean;
  onOpenAgentSettings?: (agentId: string) => void;
};

const MAX_INLINE_QUOTA_PILL_ITEMS = 4;

function statusDotClass(lifecycle: AgentLifecycleState): string {
  switch (lifecycle) {
    case 'ready':
      return 'bg-[hsl(var(--success))]';
    case 'needs_auth':
    case 'needs_config':
      return 'bg-warning';
    case 'needs_repair':
    case 'platform_unsupported':
    case 'retired':
      return 'bg-destructive';
    case 'queued':
    case 'installing':
    case 'updating':
    case 'repairing':
    case 'uninstalled':
      return 'bg-primary';
  }
}

function peakUsagePercent(usage: AgentPlanUsage | undefined): number | null {
  if (!usage || usage.windows.length === 0) return null;
  let peak: number | null = null;
  for (const window of usage.windows) {
    const pct = clampPercent(window.usedPercent);
    if (pct !== null && (peak === null || pct > peak)) {
      peak = pct;
    }
  }
  return peak;
}

function peakWindowResetMs(usage: AgentPlanUsage | undefined): number | null {
  if (!usage || usage.windows.length === 0) return null;
  let bestPercent = -1;
  let bestResetMs: number | null = null;
  for (const window of usage.windows) {
    const pct = clampPercent(window.usedPercent);
    const resetMs =
      typeof window.resetsAtMs === 'number' &&
      Number.isFinite(window.resetsAtMs)
        ? window.resetsAtMs
        : null;
    if (resetMs === null) continue;
    const score = pct ?? -1;
    if (
      bestResetMs === null ||
      score > bestPercent ||
      (score === bestPercent && resetMs < bestResetMs)
    ) {
      bestPercent = score;
      bestResetMs = resetMs;
    }
  }
  return bestResetMs;
}

export function AgentStatusMenu({
  agents,
  defaultAgentId,
  updatableAgentIds,
  operations,
  planUsages,
  onMenuOpen,
  onRefreshPlanUsage,
  isRefreshingPlanUsage = false,
  onOpenAgentSettings,
}: AgentStatusMenuProps) {
  const { t } = useTranslation(['statusbar', 'settings', 'tasks']);
  const [open, setOpen] = useState(false);
  const onMenuOpenRef = useRef(onMenuOpen);
  onMenuOpenRef.current = onMenuOpen;

  const menuOpen = open;
  const openMenu = () => {
    if (!menuOpen) {
      onMenuOpenRef.current?.();
    }
    setOpen(true);
  };

  const closeMenu = () => {
    setOpen(false);
  };
  const menuId = useId();
  const enabledAgents = useMemo(
    () => agents.filter(isEnabledInstalledAgent),
    [agents]
  );
  const defaultAgent =
    enabledAgents.find((agent) => agent.agent_id === defaultAgentId) ??
    enabledAgents[0];

  const updatableEnabledAgents = useMemo(
    () =>
      updatableAgentIds
        ? enabledAgents.filter((agent) => updatableAgentIds.has(agent.agent_id))
        : [],
    [enabledAgents, updatableAgentIds]
  );
  const updatableCount = updatableEnabledAgents.length;
  const hasUpdates = updatableCount > 0;

  const inlineQuotaItems = useMemo(() => {
    if (!planUsages) return [];
    const items: Array<{ agent: AgentManagementView; percent: number }> = [];
    for (const agent of enabledAgents) {
      const percent = peakUsagePercent(planUsages[agent.agent_id]);
      if (percent !== null) {
        items.push({ agent, percent });
      }
    }
    return items.slice(0, MAX_INLINE_QUOTA_PILL_ITEMS);
  }, [enabledAgents, planUsages]);

  if (!defaultAgent) return null;

  const statusLabel = (agent: AgentManagementView) =>
    t(`agents.lifecycleStatus.${agent.lifecycle}`, { ns: 'settings' });
  const defaultStatus = statusLabel(defaultAgent);
  const triggerAria = hasUpdates
    ? t('agentStatus.defaultAgentAriaWithUpdate', {
        ns: 'statusbar',
        agent: defaultAgent.display_name,
        status: defaultStatus,
      })
    : t('agentStatus.defaultAgentAria', {
        ns: 'statusbar',
        agent: defaultAgent.display_name,
        status: defaultStatus,
      });

  const formatResetText = (resetsAtMs: number | null | undefined) => {
    const reset = describeReset(resetsAtMs, Date.now());
    if (reset === null) return null;
    if (reset.kind === 'soon') {
      return t('usageDashboard.planUsage.resetsSoon', { ns: 'tasks' });
    }
    return t(
      `usageDashboard.planUsage.${
        reset.kind === 'minutes'
          ? 'resetsInMinutes'
          : reset.kind === 'hours'
            ? 'resetsInHours'
            : 'resetsInDays'
      }`,
      { ns: 'tasks', count: reset.count }
    );
  };

  const primaryManageAgentId =
    updatableEnabledAgents[0]?.agent_id ?? defaultAgent.agent_id;

  return (
    <div
      className="relative flex h-6 items-center"
      data-basic-guide="agent-status-menu"
      onMouseEnter={openMenu}
      onMouseLeave={() => {
        setOpen(false);
      }}
      onFocusCapture={openMenu}
      onBlurCapture={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) closeMenu();
      }}
      onKeyDown={(event) => {
        if (event.key === 'Escape') {
          closeMenu();
          event.currentTarget.querySelector('button')?.focus();
        }
      }}
    >
      <div
        data-testid="agent-status-pill"
        className={cn(
          'inline-flex h-6 items-center gap-0.5 rounded-full border border-border/70 bg-[var(--surface-raised-control)] pl-2 text-foreground/90 transition-colors hover:border-border',
          onRefreshPlanUsage ? 'pr-0.5' : 'pr-2'
        )}
      >
        <button
          type="button"
          aria-controls={menuId}
          aria-expanded={menuOpen}
          aria-label={triggerAria}
          className="inline-flex h-full items-center gap-1.5 rounded-full pr-1 text-foreground/90 outline-none transition-colors hover:text-foreground focus-visible:ring-1 focus-visible:ring-ring"
          onClick={openMenu}
        >
          {inlineQuotaItems.length > 0 ? (
            inlineQuotaItems.map((item, idx) => (
              <Fragment key={item.agent.agent_id}>
                {idx > 0 ? (
                  <span
                    aria-hidden="true"
                    className="h-2.5 w-px shrink-0 bg-border/80"
                  />
                ) : null}
                <span
                  data-testid={`agent-status-pill-item-${item.agent.agent_id}`}
                  className="inline-flex items-center gap-1"
                >
                  <AgentManagementIcon
                    agent={item.agent}
                    className="h-3.5 w-3.5 shrink-0"
                  />
                  {item.percent >= 90 ? (
                    <span className="rounded-full bg-destructive/15 px-1.5 text-[11px] font-semibold leading-4 tabular-nums text-destructive">
                      {item.percent}%
                    </span>
                  ) : item.percent >= 70 ? (
                    <span className="rounded-full bg-[hsl(var(--warning)/0.18)] px-1.5 text-[11px] font-semibold leading-4 tabular-nums text-[var(--status-warning-text)]">
                      {item.percent}%
                    </span>
                  ) : (
                    <span
                      className={cn(
                        'text-[11px] font-medium leading-4 tabular-nums',
                        item.percent > 0
                          ? 'text-foreground'
                          : 'text-muted-foreground'
                      )}
                    >
                      {item.percent}%
                    </span>
                  )}
                </span>
              </Fragment>
            ))
          ) : (
            <>
              <span
                aria-hidden="true"
                className={cn(
                  'h-2 w-2 shrink-0 rounded-full',
                  statusDotClass(defaultAgent.lifecycle)
                )}
              />
              <AgentManagementIcon
                agent={defaultAgent}
                className="h-3.5 w-3.5 shrink-0"
              />
              {hasUpdates ? (
                <span className="text-[10.5px] font-medium text-primary">
                  {t('agentStatus.hasUpdates', { ns: 'statusbar' })}
                </span>
              ) : null}
            </>
          )}
        </button>
        {onRefreshPlanUsage ? (
          <button
            type="button"
            data-testid="agent-status-refresh-btn"
            aria-label={t('agentStatus.refreshUsage', { ns: 'statusbar' })}
            title={t('agentStatus.refreshUsage', { ns: 'statusbar' })}
            disabled={isRefreshingPlanUsage}
            onClick={(event) => {
              event.stopPropagation();
              onRefreshPlanUsage();
            }}
            className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-muted-foreground outline-none transition-colors hover:bg-accent/80 hover:text-foreground focus-visible:ring-1 focus-visible:ring-ring disabled:opacity-60"
          >
            <RefreshCw
              className={cn('h-3 w-3', isRefreshingPlanUsage && 'animate-spin')}
              aria-hidden="true"
            />
          </button>
        ) : null}
      </div>

      {menuOpen && (
        <div className="absolute bottom-full right-0 z-50 pb-1.5">
          <div className="product-context-menu w-max min-w-[23.5rem] max-w-[min(36rem,calc(100vw-1.5rem))] overflow-hidden rounded-lg border border-border bg-popover font-sans text-[13px] leading-5 text-popover-foreground shadow-[var(--shadow-popover)] animate-in fade-in-0 slide-in-from-bottom-1 motion-reduce:animate-none">
            <div
              id={menuId}
              role="list"
              aria-label={t('agentStatus.enabledAgentsAria', {
                ns: 'statusbar',
              })}
              className="flex max-h-[min(26rem,calc(100vh-5rem))] flex-col gap-0.5 overflow-y-auto p-1.5"
            >
              {enabledAgents.map((agent) => {
                const isDefault = agent.agent_id === defaultAgent.agent_id;
                const canUpdate = Boolean(
                  updatableAgentIds?.has(agent.agent_id)
                );
                const row = presentAgentStatusRow(
                  agent,
                  operations?.[agent.agent_id]
                );
                const agentUsage = planUsages?.[agent.agent_id];
                const quotaRows = buildPlanQuotaRows(agentUsage);
                const hasQuota = quotaRows.length > 0;
                const summaryResetLabel = hasQuota
                  ? formatResetText(peakWindowResetMs(agentUsage))
                  : null;
                const openSettings = () => {
                  onOpenAgentSettings?.(agent.agent_id);
                  closeMenu();
                };
                const agentStatusText = statusLabel(agent);

                return (
                  <div
                    key={agent.agent_id}
                    role="listitem"
                    aria-label={agent.display_name}
                    className={cn(
                      'flex flex-col gap-1.5 rounded-md px-2.5 py-1.5 text-xs transition-colors',
                      hasQuota
                        ? 'bg-muted/45 hover:bg-muted/70'
                        : 'hover:bg-accent/55'
                    )}
                  >
                    <div className="flex min-w-0 items-center gap-2">
                      <span className="flex h-4 w-4 shrink-0 items-center justify-center">
                        <AgentManagementIcon
                          agent={agent}
                          className="h-4 w-4"
                        />
                      </span>
                      <div className="flex min-w-0 flex-1 items-center gap-1.5">
                        <span className="truncate text-[12.5px] font-medium text-foreground">
                          {agent.display_name}
                        </span>
                        {isDefault ? (
                          <span className="shrink-0 rounded bg-primary/10 px-1.5 py-0.5 text-[10px] font-medium leading-3 text-muted-foreground">
                            {t('agentStatus.defaultBadge', {
                              ns: 'statusbar',
                            })}
                          </span>
                        ) : null}
                      </div>

                      <div className="ml-auto flex shrink-0 items-center gap-2">
                        {canUpdate && !row.showStepper ? (
                          <AgentUpdateBadge
                            label={t('agentStatus.updateAvailable', {
                              ns: 'statusbar',
                            })}
                            onClick={
                              onOpenAgentSettings ? openSettings : undefined
                            }
                          />
                        ) : null}

                        {row.showStepper ? (
                          <AstryxStepper
                            current={row.stepperIndex}
                            onStepClick={() => openSettings()}
                          >
                            <AstryxStepperItem>
                              {t('agentStatus.acpDownload', {
                                ns: 'statusbar',
                              })}
                            </AstryxStepperItem>
                            <AstryxStepperItem>
                              {t('agentStatus.acpInstall', {
                                ns: 'statusbar',
                              })}
                            </AstryxStepperItem>
                            <AstryxStepperItem>
                              {t('agentStatus.acpCheck', { ns: 'statusbar' })}
                            </AstryxStepperItem>
                          </AstryxStepper>
                        ) : agent.lifecycle === 'ready' ? (
                          <>
                            {summaryResetLabel ? (
                              <span className="text-[11px] tabular-nums text-muted-foreground">
                                {summaryResetLabel}
                              </span>
                            ) : null}
                            <button
                              type="button"
                              aria-label={agentStatusText}
                              title={agentStatusText}
                              className="inline-flex h-5 w-5 items-center justify-center rounded-full outline-none transition-opacity hover:opacity-80 focus-visible:ring-1 focus-visible:ring-ring"
                              onClick={openSettings}
                            >
                              <span
                                role="status"
                                data-status={row.badgeStatus}
                                className={cn(
                                  'h-2 w-2 rounded-full',
                                  statusDotClass(agent.lifecycle)
                                )}
                              />
                            </button>
                          </>
                        ) : (
                          <button
                            type="button"
                            className="rounded-full outline-none transition-opacity hover:opacity-85 focus-visible:ring-1 focus-visible:ring-ring"
                            onClick={openSettings}
                          >
                            <OnboardingAgentStatusBadge
                              status={row.badgeStatus}
                            />
                          </button>
                        )}
                      </div>
                    </div>

                    {hasQuota ? (
                      <div
                        data-testid={`agent-status-quota-box-${agent.agent_id}`}
                        className="flex min-w-0 flex-col gap-1.5 pl-6"
                      >
                        {quotaRows.map((quotaRow, rowIndex) => (
                          <div
                            key={`quota-row-${rowIndex}`}
                            data-testid={`agent-status-quota-row-${agent.agent_id}-${rowIndex}`}
                            className="grid min-w-0 grid-cols-2 items-center gap-x-3.5 leading-4"
                          >
                            {quotaRow.map((item) => {
                              if (item.kind === 'credits') {
                                const creditsText = item.credits.unlimited
                                  ? t(
                                      'usageDashboard.planUsage.creditsUnlimited',
                                      {
                                        ns: 'tasks',
                                      }
                                    )
                                  : t(
                                      'usageDashboard.planUsage.creditsBalance',
                                      {
                                        ns: 'tasks',
                                        balance: item.credits.balance ?? '--',
                                      }
                                    );
                                return (
                                  <div
                                    key={item.id}
                                    title={creditsText}
                                    data-testid={`agent-status-quota-item-${agent.agent_id}-${item.id}`}
                                    className="flex min-w-0 items-center text-[11px] text-muted-foreground"
                                  >
                                    <span className="truncate tabular-nums">
                                      {creditsText}
                                    </span>
                                  </div>
                                );
                              }

                              const { window: quotaWindow } = item;
                              const usedPercent = clampPercent(
                                quotaWindow.usedPercent
                              );
                              const remainingPercent =
                                usedPercent === null
                                  ? null
                                  : Math.max(0, 100 - usedPercent);
                              const labelDesc =
                                describeWindowLabel(quotaWindow);
                              const windowLabel = t(
                                `usageDashboard.planUsage.${labelDesc.key}`,
                                labelDesc.count === undefined
                                  ? { ns: 'tasks' }
                                  : { ns: 'tasks', count: labelDesc.count }
                              );
                              const resetLabel = formatResetText(
                                quotaWindow.resetsAtMs
                              );
                              const tooltipText = [
                                windowLabel,
                                usedPercent !== null
                                  ? t('usageDashboard.planUsage.used', {
                                      ns: 'tasks',
                                      percent: usedPercent,
                                    })
                                  : null,
                                remainingPercent !== null
                                  ? t('usageDashboard.planUsage.remaining', {
                                      ns: 'tasks',
                                      percent: remainingPercent,
                                    })
                                  : null,
                                resetLabel,
                              ]
                                .filter(Boolean)
                                .join(' · ');

                              return (
                                <div
                                  key={item.id}
                                  title={tooltipText}
                                  data-testid={`agent-status-quota-item-${agent.agent_id}-${item.id}`}
                                  className="flex min-w-0 items-center justify-between gap-2 text-[11px]"
                                >
                                  <span className="min-w-0 truncate text-muted-foreground">
                                    {windowLabel}
                                  </span>
                                  <span className="flex shrink-0 items-center gap-1.5">
                                    <span className="w-11 shrink-0">
                                      <ProgressBar
                                        value={usedPercent ?? 0}
                                        max={100}
                                        label={`${agent.display_name} ${windowLabel}`}
                                        isLabelHidden
                                        hasValueLabel={false}
                                        variant={
                                          usedPercent !== null &&
                                          usedPercent >= 90
                                            ? 'error'
                                            : usedPercent !== null &&
                                                usedPercent >= 70
                                              ? 'warning'
                                              : 'accent'
                                        }
                                      />
                                    </span>
                                    <span
                                      className={cn(
                                        'w-7 shrink-0 text-right font-mono tabular-nums',
                                        usedPercent !== null &&
                                          usedPercent >= 90
                                          ? 'font-semibold text-destructive'
                                          : usedPercent !== null &&
                                              usedPercent >= 70
                                            ? 'font-semibold text-[var(--status-warning-text)]'
                                            : 'text-muted-foreground'
                                      )}
                                    >
                                      {usedPercent === null
                                        ? '--'
                                        : `${usedPercent}%`}
                                    </span>
                                  </span>
                                </div>
                              );
                            })}
                          </div>
                        ))}
                      </div>
                    ) : null}
                  </div>
                );
              })}
            </div>

            {onOpenAgentSettings || onRefreshPlanUsage ? (
              <div
                data-testid="agent-status-footer"
                className="flex items-center justify-between gap-3 border-t border-border/80 bg-muted/40 px-2.5 py-1.5 text-[11.5px]"
              >
                {onOpenAgentSettings ? (
                  <button
                    type="button"
                    data-testid="agent-status-manage-btn"
                    onClick={() => {
                      onOpenAgentSettings(primaryManageAgentId);
                      closeMenu();
                    }}
                    className={cn(
                      'inline-flex items-center gap-1 rounded px-1.5 py-0.5 font-medium outline-none transition-colors hover:bg-accent/70 focus-visible:ring-1 focus-visible:ring-ring',
                      hasUpdates
                        ? 'text-[var(--status-info-text)]'
                        : 'text-muted-foreground hover:text-foreground'
                    )}
                  >
                    <span>
                      {hasUpdates
                        ? t('agentStatus.updatesAndManage', {
                            ns: 'statusbar',
                            count: updatableCount,
                          })
                        : t('agentStatus.manageAgents', { ns: 'statusbar' })}
                    </span>
                    <ArrowRight className="h-3 w-3 shrink-0" aria-hidden />
                  </button>
                ) : (
                  <span />
                )}

                {onRefreshPlanUsage ? (
                  <button
                    type="button"
                    data-testid="agent-status-footer-refresh-btn"
                    disabled={isRefreshingPlanUsage}
                    onClick={() => onRefreshPlanUsage()}
                    className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 font-medium text-muted-foreground outline-none transition-colors hover:bg-accent/70 hover:text-foreground focus-visible:ring-1 focus-visible:ring-ring disabled:opacity-60"
                  >
                    <RefreshCw
                      className={cn(
                        'h-3 w-3 shrink-0',
                        isRefreshingPlanUsage && 'animate-spin'
                      )}
                      aria-hidden="true"
                    />
                    <span>
                      {t('agentStatus.refreshUsage', { ns: 'statusbar' })}
                    </span>
                  </button>
                ) : null}
              </div>
            ) : null}
          </div>
        </div>
      )}
    </div>
  );
}
