import { useMemo } from 'react';
import type {
  BotConnectorBindingRecord,
  BotConnectorOfferDecisionResult,
  BotInteractionOrigin,
  BotItemRecord,
  BotRecord,
  BotStatus,
  BotWorkerRunRecord,
  ConnectorBindingKind,
  ConnectorOAuthStartRequest,
  ConnectorOAuthStartResponse,
  ConnectorOAuthStatusResponse,
  ConnectorProviderProbeRequest,
  ConnectorProviderProbeResponse,
  ConnectorQuickConnectRequest,
  ConnectorQuickConnectResponse,
  ConnectorSetupStartRequest,
  ConnectorSetupStartResponse,
  ConnectorTokenConnectRequest,
  ConnectorTokenConnectResponse,
  CreateBotItemRequest,
  CreateBotRequest,
  DispatchWorkerRequest,
  GoogleSetupAnswerRequest,
  GoogleSetupImportKeyRequest,
  GoogleSetupImportKeyResponse,
  GoogleSetupSnapshot,
  GoogleSetupStartOAuthRequest,
  GoogleSetupStartRequest,
  GoogleSetupStopRequest,
  ResolveNeedsYouRequest,
  UpdateBotItemRequest,
  UpdateBotRequest,
  WorkspaceTopologySnapshot,
} from 'shared/types';
import {
  useBackendTransport,
  type BackendTransport,
} from '@/lib/transport';

import {
  normalizeBotItemsResponse,
  type AcceptConnectorOfferInput as BaseAcceptConnectorOfferInput,
  type BotChatEnsureResult,
  type BotChatSendResult,
  type BotChatSessionSummary,
  type BotItemListQuery,
  type BotItemWithWorkers,
  type BotMigrationStatusResult,
  type RawBotItemsListResponse,
  type SessionHandToBotResult,
  type WorkerHandOverResult,
  type WorkerInspectionSnapshot,
  type WorkerTransferResult,
} from './botV2Types';

export interface AcceptConnectorOfferInput
  extends Omit<BaseAcceptConnectorOfferInput, 'accountId'> {
  accountId?: string | null;
  endpointUrl?: string | null;
  configJson?: Record<string, unknown> | null;
}

export interface DecideConnectorOfferInput {
  botId: string;
  offerId: string;
  decision: 'accept' | 'dismiss';
  bindingId?: string | null;
  connectorKind?: ConnectorBindingKind | null;
  accountId?: string | null;
  endpointUrl?: string | null;
  configJson?: Record<string, unknown> | null;
  allowedTools?: string[] | null;
  inheritableByWorkers?: boolean | null;
}

export interface BotChatFileRef {
  path: string;
  startLine?: number;
  endLine?: number;
}

export interface BotChatSendAttachments {
  images?: string[];
  fileRefs?: BotChatFileRef[];
}

export interface PersistedConnectorOffer {
  offerId: string;
  botId: string;
  connectorKind: string;
  name: string;
  summary: string;
  suggestedConfig?: Record<string, unknown> | null;
  createdAt: string;
  provider?: string | null;
  suggestedBindingId?: string | null;
  reason?: string | null;
  suggestedAccountId?: string | null;
  suggestedAllowedTools?: string[];
  inheritableByWorkers?: boolean;
  origin?: BotInteractionOrigin | null;
}

