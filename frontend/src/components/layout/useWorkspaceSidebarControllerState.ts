import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { DockviewApi } from 'dockview-react';
import type { SerializedDockview } from 'dockview-core';
import {
  countHorizontalSidebarColumns,
  migrateStageShellPanelsToSidebar,
} from '@/components/layout/WorkspaceSidebar';
import {
  clampWorkspaceSidebarWidth,
  extractSidebarLayout,
  MIN_SIDEBAR_PANEL_WIDTH,
  readWorkspaceSidebarState,
  WORKSPACE_ACTIVITY_RAIL_WIDTH,
  writeWorkspaceSidebarState,
  type WorkspaceSidebarState,
} from '@/lib/workspaceSidebarState';
import { getLiveDockviewApi } from '@/utils/dockviewSessionPanel';
import type { WorkspaceSidebarController } from '@/contexts/panel-actions/types';

interface UseWorkspaceSidebarControllerStateOptions {
  projectKey: string;
  hasProject: boolean;
  isFileTreeVisible: boolean;
  serializedLayout: SerializedDockview | null;
  readyDockviewApi: DockviewApi | null;
  setFileTreeVisible: (visible: boolean) => void;
  setSerializedLayout: (layout: SerializedDockview | null) => void;
  setSidebarDockviewApi: (api: DockviewApi | null) => void;
  setWorkspaceSidebarController: (
    controller: WorkspaceSidebarController | null
  ) => void;
}

