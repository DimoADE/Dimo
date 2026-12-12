import { getInvokeErrorMessage } from '@/lib/errors';
import { getBackendTransport } from '@/lib/transport/transportRegistry';
import {
  onWebTransportReconnected,
  WebTransport,
} from '@/lib/transport/webTransport';
import type {
  AgentSessionControlsSnapshot,
  AsyncTaskRecord,
  ConversationActiveBinding,
  ConversationRowOp,
  ConversationSessionGoal,
  MessageTurn,
} from 'shared/types';
import { listenToAgentEvents } from '@/features/agents/events';
import { conversationApi } from './conversationApi';
import { nextOlderTimelinePage } from './timelinePaging';
import { retainConversationKeepalive } from './conversationKeepalive';
import { listenToConversationEvents } from './events';
import {
  acknowledgeOptimisticConversationTurn,
  clearBufferedOptimisticConversationTurnsForTests,
  consumeBufferedOptimisticConversationTurns,
  subscribeToOptimisticConversationTurns,
} from './optimisticTurnEvents';
import {
  conversationStoreReducer,
  emptyConversationStoreState,
  normalizeAgentIdentity,
  type ConversationStoreState,
  type ResettableConversationRowOpBatch,
} from './conversationStore';
import {
  STREAM_FLUSH_BLOCK_CHARS,
  STREAM_FLUSH_CHARS_PER_FRAME,
  STREAM_FLUSH_FRAME_MS,
  STREAM_FLUSH_MAX_MS,
  coalescePendingRowOpBatches,
  hasTerminalTurnOp,
  isPureAppendBatch,
  isResetBatch,
  liveConversationChars,
  normalizeGapPage,
  parkEntryWindowRows,
  streamFlushDelayMs,
  toBigIntSeq,
} from './timelineRegistryHelpers';

export {
  STREAM_FLUSH_BLOCK_CHARS,
  STREAM_FLUSH_CHARS_PER_FRAME,
  STREAM_FLUSH_FRAME_MS,
  STREAM_FLUSH_MAX_MS,
  isPureAppendBatch,
  liveConversationChars,
  streamFlushDelayMs,
};

import {
  EMPTY_ASYNC_TASKS,
  EMPTY_CONFIG_OPTIONS,
  EMPTY_SESSION_FACTS,
  EMPTY_SESSION_MODES,
  EMPTY_VIEW,
  SMALL_SEQUENCE_GAP_MAX,
  STREAM_QUEUE_CAP,
  areSessionFactsEqual,
  buildConversationTimelineView,
  buildSessionFacts,
  conversationLoadError,
  orderPreDetailBatches,
  prefixHashOf,
  type Controller,
  type ConversationSessionFacts,
  type ConversationTimelineView,
  type PendingEngineHandoff,
  type Slot,
} from './conversationTimelineView';

export type { ConversationSessionFacts, ConversationTimelineView };

const listeners = new Set<() => void>();
const listenersByConversation = new Map<string, Set<() => void>>();
const slots = new Map<string, Slot>();
const pendingEngineHandoffs = new Map<string, PendingEngineHandoff>();
let nextEngineHandoffToken = 1;
const viewCache = new Map<
  string,
  {
    entry: ConversationStoreState['byConversationId'][string] | undefined;
    bindReady: boolean;
    connecting: boolean;
    connectingSince: string | null;
    handoffPending: boolean;
    connectionStatus?: string;
    view: ConversationTimelineView;
  }
>();

const factsCache = new Map<
  string,
  {
    entry: ConversationStoreState['byConversationId'][string] | undefined;
    facts: ConversationSessionFacts;
  }
>();

let state: ConversationStoreState = emptyConversationStoreState;

function setSlotConnecting(
  slot: Slot,
  next: boolean,
  options?: { resetSince?: boolean }
): void {
  slot.connecting = next;
  if (next) {
    if (options?.resetSince || !slot.connectingSince) {
      slot.connectingSince = new Date().toISOString();
    }
  } else {
    slot.connectingSince = null;
  }
}

function notify(conversationId?: string): void {
  if (conversationId) {
    const scoped = listenersByConversation.get(conversationId);
    if (scoped) {
      for (const listener of scoped) listener();
    }
  } else {
    for (const scoped of listenersByConversation.values()) {
      for (const listener of scoped) listener();
    }
  }
  for (const listener of listeners) listener();
}

function actionConversationId(
  action: Parameters<typeof conversationStoreReducer>[1]
): string | undefined {
  return action.type === 'row_ops'
    ? action.batch.conversation_id
    : action.conversationId;
}

function dispatch(
  action: Parameters<typeof conversationStoreReducer>[1]
): void {
  state = conversationStoreReducer(state, action);
  notify(actionConversationId(action));
}

