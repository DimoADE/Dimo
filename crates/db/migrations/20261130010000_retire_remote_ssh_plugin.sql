-- Retire standalone Remote SSH plugin ('dimo.remote-ssh' / 'vibex.remote-ssh').
-- Remote SSH provisioning and tunneling are now built-in Host capabilities.
-- Intentionally preserves plugin_kv_storage rows so the built-in SSH cache
-- can migrate legacy connection history and saved credentials on first load.

DELETE FROM plugin_contributions_v4
WHERE plugin_id IN ('dimo.remote-ssh', 'vibex.remote-ssh');

DELETE FROM plugin_generations_v4
WHERE plugin_id IN ('dimo.remote-ssh', 'vibex.remote-ssh');

DELETE FROM plugin_activation_intents_v4
WHERE plugin_id IN ('dimo.remote-ssh', 'vibex.remote-ssh');

DELETE FROM plugin_runtime_locks_v4
WHERE plugin_id IN ('dimo.remote-ssh', 'vibex.remote-ssh');

DELETE FROM plugin_packages_v4
WHERE plugin_id IN ('dimo.remote-ssh', 'vibex.remote-ssh');

DELETE FROM plugin_conversation_bindings
WHERE plugin_id IN ('dimo.remote-ssh', 'vibex.remote-ssh');

DELETE FROM plugin_installations_v4
WHERE plugin_id IN ('dimo.remote-ssh', 'vibex.remote-ssh');
