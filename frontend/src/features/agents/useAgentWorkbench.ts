import {
  createContext,
  createElement,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from 'react';
import { toast } from '@/components/ui/toast';
import i18n from '@/i18n';
import { useBackendTransport } from '@/lib/transport/BackendTransportProvider';
import { agentsApi } from './api';
import { listenToAgentEvents } from './events';
import {
  createAgentWorkbenchStore,
  EMPTY_AGENT_WORKBENCH_SESSION_STATE,
  emptyAgentWorkbenchState,
  isWorkbenchStateEvent,
  type AgentWorkbenchLoadState,
  type AgentWorkbenchSessionState,
  type AgentWorkbenchState,
  type AgentWorkbenchStore,
  type AgentWorkbenchStoreSnapshot,
} from './store';
import type {
  AgentCancelPromptRequest,
  AgentConnectRequest,
  AgentNewSessionRequest,
  AgentRespondPermissionRequest,
  AgentSendPromptRequest,
} from './api';
import type {
  AgentConnectionSnapshot,
  AgentPromptSnapshot,
  AgentRuntimeSnapshot,
  AgentSessionSnapshot,
} from './types';

export interface AgentWorkbenchActions {
  refresh: () => Promise<AgentRuntimeSnapshot>;
  connect: (request: AgentConnectRequest) => Promise<AgentConnectionSnapshot>;
  newSession: (
    request: AgentNewSessionRequest
  ) => Promise<AgentSessionSnapshot>;
  sendPrompt: (request: AgentSendPromptRequest) => Promise<AgentPromptSnapshot>;
  cancelPrompt: (request: AgentCancelPromptRequest) => Promise<void>;
  respondPermission: (request: AgentRespondPermissionRequest) => Promise<void>;
}

export interface AgentWorkbench
  extends AgentWorkbenchState,
    AgentWorkbenchActions {
  loadState: AgentWorkbenchLoadState;
  error: unknown;
}

type AgentWorkbenchStoreContextValue = {
  store: AgentWorkbenchStore;
  actions: AgentWorkbenchActions;
};

const NOOP_UNSUBSCRIBE = () => {};

const EMPTY_WORKBENCH_SNAPSHOT: AgentWorkbenchStoreSnapshot = {
  ...emptyAgentWorkbenchState(),
  loadState: 'ready',
  error: null,
};

const EMPTY_WORKBENCH_ACTIONS: AgentWorkbenchActions = {
  refresh: () => agentsApi.snapshot(),
  connect: (request) => agentsApi.connect(request),
  newSession: (request) => agentsApi.newSession(request),
  sendPrompt: (request) => agentsApi.sendPrompt(request),
  cancelPrompt: (request) => agentsApi.cancelPrompt(request),
  respondPermission: (request) => agentsApi.respondPermission(request),
};

// Stable empty fallback used when no provider is mounted (isolated tests /
// standalone renders). No subscription, no live data — methods still proxy the
// stateless tauri commands so callers don't crash.
const EMPTY_WORKBENCH: AgentWorkbench = {
  ...EMPTY_WORKBENCH_SNAPSHOT,
  ...EMPTY_WORKBENCH_ACTIONS,
};

const AgentWorkbenchStoreContext =
  createContext<AgentWorkbenchStoreContextValue | null>(null);

/**
 * The live agent runtime store provider. Holds one external store and one
 * `agent-events` subscription for runtime/debug state. Product conversation
 * history is read from the durable `conversation-events` log.
 *
 * The context value itself is referentially stable for the lifetime of the
 * provider so workbench events never trigger context-wide re-renders; hooks
 * subscribe through `useSyncExternalStore` (either globally or per session).
 */
export function AgentWorkbenchProvider({ children }: { children: ReactNode }) {
  const [store] = useState<AgentWorkbenchStore>(() =>
    createAgentWorkbenchStore()
  );
  const transport = useBackendTransport();
  const refreshGeneration = useRef(0);
  const latestSequenceRef = useRef(0);

  const refresh = useCallback(
    async (resetSequence = false) => {
      const generation = ++refreshGeneration.current;
      const snapshot = await agentsApi.snapshot();
      if (generation !== refreshGeneration.current) return snapshot;
      if (resetSequence || snapshot.sequence >= latestSequenceRef.current) {
        latestSequenceRef.current = snapshot.sequence;
        store.hydrate(snapshot, resetSequence);
      }
      store.setLoadStatus('ready', null);
      return snapshot;
    },
    [store]
  );

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;

    const stopReconnect = transport.onReconnected?.(() => {
      latestSequenceRef.current = 0;
      void refresh(true).catch((error) => {
        if (active) store.setLoadStatus('error', error);
      });
    });
    listenToAgentEvents((envelope) => {
      if (envelope.sequence > latestSequenceRef.current) {
        latestSequenceRef.current = envelope.sequence;
      }
      if (isWorkbenchStateEvent(envelope.event.kind)) {
        store.dispatchEvent(envelope);
      }
      if (envelope.event.kind === 'config_option_rejected') {
        const rejection = envelope.event;
        toast.warning(
          i18n.t('tasks:sessionConfigSelector.optionAdjusted', {
            option: rejection.option_name,
            requested: rejection.requested,
            actual: rejection.actual,
          }),
          {
            id: `config-option-rejected:${envelope.session_id ?? envelope.connection_id}:${rejection.config_id}`,
          }
        );
      }
    })
      .then((unlistenAgentEvents) => {
        if (!active) {
          unlistenAgentEvents();
          return undefined;
        }

        unlisten = unlistenAgentEvents;
        return refresh();
      })
      .catch((caught) => {
        if (!active) return;
        store.setLoadStatus('error', caught);
      });

    return () => {
      active = false;
      stopReconnect?.();
      unlisten?.();
    };
  }, [refresh, store, transport]);

  const connect = useCallback(
    (request: AgentConnectRequest) => agentsApi.connect(request),
    []
  );
  const newSession = useCallback(
    (request: AgentNewSessionRequest) => agentsApi.newSession(request),
    []
  );
  const sendPrompt = useCallback(
    (request: AgentSendPromptRequest) => agentsApi.sendPrompt(request),
    []
  );
  const cancelPrompt = useCallback(
    (request: AgentCancelPromptRequest) => agentsApi.cancelPrompt(request),
    []
  );
  const respondPermission = useCallback(
    (request: AgentRespondPermissionRequest) =>
      agentsApi.respondPermission(request),
    []
  );

  const contextValue = useMemo<AgentWorkbenchStoreContextValue>(
    () => ({
      store,
      actions: {
        refresh,
        connect,
        newSession,
        sendPrompt,
        cancelPrompt,
        respondPermission,
      },
    }),
    [
      store,
      refresh,
      connect,
      newSession,
      sendPrompt,
      cancelPrompt,
      respondPermission,
    ]
  );

  return createElement(
    AgentWorkbenchStoreContext.Provider,
    { value: contextValue },
    children
  );
}

