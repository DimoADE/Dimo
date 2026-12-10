-- Enforce complete ON DELETE cascade / SET NULL semantics across all user-data
-- tables so PRAGMA foreign_keys = ON never triggers SQLITE_CONSTRAINT_FOREIGNKEY
-- (787) during Session / Workspace / Project / Bot deletion, and add the
-- durable fs_cleanup_outbox table for safe two-phase directory deletion.

-- Exit SQLx's implicit migration transaction so PRAGMA foreign_keys = OFF takes effect.
COMMIT TRANSACTION;

PRAGMA foreign_keys = OFF;

BEGIN TRANSACTION;

-- 1. Heal any pre-existing orphaned nullable references from legacy databases
--    without deleting user rows.
UPDATE projects
SET parent_project_id = NULL
WHERE parent_project_id IS NOT NULL
  AND parent_project_id NOT IN (SELECT id FROM projects);

UPDATE tasks
SET parent_workspace_id = NULL
WHERE parent_workspace_id IS NOT NULL
  AND parent_workspace_id NOT IN (SELECT id FROM workspaces);

UPDATE workspaces
SET parent_workspace_id = NULL
WHERE parent_workspace_id IS NOT NULL
  AND parent_workspace_id NOT IN (SELECT id FROM workspaces);

UPDATE workspaces
SET project_id = (
    SELECT t.project_id
    FROM tasks t
    WHERE t.id = workspaces.task_id
      AND t.project_id IN (SELECT id FROM projects)
)
WHERE project_id IS NOT NULL
  AND project_id NOT IN (SELECT id FROM projects);

UPDATE sessions
SET task_id = NULL
WHERE task_id IS NOT NULL
  AND task_id NOT IN (SELECT id FROM tasks);

UPDATE sessions
SET parent_session_id = NULL
WHERE parent_session_id IS NOT NULL
  AND parent_session_id NOT IN (SELECT id FROM sessions);

UPDATE sessions
SET active_agent_binding_id = NULL
WHERE active_agent_binding_id IS NOT NULL
  AND active_agent_binding_id NOT IN (SELECT id FROM conversation_agent_bindings);

UPDATE conversation_turns
SET agent_binding_id = NULL
WHERE agent_binding_id IS NOT NULL
  AND agent_binding_id NOT IN (SELECT id FROM conversation_agent_bindings);

UPDATE conversation_transcript_segments
SET binding_id = NULL
WHERE binding_id IS NOT NULL
  AND binding_id NOT IN (SELECT id FROM conversation_agent_bindings);

UPDATE conversation_handoffs
SET source_binding_id = NULL
WHERE source_binding_id IS NOT NULL
  AND source_binding_id NOT IN (SELECT id FROM conversation_agent_bindings);

UPDATE conversation_handoffs
SET target_binding_id = NULL
WHERE target_binding_id IS NOT NULL
  AND target_binding_id NOT IN (SELECT id FROM conversation_agent_bindings);

UPDATE conversation_events
SET turn_id = NULL
WHERE turn_id IS NOT NULL
  AND turn_id NOT IN (SELECT id FROM conversation_turns);

UPDATE conversation_events
SET binding_id = NULL
WHERE binding_id IS NOT NULL
  AND binding_id NOT IN (SELECT id FROM conversation_agent_bindings);

-- 2. Rebuild `projects` with ON DELETE SET NULL on `parent_project_id`.
CREATE TABLE projects_new (
    id                        BLOB PRIMARY KEY,
    name                      TEXT NOT NULL,
    default_agent_working_dir TEXT DEFAULT '',
    created_at                TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at                TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    default_main_branch       TEXT DEFAULT NULL,
    root_path                 TEXT NOT NULL DEFAULT '',
    parent_project_id         BLOB REFERENCES projects(id) ON DELETE SET NULL,
    hidden                    INTEGER NOT NULL DEFAULT 0
);

INSERT INTO projects_new (
    id, name, default_agent_working_dir, created_at, updated_at,
    default_main_branch, root_path, parent_project_id, hidden
)
SELECT
    id, name, default_agent_working_dir, created_at, updated_at,
    default_main_branch, root_path, parent_project_id, hidden
FROM projects;

