import { fireEvent, render, screen } from '@testing-library/react';
import { getPanelData, type DockviewApi } from 'dockview-core';
import { DockviewReact, type DockviewReadyEvent } from 'dockview-react';
import { beforeAll, describe, expect, it, vi } from 'vitest';
import { syncDockviewGroupRegistry } from '@/utils/dockviewHelpers';
import { registerDockviewOverlayDropGuard } from '@/components/layout/ideLayoutDockviewListeners';
import { installDockviewPointerTabDnd } from '@/utils/dockviewPointerTabDnd';
import { WorkspaceDockviewTab } from './PanelRegistry';

vi.mock('./workspaceTabContextMenu', () => ({
  useWorkspaceEditorTabMenu: () => null,
}));

class ResizeObserverStub {
  observe() {}
  unobserve() {}
  disconnect() {}
}

beforeAll(() => {
  (globalThis as { ResizeObserver?: unknown }).ResizeObserver ??=
    ResizeObserverStub;
});

function Panel() {
  return <div />;
}

function mockElementDimensions(
  element: HTMLElement,
  rect: { left: number; top: number; width: number; height: number }
) {
  Object.defineProperty(element, 'offsetWidth', {
    configurable: true,
    value: rect.width,
  });
  Object.defineProperty(element, 'offsetHeight', {
    configurable: true,
    value: rect.height,
  });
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

describe('workspace tab drag', () => {
  it('starts a dockview drag from the tab title and can land in another column', () => {
    let api: DockviewApi | undefined;
    let reviewGroup: ReturnType<DockviewApi['addGroup']> | undefined;
    const onReady = (event: DockviewReadyEvent) => {
      api = event.api;
      const notes = event.api.addPanel({
        id: 'notes',
        component: 'panel',
        title: 'Notes',
      });
      reviewGroup = event.api.addGroup({
        id: 'group-editor-2',
        direction: 'right',
        referencePanel: notes,
      });
      event.api.addPanel({
        id: 'review',
        component: 'panel',
        title: 'Review',
        position: { referenceGroup: reviewGroup, direction: 'within' },
      });
    };

    render(
      <DockviewReact
        components={{ panel: Panel }}
        defaultTabComponent={WorkspaceDockviewTab}
        onReady={onReady}
      />
    );

    const title = screen.getByText('笔记');
    const surface = title.closest('.workspace-tab-surface');
    const tab = surface?.closest('.dv-tab');
    expect(surface).not.toHaveAttribute('draggable');
    expect(tab).toHaveAttribute('draggable', 'true');

    const drag = fireEvent.dragStart(title);
    expect(drag).toBe(true);

    expect(getPanelData()?.panelId).toBe('notes');
    if (!reviewGroup) throw new Error('expected a second editor column');

    api?.getPanel('notes')?.api.moveTo({ group: reviewGroup });

    expect(api?.getPanel('notes')?.group.id).toBe(reviewGroup.id);
    expect(api?.getPanel('review')?.group.id).toBe(reviewGroup.id);
  });

  it('bridges pointer tab drag across editor and session tab bars without triggering native OLE no-drop', () => {
    let api: DockviewApi | undefined;
    let editorGroup: ReturnType<DockviewApi['addGroup']> | undefined;
    let sessionGroup: ReturnType<DockviewApi['addGroup']> | undefined;

    const onReady = (event: DockviewReadyEvent) => {
      api = event.api;
      const notes = event.api.addPanel({
        id: 'notes',
        component: 'panel',
        title: 'Notes',
      });
      editorGroup = notes.group;
      (editorGroup as { id: string }).id = 'group-editor-1';
      syncDockviewGroupRegistry(event.api);
      event.api.addPanel({
        id: 'git',
        component: 'panel',
        title: 'Git',
        position: { referenceGroup: editorGroup, direction: 'within' },
      });

      sessionGroup = event.api.addGroup({
        id: 'group-right',
        direction: 'right',
        referencePanel: notes,
      });
      event.api.addPanel({
        id: 'ai-chat:session-1',
        component: 'panel',
        title: 'Session 1',
        params: { sessionId: 'session-1', agent: 'CLAUDE_CODE' },
        position: { referenceGroup: sessionGroup, direction: 'within' },
      });
    };

    const { container } = render(
      <DockviewReact
        components={{ panel: Panel }}
        defaultTabComponent={WorkspaceDockviewTab}
        onReady={onReady}
      />
    );

    const bridge = installDockviewPointerTabDnd(container);

    try {
      const notesTitle = screen.getByText('笔记');
      const notesTab = notesTitle.closest('.dv-tab') as HTMLElement | null;
      const sessionSurface = container.querySelector(
        '[data-session-tab="true"]'
      ) as HTMLElement | null;
      const sessionTab = sessionSurface?.closest(
        '.dv-tab'
      ) as HTMLElement | null;
      expect(notesTab).toBeTruthy();
      expect(sessionTab).toBeTruthy();
      if (!notesTab || !sessionTab || !editorGroup || !sessionGroup) {
        throw new Error('expected tabs and groups to be mounted');
      }

      mockElementDimensions(notesTab, {
        left: 20,
        top: 4,
        width: 90,
        height: 28,
      });
      mockElementDimensions(sessionTab, {
        left: 520,
        top: 4,
        width: 64,
        height: 28,
      });

      const originalElementFromPoint = document.elementFromPoint;
      document.elementFromPoint = vi.fn((x: number) => {
        if (x >= 500) return sessionTab;
        return notesTab;
      });

      try {
        fireEvent.pointerDown(notesTitle, {
          button: 0,
          buttons: 1,
          pointerId: 1,
          clientX: 40,
          clientY: 16,
        });

        fireEvent.pointerMove(window, {
          buttons: 1,
          pointerId: 1,
          clientX: 60,
          clientY: 16,
        });

        expect(document.body.style.cursor).toBe('grabbing');
        expect(
          document.body.querySelector('[data-dockview-tab-drag-ghost="true"]')
        ).toBeTruthy();

        fireEvent.pointerMove(window, {
          buttons: 1,
          pointerId: 1,
          clientX: 540,
          clientY: 16,
        });

        fireEvent.pointerUp(window, {
          button: 0,
          pointerId: 1,
          clientX: 540,
          clientY: 16,
        });

        expect(api?.getPanel('notes')?.group.id).toBe(sessionGroup.id);
        expect(
          document.body.querySelector('[data-dockview-tab-drag-ghost="true"]')
        ).toBeNull();
      } finally {
        document.elementFromPoint = originalElementFromPoint;
      }
    } finally {
      bridge.dispose();
    }
  });

  it('opens a drop gap on another page block tab strip and inserts there', () => {
    let api: DockviewApi | undefined;

    const onReady = (event: DockviewReadyEvent) => {
      api = event.api;
      const notes = event.api.addPanel({
        id: 'notes',
        component: 'panel',
        title: 'Notes',
      });
      (notes.group as { id: string }).id = 'group-editor-1';
      syncDockviewGroupRegistry(event.api);
      event.api.addPanel({
        id: 'git',
        component: 'panel',
        title: 'Git',
        position: { referenceGroup: notes.group, direction: 'within' },
      });
      const reviewGroup = event.api.addGroup({
        id: 'group-editor-2',
        direction: 'right',
        referencePanel: notes,
      });
      event.api.addPanel({
        id: 'review',
        component: 'panel',
        title: 'Review',
        position: { referenceGroup: reviewGroup, direction: 'within' },
      });
    };

    const { container } = render(
      <DockviewReact
        components={{ panel: Panel }}
        defaultTabComponent={WorkspaceDockviewTab}
        onReady={onReady}
      />
    );
    const bridge = installDockviewPointerTabDnd(container);

    try {
      const notesTab = screen
        .getByText('笔记')
        .closest('.dv-tab') as HTMLElement;
      const reviewTab = screen
        .getByText('Review')
        .closest('.dv-tab') as HTMLElement;
      const sourceHeader = notesTab.closest(
        '.dv-tabs-and-actions-container'
      ) as HTMLElement;
      const targetHeader = reviewTab.closest(
        '.dv-tabs-and-actions-container'
      ) as HTMLElement;
      notesTab.style.width = '168px';
      reviewTab.style.width = '168px';
      mockElementDimensions(notesTab, {
        left: 12,
        top: 4,
        width: 168,
        height: 28,
      });
      mockElementDimensions(reviewTab, {
        left: 420,
        top: 4,
        width: 168,
        height: 28,
      });
      mockElementDimensions(sourceHeader, {
        left: 0,
        top: 0,
        width: 300,
        height: 36,
      });
      mockElementDimensions(targetHeader, {
        left: 400,
        top: 0,
        width: 300,
        height: 36,
      });

      const originalElementFromPoint = document.elementFromPoint;
      const originalElementsFromPoint =
        document.elementsFromPoint?.bind(document);
      document.elementFromPoint = vi.fn((x: number) =>
        x >= 400 ? reviewTab : notesTab
      );
      document.elementsFromPoint = vi.fn((x: number) => [
        x >= 400 ? reviewTab : notesTab,
      ]);

      try {
        fireEvent.pointerDown(notesTab, {
          button: 0,
          buttons: 1,
          pointerId: 1,
          clientX: 40,
          clientY: 16,
        });
        fireEvent.pointerMove(window, {
          buttons: 1,
          pointerId: 1,
          clientX: 80,
          clientY: 16,
        });
        fireEvent.pointerMove(window, {
          buttons: 1,
          pointerId: 1,
          clientX: 460,
          clientY: 16,
        });

        const gap = targetHeader.querySelector('.workspace-tab-drop-gap');
        expect(gap).toBeTruthy();
        expect(gap?.parentElement).toBe(reviewTab.parentElement);
        expect(notesTab).toHaveClass('workspace-tab-drag-source');
        expect(
          sourceHeader.querySelector('.workspace-tab-drop-gap')
        ).toBeNull();

        fireEvent.pointerUp(window, {
          button: 0,
          pointerId: 1,
          clientX: 460,
          clientY: 16,
        });

        expect(api?.getPanel('notes')?.group.id).toBe('group-editor-2');
        expect(
          api?.getPanel('review')?.group.panels.map((panel) => panel.id)
        ).toEqual(['notes', 'review']);
      } finally {
        document.elementFromPoint = originalElementFromPoint;
        if (originalElementsFromPoint) {
          document.elementsFromPoint = originalElementsFromPoint;
        }
      }
    } finally {
      bridge.dispose();
    }
  });

  it('reorders tabs in the same page block when the drop stays on the tab bar', () => {
    let api: DockviewApi | undefined;

    const onReady = (event: DockviewReadyEvent) => {
      api = event.api;
      const first = event.api.addPanel({
        id: 'alpha-tab',
        component: 'panel',
        title: 'Alpha',
      });
      event.api.addPanel({
        id: 'beta-tab',
        component: 'panel',
        title: 'Beta',
        position: { referencePanel: first, direction: 'within' },
      });
    };

    const { container } = render(
      <DockviewReact
        components={{ panel: Panel }}
        defaultTabComponent={WorkspaceDockviewTab}
        onReady={onReady}
      />
    );

    const bridge = installDockviewPointerTabDnd(container);
    const guard = registerDockviewOverlayDropGuard(api!, { current: null });

    try {
      const notesTab = screen
        .getByText('Alpha')
        .closest('.dv-tab') as HTMLElement;
      const previewTab = screen
        .getByText('Beta')
        .closest('.dv-tab') as HTMLElement;
      const header = notesTab.closest(
        '.dv-tabs-and-actions-container'
      ) as HTMLElement;
      expect(notesTab).toBeTruthy();
      expect(previewTab).toBeTruthy();
      expect(header).toBeTruthy();

      notesTab.style.width = '168px';
      mockElementDimensions(notesTab, {
        left: 0,
        top: 4,
        width: 168,
        height: 28,
      });
      mockElementDimensions(previewTab, {
        left: 120,
        top: 4,
        width: 120,
        height: 28,
      });
      header.getBoundingClientRect = () =>
        ({
          left: 0,
          top: 0,
          right: 400,
          bottom: 36,
          width: 400,
          height: 36,
          x: 0,
          y: 0,
          toJSON: () => ({}),
        }) as DOMRect;

      const originalElementFromPoint = document.elementFromPoint;
      document.elementFromPoint = vi.fn(() => previewTab);

      try {
        fireEvent.pointerDown(notesTab, {
          button: 0,
          buttons: 1,
          pointerId: 1,
          clientX: 40,
          clientY: 16,
        });
        fireEvent.pointerMove(window, {
          buttons: 1,
          pointerId: 1,
          clientX: 200,
          clientY: 16,
        });
        fireEvent.pointerUp(window, {
          button: 0,
          pointerId: 1,
          clientX: 200,
          clientY: 16,
        });

        expect(
          api?.getPanel('alpha-tab')?.group.panels.map((panel) => panel.id)
        ).toEqual(['beta-tab', 'alpha-tab']);
        const moved = screen
          .getByText('Alpha')
          .closest('.dv-tab') as HTMLElement;
        expect(moved.style.width).toBe('168px');
      } finally {
        document.elementFromPoint = originalElementFromPoint;
      }
    } finally {
      guard.dispose();
      bridge.dispose();
    }
  });

  it('cancels a follow-up native dragstart in capture phase so Dockview panel transfer stays intact', () => {
    let api: DockviewApi | undefined;
    let editorGroup: ReturnType<DockviewApi['addGroup']> | undefined;
    let sessionGroup: ReturnType<DockviewApi['addGroup']> | undefined;

    const onReady = (event: DockviewReadyEvent) => {
      api = event.api;
      const notes = event.api.addPanel({
        id: 'notes',
        component: 'panel',
        title: 'Notes',
      });
      editorGroup = notes.group;
      (editorGroup as { id: string }).id = 'group-editor-1';
      syncDockviewGroupRegistry(event.api);

      sessionGroup = event.api.addGroup({
        id: 'group-right',
        direction: 'right',
        referencePanel: notes,
      });
      event.api.addPanel({
        id: 'ai-chat:session-1',
        component: 'panel',
        title: 'Session 1',
        params: { sessionId: 'session-1', agent: 'CLAUDE_CODE' },
        position: { referenceGroup: sessionGroup, direction: 'within' },
      });
    };

    const { container } = render(
      <DockviewReact
        components={{ panel: Panel }}
        defaultTabComponent={WorkspaceDockviewTab}
        onReady={onReady}
      />
    );

    const bridge = installDockviewPointerTabDnd(container);

    try {
      const notesTitle = screen.getByText('笔记');
      const notesTab = notesTitle.closest('.dv-tab') as HTMLElement | null;
      const sessionSurface = container.querySelector(
        '[data-session-tab="true"]'
      ) as HTMLElement | null;
      const sessionTab = sessionSurface?.closest(
        '.dv-tab'
      ) as HTMLElement | null;
      if (!notesTab || !sessionTab || !editorGroup || !sessionGroup) {
        throw new Error('expected tabs and groups to be mounted');
      }

      mockElementDimensions(notesTab, {
        left: 20,
        top: 4,
        width: 90,
        height: 28,
      });
      mockElementDimensions(sessionTab, {
        left: 520,
        top: 4,
        width: 64,
        height: 28,
      });

      const originalElementFromPoint = document.elementFromPoint;
      document.elementFromPoint = vi.fn((x: number) => {
        if (x >= 500) return sessionTab;
        return notesTab;
      });

      try {
        fireEvent.pointerDown(notesTitle, {
          button: 0,
          buttons: 1,
          pointerId: 1,
          clientX: 40,
          clientY: 16,
        });

        fireEvent.pointerMove(window, {
          buttons: 1,
          pointerId: 1,
          clientX: 52,
          clientY: 16,
        });

        expect(getPanelData()?.panelId).toBe('notes');

        // Simulate Chromium firing its native dragstart after pointermove
        // already dispatched our synthetic dragstart and began pointer DnD.
        const followUpDragStart = new Event('dragstart', {
          bubbles: true,
          cancelable: true,
        });
        notesTab.dispatchEvent(followUpDragStart);

        expect(followUpDragStart.defaultPrevented).toBe(true);
        expect(getPanelData()?.panelId).toBe('notes');
        expect(document.body.style.cursor).toBe('grabbing');
        expect(
          document.body.querySelector('[data-dockview-tab-drag-ghost="true"]')
        ).toBeTruthy();

        fireEvent.pointerMove(window, {
          buttons: 1,
          pointerId: 1,
          clientX: 540,
          clientY: 16,
        });

        fireEvent.pointerUp(window, {
          button: 0,
          pointerId: 1,
          clientX: 540,
          clientY: 16,
        });

        expect(api?.getPanel('notes')?.group.id).toBe(sessionGroup.id);
        expect(
          document.body.querySelector('[data-dockview-tab-drag-ghost="true"]')
        ).toBeNull();
      } finally {
        document.elementFromPoint = originalElementFromPoint;
      }
    } finally {
      bridge.dispose();
    }
  });
});
