import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import type { IDockviewPanelProps } from 'dockview-react';
import { MessageSquare } from 'lucide-react';
import { KanbanSessionConversationView } from '@/components/kanban/KanbanSessionConversationView';
import { sessionListAgentKey } from '@/components/kanban/session-hub/utils';
import { BranchInfoHeader } from '@/components/layout/BranchInfoHeader';
import { sessionListTitle } from '@/components/workspace-session-list/workspaceSessionListModel';
import { useOptionalKanbanSessionActions } from '@/contexts/KanbanSessionContext';
import { usePanelActionsContext } from '@/contexts/PanelActionsContext';
import { useOptionalProject } from '@/contexts/ProjectContext';
import {
  retainRightPanelHost,
  useRightPanelSlot,
} from '@/contexts/RightPanelSlotContext';
import { useOptionalWorktreeActions } from '@/contexts/WorktreeContext';
import { useKanbanProjectSessions } from '@/hooks/useKanbanProjectSessions';
import { sessionsApi } from '@/lib/api';
import { requestWorkspaceCreateSessionOverlay } from '@/lib/requestCreateSession';
import {
  SESSION_WORKSPACE_SWITCHED_DOM_EVENT,
  type SessionWorkspaceSwitchedPayload,
} from '@/lib/sessionQueryCache';
import { isWorkflowRunSession } from '@/lib/workflowRunSession';
import { useFileTreeStore } from '@/stores/useFileTreeStore';
import {
  DEFAULT_MAX_WARM_HIDDEN_PANELS,
  useDockviewPanelKeepAlive,
} from './workspaceTabKeepAlive';

export interface SessionTabPanelParams {
  sessionId?: string;
  workspaceId?: string;
  title?: string | null;
  agentId?: string | null;
}

function isPanelGroupActive(panelApi: IDockviewPanelProps['api']): boolean {
  return typeof panelApi.isGroupActive === 'boolean'
    ? panelApi.isGroupActive
    : true;
}

function isGloballyActiveSessionPanel(
  panelApi: IDockviewPanelProps['api']
): boolean {
  return Boolean(panelApi.isActive) && isPanelGroupActive(panelApi);
}

function useDockviewPanelGroupActive(
  panelApi: IDockviewPanelProps['api']
): boolean {
  const [isGroupActive, setIsGroupActive] = useState<boolean>(() =>
    isPanelGroupActive(panelApi)
  );

  useEffect(() => {
    const sync = () => {
      setIsGroupActive(isPanelGroupActive(panelApi));
    };
    sync();
    const activeGroupDisposable = panelApi.onDidActiveGroupChange?.((event) => {
      setIsGroupActive(event.isActive);
    });
    const groupChangeDisposable = panelApi.onDidGroupChange?.(() => {
      sync();
    });
    return () => {
      activeGroupDisposable?.dispose();
      groupChangeDisposable?.dispose();
    };
  }, [panelApi]);

  return isGroupActive;
}

interface SyncedSessionTabMeta {
  workspaceId: string | null;
  taskId: string | null;
  isKeepAlivePinned: boolean;
}

const EMPTY_SYNCED_SESSION_TAB_META: SyncedSessionTabMeta = {
  workspaceId: null,
  taskId: null,
  isKeepAlivePinned: false,
};

