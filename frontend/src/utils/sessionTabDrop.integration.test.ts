import { beforeAll, describe, expect, it, vi } from 'vitest';
import { createDockview, type DockviewApi } from 'dockview-core';
import {
  applySessionTabDrop,
  bindSessionTabDropApi,
  clearSessionTabDropPreview,
  readSessionTabDrop,
} from './sessionTabDrop';

class ResizeObserverStub {
  observe() {}
  unobserve() {}
  disconnect() {}
}

beforeAll(() => {
  (globalThis as { ResizeObserver?: unknown }).ResizeObserver ??=
    ResizeObserverStub;
});

function mockRect(
  element: HTMLElement,
  rect: { left: number; top: number; width: number; height: number }
) {
  element.getBoundingClientRect = () =>
    ({
      left: rect.left,
      top: rect.top,
      right: rect.left + rect.width,
      bottom: rect.top + rect.height,
      width: rect.width,
      height: rect.height,
      x: rect.left,
      y: rect.top,
      toJSON: () => ({}),
    }) as DOMRect;
}

function createStage(): { stage: HTMLElement; api: DockviewApi } {
  const stage = document.createElement('div');
  stage.className = 'workspace-stage-host';
  const zone = document.createElement('div');
  zone.className = 'tab-bar-drop-zone';
  stage.appendChild(zone);
  document.body.appendChild(stage);
  const api = createDockview(zone, {
    createComponent: () => ({
      element: document.createElement('div'),
      init: () => {},
      dispose: () => {},
    }),
  });
  api.layout(800, 600, true);
  api.addPanel({
    id: 'welcome',
    component: 'welcome',
    title: 'Welcome',
  });
  bindSessionTabDropApi(stage, api);
  return { stage, api };
}

describe('session list drag onto page blocks', () => {
  it('inserts into a tab strip and splits a page block from the content edge', () => {
    const { stage, api } = createStage();
    const tab = stage.querySelector('.dv-tab') as HTMLElement;
    const header = tab.closest('.dv-tabs-and-actions-container') as HTMLElement;
    const content = stage.querySelector('.dv-content-container') as HTMLElement;
    mockRect(header, { left: 0, top: 0, width: 400, height: 36 });
    mockRect(tab, { left: 8, top: 4, width: 168, height: 28 });
    mockRect(content, { left: 0, top: 36, width: 400, height: 500 });

    const originalFromPoint = document.elementFromPoint;
    const originalFromPoints = document.elementsFromPoint?.bind(document);
    document.elementsFromPoint = vi.fn((_x: number, y: number) => [
      y < 36 ? tab : content,
    ]);
    document.elementFromPoint = vi.fn((_x: number, y: number) =>
      y < 36 ? tab : content
    );

    try {
      const onStrip = readSessionTabDrop(40, 16);
      expect(onStrip?.kind).toBe('strip');
      expect(header.querySelector('.workspace-tab-drop-gap')).toBeTruthy();
      if (onStrip?.kind !== 'strip')
        throw new Error('expected a tab-strip drop');
      expect(
        applySessionTabDrop(api, onStrip, {
          sessionId: 's1',
          workspaceId: 'w1',
          title: 'Alpha',
        })
      ).toBe(true);
      expect(api.getPanel('ai-chat:s1')?.group.panels[0]?.id).toBe(
        'ai-chat:s1'
      );

      const onEdge = readSessionTabDrop(20, 200);
      expect(onEdge).toEqual({
        kind: 'split',
        groupElement: content.closest('.dv-groupview'),
        direction: 'left',
      });
      if (onEdge?.kind !== 'split') throw new Error('expected a split drop');
      expect(
        applySessionTabDrop(api, onEdge, {
          sessionId: 's2',
          workspaceId: 'w1',
          title: 'Beta',
        })
      ).toBe(true);
      expect(api.getPanel('ai-chat:s2')?.group.id).not.toBe(
        api.getPanel('welcome')?.group.id
      );
      expect(api.groups.length).toBeGreaterThan(1);
    } finally {
      document.elementFromPoint = originalFromPoint;
      if (originalFromPoints) document.elementsFromPoint = originalFromPoints;
      clearSessionTabDropPreview();
      stage.remove();
    }
  });
});
