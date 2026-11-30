---
status: accepted
date: 2026-11-30
title: Bot Home File-First Directory and Global Bot Identity
scope: crates/bots, crates/db, crates/server, frontend
---

# Bot Home File-First Directory and Global Bot Identity

## Context

Legacy Dimo Bots were modeled as workspace-scoped chatroom seats (`collaboration_spaces.workspace_id`) with persona prompts in SQLite, memory scattered under `~/.dimo/spaces/direct_<id>/`, connectors in global settings, and rules in `pulse_rules`. This prevented users from treating a Bot as a portable, inspectable autonomous entity across projects and hosts.

## Decision

1. **Global Workspace-Independent Bot & Group Identity**:
   - `Bot` (`bots`) and `GroupSpace` (`group_spaces_v2`, `group_memberships_v2`) are global entities independent of any single project `workspace_id`.
   - Each Bot owns a dedicated filesystem home directory at `~/.dimo/bots/<slug>/`; each GroupSpace owns `~/.dimo/groups/<slug>/`.
2. **File-First Canonical Home + SQLite Runtime Authority**:
   - Human-editable, portable assets live as canonical files in `Bot Home`: `bot.json`, `SOUL.md`, `MEMORY.md`, `connectors.json` (secret-free), `memory/{topics,journal,archive.md,readd-guard.json,undo}`, `skills/`, `automations/`, `artifacts/`, and `collection/`.
   - Host-generated agent bootstrap files (`AGENTS.md`, `CLAUDE.md`) are rendered idempotently by Rust Host so any native or ACP engine reads the same Bot Home contract.
   - Transactional runtime state (`bots`, `bot_items`, `bot_worker_runs`, `bot_connector_bindings`, `memory_tidy_runs`, `conversation_events`, `pulse_*`) remains under SQLite single authority ([ADR-0091](0091-sqlite-single-authority-conversation-projection.md)).
3. **Safety, Watching & Secret-Scanned Sharing**:
   - All Bot Home writes enforce `canonicalize` path-traversal checks and atomic temp-file + `sync_all` + `rename` replacement.
   - File watcher notifications (200ms debounce) synchronize declarative config (`connectors.json`, `automations/*.json`) and drive live turn-context delta injection.
   - Portable `.dimo-bot.zip` exports exclude `.dimo/` runtime state and pass through a mandatory secret scanner before packaging.

## Consequences

- Bots are inspectable, editable in any IDE/file manager, versionable with Git, and portable across machines without leaking credentials.
- Detailed directory layout, schema contracts, and migration rules live in [docs/specs/dimo-bot-v2.md](../specs/dimo-bot-v2.md).
