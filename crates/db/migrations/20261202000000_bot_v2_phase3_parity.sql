-- Dimo Bot v2 Phase 3 parity schema:
-- 1. Persist Bot avatar metadata (`avatar_json`) and global supervisor flag (`is_supervisor`) on `bots`.
-- 2. Persist GroupSpace tag hue (`tag_hue`) on `group_spaces_v2`.
-- 3. Persist GroupSpace v2 chat messages and dispatched Coordinator turn references (`group_chat_messages_v2`).

ALTER TABLE bots ADD COLUMN avatar_json TEXT;
ALTER TABLE bots ADD COLUMN is_supervisor INTEGER NOT NULL DEFAULT 0 CHECK (is_supervisor IN (0, 1));

ALTER TABLE group_spaces_v2 ADD COLUMN tag_hue TEXT;

CREATE TABLE IF NOT EXISTS group_chat_messages_v2 (
    id                    TEXT PRIMARY KEY NOT NULL,
    group_id              TEXT NOT NULL REFERENCES group_spaces_v2(id) ON DELETE CASCADE,
    sender_name           TEXT,
    content               TEXT NOT NULL,
    routed_bot_ids_json   TEXT NOT NULL DEFAULT '[]',
    dispatched_turns_json TEXT NOT NULL DEFAULT '[]',
    created_at            TEXT NOT NULL DEFAULT (datetime('now', 'subsec'))
);

CREATE INDEX IF NOT EXISTS idx_group_chat_messages_v2_group_created
    ON group_chat_messages_v2 (group_id, created_at ASC, id ASC);
