import {
  createContext,
  memo,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type Context,
  type CSSProperties,
  type ReactNode,
} from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { useSearchParams } from 'react-router-dom';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { ChevronDown, Loader2 } from 'lucide-react';
import type { Session, Workspace } from 'shared/types';
import type { WorkspaceWithSession } from '@/types/attempt';
import { createWorkspaceWithSession } from '@/types/attempt';
import VirtualizedList, {
  type VirtualizedListRef,
} from '@/components/logs/VirtualizedList';
import {
  PluginConversationModeSwitcher,
  PluginConversationModeTakeover,
  useActivePluginConversationMode,
} from '@/components/plugins/PluginConversationModeHost';
import { TaskFollowUpSection } from '@/components/tasks/TaskFollowUpSection';
import { ActiveExecutorProfileProvider } from '@/contexts/ActiveExecutorProfileContext';
import { EntriesProvider } from '@/contexts/EntriesContext';
import { ConversationStatusProvider } from '@/contexts/ConversationStatusContext';
import { ExecutionProcessesProvider } from '@/contexts/ExecutionProcessesContext';
import { RetryUiProvider } from '@/contexts/RetryUiContext';
import { RightPanelNewSessionPrompt } from '@/components/layout/RightPanelNewSessionPrompt';
import {
  ImagePreviewPresentationProvider,
  type ImagePreviewPresentation,
} from '@/contexts/ImagePreviewPresentationContext';
import { AttachmentPreviewProvider } from '@/components/NormalizedConversation/attachments/AttachmentPreviewOverlay';
import { ConversationErrorBoundary } from '@/components/NormalizedConversation/ConversationErrorBoundary';
import { useDocumentForegroundActive } from '@/hooks/useDocumentForegroundActive';
import { useFloatingComposerInset } from '@/hooks/useFloatingComposerInset';
import {
  resolveActiveSession,
  useWorkspaceSessions,
  type UseWorkspaceSessionsResult,
  type WorkspaceSessionSummary,
} from '@/hooks/useWorkspaceSessions';
import { useOptionalAgentWorkbenchStore } from '@/features/agents/useAgentWorkbench';
import type { AgentWorkbenchStore } from '@/features/agents/store';
import { attemptsApi, sessionsApi } from '@/lib/api';
import { buildSessionConversationKey } from '@/lib/conversationKeys';
import {
  findCachedSessionReviewState,
  isSessionReviewReady,
  markReviewSessionViewed,
} from '@/lib/sessionQueryCache';
import { getKanbanSessionDetailQueryState } from './kanbanSessionConversationQuery';
import { conversationApi } from '@/features/conversation/conversationApi';
import {
  CONVERSATION_PORTAL_REATTACHED_EVENT,
  type ConversationPortalReattachedDetail,
} from '@/lib/conversationScroll';

type SessionRecord = Session & {
  task_id?: string | null;
};

interface KanbanSessionConversationViewProps {
  workspaceId: string;
  sessionId?: string;
  interactive?: boolean;
  showSessionSelector?: boolean;
  onSessionCreated?: (session: {
    sessionId: string;
    workspaceId: string;
  }) => void;
  onSessionSelected?: (session: {
    sessionId: string;
    workspaceId: string;
  }) => void;
  onCreateSessionRequested?: () => void;
  className?: string;
  imagePreviewPresentation?: ImagePreviewPresentation;
  conversationWidthMode?: 'bounded' | 'workspace';
  /** When false, opening the conversation does not count as viewing. */
  markViewed?: boolean;
  /** Render in place. A shared placement slot would leave this pane. */
  embedded?: boolean;
}

interface ConversationSurfaceSessionState {
  listSession: WorkspaceSessionSummary | undefined;
  hasSessions: boolean;
  selectedSession: WorkspaceSessionSummary | undefined;
  selectedSessionId: string | undefined;
  selectSession: UseWorkspaceSessionsResult['selectSession'];
  isLoading: boolean;
  isNewSessionMode: boolean;
}

interface KanbanSessionConversationSurfaceProps
  extends KanbanSessionConversationViewProps {
  sessionState: ConversationSurfaceSessionState;
}

export const MAX_INACTIVE_HIDDEN_PORTALS = 8;
const MAX_SAVED_SCROLL_KEYS = 64;

type ConversationPlacementRecord = {
  key: string;
  container: HTMLDivElement;
  props: KanbanSessionConversationSurfaceProps;
  slotProps: Map<string, KanbanSessionConversationSurfaceProps>;
  slots: Map<string, HTMLElement>;
  activeSlotId: string | null;
  savedScrollTops: WeakMap<HTMLElement, number>;
  portalMounted: boolean;
  lastActiveAt: number;
};

const CONVERSATION_LOGS_SELECTOR = '[data-panel="conversation-logs"]';

function captureContainerScrollPositions(
  container: HTMLElement,
  savedScrollTops: WeakMap<HTMLElement, number>
): number | undefined {
  let primaryScrollTop: number | undefined;
  const scrollers = container.querySelectorAll<HTMLElement>(
    CONVERSATION_LOGS_SELECTOR
  );
  for (const scroller of scrollers) {
    if (
      scroller.isConnected &&
      scroller.clientHeight > 0 &&
      scroller.scrollTop > 0
    ) {
      savedScrollTops.set(scroller, scroller.scrollTop);
      if (primaryScrollTop === undefined) {
        primaryScrollTop = scroller.scrollTop;
      }
    }
  }
  return primaryScrollTop;
}

function recordSavedScrollTopForKey(
  savedScrollTopByKey: Map<string, number>,
  key: string,
  scrollTop: number | undefined
): void {
  if (typeof scrollTop !== 'number' || scrollTop <= 0) {
    return;
  }
  savedScrollTopByKey.delete(key);
  savedScrollTopByKey.set(key, scrollTop);
  while (savedScrollTopByKey.size > MAX_SAVED_SCROLL_KEYS) {
    const oldestKey = savedScrollTopByKey.keys().next().value;
    if (oldestKey === undefined) {
      break;
    }
    savedScrollTopByKey.delete(oldestKey);
  }
}

