import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from 'react';
import type { QueryClient } from '@tanstack/react-query';

import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import {
  createUploadedImageAttachment,
  revokeComposerImagePreviewUrl,
  type SessionComposerImageAttachment,
} from '@/components/tasks/follow-up/sessionComposerImages';
import type { QueuedMessage } from '@/components/tasks/follow-up/sessionComposerQueue';
import {
  formatQuoteToken,
  quoteTokenChipLabel,
} from '@/components/tasks/follow-up/sessionComposerStructuredTokens';
import { useSessionComposerPromptEnhancement } from '@/components/tasks/follow-up/useSessionComposerPromptEnhancement';
import { toast } from '@/components/ui/toast';
import { useOptionalProject } from '@/contexts/ProjectContext';
import i18n from '@/i18n';
import { imagesApi } from '@/lib/api';
import { requestComposerTokenInsert } from '@/lib/composerInsert';
import { prepareImageFileForUpload } from '@/utils/clipboard';
import { writeClipboardViaBridge } from '@/vscode/bridge';
import { collaborationCall } from '../collaborationApi';
import {
  beginCollaborationComposerSend,
  buildCollaborationSendContent,
  restoreCollaborationComposerAfterSendFailure,
  revokeCollaborationSendAttachments,
} from '../collaborationComposerSend';
import { buildMemberAvatarMenuItems } from '../memberAvatarMenu';
import type { MemberBotAvatarConfig } from '../MemberBotAvatar';
import { buildMessageBubbleMenuItems } from '../messageBubbleMenu';
import {
  sharedSpaceComposerDraftStore,
  spaceComposerDraftKey,
} from '../spaceComposerDrafts';
import {
  SPACE_WARMUP_DEBOUNCE_MS,
  SpaceWarmupCooldown,
  shouldWarmupGroupComposer,
} from '../spaceComposerWarmup';
import { bubbleText } from '../SpaceMessageBody';
import {
  COPY,
  VIRTUAL_DEFAULT_SPACE_ID,
  deliveryFailureCopy,
  latestMessageSeq,
  mergeSpaceMessages,
  messageAuthor,
  postRecipients,
  reconcilePendingDirectMessages,
  strayMentionError,
  strayMentions,
  surfaceErrorCopy,
  type DeliveryReceipt,
  type PendingDirectMessage,
  type SpaceMember,
} from '../spaceModel';
import { reactionsFromUnknown, toggleSpaceReaction } from '../spaceReactions';
import {
  loadDirectMessages,
  postDirectMessage,
  reactToSpaceMessage,
} from '../threadApi';
import { collabQueryKeys } from './queries';
import type { ContextMenuState } from './spaceRuntimeHelpers';
import {
  stableSpaceMessageId,
  type ScheduledSpaceMessage,
  type Space,
  type SpaceMessage,
  type ThreadMessagesPage,
} from './types';

