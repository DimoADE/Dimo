import { act, renderHook } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import type { BackendTransport, RemoteEvent } from '@/lib/transport';
import {
  STREAM_RECONNECT_EVENT_KIND,
  StreamOverflowError,
} from '@/lib/transport/webTransport';
import { mountBackendTransport } from '@/lib/transport/transportRegistry';
import { usePatchStream } from './useHostPatchStream';

describe('usePatchStream', () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it('resets isConnected and sets error when stream terminates unexpectedly, then retries cleanly', async () => {
    vi.useFakeTimers();
    let attempt = 0;
    let resolveSecondEvent:
      | ((value: IteratorResult<RemoteEvent>) => void)
      | undefined;

    const transport: BackendTransport = {
      environment: 'web',
      call: vi.fn(),
      subscribe: vi.fn(() => {
        attempt += 1;
        const currentAttempt = attempt;
        let step = 0;
        const iterator: AsyncIterator<RemoteEvent> = {
          next: async (): Promise<IteratorResult<RemoteEvent>> => {
            if (currentAttempt === 1) {
              step += 1;
              if (step === 1) {
                return {
                  done: false,
                  value: {
                    sequence: 1n,
                    kind: 'patch',
                    payload: 'Ready',
                  },
                };
              }
              return { done: true, value: undefined };
            }
            step += 1;
            if (step === 1) {
              return {
                done: false,
                value: {
                  sequence: 1n,
                  kind: 'patch',
                  payload: 'Ready',
                },
              };
            }
            return new Promise<IteratorResult<RemoteEvent>>((resolve) => {
              resolveSecondEvent = resolve;
            });
          },
          return: async (): Promise<IteratorResult<RemoteEvent>> => ({
            done: true,
            value: undefined,
          }),
        };
        return {
          [Symbol.asyncIterator]: () => iterator,
        };
      }),
    };

    const unmountTransport = mountBackendTransport(transport);
    try {
      const initialData = () => ({ items: {} as Record<string, unknown> });
      const { result, unmount } = renderHook(() =>
        usePatchStream({
          subscribeCommand: 'subscribe_diff_stream',
          eventChannel: 'diff-stream',
          initialData,
          enabled: true,
        })
      );

      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(result.current.isConnected).toBe(false);
      expect(result.current.error).toBe('Stream disconnected unexpectedly');

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_250);
        await Promise.resolve();
      });

      expect(attempt).toBe(2);
      expect(result.current.isConnected).toBe(true);
      expect(result.current.error).toBeNull();

      resolveSecondEvent?.({ done: true, value: undefined });
      unmount();
    } finally {
      unmountTransport();
    }
  });

  it('resets isConnected to false when subscription rejects', async () => {
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const transport: BackendTransport = {
      environment: 'web',
      call: vi.fn(),
      subscribe: vi.fn(() => {
        const iterator: AsyncIterator<RemoteEvent> = {
          next: async (): Promise<IteratorResult<RemoteEvent>> => {
            throw Object.assign(new Error('Subscription crashed'), {
              retryable: false,
            });
          },
          return: async (): Promise<IteratorResult<RemoteEvent>> => ({
            done: true,
            value: undefined,
          }),
        };
        return {
          [Symbol.asyncIterator]: () => iterator,
        };
      }),
    };

    const unmountTransport = mountBackendTransport(transport);
    try {
      const initialData = () => ({ items: {} as Record<string, unknown> });
      const { result, unmount } = renderHook(() =>
        usePatchStream({
          subscribeCommand: 'subscribe_diff_stream',
          eventChannel: 'diff-stream',
          initialData,
          enabled: true,
        })
      );

      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(result.current.isConnected).toBe(false);
      expect(result.current.error).toBe('Subscription crashed');
      expect(errorSpy).toHaveBeenCalled();

      unmount();
    } finally {
      unmountTransport();
    }
  });

  it('recovers when a snapshot-backed stream stalls without emitting Ready', async () => {
    vi.useFakeTimers();
    let attempt = 0;
    let closedStalledIterator = false;
    let resolveLiveTail:
      | ((value: IteratorResult<RemoteEvent>) => void)
      | undefined;

    const transport: BackendTransport = {
      environment: 'desktop',
      call: vi.fn(),
      subscribe: vi.fn(() => {
        attempt += 1;
        const currentAttempt = attempt;
        let step = 0;
        const iterator: AsyncIterator<RemoteEvent> = {
          next: async (): Promise<IteratorResult<RemoteEvent>> => {
            if (currentAttempt === 1) {
              return new Promise<IteratorResult<RemoteEvent>>(() => {});
            }
            step += 1;
            if (step === 1) {
              return {
                done: false,
                value: {
                  sequence: 1n,
                  kind: 'patch',
                  payload: {
                    JsonPatch: [
                      {
                        op: 'replace',
                        path: '/projects',
                        value: { p1: { id: 'p1', name: 'Demo' } },
                      },
                    ],
                  },
                },
              };
            }
            if (step === 2) {
              return {
                done: false,
                value: {
                  sequence: 2n,
                  kind: 'patch',
                  payload: 'Ready',
                },
              };
            }
            return new Promise<IteratorResult<RemoteEvent>>((resolve) => {
              resolveLiveTail = resolve;
            });
          },
          return: async (): Promise<IteratorResult<RemoteEvent>> => {
            if (currentAttempt === 1) {
              closedStalledIterator = true;
            }
            return { done: true, value: undefined };
          },
        };
        return {
          [Symbol.asyncIterator]: () => iterator,
        };
      }),
    };

    const unmountTransport = mountBackendTransport(transport);
    try {
      const initialData = () => ({ projects: {} as Record<string, unknown> });
      const { result, unmount } = renderHook(() =>
        usePatchStream({
          subscribeCommand: 'subscribe_projects_stream',
          eventChannel: 'projects-stream',
          initialData,
          enabled: true,
        })
      );

      await act(async () => {
        await Promise.resolve();
      });
      expect(attempt).toBe(1);
      expect(result.current.isInitialized).toBe(false);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(8_000);
        await Promise.resolve();
      });

      expect(closedStalledIterator).toBe(true);
      expect(result.current.error).toBe(
        'Timed out waiting for initial stream snapshot'
      );
      expect(result.current.isRetrying).toBe(true);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_250);
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(attempt).toBe(2);
      expect(result.current.isInitialized).toBe(true);
      expect(result.current.error).toBeNull();
      expect(result.current.data).toEqual({
        projects: { p1: { id: 'p1', name: 'Demo' } },
      });

      resolveLiveTail?.({ done: true, value: undefined });
      unmount();
    } finally {
      unmountTransport();
    }
  });

  it('does not tear down and resubscribe when callback prop identities change across renders', async () => {
    let subscribeCount = 0;
    let resolveNext: ((value: IteratorResult<RemoteEvent>) => void) | undefined;

    const transport: BackendTransport = {
      environment: 'web',
      call: vi.fn(),
      subscribe: vi.fn(() => {
        subscribeCount += 1;
        let sentReady = false;
        const iterator: AsyncIterator<RemoteEvent> = {
          next: async (): Promise<IteratorResult<RemoteEvent>> => {
            if (!sentReady) {
              sentReady = true;
              return {
                done: false,
                value: { sequence: 1n, kind: 'patch', payload: 'Ready' },
              };
            }
            return new Promise<IteratorResult<RemoteEvent>>((resolve) => {
              resolveNext = resolve;
            });
          },
          return: async (): Promise<IteratorResult<RemoteEvent>> => ({
            done: true,
            value: undefined,
          }),
        };
        return { [Symbol.asyncIterator]: () => iterator };
      }),
    };

    const unmountTransport = mountBackendTransport(transport);
    try {
      const { rerender, unmount } = renderHook(
        ({ version }: { version: number }) =>
          usePatchStream({
            subscribeCommand: 'subscribe_diff_stream',
            eventChannel: 'diff-stream',
            initialData: () => ({ items: { version } }),
            injectInitialEntry: () => undefined,
            deduplicatePatches: (patches) => patches,
            enabled: true,
          }),
        { initialProps: { version: 1 } }
      );

      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(subscribeCount).toBe(1);

      rerender({ version: 2 });
      rerender({ version: 3 });

      await act(async () => {
        await Promise.resolve();
      });
      expect(subscribeCount).toBe(1);

      resolveNext?.({ done: true, value: undefined });
      unmount();
    } finally {
      unmountTransport();
    }
  });

  it('applies randomized ±25% jitter to reconnect backoff delays', async () => {
    vi.useFakeTimers();
    vi.spyOn(Math, 'random').mockReturnValue(0);
    let attempt = 0;

    const transport: BackendTransport = {
      environment: 'web',
      call: vi.fn(),
      subscribe: vi.fn(() => {
        attempt += 1;
        const iterator: AsyncIterator<RemoteEvent> = {
          next: async (): Promise<IteratorResult<RemoteEvent>> => ({
            done: true,
            value: undefined,
          }),
          return: async (): Promise<IteratorResult<RemoteEvent>> => ({
            done: true,
            value: undefined,
          }),
        };
        return { [Symbol.asyncIterator]: () => iterator };
      }),
    };

    const unmountTransport = mountBackendTransport(transport);
    try {
      const { unmount } = renderHook(() =>
        usePatchStream({
          subscribeCommand: 'subscribe_diff_stream',
          eventChannel: 'diff-stream',
          initialData: () => ({ items: {} }),
          enabled: true,
        })
      );

      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(attempt).toBe(1);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(749);
      });
      expect(attempt).toBe(1);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1);
        await Promise.resolve();
      });
      expect(attempt).toBe(2);

      unmount();
    } finally {
      unmountTransport();
    }
  });

  it('performs a double-buffered reset on reconnect signal, dropping ghost rows without flashing empty', async () => {
    const waiters: Array<(value: IteratorResult<RemoteEvent>) => void> = [];
    const buffered: RemoteEvent[] = [];
    const emit = (event: RemoteEvent) => {
      const waiter = waiters.shift();
      if (waiter) {
        waiter({ done: false, value: event });
        return;
      }
      buffered.push(event);
    };

    const transport: BackendTransport = {
      environment: 'web',
      call: vi.fn(),
      subscribe: vi.fn(() => {
        const iterator: AsyncIterator<RemoteEvent> = {
          next: () => {
            const queued = buffered.shift();
            if (queued) {
              return Promise.resolve({ done: false, value: queued });
            }
            return new Promise<IteratorResult<RemoteEvent>>((resolve) => {
              waiters.push(resolve);
            });
          },
          return: async () => ({ done: true, value: undefined }),
        };
        return { [Symbol.asyncIterator]: () => iterator };
      }),
    };

    const unmountTransport = mountBackendTransport(transport);
    try {
      const observedDataSnapshots: Array<
        { projects: Record<string, { name: string }> } | undefined
      > = [];
      const { result, unmount } = renderHook(() => {
        const stream = usePatchStream({
          subscribeCommand: 'subscribe_projects_stream',
          eventChannel: 'projects-stream',
          initialData: () => ({
            projects: {} as Record<string, { name: string }>,
          }),
          enabled: true,
        });
        observedDataSnapshots.push(stream.data);
        return stream;
      });

      await act(async () => {
        await Promise.resolve();
      });

      // Initial snapshot has p1 and p2 (which will be deleted during disconnect).
      await act(async () => {
        emit({
          sequence: 1n,
          kind: 'patch',
          payload: {
            JsonPatch: [
              { op: 'add', path: '/projects/p1', value: { name: 'Keep' } },
              {
                op: 'add',
                path: '/projects/p2',
                value: { name: 'GhostToDelete' },
              },
            ],
          },
        });
        await Promise.resolve();
        await Promise.resolve();
        emit({ sequence: 2n, kind: 'patch', payload: 'Ready' });
        await Promise.resolve();
      });

      expect(result.current.data).toEqual({
        projects: {
          p1: { name: 'Keep' },
          p2: { name: 'GhostToDelete' },
        },
      });
      expect(result.current.isInitialized).toBe(true);

      // Reconnect signal arrives: UI MUST keep rendering previous data (no white flash!).
      await act(async () => {
        emit({
          sequence: 0n,
          kind: STREAM_RECONNECT_EVENT_KIND,
          payload: null,
        });
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(result.current.isInitialized).toBe(true);
      expect(result.current.data).toEqual({
        projects: {
          p1: { name: 'Keep' },
          p2: { name: 'GhostToDelete' },
        },
      });

      // Fresh post-reconnect snapshot contains ONLY p1 (updated) — p2 ghost MUST disappear atomically.
      await act(async () => {
        emit({
          sequence: 1n,
          kind: 'patch',
          payload: {
            JsonPatch: [
              {
                op: 'add',
                path: '/projects/p1',
                value: { name: 'KeepUpdated' },
              },
            ],
          },
        });
        await Promise.resolve();
        await Promise.resolve();
        emit({ sequence: 2n, kind: 'patch', payload: 'Ready' });
        await Promise.resolve();
      });

      expect(result.current.data).toEqual({
        projects: {
          p1: { name: 'KeepUpdated' },
        },
      });
      // Confirm no intermediate empty `{ projects: {} }` flash occurred after initialization.
      const initializedSnapshots = observedDataSnapshots.filter(
        (snap) => snap !== undefined
      );
      expect(
        initializedSnapshots.every(
          (snap) => Object.keys(snap!.projects).length > 0
        )
      ).toBe(true);

      unmount();
    } finally {
      unmountTransport();
    }
  });

  it('recovers from StreamOverflowError using double-buffered reset without ghost items or flash', async () => {
    vi.useFakeTimers();
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    let attempt = 0;
    let rejectFirstNext: ((err: unknown) => void) | undefined;
    let resolveSecondTail:
      | ((value: IteratorResult<RemoteEvent>) => void)
      | undefined;

    const transport: BackendTransport = {
      environment: 'web',
      call: vi.fn(),
      subscribe: vi.fn(() => {
        attempt += 1;
        const currentAttempt = attempt;
        let step = 0;
        const iterator: AsyncIterator<RemoteEvent> = {
          next: async (): Promise<IteratorResult<RemoteEvent>> => {
            step += 1;
            if (currentAttempt === 1) {
              if (step === 1) {
                return {
                  done: false,
                  value: {
                    sequence: 1n,
                    kind: 'patch',
                    payload: {
                      JsonPatch: [
                        {
                          op: 'add',
                          path: '/projects/old-ghost',
                          value: { name: 'Stale' },
                        },
                      ],
                    },
                  },
                };
              }
              if (step === 2) {
                return {
                  done: false,
                  value: { sequence: 2n, kind: 'patch', payload: 'Ready' },
                };
              }
              return new Promise<IteratorResult<RemoteEvent>>(
                (_resolve, reject) => {
                  rejectFirstNext = reject;
                }
              );
            }
            if (step === 1) {
              return {
                done: false,
                value: {
                  sequence: 1n,
                  kind: 'patch',
                  payload: {
                    JsonPatch: [
                      {
                        op: 'add',
                        path: '/projects/fresh',
                        value: { name: 'Fresh' },
                      },
                    ],
                  },
                },
              };
            }
            if (step === 2) {
              return {
                done: false,
                value: { sequence: 2n, kind: 'patch', payload: 'Ready' },
              };
            }
            return new Promise<IteratorResult<RemoteEvent>>((resolve) => {
              resolveSecondTail = resolve;
            });
          },
          return: async () => ({ done: true, value: undefined }),
        };
        return { [Symbol.asyncIterator]: () => iterator };
      }),
    };

    const unmountTransport = mountBackendTransport(transport);
    try {
      const { result, unmount } = renderHook(() =>
        usePatchStream({
          subscribeCommand: 'subscribe_projects_stream',
          eventChannel: 'projects-stream',
          initialData: () => ({
            projects: {} as Record<string, { name: string }>,
          }),
          enabled: true,
        })
      );

      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(result.current.data).toEqual({
        projects: { 'old-ghost': { name: 'Stale' } },
      });

      // Trigger overflow on first subscription.
      await act(async () => {
        rejectFirstNext?.(new StreamOverflowError());
        await Promise.resolve();
        await Promise.resolve();
      });

      // Previous data stays visible while retrying — no white flash.
      expect(result.current.data).toEqual({
        projects: { 'old-ghost': { name: 'Stale' } },
      });
      expect(result.current.isRetrying).toBe(true);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_500);
        await Promise.resolve();
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(attempt).toBe(2);
      expect(result.current.data).toEqual({
        projects: { fresh: { name: 'Fresh' } },
      });

      resolveSecondTail?.({ done: true, value: undefined });
      unmount();
    } finally {
      errorSpy.mockRestore();
      unmountTransport();
    }
  });

  it('deduplicates shared streams per transport and delivers initialized snapshot synchronously to late subscribers', async () => {
    let returned = false;
    let resolveTail: ((value: IteratorResult<RemoteEvent>) => void) | undefined;

    const subscribe = vi.fn(() => {
      let step = 0;
      const iterator: AsyncIterator<RemoteEvent> = {
        next: async (): Promise<IteratorResult<RemoteEvent>> => {
          step += 1;
          if (step === 1) {
            return {
              done: false,
              value: {
                sequence: 1n,
                kind: 'patch',
                payload: {
                  JsonPatch: [
                    {
                      op: 'replace',
                      path: '/workspaces',
                      value: { 'ws-1': { id: 'ws-1', name: 'Main' } },
                    },
                  ],
                },
              },
            };
          }
          if (step === 2) {
            return {
              done: false,
              value: {
                sequence: 2n,
                kind: 'patch',
                payload: 'Ready',
              },
            };
          }
          return new Promise<IteratorResult<RemoteEvent>>((resolve) => {
            resolveTail = resolve;
          });
        },
        return: async (): Promise<IteratorResult<RemoteEvent>> => {
          returned = true;
          resolveTail?.({ done: true, value: undefined });
          return { done: true, value: undefined };
        },
      };
      return {
        [Symbol.asyncIterator]: () => iterator,
      };
    });

    const transport: BackendTransport = {
      environment: 'web',
      call: vi.fn(),
      subscribe,
    };

    const unmountTransport = mountBackendTransport(transport);
    try {
      const args = { projectId: 'proj-1' };
      const initialData = () => ({
        workspaces: {} as Record<string, { id: string; name: string }>,
      });

      const first = renderHook(() =>
        usePatchStream({
          subscribeCommand: 'subscribe_project_workspaces_stream',
          subscribeArgs: args,
          eventChannel: 'project-workspaces-stream:proj-1',
          initialData,
          enabled: true,
          shared: true,
        })
      );

      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(subscribe).toHaveBeenCalledTimes(1);
      expect(first.result.current.isInitialized).toBe(true);
      expect(first.result.current.data).toEqual({
        workspaces: { 'ws-1': { id: 'ws-1', name: 'Main' } },
      });

      // Late subscriber (e.g. Infinite Canvas mounting after WorkspaceSessionListPanel)
      // must immediately see the initialized snapshot without opening a second stream.
      let firstRenderSnapshot:
        | ReturnType<
            typeof usePatchStream<{
              workspaces: Record<string, { id: string; name: string }>;
            }>
          >
        | undefined;
      const second = renderHook(() => {
        const state = usePatchStream({
          subscribeCommand: 'subscribe_project_workspaces_stream',
          subscribeArgs: { projectId: 'proj-1' },
          eventChannel: 'project-workspaces-stream:proj-1',
          initialData,
          enabled: true,
          shared: true,
        });
        if (!firstRenderSnapshot) {
          firstRenderSnapshot = state;
        }
        return state;
      });

      expect(subscribe).toHaveBeenCalledTimes(1);
      expect(firstRenderSnapshot?.isInitialized).toBe(true);
      expect(firstRenderSnapshot?.data).toEqual({
        workspaces: { 'ws-1': { id: 'ws-1', name: 'Main' } },
      });
      expect(second.result.current.isInitialized).toBe(true);

      // Unmounting the first subscriber keeps the shared stream alive for the second.
      first.unmount();
      expect(returned).toBe(false);

      // Unmounting the final subscriber cleanly cancels the stream.
      second.unmount();
      expect(returned).toBe(true);
    } finally {
      unmountTransport();
    }
  });

  it('caches last known project workspaces per transport across project switches', async () => {
    const { useProjectWorkspacesStream } = await import(
      './useProjectWorkspacesStream'
    );
    const subscribe = vi.fn((req: { args?: { projectId?: string } }) => {
      const projectId = req.args?.projectId ?? '';
      return {
        [Symbol.asyncIterator]: () => {
          let step = 0;
          return {
            next: () => {
              if (step === 0) {
                step = 1;
                if (projectId === 'proj-a') {
                  return Promise.resolve({
                    done: false,
                    value: {
                      kind: 'patch',
                      payload: {
                        JsonPatch: [
                          {
                            op: 'add',
                            path: '/workspaces/ws-a',
                            value: {
                              id: 'ws-a',
                              project_id: 'proj-a',
                              name: 'Alpha',
                              branch: 'main',
                              updated_at: '2026-12-20T00:00:00Z',
                              is_running: false,
                              is_errored: false,
                            },
                          },
                        ],
                      },
                    },
                  });
                }
                // Simulate a slow stream on project switch back to proj-a or proj-b
                return new Promise<IteratorResult<unknown>>(() => {});
              }
              return new Promise<IteratorResult<unknown>>(() => {});
            },
            return: () => Promise.resolve({ done: true, value: undefined }),
          };
        },
      };
    });

    const transport: BackendTransport = {
      environment: 'web',
      call: vi.fn(),
      subscribe: subscribe as unknown as BackendTransport['subscribe'],
    };
    const unmountTransport = mountBackendTransport(transport);
    try {
      const { result, rerender, unmount } = renderHook(
        ({ projectId }: { projectId: string }) =>
          useProjectWorkspacesStream(projectId),
        { initialProps: { projectId: 'proj-a' } }
      );

      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(result.current.workspaces.map((ws) => ws.id)).toEqual(['ws-a']);
      expect(result.current.isLoading).toBe(false);

      // Switch to proj-b (unsubscribes proj-a and starts a slow stream for proj-b).
      rerender({ projectId: 'proj-b' });
      expect(result.current.workspaces).toEqual([]);
      expect(result.current.isLoading).toBe(true);

      // Switch back to proj-a: cached workspaces are immediately available before the stream reconnects.
      subscribe.mockImplementationOnce(() => ({
        [Symbol.asyncIterator]: () => ({
          next: () => new Promise<IteratorResult<unknown>>(() => {}),
          return: () => Promise.resolve({ done: true, value: undefined }),
        }),
      }));
      rerender({ projectId: 'proj-a' });
      expect(result.current.workspaces.map((ws) => ws.id)).toEqual(['ws-a']);
      expect(result.current.isLoading).toBe(false);

      unmount();
    } finally {
      unmountTransport();
    }
  });

  it('never exposes isInitialized=true before initial JsonPatch data is applied on a shared scratch stream', async () => {
    const observedSnapshots: Array<{
      isInitialized: boolean;
      scratch: unknown;
    }> = [];
    let resolveTail: ((value: IteratorResult<RemoteEvent>) => void) | undefined;

    const transport: BackendTransport = {
      environment: 'web',
      call: vi.fn(),
      subscribe: vi.fn(() => {
        let step = 0;
        const iterator: AsyncIterator<RemoteEvent> = {
          next: async (): Promise<IteratorResult<RemoteEvent>> => {
            step += 1;
            if (step === 1) {
              return {
                done: false,
                value: {
                  sequence: 1n,
                  kind: 'patch',
                  payload: {
                    JsonPatch: [
                      {
                        op: 'replace',
                        path: '/scratch',
                        value: {
                          id: 'session-a',
                          payload: {
                            type: 'DRAFT_FOLLOW_UP',
                            data: { message: 'persisted draft' },
                          },
                        },
                      },
                    ],
                  },
                },
              };
            }
            return new Promise<IteratorResult<RemoteEvent>>((resolve) => {
              resolveTail = resolve;
            });
          },
          return: async (): Promise<IteratorResult<RemoteEvent>> => ({
            done: true,
            value: undefined,
          }),
        };
        return {
          [Symbol.asyncIterator]: () => iterator,
        };
      }),
    };

    const unmountTransport = mountBackendTransport(transport);
    try {
      const initialData = () => ({ scratch: null as unknown });
      const { result, unmount } = renderHook(() => {
        const state = usePatchStream({
          subscribeCommand: 'subscribe_scratch_stream',
          subscribeArgs: {
            scratchId: 'session-a',
            scratchType: 'DRAFT_FOLLOW_UP',
          },
          eventChannel: 'scratch-stream:session-a',
          initialData,
          enabled: true,
          shared: true,
        });
        observedSnapshots.push({
          isInitialized: state.isInitialized,
          scratch: state.data?.scratch ?? null,
        });
        return state;
      });

      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(result.current.isInitialized).toBe(true);
      expect(result.current.data?.scratch).toMatchObject({
        id: 'session-a',
      });
      // Every render that saw isInitialized=true must already carry the patched scratch.
      const initializedWithoutScratch = observedSnapshots.filter(
        (snap) => snap.isInitialized && snap.scratch == null
      );
      expect(initializedWithoutScratch).toEqual([]);

      resolveTail?.({ done: true, value: undefined });
      unmount();
    } finally {
      unmountTransport();
    }
  });
});
