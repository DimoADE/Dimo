import type {
  AgentAvailableCommand,
  AgentConnectionSnapshot,
  AgentEventEnvelope,
  AgentPermissionRequest,
  AgentPromptSnapshot,
  AgentRuntimeSnapshot,
  AgentSessionConfigOption,
  AgentSessionMode,
  AgentSessionSnapshot,
  AgentTerminalSnapshot,
} from './types';

export type AgentSessionModesState = {
  modes: AgentSessionMode[];
  current?: string | null;
};

export type AgentWorkbenchState = {
  connections: Record<string, AgentConnectionSnapshot>;
  sessions: Record<string, AgentSessionSnapshot>;
  prompts: Record<string, AgentPromptSnapshot>;
  permissions: Record<string, AgentPermissionRequest>;
  terminals: Record<string, AgentTerminalSnapshot>;
  sessionModesByScope: Record<string, AgentSessionModesState>;
  sessionConfigOptionsByScope: Record<string, AgentSessionConfigOption[]>;
  availableCommandsByScope: Record<string, AgentAvailableCommand[]>;
  usageByScope: Record<string, { used: number; limit?: number | null }>;
  errorsByScope: Record<string, string[]>;
  /**
   * Kept on the state shape so callers can read a scope key, but never filled.
   * The durable conversation log is the transcript. Retaining every ACP
   * envelope here duplicated tool output in the WebView for the process lifetime.
   */
  eventsByScope: Record<string, AgentEventEnvelope[]>;
  lastSequence: number;
};

export function emptyAgentWorkbenchState(): AgentWorkbenchState {
  return {
    connections: {},
    sessions: {},
    prompts: {},
    permissions: {},
    terminals: {},
    sessionModesByScope: {},
    sessionConfigOptionsByScope: {},
    availableCommandsByScope: {},
    usageByScope: {},
    errorsByScope: {},
    eventsByScope: {},
    lastSequence: 0,
  };
}

export function stateFromAgentSnapshot(
  snapshot: AgentRuntimeSnapshot
): AgentWorkbenchState {
  const snapshotEntities = {
    connections: Object.fromEntries(
      snapshot.connections.map((connection) => [connection.id, connection])
    ),
    sessions: Object.fromEntries(
      snapshot.sessions.map((session) => [session.id, session])
    ),
    prompts: Object.fromEntries(
      snapshot.prompts.map((prompt) => [prompt.id, prompt])
    ),
  };
  const snapshotPermissions = Object.fromEntries(
    (snapshot.permissions ?? []).map((permission) => [
      permission.id,
      permission,
    ])
  );
  const state = snapshot.events.reduce(reduceAgentEvent, {
    ...emptyAgentWorkbenchState(),
    ...snapshotEntities,
  });

  return {
    ...state,
    ...snapshotEntities,
    permissions: {
      ...state.permissions,
      ...snapshotPermissions,
    },
    terminals: {},
    usageByScope: {},
    errorsByScope: {},
    lastSequence: snapshot.sequence,
  };
}

export function hydrateAgentSnapshot(
  state: AgentWorkbenchState,
  snapshot: AgentRuntimeSnapshot
): AgentWorkbenchState {
  if (snapshot.sequence < state.lastSequence) {
    return state;
  }

  return stateFromAgentSnapshot(snapshot);
}

const MAX_RETAINED_WORKBENCH_ERRORS = 8;
const MAX_RETAINED_WORKBENCH_ENTITIES = 128;
const MAX_RETAINED_WORKBENCH_SCOPES = 128;

const WORKBENCH_STATE_EVENT_KINDS = new Set<
  AgentEventEnvelope['event']['kind']
>([
  'connection_status_changed',
  'session_created',
  'prompt_started',
  'prompt_finished',
  'permission_requested',
  'permission_responded',
  'terminal_created',
  'session_modes',
  'mode_changed',
  'session_config_options',
  'config_changed',
  'available_commands',
  'usage',
  'error',
]);

/**
 * High-frequency transcript streaming envelopes (`message_chunk`, `thought_chunk`,
 * `tool_call_update`, etc.) are persisted into the durable conversation log and
 * do not affect AgentWorkbench state.
 */
