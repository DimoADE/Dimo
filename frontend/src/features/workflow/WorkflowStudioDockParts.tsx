import type { ReactNode } from 'react';
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  Loader2,
  RefreshCw,
} from 'lucide-react';
import type { IDockviewPanelProps } from 'dockview-react';
import type { TFunction } from 'i18next';
import type {
  WorkflowDefinition,
  WorkflowDefinitionSummary,
  WorkflowStepView,
  WorkflowVersionView,
} from 'shared/types';
import { projectsApi } from '@/lib/api/projects';
import { sessionsApi } from '@/lib/api/sessions';
import { buildWorkflowTriggerRuleSpec } from '@/components/kanban/automation/automationAgentBridge';
import {
  AstryxSelect,
  type AstryxSelectOption,
} from '@/components/ui/astryx-select';
import { Button } from '@/components/ui/button';
import type { createPulseApi } from '@/lib/api/pulse';
import { toast } from '@/components/ui/toast';
import {
  getWorkflowPresetTemplates,
  toBackendWorkflowDefinition,
  validateStudioWorkflowExhaustively,
  type StudioWorkflowDefinition,
  type StudioWorkflowStep,
  type WorkflowTranslateFn,
} from './WorkflowStudio';
import {
  sourcePathForWorkflowName,
  writeWorkflowSourceFile,
} from './canvasDraft';
import type { createWorkflowApi } from './workflowApi';
import type { createWorkflowSourceApi } from './workflowSourceApi';

export type StudioTriggerStep = Extract<
  StudioWorkflowStep,
  { kind: 'trigger' }
>;

export type UnnamedTaskPrompt =
  | { intent: 'leave' }
  | { intent: 'create' }
  | { intent: 'switch'; definitionId: string }
  | { intent: 'save'; isPublish: boolean };

export type WorkflowStudioOpenDetail = {
  definitionId?: string | null;
  presetId?: string | null;
  initialDefinition?: StudioWorkflowDefinition | null;
  sourceRuleId?: string | null;
  createNew?: boolean;
};

export type WorkflowStudioWindow = Window & {
  __VIBEX_PENDING_WORKFLOW_STUDIO_OPEN__?: WorkflowStudioOpenDetail | null;
};

export type WorkflowStudioDockPanelProps = Partial<IDockviewPanelProps> & {
  embedded?: boolean;
  projectId?: string | null;
  onBack?: () => void;
  rightToolbarSlot?: ReactNode;
};

export async function readWorkflowSourceDocument(
  api: ReturnType<typeof createWorkflowSourceApi>,
  path: string
): Promise<{ definition: WorkflowDefinition; revision: string } | null> {
  try {
    const existing = await api.read(path);
    if (
      !existing ||
      typeof existing.content !== 'string' ||
      !existing.content.trim()
    ) {
      return null;
    }
    return {
      definition: JSON.parse(existing.content) as WorkflowDefinition,
      revision: existing.revision,
    };
  } catch {
    return null;
  }
}

export function serializeStudioDefinition(
  definition: StudioWorkflowDefinition
): string {
  return JSON.stringify(definition, (_key, value) =>
    typeof value === 'bigint' ? Number(value) : value
  );
}

export function formatReleaseVersion(
  version: bigint | number | null | undefined
): string {
  if (version == null) return '0.1';
  const numeric = typeof version === 'bigint' ? Number(version) : version;
  return (Math.max(1, numeric) / 10).toFixed(1);
}

export function createStarterWorkflow(
  defaultAgentId: string,
  t: WorkflowTranslateFn
): StudioWorkflowDefinition {
  const preset = getWorkflowPresetTemplates(t)[0].build(defaultAgentId);
  return {
    ...preset,
    name: t('studio.newWorkflowDefaultName'),
    orchestratorPreset: preset.orchestratorPreset ?? 'direct_reflex',
  };
}

