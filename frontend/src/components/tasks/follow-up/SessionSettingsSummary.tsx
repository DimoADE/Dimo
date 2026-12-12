import { Check, ChevronDown, ChevronLeft, ChevronRight } from 'lucide-react';
import { useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import type { AgentSessionConfigOption } from 'shared/types';
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import { isEnabledInstalledAgent } from '@/features/agents/operationalAgent';
import {
  normalizeAgentIdentity,
  type ConversationSessionModesState,
} from '@/features/conversation/conversationStore';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import { canonicalSessionAgentId } from '@/lib/sessionQueryCache';
import type { AgentInstanceOption } from '@/lib/providerInstancesApi';
import { cn } from '@/lib/utils';
import { orderChoicesByEffort } from '@/components/tasks/effort-slider/EffortSlider';
import { AgentRail, type AgentRailProps } from './AgentRail';
import { groupProviderModelChoices } from './ProviderModelChoices';
import {
  configOptionDisplayState,
  jsonValueToString,
  presentableSessionConfigOptions,
  resolvedConfigOptionChoices,
  visibleSessionConfigOptions,
  type DisplayChoice,
} from './SessionConfigOptionSelectors';
import {
  presentableSessionModes,
  scoreHighestPermissionMode,
} from './SessionModeSelector';
import { resolveComposerPermissionControl } from './ComposerContextFooter';
import i18n from '@/i18n';

type ConfigRow = {
  option: AgentSessionConfigOption;
  activeLabel: string;
  activeValue: string;
  toggleValues: { off: string; on: string } | null;
};

type SummaryItem = {
  key: string;
  label: string;
  isFast: boolean;
  isModel: boolean;
};

type DrillView =
  | { kind: 'mode' }
  | { kind: 'option'; optionKey: string }
  | { kind: 'provider'; optionKey: string; provider: string }
  | { kind: 'instance' }
  | { kind: 'persona-config' };

export type SessionPersona = {
  name: string;
  teamName?: string;
  summary?: string;
  agentName: string;
};

export type SessionAgentRailConfig = Omit<AgentRailProps, 'disabled'>;

export type SessionProviderInstanceConfig = {
  options: AgentInstanceOption[];
  selectedInstanceId: string;
  disabled?: boolean;
  onSelectInstance: (instanceId: string) => void;
};

function normalizedOption(option: AgentSessionConfigOption) {
  return `${option.category ?? ''} ${option.key} ${option.label}`.toLowerCase();
}

function isModelOption(option: AgentSessionConfigOption) {
  const identity = `${option.key} ${option.label}`.toLowerCase();
  return option.category === 'model' || identity.includes('model');
}

function isModeOption(option: AgentSessionConfigOption) {
  return (
    option.category === 'mode' ||
    (option.key ?? '').toLowerCase() === 'mode' ||
    (option.label ?? '').trim().toLowerCase() === 'mode'
  );
}

function isEffortOption(option: AgentSessionConfigOption) {
  const value = normalizedOption(option);
  return (
    option.category === 'thought_level' ||
    value.includes('thought') ||
    value.includes('effort') ||
    value.includes('reasoning')
  );
}

function isFastOption(option: AgentSessionConfigOption) {
  return normalizedOption(option).includes('fast');
}

function isUnrestrictedMode(mode: { id: string; label?: string | null }) {
  return scoreHighestPermissionMode(mode.id, mode.label) !== null;
}

function toggleValuesForOption(
  option: AgentSessionConfigOption,
  choices: NonNullable<AgentSessionConfigOption['choices']>
): ConfigRow['toggleValues'] {
  if (typeof option.value === 'boolean') {
    return { off: 'false', on: 'true' };
  }
  if (!isFastOption(option)) return null;

  const findChoiceValue = (values: Set<string>) =>
    choices.find((choice) => {
      const value = jsonValueToString(choice.value).trim().toLowerCase();
      const label = (choice.label ?? '').trim().toLowerCase();
      return values.has(value) || values.has(label);
    });
  const offChoice = findChoiceValue(new Set(['false', 'off', 'disabled']));
  const onChoice = findChoiceValue(new Set(['true', 'on', 'enabled']));
  if (!offChoice || !onChoice) return null;

  return {
    off: jsonValueToString(offChoice.value),
    on: jsonValueToString(onChoice.value),
  };
}

function optionPriority(option: AgentSessionConfigOption) {
  if (isModeOption(option)) return 0;
  if (isModelOption(option)) return 10;
  if (isEffortOption(option)) return 20;
  if (isFastOption(option)) return 30;
  return 40;
}

function effortLabel(value: string, fallback: string): string {
  const normalized = `${value} ${fallback}`
    .toLowerCase()
    .replace(/[^a-z]/g, '');

  if (/(ultrathink|ultra)/.test(normalized)) return 'Ultra';
  if (/(maximum|max)/.test(normalized)) return 'Max';
  if (/(xhigh|extrahigh|veryhigh)/.test(normalized))
    return i18n.t('panels:ui.effort.extraHigh');
  if (/(default|auto)/.test(normalized))
    return i18n.t('panels:ui.effort.default');
  if (/high/.test(normalized)) return i18n.t('panels:ui.effort.high');
  if (/(medium|med|mid)/.test(normalized))
    return i18n.t('panels:ui.effort.medium');
  if (/(minimal|min|low)/.test(normalized))
    return i18n.t('panels:ui.effort.low');
  return fallback;
}

export function resolveSessionModelDisplayLabel(
  options: AgentSessionConfigOption[] | undefined,
  pending: Record<string, string> = {}
): string | null {
  if (!options || options.length === 0) return null;
  const visible = visibleSessionConfigOptions(options);
  const modelOption = visible.find(isModelOption);
  if (!modelOption) return null;
  const choices = resolvedConfigOptionChoices(modelOption, visible, pending);
  if (choices.length > 0) {
    const { displayChoices, presentedActiveValue } = configOptionDisplayState(
      modelOption,
      pending[modelOption.key] ?? null,
      choices
    );
    const activeChoice = displayChoices.find(
      (choice) => choice.value === presentedActiveValue
    );
    const label = (activeChoice?.name ?? presentedActiveValue).trim();
    return label || null;
  }
  const fallback = (
    pending[modelOption.key] ?? jsonValueToString(modelOption.value ?? null)
  ).trim();
  return fallback || null;
}

const OPTION_ROW_CLASS =
  'flex w-full items-center justify-between gap-2.5 rounded-sm px-2 py-1.5 text-left transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] disabled:pointer-events-none disabled:opacity-50';

/**
 * Compact master-detail entry point for composer session settings.
 * The closed pill surfaces Agent icon, active model/agent name (with Fast flow
 * when active), and reasoning effort; the open popover pairs a labeled left
 * Agent rail with an in-place drill-down detail pane for Session Mode, Model,
 * Thinking Level, provider instances, and boolean toggles.
 */
export function SessionSettingsSummary({
  sessionModes,
  selectedMode = null,
  onSelectMode,
  options,
  pending,
  onSelectConfigOption,
  persona = null,
  disabled = false,
  dropdownSide = 'top',
  dropdownAlign = 'start',
  agentIcon = null,
  agentIconLight = null,
  agentIconDark = null,
  agentIconSvg = null,
  agentRail = null,
  providerInstanceConfig = null,
  controlsLoading = false,
  showPermissionInSummary = false,
}: {
  sessionModes?: ConversationSessionModesState;
  selectedMode?: string | null;
  onSelectMode?: (modeId: string) => void;
  options: AgentSessionConfigOption[];
  pending: Record<string, string>;
  onSelectConfigOption?: (key: string, value: string) => void;
  persona?: SessionPersona | null;
  disabled?: boolean;
  dropdownSide?: 'top' | 'bottom';
  dropdownAlign?: 'start' | 'center' | 'end';
  agentIcon?: string | null;
  agentIconLight?: string | null;
  agentIconDark?: string | null;
  agentIconSvg?: string | null;
  agentRail?: SessionAgentRailConfig | null;
  providerInstanceConfig?: SessionProviderInstanceConfig | null;
  controlsLoading?: boolean;
  showPermissionInSummary?: boolean;
}) {
  const { t } = useTranslation(['tasks', 'common', 'settings']);
  const [open, setOpen] = useState(false);
  const [drillStack, setDrillStack] = useState<DrillView[]>([]);

  const activeModeId = selectedMode ?? sessionModes?.current ?? null;
  const visibleOptions = useMemo(
    () => visibleSessionConfigOptions(options),
    [options]
  );
  const presentableOptions = useMemo(
    () =>
      presentableSessionConfigOptions(
        options,
        onSelectMode ? (sessionModes?.modes ?? []) : []
      ),
    [onSelectMode, options, sessionModes?.modes]
  );
  const presentableModes = useMemo(
    () => presentableSessionModes(sessionModes?.modes ?? []),
    [sessionModes?.modes]
  );
  const activeMode = presentableModes.find((mode) => mode.id === activeModeId);

  const configRows = useMemo<ConfigRow[]>(() => {
    if (!onSelectConfigOption) return [];

    return presentableOptions
      .map((option) => {
        const choices = resolvedConfigOptionChoices(
          option,
          visibleOptions,
          pending
        );
        const toggleValues = toggleValuesForOption(option, choices);
        if (!toggleValues && choices.length <= 1) return null;

        if (toggleValues) {
          const activeValue =
            pending[option.key] ?? jsonValueToString(option.value ?? null);
          const checked = activeValue === toggleValues.on;
          return {
            option,
            activeLabel: checked
              ? t('sessionSettings.on')
              : t('sessionSettings.off'),
            activeValue,
            toggleValues,
          };
        }

        const { displayChoices, presentedActiveValue } =
          configOptionDisplayState(
            option,
            pending[option.key] ?? null,
            choices
          );
        const activeChoice = displayChoices.find(
          (choice) => choice.value === presentedActiveValue
        );
        return {
          option,
          activeLabel: isEffortOption(option)
            ? effortLabel(
                presentedActiveValue,
                activeChoice?.name ?? jsonValueToString(option.value ?? null)
              )
            : (activeChoice?.name ?? jsonValueToString(option.value ?? null)),
          activeValue: presentedActiveValue,
          toggleValues: null,
        };
      })
      .filter((row): row is ConfigRow => row !== null)
      .sort(
        (left, right) =>
          optionPriority(left.option) - optionPriority(right.option)
      );
  }, [onSelectConfigOption, pending, presentableOptions, t, visibleOptions]);

  const showAgentRail = useMemo(
    () =>
      Boolean(agentRail?.profiles) &&
      (agentRail?.selectableAgents.some(isEnabledInstalledAgent) ?? false),
    [agentRail?.profiles, agentRail?.selectableAgents]
  );
  const showPersonaOnly = Boolean(persona) && !showAgentRail;

  const railSelectedAgentId =
    agentRail?.effectiveExecutorProfile?.executor ?? null;
  const railSelectedAgent = useMemo(() => {
    if (!railSelectedAgentId) return null;
    const canonicalTarget = canonicalSessionAgentId(railSelectedAgentId);
    const normalizedTarget = normalizeAgentIdentity(railSelectedAgentId);
    return (
      agentRail?.selectableAgents.find(
        (agent) =>
          agent.agentId === railSelectedAgentId ||
          canonicalSessionAgentId(agent.agentId) === canonicalTarget ||
          (normalizedTarget !== '' &&
            normalizeAgentIdentity(agent.agentId) === normalizedTarget)
      ) ?? null
    );
  }, [agentRail?.selectableAgents, railSelectedAgentId]);
  const resolvedAgentId = agentIcon ?? railSelectedAgentId;
  const resolvedIconLight =
    agentIconLight ?? railSelectedAgent?.iconLight ?? null;
  const resolvedIconDark = agentIconDark ?? railSelectedAgent?.iconDark ?? null;
  const resolvedIconSvg = agentIconSvg ?? railSelectedAgent?.iconSvg ?? null;
  const selectedAgentLabel =
    railSelectedAgent?.displayName ??
    (resolvedAgentId
      ? getAgentName(resolvedAgentId)
      : t('sessionSettings.title'));

  const summary: SummaryItem[] = [
    ...(activeMode?.label
      ? [
          {
            key: 'session-mode',
            label: activeMode.label,
            isFast: false,
            isModel: false,
          },
        ]
      : []),
    ...configRows.flatMap((row): SummaryItem[] => {
      if (row.toggleValues && row.activeValue !== row.toggleValues.on) {
        return [];
      }

      const isFast = Boolean(row.toggleValues) && isFastOption(row.option);
      return [
        {
          key: row.option.key,
          label: isFast
            ? 'Fast'
            : row.toggleValues
              ? row.option.label
              : row.activeLabel,
          isFast,
          isModel: isModelOption(row.option),
        },
      ];
    }),
  ];

  const showInstanceRow = Boolean(
    providerInstanceConfig && providerInstanceConfig.options.length >= 2
  );
  const activeInstanceOption = useMemo(() => {
    if (!providerInstanceConfig) return null;
    return (
      providerInstanceConfig.options.find(
        (option) =>
          option.instanceId === providerInstanceConfig.selectedInstanceId
      ) ??
      providerInstanceConfig.options[0] ??
      null
    );
  }, [providerInstanceConfig]);

  const hasSessionControls =
    (Boolean(onSelectMode) && presentableModes.length > 0) ||
    configRows.length > 0;

  const permissionControl = showPermissionInSummary
    ? resolveComposerPermissionControl({
        sessionModes,
        selectedMode,
        sessionConfigOptions: options,
        selectedConfigValues: pending,
        defaultTitle: t('sessionModeSelector.title'),
      })
    : null;

  if (
    !showPersonaOnly &&
    !showAgentRail &&
    !showInstanceRow &&
    !hasSessionControls &&
    summary.length === 0 &&
    !permissionControl &&
    !resolvedAgentId
  ) {
    return null;
  }

  const fastEnabled = summary.some((item) => item.isFast);
  const modelRow = configRows.find(
    (row) => isModelOption(row.option) && !row.toggleValues
  );
  const effortRow = configRows.find(
    (row) => isEffortOption(row.option) && !row.toggleValues
  );
  const primaryNameLabel =
    modelRow?.activeLabel ?? (resolvedAgentId ? selectedAgentLabel : null);
  const visibleSummary: Array<{
    key: string;
    label: string;
    isPrimaryName: boolean;
  }> = [
    ...(permissionControl
      ? [
          {
            key:
              permissionControl.source === 'mode'
                ? 'session-mode'
                : (permissionControl.optionKey ?? 'session-permission'),
            label: permissionControl.activeLabel,
            isPrimaryName: false,
          },
        ]
      : []),
    ...(primaryNameLabel
      ? [
          {
            key: modelRow?.option.key ?? 'agent-name',
            label: primaryNameLabel,
            isPrimaryName: true,
          },
        ]
      : []),
    ...(effortRow
      ? [
          {
            key: effortRow.option.key,
            label: effortRow.activeLabel,
            isPrimaryName: false,
          },
        ]
      : []),
  ];
  const summaryText =
    summary.length > 0
      ? summary.map((item) => item.label).join(' · ')
      : permissionControl
        ? permissionControl.activeLabel
        : resolvedAgentId
          ? selectedAgentLabel
          : '';
  const triggerLabel =
    showPersonaOnly && persona
      ? persona.name
      : summaryText
        ? `${t('sessionSettings.title')}: ${summaryText}`
        : t('sessionSettings.title');

  const pushView = (view: DrillView) => {
    setDrillStack((prev) => [...prev, view]);
  };
  const popView = () => {
    setDrillStack((prev) => prev.slice(0, -1));
  };
  const resetToParentAfterPick = () => {
    setDrillStack((prev) => {
      if (prev.length === 0) return prev;
      const top = prev[prev.length - 1];
      if (top.kind === 'provider') {
        return prev.slice(0, -2);
      }
      return prev.slice(0, -1);
    });
  };

  const handleOpenChange = (nextOpen: boolean) => {
    setOpen(nextOpen);
    if (!nextOpen) {
      setDrillStack([]);
    }
  };

  const activeView = drillStack[drillStack.length - 1] ?? null;

  const renderSessionControlRows = () => (
    <div className="space-y-0.5 p-1.5">
      {onSelectMode && presentableModes.length > 0 ? (
        <DetailDrillRow
          label={t('sessionModeSelector.title')}
          value={activeMode?.label ?? t('sessionModeSelector.fallbackLabel')}
          highlightWarning={Boolean(
            activeMode && isUnrestrictedMode(activeMode)
          )}
          disabled={disabled}
          onClick={() => pushView({ kind: 'mode' })}
        />
      ) : null}
      {configRows.map((row) =>
        row.toggleValues ? (
          <ToggleRow
            key={row.option.key}
            row={row}
            disabled={disabled}
            onSelect={onSelectConfigOption!}
          />
        ) : (
          <DetailDrillRow
            key={row.option.key}
            label={row.option.label}
            value={row.activeLabel}
            disabled={disabled}
            onClick={() =>
              pushView({ kind: 'option', optionKey: row.option.key })
            }
          />
        )
      )}
    </div>
  );

  const renderDrillContent = (): ReactNode => {
    if (
      activeView?.kind === 'mode' &&
      onSelectMode &&
      presentableModes.length > 0
    ) {
      return (
        <SecondaryListView
          title={t('sessionModeSelector.title')}
          backLabel={t('readyContent.back', { defaultValue: '返回' })}
          onBack={popView}
        >
          {presentableModes.map((mode) => {
            const active = mode.id === activeModeId;
            const unrestricted = isUnrestrictedMode(mode);
            return (
              <SecondaryListItem
                key={mode.id}
                label={mode.label}
                description={mode.description}
                active={active}
                highlightWarning={unrestricted}
                disabled={disabled}
                onClick={() => {
                  onSelectMode(mode.id);
                  resetToParentAfterPick();
                }}
              />
            );
          })}
        </SecondaryListView>
      );
    }

    if (
      activeView?.kind === 'instance' &&
      showInstanceRow &&
      providerInstanceConfig &&
      activeInstanceOption
    ) {
      return (
        <SecondaryListView
          title={t('sessionCreation.instanceLabel', { defaultValue: '实例' })}
          backLabel={t('readyContent.back', { defaultValue: '返回' })}
          onBack={popView}
        >
          {providerInstanceConfig.options.map((option) => {
            const active =
              option.instanceId === activeInstanceOption.instanceId;
            return (
              <button
                key={option.instanceId}
                type="button"
                role="menuitem"
                data-testid={`session-settings-instance-option-${option.instanceId}`}
                disabled={disabled || providerInstanceConfig.disabled}
                onClick={() => {
                  providerInstanceConfig.onSelectInstance(option.instanceId);
                  resetToParentAfterPick();
                }}
                className={cn(OPTION_ROW_CLASS, active && 'bg-accent/55')}
              >
                <span className="flex min-w-0 flex-1 items-center gap-1.5">
                  <span
                    className={cn(
                      'truncate text-[13px] text-foreground',
                      active && 'font-medium'
                    )}
                  >
                    {option.displayName}
                  </span>
                  {option.isDefault ? (
                    <span className="shrink-0 rounded bg-primary/10 px-1.5 py-0.5 text-[10px] font-medium text-primary">
                      {t('settings:providerInstances.defaultBadge', {
                        defaultValue: '默认',
                      })}
                    </span>
                  ) : null}
                </span>
                {active ? (
                  <Check className="h-3.5 w-3.5 shrink-0 text-foreground" />
                ) : null}
              </button>
            );
          })}
        </SecondaryListView>
      );
    }

    if (
      (activeView?.kind === 'option' || activeView?.kind === 'provider') &&
      onSelectConfigOption
    ) {
      const targetRow = configRows.find(
        (candidate) =>
          candidate.option.key === activeView.optionKey &&
          !candidate.toggleValues
      );
      if (targetRow) {
        const rawChoices = resolvedConfigOptionChoices(
          targetRow.option,
          visibleOptions,
          pending
        );
        const { displayChoices, presentedActiveValue } =
          configOptionDisplayState(
            targetRow.option,
            pending[targetRow.option.key] ?? null,
            rawChoices
          );

        if (isEffortOption(targetRow.option)) {
          const orderedEffortChoices = orderChoicesByEffort(
            displayChoices.map((choice) => ({
              value: choice.value,
              label: effortLabel(choice.value, choice.name),
              description: choice.description,
            }))
          );
          return (
            <SecondaryListView
              title={targetRow.option.label}
              backLabel={t('readyContent.back', { defaultValue: '返回' })}
              onBack={popView}
            >
              {orderedEffortChoices.map((choice) => (
                <SecondaryListItem
                  key={choice.value}
                  label={choice.label}
                  description={choice.description}
                  active={choice.value === presentedActiveValue}
                  disabled={disabled}
                  onClick={() => {
                    onSelectConfigOption(targetRow.option.key, choice.value);
                    resetToParentAfterPick();
                  }}
                />
              ))}
            </SecondaryListView>
          );
        }

        const grouped = isModelOption(targetRow.option)
          ? groupProviderModelChoices(displayChoices)
          : null;

        if (activeView.kind === 'provider' && grouped) {
          const group = grouped.providers.find(
            (candidate) => candidate.provider === activeView.provider
          );
          if (group) {
            return (
              <SecondaryListView
                title={group.provider}
                backLabel={t('readyContent.back', { defaultValue: '返回' })}
                onBack={popView}
              >
                {group.models.map((choice, index) => (
                  <SecondaryListItem
                    key={`${choice.value}:${index}`}
                    label={choice.name}
                    description={choice.description}
                    active={choice.value === presentedActiveValue}
                    disabled={disabled}
                    onClick={() => {
                      onSelectConfigOption(targetRow.option.key, choice.value);
                      resetToParentAfterPick();
                    }}
                  />
                ))}
              </SecondaryListView>
            );
          }
        }

        if (grouped) {
          return (
            <SecondaryListView
              title={targetRow.option.label}
              backLabel={t('readyContent.back', { defaultValue: '返回' })}
              onBack={popView}
            >
              {grouped.plain.map((choice) => (
                <SecondaryListItem
                  key={choice.value}
                  label={choice.name}
                  description={choice.description}
                  active={choice.value === presentedActiveValue}
                  disabled={disabled}
                  onClick={() => {
                    onSelectConfigOption(targetRow.option.key, choice.value);
                    resetToParentAfterPick();
                  }}
                />
              ))}
              {grouped.providers.map((group) => {
                const groupActive = group.models.some(
                  (model) => model.value === presentedActiveValue
                );
                return (
                  <button
                    key={group.provider}
                    type="button"
                    role="menuitem"
                    data-testid={`model-provider-${group.provider}`}
                    title={group.provider}
                    disabled={disabled}
                    onClick={() =>
                      pushView({
                        kind: 'provider',
                        optionKey: targetRow.option.key,
                        provider: group.provider,
                      })
                    }
                    className={cn(
                      OPTION_ROW_CLASS,
                      groupActive && 'bg-accent/55'
                    )}
                  >
                    <span
                      className={cn(
                        'min-w-0 flex-1 truncate text-[13px] text-foreground',
                        groupActive && 'font-medium'
                      )}
                    >
                      {group.provider}
                    </span>
                    <span className="inline-flex shrink-0 items-center gap-1">
                      {groupActive ? (
                        <Check className="h-3.5 w-3.5 text-foreground" />
                      ) : null}
                      <ChevronRight className="h-3.5 w-3.5 text-muted-foreground" />
                    </span>
                  </button>
                );
              })}
            </SecondaryListView>
          );
        }

        return (
          <SecondaryListView
            title={targetRow.option.label}
            backLabel={t('readyContent.back', { defaultValue: '返回' })}
            onBack={popView}
          >
            {displayChoices.map((choice: DisplayChoice) => (
              <SecondaryListItem
                key={choice.value}
                label={choice.name}
                description={choice.description}
                active={choice.value === presentedActiveValue}
                disabled={disabled}
                onClick={() => {
                  onSelectConfigOption(targetRow.option.key, choice.value);
                  resetToParentAfterPick();
                }}
              />
            ))}
          </SecondaryListView>
        );
      }
    }

    if (
      activeView?.kind === 'persona-config' &&
      showPersonaOnly &&
      hasSessionControls
    ) {
      return (
        <SecondaryListView
          title={t('sessionSettings.sessionConfig')}
          backLabel={t('readyContent.back', { defaultValue: '返回' })}
          onBack={popView}
        >
          {renderSessionControlRows()}
        </SecondaryListView>
      );
    }

    return null;
  };

  const secondaryContent = renderDrillContent();

  return (
    <Popover open={open} onOpenChange={handleOpenChange}>
      <PopoverTrigger asChild>
        <button
          type="button"
          data-testid="session-settings-summary"
          disabled={disabled}
          aria-label={triggerLabel}
          title={triggerLabel}
          className={cn(
            'group inline-flex h-8 min-w-0 max-w-[min(29rem,calc(100vw-14rem))] items-center gap-2 rounded-md border-0 bg-transparent px-2.5 text-sm font-medium tracking-[-0.01em] text-foreground transition-colors',
            'hover:bg-muted/60 data-[state=open]:bg-muted/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50',
            'active:scale-[0.98]'
          )}
        >
          {resolvedAgentId ? (
            <AgentIcon
              agent={resolvedAgentId}
              className="h-[18px] w-[18px] shrink-0"
              iconLight={resolvedIconLight}
              iconDark={resolvedIconDark}
              iconSvg={resolvedIconSvg}
            />
          ) : null}
          <span className="truncate">
            {showPersonaOnly && persona
              ? persona.name
              : visibleSummary.length > 0
                ? visibleSummary.map((item, index) => (
                    <span key={item.key}>
                      {index > 0 ? <span aria-hidden="true"> · </span> : null}
                      <span
                        className={cn(
                          fastEnabled &&
                            item.isPrimaryName &&
                            'composer-fast-model-flow'
                        )}
                      >
                        {item.label}
                      </span>
                    </span>
                  ))
                : selectedAgentLabel}
          </span>
          <ChevronDown className="h-4 w-4 shrink-0 text-muted-foreground transition-transform duration-150 group-data-[state=open]:rotate-180" />
        </button>
      </PopoverTrigger>
      <PopoverContent
        side={dropdownSide}
        align={dropdownAlign}
        sideOffset={8}
        onEscapeKeyDown={(event) => {
          if (drillStack.length > 0) {
            event.preventDefault();
            popView();
          }
        }}
        className={cn(
          'overflow-hidden rounded-lg border border-border/80 bg-popover p-0 text-popover-foreground',
          showAgentRail
            ? 'w-[min(26rem,calc(100vw-2rem))]'
            : 'w-[min(18.5rem,calc(100vw-2rem))]'
        )}
      >
        {showPersonaOnly && persona ? (
          <div className="flex max-h-[min(20rem,var(--radix-popover-content-available-height,20rem))] flex-col overflow-hidden bg-popover">
            {secondaryContent ?? (
              <div className="space-y-0.5 overflow-y-auto p-1.5">
                <PersonaFact
                  label={t('sessionSettings.personaName')}
                  value={persona.name}
                />
                <PersonaFact
                  label={t('sessionSettings.personaAgent')}
                  value={
                    <>
                      <AgentIcon
                        agent={persona.agentName}
                        className="h-4 w-4 shrink-0"
                      />
                      <span className="truncate">
                        {getAgentName(persona.agentName)}
                      </span>
                    </>
                  }
                />
                {showInstanceRow && activeInstanceOption ? (
                  <DetailDrillRow
                    testId="session-settings-instance-trigger"
                    label={t('sessionCreation.instanceLabel', {
                      defaultValue: '实例',
                    })}
                    value={activeInstanceOption.displayName}
                    disabled={
                      disabled || Boolean(providerInstanceConfig?.disabled)
                    }
                    onClick={() => pushView({ kind: 'instance' })}
                  />
                ) : null}
                {hasSessionControls ? (
                  <>
                    <div className="mx-2 my-1 h-px bg-border/70" />
                    <DetailDrillRow
                      label={t('sessionSettings.sessionConfig')}
                      value=""
                      disabled={disabled}
                      onClick={() => pushView({ kind: 'persona-config' })}
                    />
                  </>
                ) : null}
              </div>
            )}
          </div>
        ) : showAgentRail && agentRail ? (
          <div
            data-testid="session-settings-layered-shell"
            className="flex min-h-[9.5rem] items-stretch bg-popover"
          >
            <div className="w-[8.5rem] shrink-0 border-r border-border/70 bg-muted">
              <div
                data-testid="session-settings-agent-rail"
                data-overlay-scrollbar="off"
                className="max-h-[min(20rem,var(--radix-popover-content-available-height,20rem))] overflow-y-auto overflow-x-hidden overscroll-contain p-1.5 [scrollbar-width:none] [-ms-overflow-style:none] [&::-webkit-scrollbar]:hidden [&::-webkit-scrollbar]:h-0 [&::-webkit-scrollbar]:w-0"
              >
                <AgentRail
                  profiles={agentRail.profiles}
                  effectiveExecutorProfile={agentRail.effectiveExecutorProfile}
                  onChangeExecutorProfile={(profile) => {
                    setDrillStack([]);
                    agentRail.onChangeExecutorProfile(profile);
                  }}
                  disabled={disabled}
                  selectableAgents={agentRail.selectableAgents}
                />
              </div>
            </div>
            <div
              data-testid="session-settings-detail-card"
              className="flex max-h-[min(20rem,var(--radix-popover-content-available-height,20rem))] min-w-0 flex-1 flex-col overflow-hidden bg-popover"
            >
              {secondaryContent ?? (
                <>
                  <div className="flex items-center justify-between gap-2 border-b border-border/70 px-3 py-2">
                    <span className="min-w-0 truncate text-[13px] font-semibold text-foreground">
                      {selectedAgentLabel}
                    </span>
                    {showInstanceRow && activeInstanceOption ? (
                      <button
                        type="button"
                        data-testid="session-settings-instance-trigger"
                        disabled={
                          disabled || Boolean(providerInstanceConfig?.disabled)
                        }
                        onClick={() => pushView({ kind: 'instance' })}
                        className="inline-flex max-w-[7.5rem] shrink-0 items-center gap-0.5 rounded-full bg-muted px-2 py-0.5 text-[11px] font-medium text-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] disabled:pointer-events-none disabled:opacity-50"
                      >
                        <span className="truncate">
                          {activeInstanceOption.displayName}
                        </span>
                        <ChevronRight className="h-3 w-3 shrink-0 text-muted-foreground" />
                      </button>
                    ) : null}
                  </div>
                  <div className="min-h-0 flex-1 overflow-y-auto">
                    {hasSessionControls ? (
                      renderSessionControlRows()
                    ) : (
                      <div className="px-3 py-2.5 text-xs text-muted-foreground">
                        {controlsLoading
                          ? t('sessionCreation.controlsLoading')
                          : t('sessionSettings.defaultConfig')}
                      </div>
                    )}
                  </div>
                </>
              )}
            </div>
          </div>
        ) : (
          <div className="flex max-h-[min(20rem,var(--radix-popover-content-available-height,20rem))] flex-col overflow-hidden bg-popover">
            {secondaryContent ?? (
              <>
                <div className="border-b border-border/70 px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.06em] text-muted-foreground">
                  {t('sessionSettings.title')}
                </div>
                <div className="min-h-0 flex-1 overflow-y-auto">
                  {showInstanceRow && activeInstanceOption ? (
                    <div className="border-b border-border/70 p-1.5">
                      <DetailDrillRow
                        testId="session-settings-instance-trigger"
                        label={t('sessionCreation.instanceLabel', {
                          defaultValue: '实例',
                        })}
                        value={activeInstanceOption.displayName}
                        disabled={
                          disabled || Boolean(providerInstanceConfig?.disabled)
                        }
                        onClick={() => pushView({ kind: 'instance' })}
                      />
                    </div>
                  ) : null}
                  {hasSessionControls ? renderSessionControlRows() : null}
                </div>
              </>
            )}
          </div>
        )}
      </PopoverContent>
    </Popover>
  );
}

function PersonaFact({ label, value }: { label: string; value: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-3 px-2 py-1.5">
      <span className="shrink-0 text-xs text-muted-foreground">{label}</span>
      <span className="inline-flex max-w-[11rem] items-center gap-1.5 truncate text-[13px] font-medium text-foreground">
        {value}
      </span>
    </div>
  );
}

function DetailDrillRow({
  label,
  value,
  highlightWarning = false,
  disabled,
  testId,
  onClick,
}: {
  label: string;
  value: string;
  highlightWarning?: boolean;
  disabled: boolean;
  testId?: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      data-testid={testId}
      disabled={disabled}
      onClick={onClick}
      className={OPTION_ROW_CLASS}
    >
      <span className="shrink-0 text-xs text-muted-foreground">{label}</span>
      <span className="inline-flex min-w-0 items-center gap-1.5">
        {highlightWarning ? (
          <span
            aria-hidden="true"
            className="h-1.5 w-1.5 shrink-0 rounded-full bg-[hsl(var(--warning))]"
          />
        ) : null}
        {value ? (
          <span className="truncate text-[13px] font-medium text-foreground">
            {value}
          </span>
        ) : null}
        <ChevronRight className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
      </span>
    </button>
  );
}

function SecondaryListView({
  title,
  backLabel,
  onBack,
  children,
}: {
  title: string;
  backLabel: string;
  onBack: () => void;
  children: ReactNode;
}) {
  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="flex items-center gap-1 border-b border-border/70 px-2 py-1.5">
        <button
          type="button"
          onClick={onBack}
          aria-label={backLabel}
          className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]"
        >
          <ChevronLeft className="h-3.5 w-3.5" />
        </button>
        <span className="min-w-0 flex-1 truncate text-[13px] font-semibold text-foreground">
          {title}
        </span>
      </div>
      <div
        role="menu"
        aria-label={title}
        className="min-h-0 flex-1 space-y-0.5 overflow-y-auto p-1.5"
      >
        {children}
      </div>
    </div>
  );
}

