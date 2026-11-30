/** Page-block tab strip geometry. See docs/specs/page-block-tab-strip.md. */

export const TAB_STRIP_DEFAULT_WIDTH = 168;
export const TAB_STRIP_FLOOR_WIDTH = 36;
export const TAB_STRIP_CLOSE_INSET = 14;
export const TAB_STRIP_SETTLE_MS = 500;

export interface TabStripWidthOptions {
  defaultWidth?: number;
  floorWidth?: number;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

/**
 * Resting widths when the pointer is not in a close or drag session.
 * Every tab is `defaultWidth` when they fit. Otherwise the selected tab keeps
 * that width and the rest share what remains, down to `floorWidth`.
 */
export function steadyTabWidths(
  count: number,
  innerWidth: number,
  selectedIndex: number,
  options: TabStripWidthOptions = {}
): number[] {
  if (count <= 0) return [];
  const defaultWidth = options.defaultWidth ?? TAB_STRIP_DEFAULT_WIDTH;
  const floorWidth = options.floorWidth ?? TAB_STRIP_FLOOR_WIDTH;
  const width = Math.max(0, innerWidth);
  const selected = clamp(selectedIndex, 0, count - 1);

  if (count * defaultWidth <= width) {
    return Array.from({ length: count }, () => defaultWidth);
  }
  if (width < count * floorWidth) {
    return Array.from({ length: count }, () => floorWidth);
  }

  const others = count - 1;
  if (defaultWidth + others * floorWidth > width) {
    const selectedWidth = clamp(width - others * floorWidth, floorWidth, defaultWidth);
    return packTabWidths(
      Array.from({ length: count }, (_, index) =>
        index === selected ? selectedWidth : floorWidth
      ),
      width
    );
  }

  const share = others === 0 ? width : (width - defaultWidth) / others;
  const otherWidth = clamp(share, floorWidth, defaultWidth);
  return packTabWidths(
    Array.from({ length: count }, (_, index) =>
      index === selected ? defaultWidth : otherWidth
    ),
    width
  );
}

export interface CloseWidthOptions extends TabStripWidthOptions {
  /** Pointer x in the same coordinate system as a packed strip starting at 0. */
  mouseX?: number;
  closeInset?: number;
}

/**
 * Widths after one close while the pointer is still inside the strip.
 * A non-last tab hands its width to the following tab so that tab's close
 * control stays on the same x. The last tab grows the survivors toward the
 * pointer, never past the default width.
 */
export function widthsAfterClose(
  widths: readonly number[],
  closedIndex: number,
  options: CloseWidthOptions = {}
): number[] {
  if (closedIndex < 0 || closedIndex >= widths.length) {
    return [...widths];
  }
  const closedWidth = widths[closedIndex] ?? 0;
  const next = widths.filter((_, index) => index !== closedIndex);
  if (next.length === 0) return [];

  if (closedIndex < widths.length - 1) {
    next[closedIndex] = closedWidth;
    return next;
  }

  const defaultWidth = options.defaultWidth ?? TAB_STRIP_DEFAULT_WIDTH;
  const closeInset = options.closeInset ?? TAB_STRIP_CLOSE_INSET;
  if (options.mouseX === undefined) return next;

  const right = next.reduce((sum, width) => sum + width, 0);
  const desiredRight = options.mouseX + closeInset;
  const delta = desiredRight - right;
  if (delta <= 0) return next;

  const grow = delta / next.length;
  return next.map((width) => Math.min(defaultWidth, width + grow));
}

/**
 * Round to pixels and shave any overflow so the row never exceeds `budget`.
 * A 1px overrun makes Dockview treat the last tab as clipped and open the
 * overflow menu, which then steals width and the row flickers.
 */
export function packTabWidths(
  widths: readonly number[],
  budget: number
): number[] {
  const packed = widths.map((width) => Math.max(0, Math.round(width)));
  let extra = packed.reduce((sum, width) => sum + width, 0) - Math.floor(budget);
  if (extra <= 0) return packed;
  for (let pass = 0; extra > 0 && pass < packed.length * (extra + 1); pass += 1) {
    const index = packed.length - 1 - (pass % packed.length);
    if (packed[index] <= 1) continue;
    packed[index] -= 1;
    extra -= 1;
  }
  return packed;
}

export function dropGapWidth(
  sourceWidth: number,
  defaultWidth = TAB_STRIP_DEFAULT_WIDTH
): number {
  return Math.min(defaultWidth, Math.max(0, sourceWidth));
}

/** Index in the full tab list where a gap should open. `tabCount` includes every tab. */
export function dragInsertionIndex(
  tabIndex: number,
  pointerOnRightHalf: boolean,
  tabCount: number
): number {
  const index = pointerOnRightHalf ? tabIndex + 1 : tabIndex;
  return clamp(index, 0, Math.max(0, tabCount));
}
