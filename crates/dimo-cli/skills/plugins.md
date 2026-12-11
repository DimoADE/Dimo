# Dimo CLI — Unified Plugin Management, Authoring & `dimo x` Extensions

Always pass `--json` for structured output. All official and third-party v4 plugins use the exact same public contract with zero Host privilege.

## Host Runtime Plugin Controls (`dimo plugin`)

| Command | Purpose |
| :--- | :--- |
| `dimo plugin list` | List installed plugins and managed runtimes. |
| `dimo plugin info <plugin-id>` | Show detailed metadata, README summary, and contributions. |
| `dimo plugin enable <plugin-id>` / `disable <plugin-id>` | Enable or disable an installed plugin. |
| `dimo plugin install <path\|owner/name> [--tag <t>] [--conflict <m>]` | Install a plugin from a local path or the Marketplace. |
| `dimo plugin update <plugin-id>` | Update an installed plugin. |
| `dimo plugin uninstall <plugin-id> [--delete-data]` | Uninstall a plugin (retains plugin data unless `--delete-data`). |
| `dimo plugin logs <plugin-id> [--tail N] [--after <cursor>]` | Inspect recent plugin runtime logs. |
| `dimo plugin doctor <plugin-id>` | Run diagnostics (worker state, quarantine, missing runtimes, crashes). |
| `dimo plugin marketplace [query]` | Search the Dimo plugin marketplace catalog. |
| `dimo plugin mcp-status [plugin-id]` | Check Managed MCP server runtime status for plugins. |
| `dimo plugin invoke <plugin-id> <command> [--payload <json\|@file\|->]` | Invoke a plugin worker command directly. |
| `dimo plugin cli-alias list \| set <ns> <publisher/id> \| clear <ns>` | Manage disambiguating `dimo x <namespace>` aliases. |

## Local Plugin Authoring (Delegated to Bundled `plugin-cli`)

`dimo plugin init | validate | build | test | dev | reload | pack | toolchain | run [args...]` transparently forwards arguments and stdio to the bundled `@dimoai/plugin-cli` Node toolchain and returns its exact exit code.

## Isolated Plugin CLI Extensions (`dimo x`)

Plugins declaring `kind: "cli.command"` execute strictly under `dimo x` — they never register top-level commands or shadow official domains.

```bash
# Discover all active plugin namespaces, canonical keys, commands & conflicts
dimo x list --json
dimo x --help

# Invoke by short namespace (when unique or pinned)
dimo x <namespace> <subcommand> --flag value --json

# Invoke by collision-free canonical identity (always available)
dimo x <publisher>/<plugin-id> <subcommand> --flag value --json
```

### Handling Namespace Conflicts (Exit Code 5)
If two enabled plugins claim the same short namespace and no override exists, `dimo x <namespace>` fails closed with exit code `5` (`Conflict`). Resolve immediately by either:
1. Addressing the plugin canonically: `dimo x <publisher>/<plugin-id> <subcommand> --json`, or
2. Pinning the short name: `dimo plugin cli-alias set <namespace> <publisher>/<plugin-id>`.
