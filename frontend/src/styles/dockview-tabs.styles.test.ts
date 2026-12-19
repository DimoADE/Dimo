import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { parse, type Rule } from 'postcss';
import { describe, expect, it } from 'vitest';

const STYLESHEET = resolve(process.cwd(), 'src/styles/dockview-ayu.css');

function declarationsFor(
  selector: string
): Record<string, { value: string; important: boolean }> {
  const css = readFileSync(STYLESHEET, 'utf8');
  const declarations: Record<string, { value: string; important: boolean }> =
    {};
  parse(css).walkRules((rule: Rule) => {
    const normalized = rule.selector.replace(/\s+/g, ' ').trim();
    if (normalized !== selector) return;
    rule.walkDecls((declaration) => {
      declarations[declaration.prop] = {
        value: declaration.value,
        important: declaration.important,
      };
    });
  });
  return declarations;
}

describe('workspace tab strip chrome', () => {
  it('paints the tab strip with topbar chrome and keeps panel bodies on content tokens', () => {
    const theme = declarationsFor(
      '.dockview-theme-light.dockview-theme-ayu, .dockview-theme-ayu.dockview-theme-light, .dockview-theme-ayu'
    );
    const dark = declarationsFor(
      '.dark .dockview-theme-light.dockview-theme-ayu, .dark .dockview-theme-ayu.dockview-theme-light, .dark .dockview-theme-ayu'
    );

    expect(theme['--dv-theme-surface']?.value).toBe('var(--surface-topbar)');
    expect(theme['--dv-theme-bg']?.value).toBe('var(--surface-card-strong)');
    expect(theme['--dv-connected-chrome']?.value).toBe('var(--surface-dialog)');
    expect(dark['--dv-theme-surface']?.value).toBe('var(--surface-topbar)');
    expect(dark['--dv-theme-bg']?.value).toBe('var(--surface-card-strong)');
    expect(dark['--dv-connected-chrome']?.value).toBe('var(--surface-dialog)');

    const stripFill = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-and-actions-container"
    );
    expect(stripFill['backdrop-filter']?.value).toBe(
      'blur(18px) saturate(1.2)'
    );
  });

  it('joins the selected tab to the panel body with side curves', () => {
    const theme = declarationsFor(
      '.dockview-theme-light.dockview-theme-ayu, .dockview-theme-ayu.dockview-theme-light, .dockview-theme-ayu'
    );
    const strip = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-groupview > .dv-tabs-and-actions-container"
    );
    const tabs = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical)"
    );
    const active = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical) > .dv-tab.dv-active-tab .workspace-tab-surface"
    );
    const ears = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical) > .dv-tab.dv-active-tab .workspace-tab-surface::before, [class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical) > .dv-tab.dv-active-tab .workspace-tab-surface::after"
    );
    const leftEar = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical) > .dv-tab.dv-active-tab .workspace-tab-surface::before"
    );
    const rightEar = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical) > .dv-tab.dv-active-tab .workspace-tab-surface::after"
    );

    expect(strip['border-bottom']?.value).toBe('0');
    expect(tabs['--dv-tab-scroll-slack']?.value).toBe('0px');
    expect(tabs.padding?.value).toBe('4px 0 0');
    expect(active['background-color']?.value).toBe(
      'var(--dv-connected-chrome)'
    );
    expect(active['border-radius']?.value).toBe(
      'var(--radius) var(--radius) 0 0'
    );
    expect(active.overflow?.value).toBe('visible');
    expect(theme['--dv-tab-curve']?.value).toBe('var(--radius)');
    expect(theme['--dv-tab-gap']?.value).toBe('calc(var(--radius) * 0.5)');
    expect(theme['--dv-tab-default-width']?.value).toBe('168px');
    expect(theme['--dv-tab-floor-width']?.value).toBe('36px');
    expect(theme['--dv-tab-min-width']?.value).toBe(
      'var(--dv-tab-floor-width)'
    );
    expect(ears.content?.value).toBe("''");
    expect(ears.bottom?.value).toBe('0');
    expect(ears.width?.value).toBe('var(--radius)');
    expect(leftEar.left?.value).toBe('calc(var(--radius) * -1)');
    expect(leftEar.background?.value).toContain('circle at 0 0');
    expect(rightEar.right?.value).toBe('calc(var(--radius) * -1)');
    expect(rightEar.background?.value).toContain('circle at 100% 0');
    expect(
      declarationsFor(
        "[class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical) > .dv-tab.dv-active-tab:first-child"
      )['margin-left']?.value
    ).toBe('var(--radius)');
    expect(
      declarationsFor(
        "[class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical) > .dv-tab.dv-active-tab:last-child"
      )['margin-right']?.value
    ).toBe('var(--radius)');
  });

  it('gives selected and idle tabs the same box and lets the title shrink', () => {
    const activeTab = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical) > .dv-tab.dv-inactive-tab, [class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical) > .dv-tab.dv-active-tab"
    );
    const title = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-default-tab-content"
    );
    const tab = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical) > .dv-tab"
    );

    expect(activeTab.flex?.value).toBe('0 0 auto');
    expect(activeTab['min-width']).toBeUndefined();
    expect(title['min-width']?.value).toBe('0');
    expect(title['max-width']?.value).toBe('none');
    expect(tab.padding?.value).toBe('0');
    expect(tab['min-width']?.value).toBe('var(--dv-tab-floor-width)');
  });

  it('keeps idle and selected tab faces the same height and darkens hovered tab text without a grey pill', () => {
    const strip = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-groupview > .dv-tabs-and-actions-container"
    );
    const idle = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical) > .dv-tab .workspace-tab-surface"
    );
    const tabHover = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical) > .dv-tab:hover"
    );
    const hover = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-container:not(.dv-vertical) > .dv-tab.dv-inactive-tab:hover .workspace-tab-surface"
    );

    expect(strip['z-index']?.value).toBe('1');
    expect(idle.height?.value).toBe('100%');
    expect(idle.margin?.value).toBe('0');
    expect(tabHover.color?.value).toBe('var(--dv-theme-text)');
    expect(tabHover['background-color']?.value).toBe('transparent');
    expect(hover['background-color']?.value).toBe('transparent');
  });

  it('hides the native tab-strip scrollbar without turning the strip into a scrollport', () => {
    const rules = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-scrollable > .dv-tabs-container"
    );
    const surface = declarationsFor(
      "[class*='dockview-theme-ayu'] .workspace-tab-surface"
    );
    const icon = declarationsFor(
      "[class*='dockview-theme-ayu'] .workspace-tab-icon"
    );

    expect(rules['overflow-x']).toBeUndefined();
    expect(rules.overflow).toBeUndefined();
    expect(rules['scrollbar-width']?.value).toBe('none');
    expect(surface['user-select']?.value).toBe('none');
    expect(surface['-webkit-user-drag']).toBeUndefined();
    expect(icon['pointer-events']?.value).toBe('none');
  });

  it('keeps Dockview overlay scrollbar as a thumb without a track', () => {
    const thumb = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-and-actions-container .dv-scrollbar"
    );
    const horizontal = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-and-actions-container .dv-scrollbar-horizontal"
    );

    expect(thumb['border-radius']?.value).toBe('999px');
    expect(horizontal.height?.value).toBe('3px');
  });

  it('rounds the overflow trigger and drops the list below it', () => {
    const trigger = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-overflow-dropdown-default"
    );
    const list = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-overflow-container"
    );

    expect(trigger['border-radius']?.value).toBe('var(--radius)');
    expect(list['border-radius']?.value).toBe('var(--radius)');
    expect(list['margin-top']?.value).toBe(
      'calc(var(--dv-tabs-and-actions-container-height, 36px) - 4px)'
    );
  });

  it('does not draw dividers between overflow tab rows', () => {
    const overflowTab = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-tabs-overflow-container .dv-tab:not(:last-child)"
    );

    expect(overflowTab['border-bottom']?.value).toMatch(/^none/);
  });

  it('keeps the workspace sidebar dockview transparent and frameless', () => {
    const sidebar = declarationsFor(
      '.workspace-sidebar, .workspace-sidebar-dockview, .workspace-sidebar-dockview .dv-dockview, .workspace-sidebar-dockview .dv-grid-view, .workspace-sidebar-dockview .dv-groupview, .workspace-sidebar-dockview .dv-content-container'
    );

    expect(sidebar.background?.value).toBe('transparent');
    expect(sidebar.border?.value).toBe('0');
    expect(sidebar['border-radius']?.value).toBe('0');
    expect(sidebar['box-shadow']?.value).toBe('none');

    const sidebarPanels = declarationsFor(
      '.workspace-sidebar-dockview .bg-background:not([data-control-frame]):not(.astryx-text-input):not( .astryx-textarea ):not(.astryx-selector):not(.astryx-multi-selector)'
    );
    expect(sidebarPanels.background?.value).toBe('transparent');
    expect(sidebarPanels['background-color']?.value).toBe('transparent');

    const sidebarTheme = declarationsFor(
      '.workspace-sidebar-dockview .dockview-theme-light.dockview-theme-ayu, .workspace-sidebar-dockview .dockview-theme-ayu.dockview-theme-light, .workspace-sidebar-dockview .dockview-theme-ayu, .dark .workspace-sidebar-dockview .dockview-theme-light.dockview-theme-ayu, .dark .workspace-sidebar-dockview .dockview-theme-ayu.dockview-theme-light, .dark .workspace-sidebar-dockview .dockview-theme-ayu'
    );
    expect(sidebarTheme['--dv-theme-bg']?.value).toBe('transparent');
    expect(sidebarTheme['--dv-connected-chrome']?.value).toBe('transparent');
    expect(sidebarTheme['--dv-group-view-background-color']?.value).toBe(
      'transparent'
    );
  });

  it('keeps Zone B outer corner pockets pure --surface-topbar (#F1F1F1) with no outer shadow or canvas underlay bleed', () => {
    const stageHost = declarationsFor('.workspace-stage-host');
    const stageGroup = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-groupview:not( :is( [data-left-dock='true'], .dv-header-hidden, #group-left, [id^='group-left-'] ) )"
    );
    const canvasOverlay = declarationsFor(
      '.workspace-stage-host > .kanban-overlay'
    );
    const creationOverlay = declarationsFor(
      '.workspace-stage-host > .workspace-stage-creation-overlay'
    );
    const hiddenUnderlay = declarationsFor(
      ".workspace-stage-host[data-canvas-stage-active='true'] [class*='dockview-theme-ayu'] .dv-groupview:not( :is( [data-left-dock='true'], .dv-header-hidden, #group-left, [id^='group-left-'] ) )"
    );

    expect(stageHost.background?.value).toBe('var(--surface-topbar)');
    expect(stageGroup['box-shadow']?.value).toBe('none');
    expect(canvasOverlay['box-shadow']?.value).toBe('none');
    expect(canvasOverlay['border-radius']?.value).toBe(
      'var(--radius-container)'
    );
    expect(creationOverlay['border-radius']?.value).toBe(
      'var(--radius-container)'
    );
    expect(creationOverlay.overflow?.value).toBe('hidden');
    expect(hiddenUnderlay.visibility?.value).toBe('hidden');
    expect(hiddenUnderlay['pointer-events']?.value).toBe('none');
  });

  it('styles floating tab drag ghosts, inset drop gaps, and Dockview 5 drop-target anchors cleanly', () => {
    const ghost = declarationsFor(
      '.workspace-tab-drag-ghost, .workspace-session-tab-ghost'
    );
    const gap = declarationsFor('.workspace-tab-drop-gap');
    const rootDropzone = declarationsFor(
      ".workspace-stage-host [class*='dockview-theme-ayu'].dv-drop-target > .dv-drop-target-dropzone"
    );
    const dropAnchor = declarationsFor(
      "[class*='dockview-theme-ayu'] .dv-drop-target-container > .dv-drop-target-anchor, [class*='dockview-theme-ayu'] .dv-drop-target > .dv-drop-target-dropzone > .dv-drop-target-selection, [class*='dockview-theme-ayu'].dv-drop-target > .dv-drop-target-dropzone > .dv-drop-target-selection"
    );

    expect(ghost.height?.value).toBe('32px');
    expect(ghost['border-radius']?.value).toBe('var(--radius)');
    expect(ghost['background-color']?.value).toBe(
      'var(--surface-popover, var(--surface-dialog))'
    );

    expect(gap['box-sizing']?.value).toBe('border-box');
    expect(gap.border?.value).toContain('dashed');
    expect(gap.outline).toBeUndefined();
    expect(gap['border-radius']?.value).toBe('var(--radius-inner)');

    expect(rootDropzone.top?.value).toBe(
      'var(--dv-tabs-and-actions-container-height, 36px)'
    );
    expect(rootDropzone.height?.value).toBe(
      'calc(100% - var(--dv-tabs-and-actions-container-height, 36px))'
    );

    expect(dropAnchor['border-radius']?.value).toBe('var(--radius-container)');
    expect(dropAnchor.border?.value).toContain('dashed');
    expect(dropAnchor['background-color']?.value).toContain(
      '--dv-drag-over-background-color'
    );
  });

  it('sizes workspace tab file icons to match their container without clipping HTML or SVG icons', () => {
    const icon = declarationsFor(
      "[class*='dockview-theme-ayu'] .workspace-tab-icon"
    );
    const fileIcon = declarationsFor(
      "[class*='dockview-theme-ayu'] .workspace-tab-icon > img, [class*='dockview-theme-ayu'] .workspace-tab-icon > .file-icon"
    );
    const fileIconSvg = declarationsFor(
      "[class*='dockview-theme-ayu'] .workspace-tab-icon > .file-icon > svg"
    );
    const ghostIcon = declarationsFor(
      '.workspace-tab-drag-ghost .workspace-tab-icon'
    );
    const ghostFileIcon = declarationsFor(
      '.workspace-tab-drag-ghost .workspace-tab-icon > img, .workspace-tab-drag-ghost .workspace-tab-icon > .file-icon'
    );

    expect(icon.width?.value).toBe('16px');
    expect(icon.height?.value).toBe('16px');
    expect(icon.flex?.value).toBe('0 0 16px');
    expect(icon.overflow?.value).toBe('visible');
    expect(fileIcon.width?.value).toBe('100%');
    expect(fileIcon.height?.value).toBe('100%');
    expect(fileIconSvg.width?.value).toBe('100%');
    expect(fileIconSvg.height?.value).toBe('100%');
    expect(ghostIcon.width?.value).toBe('16px');
    expect(ghostIcon.height?.value).toBe('16px');
    expect(ghostIcon.overflow?.value).toBe('visible');
    expect(ghostFileIcon.width?.value).toBe('100%');
    expect(ghostFileIcon.height?.value).toBe('100%');
  });
});
