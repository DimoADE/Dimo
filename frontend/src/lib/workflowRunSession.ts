/** DAG run shells persist as sessions with this executor so the runtime can attach turns. */
export const WORKFLOW_RUN_EXECUTOR = 'workflow';

export function isWorkflowRunSession(
  session: { executor?: string | null } | null | undefined
): boolean {
  return session?.executor === WORKFLOW_RUN_EXECUTOR;
}

export function excludeWorkflowRunSessions<
  T extends { executor?: string | null },
>(sessions: readonly T[]): T[] {
  return sessions.filter((session) => !isWorkflowRunSession(session));
}
