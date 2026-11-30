---
status: accepted
date: 2026-11-30
title: Per-Bot Connector Binding and Loopback MCP Credential Relay
scope: crates/bots, crates/services, crates/server, crates/dimo-mcp
---

# Per-Bot Connector Binding and Loopback MCP Credential Relay

## Context

In the legacy runtime (`delegation_runtime.rs`), global HTTP/SSE and stdio MCP servers were injected uniformly into every agent and Bot session with raw credentials, `product_mcp.rs` granted `superagent_scopes()` globally, and IM channels routed via in-memory raw session bindings without per-Bot access control.

## Decision

1. **Separate Credential Vault from Per-Bot Bindings**:
   - Account credentials (OAuth tokens, API keys, IM app secrets) live exclusively in Host Vault (`connector_accounts` metadata + OS Keychain / `0600` encrypted local fallback). Secrets never appear in `Bot Home` files or agent process environments.
   - Each Bot (or GroupSpace) explicitly declares its assigned MCP servers, IM channels, and Pulse webhook sources in `~/.dimo/bots/<slug>/connectors.json` synced to `bot_connector_bindings`.
2. **Loopback Per-Bot MCP Credential Relay (`POST /mcp/bot/:bot_id`)**:
   - Bot Coordinators and Bot Workers no longer receive global MCP server injections. They connect exclusively to their scoped loopback relay endpoint authenticated by an ephemeral session bearer token.
   - The relay filters `tools/list` and authorizes `tools/call` strictly against `bot_connector_bindings` (plus explicit `connector_grants` for Workers where `inheritable_by_workers = true`).
   - Outbound HTTP forwarding injects secrets inside Rust Host, disables cross-host `3xx` redirect following, and runs response secret redaction before returning payloads to models.
   - Product MCP permissions are split into least-privilege `TokenPermissions` scopes rather than granting `superagent_scopes()` by default.
3. **Per-Bot Bidirectional IM & `WhoCanAsk` Gate**:
   - IM channels (Feishu, Telegram, QQ, WeCom, Slack) bind directly to Bots or GroupSpaces, send immediate acknowledgement reactions, route replies via `pulse_outbox`, and enforce `WhoCanAsk` policies (`owner_only`, `allowlist`, `allowlist_with_approval`, `open`) that escalate unauthorized external requests into `BotItem(needs_you)` approvals.
   - Unbound capability requests use `connector_offer` to render one-click inline binding cards.

## Consequences

- Bots have strict tool isolation and zero credential exposure to model processes or exported Bot templates.
- Full binding schema and relay invariants live in [docs/specs/dimo-bot-v2.md](../specs/dimo-bot-v2.md).