export interface BotV2CommandMap {
  'bot_v2.list': {
    args: { status?: BotStatus | null };
    result: BotRecord[];
  };
  'bot_v2.get': {
    args: { botId: string };
    result: BotRecord;
  };
  'bot_v2.create': {
    args: { request: CreateBotRequest };
    result: BotRecord;
  };
  'bot_v2.update': {
    args: { botId: string; request: UpdateBotRequest };
    result: BotRecord;
  };
  'bot_v2.delete': {
    args: { botId: string; deleteHomeDir?: boolean };
    result: boolean;
  };
  'bot_v2.items_list': {
    args: BotItemListQuery;
    result: RawBotItemsListResponse;
  };
  'bot_v2.item_create': {
    args: { request: CreateBotItemRequest };
    result: BotItemRecord;
  };
  'bot_v2.item_update': {
    args: { request: UpdateBotItemRequest };
    result: BotItemRecord;
  };
  'bot_v2.item_resolve_needs_you': {
    args: { request: ResolveNeedsYouRequest };
    result: BotItemRecord;
  };
  'bot_v2.worker_dispatch': {
    args: { request: DispatchWorkerRequest };
    result: BotWorkerRunRecord;
  };
  'bot_v2.worker_inspect': {
    args: { workerRunId: string };
    result: WorkerInspectionSnapshot;
  };
  'bot_v2.worker_steer': {
    args: { workerRunId: string; instruction: string };
    result: BotWorkerRunRecord;
  };
  'bot_v2.worker_cancel': {
    args: { workerRunId: string; reason?: string | null };
    result: BotWorkerRunRecord;
  };
  'bot_v2.worker_hand_over': {
    args: { workerRunId: string };
    result: WorkerHandOverResult;
  };
  'bot_v2.worker_transfer': {
    args: { workerRunId: string; targetBotId: string; note?: string | null };
    result: WorkerTransferResult;
  };
  'bot_v2.session_hand_to_bot': {
    args: {
      conversationId: string;
      targetBotId: string;
      title?: string | null;
      note?: string | null;
    };
    result: SessionHandToBotResult;
  };
  'bot_v2.workspace_topology': {
    args: Record<string, never>;
    result: WorkspaceTopologySnapshot;
  };
  'bot_v2.connector_offers_list': {
    args: { botId: string };
    result: PersistedConnectorOffer[];
  };
  'bot_v2.connector_offer_accept': {
    args: { input: AcceptConnectorOfferInput };
    result: BotConnectorBindingRecord;
  };
  'bot_v2.connector_offer_decide': {
    args: DecideConnectorOfferInput;
    result: BotConnectorOfferDecisionResult;
  };
  'bot_v2.connector_setup_start': {
    args: ConnectorSetupStartRequest;
    result: ConnectorSetupStartResponse;
  };
  'bot_v2.connector_oauth_start': {
    args: ConnectorOAuthStartRequest;
    result: ConnectorOAuthStartResponse;
  };
  'bot_v2.connector_oauth_status': {
    args: { sessionId: string };
    result: ConnectorOAuthStatusResponse;
  };
  'bot_v2.connector_token_connect': {
    args: ConnectorTokenConnectRequest;
    result: ConnectorTokenConnectResponse;
  };
  'bot_v2.connector_provider_probe': {
    args: ConnectorProviderProbeRequest;
    result: ConnectorProviderProbeResponse;
  };
  'bot_v2.connector_quick_connect': {
    args: ConnectorQuickConnectRequest;
    result: ConnectorQuickConnectResponse;
  };
  'bot_v2.google_setup_get': {
    args: { botId: string };
    result: GoogleSetupSnapshot;
  };
  'bot_v2.google_setup_start': {
    args: GoogleSetupStartRequest;
    result: GoogleSetupSnapshot;
  };
  'bot_v2.google_setup_answer': {
    args: GoogleSetupAnswerRequest;
    result: GoogleSetupSnapshot;
  };
  'bot_v2.google_setup_stop': {
    args: GoogleSetupStopRequest;
    result: GoogleSetupSnapshot;
  };
  'bot_v2.google_setup_import_key': {
    args: GoogleSetupImportKeyRequest;
    result: GoogleSetupImportKeyResponse;
  };
  'bot_v2.google_setup_start_oauth': {
    args: GoogleSetupStartOAuthRequest;
    result: ConnectorOAuthStartResponse;
  };
  'bot_v2.google_setup_check_readiness': {
    args: { botId: string };
    result: GoogleSetupSnapshot;
  };
  'bot_v2.chat_ensure': {
    args: { botId: string };
    result: BotChatEnsureResult;
  };
  'bot_v2.chat_send': {
    args: {
      botId: string;
      content: string;
      images?: string[];
      fileRefs?: BotChatFileRef[];
    };
    result: BotChatSendResult;
  };
  'bot_v2.chat_list_sessions': {
    args: { botId: string };
    result: BotChatSessionSummary[];
  };
  'bot_v2.chat_new_session': {
    args: { botId: string };
    result: BotChatEnsureResult;
  };
  'bot_v2.chat_switch_session': {
    args: { botId: string; conversationId: string };
    result: BotChatEnsureResult;
  };
  'bot_v2.chat_delete_session': {
    args: { botId: string; conversationId: string };
    result: BotChatEnsureResult;
  };
  'bot_v2.migration_status': {
    args: Record<string, never>;
    result: BotMigrationStatusResult;
  };
  'bot_v2.migration_resolve': {
    args: Record<string, never>;
    result: boolean;
  };
}

