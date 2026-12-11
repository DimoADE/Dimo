import type {
  BotChatSessionSummary,
  BotItemRecord,
  BotItemStatus,
  BotWorkerRunRecord,
  ConnectorBindingKind,
  JsonValue,
} from 'shared/types';

export type { BotChatSessionSummary };

export const BOT_V2_HOST_EVENT_CHANNEL = 'bot-v2-host-event';

export type BotWorkbenchTabId =
  | 'chat'
  | 'items'
  | 'files'
  | 'memory'
  | 'details'
  | 'connectors'
  | 'automations';

export interface BotItemListQuery {
  botId: string;
  groupId?: string | null;
  status?: BotItemStatus | null;
  limit?: number | null;
}

export interface BotItemWithWorkers {
  item: BotItemRecord;
  workers: BotWorkerRunRecord[];
}

export type RawBotItemsListResponse =
  | Array<BotItemRecord & { workers?: BotWorkerRunRecord[] }>
  | {
      items: BotItemRecord[];
      workers?: BotWorkerRunRecord[];
      workersByItemId?: Record<string, BotWorkerRunRecord[]>;
    };

export interface WorkerInspectionSnapshot {
  worker: BotWorkerRunRecord;
  recentTurnSummaries: string[];
  pendingQuestion: JsonValue | null;
  usageLimitResetAt?: string | null;
}

export interface WorkerHandOverResult {
  worker: BotWorkerRunRecord;
  promotedConversationId: string;
  worktreePath: string | null;
}

export interface WorkerTransferResult {
  worker: BotWorkerRunRecord;
  item: BotItemRecord;
  fromBotId: string;
  toBotId: string;
}

export interface SessionHandToBotResult {
  worker: BotWorkerRunRecord;
  item: BotItemRecord;
  conversationId: string;
  targetBotId: string;
  transferredFromBotId: string | null;
}

export interface AcceptConnectorOfferInput {
  botId: string;
  offerId: string;
  bindingId: string;
  connectorKind: ConnectorBindingKind;
  accountId: string | null;
  allowedTools: string[];
  inheritableByWorkers: boolean;
}

export interface BotBadgeCounts {
  runningWorkers: number;
  needsYouItems: number;
}

export interface BotChatEnsureResult {
  botId: string;
  conversationId: string;
  sessionId: string | null;
}

export interface BotChatSendResult {
  botId: string;
  conversationId: string;
  turnId: string;
}

export interface BotMigrationStatusResult {
  needsConnectorInheritanceSelection: boolean;
  migratedBotCount: number;
  migratedAccountCount: number;
}

export const ACTIVE_WORKER_STATUSES = new Set([
  'preparing',
  'running',
  'waiting_for_input',
  'usage_limit_paused',
] as const);

export function normalizeBotItemsResponse(
  raw: RawBotItemsListResponse | null | undefined
): BotItemWithWorkers[] {
  if (!raw) {
    return [];
  }

  if (Array.isArray(raw)) {
    return raw.map((entry) => {
      const { workers, ...item } = entry;
      return {
        item,
        workers: Array.isArray(workers) ? workers : [],
      };
    });
  }

  const workersByItem = new Map<string, BotWorkerRunRecord[]>();
  if (raw.workersByItemId) {
    for (const [itemId, list] of Object.entries(raw.workersByItemId)) {
      workersByItem.set(itemId, list);
    }
  }
  if (Array.isArray(raw.workers)) {
    for (const worker of raw.workers) {
      const existing = workersByItem.get(worker.itemId) ?? [];
      existing.push(worker);
      workersByItem.set(worker.itemId, existing);
    }
  }

  return (raw.items ?? []).map((item) => ({
    item,
    workers: workersByItem.get(item.id) ?? [],
  }));
}

export function computeBotBadgeCounts(
  entries: readonly BotItemWithWorkers[]
): BotBadgeCounts {
  let runningWorkers = 0;
  let needsYouItems = 0;

  for (const { item, workers } of entries) {
    if (item.status === 'needs_you') {
      needsYouItems += 1;
    }
    for (const worker of workers) {
      if (
        worker.status === 'preparing' ||
        worker.status === 'running' ||
        worker.status === 'waiting_for_input' ||
        worker.status === 'usage_limit_paused'
      ) {
        runningWorkers += 1;
      }
    }
  }

  return { runningWorkers, needsYouItems };
}