function SecondaryListItem({
  label,
  description,
  active,
  highlightWarning = false,
  disabled,
  onClick,
}: {
  label: string;
  description?: string | null;
  active: boolean;
  highlightWarning?: boolean;
  disabled: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      role="menuitem"
      disabled={disabled}
      title={description ?? undefined}
      onClick={onClick}
      className={cn(OPTION_ROW_CLASS, active && 'bg-accent/55')}
    >
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="inline-flex items-center gap-1.5">
          {highlightWarning ? (
            <span
              aria-hidden="true"
              className="h-1.5 w-1.5 shrink-0 rounded-full bg-[hsl(var(--warning))]"
            />
          ) : null}
          <span
            className={cn(
              'truncate text-[13px] text-foreground',
              active && 'font-medium'
            )}
          >
            {label}
          </span>
        </span>
        {description ? (
          <span className="line-clamp-2 text-[11px] leading-snug text-muted-foreground">
            {description}
          </span>
        ) : null}
      </span>
      {active ? (
        <Check className="h-3.5 w-3.5 shrink-0 text-foreground" />
      ) : null}
    </button>
  );
}

function ToggleRow({
  row,
  onSelect,
  disabled,
}: {
  row: ConfigRow;
  onSelect: (key: string, value: string) => void;
  disabled: boolean;
}) {
  const toggleValues = row.toggleValues;
  if (!toggleValues) return null;
  const checked = row.activeValue === toggleValues.on;
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      onClick={() =>
        onSelect(row.option.key, checked ? toggleValues.off : toggleValues.on)
      }
      className={OPTION_ROW_CLASS}
    >
      <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">
        {row.option.label}
      </span>
      <span
        aria-hidden="true"
        className={cn(
          'inline-flex h-4 w-7 shrink-0 items-center rounded-full border p-0.5 transition-colors',
          checked
            ? 'border-[var(--switch-checked-border)] bg-[var(--switch-checked-track)]'
            : 'border-border bg-[var(--surface-control)]'
        )}
      >
        <span
          className={cn(
            'block h-3 w-3 rounded-full shadow-[var(--shadow-switch-thumb)] transition-transform',
            checked
              ? 'translate-x-3 bg-[var(--switch-checked-thumb)]'
              : 'translate-x-0 bg-background'
          )}
        />
      </span>
    </button>
  );
}