export function isWorkbenchStateEvent(
  kind: AgentEventEnvelope['event']['kind']
): boolean {
  return WORKBENCH_STATE_EVENT_KINDS.has(kind);
}

function capRecord<T>(
  record: Record<string, T>,
  maxEntries: number,
  isProtected?: (value: T) => boolean
): Record<string, T> {
  const keys = Object.keys(record);
  if (keys.length <= maxEntries) {
    return record;
  }
  let toDrop = keys.length - maxEntries;
  const next: Record<string, T> = {};
  for (const key of keys) {
    const value = record[key];
    if (toDrop > 0 && (!isProtected || !isProtected(value))) {
      toDrop -= 1;
      continue;
    }
    next[key] = value;
  }
  return next;
}

export function reduceAgentEvent(
  state: AgentWorkbenchState,
  envelope: AgentEventEnvelope
): AgentWorkbenchState {
  if (envelope.sequence <= state.lastSequence) {
    return state;
  }

  const next: AgentWorkbenchState = {
    connections: state.connections,
    sessions: state.sessions,
    prompts: state.prompts,
    permissions: state.permissions,
    terminals: state.terminals,
    sessionModesByScope: state.sessionModesByScope,
    sessionConfigOptionsByScope: state.sessionConfigOptionsByScope,
    availableCommandsByScope: state.availableCommandsByScope,
    usageByScope: state.usageByScope,
    errorsByScope: state.errorsByScope,
    eventsByScope: state.eventsByScope,
    lastSequence: envelope.sequence,
  };

  switch (envelope.event.kind) {
    case 'connection_status_changed': {
      const snapshot = envelope.event.snapshot;
      next.connections = capRecord(
        {
          ...state.connections,
          [snapshot.id]: snapshot,
        },
        MAX_RETAINED_WORKBENCH_ENTITIES,
        (conn) => conn.status === 'connecting' || conn.status === 'ready'
      );
      if (snapshot.status === 'disconnected' || snapshot.status === 'failed') {
        next.sessions = clearConnectionPrompts(
          state.sessions,
          snapshot.id,
          snapshot.status
        );
      }
      return next;
    }
    case 'session_created':
      next.sessions = capRecord(
        {
          ...state.sessions,
          [envelope.event.snapshot.id]: envelope.event.snapshot,
        },
        MAX_RETAINED_WORKBENCH_ENTITIES,
        (session) =>
          session.status === 'running' || Boolean(session.active_prompt_id)
      );
      return next;
    case 'prompt_started':
      next.prompts = capRecord(
        {
          ...state.prompts,
          [envelope.event.snapshot.id]: envelope.event.snapshot,
        },
        MAX_RETAINED_WORKBENCH_ENTITIES,
        (prompt) => prompt.status.kind === 'running'
      );
      next.sessions = withSessionPrompt(
        state.sessions,
        envelope.session_id,
        envelope.event.snapshot.id
      );
      return next;
    case 'prompt_finished': {
      const prompt = state.prompts[envelope.event.finished.prompt_id];
      if (prompt) {
        next.prompts = {
          ...state.prompts,
          [prompt.id]: {
            ...prompt,
            status: {
              kind: 'completed',
              stop_reason: envelope.event.finished.stop_reason ?? null,
            },
          },
        };
      }
      next.sessions = clearSessionPrompt(
        next.sessions,
        envelope.session_id,
        envelope.event.finished.prompt_id
      );
      return next;
    }
    case 'permission_requested':
      next.permissions = {
        ...state.permissions,
        [envelope.event.request.id]: envelope.event.request,
      };
      return next;
    case 'permission_responded': {
      const { [envelope.event.permission_id]: _removed, ...permissions } =
        state.permissions;
      next.permissions = permissions;
      return next;
    }
    case 'terminal_created':
      next.terminals = capRecord(
        {
          ...state.terminals,
          [envelope.event.terminal.id]: envelope.event.terminal,
        },
        MAX_RETAINED_WORKBENCH_ENTITIES
      );
      return next;
    case 'session_modes':
      next.sessionModesByScope = capRecord(
        {
          ...state.sessionModesByScope,
          [scopeId(envelope)]: {
            modes: envelope.event.modes,
            current: envelope.event.current ?? null,
          },
        },
        MAX_RETAINED_WORKBENCH_SCOPES
      );
      return next;
    case 'mode_changed': {
      const scope = scopeId(envelope);
      next.sessionModesByScope = capRecord(
        {
          ...state.sessionModesByScope,
          [scope]: {
            modes: state.sessionModesByScope[scope]?.modes ?? [],
            current: envelope.event.mode_id,
          },
        },
        MAX_RETAINED_WORKBENCH_SCOPES
      );
      return next;
    }
    case 'session_config_options':
      next.sessionConfigOptionsByScope = capRecord(
        {
          ...state.sessionConfigOptionsByScope,
          [scopeId(envelope)]: envelope.event.options,
        },
        MAX_RETAINED_WORKBENCH_SCOPES
      );
      return next;
    case 'config_changed': {
      const scope = scopeId(envelope);
      const { key, value } = envelope.event;
      const options = state.sessionConfigOptionsByScope[scope] ?? [];
      next.sessionConfigOptionsByScope = {
        ...state.sessionConfigOptionsByScope,
        [scope]: options.map((option) =>
          option.key === key ? { ...option, value } : option
        ),
      };
      return next;
    }
    case 'config_option_rejected':
      return next;
    case 'available_commands':
      next.availableCommandsByScope = capRecord(
        {
          ...state.availableCommandsByScope,
          [scopeId(envelope)]: envelope.event.commands,
        },
        MAX_RETAINED_WORKBENCH_SCOPES
      );
      return next;
    case 'usage':
      next.usageByScope = capRecord(
        {
          ...state.usageByScope,
          [scopeId(envelope)]: envelope.event.usage,
        },
        MAX_RETAINED_WORKBENCH_SCOPES
      );
      return next;
    case 'error': {
      const scope = scopeId(envelope);
      const prior = state.errorsByScope[scope] ?? [];
      next.errorsByScope = capRecord(
        {
          ...state.errorsByScope,
          [scope]: [...prior, envelope.event.error.message].slice(
            -MAX_RETAINED_WORKBENCH_ERRORS
          ),
        },
        MAX_RETAINED_WORKBENCH_SCOPES
      );
      next.sessions = envelope.session_id
        ? clearSessionPrompt(state.sessions, envelope.session_id)
        : clearConnectionPrompts(
            state.sessions,
            envelope.connection_id,
            'failed'
          );
      return next;
    }
    default:
      return next;
  }
}

