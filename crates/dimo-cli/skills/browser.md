# Dimo CLI — Built-in Browser Automation

Always pass `--json`. Every DOM interaction (`click`, `hover`, `type`, `press`, `select`, `upload`) operates on snapshot refs (`e1`, `e2`, ...) paired with the `generation` token from the most recent `dimo browser snapshot`.

## Tab & Profile Management

| Command | Flags & Notes |
| :--- | :--- |
| `dimo browser tabs` | List open pages in Dimo's built-in browser (`tabId`, title, URL, shared status). |
| `dimo browser open <url> [--profile <id>] [--no-wait]` | Open a new http(s) tab and wait for initial load. |
| `dimo browser navigate <url> [--tab <id>] [--no-wait]` | Point an existing shared tab at a new http(s) URL. |
| `dimo browser close [<tab_id>]` | Close a built-in browser tab. |
| `dimo browser profile list\|create\|set\|delete [--name <id>] [--tab <id>]` | Manage browser profiles. |

## Inspection, Rendering & Export

| Command | Flags & Notes |
| :--- | :--- |
| `dimo browser snapshot [--tab <id>] [--max-chars <n>]` | Read the ARIA accessibility tree, element refs (`e1`, `e2`, ...), and `generation` token. |
| `dimo browser console [--tab <id>] [--since <cursor>] [--min-level debug\|log\|info\|warn\|error] [--limit <n>]` | Read console logs and uncaught page errors since last navigation. |
| `dimo browser screenshot [--tab <id>] [--ref <eN>] [--generation <g>] [--max-width <px>] [--format png\|jpeg] [--over-ms <ms>] [--every-ms <ms>] [--reduced-motion] [--color-scheme light\|dark\|no-preference] [--out <path>]` | Capture viewport or cropped element screenshot (or animation contact sheet). |
| `dimo browser pdf [--out <path>] [--tab <id>]` | Export the active tab as a PDF. |
| `dimo browser annotations [--tab <id>]` | Read user-drawn visual annotations on a tab. |
| `dimo browser prefer [<tab_id>] [--tab <id>] [--reduced-motion] [--color-scheme light\|dark\|no-preference] [--no-settle]` | Apply deterministic rendering preferences before visual checks. |

## DOM Interactions & Waiting

Mutating actions (`click`, `type`, `press`, `select`, `eval`, `upload`) accept `--expect-url <url-or-prefix>`; if the page navigated away, the Host rejects with exit code `5` (`Conflict`).

| Command | Flags & Notes |
| :--- | :--- |
| `dimo browser click <ref> --generation <g> [--tab <id>] [--button left\|middle\|right] [--double-click] [--expect-url <url>]` | Scroll into view and click `<ref>`. |
| `dimo browser hover <ref> --generation <g> [--tab <id>]` | Move pointer over `<ref>` without clicking. |
| `dimo browser type <ref> [<text>] --generation <g> [--text <t\|@file\|->] [--value-stdin] [--secret-ref <sec_...>] [--submit] [--expect-url <url>] [--tab <id>]` | Type text, stdin value, or an out-of-band `--secret-ref` handle into an input. Never pass plaintext secrets in argv! |
| `dimo browser press <key> --generation <g> [--ref <eN>] [--expect-url <url>] [--tab <id>]` | Send keyboard key (`Enter`, `Escape`, `Tab`, `ArrowDown`, etc.). |
| `dimo browser select <ref> <value> --generation <g> [--expect-url <url>] [--tab <id>]` | Select an option on a `<select>` element by value or label. |
| `dimo browser eval <js\|@file\|-> [--expect-url <url>] [--tab <id>]` | Execute JavaScript on a control-shared tab. |
| `dimo browser upload --ref <eN> --files <p1,p2,...> [--generation <g>] [--expect-url <url>] [--tab <id>]` | Upload local files to a file input. |
| `dimo browser dialog accept\|dismiss [--text <str>] [--tab <id>]` | Accept or dismiss a JS alert/confirm/prompt dialog. |
| `dimo browser wait [--selector <css>] [--text <str>] [--url <url>] [--idle] [--timeout <ms>] [--tab <id>]` | Wait for DOM selector, text, URL, or idle state. |

## Session State (Storage & Cookies)

| Command | Flags & Notes |
| :--- | :--- |
| `dimo browser storage local\|session get\|set\|clear [--key <k>] [--value <v>] [--tab <id>]` | Inspect or mutate `localStorage` / `sessionStorage`. |
| `dimo browser cookie list\|get\|set\|clear [--domain <d>] [--name <n>] [--value <v>] [--url <u>] [--tab <id>]` | Inspect or mutate browser cookies. |

## Workflow Tips
1. Call `dimo browser snapshot --json` after every navigation or major click to refresh `generation` and refs.
2. For password/token fields, obtain an opaque `secretRef` via `dimo secret offer` and pass `--secret-ref <handle>` (or pipe via `--value-stdin`) to `dimo browser type`.
3. Pass `--expect-url` on mutating steps to prevent acting on a stale page after a redirect.
