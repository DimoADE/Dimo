import { beforeEach, describe, expect, it, vi } from 'vitest';

const persistFrontendPreference = vi.hoisted(() => vi.fn());

vi.mock('@/lib/frontendPreferences', () => ({
  persistFrontendPreference,
}));

import { CARD_HEIGHT, CARD_WIDTH } from './canvasModel';
import {
  CANVAS_BUNDLE_KEY,
  CANVAS_WORKSPACE_UPDATED_EVENT,
  canvasDocumentStorageKey,
  createCanvasBoard,
  deleteCanvasBoard,
  flushCanvasDocumentPersist,
  getActiveCanvasEntry,
  getCanvasWorkspaceRevision,
  loadCanvasDocument,
  loadCanvasWorkspace,
  shouldAdoptLoadedCanvasWorkspace,
  renameCanvasBoard,
  saveCanvasDocument,
  saveCanvasWorkspace,
  saveMinimapVisible,
  selectCanvasBoard,
  type CanvasWorkspaceUpdatedDetail,
} from './canvasStorage';

describe('canvasStorage', () => {
  const projectId = 'project-1';

  beforeEach(() => {
    flushCanvasDocumentPersist();
    localStorage.clear();
    persistFrontendPreference.mockReset();
  });

  it('returns an empty document when nothing is stored', () => {
    expect(loadCanvasDocument(projectId)).toEqual({
      nodes: [],
      viewport: null,
      listCollapsed: false,
      minimapVisible: true,
      relativeChildren: true,
    });
  });

  it('keeps the minimap open until it is explicitly hidden', () => {
    expect(loadCanvasDocument(projectId).minimapVisible).toBe(true);
    saveMinimapVisible(false);
    expect(loadCanvasDocument(projectId).minimapVisible).toBe(false);
  });

  it('round-trips a document and drops malformed nodes', () => {
    saveCanvasDocument(projectId, {
      nodes: [
        {
          id: 'ok',
          kind: 'session',
          sessionId: 'ok',
          parentId: null,
          name: '',
          createdAt: 0,
          showAll: false,
          x: 12,
          y: 24,
          width: CARD_WIDTH,
          height: CARD_HEIGHT,
          expanded: false,
        },
      ],
      viewport: { x: 1, y: 2, zoom: 1.25 },
      listCollapsed: true,
      minimapVisible: true,
    });

    const raw = JSON.parse(
      localStorage.getItem(canvasDocumentStorageKey(projectId)) ?? '{}'
    ) as { nodes: unknown[] };
    raw.nodes.push({ sessionId: '', x: 0, y: 0 });
    localStorage.setItem(
      canvasDocumentStorageKey(projectId),
      JSON.stringify(raw)
    );

    const loaded = loadCanvasDocument(projectId);
    expect(loaded.nodes).toEqual([
      {
        id: 'ok',
        kind: 'session',
        sessionId: 'ok',
        parentId: null,
        name: '',
        createdAt: 0,
        showAll: false,
        collapsed: false,
        openedFromId: null,
        x: 12,
        y: 24,
        width: CARD_WIDTH,
        height: CARD_HEIGHT,
        expanded: false,
      },
    ]);
    expect(loaded.viewport).toEqual({ x: 1, y: 2, zoom: 1.25 });
    expect(loaded.listCollapsed).toBe(true);
    expect(loaded.minimapVisible).toBe(true);
  });

  it('writes the board into the durable preference bundle', () => {
    saveCanvasDocument(projectId, {
      nodes: [],
      viewport: { x: 4, y: 8, zoom: 1 },
      listCollapsed: false,
      minimapVisible: false,
    });
    expect(persistFrontendPreference).not.toHaveBeenCalled();
    flushCanvasDocumentPersist();

    expect(persistFrontendPreference).toHaveBeenCalledWith(
      CANVAS_BUNDLE_KEY,
      expect.objectContaining({
        [projectId]: expect.objectContaining({
          viewport: { x: 4, y: 8, zoom: 1 },
        }),
      })
    );
    const bundle = JSON.parse(
      localStorage.getItem(CANVAS_BUNDLE_KEY) ?? '{}'
    ) as Record<string, { viewport: unknown }>;
    expect(bundle[projectId]?.viewport).toEqual({ x: 4, y: 8, zoom: 1 });
  });

  it('prefers the per-project board over a stale preference bundle', () => {
    localStorage.setItem(
      CANVAS_BUNDLE_KEY,
      JSON.stringify({
        [projectId]: {
          nodes: [],
          viewport: { x: 0, y: 0, zoom: 1 },
        },
      })
    );
    localStorage.setItem(
      canvasDocumentStorageKey(projectId),
      JSON.stringify({
        nodes: [
          {
            id: 'live',
            kind: 'session',
            sessionId: 'live',
            parentId: null,
            name: '',
            createdAt: 0,
            showAll: false,
            x: 3,
            y: 4,
            width: CARD_WIDTH,
            height: CARD_HEIGHT,
            expanded: false,
          },
        ],
        viewport: { x: 3, y: 4, zoom: 1 },
      })
    );

    expect(loadCanvasDocument(projectId).nodes.map((node) => node.id)).toEqual([
      'live',
    ]);
  });

  it('rejects an empty reload that did not advance the revision', () => {
    expect(
      shouldAdoptLoadedCanvasWorkspace({
        currentNodeCount: 2,
        loadedNodeCount: 0,
        loadedRevision: 4,
        knownRevision: 4,
      })
    ).toBe(false);
    expect(
      shouldAdoptLoadedCanvasWorkspace({
        currentNodeCount: 2,
        loadedNodeCount: 0,
        loadedRevision: 5,
        knownRevision: 4,
      })
    ).toBe(true);
    expect(
      shouldAdoptLoadedCanvasWorkspace({
        currentNodeCount: 2,
        loadedNodeCount: 1,
        loadedRevision: 4,
        knownRevision: 4,
      })
    ).toBe(true);
  });

  it('restores a document from the preference bundle after the per-project key is gone', () => {
    saveCanvasDocument(projectId, {
      nodes: [
        {
          id: 'ok',
          kind: 'session',
          sessionId: 'ok',
          parentId: null,
          name: '',
          createdAt: 0,
          showAll: false,
          x: 12,
          y: 24,
          width: CARD_WIDTH,
          height: CARD_HEIGHT,
          expanded: false,
        },
      ],
      viewport: { x: 1, y: 2, zoom: 1 },
      listCollapsed: false,
      minimapVisible: false,
    });
    localStorage.removeItem(canvasDocumentStorageKey(projectId));

    expect(loadCanvasDocument(projectId).nodes).toHaveLength(1);
    expect(loadCanvasDocument(projectId).viewport).toEqual({
      x: 1,
      y: 2,
      zoom: 1,
    });
  });

  it('clamps a restored zoom into the board range', () => {
    localStorage.setItem(
      canvasDocumentStorageKey(projectId),
      JSON.stringify({
        nodes: [],
        viewport: { x: 0, y: 0, zoom: 9 },
      })
    );
    expect(loadCanvasDocument(projectId).viewport?.zoom).toBe(2);
  });

  it('flushes rapid board saves into a single preference write', () => {
    saveCanvasDocument(projectId, {
      nodes: [],
      viewport: { x: 1, y: 1, zoom: 1 },
      listCollapsed: false,
      minimapVisible: true,
    });
    saveCanvasDocument(projectId, {
      nodes: [],
      viewport: { x: 2, y: 2, zoom: 1 },
      listCollapsed: false,
      minimapVisible: true,
    });
    flushCanvasDocumentPersist();
    expect(persistFrontendPreference).toHaveBeenCalledTimes(1);
    expect(persistFrontendPreference).toHaveBeenCalledWith(
      CANVAS_BUNDLE_KEY,
      expect.objectContaining({
        [projectId]: expect.objectContaining({
          viewport: { x: 2, y: 2, zoom: 1 },
        }),
      })
    );
  });

  it('supports multiple named canvases with independent layout states', () => {
    saveCanvasDocument(projectId, {
      nodes: [
        {
          id: 'session-a',
          kind: 'session',
          sessionId: 'session-a',
          parentId: null,
          name: '',
          createdAt: 0,
          showAll: false,
          x: 40,
          y: 80,
          width: CARD_WIDTH,
          height: CARD_HEIGHT,
          expanded: false,
        },
      ],
      viewport: { x: 10, y: 20, zoom: 1 },
      listCollapsed: false,
      minimapVisible: true,
    });

    let ws = loadCanvasWorkspace(projectId);
    expect(ws.canvases).toHaveLength(1);
    const firstId = ws.activeCanvasId;

    ws = createCanvasBoard(ws, '架构规划');
    expect(ws.canvases).toHaveLength(2);
    const secondId = ws.activeCanvasId;
    expect(secondId).not.toBe(firstId);
    expect(getActiveCanvasEntry(ws).name).toBe('架构规划');
    expect(getActiveCanvasEntry(ws).document.nodes).toHaveLength(0);

    saveCanvasWorkspace(projectId, ws);
    saveCanvasDocument(projectId, {
      nodes: [
        {
          id: 'session-b',
          kind: 'session',
          sessionId: 'session-b',
          parentId: null,
          name: '',
          createdAt: 0,
          showAll: false,
          x: 300,
          y: 400,
          width: CARD_WIDTH,
          height: CARD_HEIGHT,
          expanded: false,
        },
      ],
      viewport: { x: -50, y: -100, zoom: 0.8 },
      listCollapsed: false,
      minimapVisible: true,
    });

    const reloaded = loadCanvasWorkspace(projectId);
    expect(reloaded.canvases).toHaveLength(2);
    expect(reloaded.activeCanvasId).toBe(secondId);
    expect(loadCanvasDocument(projectId).nodes[0]?.id).toBe('session-b');

    const switchedBack = selectCanvasBoard(reloaded, firstId);
    saveCanvasWorkspace(projectId, switchedBack);
    expect(loadCanvasDocument(projectId).nodes[0]?.id).toBe('session-a');
    expect(loadCanvasDocument(projectId).viewport).toEqual({
      x: 10,
      y: 20,
      zoom: 1,
    });

    const renamed = renameCanvasBoard(switchedBack, firstId, '日常开发');
    saveCanvasWorkspace(projectId, renamed);
    expect(loadCanvasWorkspace(projectId).canvases[0]?.name).toBe('日常开发');

    const afterDelete = deleteCanvasBoard(
      loadCanvasWorkspace(projectId),
      firstId
    );
    expect(afterDelete.canvases).toHaveLength(1);
    expect(afterDelete.activeCanvasId).toBe(secondId);
    // Cannot delete the last remaining canvas
    expect(deleteCanvasBoard(afterDelete, secondId).canvases).toHaveLength(1);
  });

  it('dispatches an in-window update event and increments revision on saveCanvasWorkspace', () => {
    const before = getCanvasWorkspaceRevision(projectId);
    const received: CanvasWorkspaceUpdatedDetail[] = [];
    const listener = (event: Event) => {
      received.push(
        (event as CustomEvent<CanvasWorkspaceUpdatedDetail>).detail
      );
    };
    window.addEventListener(CANVAS_WORKSPACE_UPDATED_EVENT, listener);
    try {
      const ws = loadCanvasWorkspace(projectId);
      const rev = saveCanvasWorkspace(projectId, ws, {
        sourceInstanceId: 'inst-1',
      });
      expect(rev).toBeGreaterThan(before);
      expect(getCanvasWorkspaceRevision(projectId)).toBe(rev);
      expect(received).toHaveLength(1);
      expect(received[0]).toMatchObject({
        projectId,
        sourceInstanceId: 'inst-1',
        revision: rev,
      });
    } finally {
      window.removeEventListener(CANVAS_WORKSPACE_UPDATED_EVENT, listener);
    }
  });

  it('reuses the cached bundle across repeated saveCanvasWorkspace calls without re-parsing localStorage', () => {
    const baseWs = loadCanvasWorkspace(projectId);
    localStorage.setItem(
      CANVAS_BUNDLE_KEY,
      JSON.stringify({
        'project-other': {
          nodes: [],
          viewport: { x: 5, y: 6, zoom: 1 },
        },
      })
    );
    const makeWorkspace = (x: number) => ({
      ...baseWs,
      canvases: baseWs.canvases.map((entry) => ({
        ...entry,
        document: {
          ...entry.document,
          viewport: { x, y: x * 2, zoom: 1 },
        },
      })),
    });

    const parseSpy = vi.spyOn(JSON, 'parse');
    try {
      // First save cold-reads and caches CANVAS_BUNDLE_KEY once.
      saveCanvasWorkspace(projectId, makeWorkspace(10));
      expect(parseSpy).toHaveBeenCalledTimes(1);

      parseSpy.mockClear();

      // Subsequent saves while idle write is pending reuse in-memory bundle without JSON.parse.
      saveCanvasWorkspace(projectId, makeWorkspace(20));
      saveCanvasWorkspace(projectId, makeWorkspace(30));
      expect(parseSpy).not.toHaveBeenCalled();

      // After flushing to localStorage, raw string matches cachedBundleRaw -> still no JSON.parse.
      flushCanvasDocumentPersist();
      saveCanvasWorkspace(projectId, makeWorkspace(40));
      expect(parseSpy).not.toHaveBeenCalled();
    } finally {
      parseSpy.mockRestore();
    }

    flushCanvasDocumentPersist();
    const written = JSON.parse(
      localStorage.getItem(CANVAS_BUNDLE_KEY) ?? '{}'
    ) as Record<string, { viewport?: { x: number; y: number; zoom: number } }>;
    expect(written['project-other']?.viewport).toEqual({ x: 5, y: 6, zoom: 1 });
    expect(written[projectId]?.viewport).toEqual({ x: 40, y: 80, zoom: 1 });
  });

  it('defers steady-state CANVAS_BUNDLE_KEY localStorage writes and flushes them synchronously on flushCanvasDocumentPersist', () => {
    const ws = loadCanvasWorkspace(projectId);
    const withViewport = (x: number, y: number, zoom: number) => ({
      ...ws,
      canvases: ws.canvases.map((entry) => ({
        ...entry,
        document: {
          ...entry.document,
          viewport: { x, y, zoom },
        },
      })),
    });

    // Initial save seeds CANVAS_BUNDLE_KEY so subsequent deferred writes have a non-null CAS base.
    saveCanvasWorkspace(projectId, withViewport(10, 20, 1));
    // Steady-state save updates per-project key synchronously and defers multi-project bundle write.
    saveCanvasWorkspace(projectId, withViewport(77, 88, 1.5));

    // Per-project key is persisted synchronously for immediate safety.
    const perProject = JSON.parse(
      localStorage.getItem(canvasDocumentStorageKey(projectId)) ?? '{}'
    ) as { viewport?: unknown };
    expect(perProject.viewport).toEqual({ x: 77, y: 88, zoom: 1.5 });

    // Multi-project bundle in localStorage still reflects the seeded snapshot until idle/flush.
    const beforeFlush = JSON.parse(
      localStorage.getItem(CANVAS_BUNDLE_KEY) ?? '{}'
    ) as Record<string, { viewport?: unknown }>;
    expect(beforeFlush[projectId]?.viewport).toEqual({ x: 10, y: 20, zoom: 1 });

    flushCanvasDocumentPersist();

    const bundle = JSON.parse(
      localStorage.getItem(CANVAS_BUNDLE_KEY) ?? '{}'
    ) as Record<string, { viewport?: unknown }>;
    expect(bundle[projectId]?.viewport).toEqual({ x: 77, y: 88, zoom: 1.5 });
    expect(persistFrontendPreference).toHaveBeenCalledTimes(1);
  });

  it('discards pending deferred bundle writes when localStorage is cleared externally', () => {
    saveCanvasDocument(projectId, {
      nodes: [],
      viewport: { x: 1, y: 2, zoom: 1 },
      listCollapsed: false,
      minimapVisible: true,
    });
    saveCanvasDocument(projectId, {
      nodes: [],
      viewport: { x: 50, y: 60, zoom: 1.2 },
      listCollapsed: false,
      minimapVisible: true,
    });

    localStorage.clear();
    expect(loadCanvasDocument(projectId).viewport).toBeNull();

    // Flushing after an external clear must not resurrect deleted storage.
    flushCanvasDocumentPersist();
    expect(localStorage.getItem(CANVAS_BUNDLE_KEY)).toBeNull();
  });

  it('invalidates the cached bundle when CANVAS_BUNDLE_KEY changes externally in localStorage', () => {
    saveCanvasDocument(projectId, {
      nodes: [],
      viewport: { x: 10, y: 20, zoom: 1 },
      listCollapsed: false,
      minimapVisible: true,
    });
    flushCanvasDocumentPersist();
    localStorage.removeItem(canvasDocumentStorageKey(projectId));

    expect(loadCanvasDocument(projectId).viewport).toEqual({
      x: 10,
      y: 20,
      zoom: 1,
    });

    // External update to CANVAS_BUNDLE_KEY (e.g. another tab or settings sync) must invalidate cache.
    localStorage.setItem(
      CANVAS_BUNDLE_KEY,
      JSON.stringify({
        [projectId]: {
          nodes: [],
          viewport: { x: 99, y: 120, zoom: 0.75 },
        },
      })
    );
    expect(loadCanvasDocument(projectId).viewport).toEqual({
      x: 99,
      y: 120,
      zoom: 0.75,
    });

    // Clearing the bundle key must also invalidate cache.
    localStorage.removeItem(CANVAS_BUNDLE_KEY);
    expect(loadCanvasDocument(projectId).viewport).toBeNull();
  });

  it('serializes multi-board v2 workspaces without duplicating the active board at the top level and reads legacy v1/v2 formats', () => {
    let ws = loadCanvasWorkspace(projectId);
    ws = createCanvasBoard(ws, '二号画布');
    ws = {
      ...ws,
      canvases: ws.canvases.map((entry) =>
        entry.id === ws.activeCanvasId
          ? {
              ...entry,
              document: {
                ...entry.document,
                nodes: [
                  {
                    id: 'n-active',
                    kind: 'session',
                    sessionId: 's-active',
                    parentId: null,
                    name: '',
                    createdAt: 0,
                    showAll: false,
                    x: 100,
                    y: 200,
                    width: CARD_WIDTH,
                    height: CARD_HEIGHT,
                    expanded: false,
                  },
                ],
                viewport: { x: 15, y: 25, zoom: 1.25 },
              },
            }
          : entry
      ),
    };

    saveCanvasWorkspace(projectId, ws);
    flushCanvasDocumentPersist();

    const stored = JSON.parse(
      localStorage.getItem(canvasDocumentStorageKey(projectId)) ?? '{}'
    ) as Record<string, unknown>;
    expect(stored.version).toBe(2);
    expect(stored.activeCanvasId).toBe(ws.activeCanvasId);
    expect(Array.isArray(stored.canvases)).toBe(true);
    // Active board fields must NOT be duplicated at the root of v2 payloads.
    expect(stored).not.toHaveProperty('nodes');
    expect(stored).not.toHaveProperty('viewport');
    expect(stored).not.toHaveProperty('links');
    expect(stored).not.toHaveProperty('listCollapsed');

    // Reloading the compact v2 payload restores the active board intact.
    const reloaded = loadCanvasWorkspace(projectId);
    expect(reloaded.activeCanvasId).toBe(ws.activeCanvasId);
    expect(getActiveCanvasEntry(reloaded).document.nodes[0]?.id).toBe(
      'n-active'
    );

    // Legacy v2 payloads that did duplicate top-level fields remain readable.
    localStorage.setItem(
      canvasDocumentStorageKey(projectId),
      JSON.stringify({
        nodes: [{ id: 'stale-top-level' }],
        viewport: { x: 999, y: 999, zoom: 1 },
        relativeChildren: true,
        version: 2,
        activeCanvasId: 'board-legacy',
        canvases: [
          {
            id: 'board-legacy',
            name: '旧格式',
            createdAt: 1,
            updatedAt: 2,
            document: {
              nodes: [
                {
                  id: 'n-legacy',
                  kind: 'session',
                  sessionId: 's-legacy',
                  parentId: null,
                  name: '',
                  createdAt: 0,
                  showAll: false,
                  x: 10,
                  y: 20,
                  width: CARD_WIDTH,
                  height: CARD_HEIGHT,
                  expanded: false,
                },
              ],
              viewport: { x: 5, y: 6, zoom: 0.9 },
              listCollapsed: false,
              minimapVisible: true,
              relativeChildren: true,
            },
          },
        ],
      })
    );
    const legacyV2 = loadCanvasWorkspace(projectId);
    expect(legacyV2.activeCanvasId).toBe('board-legacy');
    expect(getActiveCanvasEntry(legacyV2).document.nodes[0]?.id).toBe(
      'n-legacy'
    );
  });

  it('defers per-project localStorage writes via requestIdleCallback and flushes synchronously on flushCanvasDocumentPersist', () => {
    const idleCallbacks = new Map<number, IdleRequestCallback>();
    let nextIdleId = 1;
    const requestIdleMock = vi.fn((cb: IdleRequestCallback) => {
      const id = nextIdleId++;
      idleCallbacks.set(id, cb);
      return id;
    });
    const cancelIdleMock = vi.fn((id: number) => {
      idleCallbacks.delete(id);
    });

    vi.stubGlobal('requestIdleCallback', requestIdleMock);
    vi.stubGlobal('cancelIdleCallback', cancelIdleMock);
    try {
      const key = canvasDocumentStorageKey(projectId);
      const setItemSpy = vi.spyOn(localStorage, 'setItem');
      try {
        saveCanvasDocument(projectId, {
          nodes: [],
          viewport: { x: 11, y: 22, zoom: 1 },
          listCollapsed: false,
          minimapVisible: true,
        });
        saveCanvasDocument(projectId, {
          nodes: [],
          viewport: { x: 33, y: 44, zoom: 1.5 },
          listCollapsed: false,
          minimapVisible: true,
        });

        // Per-project key is NOT written synchronously while idle callback is pending.
        const perProjectCallsBefore = setItemSpy.mock.calls.filter(
          ([calledKey]) => calledKey === key
        );
        expect(perProjectCallsBefore).toHaveLength(0);
        expect(localStorage.getItem(key)).toBeNull();

        // In-memory reads still see the latest unsaved document immediately.
        expect(loadCanvasDocument(projectId).viewport).toEqual({
          x: 33,
          y: 44,
          zoom: 1.5,
        });

        // Flushing writes the coalesced per-project payload synchronously once.
        flushCanvasDocumentPersist();
        const perProjectCallsAfter = setItemSpy.mock.calls.filter(
          ([calledKey]) => calledKey === key
        );
        expect(perProjectCallsAfter).toHaveLength(1);
        const persisted = JSON.parse(localStorage.getItem(key) ?? '{}') as {
          viewport?: unknown;
        };
        expect(persisted.viewport).toEqual({ x: 33, y: 44, zoom: 1.5 });

        // Running the queued idle callback also persists coalesced updates.
        setItemSpy.mockClear();
        saveCanvasDocument(projectId, {
          nodes: [],
          viewport: { x: 55, y: 66, zoom: 1.1 },
          listCollapsed: false,
          minimapVisible: true,
        });
        expect(
          setItemSpy.mock.calls.filter(([calledKey]) => calledKey === key)
        ).toHaveLength(0);
        for (const cb of [...idleCallbacks.values()]) {
          cb({ didTimeout: false, timeRemaining: () => 50 });
        }
        expect(
          setItemSpy.mock.calls.filter(([calledKey]) => calledKey === key)
        ).toHaveLength(1);
        expect(
          (
            JSON.parse(localStorage.getItem(key) ?? '{}') as {
              viewport?: unknown;
            }
          ).viewport
        ).toEqual({ x: 55, y: 66, zoom: 1.1 });

        // External localStorage.clear() invalidates a newly queued idle write.
        saveCanvasDocument(projectId, {
          nodes: [],
          viewport: { x: 77, y: 88, zoom: 1.2 },
          listCollapsed: false,
          minimapVisible: true,
        });
        localStorage.clear();
        expect(loadCanvasDocument(projectId).viewport).toBeNull();
        flushCanvasDocumentPersist();
        expect(localStorage.getItem(key)).toBeNull();
      } finally {
        setItemSpy.mockRestore();
      }
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
