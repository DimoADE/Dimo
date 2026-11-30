-- Dimo Bot v2 core persistence schema (ADR-0093..ADR-0096, docs/specs/dimo-bot-v2.md).

CREATE TABLE IF NOT EXISTS bots (
    id               TEXT PRIMARY KEY NOT NULL,
    slug             TEXT NOT NULL UNIQUE,
    name             TEXT NOT NULL,
    home_path        TEXT NOT NULL UNIQUE,
    default_agent_id TEXT,
    default_model    TEXT,
    status           TEXT NOT NULL DEFAULT 'active'
                     CHECK (status IN ('active', 'paused', 'archived')),
    created_at       TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at       TEXT NOT NULL DEFAULT (datetime('now', 'subsec'))
);

CREATE INDEX IF NOT EXISTS idx_bots_status_updated
    ON bots (status, updated_at DESC);

CREATE TABLE IF NOT EXISTS group_spaces_v2 (
    id              TEXT PRIMARY KEY NOT NULL,
    slug            TEXT NOT NULL UNIQUE,
    name            TEXT NOT NULL,
    home_path       TEXT NOT NULL UNIQUE,
    governance_mode TEXT NOT NULL DEFAULT 'lead_coordinated'
                    CHECK (governance_mode IN ('supervisor_led', 'lead_coordinated', 'peer_round_robin')),
    status          TEXT NOT NULL DEFAULT 'active'
                    CHECK (status IN ('active', 'paused', 'archived')),
    created_at      TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at      TEXT NOT NULL DEFAULT (datetime('now', 'subsec'))
);

CREATE INDEX IF NOT EXISTS idx_group_spaces_v2_status_updated
    ON group_spaces_v2 (status, updated_at DESC);

CREATE TABLE IF NOT EXISTS group_memberships_v2 (
    id         TEXT PRIMARY KEY NOT NULL,
    group_id   TEXT NOT NULL REFERENCES group_spaces_v2(id) ON DELETE CASCADE,
    bot_id     TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    role       TEXT NOT NULL DEFAULT 'member'
               CHECK (role IN ('supervisor', 'lead', 'member')),
    created_at TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    UNIQUE (group_id, bot_id)
);

CREATE INDEX IF NOT EXISTS idx_group_memberships_v2_group
    ON group_memberships_v2 (group_id, role);

CREATE INDEX IF NOT EXISTS idx_group_memberships_v2_bot
    ON group_memberships_v2 (bot_id);

CREATE TABLE IF NOT EXISTS bot_items (
    id                  TEXT PRIMARY KEY NOT NULL,
    bot_id              TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    group_id            TEXT REFERENCES group_spaces_v2(id) ON DELETE SET NULL,
    parent_item_id      TEXT REFERENCES bot_items(id) ON DELETE SET NULL,
    title               TEXT NOT NULL,
    summary             TEXT NOT NULL DEFAULT '',
    status              TEXT NOT NULL DEFAULT 'open'
                        CHECK (status IN ('open', 'working', 'needs_you', 'waiting', 'done', 'dismissed')),
    priority            TEXT NOT NULL DEFAULT 'normal'
                        CHECK (priority IN ('low', 'normal', 'high', 'urgent')),
    source_kind         TEXT NOT NULL DEFAULT 'user'
                        CHECK (source_kind IN ('user', 'im', 'pulse', 'look_around', 'group', 'system')),
    source_ref          TEXT,
    needs_you_reason    TEXT,
    needs_you_payload   TEXT,
    waiting_until       TEXT,
    waiting_event_topic TEXT,
    version             INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
    created_at          TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at          TEXT NOT NULL DEFAULT (datetime('now', 'subsec'))
);

