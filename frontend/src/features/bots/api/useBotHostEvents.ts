import { useEffect, useRef } from 'react';
import { useQueryClient, type QueryClient } from '@tanstack/react-query';
import type {
  BotConnectorOffer,
  BotHostEvent,
  BotRecord,
} from 'shared/types';
import { useBackendTransport } from '@/lib/transport';

import { botV2Keys } from './botV2Queries';
import {
  BOT_V2_HOST_EVENT_CHANNEL,
  type BotItemWithWorkers,
  type WorkerInspectionSnapshot,
} from './botV2Types';

export interface UseBotHostEventsOptions {
  /** Optional botId scope to filter non-global events before dispatching callbacks. */
  botId?: string | null;
  /** Override the HostEventBus channel name (defaults to `bot-v2-host-event`). */
  channel?: string;
  /** Disable subscription when mounted inside inactive views. */
  enabled?: boolean;
  /** Invoked when the Coordinator emits an inline ConnectorOffer card. */
  onConnectorOffer?: (offer: BotConnectorOffer) => void;
  /** Invoked for every received `BotHostEvent` after cache patching. */
  onEvent?: (event: BotHostEvent) => void;
}

/**
 * Incrementally patches TanStack Query caches from a single `BotHostEvent`
 * without triggering polling intervals.
 */
export function applyBotHostEventToCache(
  queryClient: QueryClient,
  event: BotHostEvent
): void {
  switch (event.kind) {
    case 'bot_changed': {
      void queryClient.invalidateQueries({ queryKey: botV2Keys.bot(event.botId) });
      void queryClient.invalidateQueries({ queryKey: ['bot_v2', 'bots'] });
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.chatEnsure(event.botId),
      });
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.chatSessions(event.botId),
      });
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'automations', event.botId],
      });
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'list', 'for-groups'],
      });
      return;
    }

    case 'bot_deleted': {
      queryClient.setQueriesData<BotRecord[]>(
        { queryKey: ['bot_v2', 'bots'] },
        (existing) => existing?.filter((bot) => bot.id !== event.botId)
      );
      queryClient.removeQueries({ queryKey: botV2Keys.bot(event.botId) });
      queryClient.removeQueries({ queryKey: botV2Keys.itemsRoot(event.botId) });
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'list', 'for-groups'],
      });
      return;
    }

    case 'bot_item_changed': {
      queryClient.setQueriesData<BotItemWithWorkers[]>(
        { queryKey: botV2Keys.itemsRoot(event.botId) },
        (existing) => {
          if (!existing) return existing;
          return existing.map((entry) => {
            if (entry.item.id !== event.itemId) return entry;
            if (event.version < entry.item.version) {
              return entry;
            }
            return {
              ...entry,
              item: {
                ...entry.item,
                status: event.status,
                version: event.version,
              },
            };
          });
        }
      );
      // Always refetch full item details (needsYouReason, waitingUntil, summary)
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.itemsRoot(event.botId),
      });
      if (event.groupId) {
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'items', event.groupId],
        });
      } else {
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'items'],
        });
      }
      return;
    }

    case 'bot_worker_updated': {
      let matched = false;
      queryClient.setQueriesData<BotItemWithWorkers[]>(
        { queryKey: botV2Keys.itemsRoot(event.botId) },
        (existing) => {
          if (!existing) return existing;
          return existing.map((entry) => {
            if (entry.item.id !== event.itemId) return entry;
            let workerFound = false;
            const workers = entry.workers.map((worker) => {
              if (worker.id !== event.workerRunId) return worker;
              workerFound = true;
              matched = true;
              return {
                ...worker,
                status: event.status,
                progressPhase: event.progressPhase,
              };
            });
            return workerFound ? { ...entry, workers } : entry;
          });
        }
      );

      queryClient.setQueryData<WorkerInspectionSnapshot>(
        botV2Keys.workerInspect(event.workerRunId),
        (existing) =>
          existing
            ? {
                ...existing,
                worker: {
                  ...existing.worker,
                  status: event.status,
                  progressPhase: event.progressPhase,
                },
              }
            : existing
      );

      if (!matched) {
        void queryClient.invalidateQueries({
          queryKey: botV2Keys.itemsRoot(event.botId),
        });
      }
      return;
    }

    case 'bot_connector_bindings_changed': {
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.connectorBindings(event.ownerKind, event.ownerId),
      });
      return;
    }

    case 'bot_home_file_changed': {
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'home_files', event.botId],
      });
      return;
    }

    case 'bot_memory_tidy_updated': {
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'memory', event.botId],
      });
      return;
    }

    case 'group_space_changed': {
      void queryClient.invalidateQueries({ queryKey: ['group_v2'] });
      return;
    }

    case 'bot_connector_offer_emitted':
      return;
  }
}

export function useBotHostEvents(options: UseBotHostEventsOptions = {}): void {
  const {
    botId = null,
    channel = BOT_V2_HOST_EVENT_CHANNEL,
    enabled = true,
    onConnectorOffer,
    onEvent,
  } = options;

  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  const callbacksRef = useRef({ onConnectorOffer, onEvent, botId });
  callbacksRef.current = { onConnectorOffer, onEvent, botId };

  useEffect(() => {
    if (!enabled || !transport.listen) {
      return;
    }

    let disposed = false;
    let unlisten: (() => void) | undefined;

    void transport
      .listen<BotHostEvent>(channel, (payload) => {
        if (disposed || !payload || typeof payload !== 'object') {
          return;
        }
        applyBotHostEventToCache(queryClient, payload);

        const {
          botId: activeBotId,
          onConnectorOffer: handleOffer,
          onEvent: handleEvent,
        } = callbacksRef.current;

        if (
          payload.kind === 'bot_connector_offer_emitted' &&
          (!activeBotId || payload.offer.botId === activeBotId)
        ) {
          handleOffer?.(payload.offer);
        }

        handleEvent?.(payload);
      })
      .then((stop) => {
        if (disposed) {
          stop();
        } else {
          unlisten = stop;
        }
      });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [channel, enabled, queryClient, transport]);
}
