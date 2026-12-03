-- Dimo Bot v2 Group chat multi-session support:
-- 1. Persist GroupSpace chat sessions (`group_chat_sessions_v2`), distinguishing the primary session from extra sessions.
-- 2. Scope `group_chat_messages_v2` rows to a session via nullable `session_id` (NULL maps to the group's primary session).

CREATE TABLE IF NOT EXISTS group_chat_sessions_v2 (
    id         TEXT PRIMARY KEY NOT NULL,
    group_id   TEXT NOT NULL REFERENCES group_spaces_v2(id) ON DELETE CASCADE,
    name       TEXT,
    is_primary INTEGER NOT NULL DEFAULT 0 CHECK (is_primary IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now', 'subsec'))
);

CREATE INDEX IF NOT EXISTS idx_group_chat_sessions_v2_group_updated
    ON group_chat_sessions_v2 (group_id, updated_at DESC, id ASC);

ALTER TABLE group_chat_messages_v2 ADD COLUMN session_id TEXT;

CREATE INDEX IF NOT EXISTS idx_group_chat_messages_v2_group_session_created
    ON group_chat_messages_v2 (group_id, session_id, created_at ASC, id ASC);
