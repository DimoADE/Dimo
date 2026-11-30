import { describe, expect, it } from 'vitest';
import {
  dragInsertionIndex,
  dropGapWidth,
  steadyTabWidths,
  widthsAfterClose,
} from './tabStripGeometry';

describe('steadyTabWidths', () => {
  it('gives every tab the default width when the strip can hold them', () => {
    expect(steadyTabWidths(3, 600)).toEqual([168, 168, 168]);
  });

  it('shares one width across every tab when the strip is crowded', () => {
    expect(steadyTabWidths(5, 600)).toEqual([120, 120, 120, 120, 120]);
  });

  it('stops at the floor when the strip is narrower than every tab at the floor', () => {
    expect(steadyTabWidths(4, 100)).toEqual([36, 36, 36, 36]);
  });

  it('does not round a 451px row of 3 tabs past the strip', () => {
    const widths = steadyTabWidths(3, 451);
    expect(widths).toEqual([150, 150, 150]);
    expect(widths.reduce((sum, width) => sum + width, 0)).toBeLessThanOrEqual(
      451
    );
  });
});

describe('widthsAfterClose', () => {
  it('gives the following tab the closed width so its close control stays put', () => {
    expect(widthsAfterClose([108, 108, 168, 108, 108], 1)).toEqual([
      108, 108, 108, 108,
    ]);
  });

  it('grows the remaining tabs until the new last close control reaches the pointer', () => {
    expect(
      widthsAfterClose([100, 100, 100, 100, 100, 100], 5, { mouseX: 586 })
    ).toEqual([120, 120, 120, 120, 120]);
  });

  it('does not grow a tab past the default width', () => {
    expect(widthsAfterClose([150, 150, 150, 150], 3, { mouseX: 586 })).toEqual([
      168, 168, 168,
    ]);
  });
});

describe('drag gap', () => {
  it('opens a gap no wider than the default tab', () => {
    expect(dropGapWidth(200)).toBe(168);
    expect(dropGapWidth(108)).toBe(108);
  });

  it('places the gap before a tab on its left half and after it on its right half', () => {
    expect(dragInsertionIndex(2, false, 5)).toBe(2);
    expect(dragInsertionIndex(2, true, 5)).toBe(3);
    expect(dragInsertionIndex(4, true, 5)).toBe(5);
  });
});
