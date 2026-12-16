import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from 'react';
import type { Node, Viewport } from '@xyflow/react';
import type { TFunction } from 'i18next';
import {
  canvasNodesMatch,
  CANVAS_HISTORY_LIMIT,
  snapshotCanvasNodes,
} from '../canvasHistory';
import type { SessionCanvasNode } from '../canvasModel';
import {
  CANVAS_BUNDLE_KEY,
  CANVAS_WORKSPACE_UPDATED_EVENT,
  canvasDocumentStorageKey,
  canvasWorkspaceNodeCount,
  createCanvasBoard,
  deleteCanvasBoard,
  flushCanvasDocumentPersist,
  getActiveCanvasEntry,
  getCanvasWorkspaceRevision,
  loadCanvasWorkspace,
  renameCanvasBoard,
  saveCanvasWorkspace,
  selectCanvasBoard,
  shouldAdoptLoadedCanvasWorkspace,
  updateWorkspaceActiveDocument,
  type CanvasWorkspaceUpdatedDetail,
  type SessionCanvasDocument,
  type SessionCanvasViewport,
  type SessionCanvasWorkspace,
} from '../canvasStorage';
import {
  VIEWPORT_SAVE_DELAY_MS,
  type CanvasBoardLifecycleHandlers,
  type CanvasHistoryStack,
  type CanvasSelectionMenuState,
} from './types';

let nextCanvasInstanceId = 0;

export interface UpdateCanvasNodesOptions {
  persistToDisk?: boolean;
  recordHistory?: boolean;
}

export type UpdateCanvasNodesFn = (
  mutate: (current: SessionCanvasNode[]) => SessionCanvasNode[],
  options?: boolean | UpdateCanvasNodesOptions
) => void;

interface UseCanvasWorkspaceStateOptions {
  projectId: string;
  t: TFunction<readonly ['tasks', 'common'], undefined>;
  fitView: (options?: {
    padding?: number;
    maxZoom?: number;
    duration?: number;
  }) => Promise<boolean> | boolean;
  setViewport: (
    viewport: Viewport,
    options?: { duration?: number }
  ) => Promise<boolean> | boolean;
  setSelectedIds: Dispatch<SetStateAction<ReadonlySet<string>>>;
  setSelectionMenu: Dispatch<SetStateAction<CanvasSelectionMenuState | null>>;
  boardLifecycleRef: MutableRefObject<CanvasBoardLifecycleHandlers>;
}

