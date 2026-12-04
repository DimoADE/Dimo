-- Multi-project worktree bundle metadata on workspace_repos
ALTER TABLE workspace_repos ADD COLUMN member_dir_name TEXT;
ALTER TABLE workspace_repos ADD COLUMN source_project_id BLOB REFERENCES projects(id) ON DELETE SET NULL;
ALTER TABLE workspace_repos ADD COLUMN is_primary INTEGER NOT NULL DEFAULT 0;

-- Backfill existing single-repo workspace_repos rows as primary
UPDATE workspace_repos
SET is_primary = 1
WHERE workspace_id IN (
    SELECT workspace_id FROM workspace_repos GROUP BY workspace_id HAVING COUNT(*) = 1
);

-- Crash-safe intent journal for atomic multi-repo worktree bundle lifecycle operations
CREATE TABLE IF NOT EXISTS workspace_bundle_intents (
    id             BLOB PRIMARY KEY,
    workspace_id   BLOB NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    operation      TEXT NOT NULL CHECK (operation IN ('create', 'add_member', 'delete')),
    status         TEXT NOT NULL CHECK (status IN ('in_progress', 'completed', 'failed', 'rolled_back')),
    manifest_json  TEXT NOT NULL,
    last_error     TEXT,
    created_at     TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at     TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_workspace_bundle_intents_status
    ON workspace_bundle_intents(status, updated_at);

CREATE INDEX IF NOT EXISTS idx_workspace_bundle_intents_workspace
    ON workspace_bundle_intents(workspace_id, created_at);
