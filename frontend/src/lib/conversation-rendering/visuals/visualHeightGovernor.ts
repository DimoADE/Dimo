export const VISUAL_MIN_HEIGHT_PX = 80;
export const VISUAL_DEFAULT_HEIGHT_PX = 240;
export const VISUAL_MAX_HEIGHT_PX = 2000;

const RATE_WINDOW_MS = 1000;
const MAX_UPDATES_PER_WINDOW = 20;
const RUNAWAY_STREAK_LIMIT = 4;
const RUNAWAY_STEP_TOLERANCE_PX = 12;
const RUNAWAY_WINDOW_MS = 1500;
const HEIGHT_CACHE_MAX_ENTRIES = 128;

export function clampVisualHeight(height: number): number {
  if (!Number.isFinite(height)) return VISUAL_DEFAULT_HEIGHT_PX;
  return Math.min(
    VISUAL_MAX_HEIGHT_PX,
    Math.max(VISUAL_MIN_HEIGHT_PX, Math.ceil(height))
  );
}

/**
 * Governs height updates reported by a sandboxed visual iframe:
 * - Clamps to `[VISUAL_MIN_HEIGHT_PX, VISUAL_MAX_HEIGHT_PX]`.
 * - Rate-limits updates to prevent postMessage floods.
 * - Detects runaway equal-step growth feedback loops (e.g. `min-height: 100vh`)
 *   and freezes upward growth at the last safe height while still allowing
 *   legitimate shrinkage.
 */
export class VisualHeightGovernor {
  private currentHeight: number;
  private timestamps: number[] = [];
  private growthStreak = 0;
  private lastDelta = 0;
  private lastGrowthAt = 0;
  private frozenAtHeight: number | null = null;

  constructor(initialHeight: number = VISUAL_DEFAULT_HEIGHT_PX) {
    this.currentHeight = clampVisualHeight(initialHeight);
  }

  get height(): number {
    return this.currentHeight;
  }

  get isFrozen(): boolean {
    return this.frozenAtHeight !== null;
  }

  reset(initialHeight: number = VISUAL_DEFAULT_HEIGHT_PX): void {
    this.currentHeight = clampVisualHeight(initialHeight);
    this.timestamps = [];
    this.growthStreak = 0;
    this.lastDelta = 0;
    this.lastGrowthAt = 0;
    this.frozenAtHeight = null;
  }

  accept(rawHeight: number, now: number = Date.now()): number | null {
    if (!Number.isFinite(rawHeight) || rawHeight <= 0) {
      return null;
    }

    const next = clampVisualHeight(rawHeight);
    if (next === this.currentHeight) {
      return null;
    }

    // Sliding window rate limit.
    const cutoff = now - RATE_WINDOW_MS;
    while (this.timestamps.length > 0 && this.timestamps[0] < cutoff) {
      this.timestamps.shift();
    }
    if (this.timestamps.length >= MAX_UPDATES_PER_WINDOW) {
      return null;
    }
    this.timestamps.push(now);

    // If growth has been frozen due to a detected feedback loop, block any
    // upward growth above the frozen ceiling, but allow legitimate shrinking.
    if (this.frozenAtHeight !== null) {
      if (next > this.frozenAtHeight) {
        return null;
      }
      this.currentHeight = next;
      return next;
    }

    const delta = next - this.currentHeight;
    if (delta > 0) {
      const withinWindow =
        this.lastGrowthAt > 0 && now - this.lastGrowthAt <= RUNAWAY_WINDOW_MS;
      const similarStep =
        this.lastDelta > 0 &&
        Math.abs(delta - this.lastDelta) <= RUNAWAY_STEP_TOLERANCE_PX;

      if (withinWindow && similarStep) {
        this.growthStreak += 1;
      } else {
        this.growthStreak = 1;
      }
      this.lastDelta = delta;
      this.lastGrowthAt = now;

      if (this.growthStreak >= RUNAWAY_STREAK_LIMIT) {
        this.frozenAtHeight = this.currentHeight;
        return null;
      }
    } else {
      this.growthStreak = 0;
      this.lastDelta = 0;
    }

    this.currentHeight = next;
    return next;
  }
}

/**
 * Bounded LRU cache remembering last measured visual heights across remounts
 * and conversation switches so inline visuals avoid vertical layout jump.
 */
class VisualHeightCache {
  private readonly map = new Map<string, number>();

  get(key: string): number | undefined {
    const value = this.map.get(key);
    if (value === undefined) return undefined;
    // Refresh recency
    this.map.delete(key);
    this.map.set(key, value);
    return value;
  }

  set(key: string, height: number): void {
    const clamped = clampVisualHeight(height);
    if (this.map.has(key)) {
      this.map.delete(key);
    } else if (this.map.size >= HEIGHT_CACHE_MAX_ENTRIES) {
      const oldestKey = this.map.keys().next().value;
      if (oldestKey !== undefined) {
        this.map.delete(oldestKey);
      }
    }
    this.map.set(key, clamped);
  }

  clear(): void {
    this.map.clear();
  }
}

export const visualHeightCache = new VisualHeightCache();