function withSessionPrompt(
  sessions: AgentWorkbenchState['sessions'],
  sessionId: string | null | undefined,
  promptId: string
): AgentWorkbenchState['sessions'] {
  if (!sessionId) return sessions;
  const session = sessions[sessionId];
  if (!session) return sessions;
  return {
    ...sessions,
    [sessionId]: {
      ...session,
      active_prompt_id: promptId,
      status: 'running',
    },
  };
}

function clearSessionPrompt(
  sessions: AgentWorkbenchState['sessions'],
  sessionId: string | null | undefined,
  promptId?: string
): AgentWorkbenchState['sessions'] {
  if (!sessionId) return sessions;
  const session = sessions[sessionId];
  if (!session) return sessions;
  if (
    promptId &&
    session.active_prompt_id &&
    session.active_prompt_id !== promptId
  ) {
    return sessions;
  }
  return {
    ...sessions,
    [sessionId]: {
      ...session,
      active_prompt_id: null,
      status: session.status === 'running' ? 'ready' : session.status,
    },
  };
}

function clearConnectionPrompts(
  sessions: AgentWorkbenchState['sessions'],
  connectionId: string,
  connectionStatus: 'disconnected' | 'failed'
): AgentWorkbenchState['sessions'] {
  let changed = false;
  const next: AgentWorkbenchState['sessions'] = { ...sessions };
  for (const [sessionId, session] of Object.entries(sessions)) {
    if (session.connection_id !== connectionId) continue;
    const hadPrompt =
      session.active_prompt_id != null ||
      (session.queued_prompt_ids?.length ?? 0) > 0 ||
      session.status === 'running';
    if (!hadPrompt) continue;
    changed = true;
    next[sessionId] = {
      ...session,
      active_prompt_id: null,
      queued_prompt_ids: [],
      status: connectionStatus === 'failed' ? 'failed' : 'ready',
    };
  }
  return changed ? next : sessions;
}