export async function syncStudioTriggersToPulse(params: {
  published: WorkflowVersionView;
  studio: StudioWorkflowDefinition;
  savedRuleIds: Record<string, string>;
  sourceRuleId: string | null;
  projectId: string | null;
  pulseClient: ReturnType<typeof createPulseApi>;
}): Promise<{
  count: number;
  updatedRuleIds: Record<string, string>;
  firstRuleId: string | null;
}> {
  const {
    published,
    studio,
    savedRuleIds,
    sourceRuleId,
    projectId,
    pulseClient,
  } = params;
  const triggers = studio.steps.filter(
    (step): step is StudioTriggerStep => step.kind === 'trigger'
  );
  if (triggers.length === 0) {
    return { count: 0, updatedRuleIds: {}, firstRuleId: null };
  }
  const updatedRuleIds: Record<string, string> = {};
  for (let index = 0; index < triggers.length; index += 1) {
    const trigger = triggers[index]!;
    const existingRuleId =
      savedRuleIds[trigger.id] ?? (index === 0 ? sourceRuleId : null);
    const savedRule = await pulseClient.saveRule({
      id: existingRuleId ?? null,
      enabled: trigger.evalMode !== 'off',
      spec: buildWorkflowTriggerRuleSpec({
        studio: {
          ...studio,
          steps: [trigger, ...studio.steps.filter((s) => s.id !== trigger.id)],
        },
        workflowId: published.definitionId,
        pinnedVersion: Math.max(1, Number(published.version)),
        projectId,
        enabled: trigger.evalMode !== 'off',
      }),
    });
    updatedRuleIds[trigger.id] = savedRule.id;
  }
  return {
    count: triggers.length,
    updatedRuleIds,
    firstRuleId: updatedRuleIds[triggers[0]!.id] ?? null,
  };
}

export async function executePersistStudioWorkflow(params: {
  target: StudioWorkflowDefinition;
  isPublish: boolean;
  selectedDefinitionId: string | null;
  activeVersionDefinitionId?: string;
  sourceApi: ReturnType<typeof createWorkflowSourceApi>;
  sourcePathRef: { current: string | null };
  sourceRevisionRef: { current: string | null };
  workflowClient: ReturnType<typeof createWorkflowApi>;
  definitionsRef: { current: WorkflowDefinitionSummary[] };
  setSourcePath: (path: string) => void;
  focusViewedWorkflow: (
    path: string,
    name: string,
    definitionId: string | null
  ) => void;
  setActiveVersion: (v: WorkflowVersionView) => void;
  setSelectedDefinitionId: (id: string) => void;
  setSavedDefinition: (def: StudioWorkflowDefinition) => void;
  setDefinitions: (list: WorkflowDefinitionSummary[]) => void;
  setStatusMessage: (msg: string) => void;
  setErrorMessage: (msg: string | null) => void;
  setSaving: (v: boolean) => void;
  setPublishing: (v: boolean) => void;
  syncTriggersToPulse: (
    published: WorkflowVersionView,
    studio: StudioWorkflowDefinition
  ) => Promise<number>;
  t: TFunction;
}): Promise<WorkflowVersionView | null> {
  const {
    target,
    isPublish,
    selectedDefinitionId,
    activeVersionDefinitionId,
    sourceApi,
    sourcePathRef,
    sourceRevisionRef,
    workflowClient,
    definitionsRef,
    setSourcePath,
    focusViewedWorkflow,
    setActiveVersion,
    setSelectedDefinitionId,
    setSavedDefinition,
    setDefinitions,
    setStatusMessage,
    setErrorMessage,
    setSaving,
    setPublishing,
    syncTriggersToPulse,
    t,
  } = params;

  const issues = validateStudioWorkflowExhaustively(target, t);
  if (issues.length > 0) {
    const summary = t('studio.validationBlockedSave', {
      count: issues.length,
      first: issues[0].message,
    });
    setErrorMessage(summary);
    toast.error(summary);
    return null;
  }

  setErrorMessage(null);
  if (isPublish) {
    setPublishing(true);
  } else {
    setSaving(true);
  }

  try {
    const backendDefinition = toBackendWorkflowDefinition(target);
    const persistedPath = sourcePathForWorkflowName(target.name);
    try {
      const revision = await writeWorkflowSourceFile(
        sourceApi,
        persistedPath,
        backendDefinition,
        sourcePathRef.current === persistedPath
          ? sourceRevisionRef.current
          : null
      );
      setSourcePath(persistedPath);
      sourceRevisionRef.current = revision;
      focusViewedWorkflow(persistedPath, target.name, selectedDefinitionId);
    } catch {
      // Publishing still records the definition when the source file is unavailable.
    }
    await workflowClient.validate(backendDefinition);
    const published = await workflowClient.publish(
      backendDefinition,
      selectedDefinitionId ?? activeVersionDefinitionId ?? undefined,
      undefined,
      persistedPath
    );
    setActiveVersion(published);
    setSelectedDefinitionId(published.definitionId);
    setSavedDefinition(target);

    let syncedCount = 0;
    if (target.steps.some((step) => step.kind === 'trigger')) {
      syncedCount = await syncTriggersToPulse(published, target).catch(() => 0);
    }

    const nextList = await workflowClient
      .listDefinitions(100)
      .catch(() => null);
    if (nextList) {
      definitionsRef.current = nextList;
      setDefinitions(nextList);
    }

    const versionLabel = formatReleaseVersion(published.version);
    const savedLabel =
      syncedCount > 0
        ? t('studio.savedWithTriggers', {
            version: versionLabel,
            count: syncedCount,
          })
        : t('studio.savedVersionLabel', {
            version: versionLabel,
          });
    setStatusMessage(savedLabel);
    toast.success(savedLabel);
    return published;
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    setErrorMessage(message);
    toast.error(message);
    return null;
  } finally {
    setSaving(false);
    setPublishing(false);
  }
}

