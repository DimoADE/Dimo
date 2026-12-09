import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { parse, type Rule } from 'postcss';
import { describe, expect, it } from 'vitest';

const STYLESHEET = resolve(process.cwd(), 'src/styles/dockview-ayu.css');

function rules(): Rule[] {
  return parse(readFileSync(STYLESHEET, 'utf8')).nodes.filter(
    (node): node is Rule => node.type === 'rule'
  );
}

function selector(rule: Rule): string {
  return rule.selector.replace(/\s+/g, ' ').trim();
}

function declaration(rule: Rule, prop: string): string | undefined {
  let value: string | undefined;
  rule.walkDecls(prop, (decl) => {
    value = decl.value;
  });
  return value;
}

describe('workspace dockview sash', () => {
  it('draws a 1px line and a centered capsule for every horizontal sash state', () => {
    const line = rules().find((rule) =>
      selector(rule).endsWith(
        '.dv-split-view-container.dv-horizontal > .dv-sash-container > .dv-sash'
      )
    );
    const capsule = rules().find((rule) =>
      selector(rule).endsWith(
        '.dv-split-view-container.dv-horizontal > .dv-sash-container > .dv-sash::after'
      )
    );

    expect(line).toBeTruthy();
    expect(selector(line!)).not.toContain('dv-enabled');
    expect(declaration(line!, 'width')).toBe('1px');
    expect(declaration(line!, 'margin-left')).toBe('1.5px');
    expect(declaration(line!, 'background-color')).toBe(
      'var(--workspace-divider-color, var(--dv-sash-color))'
    );
    expect(declaration(capsule!, 'width')).toBe('4px');
    expect(declaration(capsule!, 'height')).toBe('21px');
    expect(selector(capsule!)).not.toContain('dv-enabled');
  });

  it('keeps the horizontal hover and active states on the hairline and capsule', () => {
    const line = rules().find(
      (rule) =>
        selector(rule).includes('.dv-sash:hover') &&
        selector(rule).includes('.dv-horizontal') &&
        selector(rule).includes('.dv-sash:active') &&
        !selector(rule).includes('::after')
    );
    const capsule = rules().find(
      (rule) =>
        selector(rule).includes('.dv-sash:hover::after') &&
        selector(rule).includes('.dv-horizontal') &&
        selector(rule).includes('.dv-sash:active::after')
    );

    expect(declaration(line!, 'background-color')).toBe(
      'var(--workspace-divider-hover, var(--dv-active-sash-color))'
    );
    expect(declaration(capsule!, 'transform')).toBe(
      'translate(-50%, -50%) scaleX(1.35)'
    );
  });

  it('draws the same hairline and capsule for vertical sashes', () => {
    const line = rules().find((rule) =>
      selector(rule).endsWith(
        '.dv-split-view-container.dv-vertical > .dv-sash-container > .dv-sash'
      )
    );
    const capsule = rules().find((rule) =>
      selector(rule).endsWith(
        '.dv-split-view-container.dv-vertical > .dv-sash-container > .dv-sash::after'
      )
    );

    expect(selector(line!)).not.toContain('dv-enabled');
    expect(declaration(line!, 'height')).toBe('1px');
    expect(declaration(line!, 'margin-top')).toBe('1.5px');
    expect(declaration(capsule!, 'width')).toBe('21px');
    expect(declaration(capsule!, 'height')).toBe('4px');
  });

  it('hides the library separator so it cannot stack into a thick bar', () => {
    const hidden = rules().find(
      (rule) =>
        selector(rule).includes('.dv-horizontal') &&
        selector(rule).includes('.dv-vertical') &&
        selector(rule).includes('::before') &&
        selector(rule).includes('.dv-view:not(:first-child)')
    );
    const theme = rules().find((rule) =>
      selector(rule).startsWith('.dockview-theme-light.dockview-theme-ayu')
    );

    expect(declaration(hidden!, 'display')).toBe('none');
    expect(
      declaration(
        rules().find((rule) =>
          selector(rule).endsWith(
            "[class*='dockview-theme-ayu'] .workspace-right-panel"
          )
        )!,
        'border-left'
      )
    ).toBe('0');
    expect(declaration(theme!, '--dv-separator-border')).toBe('transparent');
    expect(declaration(theme!, '--dv-active-sash-color')).toBe(
      'var(--workspace-divider-hover)'
    );
  });

  it('gives split panels inside sidebar and stage hosts a visible resting divider color in light and dark modes', () => {
    const lightHosts = rules().find(
      (rule) =>
        selector(rule) === '.workspace-sidebar-dockview, .workspace-stage-host'
    );
    const darkHosts = rules().find(
      (rule) =>
        selector(rule) ===
        '.dark .workspace-sidebar-dockview, .dark .workspace-stage-host'
    );

    const lightColor = declaration(lightHosts!, '--workspace-divider-color');
    const darkColor = declaration(darkHosts!, '--workspace-divider-color');

    expect(lightColor).toBeTruthy();
    expect(lightColor).not.toBe('transparent');
    expect(darkColor).toBeTruthy();
    expect(darkColor).not.toBe('transparent');
  });

  it('aligns the workspace sidebar sash directly over the Zone B seam without reserving dead bottom sidebar padding', () => {
    const leftSash = rules().find(
      (rule) => selector(rule) === '.workspace-sidebar-sash-left'
    );
    const rightSash = rules().find(
      (rule) => selector(rule) === '.workspace-sidebar-sash-right'
    );
    const sashLine = rules().find(
      (rule) => selector(rule) === '.workspace-sidebar-sash::before'
    );
    const hiddenSash = rules().find(
      (rule) =>
        selector(rule) ===
        ".workspace-sidebar-sash[data-workspace-sidebar-visible='false']"
    );
    const deadBottomPadding = rules().find(
      (rule) =>
        selector(rule).includes("data-left-dock-split-bottom='true'") &&
        declaration(rule, 'padding-bottom') === '44px'
    );

    expect(declaration(leftSash!, 'margin-left')).toBe('-5px');
    expect(declaration(leftSash!, 'margin-right')).toBe('-6px');
    expect(declaration(rightSash!, 'margin-left')).toBe('-6px');
    expect(declaration(rightSash!, 'margin-right')).toBe('-5px');
    expect(declaration(sashLine!, 'top')).toBe('var(--radius-container)');
    expect(declaration(sashLine!, 'bottom')).toBe('var(--radius-container)');
    expect(declaration(hiddenSash!, 'margin')).toBe('0');
    expect(deadBottomPadding).toBeUndefined();
  });

  it('draws internal dividers between split WorkspaceSidebar panels and hides resting shell-nav stage boundaries until hover or drag', () => {
    const sidebarSplitLeft = rules().find(
      (rule) =>
        selector(rule).includes(
          ".workspace-sidebar-dockview .dv-groupview[data-left-dock-split-left='true']"
        ) && declaration(rule, 'border-left')?.includes('--zone-a-split-divider')
    );
    const sidebarSplitTop = rules().find(
      (rule) =>
        selector(rule).includes(
          ".workspace-sidebar-dockview .dv-groupview[data-left-dock-split-top='true']"
        ) && declaration(rule, 'border-top')?.includes('--zone-a-split-divider')
    );
    const stageBoundaryResting = rules().find(
      (rule) =>
        selector(rule).endsWith(
          ".dv-sash[data-shell-nav-boundary='true']"
        ) && !selector(rule).includes(':hover')
    );
    const stageBoundaryActive = rules().find(
      (rule) =>
        selector(rule).includes(
          ".dv-sash[data-shell-nav-boundary='true']:hover"
        ) &&
        selector(rule).includes(
          ".dv-sash[data-shell-nav-boundary='true'][data-dragging='true']"
        )
    );
    const rightLayoutRow = rules().find(
      (rule) => selector(rule) === '.workspace-layout-row-right'
    );

    expect(sidebarSplitLeft).toBeTruthy();
    expect(sidebarSplitTop).toBeTruthy();
    expect(declaration(stageBoundaryResting!, 'background-color')).toBe(
      'transparent'
    );
    expect(declaration(stageBoundaryActive!, 'background-color')).toBe(
      'var(--workspace-divider-hover, var(--dv-active-sash-color))'
    );
    expect(declaration(rightLayoutRow!, 'flex-direction')).toBe('row-reverse');
  });
});
