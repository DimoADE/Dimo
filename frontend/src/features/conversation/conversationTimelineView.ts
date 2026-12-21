import { getInvokeErrorMessage, isCanceledError } from '@/lib/errors';
import type {
  AgentElicitationResponse,
  AgentPermissionResponse,
  AgentSessionConfigOption,
  AsyncTaskRecord,
  ConversationSessionGoal,
  DeliveryChannel,
  GoalControlReceipt,
  MessageTurn,
  SessionStats,
  SessionStatus,
  TimelineRow,
} from 'shared/types';
import { conversationApi } from './conversationApi';
import { AGENT_BINDING_LOAD_FAILURE_NOTICE_ROW_ID } from './sessionNoticeNeedsRebind';
import {
  conversationStoreReducer,
  sideRowsForEntry,
  timelineItemsForEntry,
  timelineTurnsForEntry,
  type ConversationSessionModesState,
  type ConversationStoreState,
  type ConversationTimelineItem,
  type ConversationTimelineTurn,
  type ResettableConversationRowOpBatch,
} from './conversationStore';

import { toBigIntSeq } from './timelineRegistryHelpers';

export function prefixHashOf(
  detail: { prefix_hash?: string | null } | null | undefined
): string | null {
  return detail?.prefix_hash ?? null;
}

export function orderPreDetailBatches(
  buffered: readonly ResettableConversationRowOpBatch[]
): ResettableConversationRowOpBatch[] {
  return buffered
    .map((item, index) => ({
      item,
      index,
      seq: toBigIntSeq(item.last_sequence, 0n),
      liveSeq: toBigIntSeq(item.live_sequence, 0n),
    }))
    .sort((left, right) => {
      if (left.seq !== right.seq) return left.seq < right.seq ? -1 : 1;
      if (left.liveSeq !== right.liveSeq) {
        return left.liveSeq < right.liveSeq ? -1 : 1;
      }
      return left.index - right.index;
    })
    .map((wrapped) => wrapped.item);
}

export const EMPTY_SESSION_MODES: ConversationSessionModesState = {
  current: null,
  modes: [],
};
export const EMPTY_CONFIG_OPTIONS: AgentSessionConfigOption[] = [];
export const EMPTY_ASYNC_TASKS: AsyncTaskRecord[] = [];

export const STREAM_QUEUE_CAP = 256;
export const SMALL_SEQUENCE_GAP_MAX = 256n;

export type Controller = {
  stopped: boolean;
  loadEpoch: number;
  preDetailBatches: ResettableConversationRowOpBatch[];
  pendingBatches: ResettableConversationRowOpBatch[];
  maxLiveSequenceSeen: bigint;
  flushFrame: number | null;
  flushTimer: number | null;
  loadingOlder: boolean;
  loadOlderPromise: Promise<void> | null;
  liveStarted: boolean;
  gapFetchedFor: bigint | null;
  unlistenEvents?: () => void;
  unlistenAgent?: () => void;
  unlistenOptimistic?: () => void;
  unlistenReconnect?: () => void;
  unsubscribeStore?: () => void;
};

export type Slot = {
  refs: number;
  surfaceRefs: number;
  bindReady: boolean;
  connecting: boolean;
  connectingSince: string | null;
  connectionStatus?: string;
  connectionSequence?: number;
  connectionId?: string;
  retiredConnectionIds?: Set<string>;
  bindGeneration?: number;
  reestablishGeneration?: number;
  keepalive?: () => void;
  controller: Controller | null;
};