export function useWorkspaceSidebarControllerState({
  projectKey,
  hasProject,
  isFileTreeVisible,
  serializedLayout,
  readyDockviewApi,
  setFileTreeVisible,
  setSerializedLayout,
  setSidebarDockviewApi,
  setWorkspaceSidebarController,
}: UseWorkspaceSidebarControllerStateOptions) {
  function loadSidebar() {
    const state = readWorkspaceSidebarState(projectKey, isFileTreeVisible);
    return { projectKey, state, ref: { current: state } };
  }
  const [sidebar, setSidebar] = useState(loadSidebar);
  if (sidebar.projectKey !== projectKey) {
    setSidebar(loadSidebar());
  }
  const { state: workspaceSidebarState, ref: workspaceSidebarStateRef } =
    sidebar;

  const legacySidebarLayout = useMemo(
    () => extractSidebarLayout(serializedLayout),
    [serializedLayout]
  );
  const sidebarInitialLayout =
    workspaceSidebarState.layout ?? legacySidebarLayout;

  const updateWorkspaceSidebarState = useCallback(
    (patch: Partial<WorkspaceSidebarState>) => {
      const next = { ...workspaceSidebarStateRef.current, ...patch };
      workspaceSidebarStateRef.current = next;
      writeWorkspaceSidebarState(projectKey, next);
      setSidebar((prev) =>
        prev.ref === workspaceSidebarStateRef ? { ...prev, state: next } : prev
      );
    },
    [projectKey, workspaceSidebarStateRef]
  );

  const sidebarApiRef = useRef<DockviewApi | null>(null);
  const [readySidebarApi, setReadySidebarApi] = useState<DockviewApi | null>(
    null
  );
  const isSidebarSashDraggingRef = useRef(false);
  const sidebarDragMinWidthRef = useRef<number | null>(null);

  const updateWorkspaceSidebarWidth = useCallback(
    (width: number, options?: { persist?: boolean }) => {
      const key =
        workspaceSidebarStateRef.current.side === 'left'
          ? 'leftWidth'
          : 'rightWidth';
      const minWidth =
        sidebarDragMinWidthRef.current ??
        WORKSPACE_ACTIVITY_RAIL_WIDTH +
          countHorizontalSidebarColumns(sidebarApiRef.current) *
            MIN_SIDEBAR_PANEL_WIDTH;
      const clamped = clampWorkspaceSidebarWidth(width, minWidth);
      if (
        options?.persist === false &&
        workspaceSidebarStateRef.current[key] === clamped
      ) {
        return;
      }
      if (options?.persist === false) {
        const next = { ...workspaceSidebarStateRef.current, [key]: clamped };
        workspaceSidebarStateRef.current = next;
        setSidebar((prev) =>
          prev.ref === workspaceSidebarStateRef
            ? { ...prev, state: next }
            : prev
        );
        return;
      }
      updateWorkspaceSidebarState({ [key]: clamped });
    },
    [workspaceSidebarStateRef, updateWorkspaceSidebarState]
  );

  const handleSidebarResizeStart = useCallback(() => {
    isSidebarSashDraggingRef.current = true;
    sidebarDragMinWidthRef.current =
      WORKSPACE_ACTIVITY_RAIL_WIDTH +
      countHorizontalSidebarColumns(sidebarApiRef.current) *
        MIN_SIDEBAR_PANEL_WIDTH;
  }, []);

  const handleSidebarResizeMove = useCallback(
    (width: number) => {
      updateWorkspaceSidebarWidth(width, { persist: false });
    },
    [updateWorkspaceSidebarWidth]
  );

  const handleSidebarResizeEnd = useCallback(
    (width: number) => {
      const minWidth =
        sidebarDragMinWidthRef.current ??
        WORKSPACE_ACTIVITY_RAIL_WIDTH +
          countHorizontalSidebarColumns(sidebarApiRef.current) *
            MIN_SIDEBAR_PANEL_WIDTH;
      isSidebarSashDraggingRef.current = false;
      sidebarDragMinWidthRef.current = null;
      const key =
        workspaceSidebarStateRef.current.side === 'left'
          ? 'leftWidth'
          : 'rightWidth';
      const clamped = clampWorkspaceSidebarWidth(width, minWidth);
      let latestLayout = workspaceSidebarStateRef.current.layout;
      if (sidebarApiRef.current) {
        try {
          latestLayout = sidebarApiRef.current.toJSON();
        } catch {
          // Keep previous serialized sidebar layout if serialization fails.
        }
      }
      updateWorkspaceSidebarState({ [key]: clamped, layout: latestLayout });
    },
    [workspaceSidebarStateRef, updateWorkspaceSidebarState]
  );

  const handleSidebarLayoutChange = useCallback(
    (layout: WorkspaceSidebarState['layout']) => {
      updateWorkspaceSidebarState({ layout });
    },
    [updateWorkspaceSidebarState]
  );

  const handleSidebarReady = useCallback(
    (api: DockviewApi) => {
      sidebarApiRef.current = api;
      setReadySidebarApi(api);
      setSidebarDockviewApi(api);
    },
    [setSidebarDockviewApi]
  );

  const disposeWorkspaceSidebar = useCallback(() => {
    sidebarApiRef.current = null;
    setReadySidebarApi(null);
    setSidebarDockviewApi(null);
  }, [setSidebarDockviewApi]);

  const switchWorkspaceSidebarSide = useCallback(
    (nextSide: WorkspaceSidebarState['side']) => {
      const current = workspaceSidebarStateRef.current;
      const sourceWidth =
        current.side === 'left' ? current.leftWidth : current.rightWidth;
      const targetKey = nextSide === 'left' ? 'leftWidth' : 'rightWidth';
      const targetCurrentWidth = current[targetKey];
      const minWidth =
        WORKSPACE_ACTIVITY_RAIL_WIDTH +
        countHorizontalSidebarColumns(sidebarApiRef.current) *
          MIN_SIDEBAR_PANEL_WIDTH;
      const nextTargetWidth = clampWorkspaceSidebarWidth(
        targetCurrentWidth < minWidth
          ? Math.max(targetCurrentWidth, sourceWidth)
          : targetCurrentWidth,
        minWidth
      );
      updateWorkspaceSidebarState({
        side: nextSide,
        [targetKey]: nextTargetWidth,
      });
    },
    [workspaceSidebarStateRef, updateWorkspaceSidebarState]
  );

  useEffect(() => {
    setWorkspaceSidebarController({
      isVisible: () => workspaceSidebarStateRef.current.visible,
      setVisible: (visible) => {
        updateWorkspaceSidebarState({ visible });
        setFileTreeVisible(visible);
      },
      getSide: () => workspaceSidebarStateRef.current.side,
      setSide: (side) => switchWorkspaceSidebarSide(side),
      toggleSide: () =>
        switchWorkspaceSidebarSide(
          workspaceSidebarStateRef.current.side === 'left' ? 'right' : 'left'
        ),
      getWidth: () =>
        workspaceSidebarStateRef.current.side === 'left'
          ? workspaceSidebarStateRef.current.leftWidth
          : workspaceSidebarStateRef.current.rightWidth,
      setWidth: (width) => updateWorkspaceSidebarWidth(width),
    });
    return () => setWorkspaceSidebarController(null);
  }, [
    setFileTreeVisible,
    setWorkspaceSidebarController,
    switchWorkspaceSidebarSide,
    updateWorkspaceSidebarState,
    updateWorkspaceSidebarWidth,
    workspaceSidebarStateRef,
  ]);

  // Self-heal legacy layouts where a shell-nav panel remained in stageApi on
  // the same side as WorkspaceSidebar (creating a duplicate side-by-side dock).
  useEffect(() => {
    const stageApi = getLiveDockviewApi(readyDockviewApi);
    const sidebarApi = getLiveDockviewApi(readySidebarApi);
    if (!stageApi || !sidebarApi || stageApi === sidebarApi) return;
    const migrated = migrateStageShellPanelsToSidebar(stageApi, sidebarApi, {
      onlySide: workspaceSidebarStateRef.current.side,
      controller: {
        setVisible: (visible) => {
          updateWorkspaceSidebarState({ visible });
          setFileTreeVisible(visible);
        },
        getWidth: () =>
          workspaceSidebarStateRef.current.side === 'left'
            ? workspaceSidebarStateRef.current.leftWidth
            : workspaceSidebarStateRef.current.rightWidth,
        setWidth: (width) => updateWorkspaceSidebarWidth(width),
      },
    });
    if (migrated > 0) {
      try {
        setSerializedLayout(stageApi.toJSON());
      } catch {
        // Ignore serialization failures during migration.
      }
    }
  }, [
    readyDockviewApi,
    readySidebarApi,
    setFileTreeVisible,
    setSerializedLayout,
    updateWorkspaceSidebarState,
    updateWorkspaceSidebarWidth,
    workspaceSidebarStateRef,
  ]);

  useEffect(() => {
    if (workspaceSidebarState.layout || !legacySidebarLayout) return;
    updateWorkspaceSidebarState({ layout: legacySidebarLayout });
  }, [
    legacySidebarLayout,
    updateWorkspaceSidebarState,
    workspaceSidebarState.layout,
  ]);

  useEffect(() => {
    if (hasProject) return;
    setSidebarDockviewApi(null);
  }, [hasProject, setSidebarDockviewApi]);

  return {
    workspaceSidebarState,
    workspaceSidebarStateRef,
    sidebarInitialLayout,
    isSidebarSashDraggingRef,
    updateWorkspaceSidebarState,
    handleSidebarReady,
    disposeWorkspaceSidebar,
    handleSidebarLayoutChange,
    handleSidebarResizeStart,
    handleSidebarResizeMove,
    handleSidebarResizeEnd,
  };
}