function restoreContainerScrollPositions(
  container: HTMLElement,
  savedScrollTops: WeakMap<HTMLElement, number>,
  fallbackScrollTop?: number
): void {
  const scrollers = container.querySelectorAll<HTMLElement>(
    CONVERSATION_LOGS_SELECTOR
  );
  for (const scroller of scrollers) {
    const savedScrollTop = savedScrollTops.get(scroller) ?? fallbackScrollTop;
    const event = new CustomEvent<ConversationPortalReattachedDetail>(
      CONVERSATION_PORTAL_REATTACHED_EVENT,
      {
        cancelable: true,
        detail: { savedScrollTop },
      }
    );
    const handled = !scroller.dispatchEvent(event);
    if (
      !handled &&
      typeof savedScrollTop === 'number' &&
      savedScrollTop > 1 &&
      scroller.scrollTop <= 1
    ) {
      const maxScroll = Math.max(
        0,
        scroller.scrollHeight - scroller.clientHeight
      );
      scroller.scrollTop =
        maxScroll > 0 ? Math.min(savedScrollTop, maxScroll) : savedScrollTop;
    }
  }
}

function captureAndRecordScroll(
  record: ConversationPlacementRecord,
  savedScrollTopByKey: Map<string, number>
): void {
  const captured = captureContainerScrollPositions(
    record.container,
    record.savedScrollTops
  );
  recordSavedScrollTopForKey(savedScrollTopByKey, record.key, captured);
}

function attachPlacementContainer(
  record: ConversationPlacementRecord,
  target: HTMLElement,
  savedScrollTopByKey: Map<string, number>
): boolean {
  if (record.container.parentElement === target) {
    return false;
  }
  if (record.container.parentElement) {
    captureAndRecordScroll(record, savedScrollTopByKey);
  }
  target.appendChild(record.container);
  restoreContainerScrollPositions(
    record.container,
    record.savedScrollTops,
    savedScrollTopByKey.get(record.key)
  );
  return true;
}

type ConversationPlacementContextValue = {
  mountSlot: (
    key: string,
    slotId: string,
    target: HTMLElement,
    props: KanbanSessionConversationSurfaceProps
  ) => () => void;
  claimVisibleSlot: (key: string, slotId: string, target: HTMLElement) => void;
  updateSlotProps: (
    key: string,
    slotId: string,
    props: KanbanSessionConversationSurfaceProps
  ) => void;
};

function areSessionSummariesEqual(
  left: WorkspaceSessionSummary | undefined,
  right: WorkspaceSessionSummary | undefined
): boolean {
  if (left === right) {
    return true;
  }
  if (!left || !right) {
    return false;
  }
  return (
    left.id === right.id &&
    left.workspace_id === right.workspace_id &&
    left.task_id === right.task_id &&
    left.taskId === right.taskId &&
    left.name === right.name &&
    left.displayName === right.displayName &&
    left.status === right.status &&
    left.executor === right.executor &&
    left.agent_id === right.agent_id &&
    left.agentId === right.agentId &&
    left.provider_instance_id === right.provider_instance_id &&
    left.external_session_id === right.external_session_id &&
    left.model === right.model &&
    left.updated_at === right.updated_at &&
    left.isRunning === right.isRunning &&
    (left.queueStatus === right.queueStatus ||
      (left.queueStatus?.status === right.queueStatus?.status &&
        (left.queueStatus?.status !== 'queued' ||
          (right.queueStatus?.status === 'queued' &&
            left.queueStatus.messages.length ===
              right.queueStatus.messages.length))))
  );
}

function areConversationSessionsEqual(
  left: ConversationSurfaceSessionState,
  right: ConversationSurfaceSessionState,
  ignoreSelection: boolean
): boolean {
  if (left === right) {
    return true;
  }
  if (
    !areSessionSummariesEqual(left.listSession, right.listSession) ||
    left.hasSessions !== right.hasSessions ||
    left.selectSession !== right.selectSession ||
    left.isLoading !== right.isLoading ||
    left.isNewSessionMode !== right.isNewSessionMode
  ) {
    return false;
  }
  if (ignoreSelection) {
    return true;
  }
  return (
    left.selectedSessionId === right.selectedSessionId &&
    areSessionSummariesEqual(left.selectedSession, right.selectedSession)
  );
}

function areConversationSurfacePropsEqual(
  left: KanbanSessionConversationSurfaceProps,
  right: KanbanSessionConversationSurfaceProps
): boolean {
  if (left === right) {
    return true;
  }
  const ignoreSelection =
    !left.showSessionSelector &&
    Boolean(left.sessionId) &&
    !right.showSessionSelector &&
    Boolean(right.sessionId);
  return (
    left.workspaceId === right.workspaceId &&
    left.sessionId === right.sessionId &&
    left.interactive === right.interactive &&
    left.showSessionSelector === right.showSessionSelector &&
    left.onSessionCreated === right.onSessionCreated &&
    left.onSessionSelected === right.onSessionSelected &&
    left.onCreateSessionRequested === right.onCreateSessionRequested &&
    left.className === right.className &&
    left.imagePreviewPresentation === right.imagePreviewPresentation &&
    left.conversationWidthMode === right.conversationWidthMode &&
    left.markViewed === right.markViewed &&
    left.embedded === right.embedded &&
    areConversationSessionsEqual(
      left.sessionState,
      right.sessionState,
      ignoreSelection
    )
  );
}

const GLOBAL_CONVERSATION_PLACEMENT_CONTEXT_KEY =
  '__DIMO_CONVERSATION_PLACEMENT_CONTEXT__' as const;
const globalConversationPlacementScope = globalThis as typeof globalThis & {
  [GLOBAL_CONVERSATION_PLACEMENT_CONTEXT_KEY]?: Context<ConversationPlacementContextValue | null>;
};

