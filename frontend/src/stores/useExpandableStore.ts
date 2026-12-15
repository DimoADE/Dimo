import { create } from 'zustand';
import { useShallow } from 'zustand/react/shallow';

type State = {
  expanded: Record<string, boolean>;
  /** Currently-open `process:${turnId}:${foldStart}` keys mapped to `turnId`. */
  openProcessKeys: Record<string, string>;
  revision: number;
  processRevision: number;
  setKey: (key: string, value: boolean) => void;
  setKeys: (keys: readonly string[], value: boolean) => void;
  toggleKey: (key: string, fallback?: boolean) => void;
  clear: () => void;
};

const PROCESS_KEY_PREFIX = 'process:';

function isProcessKey(key: string): boolean {
  return key.startsWith(PROCESS_KEY_PREFIX);
}

function processKeyTurnId(key: string): string | null {
  if (!key.startsWith(PROCESS_KEY_PREFIX)) return null;
  const lastColon = key.lastIndexOf(':');
  if (lastColon <= PROCESS_KEY_PREFIX.length) return null;
  return key.slice(PROCESS_KEY_PREFIX.length, lastColon);
}

function buildOpenProcessKeys(
  expanded: Record<string, boolean>
): Record<string, string> {
  const open: Record<string, string> = {};
  for (const key in expanded) {
    if (!expanded[key]) continue;
    const turnId = processKeyTurnId(key);
    if (turnId !== null) {
      open[key] = turnId;
    }
  }
  return open;
}

function updateOpenProcessKeys(
  previous: Record<string, string>,
  nextExpanded: Record<string, boolean>,
  updates: readonly (readonly [string, boolean])[],
  evictedAny: boolean
): Record<string, string> {
  if (evictedAny) {
    return buildOpenProcessKeys(nextExpanded);
  }
  let next: Record<string, string> | null = null;
  for (const [key, value] of updates) {
    const turnId = processKeyTurnId(key);
    if (turnId === null) continue;
    const currentlyOpen = key in (next ?? previous);
    if (value && !currentlyOpen) {
      if (!next) next = { ...previous };
      next[key] = turnId;
    } else if (!value && currentlyOpen) {
      if (!next) next = { ...previous };
      delete next[key];
    }
  }
  return next ?? previous;
}

const MAX_EXPANDABLE_KEYS = 2000;

function withBoundedExpandableEntries(
  current: Record<string, boolean>,
  updates: readonly (readonly [string, boolean])[]
): { expanded: Record<string, boolean>; evicted: boolean } {
  const next: Record<string, boolean> = { ...current };
  for (const [key, value] of updates) {
    if (key in next) {
      delete next[key];
    }
    next[key] = value;
  }
  const keys = Object.keys(next);
  let evicted = false;
  if (keys.length > MAX_EXPANDABLE_KEYS) {
    evicted = true;
    const overflow = keys.length - MAX_EXPANDABLE_KEYS;
    for (let i = 0; i < overflow; i += 1) {
      delete next[keys[i]];
    }
  }
  return { expanded: next, evicted };
}