export interface UseSpaceComposerAndMenusParams {
  workspace: string;
  queryClient: QueryClient;
  projectContext: ReturnType<typeof useOptionalProject>;
  selected: Space | null;
  selectedId: string;
  selectedIdRef: MutableRefObject<string>;
  activeDirectThreadId: string | null;
  directThreadRef: MutableRefObject<string | null>;
  messages: SpaceMessage[];
  messagesRef: MutableRefObject<SpaceMessage[]>;
  scheduledMessages: ScheduledSpaceMessage[];
  activeChatRoster: SpaceMember[];
  allWorkspaceMembers: SpaceMember[];
  visibleRoster: SpaceMember[];
  isBotSessionLoading: boolean;
  composerContainerRef: MutableRefObject<HTMLDivElement | null>;
  followThreadBottomRef: MutableRefObject<boolean>;
  replaceDraftRef: MutableRefObject<((next: string) => void) | null>;
  sentAttachmentsRef: MutableRefObject<SessionComposerImageAttachment[]>;
  setIsAtThreadBottom: Dispatch<SetStateAction<boolean>>;
  setError: (value: string | ((current: string) => string)) => void;
  setReceiptsBySeq: Dispatch<
    SetStateAction<Record<number, DeliveryReceipt[]>>
  >;
  setPendingDirectMessages: Dispatch<SetStateAction<PendingDirectMessage[]>>;
  setContactMenu: Dispatch<
    SetStateAction<ContextMenuState<ProductContextMenuItem>>
  >;
  setThreadMessagesFor: (
    targetThreadId: string,
    updater: SpaceMessage[] | ((current: SpaceMessage[]) => SpaceMessage[])
  ) => void;
  setThreadScheduledFor: (
    targetThreadId: string,
    updater:
      | ScheduledSpaceMessage[]
      | ((current: ScheduledSpaceMessage[]) => ScheduledSpaceMessage[])
  ) => void;
  setScheduledMessages: (
    updater:
      | ScheduledSpaceMessage[]
      | ((current: ScheduledSpaceMessage[]) => ScheduledSpaceMessage[])
  ) => void;
  applyDirectMessages: (
    threadId: string,
    incoming: SpaceMessage[],
    merge: boolean
  ) => void;
  loadConversations: () => Promise<void>;
  refreshSidebar: () => Promise<void>;
  openSpaceCollectionTab: (spaceId: string, name?: string) => void;
  openPrivateChat: (
    spaceId: string,
    member: SpaceMember,
    threadId?: string
  ) => void;
  selectMemberForPreview: (spaceId: string, member: SpaceMember) => void;
  getMemberAvatar: (
    conversationId?: string,
    nickname?: string,
    identityMemberId?: string | null
  ) => MemberBotAvatarConfig;
}