const ConversationPlacementContext: Context<ConversationPlacementContextValue | null> =
  globalConversationPlacementScope[GLOBAL_CONVERSATION_PLACEMENT_CONTEXT_KEY] ??
  (globalConversationPlacementScope[GLOBAL_CONVERSATION_PLACEMENT_CONTEXT_KEY] =
    createContext<ConversationPlacementContextValue | null>(null));

function buildPlacementKey(workspaceId: string, sessionId?: string) {
  return `${workspaceId}:${sessionId ?? 'no-session'}`;
}

function createPlacementContainer() {
  const container = document.createElement('div');
  container.className = 'h-full min-h-0';
  return container;
}

export function isConversationSlotVisible(target: HTMLElement): boolean {
  if (!target.isConnected) {
    return false;
  }
  const view = target.ownerDocument?.defaultView;
  let current: HTMLElement | null = target;
  while (current) {
    if (
      current.hidden ||
      current.hasAttribute('inert') ||
      current.getAttribute('aria-hidden') === 'true' ||
      current.style.display === 'none' ||
      current.style.visibility === 'hidden' ||
      current.style.visibility === 'collapse'
    ) {
      return false;
    }
    if (view && typeof view.getComputedStyle === 'function') {
      const computed = view.getComputedStyle(current);
      if (
        computed.display === 'none' ||
        computed.visibility === 'hidden' ||
        computed.visibility === 'collapse' ||
        computed.contentVisibility === 'hidden'
      ) {
        return false;
      }
    }
    current = current.parentElement;
  }
  return true;
}

export function shouldActivateConversationSlot({
  activeSlotId,
  slotId,
  isNewSlot,
  target,
  activeTarget,
}: {
  activeSlotId: string | null;
  slotId: string;
  isNewSlot: boolean;
  target: HTMLElement;
  activeTarget?: HTMLElement | null;
}): boolean {
  if (activeSlotId === slotId) {
    return true;
  }
  // A new placement record has no active slot yet. Attach immediately so the
  // conversation is not left in a detached container — switching the execution
  // area to a newly created session creates a fresh key, and a visibility
  // check here can fail while the create overlay is still covering the slot.
  if (!activeSlotId) {
    return true;
  }
  if (!isConversationSlotVisible(target)) {
    return false;
  }
  if (activeTarget && !isConversationSlotVisible(activeTarget)) {
    return true;
  }
  return isNewSlot;
}

function nextConversationSlot(
  slots: Map<string, HTMLElement>
): [string, HTMLElement] | undefined {
  const entries = Array.from(slots.entries());
  const visible = [...entries]
    .reverse()
    .find(([, element]) => isConversationSlotVisible(element));
  return visible ?? entries[entries.length - 1];
}

function getPlacementSessionId(
  sessionId: string | undefined,
  interactive: boolean,
  sessionState: UseWorkspaceSessionsResult
) {
  if (sessionId) {
    return sessionId;
  }

  if (!interactive || sessionState.isNewSessionMode) {
    return undefined;
  }

  return sessionState.selectedSessionId;
}

function isPlacementRecordVisible(
  record: ConversationPlacementRecord
): boolean {
  for (const target of record.slots.values()) {
    if (isConversationSlotVisible(target)) {
      return true;
    }
  }
  return false;
}

function isPlacementRecordRunning(
  record: ConversationPlacementRecord,
  workbenchStore: AgentWorkbenchStore | null
): boolean {
  if (record.props.sessionState.listSession?.isRunning) {
    return true;
  }
  if (
    !record.props.sessionId &&
    record.props.sessionState.selectedSession?.isRunning
  ) {
    return true;
  }
  const resolvedSessionId =
    record.props.sessionId ?? record.props.sessionState.selectedSessionId;
  if (resolvedSessionId && workbenchStore) {
    return Boolean(
      workbenchStore.getSessionState(resolvedSessionId).session
        ?.active_prompt_id
    );
  }
  return false;
}