DROP TABLE projects;
ALTER TABLE projects_new RENAME TO projects;

CREATE INDEX IF NOT EXISTS idx_projects_hidden ON projects(hidden);
CREATE INDEX IF NOT EXISTS idx_projects_parent_project_id ON projects(parent_project_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_projects_visible_root_path
    ON projects(root_path)
    WHERE hidden = 0 AND root_path != '';

-- 3. Rebuild `tasks` with ON DELETE SET NULL on `parent_workspace_id`.
CREATE TABLE tasks_new (
    id                  BLOB PRIMARY KEY,
    project_id          BLOB NOT NULL,
    title               TEXT NOT NULL,
    description         TEXT,
    status              TEXT NOT NULL DEFAULT 'todo'
                        CHECK (status IN ('todo','inprogress','done','cancelled','inreview')),
    created_at          TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at          TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    parent_workspace_id BLOB REFERENCES workspaces(id) ON DELETE SET NULL,
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);

INSERT INTO tasks_new (
    id, project_id, title, description, status, created_at, updated_at, parent_workspace_id
)
SELECT
    id, project_id, title, description, status, created_at, updated_at, parent_workspace_id
FROM tasks;

DROP TABLE tasks;
ALTER TABLE tasks_new RENAME TO tasks;

CREATE INDEX IF NOT EXISTS idx_tasks_parent_workspace_id ON tasks(parent_workspace_id);
CREATE INDEX IF NOT EXISTS idx_tasks_project_created_at ON tasks (project_id, created_at DESC);

-- 4. Rebuild `workspaces` with ON DELETE CASCADE on `project_id` and ON DELETE SET NULL on `parent_workspace_id`.
CREATE TABLE workspaces_new (
    id                  BLOB PRIMARY KEY,
    task_id             BLOB NOT NULL,
    created_at          TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at          TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    setup_completed_at  DATETIME,
    container_ref       TEXT,
    branch              TEXT NOT NULL DEFAULT 'main',
    agent_working_dir   TEXT DEFAULT '',
    archived            INTEGER NOT NULL DEFAULT 0,
    pinned              INTEGER NOT NULL DEFAULT 0,
    name                TEXT,
    use_worktree        BOOLEAN NOT NULL DEFAULT 1,
    project_id          BLOB REFERENCES projects(id) ON DELETE CASCADE,
    parent_workspace_id BLOB REFERENCES workspaces(id) ON DELETE SET NULL,
    FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE
);

INSERT INTO workspaces_new (
    id, task_id, created_at, updated_at, setup_completed_at, container_ref,
    branch, agent_working_dir, archived, pinned, name, use_worktree,
    project_id, parent_workspace_id
)
SELECT
    id, task_id, created_at, updated_at, setup_completed_at, container_ref,
    branch, agent_working_dir, archived, pinned, name, use_worktree,
    project_id, parent_workspace_id
FROM workspaces;

DROP TABLE workspaces;
ALTER TABLE workspaces_new RENAME TO workspaces;

CREATE INDEX IF NOT EXISTS idx_task_attempts_created_at
    ON workspaces (created_at DESC);
CREATE INDEX IF NOT EXISTS idx_task_attempts_task_id_created_at
    ON workspaces (task_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_workspaces_container_ref
    ON workspaces (container_ref)
    WHERE container_ref IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_workspaces_parent_workspace_id
    ON workspaces(parent_workspace_id);
CREATE INDEX IF NOT EXISTS idx_workspaces_project_id
    ON workspaces(project_id);

-- 5. Rebuild `sessions` breaking circular FK `active_agent_binding_id` and self-FK `parent_session_id` with ON DELETE SET NULL.
CREATE TABLE sessions_new (
    id                      BLOB PRIMARY KEY,
    workspace_id            BLOB NOT NULL,
    executor                TEXT,
    created_at              TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at              TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    name                    TEXT,
    status                  TEXT NOT NULL DEFAULT 'todo'
                            CHECK (status IN ('todo', 'inprogress', 'inreview', 'done', 'archived')),
    task_id                 BLOB REFERENCES tasks(id) ON DELETE CASCADE,
    initial_prompt          TEXT,
    external_session_id     TEXT,
    agent_type              TEXT,
    title_locked            INTEGER NOT NULL DEFAULT 0,
    pinned_at               TEXT,
    deleted_at              TEXT,
    message_count           INTEGER NOT NULL DEFAULT 0,
    model                   TEXT,
    parent_session_id       BLOB REFERENCES sessions(id) ON DELETE SET NULL,
    parent_tool_use_id      TEXT,
    delegation_call_id      TEXT,
    active_turn_id          BLOB,
    agent_id                TEXT,
    last_viewed_turn_id     BLOB,
    active_agent_binding_id BLOB REFERENCES conversation_agent_bindings(id) ON DELETE SET NULL,
    binding_revision        INTEGER NOT NULL DEFAULT 0,
    history_revision        INTEGER NOT NULL DEFAULT 0,
    legacy_jsonl_migrated   INTEGER NOT NULL DEFAULT 1,
    provider_instance_id    TEXT,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);

INSERT INTO sessions_new (
    id, workspace_id, executor, created_at, updated_at, name, status,
    task_id, initial_prompt, external_session_id, agent_type, title_locked,
    pinned_at, deleted_at, message_count, model, parent_session_id,
    parent_tool_use_id, delegation_call_id, active_turn_id, agent_id,
    last_viewed_turn_id, active_agent_binding_id, binding_revision,
    history_revision, legacy_jsonl_migrated, provider_instance_id
)
SELECT
    id, workspace_id, executor, created_at, updated_at, name, status,
    task_id, initial_prompt, external_session_id, agent_type, title_locked,
    pinned_at, deleted_at, message_count, model, parent_session_id,
    parent_tool_use_id, delegation_call_id, active_turn_id, agent_id,
    last_viewed_turn_id, active_agent_binding_id, binding_revision,
    history_revision, legacy_jsonl_migrated, provider_instance_id
FROM sessions;

DROP TABLE sessions;
ALTER TABLE sessions_new RENAME TO sessions;

CREATE INDEX IF NOT EXISTS idx_sessions_agent_external_session
    ON sessions(agent_type, external_session_id)
    WHERE external_session_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_sessions_agent_id
    ON sessions(agent_id, external_session_id)
    WHERE agent_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_sessions_agent_type
    ON sessions(agent_type)
    WHERE agent_type IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_sessions_delegation_call ON sessions (delegation_call_id);
CREATE INDEX IF NOT EXISTS idx_sessions_deleted_at ON sessions (deleted_at);
CREATE INDEX IF NOT EXISTS idx_sessions_parent_session ON sessions (parent_session_id);
CREATE INDEX IF NOT EXISTS idx_sessions_pinned_at ON sessions (pinned_at);
CREATE INDEX IF NOT EXISTS idx_sessions_task_id ON sessions(task_id);
CREATE INDEX IF NOT EXISTS idx_sessions_workspace_id ON sessions(workspace_id);
CREATE INDEX IF NOT EXISTS idx_sessions_workspace_id_created_at
    ON sessions (workspace_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_sessions_workspace_status ON sessions(workspace_id, status);

-- 6. Rebuild `conversation_turns` with ON DELETE SET NULL on `agent_binding_id`.
CREATE TABLE conversation_turns_new (
    id                            BLOB PRIMARY KEY,
    conversation_id               BLOB NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    ordinal                       INTEGER NOT NULL,
    prompt_id                     TEXT,
    role                          TEXT NOT NULL DEFAULT 'user_prompt'
                                  CHECK (role IN ('user_prompt')),
    text_preview                  TEXT,
    input_blocks_json             TEXT NOT NULL DEFAULT '[]',
    stop_reason                   TEXT,
    model                         TEXT,
    usage_json                    TEXT,
    error_json                    TEXT,
    started_at                    TEXT,
    completed_at                  TEXT,
    created_at                    TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at                    TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    status                        TEXT NOT NULL DEFAULT 'pending'
                                  CHECK (status IN (
                                      'pending','queued','running','blocked',
                                      'completed','failed','cancelled','interrupted'
                                  )),
    origin                        TEXT NOT NULL DEFAULT 'user',
    completion_effects_claimed_at TEXT,
    agent_binding_id              BLOB REFERENCES conversation_agent_bindings(id) ON DELETE SET NULL,
    UNIQUE(conversation_id, ordinal)
);

INSERT INTO conversation_turns_new (
    id, conversation_id, ordinal, prompt_id, role, text_preview, input_blocks_json,
    stop_reason, model, usage_json, error_json, started_at, completed_at,
    created_at, updated_at, status, origin, completion_effects_claimed_at, agent_binding_id
)
SELECT
    id, conversation_id, ordinal, prompt_id, role, text_preview, input_blocks_json,
    stop_reason, model, usage_json, error_json, started_at, completed_at,
    created_at, updated_at, status, origin, completion_effects_claimed_at, agent_binding_id
FROM conversation_turns;

DROP TABLE conversation_turns;
ALTER TABLE conversation_turns_new RENAME TO conversation_turns;

CREATE INDEX IF NOT EXISTS idx_conversation_turns_active
    ON conversation_turns (conversation_id, status)
    WHERE status IN ('pending', 'queued', 'running', 'blocked');
CREATE INDEX IF NOT EXISTS idx_conversation_turns_conversation_status
    ON conversation_turns(conversation_id, status, ordinal);
CREATE INDEX IF NOT EXISTS idx_conversation_turns_prompt
    ON conversation_turns(prompt_id)
    WHERE prompt_id IS NOT NULL;

-- 7. Rebuild `conversation_transcript_segments` with ON DELETE SET NULL on `binding_id`.
CREATE TABLE conversation_transcript_segments_new (
    id              BLOB PRIMARY KEY NOT NULL,
    conversation_id BLOB NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    ordinal         INTEGER NOT NULL,
    binding_id      BLOB REFERENCES conversation_agent_bindings(id) ON DELETE SET NULL,
    state           TEXT NOT NULL CHECK (state IN ('active', 'sealed')),
    sealed_length   INTEGER,
    digest          TEXT,
    created_at      TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    UNIQUE (conversation_id, ordinal)
);

INSERT INTO conversation_transcript_segments_new (
    id, conversation_id, ordinal, binding_id, state, sealed_length, digest, created_at
)
SELECT
    id, conversation_id, ordinal, binding_id, state, sealed_length, digest, created_at
FROM conversation_transcript_segments;

DROP TABLE conversation_transcript_segments;
ALTER TABLE conversation_transcript_segments_new RENAME TO conversation_transcript_segments;

CREATE UNIQUE INDEX IF NOT EXISTS conversation_transcript_one_active
    ON conversation_transcript_segments(conversation_id)
    WHERE state = 'active';

-- 8. Rebuild `conversation_handoffs` with ON DELETE SET NULL on `source_binding_id` & `target_binding_id`.
CREATE TABLE conversation_handoffs_new (
    id                BLOB PRIMARY KEY NOT NULL,
    conversation_id   BLOB NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn_id           BLOB NOT NULL UNIQUE REFERENCES conversation_turns(id) ON DELETE CASCADE,
    input_id          BLOB,
    source_binding_id BLOB REFERENCES conversation_agent_bindings(id) ON DELETE SET NULL,
    target_binding_id BLOB REFERENCES conversation_agent_bindings(id) ON DELETE SET NULL,
    history_revision  INTEGER NOT NULL,
    policy            TEXT NOT NULL CHECK (policy IN ('portable', 'fresh')),
    status            TEXT NOT NULL CHECK (status IN ('planned', 'sending', 'delivered', 'refused', 'uncertain', 'cancelled')),
    selection_json    TEXT NOT NULL,
    payload_digest    TEXT NOT NULL,
    evidence          TEXT,
    created_at        TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at        TEXT NOT NULL DEFAULT (datetime('now', 'subsec'))
);

INSERT INTO conversation_handoffs_new (
    id, conversation_id, turn_id, input_id, source_binding_id, target_binding_id,
    history_revision, policy, status, selection_json, payload_digest, evidence,
    created_at, updated_at
)
SELECT
    id, conversation_id, turn_id, input_id, source_binding_id, target_binding_id,
    history_revision, policy, status, selection_json, payload_digest, evidence,
    created_at, updated_at
FROM conversation_handoffs;

DROP TABLE conversation_handoffs;
ALTER TABLE conversation_handoffs_new RENAME TO conversation_handoffs;

-- 9. Rebuild `workflow_runs` with ON DELETE CASCADE on `definition_version_id` & `workspace_id`.
CREATE TABLE workflow_runs_new (
    id                    TEXT PRIMARY KEY NOT NULL,
    definition_version_id TEXT NOT NULL,
    workspace_id          TEXT NOT NULL,
    status                TEXT NOT NULL CHECK (status IN (
        'running', 'waiting', 'completed', 'failed', 'cancelled', 'interrupted', 'needs_review'
    )),
    input_json            TEXT NOT NULL,
    policy_json           TEXT NOT NULL,
    operation_id          TEXT NOT NULL UNIQUE,
    payload_digest        TEXT NOT NULL,
    principal_json        TEXT NOT NULL,
    deadline_at           TEXT NOT NULL,
    agent_calls_started   INTEGER NOT NULL DEFAULT 0,
    dispatch_ready        INTEGER NOT NULL DEFAULT 0 CHECK (dispatch_ready IN (0, 1)),
    last_sequence         INTEGER NOT NULL DEFAULT 0,
    created_at            TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at            TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    control_state         TEXT NOT NULL DEFAULT 'active'
                          CHECK (control_state IN ('active', 'pausing', 'paused')),
    pause_reason          TEXT,
    paused_at             TEXT,
    parent_run_id         TEXT,
    fork_step_id          TEXT,
    run_mode              TEXT NOT NULL DEFAULT 'standard'
                          CHECK (run_mode IN ('standard', 'debug_node', 'debug_downstream')),
    FOREIGN KEY (definition_version_id) REFERENCES workflow_definition_versions(id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);

INSERT INTO workflow_runs_new (
    id, definition_version_id, workspace_id, status, input_json, policy_json,
    operation_id, payload_digest, principal_json, deadline_at,
    agent_calls_started, dispatch_ready, last_sequence, created_at, updated_at,
    control_state, pause_reason, paused_at, parent_run_id, fork_step_id, run_mode
)
SELECT
    id, definition_version_id, workspace_id, status, input_json, policy_json,
    operation_id, payload_digest, principal_json, deadline_at,
    agent_calls_started, dispatch_ready, last_sequence, created_at, updated_at,
    control_state, pause_reason, paused_at, parent_run_id, fork_step_id, run_mode
FROM workflow_runs;

DROP TABLE workflow_runs;
ALTER TABLE workflow_runs_new RENAME TO workflow_runs;

CREATE INDEX IF NOT EXISTS idx_workflow_runs_dispatch_control
    ON workflow_runs (control_state, status, dispatch_ready, created_at, id);
CREATE INDEX IF NOT EXISTS idx_workflow_runs_parent
    ON workflow_runs (parent_run_id, created_at, id);
CREATE INDEX IF NOT EXISTS idx_workflow_runs_status
    ON workflow_runs (status, created_at, id);

-- 10. Durable outbox for two-phase filesystem directory deletion (Bot / Group / Worktree)
--     so Windows ERROR_SHARING_VIOLATION / locked files never leave broken DB state
--     or permanent orphan directories.
CREATE TABLE IF NOT EXISTS fs_cleanup_outbox (
    id            TEXT PRIMARY KEY NOT NULL,
    resource_kind TEXT NOT NULL CHECK (resource_kind IN ('bot', 'group', 'worktree')),
    resource_id   TEXT NOT NULL,
    target_path   TEXT NOT NULL,
    state         TEXT NOT NULL DEFAULT 'deleting'
                  CHECK (state IN ('deleting', 'pending_retry', 'completed', 'abandoned')),
    attempts      INTEGER NOT NULL DEFAULT 0,
    last_error    TEXT,
    created_at    TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at    TEXT NOT NULL DEFAULT (datetime('now', 'subsec'))
);

CREATE INDEX IF NOT EXISTS idx_fs_cleanup_outbox_state
    ON fs_cleanup_outbox (state, updated_at);

PRAGMA foreign_key_check;

COMMIT;

PRAGMA foreign_keys = ON;

-- Re-enter transaction for SQLx migrator epilogue.
BEGIN TRANSACTION;
