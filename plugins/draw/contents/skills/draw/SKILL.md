---
name: draw
description: Generate, edit, batch-render, and export AI images via the Dimo AI Draw plugin CLI (`dimo x draw <subcommand> --json`, canonical `dimo x dimo/dimo.draw <subcommand> --json`), with automatic drawing record persistence and access to plugin-private drawing skills.
---

# Dimo AI Draw CLI Skill

Use `dimo x draw <subcommand> --json` (collision-free fallback: `dimo x dimo/dimo.draw <subcommand> --json`) whenever a coding or content task requires generating, editing, or exporting AI images.

- **Private skill isolation**: Visual style, color palette, composition, and lighting skills live **exclusively inside the Draw plugin's private store** (`~/.dimo/plugin-data/dimo.draw/skills/`), NOT in global agent skills. Discover them on demand via `dimo x draw skills-list --json` and pass them with `--skill <id>`.
- **Automatic studio continuity**: Every `generate`, `edit`, `batch`, or `templates-run` call persists a standalone drawing record (`origin: "cli"`) with its prompt, reference assets, and canvas layout so the user can open `recordId` in the Kanban **绘图** studio for further conversation or localized annotation edits.
- If the plugin is disabled or has no enabled image provider, report the exact status and ask the user to enable **AI 绘图** or configure a provider in **Settings → AI 绘图与模型 API**.

## Recommended Workflow

1. **Discover available providers, models, and private drawing skills**:
   - `dimo x draw providers-list --enabled-only --json` — inspect enabled profiles, model IDs, and capability flags (`maskInpaint`, `transparentBg`, `supportedRatios`, `supportedResolutions`).
   - `dimo x draw skills-list --json` — discover private drawing skills (e.g. `sk-swiss-grid`, `sk-industrial-grey`) and optionally inspect rules with `dimo x draw skills-get --id <skillId> --json`.
   - `dimo x draw templates-list --json` — check reusable `{{variable}}` templates when generating consistent series.
2. **Generate, Edit, or Batch**:
   - **Text-to-image / reference generation**:
     `dimo x draw generate --prompt "<prompt>" --ratio 16:9 --res 2K --count 2 --skill sk-swiss-grid --export assets/images/hero.png --json`
   - **Image editing / localized inpaint**:
     `dimo x draw edit --image <imageId|path> --prompt "<instructions>" --mask <mask.png> --export assets/images/hero-v2.png --json`
   - **Batch rendering**:
     `dimo x draw batch --manifest '[{"prompt":"..."},{"prompt":"..."}]' --concurrency 2 --export-dir assets/images --json`
   - **Run a template**:
     `dimo x draw templates-run --id <tplId> --vars '{"key":"value"}' --export assets/images/out.png --json`
3. **Inspect outputs and return structured references**:
   - Every generation returns `{ ok, recordId, recordTitle, images: [{ imageId, blobPath, exportedPath, width, height, model, seed }] }`.
   - Use `dimo x draw gallery-export --image-id <id> --to <path> --format png --json` to export additional outputs into the workspace, or `dimo x draw gallery-add-asset --file <path> --json` to register reusable reference imagery.
   - Always report the returned `recordId` and any `exportedPath` to the user so they can locate the file in the workspace or open the record directly in the Draw studio.