export function KanbanSessionConversationPlacementProvider({
  children,
}: {
  children: ReactNode;
}) {
  const workbenchStore = useOptionalAgentWorkbenchStore();
  const workbenchStoreRef = useRef(workbenchStore);
  workbenchStoreRef.current = workbenchStore;
  const recordsRef = useRef(new Map<string, ConversationPlacementRecord>());
  const removalTimersRef = useRef(
    new Map<string, ReturnType<typeof setTimeout>>()
  );
  const savedScrollTopByKeyRef = useRef(new Map<string, number>());
  const pendingScrollRestoreKeysRef = useRef(new Set<string>());
  const lruClockRef = useRef(0);
  const [version, setVersion] = useState(0);

  const bumpVersion = useCallback(() => {
    setVersion((current) => current + 1);
  }, []);

  const evictExcessInactivePortals = useCallback(
    (protectedKey?: string): boolean => {
      if (recordsRef.current.size <= MAX_INACTIVE_HIDDEN_PORTALS) {
        return false;
      }
      let totalInactiveHidden = 0;
      const evictable: ConversationPlacementRecord[] = [];
      for (const record of recordsRef.current.values()) {
        if (
          !record.portalMounted ||
          isPlacementRecordVisible(record) ||
          isPlacementRecordRunning(record, workbenchStoreRef.current)
        ) {
          continue;
        }
        totalInactiveHidden += 1;
        if (record.key !== protectedKey) {
          evictable.push(record);
        }
      }
      const excessCount = Math.min(
        evictable.length,
        totalInactiveHidden - MAX_INACTIVE_HIDDEN_PORTALS
      );
      if (excessCount <= 0) {
        return false;
      }
      evictable.sort((left, right) => left.lastActiveAt - right.lastActiveAt);
      for (let index = 0; index < excessCount; index += 1) {
        const candidate = evictable[index];
        captureAndRecordScroll(candidate, savedScrollTopByKeyRef.current);
        candidate.container.remove();
        candidate.portalMounted = false;
        pendingScrollRestoreKeysRef.current.delete(candidate.key);
        if (candidate.slots.size === 0) {
          const timer = removalTimersRef.current.get(candidate.key);
          if (timer) {
            clearTimeout(timer);
            removalTimersRef.current.delete(candidate.key);
          }
          recordsRef.current.delete(candidate.key);
        }
      }
      return true;
    },
    []
  );

  const mountSlot = useCallback<ConversationPlacementContextValue['mountSlot']>(
    (key, slotId, target, props) => {
      const removalTimer = removalTimersRef.current.get(key);
      if (removalTimer) {
        clearTimeout(removalTimer);
        removalTimersRef.current.delete(key);
      }

      const slotVisible = isConversationSlotVisible(target);
      let record = recordsRef.current.get(key);
      const recordCreated = !record;
      let portalResurrected = false;
      if (!record) {
        lruClockRef.current += 1;
        record = {
          key,
          container: createPlacementContainer(),
          props,
          slotProps: new Map(),
          slots: new Map(),
          activeSlotId: null,
          savedScrollTops: new WeakMap(),
          portalMounted: true,
          lastActiveAt: lruClockRef.current,
        };
        recordsRef.current.set(key, record);
        if (savedScrollTopByKeyRef.current.has(key)) {
          pendingScrollRestoreKeysRef.current.add(key);
        }
      }

      const isNewSlot = !record.slots.has(slotId);
      const slotTargetChanged = record.slots.get(slotId) !== target;
      const prevActiveSlotId = record.activeSlotId;
      record.slotProps.set(slotId, props);
      record.slots.set(slotId, target);

      if (!record.portalMounted && slotVisible) {
        record.portalMounted = true;
        portalResurrected = true;
        lruClockRef.current += 1;
        record.lastActiveAt = lruClockRef.current;
        if (savedScrollTopByKeyRef.current.has(key)) {
          pendingScrollRestoreKeysRef.current.add(key);
        }
      }

      // Visible new views (canvas window, workspace execution) take the
      // portal. Hidden/detached remounts — the canvas-hidden execution slot
      // after a workspace → canvas switch — must not steal it back.
      if (
        shouldActivateConversationSlot({
          activeSlotId: record.activeSlotId,
          slotId,
          isNewSlot,
          target,
          activeTarget: record.activeSlotId
            ? record.slots.get(record.activeSlotId)
            : null,
        })
      ) {
        record.activeSlotId = slotId;
        if (slotVisible) {
          lruClockRef.current += 1;
          record.lastActiveAt = lruClockRef.current;
        }
      }
      const activated = record.activeSlotId !== prevActiveSlotId;
      const nextProps = record.activeSlotId
        ? (record.slotProps.get(record.activeSlotId) ?? props)
        : props;
      const propsChanged = !areConversationSurfacePropsEqual(
        record.props,
        nextProps
      );
      record.props = nextProps;
      const containerAttached =
        record.portalMounted &&
        record.activeSlotId === slotId &&
        attachPlacementContainer(
          record,
          target,
          savedScrollTopByKeyRef.current
        );
      const evicted =
        recordCreated || portalResurrected
          ? evictExcessInactivePortals(key)
          : false;
      // Only bump when a new record appears or the active slot's props/target
      // changed. Registering an inactive hidden slot (e.g. background right
      // panel) must not re-render sibling conversation portals.
      if (
        recordCreated ||
        portalResurrected ||
        evicted ||
        (record.portalMounted &&
          (activated ||
            propsChanged ||
            containerAttached ||
            (record.activeSlotId === slotId && slotTargetChanged)))
      ) {
        bumpVersion();
      }

      return () => {
        const currentRecord = recordsRef.current.get(key);
        if (!currentRecord) {
          return;
        }

        currentRecord.slots.delete(slotId);
        currentRecord.slotProps.delete(slotId);
        const wasActiveSlot = currentRecord.activeSlotId === slotId;
        if (wasActiveSlot) {
          const nextSlot = nextConversationSlot(currentRecord.slots);
          currentRecord.activeSlotId = nextSlot?.[0] ?? null;
          if (nextSlot) {
            const nextSlotProps = currentRecord.slotProps.get(nextSlot[0]);
            if (nextSlotProps) {
              currentRecord.props = nextSlotProps;
            }
            if (currentRecord.portalMounted) {
              attachPlacementContainer(
                currentRecord,
                nextSlot[1],
                savedScrollTopByKeyRef.current
              );
            }
          }
        }

        if (!currentRecord.portalMounted) {
          if (currentRecord.slots.size === 0) {
            recordsRef.current.delete(key);
          }
          return;
        }

        if (currentRecord.slots.size > 0) {
          const evictedOnUnmount = evictExcessInactivePortals();
          if (wasActiveSlot || evictedOnUnmount) {
            bumpVersion();
          }
          return;
        }

        // Detach immediately so a session switch in the same execution slot
        // does not leave the previous conversation covering the new one.
        // Keep the record briefly so a same-key slot (canvas / monitor) can
        // still adopt the tree.
        if (currentRecord.container.parentElement) {
          captureAndRecordScroll(currentRecord, savedScrollTopByKeyRef.current);
          currentRecord.container.remove();
        }

        const evictedOnDetach = evictExcessInactivePortals();
        if (!recordsRef.current.has(key)) {
          bumpVersion();
          return;
        }
        if (evictedOnDetach) {
          bumpVersion();
        }

        const timer = setTimeout(() => {
          const latestRecord = recordsRef.current.get(key);
          if (!latestRecord || latestRecord.slots.size > 0) {
            return;
          }

          latestRecord.container.remove();
          recordsRef.current.delete(key);
          removalTimersRef.current.delete(key);
          bumpVersion();
        }, 250);
        removalTimersRef.current.set(key, timer);
      };
    },
    [bumpVersion, evictExcessInactivePortals]
  );

  const claimVisibleSlot = useCallback<
    ConversationPlacementContextValue['claimVisibleSlot']
  >(
    (key, slotId, target) => {
      const record = recordsRef.current.get(key);
      if (!record || !isConversationSlotVisible(target)) {
        return;
      }
      if (!record.portalMounted) {
        record.portalMounted = true;
        lruClockRef.current += 1;
        record.lastActiveAt = lruClockRef.current;
        record.activeSlotId = slotId;
        const nextSlotProps = record.slotProps.get(slotId);
        if (nextSlotProps) {
          record.props = nextSlotProps;
        }
        if (savedScrollTopByKeyRef.current.has(key)) {
          pendingScrollRestoreKeysRef.current.add(key);
        }
        attachPlacementContainer(record, target, savedScrollTopByKeyRef.current);
        evictExcessInactivePortals(key);
        bumpVersion();
        return;
      }
      if (record.activeSlotId === slotId) {
        lruClockRef.current += 1;
        record.lastActiveAt = lruClockRef.current;
        if (
          attachPlacementContainer(
            record,
            target,
            savedScrollTopByKeyRef.current
          )
        ) {
          bumpVersion();
        }
        return;
      }
      const activeTarget = record.activeSlotId
        ? record.slots.get(record.activeSlotId)
        : undefined;
      if (activeTarget && isConversationSlotVisible(activeTarget)) {
        return;
      }
      lruClockRef.current += 1;
      record.lastActiveAt = lruClockRef.current;
      record.activeSlotId = slotId;
      const nextSlotProps = record.slotProps.get(slotId);
      if (nextSlotProps) {
        record.props = nextSlotProps;
      }
      attachPlacementContainer(record, target, savedScrollTopByKeyRef.current);
      bumpVersion();
    },
    [bumpVersion, evictExcessInactivePortals]
  );

  const updateSlotProps = useCallback<
    ConversationPlacementContextValue['updateSlotProps']
  >(
    (key, slotId, props) => {
      const record = recordsRef.current.get(key);
      if (!record) {
        return;
      }
      record.slotProps.set(slotId, props);
      if (record.activeSlotId && record.activeSlotId !== slotId) {
        return;
      }
      if (areConversationSurfacePropsEqual(record.props, props)) {
        return;
      }

      record.props = props;
      if (!record.portalMounted) {
        return;
      }
      bumpVersion();
    },
    [bumpVersion]
  );

  useLayoutEffect(() => {
    if (pendingScrollRestoreKeysRef.current.size === 0) {
      return;
    }
    const keys = Array.from(pendingScrollRestoreKeysRef.current);
    pendingScrollRestoreKeysRef.current.clear();
    for (const key of keys) {
      const record = recordsRef.current.get(key);
      const savedScrollTop = savedScrollTopByKeyRef.current.get(key);
      if (
        !record ||
        !record.portalMounted ||
        typeof savedScrollTop !== 'number'
      ) {
        continue;
      }
      restoreContainerScrollPositions(
        record.container,
        record.savedScrollTops,
        savedScrollTop
      );
    }
  }, [version]);

  useEffect(
    () => () => {
      for (const timer of removalTimersRef.current.values()) {
        clearTimeout(timer);
      }
      removalTimersRef.current.clear();
      for (const record of recordsRef.current.values()) {
        record.container.remove();
      }
      recordsRef.current.clear();
      savedScrollTopByKeyRef.current.clear();
      pendingScrollRestoreKeysRef.current.clear();
    },
    []
  );

  const contextValue = useMemo(
    () => ({
      mountSlot,
      claimVisibleSlot,
      updateSlotProps,
    }),
    [claimVisibleSlot, mountSlot, updateSlotProps]
  );
  const records = Array.from(recordsRef.current.values());

  return (
    <ConversationPlacementContext.Provider value={contextValue}>
      {children}
      {records.map((record) =>
        record.portalMounted
          ? createPortal(
              <ConversationErrorBoundary resetKey={record.key}>
                <KanbanSessionConversationSurface {...record.props} />
              </ConversationErrorBoundary>,
              record.container,
              record.key
            )
          : null
      )}
    </ConversationPlacementContext.Provider>
  );
}