CREATE INDEX IF NOT EXISTS idx_bot_items_bot_status_updated
    ON bot_items (bot_id, status, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_bot_items_group_status
    ON bot_items (group_id, status, updated_at DESC)
    WHERE group_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_bot_items_parent
    ON bot_items (parent_item_id)
    WHERE parent_item_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_bot_items_waiting_until
    ON bot_items (waiting_until)
    WHERE status = 'waiting' AND waiting_until IS NOT NULL;

CREATE TABLE IF NOT EXISTS bot_worker_runs (
    id                    TEXT PRIMARY KEY NOT NULL,
    item_id               TEXT NOT NULL REFERENCES bot_items(id) ON DELETE CASCADE,
    bot_id                TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    delegation_run_id     TEXT,
    conversation_id       TEXT,
    role_label            TEXT,
    target_environment_id TEXT,
    target_project_id     TEXT,
    worktree_strategy     TEXT NOT NULL DEFAULT 'new_worktree'
                          CHECK (worktree_strategy IN ('new_worktree', 'existing_worktree', 'root', 'scratch')),
    worktree_path         TEXT,
    git_branch            TEXT,
    agent_id              TEXT NOT NULL,
    model_id              TEXT,
    status                TEXT NOT NULL DEFAULT 'preparing'
                          CHECK (status IN (
                              'preparing',
                              'running',
                              'waiting_for_input',
                              'usage_limit_paused',
                              'completed',
                              'failed',
                              'cancelled',
                              'handed_over'
                          )),
    progress_phase        TEXT,
    result_summary        TEXT,
    error_message         TEXT,
    handed_over_at        TEXT,
    created_at            TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at            TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    finished_at           TEXT
);

CREATE INDEX IF NOT EXISTS idx_bot_worker_runs_item
    ON bot_worker_runs (item_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_bot_worker_runs_bot_status
    ON bot_worker_runs (bot_id, status, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_bot_worker_runs_conversation
    ON bot_worker_runs (conversation_id)
    WHERE conversation_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_bot_worker_runs_delegation
    ON bot_worker_runs (delegation_run_id)
    WHERE delegation_run_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS connector_accounts (
    id         TEXT PRIMARY KEY NOT NULL,
    provider   TEXT NOT NULL,
    label      TEXT NOT NULL,
    vault_key  TEXT NOT NULL UNIQUE,
    auth_kind  TEXT NOT NULL DEFAULT 'api_key'
               CHECK (auth_kind IN ('oauth', 'api_key', 'bot_token', 'app_secret', 'none')),
    status     TEXT NOT NULL DEFAULT 'active'
               CHECK (status IN ('active', 'expired', 'revoked', 'error')),
    created_at TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now', 'subsec'))
);

CREATE INDEX IF NOT EXISTS idx_connector_accounts_provider_status
    ON connector_accounts (provider, status);

CREATE TABLE IF NOT EXISTS bot_connector_bindings (
    id                     TEXT PRIMARY KEY NOT NULL,
    owner_kind             TEXT NOT NULL CHECK (owner_kind IN ('bot', 'group')),
    owner_id               TEXT NOT NULL,
    binding_id             TEXT NOT NULL,
    connector_kind         TEXT NOT NULL
                           CHECK (connector_kind IN ('mcp_server', 'im_channel', 'pulse_source')),
    account_id             TEXT REFERENCES connector_accounts(id) ON DELETE SET NULL,
    config_json            TEXT NOT NULL DEFAULT '{}',
    allowed_tools_json     TEXT NOT NULL DEFAULT '[]',
    inheritable_by_workers INTEGER NOT NULL DEFAULT 0 CHECK (inheritable_by_workers IN (0, 1)),
    who_can_ask_json       TEXT,
    enabled                INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at             TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    updated_at             TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    UNIQUE (owner_kind, owner_id, binding_id)
);

CREATE INDEX IF NOT EXISTS idx_bot_connector_bindings_owner
    ON bot_connector_bindings (owner_kind, owner_id, enabled);

CREATE INDEX IF NOT EXISTS idx_bot_connector_bindings_kind_enabled
    ON bot_connector_bindings (connector_kind, enabled);

CREATE INDEX IF NOT EXISTS idx_bot_connector_bindings_account
    ON bot_connector_bindings (account_id)
    WHERE account_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS memory_tidy_runs (
    id                 TEXT PRIMARY KEY NOT NULL,
    bot_id             TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    status             TEXT NOT NULL DEFAULT 'running'
                       CHECK (status IN ('running', 'committed', 'rejected', 'undone', 'failed')),
    pre_hash           TEXT NOT NULL,
    post_hash          TEXT,
    loss_ratio         REAL,
    diff_summary_json  TEXT,
    undo_snapshot_path TEXT,
    error_message      TEXT,
    created_at         TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
    finished_at        TEXT
);

CREATE INDEX IF NOT EXISTS idx_memory_tidy_runs_bot_created
    ON memory_tidy_runs (bot_id, created_at DESC);
