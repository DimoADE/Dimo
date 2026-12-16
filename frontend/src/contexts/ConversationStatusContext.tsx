import {
  createContext,
  useCallback,
  useContext,
  useMemo,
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

export function ConversationStatusProvider({
  children,
  enabled = true,
}: {
  children: ReactNode;
  enabled?: boolean;
}) {
  const [notices, setNoticesState] =
    useState<ConversationStatusNotice[]>(EMPTY_NOTICES);
  const [sessionBindReady, setSessionBindReady] = useState(false);
  const [question, setQuestionState] =
    useState<PendingConversationQuestion | null>(null);
  const [permissions, setPermissionsState] =
    useState<PendingConversationPermission[]>(EMPTY_PERMISSIONS);
  const [childrenDock, setChildrenDockState] =
    useState<ConversationChildrenDock | null>(null);
  const [rateLimit, setRateLimitState] =
    useState<ActiveConversationRateLimit | null>(null);

  const setNotices = useCallback((next: ConversationStatusNotice[]) => {
    setNoticesState((prev) => {
      if (statusNoticesEqual(prev, next)) return prev;
      return next.length === 0 ? EMPTY_NOTICES : next;
    });
  }, []);

  const setQuestion = useCallback(
    (next: PendingConversationQuestion | null) => {
      setQuestionState((prev) => (pendingQuestionEqual(prev, next) ? prev : next));
    },
    []
  );

  const setPermissions = useCallback(
    (next: PendingConversationPermission[]) => {
      setPermissionsState((prev) => {
        if (pendingPermissionsEqual(prev, next)) return prev;
        return next.length === 0 ? EMPTY_PERMISSIONS : next;
      });
    },
    []
  );

  const setChildrenDock = useCallback(
    (next: ConversationChildrenDock | null) => {
      setChildrenDockState((prev) =>
        childrenDockEqual(prev, next) ? prev : next
      );
    },
    []
  );

  const setRateLimit = useCallback(
    (next: ActiveConversationRateLimit | null) => {
      setRateLimitState((prev) => (rateLimitEqual(prev, next) ? prev : next));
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
    ]
  );

  const value = useMemo<ConversationStatusContextValue>(
    () => ({
      ...actionsValue,
      notices,
      sessionBindReady,
      question,
      permissions,
      childrenDock,
      rateLimit,
    }),
    [
      actionsValue,
      childrenDock,
      notices,
      permissions,
      question,
      rateLimit,
      sessionBindReady,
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