function SessionTabProjectSync({
  projectId,
  sessionId,
  switchedWorkspaceId,
  fallbackWorkspaceId,
  panelApi,
  onMetaChange,
}: {
  projectId: string | undefined;
  sessionId: string;
  switchedWorkspaceId: string | null;
  fallbackWorkspaceId: string;
  panelApi: IDockviewPanelProps['api'];
  onMetaChange: (meta: SyncedSessionTabMeta) => void;
}) {
  const { sessions, sessionsResolved } = useKanbanProjectSessions(projectId);
  const matchingSession = useMemo(
    () => sessions.find((item) => item.id === sessionId) ?? null,
    [sessionId, sessions]
  );
  const matchedWorkspaceId = matchingSession?.workspace?.id ?? null;
  const matchedTaskId = matchingSession?.taskId ?? null;
  const isKeepAlivePinned = Boolean(
    matchingSession?.isRunning ||
      matchingSession?.status === 'inprogress' ||
      matchingSession?.status === 'inreview' ||
      matchingSession?.pinnedAt
  );
  const effectiveWorkspaceId =
    switchedWorkspaceId ?? matchedWorkspaceId ?? fallbackWorkspaceId;

  useLayoutEffect(() => {
    onMetaChange({
      workspaceId: matchedWorkspaceId,
      taskId: matchedTaskId,
      isKeepAlivePinned,
    });
  }, [
    isKeepAlivePinned,
    matchedTaskId,
    matchedWorkspaceId,
    onMetaChange,
    sessionId,
  ]);

  useEffect(() => {
    if (isWorkflowRunSession(matchingSession)) {
      panelApi.close();
      return;
    }
    if (matchingSession) {
      return;
    }
    if (sessionsResolved === false) {
      return;
    }
    let cancelled = false;
    void sessionsApi
      .getById(sessionId)
      .then((session) => {
        if (!cancelled && isWorkflowRunSession(session)) {
          panelApi.close();
        }
      })
      .catch(() => {
        // Keep the tab if the session lookup fails; conversation view handles errors.
      });
    return () => {
      cancelled = true;
    };
  }, [matchingSession, panelApi, sessionId, sessionsResolved]);

  useEffect(() => {
    if (!matchingSession) return;
    const nextTitle = sessionListTitle(matchingSession);
    if (nextTitle && panelApi.title !== nextTitle) {
      panelApi.setTitle(nextTitle);
    }
    const nextAgentId = sessionListAgentKey(matchingSession);
    const currentParams =
      (panelApi.getParameters?.() as SessionTabPanelParams | undefined) ?? {};
    const agentChanged = Boolean(
      nextAgentId && currentParams.agentId !== nextAgentId
    );
    const workspaceChanged = currentParams.workspaceId !== effectiveWorkspaceId;
    if (agentChanged || workspaceChanged) {
      panelApi.updateParameters({
        ...currentParams,
        sessionId,
        workspaceId: effectiveWorkspaceId,
        ...(nextAgentId ? { agentId: nextAgentId } : {}),
      });
    }
  }, [effectiveWorkspaceId, matchingSession, panelApi, sessionId]);

  return null;
}

