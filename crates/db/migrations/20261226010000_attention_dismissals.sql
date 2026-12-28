-- Dismissing an occurrence never changes the underlying session or turn.
CREATE TABLE attention_dismissals (
    session_id     BLOB NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    kind           TEXT NOT NULL CHECK (kind IN ('TURN_FAILED', 'TURN_INTERRUPTED', 'IN_REVIEW')),
    happened_at_ms INTEGER,
    PRIMARY KEY (session_id, kind)
);