export type ConversationTimelineView = {
  timeline: ConversationTimelineTurn[];
  items: ConversationTimelineItem[];
  sideRows: TimelineRow[];
  agentId: string | null;
  controlsAgentId: string | null;
  currentTurnId: string | null;
  steeringSupported: boolean;
  deliveryChannel: DeliveryChannel;
  forkSessionSupported: boolean;
  loading: boolean;
  error: string | null;
  lastSequence: bigint;
  sessionModes: ConversationSessionModesState;
  sessionConfigOptions: AgentSessionConfigOption[];
  sessionGoal: ConversationSessionGoal | null;
  asyncTasks: AsyncTaskRecord[];
  promptSuggestion: string | null;
  goalControl: (action: 'pause' | 'clear') => Promise<GoalControlReceipt>;
  stopAsyncTask: (taskId: string) => Promise<boolean>;
  clearPromptSuggestion: () => void;
  sendOptimisticTurn: (turn: MessageTurn) => void;
  removeOptimisticTurn: (turnId: string) => void;
  refresh: () => void;
  resetAndReload: () => Promise<void>;
  reconnectAndReload: () => Promise<boolean>;
  rebindAndReload: () => Promise<boolean>;
  cancel: (reason?: string) => Promise<void>;
  respondPermission: (
    permissionId: string,
    response: AgentPermissionResponse
  ) => Promise<void>;
  respondQuestion: (
    questionId: string,
    response: AgentElicitationResponse
  ) => Promise<void>;
  hasEarlier: boolean;
  loadOlder: () => Promise<void>;
  olderTurnsPrependEpoch: number;
  userTurnsBeforeOffset: number;
  sessionBindReady: boolean;
  connecting: boolean;
  connectingSince: string | null;
  handoffPending: boolean;
};

export type PendingEngineHandoff = {
  token: number;
  targetAgentId: string;
  targetAgentKey: string;
  startedAt: string;
};


export type ConversationSessionFacts = {
  sessionId: string | null;
  hasDetail: boolean;
  error: string | null;
  title: string | null;
  status: SessionStatus | null;
  agentId: string | null;
  model: string | null;
  acpSessionId: string | null;
  externalSessionId: string | null;
  turnInFlight: boolean;
  sessionStats: SessionStats | null;
  truncated: boolean;
  loading: boolean;
};

export const EMPTY_SESSION_FACTS: ConversationSessionFacts = {
  sessionId: null,
  hasDetail: false,
  error: null,
  title: null,
  status: null,
  agentId: null,
  model: null,
  acpSessionId: null,
  externalSessionId: null,
  turnInFlight: false,
  sessionStats: null,
  truncated: false,
  loading: false,
};


export const EMPTY_VIEW: ConversationTimelineView = {
  timeline: [],
  items: [],
  sideRows: [],
  agentId: null,
  controlsAgentId: null,
  currentTurnId: null,
  steeringSupported: false,
  deliveryChannel: 'none',
  forkSessionSupported: false,
  loading: false,
  error: null,
  lastSequence: 0n,
  sessionModes: EMPTY_SESSION_MODES,
  sessionConfigOptions: EMPTY_CONFIG_OPTIONS,
  sessionGoal: null,
  asyncTasks: EMPTY_ASYNC_TASKS,
  promptSuggestion: null,
  goalControl: () =>
    Promise.resolve({
      action: 'clear',
      method: '_session/goal',
      should_interrupt_turn: false,
    }),
  stopAsyncTask: () => Promise.resolve(false),
  clearPromptSuggestion: () => undefined,
  sendOptimisticTurn: () => undefined,
  removeOptimisticTurn: () => undefined,
  refresh: () => undefined,
  resetAndReload: () => Promise.resolve(),
  reconnectAndReload: () => Promise.resolve(false),
  rebindAndReload: () => Promise.resolve(false),
  cancel: () => Promise.resolve(),
  respondPermission: () => Promise.resolve(),
  respondQuestion: () => Promise.resolve(),
  hasEarlier: false,
  loadOlder: () => Promise.resolve(),
  olderTurnsPrependEpoch: 0,
  userTurnsBeforeOffset: 0,
  sessionBindReady: false,
  connecting: false,
  connectingSince: null,
  handoffPending: false,
};


export function timelineTurnInFlight(rows: TimelineRow[] | undefined): boolean {
  return (rows ?? []).some(
    (row) =>
      row.row.kind === 'message_turn' &&
      (row.row.phase === 'streaming' || row.row.phase === 'optimistic')
  );
}

