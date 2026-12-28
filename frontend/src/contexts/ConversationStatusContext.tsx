import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import type {
  AgentElicitationResponse,
  AgentPermissionResponse,
  ConversationError,
  ConversationPermissionView,
  ConversationQuestionRequest,
  ConversationSessionNotice,
} from 'shared/types';
import type { RateLimitIndicatorState } from '@/components/NormalizedConversation/RateLimitRecoveryBanner';

export type StatusNoticeActor = {
  id?: string;
  name: string;
  avatar?: ReactNode;
  onOpenSession?: () => void;
};

export type ConversationStatusNotice =
  | {
      id: string;
      kind: 'turn-error';
      error: ConversationError;
      actor?: StatusNoticeActor;
      onReload?: () => void | Promise<unknown>;
      onRebind?: () => void | Promise<unknown>;
      onRetry?: () => void | Promise<unknown>;
    }
  | {
      id: string;
      kind: 'interrupted-turn';
      actor?: StatusNoticeActor;
      onResend?: () => void;
    }
  | {
      id: string;
      kind: 'session-notice';
      notice: ConversationSessionNotice;
      actor?: StatusNoticeActor;
      titleOverride?: string | null;
      onCancel?: () => void | Promise<unknown>;
      onRetry?: () => void | Promise<unknown>;
      onRebind?: () => void | Promise<unknown>;
      onReload?: () => void | Promise<unknown>;
      onNewConversation?: () => void | Promise<unknown>;
    };

export type PendingConversationQuestion = {
  request: ConversationQuestionRequest;
  actor?: StatusNoticeActor;
  responding: boolean;
  onRespond: (questionId: string, response: AgentElicitationResponse) => void;
};

export type PendingConversationPermission = {
  request: ConversationPermissionView;
  actor?: StatusNoticeActor;
  responding: boolean;
  onRespond: (permissionId: string, response: AgentPermissionResponse) => void;
};

export type ConversationChildrenDock = {
  conversationId: string;
  onOpenChild?: (conversationId: string, workspaceId?: string) => void;
};

export type ActiveConversationRateLimit = {
  conversationId: string;
  state: RateLimitIndicatorState;
  onUpdateAutoResume: (params: {
    conversationId: string;
    autoResume: boolean;
    continuationPrompt: string;
  }) => Promise<void> | void;
  onCancelWait: (conversationId: string) => Promise<void> | void;
};

export type ConversationStatusActionsValue = {
  enabled: boolean;
  setNotices: (notices: ConversationStatusNotice[]) => void;
  setSessionBindReady: (ready: boolean) => void;
  setQuestion: (question: PendingConversationQuestion | null) => void;
  setPermissions: (permissions: PendingConversationPermission[]) => void;
  setChildrenDock: (dock: ConversationChildrenDock | null) => void;
  setRateLimit: (rateLimit: ActiveConversationRateLimit | null) => void;
};

type ConversationStatusContextValue = ConversationStatusActionsValue & {
  notices: ConversationStatusNotice[];
  sessionBindReady: boolean;
  question: PendingConversationQuestion | null;
  permissions: PendingConversationPermission[];
  childrenDock: ConversationChildrenDock | null;
  rateLimit: ActiveConversationRateLimit | null;
};

const EMPTY_NOTICES: ConversationStatusNotice[] = [];
const EMPTY_PERMISSIONS: PendingConversationPermission[] = [];

function statusActorsEqual(
  a: StatusNoticeActor | undefined,
  b: StatusNoticeActor | undefined
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.id === b.id &&
    a.name === b.name &&
    a.avatar === b.avatar &&
    a.onOpenSession === b.onOpenSession
  );
}

