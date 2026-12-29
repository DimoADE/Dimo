import { useEffect, useRef } from 'react';
import { isSessionNode } from '../canvasGrouping';
import { isPanelCanvasNode } from '../canvasModel';
import { registerCanvasWorkspaceController } from '../canvasWorkspaceBridge';
import type { SessionCanvasApi } from './types';
import {
  useCanvasNodeMutations,
  type UseCanvasNodeMutationsOptions,
} from './useCanvasNodeMutations';
import {
  useCanvasPlacementActions,
  type UseCanvasPlacementActionsOptions,
} from './useCanvasPlacementActions';

interface UseCanvasNodeActionsOptions
  extends UseCanvasPlacementActionsOptions,
    UseCanvasNodeMutationsOptions {
  presentSessionIds: () => Set<string>;
  registerWorkspaceController: boolean;
  onApiReady?: (api: SessionCanvasApi) => void;
  onCreateSession?: () => void;
}

export function useCanvasNodeActions({
  projectId,
  sessionsReady,
  sessionsById,
  sessionsByIdRef,
  documentRef,
  morphStore,
  selectedIds,
  selectedIdsRef,
  setSelectedIds,
  updateNodes,
  holdSessionId,
  presentSessionIds,
  addLinkToDocument,
  canvasFlowCenter,
  currentCanvasZoom,
  focusCanvasNode,
  fitView,
  setCenter,
  screenToFlowPosition,
  registerWorkspaceController,
  onApiReady,
  onCreateSession,
  t,
}: UseCanvasNodeActionsOptions) {
  const placement = useCanvasPlacementActions({
    projectId,
    sessionsReady,
    sessionsById,
    documentRef,
    selectedIdsRef,
    setSelectedIds,
    updateNodes,
    holdSessionId,
    addLinkToDocument,
    canvasFlowCenter,
    focusCanvasNode,
    screenToFlowPosition,
  });

  const mutations = useCanvasNodeMutations({
    sessionsByIdRef,
    documentRef,
    morphStore,
    selectedIds,
    setSelectedIds,
    updateNodes,
    addLinkToDocument,
    canvasFlowCenter,
    currentCanvasZoom,
    focusCanvasNode,
    fitView,
    setCenter,
    t,
  });

  const {
    addOrFocus,
    addSession,
    dropPanelAt,
    dropSessionAt,
    openOrFocusPanelNode,
    openOrFocusSessionNode,
  } = placement;
  const {
    autoArrange,
    closeAllCanvasNodes,
    closeOtherCanvasNodes,
    duplicateCanvasNode,
    focusNodeById,
    removeCard,
    removeSession,
  } = mutations;

  const onApiReadyRef = useRef(onApiReady);
  onApiReadyRef.current = onApiReady;
  const hasApiReady = Boolean(onApiReady);

  const onCreateSessionRef = useRef(onCreateSession);
  onCreateSessionRef.current = onCreateSession;
  const hasCreateSession = Boolean(onCreateSession);

  useEffect(() => {
    if (!hasApiReady) {
      return;
    }
    onApiReadyRef.current?.({
      addOrFocus,
      addSession,
      openOrFocusPanel: openOrFocusPanelNode,
      openOrFocusSession: openOrFocusSessionNode,
      dropSessionAt,
      presentSessionIds,
      removeSession,
    });
  }, [
    addOrFocus,
    addSession,
    dropSessionAt,
    hasApiReady,
    openOrFocusPanelNode,
    openOrFocusSessionNode,
    presentSessionIds,
    removeSession,
  ]);

  useEffect(() => {
    if (!registerWorkspaceController) {
      return undefined;
    }
    return registerCanvasWorkspaceController({
      projectId,
      createSession: hasCreateSession
        ? () => {
            onCreateSessionRef.current?.();
          }
        : undefined,
      openOrFocusPanel: (request) => openOrFocusPanelNode(request),
      openOrFocusSession: (request) => openOrFocusSessionNode(request),
      findSessionNodeId: (sessionId) =>
        documentRef.current.nodes.find(
          (node) => isSessionNode(node) && node.sessionId === sessionId
        )?.id ?? null,
      hasNativeBrowserTab: (nativeTabId) =>
        documentRef.current.nodes.some(
          (node) =>
            isPanelCanvasNode(node) &&
            node.panelParams?.nativeTabId === nativeTabId
        ),
      dropSessionAt: (sessionId, client, cardWidth) =>
        dropSessionAt(sessionId, client, cardWidth),
      dropPanelAt: (request, client) => dropPanelAt(request, client),
      closeNode: (instanceId) => removeCard(instanceId),
      closeOtherNodes: (keepInstanceId) =>
        closeOtherCanvasNodes(keepInstanceId),
      closeAllNodes: () => closeAllCanvasNodes(),
      duplicateNode: (instanceId) => duplicateCanvasNode(instanceId),
      focusNode: focusNodeById,
      autoArrange,
      isSessionSelected: (sessionId) => {
        const selected = selectedIdsRef.current;
        if (selected.size === 0) return false;
        return documentRef.current.nodes.some(
          (node) =>
            isSessionNode(node) &&
            node.sessionId === sessionId &&
            selected.has(node.id)
        );
      },
    });
  }, [
    autoArrange,
    closeAllCanvasNodes,
    closeOtherCanvasNodes,
    documentRef,
    dropPanelAt,
    dropSessionAt,
    duplicateCanvasNode,
    focusNodeById,
    hasCreateSession,
    openOrFocusPanelNode,
    openOrFocusSessionNode,
    projectId,
    registerWorkspaceController,
    removeCard,
    selectedIdsRef,
  ]);

  return {
    ...placement,
    ...mutations,
  };
}
