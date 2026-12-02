import type { DockviewApi } from 'dockview-core';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import {
  isEditorGroup,
  isSessionGroup,
  sessionPanelId,
} from '@/utils/dockviewGroupPolicy';
import { TAB_STRIP_DEFAULT_WIDTH } from '@/utils/tabStripGeometry';
import {
  clearExternalTabStripGap,
  showExternalTabStripGap,
  tabHeaderAtPoint,
} from '@/utils/tabStripController';

const EDGE_FRACTION = 0.3;
const GHOST_ATTR = 'data-dockview-tab-drag-ghost';

export type SessionTabDrop =
  | { kind: 'strip'; groupElement: HTMLElement; index: number }
  | { kind: 'within'; groupElement: HTMLElement }
  | {
      kind: 'split';
      groupElement: HTMLElement;
      direction: 'left' | 'right' | 'above' | 'below';
    };

export interface SessionTabDropRequest {
  sessionId: string;
  workspaceId: string;
  title: string;
  agentId?: string | null;
}

const dropApis = new WeakMap<HTMLElement, DockviewApi>();
let ghost: HTMLElement | null = null;

export function bindSessionTabDropApi(
  root: HTMLElement,
  api: DockviewApi
): () => void {
  dropApis.set(root, api);
  return () => {
    if (dropApis.get(root) === api) dropApis.delete(root);
  };
}

export function workspaceDropRoot(): HTMLElement | null {
  return document.querySelector<HTMLElement>('.workspace-stage-host');
}

function groupViewOf(element: Element | null): HTMLElement | null {
  const group = element?.closest('.dv-groupview');
  return group instanceof HTMLElement ? group : null;
}

function hitsAt(x: number, y: number): Element[] {
  if (typeof document.elementsFromPoint === 'function') {
    return document.elementsFromPoint(x, y);
  }
  const hit = document.elementFromPoint?.(x, y);
  return hit ? [hit] : [];
}

function workspaceHit(root: HTMLElement, x: number, y: number): Element | null {
  for (const hit of hitsAt(x, y)) {
    if (
      hit.closest(
        `[${GHOST_ATTR}="true"], .session-list-drag-overlay, .workspace-tab-drop-gap`
      )
    ) {
      continue;
    }
    if (root.contains(hit)) return hit;
  }
  return null;
}

function contentDirection(
  content: HTMLElement,
  x: number,
  y: number
): 'left' | 'right' | 'above' | 'below' | 'within' {
  const rect = content.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return 'within';
  const xRatio = (x - rect.left) / rect.width;
  const yRatio = (y - rect.top) / rect.height;
  if (yRatio < EDGE_FRACTION) return 'above';
  if (yRatio > 1 - EDGE_FRACTION) return 'below';
  if (xRatio < EDGE_FRACTION) return 'left';
  if (xRatio > 1 - EDGE_FRACTION) return 'right';
  return 'within';
}

/**
 * The same targets a tab drag uses: a gap in a tab strip, the middle of a
 * page block, or a page-block edge that splits it.
 */
export function readSessionTabDrop(
  x: number,
  y: number
): SessionTabDrop | null {
  const root = workspaceDropRoot();
  if (!root) return null;
  const header = tabHeaderAtPoint(root, x, y);
  if (header) {
    const preview = showExternalTabStripGap(
      root,
      x,
      y,
      TAB_STRIP_DEFAULT_WIDTH
    );
    const groupElement = groupViewOf(header);
    if (!preview || !groupElement) return null;
    return { kind: 'strip', groupElement, index: preview.index };
  }

  clearExternalTabStripGap();
  const hit = workspaceHit(root, x, y);
  const content = hit?.closest('.dv-content-container');
  if (!(content instanceof HTMLElement) || !root.contains(content)) return null;
  const groupElement = groupViewOf(content);
  if (!groupElement) return null;
  const direction = contentDirection(content, x, y);
  if (direction === 'within') return { kind: 'within', groupElement };
  return { kind: 'split', groupElement, direction };
}

export function clearSessionTabDropPreview(): void {
  clearExternalTabStripGap();
  ghost?.remove();
  ghost = null;
}

const GHOST_CURSOR_OFFSET_PX = 10;
const GHOST_VIEWPORT_MARGIN_PX = 8;
const SESSION_GHOST_HEIGHT_PX = 32;

