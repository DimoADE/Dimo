import {
  cloneElement,
  isValidElement,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FocusEvent,
  type PointerEvent,
  type ReactNode,
} from 'react';
import { useTranslation } from 'react-i18next';
import type { ExecutorProfileId } from 'shared/types';
import { AgentIcon } from '@/components/agents/AgentIcon';
import { toast } from '@/components/ui/toast';
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from '@/components/ui/tooltip';
import { useOptionalProject } from '@/contexts/ProjectContext';
import type { KanbanProjectSessionRecord } from '@/hooks/useKanbanProjectSessions';
import { cn } from '@/lib/utils';
import { writeClipboardViaBridge } from '@/vscode/bridge';
import { getExecutorDisplayName, sessionListAgentKey } from './utils';

export type SessionCardHoverCopyKind =
  | 'name'
  | 'project'
  | 'workspace'
  | 'path';

export interface SessionCardHoverDetails {
  name: string;
  agentKey: string | null;
  agentName: string;
  model: string | null;
  projectName: string;
  workspaceLabel: string;
  path: string;
}

export function sessionCardHoverDetails(
  session: Pick<
    KanbanProjectSessionRecord,
    | 'fullName'
    | 'agentId'
    | 'executor'
    | 'model'
    | 'workspaceName'
    | 'branch'
    | 'workspace'
  >,
  name: string,
  project?: { name: string; root_path: string } | null
): SessionCardHoverDetails {
  const agentKey = sessionListAgentKey(session);
  return {
    name,
    agentKey,
    agentName: getExecutorDisplayName(agentKey),
    model: session.model?.trim() || null,
    projectName: project?.name?.trim() || '',
    workspaceLabel:
      session.workspaceName?.trim() || session.branch?.trim() || '',
    path:
      session.workspace.container_ref?.trim() ||
      session.workspace.agent_working_dir?.trim() ||
      project?.root_path?.trim() ||
      '',
  };
}

function copyToastKey(kind: SessionCardHoverCopyKind) {
  switch (kind) {
    case 'name':
      return 'hubListItem.copiedSessionName';
    case 'project':
      return 'hubListItem.copiedProject';
    case 'workspace':
      return 'hubListItem.copiedWorkspace';
    case 'path':
      return 'hubListItem.copiedPath';
  }
}

export function SessionCardHoverInfo({
  name,
  agentKey,
  agentName,
  model,
  projectName,
  workspaceLabel,
  path,
}: SessionCardHoverDetails) {
  const { t } = useTranslation('tasks');

  const copy = (value: string, kind: SessionCardHoverCopyKind) => {
    if (!value) return;
    void writeClipboardViaBridge(value);
    toast.success(t(copyToastKey(kind)));
  };

  return (
    <div
      className="session-card-hover-body"
      data-testid="session-card-hover-info"
    >
      <button
        type="button"
        className="session-card-hover-name"
        data-testid="session-card-hover-copy-name"
        onClick={() => copy(name, 'name')}
      >
        {name}
      </button>
      <div className="session-card-hover-agent">
        {agentKey ? (
          <AgentIcon
            agent={agentKey as ExecutorProfileId['executor']}
            className="h-3.5 w-3.5"
          />
        ) : null}
        <span>{agentName}</span>
      </div>
      {model ? <div className="session-card-hover-model">· {model}</div> : null}
      <div className="session-card-hover-meta">
        <HoverCopyField
          kind="project"
          label={t('hubListItem.sessionInfoProject')}
          value={projectName}
          onCopy={() => copy(projectName, 'project')}
        />
        <HoverCopyField
          kind="workspace"
          label={t('hubListItem.sessionInfoWorkspace')}
          value={workspaceLabel}
          onCopy={() => copy(workspaceLabel, 'workspace')}
        />
        <HoverCopyField
          kind="path"
          label={t('hubListItem.sessionInfoPath')}
          value={path}
          onCopy={() => copy(path, 'path')}
        />
      </div>
    </div>
  );
}

export const SESSION_CARD_HOVER_DELAY_MS = 1000;

type HoverTriggerChildProps = {
  onPointerEnter?: (event: PointerEvent<HTMLElement>) => void;
  onPointerLeave?: (event: PointerEvent<HTMLElement>) => void;
  onPointerDown?: (event: PointerEvent<HTMLElement>) => void;
  onFocus?: (event: FocusEvent<HTMLElement>) => void;
  onBlur?: (event: FocusEvent<HTMLElement>) => void;
};