const useExpandableStore = create<State>((set) => ({
  expanded: {},
  openProcessKeys: {},
  revision: 0,
  processRevision: 0,
  setKey: (key, value) =>
    set((s) => {
      if (s.expanded[key] === value) return s;
      const updates: readonly (readonly [string, boolean])[] = [[key, value]];
      const bounded = withBoundedExpandableEntries(s.expanded, updates);
      return {
        expanded: bounded.expanded,
        openProcessKeys: updateOpenProcessKeys(
          s.openProcessKeys,
          bounded.expanded,
          updates,
          bounded.evicted
        ),
        revision: s.revision + 1,
        processRevision: s.processRevision + (isProcessKey(key) ? 1 : 0),
      };
    }),
  setKeys: (keys, value) =>
    set((s) => {
      if (keys.every((key) => s.expanded[key] === value)) return s;
      const updates = keys.map((key) => [key, value] as const);
      const bounded = withBoundedExpandableEntries(s.expanded, updates);
      return {
        expanded: bounded.expanded,
        openProcessKeys: updateOpenProcessKeys(
          s.openProcessKeys,
          bounded.expanded,
          updates,
          bounded.evicted
        ),
        revision: s.revision + 1,
        processRevision: s.processRevision + (keys.some(isProcessKey) ? 1 : 0),
      };
    }),
  toggleKey: (key, fallback = false) =>
    set((s) => {
      const next = !(s.expanded[key] ?? fallback);
      const updates: readonly (readonly [string, boolean])[] = [[key, next]];
      const bounded = withBoundedExpandableEntries(s.expanded, updates);
      return {
        expanded: bounded.expanded,
        openProcessKeys: updateOpenProcessKeys(
          s.openProcessKeys,
          bounded.expanded,
          updates,
          bounded.evicted
        ),
        revision: s.revision + 1,
        processRevision: s.processRevision + (isProcessKey(key) ? 1 : 0),
      };
    }),
  clear: () =>
    set((s) => ({
      expanded: {},
      openProcessKeys: {},
      revision: s.revision + 1,
      processRevision: s.processRevision + 1,
    })),
}));

export function useExpandable(
  key: string,
  defaultValue = false
): [boolean, (next?: boolean) => void] {
  const expandedValue = useExpandableStore((s) => s.expanded[key]);
  const setKey = useExpandableStore((s) => s.setKey);
  const toggleKey = useExpandableStore((s) => s.toggleKey);

  const set = (next?: boolean) => {
    if (typeof next === 'boolean') setKey(key, next);
    else toggleKey(key, defaultValue);
  };

  return [expandedValue ?? defaultValue, set];
}

/** Preserve opened content when a group gains, loses, or splits its members. */
export function useExpandableGroup(
  keys: readonly string[]
): [boolean, (next?: boolean) => void] {
  const expanded = useExpandableStore((s) =>
    keys.some((key) => s.expanded[key] === true)
  );
  const setKeys = useExpandableStore((s) => s.setKeys);
  return [expanded, (next) => setKeys(keys, next ?? !expanded)];
}

export function useExpandableRevision(): number {
  return useExpandableStore((s) => s.revision);
}

export function useProcessExpandableRevision(): number {
  return useExpandableStore((s) => s.processRevision);
}

/**
 * Primitive signature of opened `process:${turnId}:*` keys belonging only to
 * the given turns, isolating sibling conversations on the infinite canvas from
 * each other's process-fold toggles.
 */
export function useScopedProcessExpandableSignature(
  turnIds: ReadonlySet<string>
): string {
  return useExpandableStore((s) => {
    if (turnIds.size === 0) return '';
    let signature = '';
    for (const key in s.openProcessKeys) {
      if (turnIds.has(s.openProcessKeys[key])) {
        signature += `${key}|`;
      }
    }
    return signature;
  });
}

export function getExpandableRevision(): number {
  return useExpandableStore.getState().revision;
}

export function isExpandableOpen(key: string, fallback = false): boolean {
  return useExpandableStore.getState().expanded[key] ?? fallback;
}

export function useExpandableItems(
  keys: readonly string[]
): [boolean[], (key: string, expanded: boolean) => void] {
  const expanded = useExpandableStore(
    useShallow((s) => keys.map((key) => s.expanded[key] ?? false))
  );
  const setKey = useExpandableStore((s) => s.setKey);
  return [expanded, setKey];
}

export function useExpandableSection<T extends string>(
  key: string,
  sections: readonly T[]
): [T | null, (section: T) => void] {
  const keys = sections.map((section) => `${key}:${section}`);
  const [expanded, setExpanded] = useExpandableItems(keys);
  const openSection = sections.find((_, index) => expanded[index]) ?? null;
  return [
    openSection,
    (section) => {
      sections.forEach((candidate, index) =>
        setExpanded(
          keys[index],
          candidate === section && openSection !== section
        )
      );
    },
  ];
}
