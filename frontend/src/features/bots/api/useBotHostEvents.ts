import { useEffect, useRef, type MutableRefObject } from 'react';
import { useQueryClient, type QueryClient } from '@tanstack/react-query';
import type { BotConnectorOffer, BotHostEvent } from 'shared/types';
import { useBackendTransport, type BackendTransport } from '@/lib/transport';

import { botV2Keys, pruneDeletedBotFromCaches } from './botV2Queries';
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

const IMMEDIATE_WORKER_INSPECT_STATUSES = new Set<string>([
  'completed',
  'failed',
  'cancelled',
  'handed_over',
  'waiting_for_input',
]);
const WORKER_INSPECT_INVALIDATE_THROTTLE_MS = 1_000;
const workerInspectInvalidateTimestamps = new WeakMap<
  QueryClient,
  Map<string, number>
>();

function shouldInvalidateWorkerInspect(
  queryClient: QueryClient,
  workerRunId: string,
  status: string,
  inspectCachePatched: boolean
): boolean {
  let timestamps = workerInspectInvalidateTimestamps.get(queryClient);
  if (IMMEDIATE_WORKER_INSPECT_STATUSES.has(status) || !inspectCachePatched) {
    timestamps?.delete(workerRunId);
    return true;
  }
  const now = Date.now();
  if (!timestamps) {
    timestamps = new Map<string, number>();
    workerInspectInvalidateTimestamps.set(queryClient, timestamps);
  }
  const lastInvalidatedAt = timestamps.get(workerRunId);
  if (
    lastInvalidatedAt !== undefined &&
    now - lastInvalidatedAt < WORKER_INSPECT_INVALIDATE_THROTTLE_MS
  ) {
    return false;
  }
  timestamps.set(workerRunId, now);
  return true;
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
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.bot(event.botId),
      });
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
      pruneDeletedBotFromCaches(queryClient, event.botId);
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
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'interactive_cards', event.groupId],
        });
      } else {
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'items'],
        });
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'interactive_cards'],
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

      let inspectCachePatched = false;
      queryClient.setQueryData<WorkerInspectionSnapshot>(
        botV2Keys.workerInspect(event.workerRunId),
        (existing) => {
          if (!existing) return existing;
          inspectCachePatched = true;
          return {
            ...existing,
            worker: {
              ...existing.worker,
              status: event.status,
              progressPhase: event.progressPhase,
            },
          };
        }
      );

      if (!matched) {
        void queryClient.invalidateQueries({
          queryKey: botV2Keys.itemsRoot(event.botId),
        });
      }
      if (
        shouldInvalidateWorkerInspect(
          queryClient,
          event.workerRunId,
          event.status,
          inspectCachePatched
        )
      ) {
        void queryClient.invalidateQueries({
          queryKey: botV2Keys.workerInspect(event.workerRunId),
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
      const rel = (event.relativePath ?? '').replace(/\\/g, '/');
      if (!rel || rel === 'skills' || rel.startsWith('skills/')) {
        void queryClient.invalidateQueries({
          queryKey: ['session-composer-agent-skills'],
        });
      }
      return;
    }

    case 'bot_memory_tidy_updated': {
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'memory', event.botId],
      });
      return;
    }

    case 'group_space_changed': {
      void queryClient.invalidateQueries({ queryKey: ['group_v2', 'list'] });
      if (event.groupId) {
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'detail', event.groupId],
        });
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'chat', event.groupId],
        });
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'chat_sessions', event.groupId],
        });
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'items', event.groupId],
        });
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'usage_summary', event.groupId],
        });
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'interactive_cards', event.groupId],
        });
      }
      void queryClient.invalidateQueries({
        queryKey: ['group_v2', 'member_turn_detail'],
      });
      return;
    }

    case 'bot_connector_offer_emitted':
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'connector_offers', event.offer.botId],
      });
      if (event.groupId) {
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'interactive_cards', event.groupId],
        });
      }
      return;

    case 'bot_google_setup_updated':
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'google_setup', event.botId],
      });
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'connector_offers', event.botId],
      });
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.connectorBindings('bot', event.botId),
      });
      if (event.groupId) {
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'interactive_cards', event.groupId],
        });
      }
      return;

    case 'internal_wake_failed':
      return;
  }
}

interface HostEventSubscriberCallbacks {
  botId: string | null;
  onConnectorOffer?: (offer: BotConnectorOffer) => void;
  onEvent?: (event: BotHostEvent) => void;
}

