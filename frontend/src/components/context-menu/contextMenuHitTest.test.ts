import { describe, expect, it } from 'vitest';
import {
  clampContextMenuPosition,
  getContextMenuSelectedText,
  isEditableContextMenuTarget,
  isForbiddenContextMenuTarget,
  placeContextSubmenu,
} from './contextMenuHitTest';

function el(html: string): HTMLElement {
  document.body.innerHTML = html;
  return document.body.firstElementChild as HTMLElement;
}

describe('context menu hit test', () => {
  it('treats terminal zones as forbidden', () => {
    const terminal = el(
      '<div data-context-menu-zone="forbidden"><span>x</span></div>'
    );
    expect(isForbiddenContextMenuTarget(terminal.querySelector('span'))).toBe(
      true
    );
    expect(isEditableContextMenuTarget(terminal.querySelector('span'))).toBe(
      false
    );
  });

  it('detects inputs and contenteditable, but not monaco wrappers', () => {
    const input = el('<input />');
    expect(isEditableContextMenuTarget(input)).toBe(true);

    const editor = el(
      '<div data-context-menu-editable="ignore"><textarea></textarea></div>'
    );
    expect(isEditableContextMenuTarget(editor.querySelector('textarea'))).toBe(
      false
    );
  });

  it('reads input selection and window selection', () => {
    const input = el('<input value="hello" />') as HTMLInputElement;
    input.setSelectionRange(1, 4);
    expect(getContextMenuSelectedText(input)).toBe('ell');
  });

  it('keeps the menu inside the viewport', () => {
    expect(
      clampContextMenuPosition({
        x: 780,
        y: 580,
        menuWidth: 220,
        menuHeight: 160,
        viewportWidth: 800,
        viewportHeight: 600,
      })
    ).toEqual({ x: 572, y: 432 });
  });
});

describe('placeContextSubmenu', () => {
  const viewport = { viewportWidth: 800, viewportHeight: 600 };

  it('opens on the right when the submenu fits', () => {
    expect(
      placeContextSubmenu({
        trigger: { left: 80, right: 240, top: 120 },
        submenuWidth: 176,
        submenuHeight: 96,
        ...viewport,
      })
    ).toEqual({ side: 'right', offsetY: 0 });
  });

  it('opens on the left when the right side overflows', () => {
    expect(
      placeContextSubmenu({
        trigger: { left: 620, right: 780, top: 80 },
        submenuWidth: 176,
        submenuHeight: 96,
        ...viewport,
      })
    ).toEqual({ side: 'left', offsetY: 0 });
  });

  it('prefers the side with more room when both overflow', () => {
    expect(
      placeContextSubmenu({
        trigger: { left: 200, right: 760, top: 80 },
        submenuWidth: 176,
        submenuHeight: 96,
        ...viewport,
      })
    ).toEqual({ side: 'left', offsetY: 0 });
  });

  it('shifts the submenu up when it would overflow the bottom', () => {
    expect(
      placeContextSubmenu({
        trigger: { left: 80, right: 240, top: 540 },
        submenuWidth: 176,
        submenuHeight: 96,
        ...viewport,
      })
    ).toEqual({ side: 'right', offsetY: -44 });
  });

  it('pins the submenu to the top margin when it is taller than the viewport', () => {
    expect(
      placeContextSubmenu({
        trigger: { left: 80, right: 240, top: 200 },
        submenuWidth: 176,
        submenuHeight: 640,
        ...viewport,
      })
    ).toEqual({ side: 'right', offsetY: -192 });
  });
});