function LazySessionCardHoverCard({
  children,
  details,
}: {
  children: ReactNode;
  details: SessionCardHoverDetails;
}) {
  const [open, setOpen] = useState(false);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  useEffect(() => clearTimer, [clearTimer]);

  const scheduleOpen = useCallback(() => {
    clearTimer();
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      setOpen(true);
    }, SESSION_CARD_HOVER_DELAY_MS);
  }, [clearTimer]);

  const handleOpenChange = useCallback(
    (nextOpen: boolean) => {
      if (!nextOpen) {
        clearTimer();
      }
      setOpen(nextOpen);
    },
    [clearTimer]
  );

  if (open) {
    return (
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <Tooltip
          open={open}
          onOpenChange={handleOpenChange}
          delayDuration={0}
        >
          <TooltipTrigger asChild>{children}</TooltipTrigger>
          <TooltipContent
            side="right"
            align="start"
            sideOffset={8}
            className="session-card-hover-info"
            onClick={(event) => event.stopPropagation()}
            onPointerDown={(event) => event.stopPropagation()}
          >
            <SessionCardHoverInfo {...details} />
          </TooltipContent>
        </Tooltip>
      </TooltipProvider>
    );
  }

  if (isValidElement<HoverTriggerChildProps>(children)) {
    const childProps = children.props;
    return cloneElement(children, {
      onPointerEnter: (event) => {
        childProps.onPointerEnter?.(event);
        if (event.pointerType !== 'touch') {
          scheduleOpen();
        }
      },
      onPointerLeave: (event) => {
        childProps.onPointerLeave?.(event);
        clearTimer();
      },
      onPointerDown: (event) => {
        childProps.onPointerDown?.(event);
        clearTimer();
      },
      onFocus: (event) => {
        childProps.onFocus?.(event);
        scheduleOpen();
      },
      onBlur: (event) => {
        childProps.onBlur?.(event);
        clearTimer();
      },
    });
  }

  return (
    <span
      onPointerEnter={(event) => {
        if (event.pointerType !== 'touch') {
          scheduleOpen();
        }
      }}
      onPointerLeave={clearTimer}
      onPointerDown={clearTimer}
      onFocus={scheduleOpen}
      onBlur={clearTimer}
    >
      {children}
    </span>
  );
}

export function SessionCardHoverCard({
  children,
  details,
  enabled = true,
}: {
  children: ReactNode;
  details: SessionCardHoverDetails;
  enabled?: boolean;
}) {
  if (!enabled) {
    return children;
  }

  return (
    <LazySessionCardHoverCard details={details}>
      {children}
    </LazySessionCardHoverCard>
  );
}

export function useSessionCardHoverDetails(
  session: KanbanProjectSessionRecord,
  name: string
): SessionCardHoverDetails {
  const project = useOptionalProject()?.project;
  const { agentId, executor, model, workspaceName, branch } = session;
  const containerRef = session.workspace.container_ref;
  const agentWorkingDir = session.workspace.agent_working_dir;
  const projectName = project?.name;
  const projectRootPath = project?.root_path;

  return useMemo(() => {
    const agentKey = sessionListAgentKey({ agentId, executor });
    return {
      name,
      agentKey,
      agentName: getExecutorDisplayName(agentKey),
      model: model?.trim() || null,
      projectName: projectName?.trim() || '',
      workspaceLabel: workspaceName?.trim() || branch?.trim() || '',
      path:
        containerRef?.trim() ||
        agentWorkingDir?.trim() ||
        projectRootPath?.trim() ||
        '',
    };
  }, [
    agentId,
    agentWorkingDir,
    branch,
    containerRef,
    executor,
    model,
    name,
    projectName,
    projectRootPath,
    workspaceName,
  ]);
}

function HoverCopyField({
  kind,
  label,
  value,
  onCopy,
}: {
  kind: Exclude<SessionCardHoverCopyKind, 'name'>;
  label: string;
  value: string;
  onCopy: () => void;
}) {
  return (
    <div className="session-card-hover-field">
      <div className="session-card-hover-label">{label}</div>
      <button
        type="button"
        className={cn('session-card-hover-value', !value && 'is-empty')}
        data-testid={`session-card-hover-copy-${kind}`}
        disabled={!value}
        onClick={onCopy}
      >
        {value || '—'}
      </button>
    </div>
  );
}