export function subscribeConversationTimeline(
  listener: () => void,
  conversationId?: string | null
): () => void {
  if (conversationId) {
    let bucket = listenersByConversation.get(conversationId);
    if (!bucket) {
      bucket = new Set();
      listenersByConversation.set(conversationId, bucket);
    }
    bucket.add(listener);
    return () => {
      const current = listenersByConversation.get(conversationId);
      if (!current) return;
      current.delete(listener);
      if (current.size === 0) {
        listenersByConversation.delete(conversationId);
      }
    };
  }
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export type StoredConversationPersona = {
  name: string;
  team_name?: string | null;
  summary?: string | null;
  agent_name: string;
};

export function getConversationPersona(
  conversationId: string | null
): StoredConversationPersona | null {
  if (!conversationId) return null;
  const detail = state.byConversationId[conversationId]?.detail;
  if (!detail) return null;
  const persona = (detail as { persona?: StoredConversationPersona | null })
    .persona;
  if (!persona || typeof persona.name !== 'string' || !persona.name.trim()) {
    return null;
  }
  return persona;
}

export function getConversationSessionGoal(
  conversationId: string | null
): ConversationSessionGoal | null {
  if (!conversationId) return null;
  return state.byConversationId[conversationId]?.sessionGoal ?? null;
}

export function getConversationActiveBinding(
  conversationId: string | null
): ConversationActiveBinding | null {
  if (!conversationId) return null;
  return state.byConversationId[conversationId]?.detail?.active_binding ?? null;
}

export function getConversationAsyncTasks(
  conversationId: string | null
): AsyncTaskRecord[] {
  if (!conversationId) return EMPTY_ASYNC_TASKS;
  return (
    state.byConversationId[conversationId]?.asyncTasks ?? EMPTY_ASYNC_TASKS
  );
}

export function getConversationBindReady(
  conversationId: string | null
): boolean {
  if (!conversationId) return false;
  return slots.get(conversationId)?.bindReady ?? false;
}

export function getConversationHandoffPending(
  conversationId: string | null | undefined
): boolean {
  const id = conversationId?.trim();
  if (!id) return false;
  return pendingEngineHandoffs.has(id);
}

export function getConversationControlsAgentId(
  conversationId: string | null | undefined
): string | null {
  const id = conversationId?.trim();
  if (!id) return null;
  return state.byConversationId[id]?.controlsAgentId ?? null;
}

export function getConversationWorkspaceId(
  conversationId: string | null
): string | null {
  const id = conversationId?.trim();
  if (!id) return null;
  return state.byConversationId[id]?.detail?.summary.workspace_id ?? null;
}

export function getConversationPromptSuggestion(
  conversationId: string | null
): string | null {
  if (!conversationId) return null;
  return state.byConversationId[conversationId]?.promptSuggestion ?? null;
}

export function clearConversationPromptSuggestion(
  conversationId: string | null
): void {
  if (!conversationId) return;
  dispatch({ type: 'clear_prompt_suggestion', conversationId });
}


export function beginConversationEngineHandoff(
  conversationId: string | null | undefined,
  nextAgentId: string | null | undefined,
  options?: { forceInvalidate?: boolean }
): number | null {
  const id = conversationId?.trim();
  const normalized = nextAgentId?.trim();
  if (!id || !normalized) return null;
  const targetAgentKey = normalizeAgentIdentity(normalized) ?? '';
  const token = nextEngineHandoffToken++;
  pendingEngineHandoffs.set(id, {
    token,
    targetAgentId: normalized,
    targetAgentKey,
    startedAt: new Date().toISOString(),
  });
  const existingSlot = slots.get(id);
  if (existingSlot) {
    existingSlot.reestablishGeneration =
      (existingSlot.reestablishGeneration ?? 0) + 1;
  }
  syncConversationSelectedAgent(id, normalized, {
    deferBind: true,
    forceInvalidate: options?.forceInvalidate ?? true,
  });
  return token;
}

export function completeConversationEngineHandoff(
  conversationId: string | null | undefined,
  token?: number | null
): void {
  const id = conversationId?.trim();
  if (!id) return;
  const currentPending = pendingEngineHandoffs.get(id);
  if (token != null && currentPending && currentPending.token !== token) {
    return;
  }
  pendingEngineHandoffs.delete(id);
  const slot = slots.get(id);
  if (slot) {
    slot.bindReady = slot.refs > 0;
    setSlotConnecting(slot, false);
  }
  viewCache.delete(id);
  notify(id);
}

export function cancelConversationEngineHandoff(
  conversationId: string | null | undefined,
  rollbackAgentId?: string | null,
  token?: number | null
): void {
  const id = conversationId?.trim();
  if (!id) return;
  const currentPending = pendingEngineHandoffs.get(id);
  if (token != null && currentPending && currentPending.token !== token) {
    return;
  }
  pendingEngineHandoffs.delete(id);
  if (rollbackAgentId?.trim()) {
    syncConversationSelectedAgent(id, rollbackAgentId, {
      deferBind: false,
      forceInvalidate: true,
    });
    return;
  }
  const slot = slots.get(id);
  if (slot) {
    slot.bindReady = slot.refs > 0;
    setSlotConnecting(slot, false);
  }
  viewCache.delete(id);
  notify(id);
}

export function syncConversationSelectedAgent(
  conversationId: string | null | undefined,
  nextAgentId: string | null | undefined,
  options?: {
    deferBind?: boolean;
    forceInvalidate?: boolean;
  }
): void {
  const id = conversationId?.trim();
  const normalized = nextAgentId?.trim();
  if (!id || !normalized) return;
  const entry = state.byConversationId[id];
  const deferBind = Boolean(
    options?.deferBind || pendingEngineHandoffs.has(id)
  );
  const forceInvalidate = Boolean(options?.forceInvalidate);
  if (!entry?.detail) {
    if (forceInvalidate || deferBind) {
      const slot = slots.get(id);
      if (slot) {
        if (slot.connectionId) {
          (slot.retiredConnectionIds ??= new Set()).add(slot.connectionId);
          slot.connectionId = undefined;
        }
        slot.connectionSequence = undefined;
        slot.connectionStatus = undefined;
        slot.keepalive?.();
        slot.keepalive = undefined;
        slot.bindReady = !deferBind && slot.refs > 0;
        setSlotConnecting(slot, deferBind, { resetSince: deferBind });
        slot.bindGeneration = (slot.bindGeneration ?? 0) + 1;
      }
      viewCache.delete(id);
      notify(id);
    }
    return;
  }
  const prevKey =
    normalizeAgentIdentity(
      entry.detail.summary.agent_id ??
        entry.detail.active_binding?.agent_type ??
        entry.controlsAgentId
    ) ?? '';
  const nextKey = normalizeAgentIdentity(normalized) ?? '';
  const controlsMismatch = Boolean(
    entry.controlsAgentId && entry.controlsAgentId !== nextKey
  );
  const agentChanged = prevKey !== nextKey || controlsMismatch;
  const changed = agentChanged || forceInvalidate;
  if (!changed && entry.detail.summary.agent_id === normalized) return;
  const activeBindingMatchesNext =
    !forceInvalidate &&
    normalizeAgentIdentity(entry.detail.active_binding?.agent_type) === nextKey;
  state = {
    ...state,
    byConversationId: {
      ...state.byConversationId,
      [id]: {
        ...entry,
        detail: {
          ...entry.detail,
          active_binding: activeBindingMatchesNext
            ? entry.detail.active_binding
            : null,
          summary: {
            ...entry.detail.summary,
            agent_id: normalized,
            ...(changed ? { model: null, external_session_id: null } : {}),
          },
        },
        ...(changed
          ? {
              controlsAgentId: nextKey || null,
              sessionModes: EMPTY_SESSION_MODES,
              sessionConfigOptions: EMPTY_CONFIG_OPTIONS,
              availableCommands: null,
            }
          : {}),
      },
    },
  };
  if (changed) {
    const slot = slots.get(id);
    if (slot) {
      if (slot.connectionId) {
        (slot.retiredConnectionIds ??= new Set()).add(slot.connectionId);
        slot.connectionId = undefined;
      }
      slot.connectionSequence = undefined;
      slot.connectionStatus = undefined;
      slot.bindReady = !deferBind && slot.refs > 0;
      setSlotConnecting(slot, deferBind, { resetSince: deferBind });
      slot.bindGeneration = (slot.bindGeneration ?? 0) + 1;
      slot.keepalive?.();
      slot.keepalive = undefined;
    }
  }
  viewCache.delete(id);
  factsCache.delete(id);
  notify(id);
}

/** Stable snapshot for the session-details panel. Does not retain or refresh. */
export function getConversationSessionFacts(
  conversationId: string | null
): ConversationSessionFacts {
  if (!conversationId) return EMPTY_SESSION_FACTS;
  const entry = state.byConversationId[conversationId];
  const cached = factsCache.get(conversationId);
  if (cached && cached.entry === entry) return cached.facts;
  const facts = buildSessionFacts(conversationId, entry);
  if (cached && areSessionFactsEqual(cached.facts, facts)) {
    cached.entry = entry;
    return cached.facts;
  }
  factsCache.set(conversationId, { entry, facts });
  return facts;
}

export function getConversationTimelineView(
  conversationId: string | null
): ConversationTimelineView {
  if (!conversationId) return EMPTY_VIEW;
  const entry = state.byConversationId[conversationId];
  const slot = slots.get(conversationId);
  const bindReady = slot?.bindReady ?? false;
  const pendingHandoff = pendingEngineHandoffs.get(conversationId);
  const handoffPending = Boolean(pendingHandoff);
  const connecting = Boolean(handoffPending || slot?.connecting);
  const connectingSince = connecting
    ? (slot?.connectingSince ?? pendingHandoff?.startedAt ?? null)
    : null;
  const connectionStatus = slot?.connectionStatus;
  const cached = viewCache.get(conversationId);
  if (
    cached &&
    cached.entry === entry &&
    cached.bindReady === bindReady &&
    cached.connecting === connecting &&
    cached.connectingSince === connectingSince &&
    cached.handoffPending === handoffPending &&
    cached.connectionStatus === connectionStatus
  ) {
    return cached.view;
  }
  const view = buildView(
    conversationId,
    entry,
    bindReady,
    connecting,
    connectingSince,
    handoffPending
  );
  viewCache.set(conversationId, {
    entry,
    bindReady,
    connecting,
    connectingSince,
    handoffPending,
    connectionStatus,
    view,
  });
  return view;
}

const MAX_INACTIVE_CACHED_CONVERSATIONS = 24;
const inactiveConversationLru: string[] = [];

function unmarkInactiveConversation(conversationId: string): void {
  const index = inactiveConversationLru.indexOf(conversationId);
  if (index >= 0) {
    inactiveConversationLru.splice(index, 1);
  }
}

function parkInactiveConversation(conversationId: string): void {
  const entry = state.byConversationId[conversationId];
  viewCache.delete(conversationId);
  factsCache.delete(conversationId);
  if (!entry?.detail) {
    unmarkInactiveConversation(conversationId);
    dispatch({ type: 'reset', conversationId });
    return;
  }
  state = {
    ...state,
    byConversationId: {
      ...state.byConversationId,
      [conversationId]: parkEntryWindowRows(entry),
    },
  };
  unmarkInactiveConversation(conversationId);
  inactiveConversationLru.push(conversationId);
  while (inactiveConversationLru.length > MAX_INACTIVE_CACHED_CONVERSATIONS) {
    const evictedId = inactiveConversationLru.shift();
    if (!evictedId) break;
    const evictedSlot = slots.get(evictedId);
    if (evictedSlot && (evictedSlot.refs > 0 || evictedSlot.surfaceRefs > 0)) {
      continue;
    }
    viewCache.delete(evictedId);
    factsCache.delete(evictedId);
    dispatch({ type: 'reset', conversationId: evictedId });
  }
}

function createSlot(): Slot {
  return {
    refs: 0,
    surfaceRefs: 0,
    bindReady: false,
    connecting: false,
    connectingSince: null,
    controller: null,
  };
}

export function retainConversationSurface(conversationId: string): () => void {
  unmarkInactiveConversation(conversationId);
  let slot = slots.get(conversationId);
  if (!slot) {
    slot = createSlot();
    slots.set(conversationId, slot);
  }
  slot.surfaceRefs += 1;
  let released = false;
  return () => {
    if (released) return;
    released = true;
    releaseConversationSurface(conversationId);
  };
}

export function retainConversationTimeline(conversationId: string): () => void {
  unmarkInactiveConversation(conversationId);
  let slot = slots.get(conversationId);
  if (!slot) {
    slot = createSlot();
    slots.set(conversationId, slot);
  }
  slot.refs += 1;
  if (slot.refs === 1) {
    startController(conversationId, slot);
  } else if (slot.connectionStatus === 'ready') {
    startKeepalive(conversationId, slot);
  }
  let released = false;
  return () => {
    if (released) return;
    released = true;
    releaseConversationTimeline(conversationId);
  };
}

export function resetConversationTimelineRegistryForTests(): void {
  for (const slot of slots.values()) stopController(slot);
  slots.clear();
  pendingEngineHandoffs.clear();
  nextEngineHandoffToken = 1;
  inactiveConversationLru.length = 0;
  viewCache.clear();
  factsCache.clear();
  state = emptyConversationStoreState;
  listeners.clear();
  listenersByConversation.clear();
  clearBufferedOptimisticConversationTurnsForTests();
}

function releaseConversationTimeline(conversationId: string): void {
  const slot = slots.get(conversationId);
  if (!slot) return;
  slot.refs = Math.max(0, slot.refs - 1);
  if (slot.refs > 0) return;
  stopController(slot);
  notify(conversationId);
  if (slot.surfaceRefs > 0) return;
  slots.delete(conversationId);
  parkInactiveConversation(conversationId);
}

function releaseConversationSurface(conversationId: string): void {
  const slot = slots.get(conversationId);
  if (!slot) return;
  slot.surfaceRefs = Math.max(0, slot.surfaceRefs - 1);
  if (slot.refs > 0 || slot.surfaceRefs > 0) return;
  stopController(slot);
  slots.delete(conversationId);
  parkInactiveConversation(conversationId);
}

function applyOptimisticTurnAdd(
  conversationId: string,
  turn: MessageTurn
): void {
  acknowledgeOptimisticConversationTurn(conversationId, turn.id);
  const existing = state.byConversationId[conversationId]?.optimisticTurns;
  if (existing?.some((item) => item.id === turn.id)) return;
  dispatch({ type: 'optimistic_turn', conversationId, turn });
}

function startController(conversationId: string, slot: Slot): void {
  const controller: Controller = {
    stopped: false,
    loadEpoch: 0,
    preDetailBatches: [],
    pendingBatches: [],
    maxLiveSequenceSeen: 0n,
    flushFrame: null,
    flushTimer: null,
    loadingOlder: false,
    loadOlderPromise: null,
    liveStarted: false,
    gapFetchedFor: null,
  };
  slot.controller = controller;
  const handoffPending = pendingEngineHandoffs.has(conversationId);
  slot.bindReady = !handoffPending;
  setSlotConnecting(slot, handoffPending);
  controller.unlistenOptimistic = subscribeToOptimisticConversationTurns(
    (event) => {
      if (controller.stopped || event.conversationId !== conversationId) return;
      if (event.type === 'add') {
        applyOptimisticTurnAdd(event.conversationId, event.turn);
        return;
      }
      dispatch({
        type: 'remove_optimistic_turn',
        conversationId: event.conversationId,
        turnId: event.turnId,
      });
    }
  );
  for (const bufferedTurn of consumeBufferedOptimisticConversationTurns(
    conversationId
  )) {
    applyOptimisticTurnAdd(conversationId, bufferedTurn);
  }
  void listenToAgentEvents((envelope) => {
    if (controller.stopped || envelope.session_id !== conversationId) return;
    const current = slots.get(conversationId);
    if (!current || current.refs <= 0) return;
    let connectionChanged = false;
    if (
      envelope.event.kind === 'session_bind_ready' ||
      envelope.event.kind === 'connection_status_changed' ||
      envelope.event.kind === 'session_created'
    ) {
      const incomingConnectionId = envelope.connection_id;
      if (incomingConnectionId) {
        if (current.retiredConnectionIds?.has(incomingConnectionId)) return;
        if (
          current.connectionId &&
          current.connectionId !== incomingConnectionId
        ) {
          (current.retiredConnectionIds ??= new Set()).add(
            current.connectionId
          );
          current.connectionId = incomingConnectionId;
          current.connectionSequence = undefined;
          current.bindGeneration = (current.bindGeneration ?? 0) + 1;
          current.bindReady = false;
          setSlotConnecting(current, true, { resetSince: true });
          current.keepalive?.();
          current.keepalive = undefined;
          connectionChanged = true;
        } else if (!current.connectionId) {
          current.connectionId = incomingConnectionId;
        }
      }
      if (
        current.connectionSequence != null &&
        envelope.sequence != null &&
        envelope.sequence <= current.connectionSequence
      )
        return;
      if (envelope.sequence != null)
        current.connectionSequence = envelope.sequence;
    }
    if (envelope.event.kind === 'session_bind_ready') {
      if (pendingEngineHandoffs.has(conversationId)) {
        return;
      }
      current.bindGeneration = (current.bindGeneration ?? 0) + 1;
      setSlotConnecting(current, false);
      current.connectionStatus = 'ready';
      current.bindReady = true;
      if (current.controller)
        void loadDetail(conversationId, current.controller);
      notify(conversationId);
      startKeepalive(conversationId, current);
      return;
    }
    if (
      (envelope.event.kind === 'session_created' &&
        envelope.event.snapshot?.status === 'creating') ||
      (envelope.event.kind === 'connection_status_changed' &&
        envelope.event.snapshot.status !== 'ready')
    ) {
      const nextStatus: string =
        envelope.event.kind === 'connection_status_changed'
          ? envelope.event.snapshot.status
          : 'connecting';
      current.connectionStatus = nextStatus;
      setSlotConnecting(
        current,
        nextStatus === 'connecting' || nextStatus === 'recovering'
      );
      current.bindReady =
        nextStatus === 'closed' || nextStatus === 'disconnected'
          ? !pendingEngineHandoffs.has(conversationId)
          : false;
      current.bindGeneration = (current.bindGeneration ?? 0) + 1;
      current.keepalive?.();
      current.keepalive = undefined;
      notify(conversationId);
      return;
    }
    if (envelope.event.kind === 'connection_status_changed') {
      current.connectionStatus = envelope.event.snapshot.status;
      setSlotConnecting(current, false);
      current.bindReady = !pendingEngineHandoffs.has(conversationId);
      startKeepalive(conversationId, current);
      notify(conversationId);
      return;
    }
    if (connectionChanged) {
      const nextStatus: string =
        envelope.event.kind === 'session_created' &&
        envelope.event.snapshot?.status === 'ready'
          ? 'ready'
          : 'connecting';
      current.connectionStatus = nextStatus;
      setSlotConnecting(
        current,
        nextStatus === 'connecting' || nextStatus === 'recovering'
      );
      notify(conversationId);
    }
  }).then((unsubscribe) => {
    if (controller.stopped) {
      unsubscribe();
      return;
    }
    controller.unlistenAgent = unsubscribe;
  });
  controller.unsubscribeStore = subscribeConversationTimeline(() => {
    watchGap(conversationId, controller);
  }, conversationId);
  const handleTransportReconnect = () => {
    reconcileConversationAfterReconnect(conversationId, controller);
  };
  const unsubGlobalReconnect = onWebTransportReconnected(
    handleTransportReconnect
  );
  let unsubTransportReconnect: (() => void) | undefined;
  const currentTransport = getBackendTransport() as {
    onReconnected?: (listener: () => void) => () => void;
  };
  if (
    !(currentTransport instanceof WebTransport) &&
    typeof currentTransport.onReconnected === 'function'
  ) {
    unsubTransportReconnect = currentTransport.onReconnected(
      handleTransportReconnect
    );
  }
  controller.unlistenReconnect = () => {
    unsubGlobalReconnect();
    unsubTransportReconnect?.();
  };
  void loadDetail(conversationId, controller);
}

function reconcileConversationAfterReconnect(
  conversationId: string,
  controller: Controller
): void {
  if (controller.stopped) return;
  const slot = slots.get(conversationId);
  if (!slot || slot.refs <= 0) return;
  if (controller.pendingBatches.length > 0) {
    flushPendingBatches(conversationId, controller);
  }
  const entry = state.byConversationId[conversationId];
  if (entry?.gap?.kind === 'gap') {
    watchGap(conversationId, controller);
    return;
  }
  // Always refresh authoritative detail on WebSocket reconnect so turns that
  // settled, failed, or requested permission during the disconnect immediately
  // reconcile instead of remaining stuck in `streaming` / `optimistic`.
  void loadDetail(conversationId, controller);
}

function cancelScheduledFlush(controller: Controller): void {
  if (controller.flushFrame != null) {
    cancelAnimationFrame(controller.flushFrame);
    controller.flushFrame = null;
  }
  if (controller.flushTimer != null) {
    window.clearTimeout(controller.flushTimer);
    controller.flushTimer = null;
  }
}

function stopController(slot: Slot): void {
  const controller = slot.controller;
  slot.keepalive?.();
  slot.keepalive = undefined;
  slot.bindReady = false;
  setSlotConnecting(slot, false);
  slot.connectionStatus = undefined;
  slot.connectionSequence = undefined;
  slot.connectionId = undefined;
  slot.retiredConnectionIds = undefined;
  if (!controller) return;
  controller.stopped = true;
  controller.loadEpoch += 1;
  cancelScheduledFlush(controller);
  controller.preDetailBatches = [];
  controller.pendingBatches = [];
  controller.unlistenEvents?.();
  controller.unlistenAgent?.();
  controller.unlistenOptimistic?.();
  controller.unlistenReconnect?.();
  controller.unsubscribeStore?.();
  slot.controller = null;
}

const TAIL_TURNS = 120;

function replayPreDetailBatches(
  conversationId: string,
  controller: Controller,
  detailCursor: bigint,
  detailLiveCursor: bigint
): boolean {
  const buffered = controller.preDetailBatches.splice(0);
  if (buffered.length === 0) return false;
  const ordered = orderPreDetailBatches(buffered);
  let shouldResetResync = false;
  let replayedAny = false;
  for (const pending of ordered) {
    const batchSeq = toBigIntSeq(pending.last_sequence, 0n);
    const batchLiveSeq =
      pending.live_sequence != null
        ? toBigIntSeq(pending.live_sequence, 0n)
        : null;
    const maxOpRev = pending.ops.reduce((max, op) => {
      const rev =
        op.op === 'upsert'
          ? toBigIntSeq(op.row.revision, 0n)
          : toBigIntSeq(op.revision, 0n);
      return rev > max ? rev : max;
    }, batchSeq);
    const isFreshUnpersisted =
      !isResetBatch(pending) &&
      pending.ops.length > 0 &&
      ((batchLiveSeq !== null && batchLiveSeq > detailLiveCursor) ||
        (batchLiveSeq === null &&
          detailLiveCursor === 0n &&
          pending.previous_sequence != null &&
          toBigIntSeq(pending.previous_sequence, -1n) === batchSeq &&
          batchSeq >= detailCursor));
    if (
      !isResetBatch(pending) &&
      !isFreshUnpersisted &&
      batchSeq <= detailCursor &&
      maxOpRev <= detailCursor
    ) {
      continue;
    }
    if (isResetBatch(pending)) {
      shouldResetResync = true;
    }
    state = conversationStoreReducer(state, {
      type: 'row_ops',
      batch: pending,
    });
    replayedAny = true;
    watchGap(conversationId, controller);
  }
  if (replayedAny) {
    notify(conversationId);
  }
  return shouldResetResync;
}

function loadDetail(
  conversationId: string,
  controller: Controller,
  options?: { forceReplaceWindow?: boolean }
): Promise<void> {
  const epoch = ++controller.loadEpoch;
  const loaded = state.byConversationId[conversationId];
  const forceReplaceWindow = Boolean(options?.forceReplaceWindow);
  const fromIndex =
    !forceReplaceWindow && loaded?.loadedToStart ? 0 : undefined;
  const storedHash = forceReplaceWindow ? null : (loaded?.prefixHash ?? null);
  const clearGapLock = () => {
    controller.gapFetchedFor = null;
  };
  ensureLive(conversationId, controller);
  dispatch({ type: 'load_start', conversationId });
  const requested = conversationApi.detail(
    conversationId,
    fromIndex != null ? { fromIndex } : undefined
  );
  return requested
    .then(async (detail) => {
      if (controller.stopped || controller.loadEpoch !== epoch) return;
      if (!detail) {
        controller.preDetailBatches = [];
        dispatch({
          type: 'load_error',
          conversationId,
          error: 'Conversation not found',
        });
        clearGapLock();
        return;
      }
      let resolved = detail;
      const returnedHash = prefixHashOf(
        detail as { prefix_hash?: string | null }
      );
      if (
        fromIndex != null &&
        storedHash &&
        returnedHash &&
        returnedHash !== storedHash
      ) {
        const tail = await conversationApi.detail(conversationId, {
          tailTurns: TAIL_TURNS,
        });
        if (controller.stopped || controller.loadEpoch !== epoch) return;
        if (tail) resolved = tail;
      }
      const pendingHandoff = pendingEngineHandoffs.get(conversationId);
      const effectiveDetail = pendingHandoff
        ? {
            ...resolved,
            active_binding: null,
            session_modes: null,
            session_config_options: [],
            summary: {
              ...resolved.summary,
              agent_id: pendingHandoff.targetAgentId,
            },
          }
        : resolved;
      if (!forceReplaceWindow && controller.pendingBatches.length > 0) {
        flushPendingBatches(conversationId, controller, { silent: true });
        if (controller.stopped || controller.loadEpoch !== epoch) return;
      }
      dispatch({
        type: 'load_success',
        conversationId,
        detail: effectiveDetail,
        forceReplaceWindow,
      });
      clearGapLock();
      const slot = slots.get(conversationId);
      if (slot && !pendingHandoff) {
        const connectionRow = effectiveDetail.timeline.rows.find(
          (row) =>
            row.row_id === 'status:agent-connection' &&
            row.row.kind === 'session_notice' &&
            row.row.notice.connection_status != null
        );
        const connStatus =
          connectionRow?.row.kind === 'session_notice'
            ? connectionRow.row.notice.connection_status
            : null;
        if (connStatus) {
          if (!slot.connectionStatus) {
            slot.connectionStatus = connStatus.status;
          }
          if (!slot.connectionId && connStatus.connection_id) {
            slot.connectionId = connStatus.connection_id;
          }
          if (
            connStatus.status === 'ready' &&
            connStatus.bound &&
            !slot.keepalive &&
            slot.refs > 0
          ) {
            startKeepalive(conversationId, slot);
          }
        }
      }
      const detailCursor = toBigIntSeq(
        (resolved.timeline as { row_ops_cursor?: unknown }).row_ops_cursor ??
          resolved.timeline.last_sequence,
        0n
      );
      const detailLiveCursor = toBigIntSeq(
        resolved.timeline.live_sequence ?? 0n,
        0n
      );
      const shouldResetResync = replayPreDetailBatches(
        conversationId,
        controller,
        detailCursor,
        detailLiveCursor
      );
      if (shouldResetResync && !controller.stopped) {
        void loadDetail(conversationId, controller, {
          forceReplaceWindow: true,
        });
      }
    })
    .catch((error: unknown) => {
      if (controller.stopped || controller.loadEpoch !== epoch) return;
      controller.preDetailBatches = [];
      report(conversationId, error);
      clearGapLock();
    });
}

function flushPendingBatches(
  conversationId: string,
  controller: Controller,
  options?: { silent?: boolean }
): void {
  cancelScheduledFlush(controller);
  if (controller.stopped) return;
  const batches = controller.pendingBatches;
  if (batches.length === 0) return;
  controller.pendingBatches = [];
  const coalesced = coalescePendingRowOpBatches(batches);
  let shouldResetResync = false;
  for (const pending of coalesced) {
    if (isResetBatch(pending)) {
      shouldResetResync = true;
    }
    state = conversationStoreReducer(state, {
      type: 'row_ops',
      batch: pending,
    });
    watchGap(conversationId, controller);
  }
  if (!options?.silent) {
    notify(conversationId);
  }
  if (shouldResetResync && !controller.stopped) {
    void loadDetail(conversationId, controller, { forceReplaceWindow: true });
  }
}

function ensureLive(conversationId: string, controller: Controller): void {
  if (controller.liveStarted || controller.stopped) return;
  controller.liveStarted = true;
  void listenToConversationEvents((rawBatch) => {
    const batch = rawBatch as ResettableConversationRowOpBatch;
    if (controller.stopped || batch.conversation_id !== conversationId) return;
    const incomingSeq = toBigIntSeq(batch.last_sequence, 0n);
    if (incomingSeq > controller.maxLiveSequenceSeen) {
      controller.maxLiveSequenceSeen = incomingSeq;
    }
    if (!state.byConversationId[conversationId]?.detail) {
      controller.preDetailBatches.push(batch);
      if (controller.preDetailBatches.length > 512) {
        controller.preDetailBatches.splice(
          0,
          controller.preDetailBatches.length - 512
        );
      }
      return;
    }
    controller.pendingBatches.push(batch);
    const allPureAppend = controller.pendingBatches.every(isPureAppendBatch);
    if (!allPureAppend || hasTerminalTurnOp(batch) || isResetBatch(batch)) {
      if (controller.flushTimer != null) {
        flushPendingBatches(conversationId, controller);
        return;
      }
      if (controller.flushFrame == null) {
        controller.flushFrame = requestAnimationFrame(() => {
          flushPendingBatches(conversationId, controller);
        });
      }
      return;
    }
    if (controller.pendingBatches.length >= STREAM_QUEUE_CAP) {
      flushPendingBatches(conversationId, controller);
      return;
    }
    const liveChars = liveConversationChars(
      state.byConversationId[conversationId],
      controller.pendingBatches
    );
    if (liveChars > STREAM_FLUSH_CHARS_PER_FRAME) {
      if (controller.flushFrame != null) {
        cancelAnimationFrame(controller.flushFrame);
        controller.flushFrame = null;
      }
      if (controller.flushTimer == null) {
        const delay = streamFlushDelayMs(liveChars);
        controller.flushTimer = window.setTimeout(() => {
          flushPendingBatches(conversationId, controller);
        }, delay);
      }
      return;
    }
    if (controller.flushFrame == null && controller.flushTimer == null) {
      controller.flushFrame = requestAnimationFrame(() => {
        flushPendingBatches(conversationId, controller);
      });
    }
  }, conversationId)
    .then((unsubscribe) => {
      if (controller.stopped) {
        unsubscribe();
        return;
      }
      controller.unlistenEvents = unsubscribe;
    })
    .catch((error: unknown) => {
      if (controller.stopped) return;
      report(conversationId, error);
    });
}

function startKeepalive(conversationId: string, slot: Slot): void {
  if (slot.keepalive || slot.connectionStatus !== 'ready' || slot.refs <= 0) {
    return;
  }
  slot.keepalive = retainConversationKeepalive(conversationId, (watch) =>
    conversationApi.touch(conversationId, watch)
  );
}

function isUnimplementedGapError(error: unknown): boolean {
  const message = getInvokeErrorMessage(error) ?? String(error ?? '');
  return /unknown command|not found|unimplemented|not implemented|404/i.test(
    message
  );
}

async function backfillSmallGap(
  conversationId: string,
  controller: Controller,
  afterSequence: bigint
): Promise<void> {
  const epoch = controller.loadEpoch;
  const api = conversationApi as typeof conversationApi & {
    rowsSince?: typeof conversationApi.rowsSince;
    eventsSince?: typeof conversationApi.eventsSince;
  };
  try {
    let normalized: {
      lastSequence: bigint;
      reset: boolean;
      ops: ConversationRowOp[];
    };
    if (typeof api.rowsSince === 'function') {
      const res = await api.rowsSince({
        conversationId,
        afterSequence,
        limit: 500,
      });
      normalized = normalizeGapPage(res, afterSequence);
    } else if (typeof api.eventsSince === 'function') {
      const res = await api.eventsSince({ conversationId, afterSequence });
      normalized = normalizeGapPage(res, afterSequence);
    } else {
      controller.gapFetchedFor = null;
      await loadDetail(conversationId, controller);
      return;
    }
    if (controller.stopped || controller.loadEpoch !== epoch) return;
    controller.gapFetchedFor = null;
    if (normalized.reset) {
      await loadDetail(conversationId, controller, {
        forceReplaceWindow: true,
      });
      return;
    }
    dispatch({
      type: 'apply_gap_rows',
      conversationId,
      ops: normalized.ops,
      lastSequence: normalized.lastSequence,
    });
    if (
      !controller.stopped &&
      controller.loadEpoch === epoch &&
      controller.maxLiveSequenceSeen > normalized.lastSequence &&
      normalized.lastSequence > afterSequence
    ) {
      void backfillSmallGap(
        conversationId,
        controller,
        normalized.lastSequence
      );
    }
  } catch (error: unknown) {
    if (controller.stopped || controller.loadEpoch !== epoch) return;
    if (isUnimplementedGapError(error)) {
      controller.gapFetchedFor = null;
      await loadDetail(conversationId, controller);
      return;
    }
    report(conversationId, error);
    controller.gapFetchedFor = null;
  }
}

function watchGap(conversationId: string, controller: Controller): void {
  if (controller.stopped) return;
  const gap = state.byConversationId[conversationId]?.gap;
  if (!gap || gap.kind !== 'gap') {
    controller.gapFetchedFor = null;
    return;
  }
  if (controller.gapFetchedFor === gap.expectedSequence) return;
  controller.gapFetchedFor = gap.expectedSequence;
  const gapSize = gap.receivedSequence - gap.expectedSequence;
  if (gapSize > SMALL_SEQUENCE_GAP_MAX) {
    void loadDetail(conversationId, controller, {
      forceReplaceWindow: true,
    });
    return;
  }
  void backfillSmallGap(conversationId, controller, gap.expectedSequence - 1n);
}

function report(conversationId: string, error: unknown): void {
  const slot = slots.get(conversationId);
  if (!slot || slot.refs <= 0) return;
  dispatch({
    type: 'load_error',
    conversationId,
    error: conversationLoadError(error),
  });
}

async function resetAndReload(conversationId: string): Promise<void> {
  const controller = slots.get(conversationId)?.controller;
  if (!controller) return;
  cancelScheduledFlush(controller);
  controller.preDetailBatches = [];
  controller.pendingBatches = [];
  dispatch({ type: 'reset', conversationId });
  await loadDetail(conversationId, controller);
}

async function reestablishAndReload(
  conversationId: string,
  fetchControls: (
    conversationId: string
  ) => Promise<AgentSessionControlsSnapshot>
): Promise<boolean> {
  const slot = slots.get(conversationId);
  if (!slot?.controller) return false;
  if (slot.connectionId) {
    (slot.retiredConnectionIds ??= new Set()).add(slot.connectionId);
    slot.connectionId = undefined;
  }
  slot.connectionSequence = undefined;
  slot.connectionStatus = undefined;
  slot.keepalive?.();
  slot.keepalive = undefined;
  slot.bindGeneration = (slot.bindGeneration ?? 0) + 1;
  const bindGeneration = slot.bindGeneration;
  slot.reestablishGeneration = (slot.reestablishGeneration ?? 0) + 1;
  const reestablishGeneration = slot.reestablishGeneration;
  slot.bindReady = false;
  setSlotConnecting(slot, true, { resetSince: true });
  notify(conversationId);
  try {
    const controls = await fetchControls(conversationId);
    const current = slots.get(conversationId);
    const sameReestablish =
      (current?.reestablishGeneration ?? 0) === reestablishGeneration;
    const generationMatched =
      sameReestablish && (current?.bindGeneration ?? 0) === bindGeneration;
    const canRecoverReadyBind =
      sameReestablish &&
      current === slot &&
      current.refs > 0 &&
      !pendingEngineHandoffs.has(conversationId) &&
      (current.connectionStatus === 'ready' ||
        current.connectionStatus === 'connecting');
    if (
      !current ||
      current !== slot ||
      current.refs <= 0 ||
      pendingEngineHandoffs.has(conversationId) ||
      (!generationMatched && !canRecoverReadyBind)
    ) {
      if (
        current === slot &&
        !current.bindReady &&
        current.connectionStatus !== 'connecting' &&
        current.connectionStatus !== 'recovering'
      ) {
        setSlotConnecting(current, false);
        notify(conversationId);
      }
      return false;
    }
    dispatch({
      type: 'session_controls_hydrated',
      conversationId,
      controls,
    });
    setSlotConnecting(current, false);
    current.bindReady = true;
    current.connectionStatus = 'ready';
    notify(conversationId);
    startKeepalive(conversationId, current);
    if (current.controller)
      await loadDetail(conversationId, current.controller);
    return true;
  } catch (error: unknown) {
    const current = slots.get(conversationId);
    const sameReestablish =
      (current?.reestablishGeneration ?? 0) === reestablishGeneration;
    const generationMatched =
      sameReestablish && (current?.bindGeneration ?? 0) === bindGeneration;
    const onlyIntermediateConnecting =
      sameReestablish &&
      current === slot &&
      !current.bindReady &&
      current.connectionStatus === 'connecting';
    if (
      !current ||
      current !== slot ||
      current.refs <= 0 ||
      pendingEngineHandoffs.has(conversationId) ||
      (!generationMatched && !onlyIntermediateConnecting)
    ) {
      if (
        current === slot &&
        !current.bindReady &&
        current.connectionStatus !== 'connecting' &&
        current.connectionStatus !== 'recovering'
      ) {
        setSlotConnecting(current, false);
        notify(conversationId);
      }
      return false;
    }
    setSlotConnecting(current, false);
    current.bindReady = false;
    notify(conversationId);
    report(conversationId, error);
    return false;
  }
}

async function reconnectAndReload(conversationId: string): Promise<boolean> {
  return reestablishAndReload(conversationId, (id) =>
    conversationApi.ensureSessionControls(id, { reload: true })
  );
}

async function rebindAndReload(conversationId: string): Promise<boolean> {
  return reestablishAndReload(conversationId, (id) =>
    conversationApi.rebindSession(id)
  );
}

async function loadOlder(conversationId: string): Promise<void> {
  const controller = slots.get(conversationId)?.controller;
  if (!controller || controller.stopped) return;
  if (controller.loadOlderPromise) {
    await controller.loadOlderPromise;
    return;
  }
  const pageWindow = nextOlderTimelinePage(
    state.byConversationId[conversationId]?.olderCursor
  );
  if (!pageWindow) return;
  const epoch = controller.loadEpoch;
  controller.loadingOlder = true;
  const pending = (async () => {
    try {
      const page = await conversationApi.timelinePage({
        conversationId,
        cursor: pageWindow.cursor,
        limit: pageWindow.limit,
      });
      if (
        controller.stopped ||
        controller.loadEpoch !== epoch ||
        (slots.get(conversationId)?.refs ?? 0) <= 0
      ) {
        return;
      }
      const nextCursor =
        page.next_cursor != null && page.next_cursor.trim().length > 0
          ? page.next_cursor
          : null;
      dispatch({
        type: 'upsert_rows',
        conversationId,
        rows: page.rows,
        lastSequence:
          state.byConversationId[conversationId]?.lastSequence ?? 0n,
        olderCursor: nextCursor,
        protectLoaded: true,
      });
    } finally {
      controller.loadingOlder = false;
    }
  })();
  controller.loadOlderPromise = pending;
  try {
    await pending;
  } finally {
    if (controller.loadOlderPromise === pending) {
      controller.loadOlderPromise = null;
    }
  }
}


function buildView(
  conversationId: string,
  entry: ConversationStoreState['byConversationId'][string] | undefined,
  bindReady: boolean,
  slotConnecting: boolean,
  slotConnectingSince: string | null,
  handoffPending: boolean
): ConversationTimelineView {
  return buildConversationTimelineView(
    conversationId,
    entry,
    bindReady,
    slotConnecting,
    slotConnectingSince,
    handoffPending,
    {
      getSlot: (id) => slots.get(id),
      dispatch,
      applyOptimisticTurnAdd,
      loadDetail,
      resetAndReload,
      reconnectAndReload,
      rebindAndReload,
      loadOlder,
    }
  );
}