export type BotV2CommandName = keyof BotV2CommandMap;

export function callBotV2Command<C extends BotV2CommandName>(
  transport: BackendTransport,
  command: C,
  args: BotV2CommandMap[C]['args']
): Promise<BotV2CommandMap[C]['result']> {
  return transport.call(
    command,
    args as Record<string, unknown>
  ) as Promise<BotV2CommandMap[C]['result']>;
}

export function listBots(
  transport: BackendTransport,
  args: { status?: BotStatus | null } = {}
): Promise<BotRecord[]> {
  return callBotV2Command(transport, 'bot_v2.list', args);
}

export function getBot(
  transport: BackendTransport,
  botId: string
): Promise<BotRecord> {
  return callBotV2Command(transport, 'bot_v2.get', { botId });
}

export function createBot(
  transport: BackendTransport,
  request: CreateBotRequest
): Promise<BotRecord> {
  return callBotV2Command(transport, 'bot_v2.create', { request });
}

export function updateBot(
  transport: BackendTransport,
  botId: string,
  request: UpdateBotRequest
): Promise<BotRecord> {
  return callBotV2Command(transport, 'bot_v2.update', { botId, request });
}

export function deleteBot(
  transport: BackendTransport,
  botId: string,
  deleteHomeDir = false
): Promise<boolean> {
  return callBotV2Command(transport, 'bot_v2.delete', {
    botId,
    deleteHomeDir,
  });
}

export async function listBotItems(
  transport: BackendTransport,
  query: BotItemListQuery
): Promise<BotItemWithWorkers[]> {
  const raw = await callBotV2Command(transport, 'bot_v2.items_list', query);
  return normalizeBotItemsResponse(raw);
}

export function createBotItem(
  transport: BackendTransport,
  request: CreateBotItemRequest
): Promise<BotItemRecord> {
  return callBotV2Command(transport, 'bot_v2.item_create', { request });
}

export function updateBotItem(
  transport: BackendTransport,
  request: UpdateBotItemRequest
): Promise<BotItemRecord> {
  return callBotV2Command(transport, 'bot_v2.item_update', { request });
}

export function resolveNeedsYouItem(
  transport: BackendTransport,
  request: ResolveNeedsYouRequest
): Promise<BotItemRecord> {
  return callBotV2Command(transport, 'bot_v2.item_resolve_needs_you', {
    request,
  });
}

export function dispatchWorker(
  transport: BackendTransport,
  request: DispatchWorkerRequest
): Promise<BotWorkerRunRecord> {
  return callBotV2Command(transport, 'bot_v2.worker_dispatch', { request });
}

export function inspectWorker(
  transport: BackendTransport,
  workerRunId: string
): Promise<WorkerInspectionSnapshot> {
  return callBotV2Command(transport, 'bot_v2.worker_inspect', { workerRunId });
}

export function steerWorker(
  transport: BackendTransport,
  workerRunId: string,
  instruction: string
): Promise<BotWorkerRunRecord> {
  return callBotV2Command(transport, 'bot_v2.worker_steer', {
    workerRunId,
    instruction,
  });
}

export function cancelWorker(
  transport: BackendTransport,
  workerRunId: string,
  reason?: string | null
): Promise<BotWorkerRunRecord> {
  return callBotV2Command(transport, 'bot_v2.worker_cancel', {
    workerRunId,
    reason: reason ?? null,
  });
}