const KanbanSessionConversationContent = memo(
  function KanbanSessionConversationContent({
    attempt,
    taskId,
    interactive,
    embedded = false,
    requestedSessionLoading = false,
    sessionState,
    showSessionSelector,
    onSessionCreated,
    onSessionSelected,
    onCreateSessionRequested,
    conversationWidthMode,
  }: {
    attempt: WorkspaceWithSession;
    taskId: string | null;
    interactive: boolean;
    embedded?: boolean;
    requestedSessionLoading?: boolean;
    sessionState: ConversationSurfaceSessionState;
    showSessionSelector: boolean;
    onSessionCreated?: (session: {
      sessionId: string;
      workspaceId: string;
    }) => void;
    onSessionSelected?: (session: {
      sessionId: string;
      workspaceId: string;
    }) => void;
    onCreateSessionRequested?: () => void;
    conversationWidthMode?: 'bounded' | 'workspace';
  }) {
    const { t } = useTranslation(['tasks', 'common']);
    const logsRef = useRef<VirtualizedListRef | null>(null);
    const [isAtConversationBottom, setIsAtConversationBottom] = useState(true);
    const [searchParams, setSearchParams] = useSearchParams();
    const handledNewSessionRequestRef = useRef<string | null>(null);
    const searchParamsKey = searchParams.toString();

    useEffect(() => {
      if (!interactive || embedded || searchParams.get('newSession') !== '1') {
        handledNewSessionRequestRef.current = null;
        return;
      }
      if (handledNewSessionRequestRef.current === searchParamsKey) {
        return;
      }

      handledNewSessionRequestRef.current = searchParamsKey;

      onCreateSessionRequested?.();
      const nextSearchParams = new URLSearchParams(searchParams);
      nextSearchParams.delete('newSession');
      setSearchParams(nextSearchParams, { replace: true });
    }, [
      embedded,
      interactive,
      onCreateSessionRequested,
      searchParams,
      searchParamsKey,
      setSearchParams,
    ]);

    const resolvedActiveSession =
      !showSessionSelector && attempt.session
        ? attempt.session
        : interactive
          ? resolveActiveSession(attempt.session, sessionState)
          : attempt.session;
    const activeSession =
      resolvedActiveSession ??
      (sessionState.isNewSessionMode ? undefined : attempt.session);

    const activeAttempt = useMemo(
      () => createWorkspaceWithSession(attempt, activeSession),
      [activeSession, attempt]
    );
    const shouldShowNewSessionPrompt =
      interactive &&
      !requestedSessionLoading &&
      !sessionState.isLoading &&
      !activeSession &&
      !sessionState.hasSessions &&
      !sessionState.isNewSessionMode;
    const requestedEmptyCreateRef = useRef(false);

    useEffect(() => {
      if (!shouldShowNewSessionPrompt) {
        requestedEmptyCreateRef.current = false;
        return;
      }
      if (requestedEmptyCreateRef.current) {
        return;
      }
      requestedEmptyCreateRef.current = true;
      onCreateSessionRequested?.();
    }, [onCreateSessionRequested, shouldShowNewSessionPrompt]);

    const { activeMode } = useActivePluginConversationMode();
    const isPluginModeTakeover = Boolean(
      interactive &&
        activeMode &&
        activeMode.takeover !== false &&
        (activeMode.component || activeMode.render)
    );
    const conversationKey = buildSessionConversationKey(
      attempt.id,
      activeSession?.id ?? attempt.session?.id
    );
    const isAtConversationBottomRef = useRef(isAtConversationBottom);
    isAtConversationBottomRef.current = isAtConversationBottom;
    useEffect(() => {
      isAtConversationBottomRef.current = true;
      setIsAtConversationBottom(true);
    }, [conversationKey]);
    const hasFloatingComposer = Boolean(
      interactive && !shouldShowNewSessionPrompt && !isPluginModeTakeover
    );
    const handleFloatingComposerInsetChange = useCallback(() => {
      if (isAtConversationBottomRef.current) {
        logsRef.current?.scrollToBottom('auto');
      }
    }, []);
    const { dockRef: composerDockRef, height: floatingComposerHeight } =
      useFloatingComposerInset({
        enabled: hasFloatingComposer,
        onInsetChange: handleFloatingComposerInsetChange,
      });

    return (
      <EntriesProvider runtimeKey={conversationKey}>
        <ConversationStatusProvider key={conversationKey} enabled={interactive}>
          <ExecutionProcessesProvider
            attemptId={attempt.id}
            sessionId={activeSession?.id ?? attempt.session?.id}
          >
            <RetryUiProvider attemptId={attempt.id}>
              <ActiveExecutorProfileProvider>
                <div className="flex h-full min-h-0 flex-col">
                  {interactive && !shouldShowNewSessionPrompt ? (
                    <PluginConversationModeSwitcher />
                  ) : null}
                  {shouldShowNewSessionPrompt ? (
                    <RightPanelNewSessionPrompt
                      className="flex-1"
                      onCreateSession={() => {
                        onCreateSessionRequested?.();
                      }}
                    />
                  ) : isPluginModeTakeover && activeMode ? (
                    <PluginConversationModeTakeover
                      mode={activeMode}
                      workspaceId={attempt.id}
                      sessionId={activeSession?.id ?? attempt.session?.id}
                      taskId={taskId}
                    />
                  ) : (
                    <div
                      className="conversation-floating-stage relative flex min-h-0 flex-1 flex-col"
                      data-floating-composer={
                        hasFloatingComposer ? 'true' : undefined
                      }
                      style={
                        hasFloatingComposer
                          ? ({
                              '--conv-floating-composer-height': `${floatingComposerHeight}px`,
                            } as CSSProperties)
                          : undefined
                      }
                    >
                      <div className="min-h-0 flex-1 overflow-hidden">
                        <VirtualizedList
                          ref={logsRef}
                          attempt={activeAttempt}
                          task={null}
                          onAtBottomChange={setIsAtConversationBottom}
                          widthMode={conversationWidthMode}
                        />
                      </div>
                      {hasFloatingComposer ? (
                        <div
                          ref={composerDockRef}
                          className="conversation-floating-composer-dock pointer-events-none absolute inset-x-0 bottom-0 z-20 flex flex-col"
                          data-testid="conversation-floating-composer-dock"
                        >
                          {!isAtConversationBottom ? (
                            <div className="pointer-events-none relative z-20 h-0">
                              <button
                                type="button"
                                className="pointer-events-auto absolute left-1/2 top-0 inline-flex h-9 w-9 -translate-x-1/2 -translate-y-[calc(100%+8px)] items-center justify-center rounded-full border border-border/80 bg-[var(--surface-composer)] text-foreground/80 shadow-[var(--shadow-popover)] transition-colors hover:text-foreground"
                                aria-label={t(
                                  'sessionConversationView.backToBottom'
                                )}
                                title={t(
                                  'sessionConversationView.backToBottom'
                                )}
                                onClick={() =>
                                  logsRef.current?.scrollToBottom('auto')
                                }
                              >
                                <ChevronDown className="h-4 w-4" />
                              </button>
                            </div>
                          ) : null}
                          <div className="shrink-0">
                            <TaskFollowUpSection
                              taskId={taskId}
                              session={activeSession}
                              isSessionLoading={
                                requestedSessionLoading ||
                                sessionState.isLoading
                              }
                              workspace={activeAttempt}
                              workspaceId={attempt.id}
                              widthMode={conversationWidthMode}
                              sessionState={sessionState}
                              onSessionCreated={onSessionCreated}
                              onSessionSelected={onSessionSelected}
                            />
                          </div>
                        </div>
                      ) : null}
                    </div>
                  )}
                </div>
              </ActiveExecutorProfileProvider>
            </RetryUiProvider>
          </ExecutionProcessesProvider>
        </ConversationStatusProvider>
      </EntriesProvider>
    );
  }
);

