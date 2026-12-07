-- 1. Rebuild workspace_bundle_intents so deleting a workspace row sets workspace_id = NULL
--    instead of cascading away an in_progress crash-recovery intent.
CREATE TABLE workspace_bundle_intents_new (
    id             BLOB PRIMARY KEY,
    workspace_id   BLOB REFERENCES workspaces(id) ON DELETE SET NULL,
    operation      TEXT NOT NULL CHECK (operation IN ('create', 'add_member', 'delete')),
    status         TEXT NOT NULL CHECK (status IN ('in_progress', 'completed', 'failed', 'rolled_back')),
    manifest_json  TEXT NOT NULL,
    last_error     TEXT,
    created_at     TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at     TEXT NOT NULL DEFAULT (datetime('now'))
);

INSERT INTO workspace_bundle_intents_new (
    id, workspace_id, operation, status, manifest_json, last_error, created_at, updated_at
)
SELECT
    id, workspace_id, operation, status, manifest_json, last_error, created_at, updated_at
FROM workspace_bundle_intents;

DROP TABLE workspace_bundle_intents;
ALTER TABLE workspace_bundle_intents_new RENAME TO workspace_bundle_intents;

CREATE INDEX IF NOT EXISTS idx_workspace_bundle_intents_status
    ON workspace_bundle_intents(status, updated_at);

CREATE INDEX IF NOT EXISTS idx_workspace_bundle_intents_workspace
    ON workspace_bundle_intents(workspace_id, created_at);

-- 2. Backfill is_primary = 1 on the earliest repo of any pre-existing multi-repo workspace
--    that currently has no primary repo marked.
UPDATE workspace_repos
SET is_primary = 1
WHERE id IN (
    SELECT first_id
    FROM (
        SELECT
            wr.id AS first_id,
            ROW_NUMBER() OVER (
                PARTITION BY wr.workspace_id
                ORDER BY wr.created_at ASC, wr.id ASC
            ) AS rn
        FROM workspace_repos wr
        WHERE wr.workspace_id IN (
            SELECT workspace_id
            FROM workspace_repos
            GROUP BY workspace_id
            HAVING COUNT(*) > 1 AND SUM(is_primary) = 0
        )
    )
    WHERE rn = 1
);

-- 3. Enforce single primary repo and unique non-null member_dir_name per workspace,
--    and index FK target columns used during project deletion cascades / SET NULL.
CREATE UNIQUE INDEX IF NOT EXISTS idx_workspace_repos_one_primary
    ON workspace_repos(workspace_id)
    WHERE is_primary = 1;

CREATE UNIQUE INDEX IF NOT EXISTS idx_workspace_repos_member_dir_unique
    ON workspace_repos(workspace_id, member_dir_name)
    WHERE member_dir_name IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_workspace_repos_source_project
    ON workspace_repos(source_project_id)
    WHERE source_project_id IS NOT NULL;

-- Note: idx_project_links_target_project already exists on (project_id, target_project_id)
-- from 20261203010000; create a separate leading-column index on target_project_id for FK cascades.
CREATE INDEX IF NOT EXISTS idx_project_links_target_project_id
    ON project_links(target_project_id)
    WHERE target_project_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_session_extra_dirs_target_project
    ON session_extra_directories(target_project_id)
    WHERE target_project_id IS NOT NULL;
