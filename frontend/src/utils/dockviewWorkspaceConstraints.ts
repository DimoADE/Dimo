import type { DockviewApi } from 'dockview-react';
import { GROUP_IDS, MIN_RIGHT_PANEL_WIDTH } from '@/stores/useLayoutStore';
import {
  isEditorGroup,
  isLeftGroup,
  isSessionGroup,
  listLeftDockGroups,
  listSessionGroups,
} from '@/utils/dockviewGroupPolicy';

export const MIN_LEFT_PANEL_WIDTH = 200;
export const MIN_LEFT_PANEL_HEIGHT = 120;
export const MIN_EDITOR_PANEL_WIDTH = 200;

/**
 * Dockview does not serialize group constraints. Re-apply them immediately
 * after every restore/normalization so a saved layout can never reopen with
 * an unusable A or C zone.
 */
export function applyWorkspaceZoneConstraints(
  api: DockviewApi,
  availableWidth = api.width
) {
  const effectiveWidth = availableWidth > 0 ? availableWidth : 1200;
  const sideWidthBudget = Math.max(0, effectiveWidth - 320);
  const minimumLeftWidth =
    effectiveWidth >= 640
      ? MIN_LEFT_PANEL_WIDTH
      : Math.max(160, Math.floor(effectiveWidth * 0.3));
  const minimumRightWidth = Math.min(
    MIN_RIGHT_PANEL_WIDTH,
    Math.max(240, Math.floor(sideWidthBudget * 0.5))
  );
  const leftGroups = new Set([
    ...listLeftDockGroups(api.groups),
    ...(api.getGroup(GROUP_IDS.LEFT) ? [api.getGroup(GROUP_IDS.LEFT)!] : []),
    ...api.groups.filter((group) => isLeftGroup(group)),
  ]);
  for (const leftGroup of leftGroups) {
    leftGroup.api.setConstraints({
      minimumWidth: minimumLeftWidth,
      minimumHeight: MIN_LEFT_PANEL_HEIGHT,
    });
  }

  const sessionGroups = new Set([
    ...listSessionGroups(api.groups),
    ...(api.getGroup(GROUP_IDS.RIGHT) ? [api.getGroup(GROUP_IDS.RIGHT)!] : []),
    ...api.groups.filter((group) => isSessionGroup(group)),
  ]);
  for (const sessionGroup of sessionGroups) {
    sessionGroup.api.setConstraints({
      minimumWidth: minimumRightWidth,
      minimumHeight: MIN_LEFT_PANEL_HEIGHT,
    });
  }

  const minimumEditorWidth =
    effectiveWidth >= 720
      ? MIN_EDITOR_PANEL_WIDTH
      : Math.max(160, Math.floor(effectiveWidth / 4));
  const minimumEditorHeight = Math.max(
    MIN_LEFT_PANEL_HEIGHT,
    Math.min(180, Math.floor((api.height > 0 ? api.height : 800) / 4))
  );
  for (const group of api.groups.filter(isEditorGroup)) {
    group.api.setConstraints({
      minimumWidth: minimumEditorWidth,
      minimumHeight: minimumEditorHeight,
    });
  }
}