export async function executeWorkflowStepDebugTest(params: {
  stepId: string;
  definition: StudioWorkflowDefinition;
  projectId: string | null;
  defaultAgentId: string | null;
  selectedDefinitionId: string | null;
  t: TFunction;
}): Promise<WorkflowStepView | null> {
  const {
    stepId,
    definition,
    projectId,
    defaultAgentId,
    selectedDefinitionId,
    t,
  } = params;
  const target = definition.steps.find((item) => item.id === stepId);
  if (!target || (target.kind !== 'session' && target.kind !== 'agent')) {
    return null;
  }
  let resolvedProjectId = projectId?.trim() || '';
  if (!resolvedProjectId) {
    const projects = await projectsApi.getAll();
    resolvedProjectId = projects[0]?.id ?? '';
  }
  if (!resolvedProjectId) {
    toast.error(t('studio.needWorkspaceToTest'));
    return null;
  }
  const executor = (target.agentId || defaultAgentId || 'claude-code')
    .trim()
    .toUpperCase()
    .replace(/-/g, '_');
  const created = await sessionsApi.createProject({
    project_id: resolvedProjectId,
    workspace_id: null,
    executor,
    name: `${definition.name} · ${stepId}`.slice(0, 60),
    initial_prompt: target.prompt,
  });
  const now = new Date().toISOString();
  return {
    id: `test-${stepId}-${Date.now()}`,
    runId: `test-run-${selectedDefinitionId ?? 'draft'}`,
    stepId,
    attempt: 1n,
    status: 'running',
    conversationId: created.id,
    turnId: null,
    outputJson: null,
    outputSchemaDigest: null,
    candidateOutputJson: null,
    candidateSchemaDigest: null,
    awaitingAcceptance: false,
    awaitingInput: false,
    executionMode: 'debug',
    resolvedInputJson: null,
    resolvedInputDigest: null,
    executionEvidenceJson: null,
    workspaceId: created.workspace_id,
    waitingInteraction: false,
    repairCount: 0n,
    claimToken: null,
    claimDeadline: null,
    startedAt: now,
    completedAt: null,
    updatedAt: now,
  };
}