function useMarkSessionViewed(options: {
  sessionId: string | undefined;
  workspaceId: string | undefined;
  status: string | undefined;
  isRunning: boolean;
  enabled: boolean;
}) {
  const { sessionId, workspaceId, status, isRunning, enabled } = options;
  const queryClient = useQueryClient();
  const isForegroundActive = useDocumentForegroundActive();

  useEffect(() => {
    if (!sessionId || !enabled || !isForegroundActive || isRunning) return;
    if (!isSessionReviewReady({ status, isRunning })) return;

    void markReviewSessionViewed(queryClient, sessionId, {
      workspaceId,
      knownState: { status, isRunning },
    });
  }, [
    enabled,
    isForegroundActive,
    isRunning,
    queryClient,
    sessionId,
    status,
    workspaceId,
  ]);
}

const KanbanSessionConversationSurface = memo(
  function KanbanSessionConversationSurface({
    workspaceId,
    sessionId,
    interactive = false,
    sessionState,
    showSessionSelector = false,
    onSessionCreated,
    onSessionSelected,
    onCreateSessionRequested,
    className,
    imagePreviewPresentation = 'dialog',
    conversationWidthMode,
    markViewed = true,
    embedded = false,
  }: KanbanSessionConversationSurfaceProps) {
    const { t } = useTranslation(['tasks', 'common']);
    const queryClient = useQueryClient();
    const previousSessionIdRef = useRef<string | undefined>(sessionId);
    const isSameSession = previousSessionIdRef.current === sessionId;
    useEffect(() => {
      previousSessionIdRef.current = sessionId;
    }, [sessionId]);
    useEffect(() => {
      if (!sessionId) return;
      conversationApi.prefetchDetail(sessionId);
    }, [sessionId]);
    const listSession = sessionState.listSession;
    const sessionDetailQuery = getKanbanSessionDetailQueryState(sessionId);
    const {
      data: session,
      isError: isSessionError,
      isPending: isSessionPending,
    } = useQuery<SessionRecord>({
      queryKey: sessionDetailQuery.queryKey,
      queryFn: () => {
        if (!sessionDetailQuery.fetchSessionId) {
          throw new Error('Session id is required to fetch session details');
        }
        return sessionsApi.getById(
          sessionDetailQuery.fetchSessionId
        ) as Promise<SessionRecord>;
      },
      enabled: sessionDetailQuery.enabled,
      meta: { suppressGlobalError: true },
      placeholderData: (previousData) =>
        previousData?.id === sessionId ? previousData : undefined,
    });

    const effectiveWorkspaceId =
      sessionId && session?.workspace_id ? session.workspace_id : workspaceId;
    const {
      data: workspace,
      isLoading: isWorkspaceLoading,
      isError: isWorkspaceError,
    } = useQuery<Workspace>({
      queryKey: ['taskAttempt', effectiveWorkspaceId],
      queryFn: () => attemptsApi.get(effectiveWorkspaceId),
      enabled: !!effectiveWorkspaceId,
      placeholderData: (previousData) =>
        previousData?.id === effectiveWorkspaceId ||
        (Boolean(sessionId) && isSameSession && previousData)
          ? previousData
          : undefined,
    });

    const cachedReviewState =
      !listSession && sessionId
        ? findCachedSessionReviewState(queryClient, sessionId)
        : null;
    const isRunning =
      listSession?.isRunning ?? cachedReviewState?.isRunning ?? false;
    const reviewStatus =
      listSession?.status ?? cachedReviewState?.status ?? session?.status;
    useMarkSessionViewed({
      sessionId,
      workspaceId: effectiveWorkspaceId,
      status: reviewStatus,
      isRunning,
      enabled: markViewed,
    });

    const optimisticSession = useMemo<SessionRecord | undefined>(() => {
      if (!sessionId || isSessionError || !workspace) return undefined;
      return {
        id: sessionId,
        workspace_id: workspace.id,
        task_id: workspace.task_id ?? null,
        name: null,
        initial_prompt: null,
        status: 'todo',
        executor: null,
        external_session_id: null,
        agent_id: null,
        provider_instance_id: null,
        parent_session_id: null,
        parent_tool_use_id: null,
        delegation_call_id: null,
        created_at: workspace.created_at,
        updated_at: workspace.updated_at,
      };
    }, [isSessionError, sessionId, workspace]);

    const resolvedSession = session ?? listSession ?? optimisticSession;
    const surfaceAttempt = useMemo(
      () =>
        workspace
          ? createWorkspaceWithSession(workspace, resolvedSession)
          : null,
      [resolvedSession, workspace]
    );
    const isBootstrappingWorkspace = !workspace && isWorkspaceLoading;

    if (isBootstrappingWorkspace) {
      return (
        <div
          className={`flex h-full min-h-0 items-center justify-center ${className ?? ''}`}
        >
          <div className="flex items-center gap-2 text-sm text-muted-foreground">
            <Loader2 className="h-4 w-4 animate-spin" />
            <span>{t('sessionConversationView.loadingSession')}</span>
          </div>
        </div>
      );
    }

    if (!workspace) {
      return (
        <div
          className={`flex h-full min-h-0 items-center justify-center px-6 text-center text-sm text-muted-foreground ${className ?? ''}`}
        >
          {isWorkspaceError
            ? t('sessionConversationView.workspaceLoadFailed', {
                defaultValue: '无法加载工作区，请再选一次会话。',
              })
            : t('sessionConversationView.workspaceMissing', {
                defaultValue: '没有可显示的会话内容。',
              })}
        </div>
      );
    }

    const taskId = resolvedSession?.task_id ?? workspace.task_id;
    const canInteractWithoutResolvedSession = interactive && !sessionId;
    const requestedSessionMissing = !!sessionId && isSessionError;
    const requestedSessionLoading =
      !!sessionId && isSessionPending && !isSessionError;
    const shouldRenderInteractiveShell =
      interactive &&
      (canInteractWithoutResolvedSession ||
        !!resolvedSession ||
        requestedSessionMissing ||
        requestedSessionLoading);

    return (
      <ImagePreviewPresentationProvider value={imagePreviewPresentation}>
        <AttachmentPreviewProvider>
          <div
            className={`relative flex h-full min-h-0 flex-col ${className ?? ''}`}
            data-conversation-preview-host
            data-testid="conversation-preview-host"
          >
            <KanbanSessionConversationContent
              attempt={surfaceAttempt!}
              taskId={taskId}
              interactive={shouldRenderInteractiveShell}
              embedded={embedded}
              requestedSessionLoading={requestedSessionLoading}
              sessionState={sessionState}
              showSessionSelector={showSessionSelector}
              onSessionCreated={onSessionCreated}
              onSessionSelected={onSessionSelected}
              onCreateSessionRequested={onCreateSessionRequested}
              conversationWidthMode={conversationWidthMode}
            />
          </div>
        </AttachmentPreviewProvider>
      </ImagePreviewPresentationProvider>
    );
  },
  areConversationSurfacePropsEqual
);