type SubscriberCallbacksRef = MutableRefObject<HostEventSubscriberCallbacks>;

interface SharedHostEventSubscription {
  subscribers: Set<SubscriberCallbacksRef>;
  disposed: boolean;
  unlisten?: () => void;
  unlistenSessionStatus?: () => void;
  sessionStatusTimer?: ReturnType<typeof setTimeout> | null;
}

const SESSION_STATUS_INVALIDATE_THROTTLE_MS = 400;

const sharedSubscriptions = new WeakMap<
  BackendTransport,
  WeakMap<QueryClient, Map<string, SharedHostEventSubscription>>
>();

function acquireSharedHostEventSubscription(
  transport: BackendTransport,
  queryClient: QueryClient,
  channel: string,
  subscriberRef: SubscriberCallbacksRef
): () => void {
  if (!transport.listen) {
    return () => undefined;
  }

  let byQueryClient = sharedSubscriptions.get(transport);
  if (!byQueryClient) {
    byQueryClient = new WeakMap();
    sharedSubscriptions.set(transport, byQueryClient);
  }
  let byChannel = byQueryClient.get(queryClient);
  if (!byChannel) {
    byChannel = new Map();
    byQueryClient.set(queryClient, byChannel);
  }

  let entry = byChannel.get(channel);
  if (!entry) {
    const nextEntry: SharedHostEventSubscription = {
      subscribers: new Set([subscriberRef]),
      disposed: false,
      sessionStatusTimer: null,
    };
    byChannel.set(channel, nextEntry);
    entry = nextEntry;

    void transport
      .listen<BotHostEvent>(channel, (payload) => {
        if (nextEntry.disposed || !payload || typeof payload !== 'object') {
          return;
        }
        applyBotHostEventToCache(queryClient, payload);

        for (const subRef of Array.from(nextEntry.subscribers)) {
          const {
            botId: activeBotId,
            onConnectorOffer: handleOffer,
            onEvent: handleEvent,
          } = subRef.current;

          if (
            payload.kind === 'bot_connector_offer_emitted' &&
            !payload.groupId &&
            payload.offer.origin?.kind !== 'group_chat' &&
            (!activeBotId || payload.offer.botId === activeBotId)
          ) {
            handleOffer?.(payload.offer);
          }

          handleEvent?.(payload);
        }
      })
      .then((stop) => {
        if (nextEntry.disposed) {
          stop();
        } else {
          nextEntry.unlisten = stop;
        }
      });

    if (channel === BOT_V2_HOST_EVENT_CHANNEL) {
      void transport
        .listen('workspace-sessions-changed', () => {
          if (nextEntry.disposed || nextEntry.sessionStatusTimer) {
            return;
          }
          nextEntry.sessionStatusTimer = setTimeout(() => {
            nextEntry.sessionStatusTimer = null;
            if (nextEntry.disposed) return;
            void queryClient.invalidateQueries({
              queryKey: ['bot_v2', 'chat_sessions'],
            });
            void queryClient.invalidateQueries({
              queryKey: ['group_v2', 'chat_sessions'],
            });
          }, SESSION_STATUS_INVALIDATE_THROTTLE_MS);
        })
        .then((stop) => {
          if (nextEntry.disposed) {
            stop();
          } else {
            nextEntry.unlistenSessionStatus = stop;
          }
        });
    }
  } else {
    entry.subscribers.add(subscriberRef);
  }

  const capturedEntry = entry;
  const capturedByChannel = byChannel;

  return () => {
    capturedEntry.subscribers.delete(subscriberRef);
    if (capturedEntry.subscribers.size === 0) {
      capturedEntry.disposed = true;
      if (capturedEntry.sessionStatusTimer) {
        clearTimeout(capturedEntry.sessionStatusTimer);
        capturedEntry.sessionStatusTimer = null;
      }
      if (capturedByChannel.get(channel) === capturedEntry) {
        capturedByChannel.delete(channel);
      }
      capturedEntry.unlisten?.();
      capturedEntry.unlistenSessionStatus?.();
    }
  };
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
  const callbacksRef = useRef<HostEventSubscriberCallbacks>({
    onConnectorOffer,
    onEvent,
    botId,
  });
  callbacksRef.current = { onConnectorOffer, onEvent, botId };

  useEffect(() => {
    if (!enabled || !transport.listen) {
      return;
    }

    return acquireSharedHostEventSubscription(
      transport,
      queryClient,
      channel,
      callbacksRef
    );
  }, [channel, enabled, queryClient, transport]);
}