export function handOverWorker(
  transport: BackendTransport,
  workerRunId: string
): Promise<WorkerHandOverResult> {
  return callBotV2Command(transport, 'bot_v2.worker_hand_over', {
    workerRunId,
  });
}

export function transferWorker(
  transport: BackendTransport,
  workerRunId: string,
  targetBotId: string,
  note?: string | null
): Promise<WorkerTransferResult> {
  return callBotV2Command(transport, 'bot_v2.worker_transfer', {
    workerRunId,
    targetBotId,
    note: note ?? null,
  });
}

export function handSessionToBot(
  transport: BackendTransport,
  input: {
    conversationId: string;
    targetBotId: string;
    title?: string | null;
    note?: string | null;
  }
): Promise<SessionHandToBotResult> {
  return callBotV2Command(transport, 'bot_v2.session_hand_to_bot', {
    conversationId: input.conversationId,
    targetBotId: input.targetBotId,
    title: input.title ?? null,
    note: input.note ?? null,
  });
}

export function getWorkspaceTopology(
  transport: BackendTransport
): Promise<WorkspaceTopologySnapshot> {
  return callBotV2Command(transport, 'bot_v2.workspace_topology', {});
}

export async function listConnectorOffers(
  transport: BackendTransport,
  botId: string
): Promise<PersistedConnectorOffer[]> {
  try {
    const result = await callBotV2Command(
      transport,
      'bot_v2.connector_offers_list',
      { botId }
    );
    return Array.isArray(result) ? result : [];
  } catch {
    return [];
  }
}

export function acceptConnectorOffer(
  transport: BackendTransport,
  input: AcceptConnectorOfferInput
): Promise<BotConnectorBindingRecord> {
  return callBotV2Command(transport, 'bot_v2.connector_offer_accept', {
    input,
  });
}

export function decideConnectorOffer(
  transport: BackendTransport,
  input: DecideConnectorOfferInput
): Promise<BotConnectorOfferDecisionResult> {
  return callBotV2Command(transport, 'bot_v2.connector_offer_decide', input);
}

export function ensureBotChat(
  transport: BackendTransport,
  botId: string
): Promise<BotChatEnsureResult> {
  return callBotV2Command(transport, 'bot_v2.chat_ensure', { botId });
}

export function sendBotChat(
  transport: BackendTransport,
  botId: string,
  content: string,
  attachments?: BotChatSendAttachments
): Promise<BotChatSendResult> {
  const images = attachments?.images?.filter(Boolean);
  const fileRefs = attachments?.fileRefs?.filter((ref) =>
    Boolean(ref.path?.trim())
  );
  return callBotV2Command(transport, 'bot_v2.chat_send', {
    botId,
    content,
    ...(images && images.length > 0 ? { images } : {}),
    ...(fileRefs && fileRefs.length > 0 ? { fileRefs } : {}),
  });
}

export function listBotChatSessions(
  transport: BackendTransport,
  botId: string
): Promise<BotChatSessionSummary[]> {
  return callBotV2Command(transport, 'bot_v2.chat_list_sessions', { botId });
}

export function newBotChatSession(
  transport: BackendTransport,
  botId: string
): Promise<BotChatEnsureResult> {
  return callBotV2Command(transport, 'bot_v2.chat_new_session', { botId });
}

export function switchBotChatSession(
  transport: BackendTransport,
  botId: string,
  conversationId: string
): Promise<BotChatEnsureResult> {
  return callBotV2Command(transport, 'bot_v2.chat_switch_session', {
    botId,
    conversationId,
  });
}

export function deleteBotChatSession(
  transport: BackendTransport,
  botId: string,
  conversationId: string
): Promise<BotChatEnsureResult> {
  return callBotV2Command(transport, 'bot_v2.chat_delete_session', {
    botId,
    conversationId,
  });
}

export function startGuidedConnectorSetup(
  transport: BackendTransport,
  input: ConnectorSetupStartRequest
): Promise<ConnectorSetupStartResponse> {
  return callBotV2Command(transport, 'bot_v2.connector_setup_start', input);
}

