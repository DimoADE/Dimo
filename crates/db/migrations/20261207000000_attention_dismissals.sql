-- Attention inbox items the user explicitly dismissed. The inbox itself is
-- derived from live state (pending permissions, failed turns, sessions in
-- review), so dismissal cannot delete anything: it records that the user has
-- seen this exact occurrence, and the list filters those out.
--
-- `happened_at_ms` is the item's timestamp at dismissal time. A newer
-- occurrence of the same (kind, session) is a different event and surfaces
-- again.
--
-- Only dismissible kinds are stored: PENDING_PERMISSION / PENDING_QUESTION mean
-- an agent is blocked right now, so hiding them would hide work that must be
-- acted on. The command rejects those kinds.
CREATE TABLE IF NOT EXISTS attention_dismissals (
    kind            TEXT NOT NULL,
    session_id      BLOB NOT NULL,
    happened_at_ms  INTEGER,
    dismissed_at    TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    PRIMARY KEY (kind, session_id),
    FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_attention_dismissals_session
    ON attention_dismissals (session_id);
