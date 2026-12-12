# Dimo CLI — Built-in SaaS Connectors, Google Guided Setup, Approvals & Async Secrets

Always pass `--json`. Plaintext credentials, OAuth tokens, and Vault secrets NEVER enter CLI env vars or stdout — they remain inside Host `CredentialVault` with automatic OAuth refresh and `SecretScanner` redaction.

## Universal Connector Gateway (`dimo connector`)

| Command | Purpose |
| :--- | :--- |
| `dimo connector list [--bot <id>] [--provider <p>]` | List connected SaaS providers, accounts, enabled services, and granted tools. |
| `dimo connector tools <provider> [--bot <id>]` | List granted tool schemas for one provider (`google`, `slack`, `linear`, `github`). |
| `dimo connector call <provider> <tool> [--payload <json\|@file\|->] [--bot <id>]` | Invoke any native Host connector tool directly. |

## Ergonomic SaaS CLI Shortcuts

All shortcuts route through `connector.call` (or `connector.list` for `<provider> status`) and accept optional `--bot <id>`:

- **Google Workspace (`dimo google`)**:
  - `dimo google status`
  - `dimo google mail search [query] [--max-results <n>]` | `read <message-id>` | `draft --to <e> --subject <s> --body <b\|@file>` | `send [--draft-id <id> \| --to <e> --subject <s> --body <b>]`
  - `dimo google calendar list [--calendar <id>] [--time-min <ts>] [--time-max <ts>]` | `create --summary <t> --start <s> --end <e>` | `update <event-id> ...` | `delete <event-id>`
  - `dimo google drive search [query]` | `read <file-id>`
  - `dimo google docs append <document-id> --text <str\|@file\|->`
  - `dimo google sheets read <sheet-id> <range>` | `update <sheet-id> <range> --values <2d-json>`
  - `dimo google contacts search <query> [--limit <n>]`
- **Slack (`dimo slack`)**:
  - `dimo slack status` | `channels [--limit <n>]` | `users [--limit <n>]` | `read <channel-id> [--limit <n>]` | `post <channel-id> --text <str\|@file> [--thread-ts <ts>]` | `search <query> [--count <n>]`
- **Linear (`dimo linear`)**:
  - `dimo linear status` | `teams` | `search [query] [--limit <n>]` | `get <id>` | `create --team <id> --title <t> [--description <d>] [--priority <0..4>]` | `update <id> ...` | `comment <id> --body <text\|@file>`
- **GitHub (`dimo github`)**:
  - `dimo github status` | `repos [--per-page <n>]` | `file <owner/repo> <path> [--ref <r>]` | `issues <query>` | `issue-get <owner/repo> <n>` | `issue-create <owner/repo> --title <t> [--body <b>] [--label <l>...]` | `comment <owner/repo> <n> --body <b>` | `prs <owner/repo> [--state open\|closed\|all]` | `runs <owner/repo>`

## Connector Offers (Inline Non-Blocking Cards)

| Command | Flags & Notes |
| :--- | :--- |
| `dimo bot offer --provider <google\|slack\|linear\|github\|mcp\|...> --reason <text>` | Emit an interactive inline "Connect a service" card in chat and return immediately. Optional: `--binding <slug>`, `--kind mcp_server\|im_channel\|pulse_source`, `--name <label>`, `--endpoint <url>`, `--config <json\|@file>`, `--account <id>`, `--allow-tool <name>` (repeatable), `--inheritable`. |

## Google Guided Setup (8-Step Host-Persisted Run)

```bash
dimo bot google-setup status --json
dimo bot google-setup start [--new-app] --json
dimo bot google-setup step --step <account|project|apis|branding|links|publish|client|connect> --status <pending|active|needs-user|done|skipped|failed> [--note <text>] --json
dimo bot google-setup need-user --step <step> --note "Please sign in to Google Cloud" --json
dimo bot google-setup set [--account <email>] [--kind personal|work] [--project-id <id>] [--browser-page-id <id>] [--service gmail|calendar|drive]... --json
dimo bot google-setup check --json
dimo bot google-setup stop [--error <detail>] --json
```

## Interactive Questions, Async Secret Collection & Approvals

| Command | Flags & Notes |
| :--- | :--- |
| `dimo ask --question <q> [--header <h>] --option <label[::desc]> --option <label[::desc]> [--multi-select]` | Ask the user 1..=4 structured multiple-choice questions and wait for answers. For multi-question payloads, pass `--file <questions.json\|->`. |
| `dimo secret offer --key <field_id> --label <label> [--title <t>] [--reason <r>] [--scope bot\|project] [--delivery secret_ref\|file]` | Emit a masked Host Vault/Secret entry card and return immediately without exposing plaintext to the model. |
| `dimo approval request --title <t> --summary <s\|@file> [--space <id>] [--command <cmd>] [--async]` | Request human user approval before a destructive or privileged operation. |
| `dimo feedback check` / `dimo feedback commit --id <id>...` | Read or acknowledge real-time user steering notes for the active turn. |

## Security Rules
- Never ask the user to paste API keys or passwords into chat text; always emit `dimo secret offer` or `dimo bot offer`.
- Every `dimo` stdout payload is scanned by `SecretScanner::redact_text` before printing.