function scopeId(envelope: AgentEventEnvelope): string {
  return envelope.session_id ?? envelope.connection_id;
}

export type AgentWorkbenchLoadState = 'loading' | 'ready' | 'error';

export type AgentWorkbenchStoreSnapshot = AgentWorkbenchState & {
  loadState: AgentWorkbenchLoadState;
  error: unknown;
};

export type AgentWorkbenchSessionState = {
  session: AgentSessionSnapshot | undefined;
  activePrompt: AgentPromptSnapshot | undefined;
  modes: AgentSessionModesState | undefined;
  configOptions: AgentSessionConfigOption[] | undefined;
  availableCommands: AgentAvailableCommand[] | undefined;
  usage: { used: number; limit?: number | null } | undefined;
  errors: string[] | undefined;
  permissions: AgentPermissionRequest[];
};

const EMPTY_SESSION_PERMISSIONS: AgentPermissionRequest[] = Object.freeze(
  []
) as unknown as AgentPermissionRequest[];

export const EMPTY_AGENT_WORKBENCH_SESSION_STATE: AgentWorkbenchSessionState =
  Object.freeze({
    session: undefined,
    activePrompt: undefined,
    modes: undefined,
    configOptions: undefined,
    availableCommands: undefined,
    usage: undefined,
    errors: undefined,
    permissions: EMPTY_SESSION_PERMISSIONS,
  });

export interface AgentWorkbenchStore {
  getState: () => AgentWorkbenchState;
  getSnapshot: () => AgentWorkbenchStoreSnapshot;
  getSessionState: (
    sessionId: string | null | undefined
  ) => AgentWorkbenchSessionState;
  subscribe: (listener: () => void) => () => void;
  subscribeSession: (
    sessionId: string | null | undefined,
    listener: () => void
  ) => () => void;
  hydrate: (snapshot: AgentRuntimeSnapshot, resetSequence?: boolean) => void;
  dispatchEvent: (envelope: AgentEventEnvelope) => void;
  setLoadStatus: (loadState: AgentWorkbenchLoadState, error?: unknown) => void;
}

const NOOP_UNSUBSCRIBE = () => {};

function getPermissionsForSession(
  permissions: Record<string, AgentPermissionRequest>,
  sessionId: string
): AgentPermissionRequest[] {
  let matched: AgentPermissionRequest[] | null = null;
  for (const permission of Object.values(permissions)) {
    if (permission.session_id === sessionId) {
      if (!matched) {
        matched = [permission];
      } else {
        matched.push(permission);
      }
    }
  }
  return matched ?? EMPTY_SESSION_PERMISSIONS;
}

function arePermissionListsEqual(
  left: AgentPermissionRequest[],
  right: AgentPermissionRequest[]
): boolean {
  if (left === right) {
    return true;
  }
  if (left.length !== right.length) {
    return false;
  }
  for (let i = 0; i < left.length; i += 1) {
    if (left[i] !== right[i]) {
      return false;
    }
  }
  return true;
}

function buildSessionState(
  state: AgentWorkbenchState,
  sessionId: string,
  previous?: AgentWorkbenchSessionState
): AgentWorkbenchSessionState {
  const session = state.sessions[sessionId];
  const activePrompt = session?.active_prompt_id
    ? state.prompts[session.active_prompt_id]
    : undefined;
  const modes = state.sessionModesByScope[sessionId];
  const configOptions = state.sessionConfigOptionsByScope[sessionId];
  const availableCommands = state.availableCommandsByScope[sessionId];
  const usage = state.usageByScope[sessionId];
  const errors = state.errorsByScope[sessionId];
  const rawPermissions = getPermissionsForSession(state.permissions, sessionId);
  const permissions =
    previous && arePermissionListsEqual(previous.permissions, rawPermissions)
      ? previous.permissions
      : rawPermissions;

  if (
    !session &&
    !activePrompt &&
    !modes &&
    !configOptions &&
    !availableCommands &&
    !usage &&
    !errors &&
    permissions.length === 0
  ) {
    return EMPTY_AGENT_WORKBENCH_SESSION_STATE;
  }

  if (
    previous &&
    Object.is(previous.session, session) &&
    Object.is(previous.activePrompt, activePrompt) &&
    Object.is(previous.modes, modes) &&
    Object.is(previous.configOptions, configOptions) &&
    Object.is(previous.availableCommands, availableCommands) &&
    Object.is(previous.usage, usage) &&
    Object.is(previous.errors, errors) &&
    previous.permissions === permissions
  ) {
    return previous;
  }

  return {
    session,
    activePrompt,
    modes,
    configOptions,
    availableCommands,
    usage,
    errors,
    permissions,
  };
}