export function useCanvasWorkspaceState({
  projectId,
  t,
  fitView,
  setViewport,
  setSelectedIds,
  setSelectionMenu,
  boardLifecycleRef,
}: UseCanvasWorkspaceStateOptions) {
  const instanceIdRef = useRef('');
  if (!instanceIdRef.current) {
    instanceIdRef.current = `canvas-instance-${++nextCanvasInstanceId}`;
  }

  const [workspaceState, setWorkspaceState] = useState<SessionCanvasWorkspace>(
    () => loadCanvasWorkspace(projectId)
  );
  const workspaceRef = useRef(workspaceState);
  const activeBoard = useMemo(
    () => getActiveCanvasEntry(workspaceState),
    [workspaceState]
  );
  const documentState = activeBoard.document;
  const documentRef = useRef(documentState);

  const hasPendingDocumentSaveRef = useRef(false);
  const pendingViewportDirtyRef = useRef(false);
  const knownRevisionRef = useRef(getCanvasWorkspaceRevision(projectId));
  const flowNodeCacheRef = useRef(new Map<string, Node>());
  const zoomRef = useRef(documentState.viewport?.zoom ?? 1);
  const pendingViewport = useRef<Viewport | null>(documentState.viewport);
  const saveTimer = useRef<number | null>(null);

  const [, setHistoryVersion] = useState(0);
  const [viewportSyncEpoch, setViewportSyncEpoch] = useState(0);
  const historyByCanvasRef = useRef(new Map<string, CanvasHistoryStack>());
  const skipHistoryRef = useRef(false);

  const getCurrentHistory = useCallback(() => {
    const canvasId = workspaceRef.current.activeCanvasId;
    let stack = historyByCanvasRef.current.get(canvasId);
    if (!stack) {
      stack = { past: [], future: [] };
      historyByCanvasRef.current.set(canvasId, stack);
    }
    return stack;
  }, []);

  const applyExternalWorkspace = useCallback(
    (loaded: SessionCanvasWorkspace, revision: number) => {
      if (boardLifecycleRef.current.isDragActive()) return;
      if (saveTimer.current != null) {
        window.clearTimeout(saveTimer.current);
        saveTimer.current = null;
      }
      const nextDoc = getActiveCanvasEntry(loaded).document;
      workspaceRef.current = loaded;
      documentRef.current = nextDoc;
      pendingViewport.current = nextDoc.viewport;
      zoomRef.current = nextDoc.viewport?.zoom ?? 1;
      hasPendingDocumentSaveRef.current = false;
      pendingViewportDirtyRef.current = false;
      knownRevisionRef.current = revision;
      flowNodeCacheRef.current.clear();
      setWorkspaceState(loaded);
      setViewportSyncEpoch((value) => value + 1);
    },
    [boardLifecycleRef]
  );

  useEffect(() => {
    historyByCanvasRef.current.clear();
    const reloadFromStorage = (event?: StorageEvent) => {
      if (
        event &&
        event.key !== null &&
        event.key !== canvasDocumentStorageKey(projectId) &&
        event.key !== CANVAS_BUNDLE_KEY
      ) {
        return;
      }
      const loaded = loadCanvasWorkspace(projectId);
      const loadedRevision = getCanvasWorkspaceRevision(projectId);
      if (
        !shouldAdoptLoadedCanvasWorkspace({
          currentNodeCount: canvasWorkspaceNodeCount(workspaceRef.current),
          loadedNodeCount: canvasWorkspaceNodeCount(loaded),
          loadedRevision,
          knownRevision: knownRevisionRef.current,
        })
      ) {
        return;
      }
      applyExternalWorkspace(loaded, loadedRevision);
    };
    const handleWorkspaceUpdated = (event: Event) => {
      const detail = (event as CustomEvent<CanvasWorkspaceUpdatedDetail>)
        .detail;
      if (!detail || detail.projectId !== projectId) return;
      if (detail.sourceInstanceId === instanceIdRef.current) return;
      if (detail.revision <= knownRevisionRef.current) return;
      applyExternalWorkspace(detail.workspace, detail.revision);
    };
    reloadFromStorage();
    window.addEventListener('storage', reloadFromStorage);
    window.addEventListener(
      CANVAS_WORKSPACE_UPDATED_EVENT,
      handleWorkspaceUpdated
    );
    return () => {
      window.removeEventListener('storage', reloadFromStorage);
      window.removeEventListener(
        CANVAS_WORKSPACE_UPDATED_EVENT,
        handleWorkspaceUpdated
      );
    };
  }, [applyExternalWorkspace, projectId]);

  const writeDocument = useCallback(
    (next: SessionCanvasDocument, persistToDisk: boolean) => {
      // Preserve any live panned/zoomed viewport that has not flushed through
      // the debounced silent save yet, so node mutations never revert the
      // saved viewport (or off-screen culling) back to an older position.
      const resolvedNext =
        pendingViewportDirtyRef.current &&
        pendingViewport.current &&
        next.viewport === documentRef.current.viewport
          ? { ...next, viewport: pendingViewport.current }
          : next;
      documentRef.current = resolvedNext;
      const nextWorkspace = updateWorkspaceActiveDocument(
        workspaceRef.current,
        resolvedNext
      );
      workspaceRef.current = nextWorkspace;
      setWorkspaceState(nextWorkspace);
      if (persistToDisk) {
        if (saveTimer.current != null) {
          window.clearTimeout(saveTimer.current);
          saveTimer.current = null;
        }
        hasPendingDocumentSaveRef.current = false;
        pendingViewportDirtyRef.current = false;
        knownRevisionRef.current = saveCanvasWorkspace(
          projectId,
          nextWorkspace,
          {
            sourceInstanceId: instanceIdRef.current,
          }
        );
      } else {
        hasPendingDocumentSaveRef.current = true;
      }
    },
    [projectId]
  );

  const persist = useCallback(
    (next: SessionCanvasDocument) => {
      writeDocument(next, true);
    },
    [writeDocument]
  );

  const updateNodes = useCallback<UpdateCanvasNodesFn>(
    (mutate, options = true) => {
      const persistToDisk =
        typeof options === 'boolean'
          ? options
          : (options.persistToDisk ?? true);
      const recordHistory =
        typeof options === 'boolean'
          ? options
          : (options.recordHistory ?? persistToDisk);
      const current = documentRef.current;
      const nextNodes = mutate(current.nodes);
      if (nextNodes === current.nodes && !hasPendingDocumentSaveRef.current) {
        return;
      }
      if (
        recordHistory &&
        !skipHistoryRef.current &&
        !canvasNodesMatch(current.nodes, nextNodes)
      ) {
        const history = getCurrentHistory();
        history.past = [
          ...history.past,
          snapshotCanvasNodes(current.nodes),
        ].slice(-CANVAS_HISTORY_LIMIT);
        history.future = [];
        setHistoryVersion((value) => value + 1);
      }
      writeDocument({ ...current, nodes: nextNodes }, persistToDisk);
    },
    [getCurrentHistory, writeDocument]
  );

  const undoCanvas = useCallback(() => {
    const history = getCurrentHistory();
    const previous = history.past.pop();
    if (!previous) return;
    history.future = [
      snapshotCanvasNodes(documentRef.current.nodes),
      ...history.future,
    ].slice(0, CANVAS_HISTORY_LIMIT);
    skipHistoryRef.current = true;
    writeDocument({ ...documentRef.current, nodes: previous }, true);
    skipHistoryRef.current = false;
    setSelectedIds(new Set());
    setSelectionMenu(null);
    setHistoryVersion((value) => value + 1);
  }, [getCurrentHistory, setSelectedIds, setSelectionMenu, writeDocument]);

  const redoCanvas = useCallback(() => {
    const history = getCurrentHistory();
    const next = history.future.shift();
    if (!next) return;
    history.past = [
      ...history.past,
      snapshotCanvasNodes(documentRef.current.nodes),
    ].slice(-CANVAS_HISTORY_LIMIT);
    skipHistoryRef.current = true;
    writeDocument({ ...documentRef.current, nodes: next }, true);
    skipHistoryRef.current = false;
    setSelectedIds(new Set());
    setSelectionMenu(null);
    setHistoryVersion((value) => value + 1);
  }, [getCurrentHistory, setSelectedIds, setSelectionMenu, writeDocument]);

  const commitWorkspaceTransition = useCallback(
    (
      transform: (current: SessionCanvasWorkspace) => SessionCanvasWorkspace
    ) => {
      if (saveTimer.current != null) {
        window.clearTimeout(saveTimer.current);
        saveTimer.current = null;
      }
      const flushedCurrent =
        pendingViewportDirtyRef.current && pendingViewport.current
          ? updateWorkspaceActiveDocument(workspaceRef.current, {
              ...documentRef.current,
              viewport: pendingViewport.current,
            })
          : workspaceRef.current;
      const nextWorkspace = transform(flushedCurrent);
      if (nextWorkspace === flushedCurrent) return;

      const switched =
        nextWorkspace.activeCanvasId !== flushedCurrent.activeCanvasId;
      const nextDoc = getActiveCanvasEntry(nextWorkspace).document;
      workspaceRef.current = nextWorkspace;
      documentRef.current = nextDoc;

      if (switched) {
        pendingViewport.current = nextDoc.viewport;
        zoomRef.current = nextDoc.viewport?.zoom ?? 1;
        flowNodeCacheRef.current.clear();
        boardLifecycleRef.current.onBoardSwitched();
        setHistoryVersion((value) => value + 1);
        window.requestAnimationFrame(() => {
          if (nextDoc.viewport) {
            void setViewport(nextDoc.viewport, { duration: 220 });
          } else if (nextDoc.nodes.length > 0) {
            void fitView({ padding: 0.2, maxZoom: 1, duration: 220 });
          } else {
            void setViewport({ x: 0, y: 0, zoom: 1 }, { duration: 220 });
          }
        });
      }

      hasPendingDocumentSaveRef.current = false;
      pendingViewportDirtyRef.current = false;
      setWorkspaceState(nextWorkspace);
      if (switched) {
        setViewportSyncEpoch((value) => value + 1);
      }
      knownRevisionRef.current = saveCanvasWorkspace(projectId, nextWorkspace, {
        sourceInstanceId: instanceIdRef.current,
      });
    },
    [boardLifecycleRef, fitView, projectId, setViewport]
  );

  const handleSelectCanvas = useCallback(
    (canvasId: string) => {
      commitWorkspaceTransition((ws) => selectCanvasBoard(ws, canvasId));
    },
    [commitWorkspaceTransition]
  );

  const handleCreateCanvas = useCallback(() => {
    commitWorkspaceTransition((ws) =>
      createCanvasBoard(
        ws,
        t('hubCanvas.defaultCanvasName', { index: ws.canvases.length + 1 })
      )
    );
  }, [commitWorkspaceTransition, t]);

  const handleRenameCanvas = useCallback(
    (canvasId: string, name: string) => {
      commitWorkspaceTransition((ws) => renameCanvasBoard(ws, canvasId, name));
    },
    [commitWorkspaceTransition]
  );

  const handleDeleteCanvas = useCallback(
    (canvasId: string) => {
      historyByCanvasRef.current.delete(canvasId);
      commitWorkspaceTransition((ws) => deleteCanvasBoard(ws, canvasId));
    },
    [commitWorkspaceTransition]
  );

  const persistViewportSilently = useCallback(
    (viewport: SessionCanvasViewport) => {
      const nextDoc: SessionCanvasDocument = {
        ...documentRef.current,
        viewport,
      };
      documentRef.current = nextDoc;
      const nextWorkspace = updateWorkspaceActiveDocument(
        workspaceRef.current,
        nextDoc
      );
      workspaceRef.current = nextWorkspace;
      pendingViewportDirtyRef.current = false;
      knownRevisionRef.current = saveCanvasWorkspace(projectId, nextWorkspace, {
        sourceInstanceId: instanceIdRef.current,
      });
    },
    [projectId]
  );

  const scheduleViewportSave = useCallback(() => {
    if (saveTimer.current != null) window.clearTimeout(saveTimer.current);
    saveTimer.current = window.setTimeout(() => {
      saveTimer.current = null;
      if (!pendingViewportDirtyRef.current || !pendingViewport.current) return;
      const next: SessionCanvasViewport = pendingViewport.current;
      persistViewportSilently(next);
    }, VIEWPORT_SAVE_DELAY_MS);
  }, [persistViewportSilently]);

  const handleMapVisibleChange = useCallback(
    (visible: boolean) => {
      persist({ ...documentRef.current, minimapVisible: visible });
    },
    [persist]
  );

  useEffect(
    () => () => {
      if (saveTimer.current != null) {
        window.clearTimeout(saveTimer.current);
        saveTimer.current = null;
      }
      if (
        hasPendingDocumentSaveRef.current ||
        pendingViewportDirtyRef.current
      ) {
        const latestRevision = getCanvasWorkspaceRevision(projectId);
        if (latestRevision <= knownRevisionRef.current) {
          const nextDocument =
            pendingViewportDirtyRef.current && pendingViewport.current
              ? {
                  ...documentRef.current,
                  viewport: pendingViewport.current,
                }
              : documentRef.current;
          const flushedWorkspace = updateWorkspaceActiveDocument(
            workspaceRef.current,
            nextDocument
          );
          knownRevisionRef.current = saveCanvasWorkspace(
            projectId,
            flushedWorkspace,
            { sourceInstanceId: instanceIdRef.current }
          );
        }
        hasPendingDocumentSaveRef.current = false;
        pendingViewportDirtyRef.current = false;
      }
      flushCanvasDocumentPersist();
    },
    [projectId]
  );

  const activeHistory = getCurrentHistory();
  const canUndo = activeHistory.past.length > 0;
  const canRedo = activeHistory.future.length > 0;

  return {
    workspaceState,
    workspaceRef,
    activeBoard,
    documentState,
    documentRef,
    flowNodeCacheRef,
    zoomRef,
    pendingViewport,
    pendingViewportDirtyRef,
    viewportSyncEpoch,
    writeDocument,
    persist,
    updateNodes,
    undoCanvas,
    redoCanvas,
    canUndo,
    canRedo,
    getCurrentHistory,
    scheduleViewportSave,
    handleSelectCanvas,
    handleCreateCanvas,
    handleRenameCanvas,
    handleDeleteCanvas,
    handleMapVisibleChange,
  };
}