export function useOptionalAgentWorkbenchStore(): AgentWorkbenchStore | null {
  return useContext(AgentWorkbenchStoreContext)?.store ?? null;
}

export function useAgentWorkbenchActions(): AgentWorkbenchActions {
  return (
    useContext(AgentWorkbenchStoreContext)?.actions ?? EMPTY_WORKBENCH_ACTIONS
  );
}

export function useAgentWorkbench(): AgentWorkbench {
  const ctx = useContext(AgentWorkbenchStoreContext);
  const store = ctx?.store ?? null;
  const actions = ctx?.actions ?? EMPTY_WORKBENCH_ACTIONS;

  const subscribe = useCallback(
    (listener: () => void) =>
      store ? store.subscribe(listener) : NOOP_UNSUBSCRIBE,
    [store]
  );
  const getSnapshot = useCallback(
    () => (store ? store.getSnapshot() : EMPTY_WORKBENCH_SNAPSHOT),
    [store]
  );

  const snapshot = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);

  return useMemo<AgentWorkbench>(() => {
    if (!ctx) {
      return EMPTY_WORKBENCH;
    }
    return {
      ...snapshot,
      ...actions,
    };
  }, [ctx, snapshot, actions]);
}

export function useAgentWorkbenchSessionState(
  sessionId: string | null | undefined
): AgentWorkbenchSessionState {
  const store = useContext(AgentWorkbenchStoreContext)?.store ?? null;

  const subscribe = useCallback(
    (listener: () => void) => {
      if (!store || !sessionId) {
        return NOOP_UNSUBSCRIBE;
      }
      return store.subscribeSession(sessionId, listener);
    },
    [store, sessionId]
  );

  const getSnapshot = useCallback(
    () =>
      store && sessionId
        ? store.getSessionState(sessionId)
        : EMPTY_AGENT_WORKBENCH_SESSION_STATE,
    [store, sessionId]
  );

  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

export function useAgentWorkbenchSessionSelector<T>(
  sessionId: string | null | undefined,
  selector: (state: AgentWorkbenchSessionState) => T
): T {
  const store = useContext(AgentWorkbenchStoreContext)?.store ?? null;
  const selectorRef = useRef(selector);
  selectorRef.current = selector;

  const subscribe = useCallback(
    (listener: () => void) => {
      if (!store || !sessionId) {
        return NOOP_UNSUBSCRIBE;
      }
      return store.subscribeSession(sessionId, listener);
    },
    [store, sessionId]
  );

  const getSnapshot = useCallback(
    () =>
      selectorRef.current(
        store && sessionId
          ? store.getSessionState(sessionId)
          : EMPTY_AGENT_WORKBENCH_SESSION_STATE
      ),
    [store, sessionId]
  );

  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
