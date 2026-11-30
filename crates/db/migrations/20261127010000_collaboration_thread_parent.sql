-- Extra Bot/Group sessions hang off a parent thread.
-- Bot extras: `direct:<member_id>/<session_uuid>`.
-- Group extras: a cloned GroupSpace whose thread.parent_thread_id is the primary group.
-- Pulse topic threads (`pulse:<member_id>:<topic>`) backfill onto the primary DM.

ALTER TABLE collaboration_threads ADD COLUMN parent_thread_id TEXT;

CREATE INDEX IF NOT EXISTS idx_collaboration_threads_parent
  ON collaboration_threads(parent_thread_id);

UPDATE collaboration_threads
SET parent_thread_id = 'direct:' || substr(id, 7, 36)
WHERE kind = 'direct'
  AND id LIKE 'pulse:%'
  AND parent_thread_id IS NULL
  AND length(substr(id, 7, 36)) = 36
  AND EXISTS (
    SELECT 1 FROM collaboration_threads p
    WHERE p.id = 'direct:' || substr(collaboration_threads.id, 7, 36)
  );
