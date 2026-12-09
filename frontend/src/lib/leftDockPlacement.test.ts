import { describe, expect, it, vi } from 'vitest';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import {
  isLeftDockSplit,
  resolveShellNavDropTarget,
  unsplitLeftDockKeepLeading,
} from './leftDockPlacement';

function group(
  panelId: string,
  box: { x: number; y: number; width: number; height: number }
) {
  const element = document.createElement('div');
  Object.defineProperty(element, 'getBoundingClientRect', {
    value: () => ({
      ...box,
      left: box.x,
      top: box.y,
      right: box.x + box.width,
      bottom: box.y + box.height,
      toJSON: () => ({}),
    }),
  });
  const panels = [{ id: panelId }];
  return {
    id: `group-${panelId}`,
    panels,
    element,
    api: { isVisible: true },
  };
}

describe('unsplitLeftDockKeepLeading', () => {
  it('keeps the top pane and removes the rest of a stack', () => {
    const top = group(PANEL_IDS.FILE_TREE, {
      x: 40,
      y: 80,
      width: 240,
      height: 300,
    });
    const bottom = group(PANEL_IDS.SESSION_LIST, {
      x: 40,
      y: 380,
      width: 240,
      height: 300,
    });
    const removePanel = vi.fn();
    const api = {
      groups: [top, bottom],
      removePanel,
    } as never;

    expect(isLeftDockSplit(api)).toBe(true);
    expect(unsplitLeftDockKeepLeading(api)).toBe(true);
    expect(removePanel).toHaveBeenCalledWith(bottom.panels[0]);
    expect(removePanel).not.toHaveBeenCalledWith(top.panels[0]);
  });

  it('keeps the left pane and removes the rest of a row', () => {
    const left = group(PANEL_IDS.FILE_TREE, {
      x: 40,
      y: 80,
      width: 200,
      height: 600,
    });
    const right = group(PANEL_IDS.SESSION_LIST, {
      x: 240,
      y: 80,
      width: 200,
      height: 600,
    });
    const removePanel = vi.fn();
    const api = {
      groups: [right, left],
      removePanel,
    } as never;

    expect(unsplitLeftDockKeepLeading(api)).toBe(true);
    expect(removePanel).toHaveBeenCalledWith(right.panels[0]);
    expect(removePanel).not.toHaveBeenCalledWith(left.panels[0]);
  });
});

describe('resolveShellNavDropTarget', () => {
  function mountStageHost(box: {
    x: number;
    y: number;
    width: number;
    height: number;
  }) {
    const stageEl = document.createElement('div');
    stageEl.className = 'workspace-stage-host';
    Object.defineProperty(stageEl, 'getBoundingClientRect', {
      value: () => ({
        ...box,
        left: box.x,
        top: box.y,
        right: box.x + box.width,
        bottom: box.y + box.height,
        toJSON: () => ({}),
      }),
    });
    document.body.appendChild(stageEl);
    return stageEl;
  }

  it('resolves the right stage edge even when dragging slightly above the stage top or past its right edge', () => {
    const stageEl = mountStageHost({ x: 240, y: 44, width: 1000, height: 700 });
    const leftGroup = group(PANEL_IDS.FILE_TREE, {
      x: 36,
      y: 44,
      width: 204,
      height: 700,
    });
    leftGroup.element.setAttribute('data-left-dock', 'true');
    const sidebarApi = { groups: [leftGroup] } as never;
    const stageApi = { groups: [] } as never;

    try {
      const aboveTopTarget = resolveShellNavDropTarget(
        sidebarApi,
        { x: 1180, y: 24 },
        PANEL_IDS.FILE_TREE,
        { independentSidebarSide: 'left', sidebarVisible: true, stageApi }
      );
      expect(aboveTopTarget).toEqual(
        expect.objectContaining({ side: 'right', zone: 'right' })
      );

      const pastRightEdgeTarget = resolveShellNavDropTarget(
        sidebarApi,
        { x: 1265, y: 200 },
        PANEL_IDS.FILE_TREE,
        { independentSidebarSide: 'left', sidebarVisible: true, stageApi }
      );
      expect(pastRightEdgeTarget).toEqual(
        expect.objectContaining({ side: 'right', zone: 'right' })
      );
    } finally {
      stageEl.remove();
    }
  });

  it('resolves an already-docked right-side panel when the pointer slightly overshoots the top or right edge', () => {
    const stageEl = mountStageHost({ x: 240, y: 44, width: 1000, height: 700 });
    const leftGroup = group(PANEL_IDS.FILE_TREE, {
      x: 36,
      y: 44,
      width: 204,
      height: 700,
    });
    leftGroup.element.setAttribute('data-left-dock', 'true');

    const rightGroup = group(PANEL_IDS.GIT, {
      x: 1000,
      y: 44,
      width: 240,
      height: 700,
    });
    rightGroup.element.setAttribute('data-left-dock', 'true');
    rightGroup.element.setAttribute('data-shell-nav-side', 'right');

    const sidebarApi = { groups: [leftGroup] } as never;
    const stageApi = { groups: [rightGroup] } as never;

    try {
      const topOvershoot = resolveShellNavDropTarget(
        sidebarApi,
        { x: 1120, y: 20 },
        PANEL_IDS.FILE_TREE,
        { independentSidebarSide: 'left', sidebarVisible: true, stageApi }
      );
      expect(topOvershoot).toEqual(
        expect.objectContaining({
          side: 'right',
          zone: 'top',
          targetPanelId: PANEL_IDS.GIT,
        })
      );

      const rightOvershoot = resolveShellNavDropTarget(
        sidebarApi,
        { x: 1260, y: 400 },
        PANEL_IDS.FILE_TREE,
        { independentSidebarSide: 'left', sidebarVisible: true, stageApi }
      );
      expect(rightOvershoot).toEqual(
        expect.objectContaining({
          side: 'right',
          zone: 'right',
          targetPanelId: PANEL_IDS.GIT,
        })
      );
    } finally {
      stageEl.remove();
    }
  });
});
