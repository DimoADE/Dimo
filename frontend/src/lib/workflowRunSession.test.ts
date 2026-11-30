import { describe, expect, it } from 'vitest';
import {
  excludeWorkflowRunSessions,
  isWorkflowRunSession,
  WORKFLOW_RUN_EXECUTOR,
} from './workflowRunSession';

describe('workflowRunSession', () => {
  it('identifies DAG run shells by executor', () => {
    expect(isWorkflowRunSession({ executor: WORKFLOW_RUN_EXECUTOR })).toBe(
      true
    );
    expect(isWorkflowRunSession({ executor: 'codex' })).toBe(false);
    expect(isWorkflowRunSession({ executor: null })).toBe(false);
    expect(isWorkflowRunSession(undefined)).toBe(false);
  });

  it('drops workflow run shells from session lists', () => {
    const userSession = { id: 'user-1', executor: 'grok' };
    const workflowSession = {
      id: 'run-1',
      executor: WORKFLOW_RUN_EXECUTOR,
    };

    expect(excludeWorkflowRunSessions([userSession, workflowSession])).toEqual([
      userSession,
    ]);
  });
});