export function buildSessionFacts(
  conversationId: string,
  entry: ConversationStoreState['byConversationId'][string] | undefined
): ConversationSessionFacts {
  const summary = entry?.detail?.summary;
  return {
    sessionId: conversationId,
    hasDetail: Boolean(entry?.detail),
    error: entry?.error ?? null,
    title: summary?.title ?? null,
    status: summary?.status ?? null,
    agentId: summary?.agent_id ?? null,
    model: summary?.model ?? null,
    acpSessionId: entry?.detail?.active_binding?.acp_session_id ?? null,
    externalSessionId: summary?.external_session_id ?? null,
    turnInFlight:
      Boolean(entry?.detail?.in_flight_user_turn_id) ||
      (entry?.optimisticTurns.length ?? 0) > 0 ||
      timelineTurnInFlight(entry?.rows),
    sessionStats: entry?.detail?.session_stats ?? null,
    truncated: Boolean(entry?.olderCursor),
    loading: entry?.loading ?? false,
  };
}

export function areSessionFactsEqual(
  a: ConversationSessionFacts,
  b: ConversationSessionFacts
): boolean {
  return (
    a.sessionId === b.sessionId &&
    a.hasDetail === b.hasDetail &&
    a.error === b.error &&
    a.title === b.title &&
    a.status === b.status &&
    a.agentId === b.agentId &&
    a.model === b.model &&
    a.acpSessionId === b.acpSessionId &&
    a.externalSessionId === b.externalSessionId &&
    a.turnInFlight === b.turnInFlight &&
    a.sessionStats === b.sessionStats &&
    a.truncated === b.truncated &&
    a.loading === b.loading
  );
}


export interface BuildTimelineViewCallbacks {
  getSlot: (conversationId: string) => Slot | undefined;
  dispatch: (action: Parameters<typeof conversationStoreReducer>[1]) => void;
  applyOptimisticTurnAdd: (conversationId: string, turn: MessageTurn) => void;
  loadDetail: (conversationId: string, controller: Controller) => Promise<void>;
  resetAndReload: (conversationId: string) => Promise<void>;
  reconnectAndReload: (conversationId: string) => Promise<boolean>;
  rebindAndReload: (conversationId: string) => Promise<boolean>;
  loadOlder: (conversationId: string) => Promise<void>;
}

type TimelineViewActions = Pick<
  ConversationTimelineView,
  | 'goalControl'
  | 'stopAsyncTask'
  | 'clearPromptSuggestion'
  | 'sendOptimisticTurn'
  | 'removeOptimisticTurn'
  | 'refresh'
  | 'resetAndReload'
  | 'reconnectAndReload'
  | 'rebindAndReload'
  | 'cancel'
  | 'respondPermission'
  | 'respondQuestion'
  | 'loadOlder'
>;

type CachedTimelineViewActions = {
  callbacksRef: { current: BuildTimelineViewCallbacks };
  actions: TimelineViewActions;
};

const MAX_CACHED_CONVERSATION_ACTIONS = 256;
const cachedTimelineActionsByConversationId = new Map<
  string,
  CachedTimelineViewActions
>();

function getStableTimelineViewActions(
  conversationId: string,
  callbacks: BuildTimelineViewCallbacks
): TimelineViewActions {
  const existing = cachedTimelineActionsByConversationId.get(conversationId);
  if (existing) {
    existing.callbacksRef.current = callbacks;
    cachedTimelineActionsByConversationId.delete(conversationId);
    cachedTimelineActionsByConversationId.set(conversationId, existing);
    return existing.actions;
  }

  const callbacksRef = { current: callbacks };
  const actions: TimelineViewActions = {
    goalControl: (action) =>
      conversationApi.goalControl(conversationId, action),
    stopAsyncTask: async (taskId) => {
      const res = await conversationApi.stopAsyncTask(conversationId, taskId);
      return Boolean(res?.stopped);
    },
    clearPromptSuggestion: () => {
      callbacksRef.current.dispatch({
        type: 'clear_prompt_suggestion',
        conversationId,
      });
    },
    sendOptimisticTurn: (turn) => {
      callbacksRef.current.applyOptimisticTurnAdd(conversationId, turn);
    },
    removeOptimisticTurn: (turnId) => {
      callbacksRef.current.dispatch({
        type: 'remove_optimistic_turn',
        conversationId,
        turnId,
      });
    },
    refresh: () => {
      const controller =
        callbacksRef.current.getSlot(conversationId)?.controller;
      if (controller) {
        void callbacksRef.current.loadDetail(conversationId, controller);
      }
    },
    resetAndReload: () => callbacksRef.current.resetAndReload(conversationId),
    reconnectAndReload: () =>
      callbacksRef.current.reconnectAndReload(conversationId),
    rebindAndReload: () => callbacksRef.current.rebindAndReload(conversationId),
    cancel: (reason) => conversationApi.cancel({ conversationId, reason }),
    respondPermission: (permissionId, response) =>
      conversationApi.respondPermission({
        conversationId,
        permissionId,
        response,
      }),
    respondQuestion: (questionId, response) =>
      conversationApi.respondQuestion({
        conversationId,
        questionId,
        response,
      }),
    loadOlder: () => callbacksRef.current.loadOlder(conversationId),
  };

  if (
    cachedTimelineActionsByConversationId.size >=
    MAX_CACHED_CONVERSATION_ACTIONS
  ) {
    const oldestKey = cachedTimelineActionsByConversationId.keys().next().value;
    if (oldestKey !== undefined) {
      cachedTimelineActionsByConversationId.delete(oldestKey);
    }
  }
  cachedTimelineActionsByConversationId.set(conversationId, {
    callbacksRef,
    actions,
  });
  return actions;
}

