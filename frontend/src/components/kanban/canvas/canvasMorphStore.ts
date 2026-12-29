import { useCallback, useSyncExternalStore } from 'react';

export interface CanvasMorphRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export type CanvasNodeMorph =
  | {
      kind: 'expand';
      token: number;
      dx: number;
      dy: number;
      sx: number;
      sy: number;
    }
  | {
      kind: 'collapse-land';
      token: number;
    };

export interface CanvasCollapseGhost {
  id: string;
  token: number;
  from: CanvasMorphRect;
  to: CanvasMorphRect;
  slotHue: string | null;
}

export interface CanvasMorphStore {
  getNodeMorph: (instanceId: string) => CanvasNodeMorph | null;
  subscribeNode: (instanceId: string, listener: () => void) => () => void;
  getGhosts: () => readonly CanvasCollapseGhost[];
  subscribeGhosts: (listener: () => void) => () => void;
  recordExpand: (
    targetInstanceId: string,
    from: CanvasMorphRect,
    to: CanvasMorphRect
  ) => void;
  recordCollapse: (options: {
    ghostId: string;
    targetInstanceId?: string | null;
    from: CanvasMorphRect;
    to: CanvasMorphRect;
    slotHue?: string | null;
  }) => void;
  clear: () => void;
}

const EXPAND_MORPH_DURATION_MS = 240;
const COLLAPSE_MORPH_DURATION_MS = 220;
const EMPTY_GHOSTS: readonly CanvasCollapseGhost[] = [];

function prefersReducedMotion(): boolean {
  if (
    typeof window === 'undefined' ||
    typeof window.matchMedia !== 'function'
  ) {
    return false;
  }
  return Boolean(
    window.matchMedia('(prefers-reduced-motion: reduce)')?.matches
  );
}

function clampScale(
  numerator: number,
  denominator: number,
  min: number
): number {
  if (!(denominator > 0) || !(numerator > 0)) return 1;
  return Math.max(min, Math.min(1, numerator / denominator));
}

export function createCanvasMorphStore(): CanvasMorphStore {
  const nodeMorphs = new Map<string, CanvasNodeMorph>();
  const nodeTimers = new Map<string, number>();
  const nodeListeners = new Map<string, Set<() => void>>();

  let ghosts: CanvasCollapseGhost[] = [];
  const ghostTimers = new Map<number, number>();
  const ghostListeners = new Set<() => void>();

  let nextToken = 1;

  const notifyNode = (instanceId: string) => {
    const listeners = nodeListeners.get(instanceId);
    if (!listeners) return;
    for (const listener of listeners) {
      listener();
    }
  };

  const notifyGhosts = () => {
    for (const listener of ghostListeners) {
      listener();
    }
  };

  const setNodeMorph = (
    instanceId: string,
    morph: CanvasNodeMorph,
    durationMs: number
  ) => {
    const prevTimer = nodeTimers.get(instanceId);
    if (prevTimer !== undefined && typeof window !== 'undefined') {
      window.clearTimeout(prevTimer);
    }
    nodeMorphs.set(instanceId, morph);
    notifyNode(instanceId);

    if (typeof window !== 'undefined') {
      const timer = window.setTimeout(() => {
        if (nodeMorphs.get(instanceId)?.token !== morph.token) return;
        nodeMorphs.delete(instanceId);
        nodeTimers.delete(instanceId);
        notifyNode(instanceId);
      }, durationMs);
      nodeTimers.set(instanceId, timer);
    }
  };

  return {
    getNodeMorph(instanceId) {
      return nodeMorphs.get(instanceId) ?? null;
    },

    subscribeNode(instanceId, listener) {
      let set = nodeListeners.get(instanceId);
      if (!set) {
        set = new Set();
        nodeListeners.set(instanceId, set);
      }
      set.add(listener);
      return () => {
        set.delete(listener);
        if (set.size === 0) {
          nodeListeners.delete(instanceId);
        }
      };
    },

    getGhosts() {
      return ghosts.length === 0 ? EMPTY_GHOSTS : ghosts;
    },

    subscribeGhosts(listener) {
      ghostListeners.add(listener);
      return () => {
        ghostListeners.delete(listener);
      };
    },

    recordExpand(targetInstanceId, from, to) {
      if (prefersReducedMotion()) return;
      const token = nextToken;
      nextToken += 1;
      setNodeMorph(
        targetInstanceId,
        {
          kind: 'expand',
          token,
          dx: from.x - to.x,
          dy: from.y - to.y,
          sx: clampScale(from.width, to.width, 0.16),
          sy: clampScale(from.height, to.height, 0.1),
        },
        EXPAND_MORPH_DURATION_MS
      );
    },

    recordCollapse({ ghostId, targetInstanceId, from, to, slotHue = null }) {
      if (prefersReducedMotion()) return;
      const token = nextToken;
      nextToken += 1;

      const ghost: CanvasCollapseGhost = {
        id: ghostId,
        token,
        from,
        to,
        slotHue,
      };
      ghosts = [...ghosts, ghost];
      notifyGhosts();

      if (typeof window !== 'undefined') {
        const timer = window.setTimeout(() => {
          ghostTimers.delete(token);
          const filtered = ghosts.filter((item) => item.token !== token);
          if (filtered.length !== ghosts.length) {
            ghosts = filtered;
            notifyGhosts();
          }
        }, COLLAPSE_MORPH_DURATION_MS);
        ghostTimers.set(token, timer);
      }

      if (targetInstanceId) {
        setNodeMorph(
          targetInstanceId,
          { kind: 'collapse-land', token },
          COLLAPSE_MORPH_DURATION_MS
        );
      }
    },

    clear() {
      if (typeof window !== 'undefined') {
        for (const timer of nodeTimers.values()) {
          window.clearTimeout(timer);
        }
        for (const timer of ghostTimers.values()) {
          window.clearTimeout(timer);
        }
      }
      nodeTimers.clear();
      ghostTimers.clear();
      const clearedIds = [...nodeMorphs.keys()];
      nodeMorphs.clear();
      for (const id of clearedIds) {
        notifyNode(id);
      }
      if (ghosts.length > 0) {
        ghosts = [];
        notifyGhosts();
      }
    },
  };
}

const NOOP_MORPH_SUBSCRIBE = () => () => {};

export function useCanvasNodeMorph(
  morphStore: CanvasMorphStore | undefined,
  instanceId: string
): CanvasNodeMorph | null {
  const subscribe = useCallback(
    (onChange: () => void) =>
      morphStore
        ? morphStore.subscribeNode(instanceId, onChange)
        : NOOP_MORPH_SUBSCRIBE(),
    [instanceId, morphStore]
  );
  const getSnapshot = useCallback(
    () => morphStore?.getNodeMorph(instanceId) ?? null,
    [instanceId, morphStore]
  );
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
