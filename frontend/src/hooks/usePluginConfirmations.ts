import { useEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';

import { PluginConfirmDialog } from '@/components/dialogs/global/PluginConfirmDialog';
import { toast } from '@/components/ui/toast';
import {
  createPluginControlApi,
  type PendingPluginConfirm,
} from '@/lib/api/plugins';
import { backendListen } from '@/lib/backendTransport';
import { useBackendTransport } from '@/lib/transport';
import { usePluginConfirmStore } from '@/stores/usePluginConfirmStore';

const PLUGIN_CONFIRM_REQUEST = 'plugin-confirm-request';
const PLUGIN_CONFIRM_RESOLVED = 'plugin-confirm-resolved';

function isConfirmRequest(value: unknown): value is PendingPluginConfirm {
  if (!value || typeof value !== 'object') return false;
  const record = value as Record<string, unknown>;
  return (
    typeof record.requestId === 'string' &&
    typeof record.pluginId === 'string' &&
    typeof record.title === 'string' &&
    typeof record.description === 'string'
  );
}

function isConfirmResolved(
  value: unknown
): value is { requestId: string; approved?: boolean; timedOut?: boolean } {
  if (!value || typeof value !== 'object') return false;
  return typeof (value as Record<string, unknown>).requestId === 'string';
}

/**
 * Synchronizes Host-mediated plugin confirmation prompts (`ui.confirm`) into
 * `usePluginConfirmStore` for in-conversation visual authorization cards, and
 * falls back to `PluginConfirmDialog` when no matching conversation view is
 * currently mounted on screen.
 */
export function usePluginConfirmations() {
  const { t } = useTranslation('dialogs');
  const transport = useBackendTransport();
  const activeModalRequestIdRef = useRef<string | null>(null);

  useEffect(() => {
    let disposed = false;
    let unlistenRequest: (() => void) | undefined;
    let unlistenResolved: (() => void) | undefined;

    const api = createPluginControlApi(transport);

    void api
      .listPendingUserConfirms()
      .then((pending) => {
        if (!disposed) {
          usePluginConfirmStore.getState().setPendingList(pending);
        }
      })
      .catch(() => {
        // Ignore startup hydration errors before Host connection stabilizes.
      });

    void backendListen<unknown>(PLUGIN_CONFIRM_REQUEST, (payload) => {
      if (!isConfirmRequest(payload)) return;
      const request = payload;
      const store = usePluginConfirmStore.getState();
      store.upsertPending(request);

      // When the originating conversation is mounted on screen, let its inline /
      // composer-docked authorization card handle user consent without blocking
      // the entire app with a detached modal.
      if (store.hasMountedSurface(request.conversationId)) {
        return;
      }

      activeModalRequestIdRef.current = request.requestId;
      void (async () => {
        const decision = await PluginConfirmDialog.show({
          pluginName: request.pluginName || request.pluginId,
          title: request.title,
          description: request.description,
          detail: request.detail ?? null,
          reason: request.reason ?? null,
          confirmLabel: request.confirmLabel ?? null,
          cancelLabel: request.cancelLabel ?? null,
          options: request.options,
          metadata: request.metadata ?? null,
        });
        if (activeModalRequestIdRef.current === request.requestId) {
          activeModalRequestIdRef.current = null;
        }
        PluginConfirmDialog.remove();
        // If already resolved by an inline conversation surface, skip duplicate RPC.
        if (
          !(request.requestId in usePluginConfirmStore.getState().pendingById)
        ) {
          return;
        }
        const approved = decision?.approved === true;
        const accepted = await usePluginConfirmStore
          .getState()
          .resolveConfirm(
            transport,
            request.requestId,
            approved,
            decision?.choice ?? null
          );
        if (approved && !accepted) {
          toast.error(t('pluginConfirm.expired'));
        }
      })();
    }).then((dispose) => {
      if (disposed) dispose();
      else unlistenRequest = dispose;
    });

    void backendListen<unknown>(PLUGIN_CONFIRM_RESOLVED, (payload) => {
      if (!isConfirmResolved(payload)) return;
      usePluginConfirmStore.getState().removePending(payload.requestId);
      if (activeModalRequestIdRef.current === payload.requestId) {
        activeModalRequestIdRef.current = null;
        PluginConfirmDialog.hide();
        PluginConfirmDialog.remove();
      }
    }).then((dispose) => {
      if (disposed) dispose();
      else unlistenResolved = dispose;
    });

    return () => {
      disposed = true;
      unlistenRequest?.();
      unlistenResolved?.();
    };
  }, [t, transport]);
}