function collectAffectedSessionIds(
  prevState: AgentWorkbenchState,
  nextState: AgentWorkbenchState,
  envelope: AgentEventEnvelope
): Set<string> | 'all' | null {
  switch (envelope.event.kind) {
    case 'connection_status_changed': {
      const status = envelope.event.snapshot.status;
      if (status === 'disconnected' || status === 'failed') {
        return prevState.sessions !== nextState.sessions ? 'all' : null;
      }
      return null;
    }
    case 'session_created': {
      if (
        Object.keys(prevState.sessions).length >=
        MAX_RETAINED_WORKBENCH_ENTITIES
      ) {
        return 'all';
      }
      const ids = new Set<string>([envelope.event.snapshot.id]);
      if (envelope.session_id) {
        ids.add(envelope.session_id);
      }
      return ids;
    }
    case 'prompt_started': {
      if (
        Object.keys(prevState.prompts).length >= MAX_RETAINED_WORKBENCH_ENTITIES
      ) {
        return 'all';
      }
      const ids = new Set<string>();
      if (envelope.session_id) {
        ids.add(envelope.session_id);
      }
      if (envelope.event.snapshot.session_id) {
        ids.add(envelope.event.snapshot.session_id);
      }
      return ids.size > 0 ? ids : null;
    }
    case 'prompt_finished': {
      const ids = new Set<string>();
      if (envelope.session_id) {
        ids.add(envelope.session_id);
      }
      const prevPrompt = prevState.prompts[envelope.event.finished.prompt_id];
      if (prevPrompt?.session_id) {
        ids.add(prevPrompt.session_id);
      }
      return ids.size > 0 ? ids : null;
    }
    case 'permission_requested': {
      const ids = new Set<string>();
      if (envelope.event.request.session_id) {
        ids.add(envelope.event.request.session_id);
      }
      if (envelope.session_id) {
        ids.add(envelope.session_id);
      }
      return ids.size > 0 ? ids : null;
    }
    case 'permission_responded': {
      const ids = new Set<string>();
      const prevPermission =
        prevState.permissions[envelope.event.permission_id];
      if (prevPermission?.session_id) {
        ids.add(prevPermission.session_id);
      }
      if (envelope.session_id) {
        ids.add(envelope.session_id);
      }
      return ids.size > 0 ? ids : null;
    }
    case 'session_modes':
    case 'mode_changed':
    case 'session_config_options':
    case 'config_changed':
    case 'available_commands':
    case 'usage': {
      const scopeMap =
        envelope.event.kind === 'session_modes' ||
        envelope.event.kind === 'mode_changed'
          ? prevState.sessionModesByScope
          : envelope.event.kind === 'session_config_options' ||
              envelope.event.kind === 'config_changed'
            ? prevState.sessionConfigOptionsByScope
            : envelope.event.kind === 'available_commands'
              ? prevState.availableCommandsByScope
              : prevState.usageByScope;
      if (Object.keys(scopeMap).length >= MAX_RETAINED_WORKBENCH_SCOPES) {
        return 'all';
      }
      return envelope.session_id ? new Set([envelope.session_id]) : null;
    }
    case 'error': {
      if (!envelope.session_id) {
        return 'all';
      }
      if (
        Object.keys(prevState.errorsByScope).length >=
        MAX_RETAINED_WORKBENCH_SCOPES
      ) {
        return 'all';
      }
      return new Set([envelope.session_id]);
    }
    default:
      return null;
  }
}

