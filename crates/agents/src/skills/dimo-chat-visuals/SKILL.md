---
name: dimo-chat-visuals
description: Render interactive HTML/CSS/SVG/JS UI directly inline inside Dimo chat messages (workspace sessions and Bot spaces) using complete fenced `html` documents or `::dimo-visual{file="..." title="..."}` directives. Use whenever showing UI mockups, design demos, interactive prototypes, charts, diagrams, dashboards, comparison tables, or rich visual reports inline in chat instead of static screenshots or plain markdown.
---

# Dimo Inline Chat Visuals

Dimo renders interactive, sandboxed HTML visuals directly inside chat messages (both workspace sessions and Bot spaces). Use this capability whenever a live UI mockup, interactive demo, chart, diagram, or structured visual communicates better than plain Markdown or a static screenshot.

## Output Modes

Choose the simplest mode that fits the task:

### 1. Inline Fenced HTML Document (Default for Self-Contained Demos)

Emit a **complete HTML document** starting with `<!DOCTYPE html>` (or `<html>`) inside a fenced ` ```html ` block:

````markdown
```html
<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>Demo Title</title>
  <style>/* styles using Dimo theme tokens */</style>
</head>
<body>
  <!-- interactive UI -->
</body>
</html>
```
````

- While streaming, Dimo displays syntax-highlighted code with zero iframe thrash.
- Once streaming completes, complete HTML documents automatically render as a live interactive preview with 1-click **Source / Preview**, **Open in Tab**, **Copy Path**, and **Fullscreen** controls.
- Smaller HTML snippets without `<!DOCTYPE html>` / `<html>` stay in Code view by default (with a 1-click Preview button).

### 2. File-Backed Visual Directive (Best for Large, Reusable, or Iteratively Edited Visuals)

Write the HTML file inside the workspace—prefer `.vibe-images/html-previews/<slug>.html` for throwaway demos so project source files stay clean—then output a standalone directive line outside any code fence:

```markdown
::dimo-visual{file=".vibe-images/html-previews/status-bar-demos.html" title="Status Bar Demos"}
```

- **`file` must be a workspace-relative `.html` or `.htm` path**: never use absolute paths (`C:\...`, `/tmp/...`), URI schemes (`file://...`), or `..` parent traversal, or the directive will be ignored.
- Up to **8 visuals per message** are rendered.
- Editing the workspace `.html` file live-reloads the inline preview automatically.
- Markdown links to workspace `.html` / `.htm` files (outside code fences) also auto-attach a live preview beneath their paragraph.

## Theme Integration (Light & Dark Hot-Sync)

Dimo injects live theme CSS variables into `:root` and hot-syncs theme switches (`<html class="dark">` and `color-scheme`) without reloading the iframe. Style against these tokens instead of hardcoding opaque page backgrounds:

- Surfaces & text: `--background`, `--foreground`, `--card`, `--card-foreground`, `--muted`, `--muted-foreground`, `--border`
- Accents & status: `--primary`, `--primary-foreground`, `--accent`, `--accent-foreground`, `--destructive`
- Geometry & fonts: `--radius`, `--font-sans`, `--font-mono`
- Chart palette: `--chart-1`, `--chart-2`, `--chart-3`, `--chart-4`, `--chart-5`

Keep `body { background: transparent; }` (the default) so cards sit naturally in the transcript stream.

## Layout & Auto-Sizing Rules

- Dimo auto-resizes the iframe to `document.body` height and clamps it to **80px–2000px**.
- **Never** use `height: 100vh` or `min-height: 100vh` on `html` or `body`—it creates a resize feedback loop and trips the height governor.
- Keep layouts responsive across typical chat widths (`560px`–`960px`) with no horizontal overflow.
- When showing multiple design options side by side or in tabs, build a clean switcher or stacked cards inside a single visual rather than spamming many separate iframes.

## Sandbox & CSP Constraints

Visuals run inside `<iframe sandbox="allow-scripts allow-forms">` with strict containment:

- **No network egress (`connect-src 'none'`)**: do not use `fetch`, `XMLHttpRequest`, or `WebSocket`. Embed all sample data inline in the HTML/JS.
- **No popups, navigation, nested iframes, or form submission**: links (`<a href="https://...">`) are mediated by the host; clicking `<img>` opens Dimo's lightbox.
- **Allowlisted CDNs (standard mode)**:
  - Scripts: `https://cdn.jsdelivr.net`, `https://unpkg.com`, `https://cdnjs.cloudflare.com`, `https://esm.sh`
  - Styles: `https://cdn.jsdelivr.net`, `https://unpkg.com`, `https://cdnjs.cloudflare.com`, `https://fonts.googleapis.com`
  - Fonts: `data:`, `https://fonts.gstatic.com`, `https://cdn.jsdelivr.net`, `https://cdnjs.cloudflare.com`
  - Images: `data:`, `blob:`, `https:`
- **Local image isolation**: in file-backed visuals, referencing local workspace images (`<img src="...">` / CSS `url(...)`, up to 16 images, 5 MB each) causes Dimo to inline them as `data:` URIs and switch the frame to **isolated CSP**, which disables author `<script>` tags and external CDNs. Keep interactive JS visuals self-contained (inline SVG/CSS) without local workspace image references.

## When Not to Use

Skip inline HTML visuals for short text answers, simple Markdown tables, plain code examples, or straightforward Mermaid diagrams that do not benefit from custom layout or interactivity.