export function buildConversationTimelineView(
  conversationId: string,
  entry: ConversationStoreState['byConversationId'][string] | undefined,
  bindReady: boolean,
  slotConnecting: boolean,
  slotConnectingSince: string | null,
  handoffPending: boolean,
  callbacks: BuildTimelineViewCallbacks
): ConversationTimelineView {
  const timeline = timelineTurnsForEntry(entry ?? null);
  const sideRows = sideRowsForEntry(entry ?? null);
  const items = timelineItemsForEntry(
    entry ?? null,
    undefined,
    timeline,
    sideRows
  );
  const hasDetail = Boolean(entry?.detail);
  const isConnecting =
    handoffPending ||
    (hasDetail &&
      Boolean(entry?.detail?.summary.workspace_id) &&
      !bindReady &&
      slotConnecting &&
      !['failed', 'disconnected'].includes(
        callbacks.getSlot(conversationId)?.connectionStatus ?? ''
      ) &&
      !entry?.error &&
      !(entry?.rows ?? []).some(
        (row) => row.row_id === AGENT_BINDING_LOAD_FAILURE_NOTICE_ROW_ID
      ));
  const actions = getStableTimelineViewActions(conversationId, callbacks);
  return {
    timeline,
    items,
    sideRows,
    agentId: entry?.detail?.summary.agent_id ?? null,
    controlsAgentId: entry?.controlsAgentId ?? null,
    currentTurnId: entry?.currentTurnId ?? null,
    steeringSupported: Boolean(
      entry?.detail?.active_binding?.capabilities.steering
    ),
    deliveryChannel:
      entry?.detail?.active_binding?.capabilities.delivery_channel ?? 'none',
    forkSessionSupported: Boolean(
      entry?.detail?.active_binding?.capabilities.fork_session
    ),
    loading: entry?.loading ?? false,
    error: entry?.error ?? null,
    lastSequence: entry?.lastSequence ?? 0n,
    sessionModes: entry?.sessionModes ?? EMPTY_SESSION_MODES,
    sessionConfigOptions: entry?.sessionConfigOptions ?? EMPTY_CONFIG_OPTIONS,
    sessionGoal: entry?.sessionGoal ?? null,
    asyncTasks: entry?.asyncTasks ?? EMPTY_ASYNC_TASKS,
    promptSuggestion: entry?.promptSuggestion ?? null,
    ...actions,
    hasEarlier: Boolean(entry?.olderCursor),
    olderTurnsPrependEpoch: entry?.olderTurnsPrependEpoch ?? 0,
    userTurnsBeforeOffset: entry?.userTurnsBeforeOffset ?? 0,
    sessionBindReady: bindReady,
    connecting: isConnecting,
    connectingSince: isConnecting ? slotConnectingSince : null,
    handoffPending,
  };
}

export function conversationLoadError(error: unknown): string | null {
  if (isCanceledError(error)) return null;
  return getInvokeErrorMessage(error);
}