function WorkspaceSessionTabContent({
  sessionId,
  workspaceId,
  panelApi,
}: {
  sessionId: string;
  workspaceId: string;
  panelApi: IDockviewPanelProps['api'];
}) {
  const projectContext = useOptionalProject();
  const projectId = projectContext?.projectId;
  const isGitProject = Boolean(projectContext?.project?.is_git);
  const kanbanSession = useOptionalKanbanSessionActions();
  const worktreeActions = useOptionalWorktreeActions();
  const { openSessionTab } = usePanelActionsContext();
  const [syncedMeta, setSyncedMeta] = useState<SyncedSessionTabMeta>(
    EMPTY_SYNCED_SESSION_TAB_META
  );
  const [switchedWorkspace, setSwitchedWorkspace] = useState<{
    workspaceId: string;
    taskId?: string | null;
  } | null>(null);

  const handleSyncedMetaChange = useCallback((next: SyncedSessionTabMeta) => {
    setSyncedMeta((current) =>
      current.workspaceId === next.workspaceId &&
      current.taskId === next.taskId &&
      current.isKeepAlivePinned === next.isKeepAlivePinned
        ? current
        : next
    );
  }, []);

  const prevSessionIdRef = useRef(sessionId);
  useEffect(() => {
    if (prevSessionIdRef.current === sessionId) return;
    prevSessionIdRef.current = sessionId;
    setSwitchedWorkspace(null);
    setSyncedMeta(EMPTY_SYNCED_SESSION_TAB_META);
  }, [sessionId]);

  useEffect(() => {
    if (
      switchedWorkspace &&
      syncedMeta.workspaceId === switchedWorkspace.workspaceId
    ) {
      setSwitchedWorkspace(null);
    }
  }, [switchedWorkspace, syncedMeta.workspaceId]);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const handleWorkspaceSwitched = (event: Event) => {
      const detail = (event as CustomEvent<SessionWorkspaceSwitchedPayload>)
        .detail;
      if (!detail || detail.session_id !== sessionId) return;
      const nextWorkspaceId = detail.to_workspace_id?.trim();
      if (!nextWorkspaceId) return;

      setSwitchedWorkspace({
        workspaceId: nextWorkspaceId,
        taskId: detail.task_id ?? null,
      });

      const currentParams =
        (panelApi.getParameters?.() as SessionTabPanelParams | undefined) ?? {};
      if (currentParams.workspaceId !== nextWorkspaceId) {
        panelApi.updateParameters({
          ...currentParams,
          sessionId,
          workspaceId: nextWorkspaceId,
        });
      }

      if (
        isGloballyActiveSessionPanel(panelApi) &&
        detail.working_dir?.trim()
      ) {
        const nextRoot = detail.working_dir.trim();
        const fileTreeState = useFileTreeStore.getState();
        if (fileTreeState.rootPath !== nextRoot) {
          fileTreeState.setRootPath(nextRoot);
          fileTreeState.setSelectedFilePath(null);
          fileTreeState.setDiffFilePath(null);
        }
      }
    };

    window.addEventListener(
      SESSION_WORKSPACE_SWITCHED_DOM_EVENT,
      handleWorkspaceSwitched
    );
    return () => {
      window.removeEventListener(
        SESSION_WORKSPACE_SWITCHED_DOM_EVENT,
        handleWorkspaceSwitched
      );
    };
  }, [panelApi, sessionId]);

  const effectiveWorkspaceId =
    switchedWorkspace?.workspaceId ?? syncedMeta.workspaceId ?? workspaceId;
  const effectiveTaskId = switchedWorkspace?.taskId ?? syncedMeta.taskId;
  const worktreeActionsRef = useRef(worktreeActions);
  worktreeActionsRef.current = worktreeActions;
  const { isVisible, shouldKeepMounted } = useDockviewPanelKeepAlive(panelApi, {
    scope: `session-tab:${projectId ?? 'global'}`,
    maxWarmHidden: DEFAULT_MAX_WARM_HIDDEN_PANELS,
    pinned: syncedMeta.isKeepAlivePinned,
  });
  const isGroupActive = useDockviewPanelGroupActive(panelApi);
  const [hasFocusWithin, setHasFocusWithin] = useState(false);

  useEffect(() => {
    if (!isVisible) {
      setHasFocusWithin(false);
    }
  }, [isVisible]);

  useEffect(() => {
    const syncActiveSession = () => {
      kanbanSession?.replaceRightSession({
        sessionId,
        workspaceId: effectiveWorkspaceId,
      });
      const currentWorktree = worktreeActionsRef.current;
      if (
        currentWorktree &&
        currentWorktree.getActiveWorktreeId() !== effectiveWorkspaceId
      ) {
        currentWorktree.setActiveWorktree(
          effectiveWorkspaceId,
          effectiveTaskId
        );
      }
    };

    const syncIfGloballyActive = () => {
      if (isGloballyActiveSessionPanel(panelApi)) {
        syncActiveSession();
      }
    };

    syncIfGloballyActive();

    const activeDisposable = panelApi.onDidActiveChange?.((event) => {
      if (event.isActive && isPanelGroupActive(panelApi)) {
        syncActiveSession();
      }
    });
    const activeGroupDisposable = panelApi.onDidActiveGroupChange?.((event) => {
      if (event.isActive && panelApi.isActive) {
        syncActiveSession();
      }
    });
    const groupChangeDisposable = panelApi.onDidGroupChange?.(() => {
      syncIfGloballyActive();
    });
    return () => {
      activeDisposable?.dispose();
      activeGroupDisposable?.dispose();
      groupChangeDisposable?.dispose();
    };
  }, [
    effectiveTaskId,
    effectiveWorkspaceId,
    kanbanSession,
    panelApi,
    sessionId,
  ]);

  const handleSessionCreated = useCallback(
    (next: { sessionId: string; workspaceId: string }) => {
      openSessionTab({
        sessionId: next.sessionId,
        workspaceId: next.workspaceId,
        targetGroupId: panelApi.group?.id ?? null,
      });
    },
    [openSessionTab, panelApi.group?.id]
  );

  const handleSessionSelected = useCallback(
    (next: { sessionId: string; workspaceId: string }) => {
      openSessionTab({
        sessionId: next.sessionId,
        workspaceId: next.workspaceId,
        targetGroupId: panelApi.group?.id ?? null,
      });
    },
    [openSessionTab, panelApi.group?.id]
  );

  const handleCreateSessionRequested = useCallback(() => {
    requestWorkspaceCreateSessionOverlay(panelApi.group?.id ?? null);
  }, [panelApi.group?.id]);

  return (
    <div
      className="workspace-right-panel relative h-full w-full min-w-0 flex flex-col overflow-hidden"
      data-panel="ai-chat"
      data-session-id={sessionId}
      onFocusCapture={() => setHasFocusWithin(true)}
      onBlurCapture={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
          setHasFocusWithin(false);
        }
      }}
    >
      <SessionTabProjectSync
        projectId={projectId}
        sessionId={sessionId}
        switchedWorkspaceId={switchedWorkspace?.workspaceId ?? null}
        fallbackWorkspaceId={workspaceId}
        panelApi={panelApi}
        onMetaChange={handleSyncedMetaChange}
      />
      {isGitProject && isVisible ? (
        <BranchInfoHeader workspaceId={effectiveWorkspaceId} />
      ) : null}
      <div className="right-panel-conversation-region relative flex-1 min-h-0 overflow-hidden">
        {shouldKeepMounted ? (
          <KanbanSessionConversationView
            workspaceId={effectiveWorkspaceId}
            sessionId={sessionId}
            embedded
            interactive
            markViewed={isVisible && (isGroupActive || hasFocusWithin)}
            showSessionSelector={false}
            onSessionCreated={handleSessionCreated}
            onSessionSelected={handleSessionSelected}
            onCreateSessionRequested={handleCreateSessionRequested}
            className="h-full"
            imagePreviewPresentation="workspace-tab"
            conversationWidthMode="workspace"
          />
        ) : (
          <div className="h-full w-full" data-testid="hibernated-session-tab" />
        )}
      </div>
    </div>
  );
}