export function startConnectorOAuth(
  transport: BackendTransport,
  input: ConnectorOAuthStartRequest
): Promise<ConnectorOAuthStartResponse> {
  return callBotV2Command(transport, 'bot_v2.connector_oauth_start', input);
}

export function getConnectorOAuthStatus(
  transport: BackendTransport,
  sessionId: string
): Promise<ConnectorOAuthStatusResponse> {
  return callBotV2Command(transport, 'bot_v2.connector_oauth_status', {
    sessionId,
  });
}

export function connectConnectorWithToken(
  transport: BackendTransport,
  input: ConnectorTokenConnectRequest
): Promise<ConnectorTokenConnectResponse> {
  return callBotV2Command(transport, 'bot_v2.connector_token_connect', input);
}

export function probeConnectorProvider(
  transport: BackendTransport,
  input: ConnectorProviderProbeRequest
): Promise<ConnectorProviderProbeResponse> {
  return callBotV2Command(transport, 'bot_v2.connector_provider_probe', input);
}

export function quickConnectConnector(
  transport: BackendTransport,
  input: ConnectorQuickConnectRequest
): Promise<ConnectorQuickConnectResponse> {
  return callBotV2Command(transport, 'bot_v2.connector_quick_connect', input);
}

export function getGoogleSetup(
  transport: BackendTransport,
  botId: string
): Promise<GoogleSetupSnapshot> {
  return callBotV2Command(transport, 'bot_v2.google_setup_get', { botId });
}

export function startGoogleSetup(
  transport: BackendTransport,
  input: GoogleSetupStartRequest
): Promise<GoogleSetupSnapshot> {
  return callBotV2Command(transport, 'bot_v2.google_setup_start', input);
}

export function answerGoogleSetup(
  transport: BackendTransport,
  input: GoogleSetupAnswerRequest
): Promise<GoogleSetupSnapshot> {
  return callBotV2Command(transport, 'bot_v2.google_setup_answer', input);
}

export function stopGoogleSetup(
  transport: BackendTransport,
  input: GoogleSetupStopRequest
): Promise<GoogleSetupSnapshot> {
  return callBotV2Command(transport, 'bot_v2.google_setup_stop', input);
}

export function importGoogleSetupKey(
  transport: BackendTransport,
  input: GoogleSetupImportKeyRequest
): Promise<GoogleSetupImportKeyResponse> {
  return callBotV2Command(transport, 'bot_v2.google_setup_import_key', input);
}

export function startGoogleSetupOAuth(
  transport: BackendTransport,
  input: GoogleSetupStartOAuthRequest
): Promise<ConnectorOAuthStartResponse> {
  return callBotV2Command(transport, 'bot_v2.google_setup_start_oauth', input);
}

export function checkGoogleSetupReadiness(
  transport: BackendTransport,
  botId: string
): Promise<GoogleSetupSnapshot> {
  return callBotV2Command(transport, 'bot_v2.google_setup_check_readiness', {
    botId,
  });
}

export function getBotMigrationStatus(
  transport: BackendTransport
): Promise<BotMigrationStatusResult> {
  return callBotV2Command(transport, 'bot_v2.migration_status', {});
}

export function resolveBotMigration(
  transport: BackendTransport
): Promise<boolean> {
  return callBotV2Command(transport, 'bot_v2.migration_resolve', {});
}

