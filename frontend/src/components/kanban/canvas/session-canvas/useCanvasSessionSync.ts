import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MutableRefObject,
} from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { useDocumentForegroundActive } from '@/hooks/useDocumentForegroundActive';
import type { KanbanProjectSessionRecord } from '@/hooks/useKanbanProjectSessions';
import {
  isSessionReviewReady,
  markReviewSessionViewed,
} from '@/lib/sessionQueryCache';
import { sessionAttentionKind } from '@/components/kanban/session-hub/utils';
import {
  isSessionNode,
  lastSelectedCanvasSessionId,
  selectedSessionIdsForViewed,
} from '../canvasGrouping';
import {
  displayedCanvasNodes,
  placedCanvasSessionIds,
  preferLiveKanbanSessions,
  retainUnconfirmedCanvasSessions,
  reuseSetIfEqual,
  reuseStringListIfEqual,
  type SessionCanvasNode,
} from '../canvasModel';
import {
  clearCanvasSessionSlotIdsIfCurrent,
  setCanvasSessionSlotIds,
} from '../canvasSessionSlots';
import { createCanvasSessionStore } from '../canvasSessionStore';
import type { SessionCanvasDocument } from '../canvasStorage';
import { CANVAS_HOLD_RELEASE_MS } from './types';

interface UseCanvasSessionSyncOptions {
  projectId: string;
  sessions: KanbanProjectSessionRecord[];
  sessionsReady: boolean;
  documentState: SessionCanvasDocument;
  documentRef: MutableRefObject<SessionCanvasDocument>;
  selectedIds: ReadonlySet<string>;
  marqueeSelectingRef?: MutableRefObject<boolean>;
  persist: (next: SessionCanvasDocument) => void;
  onPresentIdsChange?: (sessionIds: string[]) => void;
  onWindowSessionIdsChange?: (sessionIds: string[]) => void;
  onSelectedSessionChange?: (session: {
    sessionId: string;
    workspaceId: string;
  }) => void;
}