/**
 * DockviewAIChatPanel - dockview host for the session (C zone) on the
 * workspace page.
 *
 * When bound to a specific `sessionId` and `workspaceId` via panel parameters,
 * renders that session's conversation tab directly so multiple session tabs can
 * live in Zone C (or be split/dragged across A/B/C). Otherwise, hosts the
 * shared `RightPanelSlotContext` element for new-session creation and fallback
 * state.
 */
function DockviewAIChatPanel(
  props: IDockviewPanelProps<SessionTabPanelParams>
) {
  const { host, placement } = useRightPanelSlot();
  const containerRef = useRef<HTMLDivElement>(null);
  const boundSessionId = props.params?.sessionId;
  const boundWorkspaceId = props.params?.workspaceId;

  useLayoutEffect(() => {
    if (boundSessionId && boundWorkspaceId) return;
    if (!host || placement !== 'workspace') return;

    const container = containerRef.current;
    if (!container) return;

    container.appendChild(host);
    const releaseHost = retainRightPanelHost(host);
    return () => {
      releaseHost();
      if (host.parentElement === container) {
        container.removeChild(host);
      }
    };
  }, [boundSessionId, boundWorkspaceId, host, placement]);

  if (boundSessionId && boundWorkspaceId) {
    return (
      <WorkspaceSessionTabContent
        sessionId={boundSessionId}
        workspaceId={boundWorkspaceId}
        panelApi={props.api}
      />
    );
  }

  if (!host) {
    return (
      <div className="h-full w-full overflow-auto p-4" data-panel="ai-chat">
        <div className="flex flex-col items-center justify-center h-full text-muted-foreground text-sm gap-3">
          <MessageSquare className="h-8 w-8 opacity-40" />
          <div className="text-center space-y-1">
            <p className="font-medium">AI Chat</p>
            <p className="text-xs">
              AI Chat is available in the fixed right panel
            </p>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div
      ref={containerRef}
      className="workspace-right-panel relative h-full w-full min-w-0 overflow-hidden"
      data-panel="ai-chat"
    />
  );
}

export default DockviewAIChatPanel;