export function useSpaceComposerAndMenus({
  workspace,
  queryClient,
  projectContext,
  selected,
  selectedId,
  selectedIdRef,
  activeDirectThreadId,
  directThreadRef,
  messages,
  messagesRef,
  scheduledMessages,
  activeChatRoster,
  allWorkspaceMembers,
  visibleRoster,
  isBotSessionLoading,
  composerContainerRef,
  followThreadBottomRef,
  replaceDraftRef,
  sentAttachmentsRef,
  setIsAtThreadBottom,
  setError,
  setReceiptsBySeq,
  setPendingDirectMessages,
  setContactMenu,
  setThreadMessagesFor,
  setThreadScheduledFor,
  setScheduledMessages,
  applyDirectMessages,
  loadConversations,
  refreshSidebar,
  openSpaceCollectionTab,
  openPrivateChat,
  selectMemberForPreview,
  getMemberAvatar,
}: UseSpaceComposerAndMenusParams) {
  const initialDraftKey = spaceComposerDraftKey(
    selectedId,
    activeDirectThreadId,
    workspace
  );
  const [draft, setDraft] = useState(
    () => sharedSpaceComposerDraftStore.get(initialDraftKey).text
  );
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const composerDraftsRef = useRef(sharedSpaceComposerDraftStore);
  const activeDraftKeyRef = useRef(initialDraftKey);
  const [attachedImages, setAttachedImages] = useState<
    SessionComposerImageAttachment[]
  >(() => sharedSpaceComposerDraftStore.get(initialDraftKey).images);
  const attachedImagesRef =
    useRef<SessionComposerImageAttachment[]>(attachedImages);
  attachedImagesRef.current = attachedImages;
  const [operationId, setOperationId] = useState<string>(() =>
    crypto.randomUUID()
  );
  const [sending, setSending] = useState(false);
  const [editingSpaceMessageId, setEditingSpaceMessageId] = useState<
    string | null
  >(null);
  const [hoveredDelayedMemberKey, setHoveredDelayedMemberKey] = useState<
    string | null
  >(null);
  const delayedMemberCloseTimeoutRef = useRef<number | null>(null);
  const [messageMenu, setMessageMenu] =
    useState<ContextMenuState<ProductContextMenuItem>>(null);
  const [replyingTo, setReplyingTo] = useState<{
    id: string;
    text: string;
  } | null>(null);

  const restoreDraft = useCallback(
    (value: string) => {
      setDraft(value);
      replaceDraftRef.current?.(value);
    },
    [replaceDraftRef]
  );

  const warmupCooldownRef = useRef(new SpaceWarmupCooldown());
  useEffect(() => {
    const spaceId = selected?.space_id;
    const isDirect =
      Boolean(activeDirectThreadId) || Boolean(spaceId?.startsWith('direct:'));
    if (
      !shouldWarmupGroupComposer({
        spaceId,
        isDirect,
        content: draft,
      })
    ) {
      return;
    }
    const to = postRecipients(draft, activeChatRoster);
    const handle = window.setTimeout(() => {
      if (!spaceId || !warmupCooldownRef.current.tryAcquire(spaceId, to)) {
        return;
      }
      void collaborationCall('collaboration', 'space.warmup', {
        spaceId,
        content: draft,
        to,
      }).catch((error) => {
        console.debug('collaboration space warmup failed', error);
      });
    }, SPACE_WARMUP_DEBOUNCE_MS);
    return () => window.clearTimeout(handle);
  }, [activeChatRoster, activeDirectThreadId, draft, selected?.space_id]);

  const promptContextMessages = useMemo(
    () =>
      messages.map((message) => {
        const author = messageAuthor(message.envelope);
        return {
          role: (author === COPY.you ? 'user' : 'assistant') as
            | 'user'
            | 'assistant',
          content: bubbleText(message.envelope),
          timestamp: null,
        };
      }),
    [messages]
  );

  const { isEnhancingPrompt, handleEnhancePrompt } =
    useSessionComposerPromptEnhancement({
      draftPrompt: draft,
      sessionId: selected?.space_id ?? null,
      workspaceId: workspace || null,
      contextMessages: promptContextMessages,
      applyEnhancedPrompt: restoreDraft,
      setFollowUpError: (message) => setError(message ?? ''),
    });

  const handleRemoveAttachedImage = useCallback((id: string) => {
    setAttachedImages((prev) => {
      const target = prev.find((item) => item.id === id);
      if (target) {
        revokeComposerImagePreviewUrl(target);
      }
      return prev.filter((item) => item.id !== id);
    });
  }, []);

  const handleAttachFiles = useCallback(
    async (files: File[]) => {
      if (files.length === 0) return;
      setError('');
      for (const file of files) {
        try {
          const prepared = await prepareImageFileForUpload(file);
          const response = workspace
            ? await imagesApi
                .uploadForAttempt(workspace, prepared)
                .catch(() => imagesApi.upload(prepared))
            : await imagesApi.upload(prepared);
          const nextAttachment = createUploadedImageAttachment(
            response,
            URL.createObjectURL(prepared)
          );
          setAttachedImages((prev) => [...prev, nextAttachment]);
        } catch (cause) {
          setError(surfaceErrorCopy(cause));
        }
      }
    },
    [setError, workspace]
  );

  const handleComposerFileSelect = useCallback(
    (event: ChangeEvent<HTMLInputElement>) => {
      const files = Array.from(event.target.files ?? []);
      event.target.value = '';
      if (files.length === 0) return;
      void handleAttachFiles(files);
    },
    [handleAttachFiles]
  );

  const handleQuoteSelection = useCallback((selectedText: string) => {
    const trimmed = selectedText.trim();
    if (!trimmed) return;
    requestComposerTokenInsert({
      value: formatQuoteToken(trimmed),
      label: quoteTokenChipLabel(trimmed),
      conversationId: 'collaboration-space-composer',
    });
  }, []);

  const handleAddSelectionToCollection = useCallback(
    async (selectedText: string) => {
      const trimmed = selectedText.trim();
      if (
        !trimmed ||
        !selected ||
        selected.space_id === VIRTUAL_DEFAULT_SPACE_ID
      ) {
        return;
      }
      try {
        await collaborationCall('collaboration', 'space.addCollectionItem', {
          spaceId: selected.space_id,
          projectId: projectContext?.projectId ?? undefined,
          kind: 'text',
          content: trimmed,
          creatorNickname: 'User',
        });
        toast.success(i18n.t('panels:ui.collabPage.addedToGroupSaved'));
        openSpaceCollectionTab(selected.space_id, selected.name);
      } catch (cause) {
        setError(surfaceErrorCopy(cause));
      }
    },
    [openSpaceCollectionTab, projectContext?.projectId, selected, setError]
  );

  const handleTriggerAtMember = useCallback(() => {
    const nextValue = draft.endsWith('@')
      ? draft
      : draft.length > 0 && !/\s$/.test(draft)
        ? `${draft} @`
        : `${draft}@`;
    setDraft(nextValue);
    replaceDraftRef.current?.(nextValue);

    const root = composerContainerRef.current;
    const editable = root?.querySelector<HTMLDivElement>(
      '[contenteditable="true"], [contenteditable="false"][role="combobox"]'
    );
    if (!editable) return;
    editable.focus();

    let lastTextNode: Text | null = null;
    const walker = document.createTreeWalker(editable, NodeFilter.SHOW_TEXT);
    let current = walker.nextNode();
    while (current) {
      lastTextNode = current as Text;
      current = walker.nextNode();
    }
    if (!lastTextNode || !(lastTextNode.textContent ?? '').endsWith('@')) {
      const suffix =
        editable.textContent &&
        !editable.textContent.endsWith('@') &&
        !/\s$/.test(editable.textContent)
          ? ' @'
          : !editable.textContent?.endsWith('@')
            ? '@'
            : '';
      if (suffix) {
        if (lastTextNode) {
          lastTextNode.textContent = `${lastTextNode.textContent ?? ''}${suffix}`;
        } else {
          lastTextNode = document.createTextNode(nextValue || '@');
          editable.appendChild(lastTextNode);
        }
      }
    }
    if (lastTextNode) {
      const selection = window.getSelection();
      if (selection) {
        const range = document.createRange();
        const offset = (lastTextNode.textContent ?? '').length;
        range.setStart(lastTextNode, offset);
        range.collapse(true);
        selection.removeAllRanges();
        selection.addRange(range);
      }
    }
    editable.dispatchEvent(new Event('input', { bubbles: true }));
  }, [composerContainerRef, draft, replaceDraftRef]);

  const insertMemberMention = useCallback((nickname: string) => {
    const name = nickname.trim();
    if (!name) return;
    requestComposerTokenInsert({
      value: `@${name}`,
      label: name,
      conversationId: 'collaboration-space-composer',
    });
  }, []);

  const openMessageBubbleMenu = (
    event: React.MouseEvent,
    message: SpaceMessage
  ) => {
    event.preventDefault();
    event.stopPropagation();
    const id = stableSpaceMessageId(message);
    const text = bubbleText(message.envelope);
    setContactMenu(null);
    setMessageMenu({
      x: event.clientX,
      y: event.clientY,
      items: buildMessageBubbleMenuItems({
        canCopyRequestId: Boolean(id),
        onReact: (emoji) => {
          void (async () => {
            const spaceId = directThreadRef.current || selectedIdRef.current;
            if (!id || !spaceId) return;
            const current = reactionsFromUnknown(message.envelope.reactions);
            const optimistic = toggleSpaceReaction(current, emoji);
            setThreadMessagesFor(spaceId, (msgs) =>
              msgs.map((item) =>
                item.seq === message.seq
                  ? {
                      ...item,
                      envelope: {
                        ...item.envelope,
                        reactions: optimistic,
                      },
                    }
                  : item
              )
            );
            try {
              const reactions = await reactToSpaceMessage(
                collaborationCall,
                spaceId,
                id,
                emoji
              );
              setThreadMessagesFor(spaceId, (msgs) =>
                msgs.map((item) =>
                  item.seq === message.seq
                    ? {
                        ...item,
                        envelope: { ...item.envelope, reactions },
                      }
                    : item
                )
              );
            } catch (cause) {
              setThreadMessagesFor(spaceId, (msgs) =>
                msgs.map((item) =>
                  item.seq === message.seq
                    ? {
                        ...item,
                        envelope: {
                          ...item.envelope,
                          reactions: current,
                        },
                      }
                    : item
                )
              );
              setError(surfaceErrorCopy(cause));
            }
          })();
        },
        onReply: () => {
          if (!id) return;
          setReplyingTo({ id, text });
        },
        onCopy: () => {
          void writeClipboardViaBridge(text);
        },
        onCopyRequestId: () => {
          if (!id) return;
          void writeClipboardViaBridge(id);
        },
        onSaveToCollection: text.trim()
          ? () => {
              void (async () => {
                const spaceId =
                  directThreadRef.current || selectedIdRef.current;
                if (!spaceId || !text.trim()) return;
                try {
                  await collaborationCall(
                    'collaboration',
                    'space.addCollectionItem',
                    {
                      spaceId,
                      projectId: projectContext?.projectId ?? undefined,
                      kind: 'text',
                      content: text.trim(),
                      creatorNickname: 'User',
                    }
                  );
                  toast.success(
                    i18n.t('panels:ui.collabPage.addedToGroupSaved')
                  );
                } catch (cause) {
                  setError(surfaceErrorCopy(cause));
                }
              })();
            }
          : undefined,
        onDistillMemory: text.trim()
          ? () => {
              void (async () => {
                const spaceId =
                  directThreadRef.current || selectedIdRef.current;
                if (!spaceId || !text.trim()) return;
                try {
                  await collaborationCall(
                    'collaboration',
                    'space.memory.distillMessage',
                    {
                      spaceId,
                      content: text.trim(),
                    }
                  );
                  toast.success('已提炼为空间长期记忆');
                } catch (cause) {
                  setError(surfaceErrorCopy(cause));
                }
              })();
            }
          : undefined,
      }),
    });
  };

  const openMemberAvatarMenu = (
    event: React.MouseEvent,
    member: SpaceMember,
    name: string,
    color: string,
    avatar?: MemberBotAvatarConfig
  ) => {
    event.preventDefault();
    event.stopPropagation();
    const resolvedAvatar =
      avatar ?? getMemberAvatar(member.conversation_id ?? undefined, name);
    setContactMenu(null);
    setMessageMenu({
      x: event.clientX,
      y: event.clientY,
      items: buildMemberAvatarMenuItems({
        nickname: name,
        color,
        avatar: resolvedAvatar,
        onMention: () => insertMemberMention(name),
        onOpenPrivateChat: () => {
          openPrivateChat(selectedIdRef.current, member);
        },
        onOpenSession: () => {
          selectMemberForPreview(selectedIdRef.current, member);
        },
      }),
    });
  };

  const send = async (rawText: string) => {
    const sendingAttachments = attachedImagesRef.current;
    const content = buildCollaborationSendContent(rawText, sendingAttachments);
    const textPart = rawText.replace(/\u00a0/g, ' ').trim();
    if (!selected || !content || sending || isBotSessionLoading) return;
    const unmatchedMentions =
      !directThreadRef.current && textPart
        ? strayMentions(textPart, allWorkspaceMembers)
        : [];
    if (unmatchedMentions.length > 0) {
      restoreDraft(rawText);
      setError(strayMentionError(unmatchedMentions));
      return;
    }
    const sendingSelectedId = selectedIdRef.current;
    const sendingDirectThreadId = directThreadRef.current;
    const beforeSend = beginCollaborationComposerSend(sendingAttachments);
    sentAttachmentsRef.current = beforeSend.sentAttachments;
    setDraft(beforeSend.message);
    replaceDraftRef.current?.('');
    setAttachedImages(beforeSend.attachments);
    const restoreComposer = () => {
      if (
        selectedIdRef.current !== sendingSelectedId ||
        directThreadRef.current !== sendingDirectThreadId
      ) {
        revokeCollaborationSendAttachments(sentAttachmentsRef.current);
        sentAttachmentsRef.current = [];
        return;
      }
      restoreDraft(rawText);
      setAttachedImages((current) => {
        const restored = restoreCollaborationComposerAfterSendFailure({
          currentAttachments: current,
          sentAttachments: sentAttachmentsRef.current,
        });
        sentAttachmentsRef.current = [];
        return restored;
      });
    };
    const replyTargetId = replyingTo?.id;
    const finishSuccessfulSend = () => {
      revokeCollaborationSendAttachments(sentAttachmentsRef.current);
      sentAttachmentsRef.current = [];
      setError('');
      setOperationId(crypto.randomUUID());
      setReplyingTo(null);
    };
    followThreadBottomRef.current = true;
    setIsAtThreadBottom(true);
    setSending(true);
    try {
      if (editingSpaceMessageId) {
        const targetId = editingSpaceMessageId;
        const spaceId = selected.space_id;
        const updated = await collaborationCall<{
          scheduled?: ScheduledSpaceMessage | null;
        }>('collaboration', 'space.updateScheduledMessage', {
          spaceId,
          id: targetId,
          content,
        });
        setScheduledMessages((current) =>
          current.map((item) => {
            const itemId = item.id ?? item.delayed_input_id;
            if (itemId !== targetId) return item;
            return updated?.scheduled
              ? { ...item, ...updated.scheduled }
              : { ...item, content };
          })
        );
        setEditingSpaceMessageId(null);
        finishSuccessfulSend();
        return;
      }
      const directThreadId =
        directThreadRef.current ||
        (selected.space_id.startsWith('direct:') ? selected.space_id : null);
      if (directThreadId) {
        // Queueing is immediate; listMessages may lag one round-trip, so keep
        // an optimistic bubble until operationId/content matches.
        const op = operationId;
        setPendingDirectMessages((current) => [
          ...current.filter((item) => item.operationId !== op),
          {
            operationId: op,
            threadId: directThreadId,
            content,
            createdAt: Date.now(),
          },
        ]);
        try {
          const currentDmNick = String(visibleRoster[0]?.nickname ?? '').trim();
          const mentionTargets = postRecipients(
            textPart || content,
            allWorkspaceMembers
          ).filter((nick) => nick !== currentDmNick);
          await postDirectMessage(
            collaborationCall,
            directThreadId,
            content,
            op,
            mentionTargets,
            replyTargetId
          );
        } catch (cause) {
          setPendingDirectMessages((current) =>
            current.filter((item) => item.operationId !== op)
          );
          throw cause;
        }
        finishSuccessfulSend();
        void loadConversations();
        void refreshSidebar();
        const existingDmCount =
          queryClient.getQueryData<ThreadMessagesPage>(
            collabQueryKeys.thread(directThreadId)
          )?.messages?.length ?? 0;
        const page = await loadDirectMessages<SpaceMessage>(
          collaborationCall,
          directThreadId,
          undefined,
          existingDmCount > 0 ? { limit: 60 } : undefined
        );
        if (page) {
          applyDirectMessages(
            directThreadId,
            page.messages,
            existingDmCount > 0
          );
        }
        return;
      }
      const recipients = postRecipients(
        textPart || content,
        allWorkspaceMembers
      );
      const op = operationId;
      const spaceId = selected.space_id;
      const baseMessages =
        queryClient.getQueryData<ThreadMessagesPage>(
          collabQueryKeys.thread(spaceId)
        )?.messages ?? messagesRef.current;
      setPendingDirectMessages((current) => [
        ...current.filter((item) => item.operationId !== op),
        {
          operationId: op,
          threadId: spaceId,
          content,
          createdAt: Date.now(),
        },
      ]);
      let posted: {
        seq?: number;
        receipts?: DeliveryReceipt[];
      };
      try {
        posted = await collaborationCall<{
          seq?: number;
          receipts?: DeliveryReceipt[];
        }>('collaboration', 'space.post', {
          spaceId,
          content,
          to: recipients,
          operationId: op,
          ...(replyTargetId ? { inReplyTo: replyTargetId } : {}),
        });
      } catch (cause) {
        setPendingDirectMessages((current) =>
          current.filter((item) => item.operationId !== op)
        );
        throw cause;
      }
      const nextSeq =
        typeof posted.seq === 'number' && Number.isInteger(posted.seq)
          ? posted.seq
          : latestMessageSeq(baseMessages) + 1;
      const optimisticMessage: SpaceMessage = {
        seq: nextSeq,
        envelope: {
          sender: 'Person',
          content,
          ...(recipients.length > 0 ? { to: recipients } : {}),
        },
      };
      setThreadMessagesFor(spaceId, (current) =>
        mergeSpaceMessages(current, [optimisticMessage])
      );
      setPendingDirectMessages((current) =>
        current.filter((item) => item.operationId !== op)
      );
      if (Array.isArray(posted.receipts) && posted.receipts.length > 0) {
        setReceiptsBySeq((current) => ({
          ...current,
          [nextSeq]: posted.receipts ?? [],
        }));
      }
      const failure = deliveryFailureCopy(posted.receipts);
      if (failure) {
        restoreComposer();
        setError(failure);
        return;
      }
      finishSuccessfulSend();
      void loadConversations();
      const currentTargetMessages =
        queryClient.getQueryData<ThreadMessagesPage>(
          collabQueryKeys.thread(spaceId)
        )?.messages ?? [optimisticMessage];
      const sinceSeq = latestMessageSeq(currentTargetMessages);
      const messagePage = await collaborationCall<{
        messages?: SpaceMessage[];
        scheduled?: ScheduledSpaceMessage[];
      }>(
        'collaboration',
        'space.listMessages',
        sinceSeq > 0
          ? { spaceId, sinceSeq }
          : { spaceId, latest: true, limit: 200 }
      );
      if (Array.isArray(messagePage.scheduled)) {
        setThreadScheduledFor(spaceId, messagePage.scheduled);
      }
      const incoming = messagePage.messages ?? [];
      setPendingDirectMessages((current) =>
        reconcilePendingDirectMessages(current, incoming)
      );
      setThreadMessagesFor(spaceId, (current) =>
        sinceSeq > 0
          ? mergeSpaceMessages(current, incoming)
          : mergeSpaceMessages([optimisticMessage], incoming)
      );
    } catch (cause) {
      restoreComposer();
      setError(surfaceErrorCopy(cause));
    } finally {
      setSending(false);
    }
  };

  const clearDelayedMemberCloseTimeout = useCallback(() => {
    if (delayedMemberCloseTimeoutRef.current !== null) {
      window.clearTimeout(delayedMemberCloseTimeoutRef.current);
      delayedMemberCloseTimeoutRef.current = null;
    }
  }, []);

  const openDelayedMemberPopover = useCallback(
    (memberKey: string) => {
      clearDelayedMemberCloseTimeout();
      setHoveredDelayedMemberKey(memberKey);
    },
    [clearDelayedMemberCloseTimeout]
  );

  const scheduleCloseDelayedMemberPopover = useCallback(() => {
    clearDelayedMemberCloseTimeout();
    delayedMemberCloseTimeoutRef.current = window.setTimeout(() => {
      setHoveredDelayedMemberKey(null);
      delayedMemberCloseTimeoutRef.current = null;
    }, 150);
  }, [clearDelayedMemberCloseTimeout]);

  useEffect(
    () => () => {
      clearDelayedMemberCloseTimeout();
    },
    [clearDelayedMemberCloseTimeout]
  );

  const userDelayedSpaceMessages = useMemo<QueuedMessage[]>(
    () =>
      scheduledMessages
        .filter((item) => {
          const status = item.status ?? 'scheduled';
          const senderConv = item.caller_id ?? item.sender_conversation_id;
          const senderNick = item.nickname ?? item.sender_nickname;
          return (
            status === 'scheduled' &&
            !senderConv &&
            (!senderNick || senderNick === 'user')
          );
        })
        .map((item) => {
          const itemId = item.id ?? item.delayed_input_id ?? '';
          return {
            id: itemId,
            session_id: selected?.space_id ?? '',
            operationId: itemId,
            revision: 1n,
            sortKey: 1n,
            status: 'scheduled',
            deliverAt: item.deliver_at,
            data: {
              message: item.content,
              agentMessage: item.content,
              images: [],
              pluginActions: [],
            },
            executorProfileId: { executor: 'CLAUDE_CODE' },
            created_at: item.created_at,
            updated_at: item.updated_at ?? item.created_at,
          };
        }),
    [scheduledMessages, selected?.space_id]
  );

  const handleEditSpaceQueuedMessage = useCallback(
    (message: QueuedMessage) => {
      setEditingSpaceMessageId(message.id);
      restoreDraft(message.data.message);
    },
    [restoreDraft]
  );

  const handleCancelEditSpaceQueuedMessage = useCallback(() => {
    setEditingSpaceMessageId(null);
    restoreDraft('');
  }, [restoreDraft]);

  const handleDeleteSpaceQueuedMessage = useCallback(
    async (message: QueuedMessage) => {
      if (!selected) return;
      setScheduledMessages((current) =>
        current.filter(
          (item) => (item.id ?? item.delayed_input_id) !== message.id
        )
      );
      try {
        await collaborationCall(
          'collaboration',
          'space.cancelScheduledMessage',
          {
            spaceId: selected.space_id,
            id: message.id,
          }
        );
      } catch (cause) {
        setError(surfaceErrorCopy(cause));
      }
      if (editingSpaceMessageId === message.id) {
        setEditingSpaceMessageId(null);
        restoreDraft('');
      }
    },
    [
      editingSpaceMessageId,
      restoreDraft,
      selected,
      setError,
      setScheduledMessages,
    ]
  );

  const handleDelaySpaceQueuedMessage = useCallback(
    async (message: QueuedMessage, delaySeconds: number) => {
      if (!selected || delaySeconds <= 0) return;
      try {
        const recipients = postRecipients(
          message.data.message,
          allWorkspaceMembers
        );
        const posted = await collaborationCall<{
          message_id?: string;
          scheduled?: ScheduledSpaceMessage;
        }>('collaboration', 'space.post', {
          spaceId: selected.space_id,
          content: message.data.message,
          to: recipients,
          delaySeconds,
          operationId: crypto.randomUUID(),
        });
        if (posted?.scheduled) {
          const postedId =
            posted.scheduled.id ?? posted.scheduled.delayed_input_id;
          setScheduledMessages((current) => [
            ...current.filter(
              (item) => (item.id ?? item.delayed_input_id) !== postedId
            ),
            posted.scheduled!,
          ]);
        } else {
          const page = await collaborationCall<{
            scheduled?: ScheduledSpaceMessage[];
          }>('collaboration', 'space.listScheduledMessages', {
            spaceId: selected.space_id,
          });
          if (Array.isArray(page?.scheduled)) {
            setScheduledMessages(page.scheduled);
          }
        }
      } catch (cause) {
        setError(surfaceErrorCopy(cause));
      }
    },
    [allWorkspaceMembers, selected, setError, setScheduledMessages]
  );

  return {
    draft,
    setDraft,
    draftRef,
    composerDraftsRef,
    activeDraftKeyRef,
    attachedImages,
    setAttachedImages,
    attachedImagesRef,
    operationId,
    setOperationId,
    sending,
    setSending,
    editingSpaceMessageId,
    setEditingSpaceMessageId,
    hoveredDelayedMemberKey,
    setHoveredDelayedMemberKey,
    delayedMemberCloseTimeoutRef,
    messageMenu,
    setMessageMenu,
    replyingTo,
    setReplyingTo,
    restoreDraft,
    warmupCooldownRef,
    promptContextMessages,
    isEnhancingPrompt,
    handleEnhancePrompt,
    handleRemoveAttachedImage,
    handleAttachFiles,
    handleComposerFileSelect,
    handleQuoteSelection,
    handleAddSelectionToCollection,
    handleTriggerAtMember,
    insertMemberMention,
    openMessageBubbleMenu,
    openMemberAvatarMenu,
    send,
    clearDelayedMemberCloseTimeout,
    openDelayedMemberPopover,
    scheduleCloseDelayedMemberPopover,
    userDelayedSpaceMessages,
    handleEditSpaceQueuedMessage,
    handleCancelEditSpaceQueuedMessage,
    handleDeleteSpaceQueuedMessage,
    handleDelaySpaceQueuedMessage,
  };
}