export function useCanvasSessionSync({
  projectId,
  sessions,
  sessionsReady,
  documentState,
  documentRef,
  selectedIds,
  marqueeSelectingRef,
  persist,
  onPresentIdsChange,
  onWindowSessionIdsChange,
  onSelectedSessionChange,
}: UseCanvasSessionSyncOptions) {
  const queryClient = useQueryClient();

  const [heldSessionIds, setHeldSessionIds] = useState<ReadonlySet<string>>(
    () => new Set()
  );
  const heldSessionIdsRef = useRef(heldSessionIds);
  const observedLiveIdsRef = useRef<Set<string> | null>(null);
  const heldSinceRef = useRef(new Map<string, number>());
  const initialDocumentSessionIdsRef = useRef<ReadonlySet<string> | null>(null);
  const observedProjectRef = useRef(projectId);
  if (observedProjectRef.current !== projectId) {
    observedProjectRef.current = projectId;
    observedLiveIdsRef.current = null;
    initialDocumentSessionIdsRef.current = null;
    heldSinceRef.current.clear();
  }
  if (initialDocumentSessionIdsRef.current === null) {
    initialDocumentSessionIdsRef.current = new Set(
      documentState.nodes
        .filter((node) => node.kind !== 'group' && node.sessionId.length > 0)
        .map((node) => node.sessionId)
    );
  }

  const liveIdsRef = useRef<ReadonlySet<string>>(new Set());
  const sessionsReadyRef = useRef(sessionsReady);
  sessionsReadyRef.current = sessionsReady;
  const runningIdsRef = useRef<ReadonlySet<string>>(new Set());
  const reviewIdsRef = useRef<ReadonlySet<string>>(new Set());
  const placedSessionIdsRef = useRef<readonly string[]>([]);
  const presentIdsKeyRef = useRef('');
  const windowIdsKeyRef = useRef('');

  const sessionStoreRef = useRef<ReturnType<typeof createCanvasSessionStore> | null>(
    null
  );
  const previousLiveSessionsRef =
    useRef<readonly KanbanProjectSessionRecord[]>(sessions);
  const displaySessions = preferLiveKanbanSessions(
    sessions,
    previousLiveSessionsRef.current
  );
  if (displaySessions !== previousLiveSessionsRef.current) {
    previousLiveSessionsRef.current = displaySessions;
  }

  const liveIds = useMemo(() => {
    const next = new Set<string>();
    for (const session of displaySessions) {
      next.add(session.id);
    }
    const stable = reuseSetIfEqual(liveIdsRef.current, next);
    liveIdsRef.current = stable;
    return stable;
  }, [displaySessions]);

  if (sessionsReady && liveIds.size > 0) {
    if (observedLiveIdsRef.current === null) {
      const observed = new Set<string>();
      for (const id of liveIds) {
        if (!heldSessionIdsRef.current.has(id)) observed.add(id);
      }
      for (const id of initialDocumentSessionIdsRef.current ?? []) {
        if (!heldSessionIdsRef.current.has(id)) observed.add(id);
      }
      observedLiveIdsRef.current = observed;
    } else {
      for (const id of liveIds) {
        if (!heldSessionIdsRef.current.has(id)) {
          observedLiveIdsRef.current.add(id);
        }
      }
    }
  }

  const sessionsById = useMemo(
    () => new Map(displaySessions.map((session) => [session.id, session])),
    [displaySessions]
  );

  if (sessionStoreRef.current === null) {
    sessionStoreRef.current = createCanvasSessionStore(
      sessionsById,
      sessionsReady
    );
  }

  const nodes = useMemo(() => {
    const displayed = displayedCanvasNodes(
      documentState.nodes,
      liveIds,
      sessionsReady,
      heldSessionIds
    );
    return retainUnconfirmedCanvasSessions(
      displayed,
      documentState.nodes,
      observedLiveIdsRef.current,
      heldSessionIds
    );
  }, [documentState.nodes, heldSessionIds, liveIds, sessionsReady]);

  const allPlacedSessionIds = useMemo(() => {
    const stable = reuseStringListIfEqual(
      placedSessionIdsRef.current,
      placedCanvasSessionIds(nodes)
    );
    placedSessionIdsRef.current = stable;
    return stable;
  }, [nodes]);
  const publishedSlotIdsRef = useRef<readonly string[]>(allPlacedSessionIds);

  const runningSessionIds = useMemo(() => {
    const ids = new Set<string>();
    for (const session of sessionsById.values()) {
      if (sessionAttentionKind(session) === 'running') ids.add(session.id);
    }
    return reuseSetIfEqual(runningIdsRef.current, ids);
  }, [sessionsById]);
  runningIdsRef.current = runningSessionIds;

  const reviewSessionIds = useMemo(() => {
    const ids = new Set<string>();
    for (const session of sessionsById.values()) {
      if (sessionAttentionKind(session) === 'review') ids.add(session.id);
    }
    return reuseSetIfEqual(reviewIdsRef.current, ids);
  }, [sessionsById]);
  reviewIdsRef.current = reviewSessionIds;

  useLayoutEffect(() => {
    sessionStoreRef.current?.replace(sessionsById, sessionsReady);
  }, [sessionsById, sessionsReady]);

  const sessionsByIdRef = useRef(sessionsById);
  sessionsByIdRef.current = sessionsById;
  const selectedIdsRef = useRef(selectedIds);
  selectedIdsRef.current = selectedIds;
  const onSelectedSessionChangeRef = useRef(onSelectedSessionChange);
  onSelectedSessionChangeRef.current = onSelectedSessionChange;

  // A catalog refresh replaces the session map without a new canvas selection.
  // Publishing that again puts the hidden canvas card back into the workspace
  // execution area after the session list has already switched.
  const pendingCanvasSelectionIdRef = useRef<string | null>(null);

  const syncSelectedSession = useCallback(() => {
    if (marqueeSelectingRef?.current) return;
    const notify = onSelectedSessionChangeRef.current;
    if (!notify) return;
    const sessionId = lastSelectedCanvasSessionId(
      documentRef.current.nodes,
      selectedIdsRef.current
    );
    if (!sessionId) {
      pendingCanvasSelectionIdRef.current = null;
      return;
    }
    const session = sessionsByIdRef.current.get(sessionId);
    if (!session) {
      pendingCanvasSelectionIdRef.current = sessionId;
      return;
    }
    pendingCanvasSelectionIdRef.current = null;
    notify(session.placement);
  }, [documentRef, marqueeSelectingRef]);

  useLayoutEffect(() => {
    syncSelectedSession();
  }, [selectedIds, syncSelectedSession]);

  useLayoutEffect(() => {
    const sessionId = pendingCanvasSelectionIdRef.current;
    const notify = onSelectedSessionChangeRef.current;
    if (!sessionId || !notify) return;
    const session = sessionsById.get(sessionId);
    if (!session) return;
    pendingCanvasSelectionIdRef.current = null;
    notify(session.placement);
  }, [sessionsById]);

  const isForegroundActive = useDocumentForegroundActive();

  useEffect(() => {
    if (!isForegroundActive) return;
    const sessionIds = selectedSessionIdsForViewed(
      documentRef.current.nodes,
      selectedIds
    );
    if (sessionIds.length === 0) return;
    for (const sessionId of sessionIds) {
      const session = sessionsById.get(sessionId);
      if (!session || !isSessionReviewReady(session)) continue;
      void markReviewSessionViewed(queryClient, sessionId, {
        workspaceId: session.workspace.id,
        knownState: {
          status: session.status,
          isRunning: session.isRunning,
        },
      });
    }
  }, [documentRef, isForegroundActive, queryClient, selectedIds, sessionsById]);

  useEffect(() => {
    if (nodes.length >= documentState.nodes.length) return;
    const timer = window.setTimeout(() => {
      const stored = documentRef.current.nodes;
      const displayed = displayedCanvasNodes(
        stored,
        liveIdsRef.current,
        sessionsReadyRef.current,
        heldSessionIdsRef.current
      );
      const retained = retainUnconfirmedCanvasSessions(
        displayed,
        stored,
        observedLiveIdsRef.current,
        heldSessionIdsRef.current
      );
      if (retained.length < stored.length) {
        persist({ ...documentRef.current, nodes: retained });
      }
    }, CANVAS_HOLD_RELEASE_MS);
    return () => window.clearTimeout(timer);
  }, [documentRef, documentState.nodes.length, nodes, persist]);

  useEffect(() => {
    const held = heldSessionIdsRef.current;
    if (held.size === 0) return;
    const now = Date.now();
    for (const id of held) {
      if (liveIds.has(id)) {
        if (!heldSinceRef.current.has(id)) heldSinceRef.current.set(id, now);
      } else {
        heldSinceRef.current.delete(id);
      }
    }
    const present = [...held].filter((id) => liveIds.has(id));
    if (present.length === 0) return;
    const earliest = Math.min(
      ...present.map((id) => heldSinceRef.current.get(id) ?? now)
    );
    const wait = Math.max(0, CANVAS_HOLD_RELEASE_MS - (now - earliest));
    const timer = window.setTimeout(() => {
      const released: string[] = [];
      const stamp = Date.now();
      setHeldSessionIds((current) => {
        let changed = false;
        const next = new Set(current);
        for (const id of current) {
          if (!liveIdsRef.current.has(id)) continue;
          const since = heldSinceRef.current.get(id);
          if (since == null || stamp - since < CANVAS_HOLD_RELEASE_MS) {
            continue;
          }
          next.delete(id);
          heldSinceRef.current.delete(id);
          released.push(id);
          changed = true;
        }
        if (!changed) return current;
        heldSessionIdsRef.current = next;
        return next;
      });
      if (released.length === 0) return;
      const observed = observedLiveIdsRef.current ?? new Set<string>();
      for (const id of released) observed.add(id);
      observedLiveIdsRef.current = observed;
    }, wait);
    return () => window.clearTimeout(timer);
  }, [heldSessionIds, liveIds]);

  useEffect(() => {
    const ids = [
      ...new Set(nodes.filter(isSessionNode).map((node) => node.sessionId)),
    ];
    const key = ids.join('\0');
    if (key === presentIdsKeyRef.current) return;
    presentIdsKeyRef.current = key;
    onPresentIdsChange?.(ids);
  }, [nodes, onPresentIdsChange]);

  useEffect(() => {
    const key = allPlacedSessionIds.join('\0');
    if (key === windowIdsKeyRef.current) return;
    windowIdsKeyRef.current = key;
    onWindowSessionIdsChange?.([...allPlacedSessionIds]);
  }, [allPlacedSessionIds, onWindowSessionIdsChange]);

  useEffect(() => {
    publishedSlotIdsRef.current = allPlacedSessionIds;
    setCanvasSessionSlotIds(allPlacedSessionIds);
  }, [allPlacedSessionIds]);

  useEffect(
    () => () => {
      clearCanvasSessionSlotIdsIfCurrent(publishedSlotIdsRef.current);
    },
    []
  );

  const presentSessionIdsRef = useRef<Set<string>>(new Set());
  const presentSessionIdsSet = useMemo(() => {
    const ids = new Set<string>();
    for (const node of documentState.nodes) {
      if (isSessionNode(node)) ids.add(node.sessionId);
    }
    const stable = reuseSetIfEqual(
      presentSessionIdsRef.current,
      ids
    ) as Set<string>;
    presentSessionIdsRef.current = stable;
    return stable;
  }, [documentState.nodes]);

  const presentSessionIdsCacheRef = useRef<{
    nodes: readonly SessionCanvasNode[];
    ids: Set<string>;
  }>({ nodes: documentState.nodes, ids: presentSessionIdsSet });
  if (presentSessionIdsCacheRef.current.nodes !== documentState.nodes) {
    presentSessionIdsCacheRef.current = {
      nodes: documentState.nodes,
      ids: presentSessionIdsSet,
    };
  }

  const presentSessionIds = useCallback(() => {
    const currentNodes = documentRef.current.nodes;
    if (presentSessionIdsCacheRef.current.nodes === currentNodes) {
      return presentSessionIdsCacheRef.current.ids;
    }
    const ids = new Set<string>();
    for (const node of currentNodes) {
      if (isSessionNode(node)) ids.add(node.sessionId);
    }
    const stable = reuseSetIfEqual(
      presentSessionIdsRef.current,
      ids
    ) as Set<string>;
    presentSessionIdsRef.current = stable;
    presentSessionIdsCacheRef.current = { nodes: currentNodes, ids: stable };
    return stable;
  }, [documentRef]);

  const holdSessionId = useCallback((sessionId: string) => {
    if (heldSessionIdsRef.current.has(sessionId)) return;
    const next = new Set(heldSessionIdsRef.current);
    next.add(sessionId);
    heldSessionIdsRef.current = next;
    heldSinceRef.current.delete(sessionId);
    observedLiveIdsRef.current?.delete(sessionId);
    setHeldSessionIds(next);
  }, []);

  return {
    nodes,
    allPlacedSessionIds,
    sessionsById,
    sessionsByIdRef,
    runningSessionIds,
    reviewSessionIds,
    sessionStoreRef,
    presentSessionIds,
    presentSessionIdsSet,
    holdSessionId,
    syncSelectedSession,
  };
}
