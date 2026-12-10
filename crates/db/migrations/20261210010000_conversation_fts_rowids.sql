-- Materialize conversation_fts_rowids in migrations so O(1) FTS row upserts and
-- deletes never execute runtime `CREATE TABLE IF NOT EXISTS` DDL on hot write paths.
CREATE TABLE IF NOT EXISTS conversation_fts_rowids (
    conversation_id TEXT NOT NULL,
    row_id TEXT NOT NULL,
    fts_rowid INTEGER NOT NULL,
    PRIMARY KEY (conversation_id, row_id)
);
