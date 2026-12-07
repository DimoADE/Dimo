import type { ReactNode } from 'react';
import type { Edge, NodeTypes } from '@xyflow/react';
import type { KanbanProjectSessionRecord } from '@/hooks/useKanbanProjectSessions';
import { SessionCanvasCardNode } from '../SessionCanvasCardNode';
import { SessionCanvasDetailNode } from '../SessionCanvasDetailNode';
import { SessionCanvasGroupNode } from '../SessionCanvasGroupNode';
import type { SessionCanvasNode } from '../canvasModel';
import type {
  OpenCanvasPanelRequest,
  OpenCanvasSessionRequest,
} from '../canvasWorkspaceBridge';

export const NODE_TYPES = {
  sessionCard: SessionCanvasCardNode,
  sessionDetail: SessionCanvasDetailNode,
  sessionGroup: SessionCanvasGroupNode,
} as unknown as NodeTypes;

export const VIEWPORT_SAVE_DELAY_MS = 500;
export const ALIGN_TOLERANCE_PX = 6;
export const CANVAS_VIRTUALIZATION_NODE_THRESHOLD = 150;
export const CANVAS_HOLD_RELEASE_MS = 1500;
export const EMPTY_FLOW_EDGES: Edge[] = [];
export const CANVAS_PAN_ON_DRAG: number[] = [];
export const CANVAS_MULTI_SELECTION_KEYS = ['Meta', 'Control', 'Shift'];
export const CANVAS_FIT_VIEW_OPTIONS = { padding: 0.2, maxZoom: 1 };
export const CANVAS_PRO_OPTIONS = { hideAttribution: true };

export interface SessionCanvasApi {
  addOrFocus: (session: KanbanProjectSessionRecord) => void;
  addSession: (
    sessionId: string,
    options?:
      | string
      | null
      | { parentNodeId?: string | null; expanded?: boolean }
  ) => SessionCanvasNode;
  dropSessionAt: (
    sessionId: string,
    client: { x: number; y: number },
    cardWidth?: number | null
  ) => void;
  presentSessionIds: () => Set<string>;
  removeSession: (sessionId: string) => void;
  openOrFocusPanel: (request: OpenCanvasPanelRequest) => string;
  openOrFocusSession: (request: OpenCanvasSessionRequest) => string;
}

export interface SessionCanvasViewProps {
  projectId: string;
  sessions: KanbanProjectSessionRecord[];
  sessionsReady?: boolean;
  listWidth: number;
  list: ReactNode;
  hideSessionList?: boolean;
  registerWorkspaceController?: boolean;
  createPanel?: ReactNode;
  projectName?: string;
  onRenameSession?: (
    session: KanbanProjectSessionRecord,
    name: string | null
  ) => Promise<void>;
  onArchiveSession?: (
    session: KanbanProjectSessionRecord
  ) => void | Promise<void>;
  onDeleteSession?: (
    session: KanbanProjectSessionRecord
  ) => void | Promise<void>;
  onApiReady?: (api: SessionCanvasApi) => void;
  onPresentIdsChange?: (sessionIds: string[]) => void;
  onWindowSessionIdsChange?: (sessionIds: string[]) => void;
  onCreateSession?: () => void;
  onCreateSessionWithExecutor?: (executor: string) => void;
  onSelectedSessionChange?: (session: {
    sessionId: string;
    workspaceId: string;
  }) => void;
}

export interface CanvasHistoryStack {
  past: SessionCanvasNode[][];
  future: SessionCanvasNode[][];
}

export type CanvasImportMode = 'recent' | 'project' | 'agent' | null;

export interface CanvasSelectionMenuState {
  x: number;
  y: number;
}

export interface CanvasBoardLifecycleHandlers {
  isDragActive: () => boolean;
  onBoardSwitched: () => void;
}