export function createBotV2Api(transport: BackendTransport) {
  return {
    listBots: (args?: { status?: BotStatus | null }) =>
      listBots(transport, args),
    getBot: (botId: string) => getBot(transport, botId),
    createBot: (request: CreateBotRequest) => createBot(transport, request),
    updateBot: (botId: string, request: UpdateBotRequest) =>
      updateBot(transport, botId, request),
    deleteBot: (botId: string, deleteHomeDir?: boolean) =>
      deleteBot(transport, botId, deleteHomeDir),
    listBotItems: (query: BotItemListQuery) => listBotItems(transport, query),
    createBotItem: (request: CreateBotItemRequest) =>
      createBotItem(transport, request),
    updateBotItem: (request: UpdateBotItemRequest) =>
      updateBotItem(transport, request),
    resolveNeedsYouItem: (request: ResolveNeedsYouRequest) =>
      resolveNeedsYouItem(transport, request),
    dispatchWorker: (request: DispatchWorkerRequest) =>
      dispatchWorker(transport, request),
    inspectWorker: (workerRunId: string) =>
      inspectWorker(transport, workerRunId),
    steerWorker: (workerRunId: string, instruction: string) =>
      steerWorker(transport, workerRunId, instruction),
    cancelWorker: (workerRunId: string, reason?: string | null) =>
      cancelWorker(transport, workerRunId, reason),
    handOverWorker: (workerRunId: string) =>
      handOverWorker(transport, workerRunId),
    transferWorker: (
      workerRunId: string,
      targetBotId: string,
      note?: string | null
    ) => transferWorker(transport, workerRunId, targetBotId, note),
    handSessionToBot: (input: {
      conversationId: string;
      targetBotId: string;
      title?: string | null;
      note?: string | null;
    }) => handSessionToBot(transport, input),
    getWorkspaceTopology: () => getWorkspaceTopology(transport),
    listConnectorOffers: (botId: string) =>
      listConnectorOffers(transport, botId),
    acceptConnectorOffer: (input: AcceptConnectorOfferInput) =>
      acceptConnectorOffer(transport, input),
    decideConnectorOffer: (input: DecideConnectorOfferInput) =>
      decideConnectorOffer(transport, input),
    startGuidedConnectorSetup: (input: ConnectorSetupStartRequest) =>
      startGuidedConnectorSetup(transport, input),
    startConnectorOAuth: (input: ConnectorOAuthStartRequest) =>
      startConnectorOAuth(transport, input),
    getConnectorOAuthStatus: (sessionId: string) =>
      getConnectorOAuthStatus(transport, sessionId),
    connectConnectorWithToken: (input: ConnectorTokenConnectRequest) =>
      connectConnectorWithToken(transport, input),
    probeConnectorProvider: (input: ConnectorProviderProbeRequest) =>
      probeConnectorProvider(transport, input),
    quickConnectConnector: (input: ConnectorQuickConnectRequest) =>
      quickConnectConnector(transport, input),
    getGoogleSetup: (botId: string) => getGoogleSetup(transport, botId),
    startGoogleSetup: (input: GoogleSetupStartRequest) =>
      startGoogleSetup(transport, input),
    answerGoogleSetup: (input: GoogleSetupAnswerRequest) =>
      answerGoogleSetup(transport, input),
    stopGoogleSetup: (input: GoogleSetupStopRequest) =>
      stopGoogleSetup(transport, input),
    importGoogleSetupKey: (input: GoogleSetupImportKeyRequest) =>
      importGoogleSetupKey(transport, input),
    startGoogleSetupOAuth: (input: GoogleSetupStartOAuthRequest) =>
      startGoogleSetupOAuth(transport, input),
    checkGoogleSetupReadiness: (botId: string) =>
      checkGoogleSetupReadiness(transport, botId),
    ensureBotChat: (botId: string) => ensureBotChat(transport, botId),
    sendBotChat: (
      botId: string,
      content: string,
      attachments?: BotChatSendAttachments
    ) => sendBotChat(transport, botId, content, attachments),
    listBotChatSessions: (botId: string) =>
      listBotChatSessions(transport, botId),
    newBotChatSession: (botId: string) => newBotChatSession(transport, botId),
    switchBotChatSession: (botId: string, conversationId: string) =>
      switchBotChatSession(transport, botId, conversationId),
    deleteBotChatSession: (botId: string, conversationId: string) =>
      deleteBotChatSession(transport, botId, conversationId),
    getBotMigrationStatus: () => getBotMigrationStatus(transport),
    resolveBotMigration: () => resolveBotMigration(transport),
  };
}

export type BotV2Api = ReturnType<typeof createBotV2Api>;

export function useBotV2Api(): BotV2Api {
  const transport = useBackendTransport();
  return useMemo(() => createBotV2Api(transport), [transport]);
}