export interface WorkflowStudioDockHeaderProps {
  embedded: boolean;
  selectedDefinitionId: string | null;
  workflowSelectOptions: AstryxSelectOption[];
  definitions: WorkflowDefinitionSummary[];
  loadingCatalog: boolean;
  loadingWorkflow: boolean;
  statusMessage: string | null;
  dirty: boolean;
  errorMessage: string | null;
  onSelectDefinition: (match: WorkflowDefinitionSummary) => void;
  onOpenPulseDeck: () => void;
  onRefresh: () => void;
  t: TFunction;
}

export function WorkflowStudioDockHeader({
  embedded,
  selectedDefinitionId,
  workflowSelectOptions,
  definitions,
  loadingCatalog,
  loadingWorkflow,
  statusMessage,
  dirty,
  errorMessage,
  onSelectDefinition,
  onOpenPulseDeck,
  onRefresh,
  t,
}: WorkflowStudioDockHeaderProps) {
  return (
    <>
      {!embedded ? (
        <div className="flex h-10 shrink-0 items-center justify-between gap-2 border-b border-border bg-[var(--surface-panel)] px-3">
          <div className="flex min-w-0 items-center gap-2">
            <AstryxSelect
              ariaLabel={t('studio.selectWorkflow')}
              value={selectedDefinitionId ?? '__draft__'}
              options={workflowSelectOptions}
              disabled={loadingCatalog || loadingWorkflow}
              size="compact"
              className="w-[210px] max-w-[240px]"
              onChange={(nextId) => {
                if (nextId === '__draft__') return;
                const match = definitions.find((item) => item.id === nextId);
                if (match) {
                  onSelectDefinition(match);
                }
              }}
            />

            <Button
              type="button"
              size="sm"
              variant="outline"
              className="h-7 px-2.5 text-xs"
              data-testid="workflow-studio-open-pulse-deck"
              title={t('studio.openPulseDeckTooltip')}
              onClick={onOpenPulseDeck}
            >
              <Activity className="mr-1 size-3.5" />
              {t('studio.openPulseDeck')}
            </Button>

            <Button
              type="button"
              size="icon"
              variant="ghost"
              className="size-7"
              disabled={loadingCatalog || loadingWorkflow}
              onClick={onRefresh}
              title={t('studio.refreshCatalog')}
              aria-label={t('studio.refreshCatalog')}
            >
              <RefreshCw
                className={`size-3.5 ${loadingCatalog || loadingWorkflow ? 'animate-spin' : ''}`}
              />
            </Button>
          </div>

          <div className="flex shrink-0 items-center gap-2 text-[11px]">
            {loadingCatalog || loadingWorkflow ? (
              <span
                role="status"
                className="inline-flex items-center gap-1 text-muted-foreground"
              >
                <Loader2 className="size-3 animate-spin" />
                {t('studio.loadingWorkspace')}
              </span>
            ) : statusMessage && !dirty ? (
              <span
                data-testid="workflow-studio-save-status"
                className="inline-flex items-center gap-1 text-success tabular-nums"
              >
                <CheckCircle2 className="size-3.5" />
                {statusMessage}
              </span>
            ) : dirty ? (
              <span
                data-testid="workflow-studio-save-status"
                className="text-warning"
              >
                {t('studio.unsavedChanges')}
              </span>
            ) : null}
          </div>
        </div>
      ) : null}

      {errorMessage ? (
        <div
          role="alert"
          className="flex shrink-0 items-center justify-between gap-2 border-b border-destructive/30 bg-destructive/10 px-3 py-1.5 text-xs text-destructive"
        >
          <div className="flex min-w-0 items-center gap-1.5">
            <AlertTriangle className="size-3.5 shrink-0" />
            <span className="truncate">{errorMessage}</span>
          </div>
          <Button
            type="button"
            size="sm"
            variant="outline"
            className="h-6 px-2 text-[11px]"
            onClick={onRefresh}
          >
            {t('studio.retryLoad')}
          </Button>
        </div>
      ) : null}
    </>
  );
}