function statusNoticeEqual(
  a: ConversationStatusNotice,
  b: ConversationStatusNotice
): boolean {
  if (a === b) return true;
  if (a.id !== b.id || a.kind !== b.kind) return false;
  if (!statusActorsEqual(a.actor, b.actor)) return false;
  if (a.kind === 'turn-error' && b.kind === 'turn-error') {
    return (
      a.error === b.error &&
      a.onReload === b.onReload &&
      a.onRebind === b.onRebind &&
      a.onRetry === b.onRetry
    );
  }
  if (a.kind === 'interrupted-turn' && b.kind === 'interrupted-turn') {
    return a.onResend === b.onResend;
  }
  if (a.kind === 'session-notice' && b.kind === 'session-notice') {
    return (
      a.notice === b.notice &&
      a.titleOverride === b.titleOverride &&
      a.onCancel === b.onCancel &&
      a.onRetry === b.onRetry &&
      a.onRebind === b.onRebind &&
      a.onReload === b.onReload &&
      a.onNewConversation === b.onNewConversation
    );
  }
  return false;
}

export function statusNoticesEqual(
  a: ConversationStatusNotice[],
  b: ConversationStatusNotice[]
): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (!statusNoticeEqual(a[i]!, b[i]!)) return false;
  }
  return true;
}

function pendingPermissionsEqual(
  a: PendingConversationPermission[],
  b: PendingConversationPermission[]
): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    const left = a[i]!;
    const right = b[i]!;
    if (
      left !== right &&
      (left.request !== right.request ||
        left.responding !== right.responding ||
        left.onRespond !== right.onRespond ||
        !statusActorsEqual(left.actor, right.actor))
    ) {
      return false;
    }
  }
  return true;
}

function pendingQuestionEqual(
  a: PendingConversationQuestion | null,
  b: PendingConversationQuestion | null
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.request === b.request &&
    a.responding === b.responding &&
    a.onRespond === b.onRespond &&
    statusActorsEqual(a.actor, b.actor)
  );
}

function childrenDockEqual(
  a: ConversationChildrenDock | null,
  b: ConversationChildrenDock | null
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.conversationId === b.conversationId && a.onOpenChild === b.onOpenChild
  );
}

function rateLimitEqual(
  a: ActiveConversationRateLimit | null,
  b: ActiveConversationRateLimit | null
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.conversationId === b.conversationId &&
    a.state === b.state &&
    a.onUpdateAutoResume === b.onUpdateAutoResume &&
    a.onCancelWait === b.onCancelWait
  );
}

const ConversationStatusContext =
  createContext<ConversationStatusContextValue | null>(null);
const ConversationStatusActionsContext =
  createContext<ConversationStatusActionsValue | null>(null);

type ConversationStatusState = {
  runtimeKey: string | undefined;
  notices: ConversationStatusNotice[];
  sessionBindReady: boolean;
  question: PendingConversationQuestion | null;
  permissions: PendingConversationPermission[];
  childrenDock: ConversationChildrenDock | null;
  rateLimit: ActiveConversationRateLimit | null;
};

function createEmptyStatusState(
  runtimeKey: string | undefined
): ConversationStatusState {
  return {
    runtimeKey,
    notices: EMPTY_NOTICES,
    sessionBindReady: false,
    question: null,
    permissions: EMPTY_PERMISSIONS,
    childrenDock: null,
    rateLimit: null,
  };
}