export function moveSessionTabGhost(title: string, x: number, y: number): void {
  if (!ghost) {
    ghost = document.createElement('div');
    ghost.setAttribute(GHOST_ATTR, 'true');
    ghost.className = 'workspace-session-tab-ghost';
    const surface = document.createElement('div');
    surface.className = 'workspace-tab-surface';
    ghost.appendChild(surface);
    (document.querySelector('.legacy-design') ?? document.body).appendChild(
      ghost
    );
  }
  const surface = ghost.querySelector('.workspace-tab-surface');
  if (surface) surface.textContent = title;
  const width = ghost.offsetWidth || TAB_STRIP_DEFAULT_WIDTH;
  const height = ghost.offsetHeight || SESSION_GHOST_HEIGHT_PX;
  const rawLeft = Math.round(x + GHOST_CURSOR_OFFSET_PX);
  const rawTop = Math.round(y + GHOST_CURSOR_OFFSET_PX);
  const left =
    window.innerWidth > width + GHOST_VIEWPORT_MARGIN_PX * 2
      ? Math.min(
          Math.max(rawLeft, GHOST_VIEWPORT_MARGIN_PX),
          window.innerWidth - width - GHOST_VIEWPORT_MARGIN_PX
        )
      : rawLeft;
  const top =
    window.innerHeight > height + GHOST_VIEWPORT_MARGIN_PX * 2
      ? Math.min(
          Math.max(rawTop, GHOST_VIEWPORT_MARGIN_PX),
          window.innerHeight - height - GHOST_VIEWPORT_MARGIN_PX
        )
      : rawTop;
  ghost.style.left = `${Math.round(left)}px`;
  ghost.style.top = `${Math.round(top)}px`;
}

function splitPosition(
  direction: 'left' | 'right' | 'above' | 'below'
): 'left' | 'right' | 'top' | 'bottom' {
  if (direction === 'above') return 'top';
  if (direction === 'below') return 'bottom';
  return direction;
}

export function applySessionTabDrop(
  api: DockviewApi,
  drop: SessionTabDrop,
  request: SessionTabDropRequest
): boolean {
  const group = api.groups.find((item) => item.element === drop.groupElement);
  if (!group || (!isEditorGroup(group) && !isSessionGroup(group))) return false;
  const panelId = sessionPanelId(request.sessionId);
  const params = {
    sessionId: request.sessionId,
    workspaceId: request.workspaceId,
    title: request.title,
    agentId: request.agentId ?? null,
  };
  const existing = api.getPanel(panelId);
  if (existing) {
    if (drop.kind === 'split') {
      existing.api.moveTo({
        group,
        position: splitPosition(drop.direction),
      });
    } else {
      existing.api.moveTo({
        group,
        position: 'center',
        index: drop.kind === 'strip' ? drop.index : group.panels.length,
      });
    }
    existing.api.updateParameters(params);
    if (existing.title !== request.title) existing.api.setTitle(request.title);
    existing.api.setActive();
    return true;
  }

  const reference = group.panels[0];
  if (drop.kind === 'split' && !reference) return false;
  const panel = api.addPanel({
    id: panelId,
    component: PANEL_IDS.AI_CHAT,
    title: request.title,
    params,
    position:
      drop.kind === 'split'
        ? { referencePanel: reference, direction: drop.direction }
        : {
            referenceGroup: group,
            direction: 'within',
            index: drop.kind === 'strip' ? drop.index : undefined,
          },
  });
  panel.api.setActive();
  return true;
}

export function previewSessionTabDrag(
  title: string,
  x: number,
  y: number
): boolean {
  const drop = readSessionTabDrop(x, y);
  if (!drop) {
    clearSessionTabDropPreview();
    return false;
  }
  moveSessionTabGhost(title, x, y);
  return true;
}

export function dropSessionOnWorkspace(
  request: SessionTabDropRequest,
  point: { x: number; y: number }
): boolean {
  const root = workspaceDropRoot();
  const api = root ? dropApis.get(root) : undefined;
  const drop = readSessionTabDrop(point.x, point.y);
  clearSessionTabDropPreview();
  if (!api || !drop) return false;
  return applySessionTabDrop(api, drop, request);
}