export function KanbanSessionConversationView(
  props: KanbanSessionConversationViewProps
) {
  const placement = useContext(ConversationPlacementContext);
  const slotRef = useRef<HTMLDivElement | null>(null);
  const slotIdRef = useRef<string | null>(null);
  if (!slotIdRef.current) {
    slotIdRef.current = `slot-${Math.random().toString(36).slice(2)}`;
  }
  const slotId = slotIdRef.current;
  const interactive = props.interactive ?? false;
  const {
    workspaceId,
    sessionId,
    showSessionSelector,
    onSessionCreated,
    onSessionSelected,
    onCreateSessionRequested,
    className,
    imagePreviewPresentation,
    conversationWidthMode,
    markViewed,
    embedded = false,
  } = props;
  const sessionState = useWorkspaceSessions(props.workspaceId, {
    initialSessionId: sessionId,
    enabled: interactive,
    autoSelectFirstSession: interactive && !sessionId,
  });
  const ignoreSelection = !showSessionSelector && Boolean(sessionId);
  const projectedSessionStateRef =
    useRef<ConversationSurfaceSessionState | null>(null);
  const rawListSession = sessionId
    ? sessionState.sessions.find((item) => item.id === sessionId)
    : undefined;
  const previousProjection = projectedSessionStateRef.current;
  const stabilizedListSession =
    previousProjection &&
    areSessionSummariesEqual(previousProjection.listSession, rawListSession)
      ? previousProjection.listSession
      : rawListSession;
  const stabilizedSelectedSession = ignoreSelection
    ? undefined
    : previousProjection &&
        areSessionSummariesEqual(
          previousProjection.selectedSession,
          sessionState.selectedSession
        )
      ? previousProjection.selectedSession
      : sessionState.selectedSession;
  const nextProjectedSessionState: ConversationSurfaceSessionState = {
    listSession: stabilizedListSession,
    hasSessions: sessionState.sessions.length > 0,
    selectedSession: stabilizedSelectedSession,
    selectedSessionId: ignoreSelection
      ? undefined
      : sessionState.selectedSessionId,
    selectSession: sessionState.selectSession,
    isLoading: sessionState.isLoading,
    isNewSessionMode: sessionState.isNewSessionMode,
  };
  const projectedSessionState =
    previousProjection &&
    areConversationSessionsEqual(
      previousProjection,
      nextProjectedSessionState,
      ignoreSelection
    )
      ? previousProjection
      : nextProjectedSessionState;
  projectedSessionStateRef.current = projectedSessionState;

  const surfaceProps = useMemo<KanbanSessionConversationSurfaceProps>(
    () => ({
      workspaceId,
      sessionId,
      interactive,
      showSessionSelector,
      onSessionCreated,
      onSessionSelected,
      onCreateSessionRequested,
      className,
      imagePreviewPresentation,
      conversationWidthMode,
      markViewed,
      embedded,
      sessionState: projectedSessionState,
    }),
    [
      className,
      conversationWidthMode,
      embedded,
      interactive,
      imagePreviewPresentation,
      markViewed,
      onCreateSessionRequested,
      onSessionCreated,
      onSessionSelected,
      projectedSessionState,
      sessionId,
      showSessionSelector,
      workspaceId,
    ]
  );
  const placementKey = buildPlacementKey(
    workspaceId,
    getPlacementSessionId(sessionId, interactive, sessionState)
  );
  const surfacePropsRef = useRef(surfaceProps);
  surfacePropsRef.current = surfaceProps;

  // Register the slot independently of live session props. Re-running
  // mountSlot on every sessionState identity change unregisters siblings in
  // tree order and the last one (usually the right panel) steals the portal
  // out of an open canvas window after the first send.
  useLayoutEffect(() => {
    if (embedded || !placement || !slotRef.current) {
      return;
    }

    const target = slotRef.current;
    const unmount = placement.mountSlot(
      placementKey,
      slotId,
      target,
      surfacePropsRef.current
    );
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (entry.isIntersecting) {
          placement.claimVisibleSlot(placementKey, slotId, target);
        }
      },
      { threshold: 0.01 }
    );
    observer.observe(target);
    return () => {
      observer.disconnect();
      unmount();
    };
  }, [embedded, placement, placementKey, slotId]);

  useLayoutEffect(() => {
    if (embedded || !placement) {
      return;
    }

    placement.updateSlotProps(placementKey, slotId, surfaceProps);
  }, [embedded, placement, placementKey, slotId, surfaceProps]);

  if (embedded || !placement) {
    return <KanbanSessionConversationSurface {...surfaceProps} />;
  }

  return <div ref={slotRef} className={`h-full min-h-0 ${className ?? ''}`} />;
}