export function ConversationStatusProvider({
  children,
  enabled = true,
  runtimeKey,
}: {
  children: ReactNode;
  enabled?: boolean;
  runtimeKey?: string;
}) {
  const [state, setState] = useState<ConversationStatusState>(() =>
    createEmptyStatusState(runtimeKey)
  );
  const runtimeKeyRef = useRef(runtimeKey);
  runtimeKeyRef.current = runtimeKey;

  if (state.runtimeKey !== runtimeKey) {
    setState(createEmptyStatusState(runtimeKey));
  }

  const activeState =
    state.runtimeKey === runtimeKey
      ? state
      : createEmptyStatusState(runtimeKey);

  const setNotices = useCallback((next: ConversationStatusNotice[]) => {
    setState((prev) => {
      const base =
        prev.runtimeKey === runtimeKeyRef.current
          ? prev
          : createEmptyStatusState(runtimeKeyRef.current);
      if (statusNoticesEqual(base.notices, next)) {
        return base === prev ? prev : base;
      }
      return {
        ...base,
        notices: next.length === 0 ? EMPTY_NOTICES : next,
      };
    });
  }, []);

  const setSessionBindReady = useCallback((ready: boolean) => {
    setState((prev) => {
      const base =
        prev.runtimeKey === runtimeKeyRef.current
          ? prev
          : createEmptyStatusState(runtimeKeyRef.current);
      if (base.sessionBindReady === ready) {
        return base === prev ? prev : base;
      }
      return {
        ...base,
        sessionBindReady: ready,
      };
    });
  }, []);

  const setQuestion = useCallback(
    (next: PendingConversationQuestion | null) => {
      setState((prev) => {
        const base =
          prev.runtimeKey === runtimeKeyRef.current
            ? prev
            : createEmptyStatusState(runtimeKeyRef.current);
        if (pendingQuestionEqual(base.question, next)) {
          return base === prev ? prev : base;
        }
        return {
          ...base,
          question: next,
        };
      });
    },
    []
  );

  const setPermissions = useCallback(
    (next: PendingConversationPermission[]) => {
      setState((prev) => {
        const base =
          prev.runtimeKey === runtimeKeyRef.current
            ? prev
            : createEmptyStatusState(runtimeKeyRef.current);
        if (pendingPermissionsEqual(base.permissions, next)) {
          return base === prev ? prev : base;
        }
        return {
          ...base,
          permissions: next.length === 0 ? EMPTY_PERMISSIONS : next,
        };
      });
    },
    []
  );

  const setChildrenDock = useCallback(
    (next: ConversationChildrenDock | null) => {
      setState((prev) => {
        const base =
          prev.runtimeKey === runtimeKeyRef.current
            ? prev
            : createEmptyStatusState(runtimeKeyRef.current);
        if (childrenDockEqual(base.childrenDock, next)) {
          return base === prev ? prev : base;
        }
        return {
          ...base,
          childrenDock: next,
        };
      });
    },
    []
  );

  const setRateLimit = useCallback(
    (next: ActiveConversationRateLimit | null) => {
      setState((prev) => {
        const base =
          prev.runtimeKey === runtimeKeyRef.current
            ? prev
            : createEmptyStatusState(runtimeKeyRef.current);
        if (rateLimitEqual(base.rateLimit, next)) {
          return base === prev ? prev : base;
        }
        return {
          ...base,
          rateLimit: next,
        };
      });
    },
    []
  );

  const actionsValue = useMemo<ConversationStatusActionsValue>(
    () => ({
      enabled,
      setNotices,
      setSessionBindReady,
      setQuestion,
      setPermissions,
      setChildrenDock,
      setRateLimit,
    }),
    [
      enabled,
      setChildrenDock,
      setNotices,
      setPermissions,
      setQuestion,
      setRateLimit,
      setSessionBindReady,
    ]
  );

  const value = useMemo<ConversationStatusContextValue>(
    () => ({
      ...actionsValue,
      notices: activeState.notices,
      sessionBindReady: activeState.sessionBindReady,
      question: activeState.question,
      permissions: activeState.permissions,
      childrenDock: activeState.childrenDock,
      rateLimit: activeState.rateLimit,
    }),
    [
      actionsValue,
      activeState.childrenDock,
      activeState.notices,
      activeState.permissions,
      activeState.question,
      activeState.rateLimit,
      activeState.sessionBindReady,
    ]
  );

  return (
    <ConversationStatusActionsContext.Provider value={actionsValue}>
      <ConversationStatusContext.Provider value={value}>
        {children}
      </ConversationStatusContext.Provider>
    </ConversationStatusActionsContext.Provider>
  );
}

export function useConversationStatus(): ConversationStatusContextValue {
  const context = useContext(ConversationStatusContext);
  if (!context) {
    throw new Error(
      'useConversationStatus must be used within a ConversationStatusProvider'
    );
  }
  return context;
}

export function useOptionalConversationStatus(): ConversationStatusContextValue | null {
  return useContext(ConversationStatusContext);
}

/**
 * Stable actions + enabled accessor so writers (e.g. ConversationTimeline)
 * never re-render when status notices, permissions, or rate-limit state update.
 */
export function useOptionalConversationStatusActions(): ConversationStatusActionsValue | null {
  return useContext(ConversationStatusActionsContext);
}

/** Subscribes only to whether the composer status dock is enabled. */
export function useOptionalConversationStatusEnabled(): boolean {
  return useContext(ConversationStatusActionsContext)?.enabled ?? false;
}
