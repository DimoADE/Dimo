import type { IDockviewPanel } from 'dockview-core';
import type { DockviewApi } from 'dockview-react';
import { PANEL_IDS } from '@/stores/useLayoutStore';

export function isDockviewApiDisposed(
  api: DockviewApi | null | undefined
): boolean {
  if (!api) return true;
  const component = (api as unknown as { component?: { isDisposed?: boolean } })
    .component;
  return component?.isDisposed === true;
}

export function getLiveDockviewApi(
  api: DockviewApi | null | undefined
): DockviewApi | null {
  return api && !isDockviewApiDisposed(api) ? api : null;
}

/**
 * Returns true when the panel is already the active tab of its group and its
 * content DOM element is mounted inside that group. Calling Dockview's
 * `openPanel` / `panel.api.setActive()` in this state unconditionally runs
 * `removeChild` + `appendChild` inside `ContentContainer.renderPanel`, which
 * blurs any focused composer and resets `scrollTop` to 0 in Chromium.
 */
export function isPanelMountedInGroup(panel: IDockviewPanel): boolean {
  const contentEl = panel.view?.content?.element;
  const groupEl = panel.group?.element;
  return Boolean(
    panel.group?.activePanel === panel &&
      contentEl &&
      (groupEl ? groupEl.contains(contentEl) : contentEl.isConnected)
  );
}

/**
 * Activate a Dockview panel without detaching and reattaching its mounted DOM
 * when it is already the active tab of its group.
 */
export function activatePanelWithoutDetaching(
  panel: IDockviewPanel,
  api?: DockviewApi | null
): void {
  if (isPanelMountedInGroup(panel)) {
    const group = panel.group;
    if (!group) {
      return;
    }
    if (
      api &&
      typeof api.hasMaximizedGroup === 'function' &&
      api.hasMaximizedGroup() &&
      !group.api?.isMaximized?.()
    ) {
      api.exitMaximizedGroup?.();
    }
    if (!group.api?.isActive && api?.activeGroup !== group) {
      group.api?.setActive?.();
    }
    return;
  }
  panel.api.setActive();
}

/**
 * Dockview's `inactive: true` skips both panel activation and group
 * activation. With the default `onlyWhenVisible` renderer that leaves an
 * empty session column: the group is on screen, but no panel content is
 * mounted. Open the panel inside its group without making that group the
 * active group, so the editor keeps focus.
 */
export function revealSessionPanelWithoutStealingFocus(
  panel: IDockviewPanel
): void {
  const model = panel.group?.model;
  if (!model || model.isDisposed) {
    return;
  }

  const headerState = model.header as unknown as
    | { isDisposed?: boolean; size?: number }
    | undefined;
  if (headerState?.isDisposed) {
    return;
  }

  // Disposing a Dockview instance empties `tabsContainer` (`header.size === 0`)
  // while leaving `model.panels` populated; calling `openPanel` in that state
  // passes `index = model.panels.length` into `Tabs.addTab` and throws
  // `Error("invalid location")`.
  const tabCount = headerState?.size;
  const panelAlreadyRegistered = Array.isArray(model.panels)
    ? model.panels.includes(panel)
    : false;
  if (
    panelAlreadyRegistered &&
    typeof tabCount === 'number' &&
    tabCount < model.panels.length
  ) {
    return;
  }

  // Dockview's `openPanel` calls `contentContainer.renderPanel` even when the
  // panel is already active, which unconditionally runs `removeChild` +
  // `appendChild` on `panel.view.content.element`. In Chromium that blurs the
  // focused composer and silently resets `scrollTop` to 0 without firing a
  // scroll event. Skip when the panel is already active and mounted in its group.
  if (isPanelMountedInGroup(panel)) {
    return;
  }

  model.openPanel(panel, { skipSetGroupActive: true });
}

export function addSessionPanelWithoutStealingFocus(
  api: DockviewApi,
  rightGroup: { id: string }
): IDockviewPanel {
  const existing = api.getPanel(PANEL_IDS.AI_CHAT);
  const panel =
    existing ??
    api.addPanel({
      id: PANEL_IDS.AI_CHAT,
      component: PANEL_IDS.AI_CHAT,
      title: 'Sessions',
      position: {
        referenceGroup: rightGroup.id,
        direction: 'within',
      },
      inactive: true,
    });

  if (!isDockviewApiDisposed(api)) {
    revealSessionPanelWithoutStealingFocus(panel);
  }
  return panel;
}
