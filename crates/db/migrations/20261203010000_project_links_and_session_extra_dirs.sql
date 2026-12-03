-- Persistent project-level directory links: targets either an existing Project or an arbitrary external directory.
CREATE TABLE IF NOT EXISTS project_links (
    id                 BLOB PRIMARY KEY,
    project_id         BLOB NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    target_project_id  BLOB REFERENCES projects(id) ON DELETE CASCADE,
    external_path      TEXT,
    label              TEXT,
    access_mode        TEXT NOT NULL DEFAULT 'read_write'
                       CHECK (access_mode IN ('read_write', 'read_only')),
    sort_order         INTEGER NOT NULL DEFAULT 0,
    created_at         TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at         TEXT NOT NULL DEFAULT (datetime('now')),
    CHECK (
        (target_project_id IS NOT NULL AND external_path IS NULL) OR
        (target_project_id IS NULL AND external_path IS NOT NULL)
    ),
    CHECK (target_project_id IS NULL OR target_project_id != project_id)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_project_links_target_project
    ON project_links(project_id, target_project_id)
    WHERE target_project_id IS NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_project_links_external_path
    ON project_links(project_id, external_path)
    WHERE external_path IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_project_links_project_id
    ON project_links(project_id, sort_order, created_at);

-- Session-scoped temporary directory mounts: isolated from project config and cleaned up on session delete.
CREATE TABLE IF NOT EXISTS session_extra_directories (
    id                 BLOB PRIMARY KEY,
    session_id         BLOB NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    target_project_id  BLOB REFERENCES projects(id) ON DELETE SET NULL,
    path               TEXT NOT NULL,
    label              TEXT,
    access_mode        TEXT NOT NULL DEFAULT 'read_write'
                       CHECK (access_mode IN ('read_write', 'read_only')),
    created_at         TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (session_id, path)
);

CREATE INDEX IF NOT EXISTS idx_session_extra_dirs_session_id
    ON session_extra_directories(session_id, created_at);