export function createAgentWorkbenchStore(
  initialState: AgentWorkbenchState = emptyAgentWorkbenchState()
): AgentWorkbenchStore {
  let state = initialState;
  let loadState: AgentWorkbenchLoadState = 'loading';
  let error: unknown = null;
  let snapshot: AgentWorkbenchStoreSnapshot = {
    ...state,
    loadState,
    error,
  };

  const globalListeners = new Set<() => void>();
  const sessionListeners = new Map<string, Set<() => void>>();
  const sessionStateCache = new Map<string, AgentWorkbenchSessionState>();

  function updateSnapshot() {
    snapshot = {
      ...state,
      loadState,
      error,
    };
  }

  function notifyGlobalListeners() {
    for (const listener of Array.from(globalListeners)) {
      listener();
    }
  }

  function reconcileSessionSlice(
    sessionId: string,
    prevState: AgentWorkbenchState
  ) {
    const listeners = sessionListeners.get(sessionId);
    if (!listeners || listeners.size === 0) {
      sessionStateCache.delete(sessionId);
      return;
    }

    const previous =
      sessionStateCache.get(sessionId) ??
      buildSessionState(prevState, sessionId);
    const next = buildSessionState(state, sessionId, previous);
    if (next === previous) {
      return;
    }

    sessionStateCache.set(sessionId, next);
    for (const listener of Array.from(listeners)) {
      listener();
    }
  }

  function notifyAffectedSessions(
    prevState: AgentWorkbenchState,
    affected: Set<string> | 'all' | null
  ) {
    if (!affected) {
      return;
    }
    if (affected === 'all') {
      for (const cachedId of Array.from(sessionStateCache.keys())) {
        if (!sessionListeners.has(cachedId)) {
          sessionStateCache.delete(cachedId);
        }
      }
      for (const sessionId of Array.from(sessionListeners.keys())) {
        reconcileSessionSlice(sessionId, prevState);
      }
      return;
    }
    for (const sessionId of affected) {
      reconcileSessionSlice(sessionId, prevState);
    }
  }

  return {
    getState() {
      return state;
    },
    getSnapshot() {
      return snapshot;
    },
    getSessionState(sessionId) {
      if (!sessionId) {
        return EMPTY_AGENT_WORKBENCH_SESSION_STATE;
      }
      const cached = sessionStateCache.get(sessionId);
      if (cached) {
        return cached;
      }
      const next = buildSessionState(state, sessionId);
      if (next !== EMPTY_AGENT_WORKBENCH_SESSION_STATE) {
        sessionStateCache.set(sessionId, next);
      }
      return next;
    },
    subscribe(listener) {
      globalListeners.add(listener);
      return () => {
        globalListeners.delete(listener);
      };
    },
    subscribeSession(sessionId, listener) {
      if (!sessionId) {
        return NOOP_UNSUBSCRIBE;
      }
      let listeners = sessionListeners.get(sessionId);
      if (!listeners) {
        listeners = new Set();
        sessionListeners.set(sessionId, listeners);
      }
      listeners.add(listener);
      return () => {
        const current = sessionListeners.get(sessionId);
        if (!current) {
          return;
        }
        current.delete(listener);
        if (current.size === 0) {
          sessionListeners.delete(sessionId);
          sessionStateCache.delete(sessionId);
        }
      };
    },
    hydrate(runtimeSnapshot, resetSequence = false) {
      const prevState = state;
      const nextState = resetSequence
        ? stateFromAgentSnapshot(runtimeSnapshot)
        : hydrateAgentSnapshot(prevState, runtimeSnapshot);
      if (nextState === prevState) {
        return;
      }
      state = nextState;
      updateSnapshot();
      notifyAffectedSessions(prevState, 'all');
      notifyGlobalListeners();
    },
    dispatchEvent(envelope) {
      const prevState = state;
      const nextState = reduceAgentEvent(prevState, envelope);
      if (nextState === prevState) {
        return;
      }
      state = nextState;
      updateSnapshot();
      notifyAffectedSessions(
        prevState,
        collectAffectedSessionIds(prevState, nextState, envelope)
      );
      notifyGlobalListeners();
    },
    setLoadStatus(nextLoadState, nextError = null) {
      if (Object.is(loadState, nextLoadState) && Object.is(error, nextError)) {
        return;
      }
      loadState = nextLoadState;
      error = nextError;
      updateSnapshot();
      notifyGlobalListeners();
    },
  };
}
