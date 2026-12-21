-- Hide synthetic Bot Home / Group Home projects so internal bot directories
-- never appear in user project lists.
UPDATE projects
SET hidden = 1,
    updated_at = datetime('now', 'subsec')
WHERE hidden = 0
  AND (
    name LIKE 'Bot Home: %'
    OR root_path IN (SELECT home_path FROM bots)
    OR root_path IN (SELECT home_path FROM group_spaces_v2)
  );
