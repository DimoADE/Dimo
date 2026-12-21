-- Performance hardening hot-path partial/targeted indexes and redundant index cleanup.
-- See docs/specs/performance-hardening-architecture.md (Section 3.1).

-- 1. Active bot worker runs lookup (reconciliation / watchdog polling).
CREATE INDEX IF NOT EXISTS idx_bot_worker_runs_active_status
    ON bot_worker_runs (status)
    WHERE status IN ('preparing', 'running', 'waiting_for_input', 'usage_limit_paused');

-- 2. Replace legacy (agent_type, acp_session_id) index with direct (acp_session_id, created_at DESC)
--    so ACP session lookups hit a high-selectivity partial index directly.
DROP INDEX IF EXISTS idx_conversation_agent_bindings_acp_session;
CREATE INDEX IF NOT EXISTS idx_conversation_agent_bindings_acp_session
    ON conversation_agent_bindings (acp_session_id, created_at DESC)
    WHERE acp_session_id IS NOT NULL;

-- 3. Direct lookup of sessions by external_session_id without scanning agent_type prefix.
CREATE INDEX IF NOT EXISTS idx_sessions_external_session
    ON sessions (external_session_id)
    WHERE external_session_id IS NOT NULL;

-- 4. Attention inbox `sessions_in_review` partial covering order index.
CREATE INDEX IF NOT EXISTS idx_sessions_inreview_updated
    ON sessions (status, updated_at DESC)
    WHERE status = 'inreview';

-- 5. Attention inbox `failed_last_turns` partial index on terminal error statuses.
CREATE INDEX IF NOT EXISTS idx_conversation_turns_failed_status
    ON conversation_turns (status, conversation_id, ordinal)
    WHERE status IN ('failed', 'interrupted');

-- 6. Drop strictly redundant index to reduce write amplification and WAL churn:
--    - `idx_workflow_events_run` duplicates the inline `UNIQUE (run_id, sequence)` constraint index on `workflow_events`.
--    Note: `idx_conversation_events_turn_sequence (turn_id, sequence)` is intentionally retained
--    so `FOREIGN KEY (turn_id) REFERENCES conversation_turns(id) ON DELETE SET NULL` and
--    turn-scoped lookups never fall back to full `conversation_events` table scans.
DROP INDEX IF EXISTS idx_workflow_events_run;
