import { create } from 'zustand';
import {
  createPluginControlApi,
  type PendingPluginConfirm,
} from '@/lib/api/plugins';
import type { BackendTransport } from '@/lib/transport';

interface PluginConfirmState {
  pendingById: Record<string, PendingPluginConfirm>;
  resolvingById: Record<string, boolean>;
  surfaceCounts: Record<string, number>;
  upsertPending: (request: PendingPluginConfirm) => void;
  setPendingList: (requests: PendingPluginConfirm[]) => void;
  removePending: (requestId: string) => void;
  setResolving: (requestId: string, resolving: boolean) => void;
  registerConversationSurface: (conversationId: string) => () => void;
  hasMountedSurface: (conversationId: string | null | undefined) => boolean;
  resolveConfirm: (
    transport: BackendTransport,
    requestId: string,
    approved: boolean,
    choice?: string | null
  ) => Promise<boolean>;
}

export const usePluginConfirmStore = create<PluginConfirmState>((set, get) => ({
  pendingById: {},
  resolvingById: {},
  surfaceCounts: {},

  upsertPending: (request) =>
    set((state) => ({
      pendingById: {
        ...state.pendingById,
        [request.requestId]: request,
      },
    })),

  setPendingList: (requests) =>
    set(() => {
      const next: Record<string, PendingPluginConfirm> = {};
      for (const req of requests) {
        if (req?.requestId) {
          next[req.requestId] = req;
        }
      }
      return { pendingById: next };
    }),

  removePending: (requestId) =>
    set((state) => {
      if (
        !(requestId in state.pendingById) &&
        !(requestId in state.resolvingById)
      ) {
        return state;
      }
      const nextPending = { ...state.pendingById };
      const nextResolving = { ...state.resolvingById };
      delete nextPending[requestId];
      delete nextResolving[requestId];
      return {
        pendingById: nextPending,
        resolvingById: nextResolving,
      };
    }),

  setResolving: (requestId, resolving) =>
    set((state) => {
      const next = { ...state.resolvingById };
      if (resolving) {
        next[requestId] = true;
      } else {
        delete next[requestId];
      }
      return { resolvingById: next };
    }),

  registerConversationSurface: (conversationId) => {
    const trimmed = conversationId.trim();
    if (!trimmed) return () => undefined;
    set((state) => ({
      surfaceCounts: {
        ...state.surfaceCounts,
        [trimmed]: (state.surfaceCounts[trimmed] ?? 0) + 1,
      },
    }));
    let disposed = false;
    return () => {
      if (disposed) return;
      disposed = true;
      set((state) => {
        const current = state.surfaceCounts[trimmed] ?? 0;
        const next = { ...state.surfaceCounts };
        if (current <= 1) {
          delete next[trimmed];
        } else {
          next[trimmed] = current - 1;
        }
        return { surfaceCounts: next };
      });
    };
  },

  hasMountedSurface: (conversationId) => {
    const trimmed = conversationId?.trim();
    if (!trimmed) return false;
    return (get().surfaceCounts[trimmed] ?? 0) > 0;
  },

  resolveConfirm: async (transport, requestId, approved, choice) => {
    get().setResolving(requestId, true);
    try {
      const accepted = await createPluginControlApi(
        transport
      ).resolveUserConfirm(requestId, approved, choice ?? null);
      get().removePending(requestId);
      return accepted;
    } catch (error) {
      get().setResolving(requestId, false);
      throw error;
    }
  },
}));
