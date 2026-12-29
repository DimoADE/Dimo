/**
 * Scoped stylesheet for `dimo.draw` aligned with Dimo Tahoe (DESIGN.md),
 * Dimo native `.settings-page` specification, and the finalized Studio & Infinite Canvas UI.
 *
 * All selectors are scoped under `.dimo-draw-root` to guarantee zero bleed
 * into Dimo Host chrome.
 */

export const DRAW_PLUGIN_STYLE_ID = 'dimo-draw-plugin-styles';

export const DRAW_PLUGIN_CSS = `
.dimo-draw-root {
  --draw-font-ui: var(--font-ui, var(--font-sans, -apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", "PingFang SC", "Microsoft YaHei", sans-serif));
  --draw-font-mono: var(--font-mono, "IBM Plex Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace);

  /* Dimo Tahoe Opaque Surfaces */
  --draw-surface-frame: var(--surface-topbar, #f4f4f4);
  --draw-surface-page: var(--surface-shell, #ffffff);
  --draw-surface-card: var(--surface-card-strong, #ffffff);
  --draw-surface-popover: var(--surface-popover, #ffffff);
  --draw-surface-bubble: var(--surface-topbar, #f4f4f4);
  --draw-surface-drawer: var(--surface-topbar, #f4f4f4);
  --draw-canvas-bg: #ffffff;
  --draw-canvas-dot: color-mix(in oklab, var(--text-muted, #737373) 22%, transparent);
  --draw-surface-control: rgba(0, 0, 0, 0.05);
  --draw-surface-control-hover: rgba(0, 0, 0, 0.09);
  --draw-surface-raised: var(--surface-raised-control, #ffffff);
  --draw-surface-raised-hover: #f5f5f5;
  --draw-surface-track: #e5e5e5;
  --draw-settings-page-bg: var(--surface-shell, #ffffff);
  --draw-settings-card-bg: var(--surface-settings-item, #f4f4f4);
  --draw-settings-divider: var(--settings-row-divider, rgba(0, 0, 0, 0.07));

  /* Ink Accent & Neutrals */
  --draw-ink-primary: hsl(var(--primary, 0 0% 10.6%));
  --draw-ink-primary-fg: hsl(var(--primary-foreground, 0 0% 100%));
  --draw-text-strong: var(--text-strong, #171717);
  --draw-text-muted: var(--text-muted, #525252);
  --draw-text-subtle: var(--text-muted, #737373);
  --draw-text-faint: #a3a3a3;
  --draw-border-subtle: var(--border-subtle, rgba(0, 0, 0, 0.08));
  --draw-border-strong: var(--border-strong, #d4d4d4);

  /* Ayu Semantic Status & Private Skill Green Token */
  --draw-status-success: #86b300;
  --draw-status-success-bg: rgba(134, 179, 0, 0.13);
  --draw-status-success-text: #445c00;
  --draw-skill-bg: rgba(22, 163, 74, 0.11);
  --draw-skill-border: rgba(22, 163, 74, 0.24);
  --draw-skill-fg: #15803d;
  --draw-status-warning: #f2ae49;
  --draw-status-warning-bg: rgba(242, 174, 73, 0.14);
  --draw-status-danger: #f51818;
  --draw-status-danger-bg: rgba(245, 24, 24, 0.11);
  --draw-status-info: #3b82f6;
  --draw-status-info-bg: rgba(59, 130, 246, 0.12);
  --draw-status-info-text: #1d4ed8;

  /* Astryx Tiered Radius */
  --draw-r-inner: 6px;
  --draw-r-control: 10px;
  --draw-r-container: 12px;
  --draw-r-composer: 20px;
  --draw-r-pill: 9999px;

  /* Floating Layer Shadows */
  --draw-shadow-popover: var(--shadow-popover, 0 14px 36px rgba(13, 18, 28, 0.16), 0 2px 6px rgba(13, 18, 28, 0.06));
  --draw-shadow-dock: 0 8px 26px rgba(13, 18, 28, 0.12), 0 1px 3px rgba(13, 18, 28, 0.06);
  --draw-shadow-composer: var(--shadow-composer, 0 3px 4px -3px rgba(13, 18, 28, 0.08), 0 8px 14px -6px rgba(13, 18, 28, 0.09));
  --draw-shadow-node: 0 2px 10px rgba(13, 18, 28, 0.07);
  --draw-shadow-node-hover: 0 10px 26px rgba(13, 18, 28, 0.12);
  --draw-shadow-btn: 0 1px 1px rgba(13, 18, 28, 0.08), 0 2px 4px rgba(13, 18, 28, 0.1);

  width: 100%; height: 100%; min-height: 0;
  display: flex; flex-direction: row; position: relative; overflow: hidden;
  background: var(--draw-surface-page); color: var(--draw-text-strong);
  font-family: var(--draw-font-ui); font-size: 13px; line-height: 1.45;
  -webkit-font-smoothing: antialiased; box-sizing: border-box;
}

.dark .dimo-draw-root, .dimo-draw-root.dark {
  --draw-surface-frame: var(--surface-topbar, #1b1b1b);
  --draw-surface-page: var(--surface-shell, #1b1b1b);
  --draw-surface-card: var(--surface-card-strong, #262626);
  --draw-surface-popover: var(--surface-popover, #262626);
  --draw-surface-bubble: var(--surface-card-strong, #262626);
  --draw-surface-drawer: #222222;
  --draw-canvas-bg: #1b1b1b;
  --draw-canvas-dot: color-mix(in oklab, var(--text-muted, #a3a3a3) 22%, transparent);
  --draw-surface-control: rgba(255, 255, 255, 0.06);
  --draw-surface-control-hover: rgba(255, 255, 255, 0.11);
  --draw-surface-raised: var(--surface-card-strong, #262626);
  --draw-surface-raised-hover: #2f2f2f;
  --draw-surface-track: #333333;
  --draw-settings-page-bg: var(--surface-shell, #1b1b1b);
  --draw-settings-card-bg: var(--surface-settings-item, #262626);
  --draw-settings-divider: var(--settings-row-divider, rgba(255, 255, 255, 0.09));
  --draw-text-strong: var(--text-strong, #fafafa);
  --draw-text-muted: var(--text-muted, #a3a3a3);
  --draw-text-subtle: #8a8a8a;
  --draw-text-faint: #666666;
  --draw-border-subtle: var(--border-subtle, rgba(255, 255, 255, 0.1));
  --draw-border-strong: var(--border-strong, #525252);
  --draw-status-success-text: #b7e342;
  --draw-status-info-text: #7fb3ff;
  --draw-skill-bg: rgba(74, 222, 128, 0.14);
  --draw-skill-border: rgba(74, 222, 128, 0.26);
  --draw-skill-fg: #86efac;
  --draw-shadow-popover: var(--shadow-popover, 0 18px 42px rgba(0, 0, 0, 0.48), 0 0 0 1px rgba(255, 255, 255, 0.08));
  --draw-shadow-dock: 0 12px 32px rgba(0, 0, 0, 0.44), 0 0 0 1px rgba(255, 255, 255, 0.08);
  --draw-shadow-composer: var(--shadow-composer, 0 6px 18px rgba(0, 0, 0, 0.34));
  --draw-shadow-node: 0 4px 14px rgba(0, 0, 0, 0.32);
  --draw-shadow-node-hover: 0 12px 30px rgba(0, 0, 0, 0.46);
}

.dimo-draw-root *, .dimo-draw-root *::before, .dimo-draw-root *::after { box-sizing: border-box; }
.dimo-draw-root button:focus,
.dimo-draw-root textarea:focus,
.dimo-draw-root input:focus,
.dimo-draw-root select:focus,
.dimo-draw-root [contenteditable]:focus,
.dimo-draw-root [role="button"]:focus {
  outline: none !important;
  box-shadow: none !important;
}
.dimo-draw-root button:focus-visible {
  outline: none !important;
  box-shadow: 0 0 0 2px rgba(128, 128, 128, 0.16) !important;
}
.dimo-draw-root .dimo-draw-tnum { font-variant-numeric: tabular-nums; }
.dimo-draw-root .dimo-draw-mono { font-family: var(--draw-font-mono); }
.dimo-draw-root .dimo-draw-ic { flex-shrink: 0; display: inline-block; vertical-align: middle; }

/* Standalone Settings Wrapper (inside Dimo Settings Window) */
.dimo-draw-root.dimo-draw-standalone-settings {
  display: block;
  overflow-y: auto;
  background: var(--draw-settings-page-bg);
}

/* ==================== LEFT CENTERED FLOATING CAPSULE RAIL (INSIDE LEFT OF CANVAS) ==================== */
.dimo-draw-root .dimo-draw-rail-floating {
  position: absolute;
  left: 14px;
  top: 50%;
  transform: translateY(-50%);
  z-index: 40;
  user-select: none;
  pointer-events: auto;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
}
.dimo-draw-root .dimo-draw-rail-pill {
  padding: 5px;
  background: var(--draw-surface-popover);
  border: 1px solid var(--draw-border-subtle);
  border-radius: 18px;
  box-shadow: 0 4px 16px rgba(13, 18, 28, 0.08), 0 1px 3px rgba(13, 18, 28, 0.04);
  display: flex; flex-direction: column; align-items: center; gap: 6px;
}
.dimo-draw-root .dimo-draw-rail-btn {
  width: 34px; height: 38px; padding: 0; border: none; background: transparent;
  color: var(--draw-text-muted); border-radius: 12px;
  cursor: pointer; display: inline-flex; align-items: center; justify-content: center;
  transition: background 140ms ease-out, color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-rail-btn:hover { background: var(--draw-surface-control); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-rail-btn.active { background: var(--draw-surface-track); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-main {
  flex: 1; min-width: 0; min-height: 0; display: flex; position: relative; overflow: hidden;
  background: var(--draw-surface-page);
}
.dimo-draw-root .dimo-draw-main--with-rail-offset {
  padding-left: 64px;
}

/* ==================== REUSABLE CONTROLS ==================== */
.dimo-draw-root .dimo-draw-btn {
  height: 32px; padding: 0 12px; border-radius: var(--draw-r-control);
  font-size: 12px; font-weight: 500; font-family: var(--draw-font-ui); cursor: pointer;
  display: inline-flex; align-items: center; justify-content: center; gap: 5px; white-space: nowrap;
  transition: background 140ms ease-out, border-color 140ms ease-out, opacity 140ms ease-out, color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-btn:disabled { opacity: 0.45; cursor: not-allowed; }
.dimo-draw-root .dimo-draw-btn-primary {
  background: var(--draw-ink-primary); color: var(--draw-ink-primary-fg);
  border: 1px solid transparent; box-shadow: var(--draw-shadow-btn);
}
.dimo-draw-root .dimo-draw-btn-primary:hover:not(:disabled) { opacity: 0.9; }
.dimo-draw-root .dimo-draw-btn-secondary {
  background: var(--draw-surface-raised); color: var(--draw-text-strong);
  border: 1px solid var(--draw-border-subtle);
}
.dimo-draw-root .dimo-draw-btn-secondary:hover:not(:disabled) { background: var(--draw-surface-raised-hover); }
.dimo-draw-root .dimo-draw-btn-ghost { background: transparent; color: var(--draw-text-muted); border: 1px solid transparent; }
.dimo-draw-root .dimo-draw-btn-ghost:hover:not(:disabled) { background: var(--draw-surface-control); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-btn-danger { background: var(--draw-status-danger-bg); color: var(--draw-status-danger); border: 1px solid transparent; }
.dimo-draw-root .dimo-draw-btn-sm { height: 28px; padding: 0 10px; font-size: 12px; border-radius: 9px; }
.dimo-draw-root .dimo-draw-btn-xs { height: 22px; padding: 0 6px; font-size: 11px; border-radius: 6px; }
.dimo-draw-root .dimo-draw-btn-icon { width: 28px; height: 28px; padding: 0; }

.dimo-draw-root .dimo-draw-badge {
  display: inline-flex; align-items: center; gap: 4px; height: 20px; padding: 0 7px;
  border-radius: var(--draw-r-pill); font-size: 10px; font-weight: 500;
  background: var(--draw-surface-control); color: var(--draw-text-muted); white-space: nowrap;
}
.dimo-draw-root .dimo-draw-badge-cli { background: var(--draw-status-info-bg); color: var(--draw-status-info-text); }
.dimo-draw-root .dimo-draw-badge-ok { background: var(--draw-status-success-bg); color: var(--draw-status-success-text); }
.dimo-draw-root .dimo-draw-badge-warn { background: var(--draw-status-warning-bg); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-badge-danger { background: var(--draw-status-danger-bg); color: var(--draw-status-danger); }
.dimo-draw-root .dimo-draw-badge-default {
  background: var(--draw-ink-primary);
  color: var(--draw-ink-primary-fg);
}

/* ==================== DIMO TAHOE CUSTOM CONTROLS (SELECT, CHECKBOX, SLIDER, MODAL) ==================== */
.dimo-draw-root .dimo-draw-tahoe-select {
  position: relative;
  display: inline-flex;
  min-width: 0;
}
.dimo-draw-root .dimo-draw-tahoe-select-trigger {
  width: 100%;
  height: 32px;
  padding: 0 10px;
  border-radius: var(--draw-r-control);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised);
  color: var(--draw-text-strong);
  font-family: var(--draw-font-ui);
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  transition: border-color 140ms ease-out, background 140ms ease-out;
}
.dimo-draw-root .dimo-draw-tahoe-select.is-sm .dimo-draw-tahoe-select-trigger {
  height: 28px;
  padding: 0 9px;
  border-radius: 8px;
}
.dimo-draw-root .dimo-draw-tahoe-select-trigger:hover:not(:disabled),
.dimo-draw-root .dimo-draw-tahoe-select-trigger.open {
  border-color: var(--draw-border-strong);
  background: var(--draw-surface-raised-hover);
}
.dimo-draw-root .dimo-draw-tahoe-select-trigger:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
.dimo-draw-root .dimo-draw-tahoe-select-label {
  min-width: 0;
  flex: 1;
  text-align: left;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.dimo-draw-root .dimo-draw-tahoe-select-caret {
  color: var(--draw-text-muted);
  transition: transform 140ms ease-out;
}
.dimo-draw-root .dimo-draw-tahoe-select-trigger.open .dimo-draw-tahoe-select-caret {
  transform: rotate(180deg);
}
.dimo-draw-root .dimo-draw-tahoe-select-menu {
  position: absolute;
  top: calc(100% + 5px);
  left: 0;
  min-width: 100%;
  max-height: 240px;
  overflow-y: auto;
  padding: 4px;
  border-radius: var(--draw-r-control);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-popover);
  box-shadow: var(--draw-shadow-popover);
  z-index: 80;
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.dimo-draw-root .dimo-draw-tahoe-select-menu.align-right {
  left: auto;
  right: 0;
}
.dimo-draw-root .dimo-draw-tahoe-select-item {
  width: 100%;
  min-height: 28px;
  padding: 4px 8px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--draw-text-strong);
  font-family: var(--draw-font-ui);
  font-size: 12px;
  cursor: pointer;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  text-align: left;
  transition: background 120ms ease-out;
}
.dimo-draw-root .dimo-draw-tahoe-select-item:hover:not(:disabled) {
  background: var(--draw-surface-control);
}
.dimo-draw-root .dimo-draw-tahoe-select-item.active {
  background: var(--draw-surface-control-hover);
  font-weight: 500;
}
.dimo-draw-root .dimo-draw-tahoe-select-item-main {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  flex: 1;
}
.dimo-draw-root .dimo-draw-tahoe-select-item-text {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.dimo-draw-root .dimo-draw-tahoe-select-empty {
  padding: 8px;
  font-size: 12px;
  color: var(--draw-text-muted);
  text-align: center;
}

/* Custom Tahoe Checkbox */
.dimo-draw-root .dimo-draw-tahoe-check {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 2px 4px 2px 0;
  border: none;
  background: transparent;
  color: var(--draw-text-strong);
  font-family: var(--draw-font-ui);
  font-size: 12px;
  cursor: pointer;
  user-select: none;
}
.dimo-draw-root .dimo-draw-tahoe-check:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
.dimo-draw-root .dimo-draw-tahoe-check-box {
  width: 16px;
  height: 16px;
  border-radius: 5px;
  border: 1px solid var(--draw-border-strong);
  background: var(--draw-surface-raised);
  color: var(--draw-ink-primary-fg);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  transition: background 130ms ease-out, border-color 130ms ease-out;
}
.dimo-draw-root .dimo-draw-tahoe-check:hover:not(:disabled) .dimo-draw-tahoe-check-box {
  border-color: var(--draw-ink-primary);
}
.dimo-draw-root .dimo-draw-tahoe-check.checked .dimo-draw-tahoe-check-box {
  background: var(--draw-ink-primary);
  border-color: var(--draw-ink-primary);
}
.dimo-draw-root .dimo-draw-tahoe-check-label {
  font-size: 11px;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-tahoe-check.checked .dimo-draw-tahoe-check-label {
  color: var(--draw-text-strong);
}

/* Custom Tahoe Range Slider (immune to host global input box styles) */
.dimo-draw-root .dimo-draw-slider-wrap {
  position: relative;
  flex: 1;
  height: 22px;
  display: flex;
  align-items: center;
}
.dimo-draw-root .dimo-draw-slider-wrap.disabled {
  opacity: 0.42;
  pointer-events: none;
}
.dimo-draw-root .dimo-draw-slider-track {
  width: 100%;
  height: 4px;
  border-radius: 9999px;
  background: var(--draw-surface-track);
  overflow: hidden;
  pointer-events: none;
}
.dimo-draw-root .dimo-draw-slider-fill {
  height: 100%;
  border-radius: 9999px;
  background: var(--draw-ink-primary);
}
.dimo-draw-root .dimo-draw-slider-thumb {
  position: absolute;
  top: 50%;
  width: 15px;
  height: 15px;
  border-radius: 50%;
  transform: translate(-50%, -50%);
  background: var(--draw-surface-raised);
  border: 1.5px solid var(--draw-ink-primary);
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.16);
  pointer-events: none;
  transition: transform 110ms ease-out;
}
.dimo-draw-root .dimo-draw-slider-wrap:hover .dimo-draw-slider-thumb {
  transform: translate(-50%, -50%) scale(1.08);
}
.dimo-draw-root .dimo-draw-slider-native {
  position: absolute !important;
  inset: 0 !important;
  width: 100% !important;
  height: 100% !important;
  margin: 0 !important;
  padding: 0 !important;
  border: none !important;
  background: transparent !important;
  opacity: 0 !important;
  cursor: pointer !important;
  box-shadow: none !important;
  -webkit-appearance: none !important;
  appearance: none !important;
}

/* Provider Drag-to-Reorder Handle & Drop Target */
.dimo-draw-root .dimo-draw-provider-lead {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  flex: 1 1 260px;
  min-width: 0;
}
.dimo-draw-root .dimo-draw-drag-handle {
  width: 20px;
  height: 22px;
  margin-top: 1px;
  border-radius: 5px;
  color: var(--draw-text-faint);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: grab;
  flex-shrink: 0;
  transition: color 130ms ease-out, background 130ms ease-out;
}
.dimo-draw-root .dimo-draw-drag-handle:hover {
  color: var(--draw-text-strong);
  background: var(--draw-surface-control);
}
.dimo-draw-root .dimo-draw-settings-item.is-dragging {
  opacity: 0.45;
}
.dimo-draw-root .dimo-draw-settings-item.is-drag-over {
  box-shadow: inset 0 2px 0 0 var(--draw-ink-primary);
}

/* Confirmation Modal Dialog */
.dimo-draw-root .dimo-draw-modal-backdrop {
  position: fixed;
  inset: 0;
  z-index: 140;
  background: rgba(15, 18, 25, 0.36);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
}
.dimo-draw-root .dimo-draw-modal {
  width: min(380px, 100%);
  background: var(--draw-surface-popover);
  border: 1px solid var(--draw-border-subtle);
  border-radius: 14px;
  box-shadow: var(--draw-shadow-popover);
  padding: 18px 20px 16px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.dimo-draw-root .dimo-draw-modal-title {
  font-size: 14px;
  font-weight: 600;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-modal-body {
  font-size: 13px;
  line-height: 1.55;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-modal-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 6px;
}

/* Inline $Skill Green Token (Message Stream + Composer ContentEditable) */
.dimo-draw-root .dimo-draw-skill-token {
  display: inline-flex; align-items: center; gap: 3px; padding: 0 6px; height: 20px;
  border-radius: var(--draw-r-inner); background: var(--draw-skill-bg);
  border: 1px solid var(--draw-skill-border); color: var(--draw-skill-fg);
  font-size: 12px; font-weight: 500; vertical-align: middle; margin: 0 2px; line-height: 1;
  user-select: none;
}
.dimo-draw-root .dimo-draw-skill-token--inline {
  margin: 0 2px 1px;
  vertical-align: baseline;
  transform: translateY(-0.5px);
}
.dimo-draw-root .dimo-draw-skill-token .dimo-draw-ic { width: 11px; height: 11px; }
.dimo-draw-root .dimo-draw-token-x {
  border: none; background: none; color: inherit; opacity: 0.72; cursor: pointer;
  padding: 0 0 0 2px; display: inline-flex; align-items: center; line-height: 1;
}
.dimo-draw-root .dimo-draw-token-x:hover { opacity: 1; }

.dimo-draw-root .dimo-draw-switch {
  width: 32px; height: 18px; border-radius: var(--draw-r-pill);
  background: var(--draw-surface-track); border: none; position: relative;
  cursor: pointer; flex-shrink: 0; transition: background 140ms ease-out, opacity 140ms ease-out;
}
.dimo-draw-root .dimo-draw-switch::after {
  content: ""; position: absolute; width: 14px; height: 14px; border-radius: 50%;
  background: var(--draw-surface-raised); top: 2px; left: 2px;
  transition: transform 140ms ease-out; box-shadow: 0 1px 2px rgba(0, 0, 0, 0.22);
}
.dimo-draw-root .dimo-draw-switch.on { background: var(--draw-ink-primary); }
.dimo-draw-root .dimo-draw-switch.on::after { transform: translateX(14px); background: var(--draw-ink-primary-fg); }
.dimo-draw-root .dimo-draw-switch:disabled { opacity: 0.38; cursor: not-allowed; }

.dimo-draw-root .dimo-draw-seg-control {
  display: inline-flex; background: var(--draw-surface-control); padding: 2px; border-radius: 8px; gap: 2px;
}
.dimo-draw-root .dimo-draw-seg-item {
  height: 24px; padding: 0 9px; border: none; background: transparent;
  color: var(--draw-text-muted); font-size: 11px; font-weight: 500; font-family: var(--draw-font-ui);
  border-radius: 6px; cursor: pointer; transition: background 140ms ease-out, color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-seg-item.active {
  background: var(--draw-surface-raised); color: var(--draw-text-strong);
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08);
}
.dimo-draw-root .dimo-draw-toolbar-group { display: flex; align-items: center; gap: 6px; }

/* ==================== STUDIO SPLIT VIEW (LEFT CANVAS + RESIZER + RIGHT CHAT) ==================== */
.dimo-draw-root .dimo-draw-studio {
  display: flex; width: 100%; height: 100%; min-height: 0; overflow: hidden;
  background: var(--draw-surface-page);
}
.dimo-draw-root .dimo-draw-studio.is-resizing {
  user-select: none;
  cursor: col-resize;
}
.dimo-draw-root .dimo-draw-resizer {
  width: 9px;
  flex-shrink: 0;
  cursor: col-resize;
  display: flex;
  align-items: center;
  justify-content: center;
  background: transparent;
  position: relative;
  z-index: 20;
  touch-action: none;
}
.dimo-draw-root .dimo-draw-resizer-grip {
  width: 1px;
  height: calc(100% - 24px);
  border-radius: 9999px;
  background: var(--draw-border-strong);
  transition: background 140ms ease-out, width 140ms ease-out;
}
.dimo-draw-root .dimo-draw-resizer:hover .dimo-draw-resizer-grip {
  background: var(--draw-text-subtle);
  width: 2px;
}
.dimo-draw-root .dimo-draw-resizer.active .dimo-draw-resizer-grip {
  background: var(--draw-ink-primary);
  width: 2px;
}
.dimo-draw-root .dimo-draw-chat {
  width: 400px; min-width: 320px; max-width: 680px; flex-shrink: 0;
  background: var(--draw-surface-page);
  display: flex; flex-direction: column; min-height: 0; position: relative; z-index: 32;
}

/* ZERO horizontal divider line beneath chat header */
.dimo-draw-root .dimo-draw-chat-header {
  height: 44px; padding: 4px 14px 0; flex-shrink: 0;
  display: flex; align-items: center; justify-content: space-between; gap: 8px;
}
.dimo-draw-root .dimo-draw-header-provider-select {
  width: auto;
  max-width: 152px;
}
.dimo-draw-root .dimo-draw-header-provider-select .dimo-draw-tahoe-select-trigger {
  height: 26px;
  padding: 0 7px;
  font-size: 11px;
  gap: 5px;
  border-radius: 8px;
}
.dimo-draw-root .dimo-draw-header-provider-select .dimo-draw-badge {
  display: none;
}
.dimo-draw-root .dimo-draw-header-provider-select .dimo-draw-tahoe-select-menu {
  min-width: 210px;
}
.dimo-draw-root .dimo-draw-header-provider-select .dimo-draw-tahoe-select-menu .dimo-draw-badge {
  display: inline-flex;
}
.dimo-draw-root .dimo-draw-system-notice {
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 2px 0;
}
.dimo-draw-root .dimo-draw-system-notice-pill {
  display: inline-flex;
  align-items: center;
  padding: 3px 10px;
  border-radius: var(--draw-r-pill);
  background: var(--draw-surface-frame);
  color: var(--draw-text-subtle);
  font-size: 11px;
  line-height: 1.4;
}
.dimo-draw-root .dimo-draw-record-title-wrap { display: flex; align-items: center; gap: 7px; min-width: 0; flex: 1; }
.dimo-draw-root .dimo-draw-save-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--draw-status-success); flex-shrink: 0; }
.dimo-draw-root .dimo-draw-record-title {
  font-size: 13px; font-weight: 600; color: var(--draw-text-strong);
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
  background: transparent; border: 1px solid transparent; border-radius: 6px;
  padding: 2px 5px; margin-left: -5px; cursor: text; min-width: 0; text-align: left;
  font-family: var(--draw-font-ui);
}
.dimo-draw-root .dimo-draw-record-title:hover { background: var(--draw-surface-control); }
.dimo-draw-root .dimo-draw-record-title-input {
  font-size: 13px; font-weight: 600; color: var(--draw-text-strong);
  background: var(--draw-surface-raised); border: 1px solid var(--draw-border-strong);
  border-radius: 6px; padding: 2px 6px; outline: none; min-width: 0; flex: 1;
  font-family: var(--draw-font-ui);
}

.dimo-draw-root .dimo-draw-chat-stream {
  flex: 1; min-height: 0; overflow-y: auto; padding: 12px 14px 10px;
  display: flex; flex-direction: column; gap: 16px; user-select: text;
}
.dimo-draw-root .dimo-draw-chat-empty {
  margin: auto 0; padding: 20px 12px; text-align: center;
  color: var(--draw-text-muted); font-size: 12px; line-height: 1.6;
}

/* Sent Attachments ABOVE User Message Bubble */
.dimo-draw-root .dimo-draw-user-turn { display: flex; flex-direction: column; align-items: flex-end; gap: 6px; width: 100%; }
.dimo-draw-root .dimo-draw-sent-attachments { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 6px; max-width: 92%; }
.dimo-draw-root .dimo-draw-sent-thumb {
  position: relative; width: 64px; height: 64px; border-radius: 10px; overflow: hidden; padding: 0;
  border: 1px solid var(--draw-border-subtle); background: var(--draw-surface-raised);
  cursor: pointer; transition: opacity 140ms ease-out, border-color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-sent-thumb:hover { opacity: 0.92; border-color: var(--draw-border-strong); }
.dimo-draw-root .dimo-draw-sent-thumb img { width: 100%; height: 100%; object-fit: cover; display: block; }
.dimo-draw-root .dimo-draw-msg-bubble {
  max-width: 92%; background: var(--draw-surface-bubble); border-radius: 16px 16px 5px 16px;
  padding: 9px 12px; font-size: 13px; color: var(--draw-text-strong);
  line-height: 1.55; word-break: break-word; white-space: pre-wrap;
}
.dimo-draw-root .dimo-draw-anno-summary-list { margin-top: 7px; display: flex; flex-direction: column; gap: 4px; }
.dimo-draw-root .dimo-draw-anno-summary-item {
  display: flex; align-items: flex-start; gap: 6px; font-size: 11px;
  color: var(--draw-text-muted); background: var(--draw-surface-raised); border-radius: 7px; padding: 4px 8px;
}
.dimo-draw-root .dimo-draw-anno-num {
  width: 16px; height: 16px; border-radius: 50%; background: var(--draw-status-danger);
  color: #ffffff; font-size: 10px; font-weight: 600; flex-shrink: 0;
  display: inline-flex; align-items: center; justify-content: center; font-variant-numeric: tabular-nums;
}

.dimo-draw-root .dimo-draw-assistant { display: flex; flex-direction: column; gap: 7px; max-width: 100%; }
.dimo-draw-root .dimo-draw-assistant-row {
  display: flex; align-items: baseline; justify-content: space-between; gap: 10px;
}
.dimo-draw-root .dimo-draw-assistant-time {
  font-size: 11px; color: var(--draw-text-subtle); flex-shrink: 0;
}
.dimo-draw-root .dimo-draw-msg-text {
  font-size: 13px; color: var(--draw-text-strong); line-height: 1.55;
  white-space: pre-wrap; word-break: break-word;
}
.dimo-draw-root .dimo-draw-result-card {
  background: var(--draw-surface-frame); border: 1px solid var(--draw-border-subtle);
  border-radius: 14px; padding: 6px;
  display: flex; flex-direction: column; gap: 6px;
  max-width: 100%;
}
.dimo-draw-root .dimo-draw-result-card.single {
  width: fit-content;
  align-self: flex-start;
}
.dimo-draw-root .dimo-draw-result-status {
  display: flex; align-items: center; padding: 0 2px;
}
.dimo-draw-root .dimo-draw-thumb-grid {
  display: grid; grid-template-columns: repeat(2, minmax(0, 1fr));
  align-items: start; gap: 6px;
}
.dimo-draw-root .dimo-draw-thumb-grid.single {
  display: flex;
}
.dimo-draw-root .dimo-draw-chat-thumb {
  position: relative; border-radius: 9px; overflow: hidden; cursor: pointer;
  background: var(--draw-surface-page);
  border: 1px solid var(--draw-border-subtle); padding: 0;
  display: block; line-height: 0; width: 100%;
  transition: border-color 140ms ease-out, opacity 140ms ease-out;
}
.dimo-draw-root .dimo-draw-thumb-grid.single .dimo-draw-chat-thumb {
  width: auto;
  max-width: 100%;
}
.dimo-draw-root .dimo-draw-chat-thumb:hover { border-color: var(--draw-border-strong); opacity: 0.96; }
.dimo-draw-root .dimo-draw-chat-thumb img {
  display: block; width: 100%; height: auto; max-height: 220px; object-fit: contain;
}
.dimo-draw-root .dimo-draw-thumb-grid.single .dimo-draw-chat-thumb img {
  width: auto; max-width: 100%; max-height: 280px; height: auto;
}
.dimo-draw-root .dimo-draw-chat-thumb-state {
  min-height: 88px; border-radius: 9px; border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-page); padding: 10px; text-align: center;
  display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 5px;
  font-size: 11px; color: var(--draw-text-muted);
}

/* In-Stream Generating Indicator (Aligned with Dimo PixelGridLoader + Shimmer + Elapsed) */
@keyframes dimo-draw-pixel-wave {
  0%, 100% { opacity: 0.2; }
  40% { opacity: 0.95; }
}
@keyframes dimo-draw-shimmer {
  0% { background-position: 100% 0; }
  100% { background-position: -100% 0; }
}
.dimo-draw-root .dimo-draw-stream-generating {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 4px 2px;
  font-size: 13px;
  line-height: 1.4;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-pixel-grid {
  display: inline-grid;
  grid-template-columns: repeat(3, 3.5px);
  grid-template-rows: repeat(3, 3.5px);
  gap: 1.5px;
  flex-shrink: 0;
}
.dimo-draw-root .dimo-draw-pixel-cell {
  width: 3.5px;
  height: 3.5px;
  border-radius: 1px;
  background: var(--draw-text-strong);
  opacity: 0.2;
  animation: dimo-draw-pixel-wave 650ms ease-in-out infinite;
}
.dimo-draw-root .dimo-draw-shimmer-text {
  font-weight: 500;
  color: var(--draw-text-muted);
  background: linear-gradient(
    90deg,
    var(--draw-text-subtle) 0%,
    var(--draw-text-strong) 48%,
    var(--draw-text-subtle) 100%
  );
  background-size: 220% 100%;
  -webkit-background-clip: text;
  background-clip: text;
  -webkit-text-fill-color: transparent;
  animation: dimo-draw-shimmer 2.1s linear infinite;
}
.dimo-draw-root .dimo-draw-stream-elapsed {
  font-size: 12px;
  color: var(--draw-text-subtle);
}

/* ==================== COMPOSER STACK & DIMO COMPOSER DRAWER ==================== */
.dimo-draw-root .dimo-draw-composer-stack {
  padding: 6px 12px 12px; background: var(--draw-surface-page); position: relative; flex-shrink: 0;
}
.dimo-draw-root .dimo-draw-attachment-drawer {
  position: relative;
  z-index: 1;
  margin: 0 0 calc(var(--draw-r-composer) * -1) 0;
  padding: 8px 14px calc(var(--draw-r-composer) + 12px);
  background: var(--draw-surface-drawer);
  border: 1px solid var(--draw-border-subtle);
  border-bottom: none;
  border-radius: var(--draw-r-composer) var(--draw-r-composer) 0 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.dimo-draw-root .dimo-draw-attachment-drawer.is-collapsed {
  padding: 7px 14px calc(var(--draw-r-composer) + 8px);
  gap: 0;
}
.dimo-draw-root .dimo-draw-drawer-handle-btn {
  width: 100%;
  border: none;
  background: transparent;
  padding: 2px 0;
  cursor: pointer;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 4px;
}
.dimo-draw-root .dimo-draw-drawer-handle-bar {
  width: 28px;
  height: 3px;
  border-radius: 9999px;
  background: var(--draw-text-subtle);
  opacity: 0.55;
  transition: opacity 130ms ease-out, width 130ms ease-out;
}
.dimo-draw-root .dimo-draw-drawer-handle-btn:hover .dimo-draw-drawer-handle-bar {
  opacity: 0.9;
  width: 34px;
}
.dimo-draw-root .dimo-draw-drawer-collapsed-meta {
  font-size: 11px;
  color: var(--draw-text-muted);
  line-height: 1.3;
}
.dimo-draw-root .dimo-draw-drawer-row {
  display: flex;
  align-items: center;
  gap: 8px;
  overflow-x: auto;
  padding: 2px 0;
}
.dimo-draw-root .dimo-draw-drawer-card {
  position: relative;
  width: 64px;
  height: 64px;
  border-radius: 10px;
  overflow: hidden;
  border: 1px solid var(--draw-border-subtle);
  flex-shrink: 0;
  background: var(--draw-surface-raised);
}
.dimo-draw-root .dimo-draw-drawer-card img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}
.dimo-draw-root .dimo-draw-drawer-remove {
  position: absolute;
  top: 4px;
  right: 4px;
  width: 20px;
  height: 20px;
  border-radius: 50%;
  border: 1px solid var(--draw-border-subtle);
  background: rgba(255, 255, 255, 0.92);
  color: #171717;
  box-shadow: 0 1px 3px rgba(13, 18, 28, 0.14);
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: 0;
  transition: background 120ms ease-out, transform 120ms ease-out;
}
.dimo-draw-root .dimo-draw-drawer-remove:hover {
  background: #ffffff;
  transform: scale(1.04);
}
.dark .dimo-draw-root .dimo-draw-drawer-remove,
.dimo-draw-root.dark .dimo-draw-drawer-remove {
  background: rgba(38, 38, 38, 0.92);
  color: #fafafa;
}
.dark .dimo-draw-root .dimo-draw-drawer-remove:hover,
.dimo-draw-root.dark .dimo-draw-drawer-remove:hover {
  background: #333333;
}

.dimo-draw-root .dimo-draw-composer-box {
  background: var(--draw-surface-card); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-composer); box-shadow: var(--draw-shadow-composer);
  padding: 12px 14px 10px; display: flex; flex-direction: column; gap: 8px;
  position: relative; z-index: 35; transition: border-color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-composer-box:focus-within { border-color: var(--draw-border-strong); }
.dimo-draw-root .dimo-draw-composer-box.drag-over { border-color: var(--draw-status-info); }

.dimo-draw-root .dimo-draw-batch-drawer {
  background: var(--draw-surface-frame); border-radius: 10px; padding: 8px;
  display: flex; flex-direction: column; gap: 6px;
}
.dimo-draw-root .dimo-draw-batch-head {
  display: flex; justify-content: space-between; align-items: center;
  font-size: 11px; font-weight: 500; color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-batch-lines {
  width: 100%; min-height: 56px; border: 1px solid var(--draw-border-subtle); border-radius: 7px;
  background: var(--draw-surface-raised); color: var(--draw-text-strong);
  font-family: var(--draw-font-mono); font-size: 11px; line-height: 1.5;
  padding: 6px 8px; resize: vertical; outline: none;
}
.dimo-draw-root .dimo-draw-batch-lines:focus { border-color: var(--draw-border-strong); }

/* ContentEditable Inline-Token Composer Editor (Non-clipping caret padding, zero black outline) */
.dimo-draw-root .dimo-draw-editor {
  width: 100%;
  min-height: 44px;
  max-height: 132px;
  overflow-y: auto;
  padding: 4px 2px;
  margin: 0;
  border: none !important;
  outline: none !important;
  box-shadow: none !important;
  background: transparent;
  color: var(--draw-text-strong);
  font-family: var(--draw-font-ui);
  font-size: 13px;
  line-height: 1.6;
  white-space: pre-wrap;
  word-break: break-word;
  position: relative;
  cursor: text;
}
.dimo-draw-root .dimo-draw-editor[data-empty="true"]::before {
  content: attr(data-placeholder);
  color: var(--draw-text-faint);
  pointer-events: none;
  position: absolute;
  top: 4px;
  left: 2px;
  right: 2px;
}

.dimo-draw-root .dimo-draw-composer-bar { display: flex; align-items: center; justify-content: space-between; gap: 6px; }
.dimo-draw-root .dimo-draw-composer-tools { display: flex; align-items: center; gap: 4px; flex-wrap: wrap; }
.dimo-draw-root .dimo-draw-tool-anchor { position: relative; display: inline-flex; align-items: center; }
.dimo-draw-root .dimo-draw-tool-trigger {
  height: 26px; padding: 0 8px; border-radius: 8px;
  border: 1px solid var(--draw-border-subtle); background: var(--draw-surface-raised);
  color: var(--draw-text-muted); font-size: 11px; font-weight: 500; font-family: var(--draw-font-ui);
  cursor: pointer; display: inline-flex; align-items: center; gap: 4px;
  transition: background 140ms ease-out, color 140ms ease-out, border-color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-tool-trigger:hover { background: var(--draw-surface-raised-hover); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-tool-trigger.active {
  border-color: var(--draw-border-strong); color: var(--draw-text-strong); background: var(--draw-surface-control-hover);
}

/* Right-Column Composer Popovers (Aligned right; submenus cascade LEFT into the canvas) */
.dimo-draw-root .dimo-draw-popover {
  position: absolute; bottom: calc(100% + 6px); right: 12px; left: auto;
  width: min(334px, calc(100% - 24px)); max-height: min(480px, 68vh); overflow-y: auto;
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-container); box-shadow: var(--draw-shadow-popover);
  padding: 12px; z-index: 45; display: flex; flex-direction: column; gap: 11px;
}
.dimo-draw-root .dimo-draw-param-menu {
  position: absolute; bottom: calc(100% + 8px); left: 0; right: auto;
  width: 244px; overflow: visible;
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-container); box-shadow: var(--draw-shadow-popover);
  padding: 5px; z-index: 50; display: flex; flex-direction: column; gap: 2px;
}
.dimo-draw-root .dimo-draw-param-menu-title {
  padding: 5px 9px 4px;
  font-size: 12px;
  font-weight: 600;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-param-menu-item-wrap { position: relative; }
.dimo-draw-root .dimo-draw-param-menu-row {
  width: 100%; height: 32px; padding: 0 9px; border: none; border-radius: 8px;
  background: transparent; color: var(--draw-text-strong);
  font-family: var(--draw-font-ui); font-size: 12px; cursor: pointer;
  display: flex; align-items: center; justify-content: space-between; gap: 10px;
  transition: background 120ms ease-out;
}
.dimo-draw-root .dimo-draw-param-menu-row:hover,
.dimo-draw-root .dimo-draw-param-menu-row.active { background: var(--draw-surface-control); }
.dimo-draw-root .dimo-draw-param-menu-row.disabled { opacity: 0.45; }
.dimo-draw-root .dimo-draw-param-menu-val {
  display: inline-flex; align-items: center; gap: 4px; min-width: 0;
  font-size: 11px; color: var(--draw-text-muted); max-width: 132px;
}
.dimo-draw-root .dimo-draw-param-menu-val > span {
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
}
.dimo-draw-root .dimo-draw-param-submenu {
  position: absolute; right: calc(100% + 7px); left: auto; bottom: -5px;
  width: 248px; max-height: 320px; overflow-y: auto;
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-container); box-shadow: var(--draw-shadow-popover);
  padding: 8px; z-index: 55; display: flex; flex-direction: column; gap: 6px;
}
.dimo-draw-root .dimo-draw-submenu-group-label {
  font-size: 10px; font-weight: 600; color: var(--draw-text-subtle);
  padding: 4px 6px 2px; letter-spacing: 0.01em;
}
.dimo-draw-root .dimo-draw-submenu-option {
  width: 100%; min-height: 29px; padding: 4px 8px; border: none; border-radius: 7px;
  background: transparent; color: var(--draw-text-strong);
  font-family: var(--draw-font-ui); font-size: 12px; cursor: pointer;
  display: flex; align-items: center; justify-content: space-between; gap: 8px; text-align: left;
  transition: background 120ms ease-out;
}
.dimo-draw-root .dimo-draw-submenu-option:hover:not(:disabled) { background: var(--draw-surface-control); }
.dimo-draw-root .dimo-draw-submenu-option.active {
  background: var(--draw-surface-control-hover); font-weight: 600;
}
.dimo-draw-root .dimo-draw-submenu-option:disabled { opacity: 0.38; cursor: not-allowed; text-decoration: line-through; }

/* Compact Dimo / SlashCommand-style Skill Trigger Menu */
.dimo-draw-root .dimo-draw-command-menu {
  position: absolute; bottom: calc(100% + 6px); right: 12px; left: 12px;
  max-height: min(20rem, 40vh);
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-control); box-shadow: 0 8px 24px rgba(13, 18, 28, 0.1);
  padding: 4px; z-index: 52; display: flex; flex-direction: column;
}
.dimo-draw-root .dimo-draw-command-list {
  display: flex; flex-direction: column; gap: 1px; overflow-y: auto; max-height: min(19rem, 38vh);
}
.dimo-draw-root .dimo-draw-command-row {
  width: 100%; min-height: 28px; padding: 4px 8px; border: none; border-radius: 7px;
  background: transparent; color: var(--draw-text-strong);
  font-family: var(--draw-font-ui); font-size: 12px; line-height: 16px; cursor: pointer;
  display: flex; align-items: baseline; gap: 12px; text-align: left;
  transition: background-color 140ms ease, color 140ms ease;
}
.dimo-draw-root .dimo-draw-command-row:hover,
.dimo-draw-root .dimo-draw-command-row.active {
  background: var(--draw-surface-control);
}
.dimo-draw-root .dimo-draw-command-name {
  font-weight: 500; color: var(--draw-text-strong);
  min-width: 0; flex-shrink: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
}
.dimo-draw-root .dimo-draw-command-desc {
  margin-left: auto; min-width: 0; flex: 1; font-size: 12px; line-height: 16px;
  color: var(--draw-text-muted);
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis; text-align: right;
}
.dimo-draw-root .dimo-draw-command-empty {
  padding: 8px; font-size: 12px; color: var(--draw-text-muted); text-align: center;
}

.dimo-draw-root .dimo-draw-popover-title {
  display: flex; align-items: center; justify-content: space-between;
  font-size: 12px; font-weight: 600; color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-param-row { display: flex; flex-direction: column; gap: 5px; }
.dimo-draw-root .dimo-draw-param-label {
  display: flex; justify-content: space-between; align-items: center;
  font-size: 11px; color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-seg-grid { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 4px; }
.dimo-draw-root .dimo-draw-seg-grid.cols-3 { grid-template-columns: repeat(3, minmax(0, 1fr)); }
.dimo-draw-root .dimo-draw-seg-btn {
  height: 26px; border-radius: 7px; border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised); color: var(--draw-text-muted);
  font-size: 11px; font-weight: 500; font-family: var(--draw-font-ui);
  cursor: pointer; font-variant-numeric: tabular-nums;
  transition: background 140ms ease-out, color 140ms ease-out, opacity 140ms ease-out;
}
.dimo-draw-root .dimo-draw-seg-btn:hover:not(:disabled) { background: var(--draw-surface-raised-hover); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-seg-btn.active { background: var(--draw-ink-primary); color: var(--draw-ink-primary-fg); border-color: transparent; }
.dimo-draw-root .dimo-draw-seg-btn:disabled { opacity: 0.34; cursor: not-allowed; text-decoration: line-through; }

.dimo-draw-root .dimo-draw-select, .dimo-draw-root .dimo-draw-input {
  height: 30px; border-radius: 8px; border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised); color: var(--draw-text-strong);
  font-size: 12px; padding: 0 8px; outline: none; font-family: var(--draw-font-ui); width: 100%;
}
.dimo-draw-root .dimo-draw-select:focus, .dimo-draw-root .dimo-draw-input:focus { border-color: var(--draw-border-strong); }
.dimo-draw-root .dimo-draw-param-inline { display: flex; align-items: center; justify-content: space-between; gap: 8px; font-size: 12px; }
.dimo-draw-root .dimo-draw-param-inline.disabled { opacity: 0.48; }
.dimo-draw-root .dimo-draw-range { width: 100%; accent-color: var(--draw-ink-primary); cursor: pointer; }
.dimo-draw-root .dimo-draw-range:disabled { opacity: 0.4; cursor: not-allowed; }
.dimo-draw-root .dimo-draw-cta-box {
  background: var(--draw-surface-frame); border: 1px solid var(--draw-border-subtle);
  border-radius: 9px; padding: 9px 10px; display: flex; flex-direction: column; gap: 7px;
  font-size: 11px; color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-cap-note {
  font-size: 11px; color: var(--draw-text-muted); background: var(--draw-surface-frame);
  padding: 6px 8px; border-radius: 7px; line-height: 1.4;
}
.dimo-draw-root .dimo-draw-asset-grid { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 6px; }
.dimo-draw-root .dimo-draw-asset-pick {
  border: 1px solid var(--draw-border-subtle); background: var(--draw-surface-frame);
  border-radius: 8px; overflow: hidden; padding: 0; cursor: pointer;
  display: flex; flex-direction: column; text-align: left;
}
.dimo-draw-root .dimo-draw-asset-pick:hover { border-color: var(--draw-ink-primary); }
.dimo-draw-root .dimo-draw-asset-pick img { width: 100%; aspect-ratio: 16 / 10; object-fit: cover; display: block; }
.dimo-draw-root .dimo-draw-asset-pick span {
  font-size: 10px; color: var(--draw-text-strong); padding: 4px 5px;
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
}

/* ==================== INFINITE CANVAS (LEFT SIDE, PURE WHITE BG, NO BORDER, WORKSPACE SVG DOTS) ==================== */
.dimo-draw-root .dimo-draw-canvas {
  flex: 1; min-width: 0; min-height: 0; position: relative; overflow: hidden;
  background: var(--draw-canvas-bg); cursor: default; user-select: none;
  margin: 0;
  border-radius: 0 16px 16px 0;
  border: none;
}
.dimo-draw-root .dimo-draw-canvas.space-pan { cursor: grab; }
.dimo-draw-root .dimo-draw-canvas[data-panning="true"],
.dimo-draw-root .dimo-draw-canvas.panning { cursor: grabbing; }
.dimo-draw-root .dimo-draw-canvas[data-panning="true"] .dimo-draw-canvas-world { pointer-events: none; }
.dimo-draw-root .dimo-draw-marquee {
  position: absolute;
  pointer-events: none;
  z-index: 22;
  background: hsl(var(--primary, 0 0% 10.6%) / 0.08);
  border: 1px solid hsl(var(--primary, 0 0% 10.6%) / 0.45);
  border-radius: 4px;
}
.dimo-draw-root .dimo-draw-canvas-dots-wrap {
  position: absolute;
  inset: 0;
  overflow: hidden;
  pointer-events: none;
  contain: strict;
}
.dimo-draw-root .dimo-draw-canvas-dots {
  position: absolute; top: 0; left: 0; pointer-events: none;
  display: block; transform-origin: 0 0; will-change: transform;
}
.dimo-draw-root .dimo-draw-canvas-dots circle {
  fill: var(--draw-canvas-dot);
}
.dimo-draw-root .dimo-draw-canvas-world { position: absolute; top: 0; left: 0; transform-origin: 0 0; will-change: transform; }
.dimo-draw-root .dimo-draw-canvas-empty {
  position: absolute; inset: 0; display: flex; flex-direction: column;
  align-items: center; justify-content: center; gap: 8px; pointer-events: none;
  color: var(--draw-text-muted); font-size: 12px; text-align: center; padding: 24px 72px;
}

/* Minimal Floating Top-Left HUD Pill */
.dimo-draw-root .dimo-draw-hud-tl {
  position: absolute; top: 14px; left: 14px; z-index: 20;
  display: flex; align-items: center; gap: 6px; pointer-events: none;
}
.dimo-draw-root .dimo-draw-hud-pill {
  pointer-events: auto; height: 30px; padding: 0 10px; border-radius: var(--draw-r-pill);
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-subtle);
  box-shadow: var(--draw-shadow-dock); display: inline-flex; align-items: center; gap: 6px;
  font-size: 11px; color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-hud-filter {
  border: none; background: transparent; color: var(--draw-text-muted);
  font-size: 11px; font-weight: 500; font-family: var(--draw-font-ui);
  padding: 2px 7px; border-radius: var(--draw-r-pill); cursor: pointer;
}
.dimo-draw-root .dimo-draw-hud-filter.active { background: var(--draw-ink-primary); color: var(--draw-ink-primary-fg); }

/* Canvas Image Node (ZERO internal horizontal divider) */
.dimo-draw-root .dimo-draw-node {
  position: absolute; width: 316px; background: var(--draw-surface-card);
  border: 1px solid var(--draw-border-subtle); border-radius: var(--draw-r-container);
  box-shadow: var(--draw-shadow-node); overflow: hidden;
  display: flex; flex-direction: column; cursor: move;
  transition: box-shadow 140ms ease-out, border-color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-node:hover { border-color: var(--draw-border-strong); box-shadow: var(--draw-shadow-node-hover); }
.dimo-draw-root .dimo-draw-node.selected {
  border-color: var(--draw-ink-primary);
  box-shadow: 0 0 0 1.5px var(--draw-ink-primary), var(--draw-shadow-node-hover);
}
.dimo-draw-root .dimo-draw-node.highlight-pulse {
  border-color: var(--draw-status-info);
  box-shadow: 0 0 0 3px var(--draw-status-info-bg), var(--draw-shadow-node-hover);
}
.dimo-draw-root .dimo-draw-node.dragging { box-shadow: var(--draw-shadow-popover); z-index: 15; }
.dimo-draw-root .dimo-draw-node-media { position: relative; background: var(--draw-surface-frame); overflow: hidden; line-height: 0; }
.dimo-draw-root .dimo-draw-node-media img { width: 100%; height: auto; display: block; pointer-events: none; }
.dimo-draw-root .dimo-draw-node-check {
  position: absolute; top: 8px; left: 8px; width: 18px; height: 18px; border-radius: 5px;
  border: 1.5px solid rgba(255, 255, 255, 0.85); background: rgba(20, 20, 20, 0.45);
  color: #ffffff; display: flex; align-items: center; justify-content: center;
  cursor: pointer; padding: 0; opacity: 0; transition: opacity 140ms ease-out;
}
.dimo-draw-root .dimo-draw-node:hover .dimo-draw-node-check,
.dimo-draw-root .dimo-draw-node.selected .dimo-draw-node-check,
.dimo-draw-root .dimo-draw-canvas.batch-mode .dimo-draw-node-check { opacity: 1; }
.dimo-draw-root .dimo-draw-node.selected .dimo-draw-node-check {
  background: var(--draw-ink-primary); border-color: var(--draw-ink-primary); color: var(--draw-ink-primary-fg);
}
.dimo-draw-root .dimo-draw-node-actions {
  position: absolute; top: 7px; right: 7px; display: flex; gap: 4px;
  opacity: 0; transition: opacity 140ms ease-out;
}
.dimo-draw-root .dimo-draw-node:hover .dimo-draw-node-actions { opacity: 1; }
.dimo-draw-root .dimo-draw-overlay-pill {
  height: 22px; padding: 0 7px; border-radius: 6px;
  border: 1px solid rgba(255, 255, 255, 0.22); background: rgba(18, 18, 18, 0.78);
  color: #ffffff; font-size: 10px; font-weight: 500; font-family: var(--draw-font-ui);
  cursor: pointer; display: inline-flex; align-items: center; gap: 3px; line-height: 1;
}
.dimo-draw-root .dimo-draw-overlay-pill-icon {
  width: 22px; padding: 0; justify-content: center;
}
.dimo-draw-root .dimo-draw-overlay-pill:hover { background: rgba(18, 18, 18, 0.94); }

/* Floating Bottom Capsule Dock */
.dimo-draw-root .dimo-draw-dock {
  position: absolute; bottom: 16px; left: 50%; transform: translateX(-50%); z-index: 25;
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-pill); box-shadow: var(--draw-shadow-dock);
  padding: 4px 6px; display: flex; align-items: center; gap: 3px; max-width: calc(100% - 24px);
}
.dimo-draw-root .dimo-draw-dock-btn {
  height: 30px; padding: 0 9px; border-radius: var(--draw-r-pill); border: none;
  background: transparent; color: var(--draw-text-muted); font-size: 11px; font-weight: 500;
  font-family: var(--draw-font-ui); cursor: pointer; display: inline-flex; align-items: center;
  gap: 5px; white-space: nowrap; transition: background 140ms ease-out, color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-dock-btn:hover { background: var(--draw-surface-control-hover); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-dock-btn.active { background: var(--draw-ink-primary); color: var(--draw-ink-primary-fg); }
.dimo-draw-root .dimo-draw-dock-btn-danger { color: var(--draw-status-danger); }
.dimo-draw-root .dimo-draw-dock-btn-danger:hover { background: var(--draw-status-danger-bg); color: var(--draw-status-danger); }
.dimo-draw-root .dimo-draw-dock-icon { width: 30px; padding: 0; justify-content: center; }
.dimo-draw-root .dimo-draw-dock-sep { width: 1px; height: 16px; background: var(--draw-border-subtle); margin: 0 3px; flex-shrink: 0; }

/* Floating Before/After Compare Overlay */
.dimo-draw-root .dimo-draw-compare-float {
  position: absolute; top: 52px; left: 50%; transform: translateX(-50%);
  width: min(620px, calc(100% - 36px)); z-index: 28;
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-strong);
  border-radius: var(--draw-r-container); box-shadow: var(--draw-shadow-popover);
  padding: 10px; display: flex; flex-direction: column; gap: 8px;
}
.dimo-draw-root .dimo-draw-compare-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; font-size: 12px; }
.dimo-draw-root .dimo-draw-compare-box {
  position: relative; width: 100%; aspect-ratio: 16 / 10; border-radius: 9px;
  overflow: hidden; background: var(--draw-surface-frame);
}
.dimo-draw-root .dimo-draw-compare-img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; display: block; }
.dimo-draw-root .dimo-draw-compare-after { position: absolute; inset: 0; }
.dimo-draw-root .dimo-draw-compare-line {
  position: absolute; top: 0; bottom: 0; width: 2px; background: #ffffff;
  box-shadow: 0 0 6px rgba(0, 0, 0, 0.55); pointer-events: none;
}
.dimo-draw-root .dimo-draw-compare-range { position: absolute; inset: 0; width: 100%; height: 100%; opacity: 0; cursor: ew-resize; margin: 0; }

/* ==================== ANNOTATION OVERLAY ==================== */
.dimo-draw-root .dimo-draw-anno-overlay {
  position: absolute; inset: 0; background: var(--draw-canvas-bg); z-index: 35;
  display: flex; flex-direction: column;
}
.dimo-draw-root .dimo-draw-anno-topbar {
  height: 46px; padding: 0 14px; background: var(--draw-surface-page); flex-shrink: 0;
  display: flex; align-items: center; justify-content: space-between; gap: 10px;
}
.dimo-draw-root .dimo-draw-anno-workspace { flex: 1; min-height: 0; display: flex; overflow: hidden; }
.dimo-draw-root .dimo-draw-anno-stage-wrap {
  flex: 1; min-width: 0; display: flex; align-items: center; justify-content: center;
  padding: 18px; position: relative; overflow: hidden;
}
.dimo-draw-root .dimo-draw-anno-stage {
  position: relative; max-width: 100%; max-height: 100%; border-radius: var(--draw-r-container);
  overflow: hidden; border: 1px solid var(--draw-border-strong); background: #111111;
  box-shadow: var(--draw-shadow-node); line-height: 0;
}
.dimo-draw-root .dimo-draw-anno-stage img {
  display: block; max-width: 100%; max-height: calc(100vh - 180px);
  width: auto; height: auto; pointer-events: none; user-select: none;
}
.dimo-draw-root .dimo-draw-anno-canvas { position: absolute; inset: 0; width: 100%; height: 100%; cursor: crosshair; touch-action: none; }
.dimo-draw-root .dimo-draw-anno-side {
  width: 268px; flex-shrink: 0; border-left: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-page); display: flex; flex-direction: column;
  padding: 12px; gap: 10px; min-height: 0;
}
.dimo-draw-root .dimo-draw-anno-list { flex: 1; min-height: 0; overflow-y: auto; display: flex; flex-direction: column; gap: 8px; }
.dimo-draw-root .dimo-draw-anno-card { background: var(--draw-surface-frame); border-radius: 10px; padding: 8px; display: flex; flex-direction: column; gap: 6px; }
.dimo-draw-root .dimo-draw-anno-card-head { display: flex; align-items: center; justify-content: space-between; font-size: 11px; color: var(--draw-text-muted); }
.dimo-draw-root .dimo-draw-anno-input {
  width: 100%; border: 1px solid var(--draw-border-subtle); border-radius: 7px;
  background: var(--draw-surface-raised); color: var(--draw-text-strong);
  font-size: 12px; padding: 5px 8px; outline: none; font-family: var(--draw-font-ui);
}
.dimo-draw-root .dimo-draw-anno-input:focus { border-color: var(--draw-border-strong); }

/* ==================== SUB-VIEWS: RECORDS / GALLERY / TEMPLATES / SKILLS ==================== */
.dimo-draw-root .dimo-draw-page-scroll { flex: 1; min-height: 0; overflow-y: auto; padding: 20px 24px; background: var(--draw-surface-page); }
.dimo-draw-root .dimo-draw-page-header { display: flex; align-items: center; justify-content: space-between; margin-bottom: 16px; gap: 12px; flex-wrap: wrap; }
.dimo-draw-root .dimo-draw-page-title { font-size: 16px; font-weight: 600; letter-spacing: -0.01em; color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-page-sub { font-size: 12px; color: var(--draw-text-muted); margin-top: 2px; }
.dimo-draw-root .dimo-draw-grid-3 { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 14px; }
.dimo-draw-root .dimo-draw-grid-4 { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 12px; }
@media (max-width: 1060px) {
  .dimo-draw-root .dimo-draw-grid-4 { grid-template-columns: repeat(3, minmax(0, 1fr)); }
  .dimo-draw-root .dimo-draw-grid-3 { grid-template-columns: repeat(2, minmax(0, 1fr)); }
}

.dimo-draw-root .dimo-draw-surface-card {
  background: var(--draw-surface-card); border: 1px solid var(--draw-border-strong);
  border-radius: var(--draw-r-container); overflow: hidden;
  display: flex; flex-direction: column; transition: border-color 140ms ease-out, box-shadow 140ms ease-out;
}
.dimo-draw-root .dimo-draw-surface-card:hover {
  border-color: var(--draw-text-subtle);
  box-shadow: var(--draw-shadow-node);
}
.dimo-draw-root .dimo-draw-record-card.is-active {
  border-color: var(--draw-ink-primary);
}

/* Natural Aspect-Ratio Responsive Masonry Grid (Records, Gallery, Templates — Compact 210-250px columns at any viewport width) */
.dimo-draw-root .dimo-draw-masonry-grid {
  column-width: 210px;
  column-gap: 12px;
}
.dimo-draw-root .dimo-draw-masonry-grid.cols-3 {
  column-width: 230px;
  column-gap: 14px;
}
.dimo-draw-root .dimo-draw-media-tile {
  position: relative;
  break-inside: avoid;
  margin-bottom: 12px;
  border-radius: var(--draw-r-container);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-frame);
  overflow: hidden;
  cursor: pointer;
  line-height: 0;
  transition: border-color 140ms ease-out, box-shadow 140ms ease-out;
}
.dimo-draw-root .dimo-draw-media-tile:hover {
  border-color: var(--draw-border-strong);
  box-shadow: var(--draw-shadow-node);
}
.dimo-draw-root .dimo-draw-media-tile img {
  width: 100%;
  height: auto;
  display: block;
}

/* Records Pure-Image Tile with Bottom Black Gradient Overlay + White Prompt Text */
.dimo-draw-root .dimo-draw-record-tile {
  position: relative;
  break-inside: avoid;
  margin-bottom: 14px;
  border-radius: var(--draw-r-container);
  border: 1px solid var(--draw-border-strong);
  background: var(--draw-surface-frame);
  overflow: hidden;
  cursor: pointer;
  line-height: 0;
  transition: border-color 140ms ease-out, box-shadow 140ms ease-out;
}
.dimo-draw-root .dimo-draw-record-tile:hover {
  border-color: var(--draw-text-subtle);
  box-shadow: var(--draw-shadow-node);
}
.dimo-draw-root .dimo-draw-record-tile.is-active {
  border: 1.5px solid var(--draw-ink-primary);
}
.dimo-draw-root .dimo-draw-record-img {
  width: 100%;
  height: auto;
  display: block;
}
.dimo-draw-root .dimo-draw-record-top-badges {
  position: absolute;
  top: 8px;
  left: 8px;
  display: flex;
  align-items: center;
  gap: 5px;
  z-index: 2;
}
.dimo-draw-root .dimo-draw-record-pill {
  height: 20px;
  padding: 0 7px;
  border-radius: 9999px;
  background: rgba(18, 18, 18, 0.72);
  color: #ffffff;
  font-size: 10px;
  font-weight: 500;
  line-height: 1;
  display: inline-flex;
  align-items: center;
}
.dimo-draw-root .dimo-draw-record-pill.is-active {
  background: var(--draw-ink-primary);
  color: var(--draw-ink-primary-fg);
}
.dimo-draw-root .dimo-draw-record-confirm-btn {
  height: 24px;
  padding: 0 8px;
  border-radius: 7px;
  border: 1px solid rgba(255, 255, 255, 0.22);
  background: rgba(18, 18, 18, 0.8);
  color: #ffffff;
  font-size: 11px;
  font-weight: 500;
  cursor: pointer;
  line-height: 1;
}
.dimo-draw-root .dimo-draw-record-confirm-btn.is-danger {
  background: rgba(220, 38, 38, 0.9);
  border-color: transparent;
}
.dimo-draw-root .dimo-draw-record-gradient {
  position: absolute;
  left: 0;
  right: 0;
  bottom: 0;
  padding: 28px 12px 11px;
  background: linear-gradient(
    to top,
    rgba(0, 0, 0, 0.82) 0%,
    rgba(0, 0, 0, 0.48) 56%,
    rgba(0, 0, 0, 0) 100%
  );
  pointer-events: none;
}
.dimo-draw-root .dimo-draw-record-prompt {
  color: #ffffff;
  font-size: 12px;
  font-weight: 500;
  line-height: 1.45;
  text-shadow: 0 1px 2px rgba(0, 0, 0, 0.45);
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
  word-break: break-word;
}
.dimo-draw-root .dimo-draw-record-inline-input {
  pointer-events: auto;
  width: 100%;
  height: 28px;
  padding: 0 8px;
  border-radius: 7px;
  border: 1px solid rgba(255, 255, 255, 0.45);
  background: rgba(18, 18, 18, 0.78);
  color: #ffffff;
  font-size: 12px;
  font-weight: 500;
  line-height: 1.4;
}
.dimo-draw-root .dimo-draw-record-tile:hover .dimo-draw-media-icon-btn {
  opacity: 1;
}

/* Independent Skill Package Inspector & Multi-File Editor Page */
.dimo-draw-root .dimo-draw-skill-list-row:hover {
  background: var(--draw-surface-control);
}
.dimo-draw-root .dimo-draw-skill-pkg-page {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: var(--draw-surface-page);
  color: var(--draw-text-strong);
  overflow: hidden;
}
.dimo-draw-root .dimo-draw-skill-pkg-header {
  padding: 12px 20px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  border-bottom: 1px solid var(--draw-border-subtle);
  flex-shrink: 0;
}
.dimo-draw-root .dimo-draw-skill-pkg-head-left {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  flex-wrap: wrap;
}
.dimo-draw-root .dimo-draw-skill-pkg-root {
  font-size: 11px;
  color: var(--draw-text-subtle);
  max-width: 300px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.dimo-draw-root .dimo-draw-skill-pkg-body {
  flex: 1;
  min-height: 0;
  display: flex;
  overflow: hidden;
}
.dimo-draw-root .dimo-draw-skill-pkg-tree {
  width: 248px;
  flex-shrink: 0;
  border-right: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-frame);
  display: flex;
  flex-direction: column;
  min-height: 0;
}
.dimo-draw-root .dimo-draw-skill-pkg-tree-head {
  padding: 10px 12px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 11px;
  font-weight: 600;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-skill-pkg-newfile {
  padding: 0 10px 10px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.dimo-draw-root .dimo-draw-skill-pkg-file-list {
  flex: 1;
  overflow-y: auto;
  padding: 0 8px 12px;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.dimo-draw-root .dimo-draw-skill-pkg-file-row {
  padding: 6px 8px;
  border-radius: 8px;
  cursor: pointer;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  transition: background 120ms ease-out;
}
.dimo-draw-root .dimo-draw-skill-pkg-file-row:hover {
  background: var(--draw-surface-control);
}
.dimo-draw-root .dimo-draw-skill-pkg-file-row.active {
  background: var(--draw-surface-raised);
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.06);
}
.dimo-draw-root .dimo-draw-skill-pkg-file-meta {
  min-width: 0;
  flex: 1;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.dimo-draw-root .dimo-draw-skill-pkg-file-path {
  font-size: 12px;
  color: var(--draw-text-strong);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.dimo-draw-root .dimo-draw-skill-pkg-file-size {
  font-size: 10px;
  color: var(--draw-text-subtle);
}
.dimo-draw-root .dimo-draw-skill-pkg-file-actions {
  opacity: 0;
  flex-shrink: 0;
  transition: opacity 120ms ease-out;
}
.dimo-draw-root .dimo-draw-skill-pkg-file-row:hover .dimo-draw-skill-pkg-file-actions,
.dimo-draw-root .dimo-draw-skill-pkg-file-row.active .dimo-draw-skill-pkg-file-actions {
  opacity: 1;
}
.dimo-draw-root .dimo-draw-skill-pkg-editor-pane {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: var(--draw-surface-page);
}
.dimo-draw-root .dimo-draw-skill-pkg-editor-bar {
  height: 38px;
  padding: 0 16px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  border-bottom: 1px solid var(--draw-border-subtle);
  flex-shrink: 0;
}
.dimo-draw-root .dimo-draw-skill-pkg-textarea {
  flex: 1;
  width: 100%;
  min-height: 0;
  padding: 16px 20px;
  border: none !important;
  outline: none !important;
  resize: none;
  background: transparent;
  color: var(--draw-text-strong);
  font-size: 13px;
  line-height: 1.65;
  tab-size: 2;
}
.dimo-draw-root .dimo-draw-skill-pkg-binary {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-skill-pkg-binary img {
  max-width: 100%;
  max-height: 100%;
  border-radius: var(--draw-r-container);
  border: 1px solid var(--draw-border-subtle);
}
.dimo-draw-root .dimo-draw-skill-pkg-empty {
  padding: 20px 14px;
  font-size: 12px;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-media-tile-placeholder {
  width: 100%;
  height: 100%;
  background: var(--draw-surface-frame);
}
.dimo-draw-root .dimo-draw-media-tile-icons {
  position: absolute;
  top: 8px;
  right: 8px;
  display: flex;
  align-items: center;
  gap: 5px;
}
.dimo-draw-root .dimo-draw-media-icon-btn {
  width: 26px;
  height: 26px;
  padding: 0;
  border-radius: 8px;
  border: 1px solid rgba(255, 255, 255, 0.22);
  background: rgba(18, 18, 18, 0.72);
  color: #ffffff;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  opacity: 0;
  transition: opacity 130ms ease-out, background 130ms ease-out;
}
.dimo-draw-root .dimo-draw-media-tile:hover .dimo-draw-media-icon-btn,
.dimo-draw-root .dimo-draw-media-icon-btn.is-pinned {
  opacity: 1;
}
.dimo-draw-root .dimo-draw-media-icon-btn.is-pinned {
  color: #f2ae49;
}
.dimo-draw-root .dimo-draw-media-icon-btn:hover {
  background: rgba(18, 18, 18, 0.92);
}
.dimo-draw-root .dimo-draw-gallery-empty {
  padding: 44px 20px;
  border-radius: var(--draw-r-container);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-card);
  text-align: center;
  color: var(--draw-text-muted);
  font-size: 13px;
}
.dimo-draw-root .dimo-draw-prompt-preview-box {
  padding: 11px 12px;
  border-radius: var(--draw-r-control);
  background: var(--draw-surface-frame);
  border: 1px solid var(--draw-border-subtle);
  font-size: 12px;
  line-height: 1.6;
  color: var(--draw-text-strong);
  white-space: pre-wrap;
  word-break: break-word;
  user-select: text;
}
.dimo-draw-root .dimo-draw-mosaic { height: 124px; display: grid; grid-template-columns: 1.4fr 1fr; gap: 2px; background: var(--draw-surface-frame); }
.dimo-draw-root .dimo-draw-mosaic-right { display: grid; grid-template-rows: 1fr 1fr; gap: 2px; }
.dimo-draw-root .dimo-draw-mosaic-cell { overflow: hidden; background: var(--draw-surface-frame); }
.dimo-draw-root .dimo-draw-mosaic-cell img { width: 100%; height: 100%; object-fit: cover; display: block; }
.dimo-draw-root .dimo-draw-card-body { padding: 12px; display: flex; flex-direction: column; gap: 6px; flex: 1; }
.dimo-draw-root .dimo-draw-card-title-row { display: flex; align-items: center; justify-content: space-between; gap: 6px; }
.dimo-draw-root .dimo-draw-card-title { font-size: 13px; font-weight: 600; color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-card-desc { font-size: 12px; color: var(--draw-text-muted); line-height: 1.45; }
.dimo-draw-root .dimo-draw-card-meta { display: flex; flex-wrap: wrap; align-items: center; gap: 5px; margin-top: auto; padding-top: 4px; }
.dimo-draw-root .dimo-draw-hint-bar {
  padding: 8px 12px; background: var(--draw-surface-frame); border-radius: var(--draw-r-control);
  font-size: 12px; color: var(--draw-text-muted); margin-bottom: 14px;
  display: flex; align-items: center; justify-content: space-between; gap: 10px;
}

/* Inset Grouped Lists (Skills View) */
.dimo-draw-root .dimo-draw-inset-group {
  background: var(--draw-settings-card-bg); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-container); overflow: hidden;
}
.dimo-draw-root .dimo-draw-inset-row {
  padding: 13px 16px; display: flex; align-items: flex-start; justify-content: space-between;
  gap: 16px; position: relative;
}
.dimo-draw-root .dimo-draw-inset-row + .dimo-draw-inset-row::before {
  content: ""; position: absolute; top: 0; left: 16px; right: 16px; height: 1px;
  background: var(--draw-settings-divider);
}
.dimo-draw-root .dimo-draw-skill-rule-box {
  margin-top: 7px; padding: 7px 10px; border-left: 2px solid var(--draw-border-strong);
  background: var(--draw-surface-raised); border-radius: 0 6px 6px 0;
  font-family: var(--draw-font-mono); font-size: 11px; color: var(--draw-text-muted);
  line-height: 1.5; white-space: pre-wrap;
}

/* ==================== DIMO NATIVE SETTINGS PAGE SPEC (WHITE PAGE, GRAY CARDS, 16PX-INSET HAIRLINES) ==================== */
.dimo-draw-root .dimo-draw-settings-shell {
  flex: 1;
  width: 100%;
  min-width: 0;
  min-height: 100%;
  overflow-y: auto;
  background: var(--draw-settings-page-bg);
  color: var(--draw-text-strong);
  padding: 24px 28px 36px;
}
.dimo-draw-root .dimo-draw-settings-shell.is-embedded {
  padding: 24px 28px 40px;
}
.dimo-draw-root .dimo-draw-settings-shell .settings-content {
  width: min(100%, 860px);
  margin: 0 auto;
  display: flex;
  flex-direction: column;
  gap: 0;
}
.dimo-draw-root .dimo-draw-settings-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  flex-wrap: wrap;
  margin-bottom: 20px;
}
.dimo-draw-root .dimo-draw-settings-header h2 {
  margin: 0;
  font-size: 20px;
  font-weight: 600;
  line-height: 1.4;
  letter-spacing: -0.01em;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-settings-header p {
  margin: 4px 0 0;
  font-size: 12px;
  font-weight: 400;
  line-height: 1.5;
  color: var(--draw-text-muted);
  max-width: 640px;
}
.dimo-draw-root .dimo-draw-settings-shell .settings-sections {
  display: flex;
  flex-direction: column;
  gap: 22px;
}
.dimo-draw-root .dimo-draw-settings-shell .settings-section {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.dimo-draw-root .dimo-draw-section-head {
  display: flex;
  align-items: flex-end;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  padding: 0 2px;
}
.dimo-draw-root .dimo-draw-section-head h3 {
  margin: 0;
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: 14px;
  font-weight: 600;
  line-height: 1.43;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-section-head p {
  margin: 2px 0 0;
  font-size: 12px;
  font-weight: 400;
  line-height: 1.5;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-settings-card {
  background: var(--draw-settings-card-bg);
  border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-container);
  box-shadow: none;
  overflow: hidden;
}
.dimo-draw-root .dimo-draw-settings-item {
  padding: 13px 16px;
  position: relative;
}
.dimo-draw-root .dimo-draw-settings-item + .dimo-draw-settings-item::before {
  content: "";
  position: absolute;
  top: 0;
  left: 16px;
  right: 16px;
  height: 1px;
  background: var(--draw-settings-divider);
}
.dimo-draw-root .dimo-draw-settings-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  flex-wrap: wrap;
}
.dimo-draw-root .dimo-draw-settings-copy {
  flex: 1 1 260px;
  min-width: 0;
}
.dimo-draw-root .dimo-draw-settings-label {
  font-size: 13px;
  font-weight: 400;
  line-height: 1.45;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-settings-desc {
  font-size: 12px;
  font-weight: 400;
  line-height: 1.5;
  color: var(--draw-text-muted);
  margin-top: 2px;
  word-break: break-word;
}
.dimo-draw-root .dimo-draw-settings-select,
.dimo-draw-root .dimo-draw-settings-input {
  height: 32px;
  min-width: 196px;
  padding: 0 10px;
  border-radius: var(--draw-r-control);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised);
  color: var(--draw-text-strong);
  font-family: var(--draw-font-ui);
  font-size: 12px;
  transition: border-color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-settings-select {
  width: 240px;
  max-width: 100%;
  cursor: pointer;
}
.dimo-draw-root .dimo-draw-settings-select:focus,
.dimo-draw-root .dimo-draw-settings-input:focus,
.dimo-draw-root .dimo-draw-settings-textarea:focus {
  border-color: var(--draw-border-strong);
}
.dimo-draw-root .dimo-draw-settings-textarea {
  width: 100%;
  padding: 8px 10px;
  border-radius: var(--draw-r-control);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised);
  color: var(--draw-text-strong);
  font-size: 12px;
  line-height: 1.5;
  resize: vertical;
}
.dimo-draw-root .dimo-draw-settings-nested {
  margin-top: 12px;
  padding-left: 14px;
  border-left: 2px solid var(--draw-border-strong);
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.dimo-draw-root .dimo-draw-provider-title-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
}
.dimo-draw-root .dimo-draw-provider-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  flex-wrap: wrap;
}
.dimo-draw-root .dimo-draw-preset-panel {
  padding: 12px;
}
.dimo-draw-root .dimo-draw-preset-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
  gap: 8px;
}
.dimo-draw-root .dimo-draw-preset-tile {
  padding: 10px 12px;
  border-radius: var(--draw-r-control);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised);
  color: var(--draw-text-strong);
  text-align: left;
  cursor: pointer;
  display: flex;
  flex-direction: column;
  gap: 5px;
  transition: border-color 140ms ease-out, background 140ms ease-out;
}
.dimo-draw-root .dimo-draw-preset-tile:hover {
  border-color: var(--draw-border-strong);
  background: var(--draw-surface-raised-hover);
}
.dimo-draw-root .dimo-draw-preset-tile-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}
.dimo-draw-root .dimo-draw-preset-tile-name {
  font-size: 12px;
  font-weight: 600;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-preset-tile-desc {
  font-size: 11px;
  color: var(--draw-text-muted);
  line-height: 1.45;
}
.dimo-draw-root .dimo-draw-form-grid-2 {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}
@media (max-width: 640px) {
  .dimo-draw-root .dimo-draw-form-grid-2 {
    grid-template-columns: 1fr;
  }
}
.dimo-draw-root .dimo-draw-form-field {
  display: flex;
  flex-direction: column;
  gap: 5px;
  min-width: 0;
}
.dimo-draw-root .dimo-draw-form-field > span {
  font-size: 11px;
  font-weight: 500;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-form-field .dimo-draw-settings-input {
  width: 100%;
  min-width: 0;
}
.dimo-draw-root .dimo-draw-model-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.dimo-draw-root .dimo-draw-model-row {
  padding: 8px 10px;
  border-radius: var(--draw-r-control);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised);
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
}
.dimo-draw-root .dimo-draw-model-caps {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-wrap: wrap;
}
.dimo-draw-root .dimo-draw-custom-model-box {
  padding: 10px 12px;
  border-radius: var(--draw-r-control);
  border: 1px dashed var(--draw-border-strong);
  background: var(--draw-surface-raised);
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.dimo-draw-root .dimo-draw-cap-checks {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
  font-size: 11px;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-cap-check {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  cursor: pointer;
}
.dimo-draw-root .dimo-draw-range-control {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 200px;
}
.dimo-draw-root .dimo-draw-range-val {
  min-width: 20px;
  text-align: right;
  font-size: 12px;
  font-weight: 500;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-settings-banner {
  padding: 10px 14px;
  border-radius: var(--draw-r-control);
  font-size: 12px;
  line-height: 1.5;
  margin-bottom: 14px;
}
.dimo-draw-root .dimo-draw-settings-banner.is-ok {
  background: var(--draw-status-success-bg);
  color: var(--draw-status-success-text);
}
.dimo-draw-root .dimo-draw-settings-banner.is-warn {
  background: var(--draw-status-warning-bg);
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-settings-banner.is-error {
  background: var(--draw-status-danger-bg);
  color: var(--draw-status-danger);
}
.dimo-draw-root .dimo-draw-settings-issue-list {
  margin: 0;
  padding-left: 16px;
}
.dimo-draw-root .dimo-draw-settings-empty {
  padding: 28px 18px;
  text-align: center;
  font-size: 12px;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-settings-loading {
  padding: 36px 0;
  font-size: 13px;
  color: var(--draw-text-muted);
}

/* ==================== CONTEXT MENU & TOAST ==================== */
.dimo-draw-root .dimo-draw-ctx-menu {
  position: fixed; width: 214px; background: var(--draw-surface-popover);
  border: 1px solid var(--draw-border-subtle); border-radius: var(--draw-r-container);
  box-shadow: var(--draw-shadow-popover); padding: 5px; z-index: 95;
  display: flex; flex-direction: column; gap: 2px;
}
.dimo-draw-root .dimo-draw-ctx-item {
  height: 30px; padding: 0 9px; border: none; background: transparent;
  color: var(--draw-text-strong); font-size: 12px; font-family: var(--draw-font-ui);
  border-radius: 7px; cursor: pointer; display: flex; align-items: center; gap: 8px; text-align: left;
}
.dimo-draw-root .dimo-draw-ctx-item:hover { background: var(--draw-surface-control); }
.dimo-draw-root .dimo-draw-ctx-item-danger { color: var(--draw-status-danger); }
.dimo-draw-root .dimo-draw-ctx-item-danger:hover { background: var(--draw-status-danger-bg); color: var(--draw-status-danger); }
.dimo-draw-root .dimo-draw-ctx-sep { height: 1px; background: var(--draw-border-subtle); margin: 3px 6px; }
.dimo-draw-root .dimo-draw-toast {
  position: absolute; bottom: 64px; right: 18px; background: var(--draw-surface-popover);
  border: 1px solid var(--draw-border-strong); border-radius: var(--draw-r-control);
  box-shadow: var(--draw-shadow-popover); padding: 9px 13px; font-size: 12px;
  color: var(--draw-text-strong); display: flex; align-items: center; gap: 8px;
  z-index: 100; pointer-events: none;
}

@media (prefers-reduced-motion: reduce) {
  .dimo-draw-root *, .dimo-draw-root *::before, .dimo-draw-root *::after {
    transition-duration: 0.01ms !important;
    animation-duration: 0.01ms !important;
  }
}
`;
