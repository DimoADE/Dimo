import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { type IDockviewPanelProps } from 'dockview-react';
import '@/components/previews/markdownFileProse.css';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import { cn } from '@/lib/utils';
import { joinLocalPath } from '@/utils/displayPath';
import {
  clearCurrentDraggedFileReference,
  getCurrentDraggedFileReference,
} from '@/utils/fileReferenceDrag';
import {
  FILE_REFERENCE_DRAG_MIME,
  parseFileReferencePayload,
} from '@/utils/fileReferences';
import { attachmentPreviewKind } from '@/utils/mediaAttachments';

import {
  collaborationCall,
  listenCollaborationSpaceChanged,
} from './collaborationApi';
import {
  MemberBotAvatar,
  deriveMemberBotAvatar,
  resolveMemberBotAvatar,
  type MemberBotAvatarConfig,
} from './MemberBotAvatar';
import { AssistantDetailsCustomizeTab } from './AssistantDetailsCustomizeTab';
import { AssistantDetailsSessionTab } from './AssistantDetailsSessionTab';
import { AssistantDetailsTasksTab } from './AssistantDetailsTasksTab';
import { GroupAvatar } from './GroupAvatar';
import {
  COLLABORATION_MEMBERS_CHANGED_EVENT,
  GroupDetailsMembersTab,
} from './GroupDetailsMembersTab';
import { GroupDetailsUsageTab } from './GroupDetailsUsageTab';
import { copySpaceCollectionItem } from './copySpaceCollectionItem';
import {
  COPY,
  SPACE_TAG_PRESETS,
  agentRoster,
  displayName,
  parseSpaceChangedEvent,
  readSpaceTags,
  surfaceErrorCopy,
  type SpaceMember,
} from './spaceModel';
import i18n from '@/i18n';

import {
  COLLECTION_POLL_MS,
  SPACE_COLLECTION_MAX_BYTES,
  fileToBase64,
  type SpaceCollectionItemRecord,
  type SpaceCollectionPanelParams,
  type SpaceMemoryFactRecord,
  type SpaceMemoryJournalRecord,
  type SpaceMemorySummaryCard,
  type SpaceMemoryTopicRecord,
  type SpaceMemoryViewPayload,
} from './CollaborationSpaceCollectionParts';
import { CollaborationSpaceAssetsTab } from './CollaborationSpaceAssetsTab';

export {
  CollaborationSpaceIcon,
  SPACE_COLLECTION_MAX_BYTES,
  SpaceCollectionImagePreview,
  fileToBase64,
  formatCollectionTime,
  spaceCollectionPreviewPanelId,
  type SpaceCollectionItemRecord,
  type SpaceCollectionPanelParams,
  type SpaceCollectionReadRecord,
  type SpaceMemoryFactRecord,
  type SpaceMemoryJournalRecord,
  type SpaceMemorySummaryCard,
  type SpaceMemorySummarySection,
  type SpaceMemoryTopicRecord,
  type SpaceMemoryViewPayload,
} from './CollaborationSpaceCollectionParts';

export function CollaborationSpaceCollectionDockviewPanel(
  props: IDockviewPanelProps<SpaceCollectionPanelParams>
) {
  const {
    spaceId,
    spaceName,
    spaceAvatars: paramSpaceAvatars,
    tagColorId: paramTagColorId,
    projectId,
    workspacePath,
    workspaceId,
    variant = 'group',
    memberId,
    conversationId,
    memberAvatar,
    initialTab,
    initialTaskCreateKind,
    navigationNonce,
    originThreadId,
  } = props.params;
  const isAssistant = variant === 'assistant';
  const [detailsTab, setDetailsTab] = useState<
    'details' | 'collection' | 'tasks' | 'members' | 'customize'
  >(initialTab ?? (isAssistant ? 'details' : 'members'));
  const [pendingTaskCreate, setPendingTaskCreate] = useState<{
    kind: 'event' | 'schedule';
    nonce: number;
  } | null>(() =>
    initialTaskCreateKind
      ? { kind: initialTaskCreateKind, nonce: navigationNonce ?? 0 }
      : null
  );
  useEffect(() => {
    if (initialTab) {
      setDetailsTab(initialTab);
    }
    if (initialTaskCreateKind) {
      setPendingTaskCreate({
        kind: initialTaskCreateKind,
        nonce: navigationNonce ?? Date.now(),
      });
    }
  }, [initialTab, initialTaskCreateKind, navigationNonce]);
  const [heroName, setHeroName] = useState(spaceName ?? '');
  const [heroAvatar, setHeroAvatar] = useState<MemberBotAvatarConfig | null>(
    memberAvatar ?? null
  );
  useEffect(() => {
    if (spaceName) setHeroName(spaceName);
  }, [spaceName]);
  useEffect(() => {
    if (memberAvatar) setHeroAvatar(memberAvatar);
  }, [memberAvatar]);
  const panelActions = useOptionalPanelActionsContext();
  const [items, setItems] = useState<SpaceCollectionItemRecord[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [addFormOpen, setAddFormOpen] = useState(false);
  const [textName, setTextName] = useState('');
  const [textContent, setTextContent] = useState('');
  const [noteInput, setNoteInput] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [isDragOver, setIsDragOver] = useState(false);
  const [collapsedItemIds, setCollapsedItemIds] = useState<Set<string>>(
    () => new Set()
  );
  const [expandedReadItemIds, setExpandedReadItemIds] = useState<Set<string>>(
    () => new Set()
  );
  const [editingNoteItemId, setEditingNoteItemId] = useState<string | null>(
    null
  );
  const [selectedItemId, setSelectedItemId] = useState<string | null>(null);
  const [batchDeleteMode, setBatchDeleteMode] = useState(false);
  const [selectedItemIds, setSelectedItemIds] = useState<Set<string>>(
    () => new Set()
  );
  const [spaceMembers, setSpaceMembers] = useState<SpaceMember[]>([]);
  const [editingNoteDraft, setEditingNoteDraft] = useState('');
  const [savingNoteItemId, setSavingNoteItemId] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [liveSpaceAvatars, setLiveSpaceAvatars] = useState<
    MemberBotAvatarConfig[] | null
  >(null);

  // Unified Assets state (memory | topics | collection)
  const [assetTab, setAssetTab] = useState<'memory' | 'topics' | 'collection'>(
    'memory'
  );
  const [showJournal, setShowJournal] = useState(false);
  const [memorySummary, setMemorySummary] =
    useState<SpaceMemorySummaryCard | null>(null);
  const [memoryFacts, setMemoryFacts] = useState<SpaceMemoryFactRecord[]>([]);
  const [memoryTopics, setMemoryTopics] = useState<SpaceMemoryTopicRecord[]>(
    []
  );
  const [memoryJournal, setMemoryJournal] = useState<
    SpaceMemoryJournalRecord[]
  >([]);
  const [excludedCollectionIds, setExcludedCollectionIds] = useState<string[]>(
    []
  );
  const [addFactOpen, setAddFactOpen] = useState(false);
  const [newFactContent, setNewFactContent] = useState('');
  const [newFactScope, setNewFactScope] = useState<string>(
    isAssistant ? 'private' : 'thread'
  );
  const [editingFactId, setEditingFactId] = useState<number | null>(null);
  const [editingFactDraft, setEditingFactDraft] = useState('');
  const [addTopicOpen, setAddTopicOpen] = useState(false);
  const [topicSlugInput, setTopicSlugInput] = useState('');
  const [topicTitleInput, setTopicTitleInput] = useState('');
  const [topicContentInput, setTopicContentInput] = useState('');
  const [expandedTopicSlugs, setExpandedTopicSlugs] = useState<Set<string>>(
    () => new Set()
  );

  const spaceTagPreset = useMemo(() => {
    const colorId = paramTagColorId ?? readSpaceTags()[spaceId]?.colorId;
    return colorId
      ? SPACE_TAG_PRESETS.find((preset) => preset.id === colorId)
      : undefined;
  }, [paramTagColorId, spaceId]);

  const getAvatar = useCallback(
    (
      cid?: string | null,
      nickname?: string,
      identityMemberId?: string | null
    ): MemberBotAvatarConfig =>
      resolveMemberBotAvatar({
        conversationId: cid,
        nickname,
        identityMemberId,
      }),
    []
  );

  const refreshHeroAvatars = useCallback(async () => {
    if (isAssistant || !spaceId) return;
    try {
      const page = await collaborationCall<{ members?: SpaceMember[] }>(
        'collaboration',
        'space.listMembers',
        { spaceId }
      );
      const roster = agentRoster(page.members ?? []);
      setSpaceMembers(roster);
      setLiveSpaceAvatars(
        roster.map((member) =>
          getAvatar(
            member.conversation_id ?? undefined,
            displayName(member),
            member.identity_member_id
          )
        )
      );
    } catch {
      // Keep the last known avatars from params or a previous successful load.
    }
  }, [getAvatar, isAssistant, spaceId]);

  useEffect(() => {
    void refreshHeroAvatars();
  }, [refreshHeroAvatars]);

  useEffect(() => {
    const onMembersChanged = (event: Event) => {
      const detail = (event as CustomEvent<{ spaceId?: string }>).detail;
      if (detail?.spaceId && detail.spaceId !== spaceId) return;
      void refreshHeroAvatars();
    };
    window.addEventListener(
      COLLABORATION_MEMBERS_CHANGED_EVENT,
      onMembersChanged
    );
    return () => {
      window.removeEventListener(
        COLLABORATION_MEMBERS_CHANGED_EVENT,
        onMembersChanged
      );
    };
  }, [refreshHeroAvatars, spaceId]);

  const resolvedSpaceAvatars = useMemo(() => {
    if (liveSpaceAvatars !== null) return liveSpaceAvatars;
    if (paramSpaceAvatars && paramSpaceAvatars.length > 0) {
      return paramSpaceAvatars;
    }
    return [deriveMemberBotAvatar(spaceId || spaceName || 'space')];
  }, [liveSpaceAvatars, paramSpaceAvatars, spaceId, spaceName]);

  const applyMemoryViewPayload = useCallback(
    (view: SpaceMemoryViewPayload | null | undefined) => {
      if (!view || typeof view !== 'object') return;
      if (view.summary) setMemorySummary(view.summary);
      if (Array.isArray(view.facts)) setMemoryFacts(view.facts);
      if (Array.isArray(view.topics)) setMemoryTopics(view.topics);
      if (Array.isArray(view.journal)) setMemoryJournal(view.journal);
      const excluded =
        view.excludedCollectionIds ?? view.excluded_collection_ids;
      if (Array.isArray(excluded)) setExcludedCollectionIds(excluded);
    },
    []
  );

  const loadMemory = useCallback(async () => {
    if (!spaceId) return;
    try {
      const view = await collaborationCall<SpaceMemoryViewPayload>(
        'collaboration',
        'space.memory.view',
        {
          spaceId,
          memberId: memberId || undefined,
        }
      );
      applyMemoryViewPayload(view);
    } catch {
      // Silently ignore when backend / test mock does not implement space.memory.view
    }
  }, [applyMemoryViewPayload, memberId, spaceId]);

  const loadCollection = useCallback(async () => {
    if (!spaceId) return;
    try {
      const response = await collaborationCall<{
        items?: SpaceCollectionItemRecord[];
      }>('collaboration', 'space.listCollection', { spaceId });
      setItems(response?.items ?? []);
    } catch (cause) {
      setError(surfaceErrorCopy(cause));
    } finally {
      setLoading(false);
    }
  }, [spaceId]);

  useEffect(() => {
    setLoading(true);
    void loadCollection();
    void loadMemory();
  }, [loadCollection, loadMemory]);

  useEffect(() => {
    if (detailsTab !== 'collection' || !spaceId) return;
    const timer = window.setInterval(() => {
      if (
        typeof document !== 'undefined' &&
        document.visibilityState === 'hidden'
      ) {
        return;
      }
      void loadCollection();
      void loadMemory();
    }, COLLECTION_POLL_MS);
    return () => window.clearInterval(timer);
  }, [detailsTab, loadCollection, loadMemory, spaceId]);

  useEffect(() => {
    if (!spaceId) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    void listenCollaborationSpaceChanged((payload) => {
      const event = parseSpaceChangedEvent(payload);
      if (!active || !event || event.spaceId !== spaceId) return;
      void loadCollection();
      void loadMemory();
    }).then((stop) => {
      if (!active) stop();
      else unlisten = stop;
    });
    return () => {
      active = false;
      unlisten?.();
    };
  }, [loadCollection, loadMemory, spaceId]);

  const toggleItemCollapsed = useCallback((itemId: string) => {
    setCollapsedItemIds((current) => {
      const next = new Set(current);
      if (next.has(itemId)) {
        next.delete(itemId);
      } else {
        next.add(itemId);
      }
      return next;
    });
  }, []);

  const toggleReadLog = useCallback((itemId: string) => {
    setExpandedReadItemIds((current) => {
      const next = new Set(current);
      if (next.has(itemId)) {
        next.delete(itemId);
      } else {
        next.add(itemId);
      }
      return next;
    });
  }, []);

  const toggleTopicExpanded = useCallback((topicSlug: string) => {
    setExpandedTopicSlugs((current) => {
      const next = new Set(current);
      if (next.has(topicSlug)) {
        next.delete(topicSlug);
      } else {
        next.add(topicSlug);
      }
      return next;
    });
  }, []);

  const handleSaveNote = useCallback(
    async (itemId: string, rawNote: string) => {
      if (!spaceId || !itemId || savingNoteItemId === itemId) return;
      const trimmedNote = rawNote.trim();
      setSavingNoteItemId(itemId);
      setError('');
      try {
        await collaborationCall('collaboration', 'space.updateCollectionItem', {
          spaceId,
          itemId,
          note: trimmedNote,
        });
        setItems((current) =>
          current.map((entry) =>
            entry.id === itemId ? { ...entry, note: trimmedNote } : entry
          )
        );
        setEditingNoteItemId(null);
        await Promise.all([loadCollection(), loadMemory()]);
      } catch (cause) {
        setError(surfaceErrorCopy(cause));
      } finally {
        setSavingNoteItemId(null);
      }
    },
    [loadCollection, loadMemory, savingNoteItemId, spaceId]
  );

  const handleToggleCollectionIndexed = useCallback(
    async (itemId: string) => {
      if (!spaceId || !itemId) return;
      try {
        const res = await collaborationCall<{
          excludedCollectionIds?: string[];
        }>('collaboration', 'space.memory.toggleCollectionIndex', {
          spaceId,
          memberId: memberId || undefined,
          itemId,
        });
        if (res && Array.isArray(res.excludedCollectionIds)) {
          setExcludedCollectionIds(res.excludedCollectionIds);
        }
        await loadMemory();
      } catch (cause) {
        setError(surfaceErrorCopy(cause));
      }
    },
    [loadMemory, memberId, spaceId]
  );

  const handleCopyItem = useCallback(
    async (item: SpaceCollectionItemRecord) => {
      try {
        await copySpaceCollectionItem(item);
      } catch (cause) {
        setError(surfaceErrorCopy(cause));
      }
    },
    []
  );

  const toggleItemSelected = useCallback((itemId: string) => {
    setSelectedItemIds((current) => {
      const next = new Set(current);
      if (next.has(itemId)) {
        next.delete(itemId);
      } else {
        next.add(itemId);
      }
      return next;
    });
  }, []);

  const handleDeleteItem = useCallback(
    async (itemId: string) => {
      if (!spaceId || !itemId || submitting) return;
      setSubmitting(true);
      setError('');
      try {
        await collaborationCall('collaboration', 'space.removeCollectionItem', {
          spaceId,
          itemId,
        });
        setItems((current) => current.filter((entry) => entry.id !== itemId));
        setSelectedItemId((current) => (current === itemId ? null : current));
        setSelectedItemIds((current) => {
          if (!current.has(itemId)) return current;
          const next = new Set(current);
          next.delete(itemId);
          return next;
        });
        await loadMemory();
      } catch (cause) {
        setError(surfaceErrorCopy(cause));
      } finally {
        setSubmitting(false);
      }
    },
    [loadMemory, spaceId, submitting]
  );

  const handleDeleteSelectedItems = useCallback(async () => {
    if (!spaceId || submitting || selectedItemIds.size === 0) return;
    const idsToDelete = Array.from(selectedItemIds);
    setSubmitting(true);
    setError('');
    try {
      for (const itemId of idsToDelete) {
        await collaborationCall('collaboration', 'space.removeCollectionItem', {
          spaceId,
          itemId,
        });
      }
      const deletedSet = new Set(idsToDelete);
      setItems((current) =>
        current.filter((entry) => !deletedSet.has(entry.id))
      );
      setSelectedItemIds(new Set());
      setSelectedItemId((current) =>
        current && deletedSet.has(current) ? null : current
      );
      setBatchDeleteMode(false);
      await loadMemory();
    } catch (cause) {
      setError(surfaceErrorCopy(cause));
    } finally {
      setSubmitting(false);
    }
  }, [loadMemory, selectedItemIds, spaceId, submitting]);

  const handleAddTextSubmit = async () => {
    const trimmed = textContent.trim();
    if (!trimmed || !spaceId || submitting) return;
    setSubmitting(true);
    setError('');
    try {
      await collaborationCall('collaboration', 'space.addCollectionItem', {
        spaceId,
        projectId: projectId || undefined,
        kind: 'text',
        name: textName.trim() || undefined,
        content: trimmed,
        note: noteInput.trim() || undefined,
        creatorNickname: 'User',
      });
      setTextName('');
      setTextContent('');
      setNoteInput('');
      setAddFormOpen(false);
      await Promise.all([loadCollection(), loadMemory()]);
    } catch (cause) {
      setError(surfaceErrorCopy(cause));
    } finally {
      setSubmitting(false);
    }
  };

  const handleAddFactSubmit = async () => {
    const trimmed = newFactContent.trim();
    if (!trimmed || !spaceId || submitting) return;
    setSubmitting(true);
    setError('');
    try {
      const res = await collaborationCall<{
        fact?: SpaceMemoryFactRecord;
        view?: SpaceMemoryViewPayload;
      }>('collaboration', 'space.memory.add', {
        spaceId,
        memberId: memberId || undefined,
        content: trimmed,
        scope: newFactScope,
      });
      if (res?.view) {
        applyMemoryViewPayload(res.view);
      } else {
        await loadMemory();
      }
      setNewFactContent('');
      setAddFactOpen(false);
    } catch (cause) {
      setError(surfaceErrorCopy(cause));
    } finally {
      setSubmitting(false);
    }
  };

  const handleSaveFactEdit = async (factId: number) => {
    const trimmed = editingFactDraft.trim();
    if (!trimmed || !spaceId || submitting) return;
    setSubmitting(true);
    setError('');
    try {
      await collaborationCall('collaboration', 'space.memory.update', {
        spaceId,
        memberId: memberId || undefined,
        factId,
        content: trimmed,
      });
      setEditingFactId(null);
      setEditingFactDraft('');
      await loadMemory();
    } catch (cause) {
      setError(surfaceErrorCopy(cause));
    } finally {
      setSubmitting(false);
    }
  };

  const handleDeleteFact = async (factId: number) => {
    if (!spaceId || submitting) return;
    setSubmitting(true);
    setError('');
    try {
      await collaborationCall('collaboration', 'space.memory.delete', {
        spaceId,
        memberId: memberId || undefined,
        factId,
      });
      setMemoryFacts((current) => current.filter((f) => f.id !== factId));
      await loadMemory();
    } catch (cause) {
      setError(surfaceErrorCopy(cause));
    } finally {
      setSubmitting(false);
    }
  };

  const handleAddTopicSubmit = async () => {
    const slug = topicSlugInput.trim();
    const body = topicContentInput.trim();
    if (!slug || !body || !spaceId || submitting) return;
    setSubmitting(true);
    setError('');
    try {
      await collaborationCall('collaboration', 'space.memory.writeTopic', {
        spaceId,
        memberId: memberId || undefined,
        topic: slug,
        title: topicTitleInput.trim() || undefined,
        content: body,
      });
      setTopicSlugInput('');
      setTopicTitleInput('');
      setTopicContentInput('');
      setAddTopicOpen(false);
      await loadMemory();
    } catch (cause) {
      setError(surfaceErrorCopy(cause));
    } finally {
      setSubmitting(false);
    }
  };

  const handleDeleteTopic = async (topicSlug: string) => {
    if (!spaceId || !topicSlug || submitting) return;
    setSubmitting(true);
    setError('');
    try {
      await collaborationCall('collaboration', 'space.memory.deleteTopic', {
        spaceId,
        memberId: memberId || undefined,
        topic: topicSlug,
      });
      setMemoryTopics((current) =>
        current.filter((t) => t.topic !== topicSlug)
      );
      await loadMemory();
    } catch (cause) {
      setError(surfaceErrorCopy(cause));
    } finally {
      setSubmitting(false);
    }
  };

  const handleAddFiles = useCallback(
    async (files: File[]) => {
      if (!spaceId || files.length === 0) return;
      setError('');
      for (const file of files) {
        if (file.size > SPACE_COLLECTION_MAX_BYTES) {
          setError(i18n.t('panels:ui.collection.fileMustBe200mbOr'));
          return;
        }
      }
      setSubmitting(true);
      try {
        for (const file of files) {
          const nativePath = (file as File & { path?: string }).path?.trim();
          const kind =
            file.type.startsWith('image/') ||
            attachmentPreviewKind(file.name, file.type) === 'image'
              ? 'image'
              : 'file';
          if (nativePath) {
            await collaborationCall(
              'collaboration',
              'space.addCollectionItem',
              {
                spaceId,
                projectId: projectId || undefined,
                kind,
                name: file.name,
                sourcePath: nativePath,
                mimeType: file.type || undefined,
                note: noteInput.trim() || undefined,
                creatorNickname: 'User',
              }
            );
          } else {
            const base64Data = await fileToBase64(file);
            await collaborationCall(
              'collaboration',
              'space.addCollectionItem',
              {
                spaceId,
                projectId: projectId || undefined,
                kind,
                name: file.name,
                base64Data,
                mimeType: file.type || undefined,
                note: noteInput.trim() || undefined,
                creatorNickname: 'User',
              }
            );
          }
        }
        await loadCollection();
        await loadMemory();
      } catch (cause) {
        setError(surfaceErrorCopy(cause));
      } finally {
        setSubmitting(false);
      }
    },
    [loadCollection, loadMemory, noteInput, projectId, spaceId]
  );

  const handleAddSourcePath = useCallback(
    async (fullPath: string, displayNameValue?: string) => {
      if (!spaceId || !fullPath) return;
      setSubmitting(true);
      setError('');
      try {
        const name =
          displayNameValue ||
          fullPath.replace(/\\/g, '/').split('/').filter(Boolean).pop() ||
          'file';
        const kind = attachmentPreviewKind(name) === 'image' ? 'image' : 'file';
        await collaborationCall('collaboration', 'space.addCollectionItem', {
          spaceId,
          projectId: projectId || undefined,
          kind,
          name,
          sourcePath: fullPath,
          note: noteInput.trim() || undefined,
          creatorNickname: 'User',
        });
        await loadCollection();
        await loadMemory();
      } catch (cause) {
        setError(surfaceErrorCopy(cause));
      } finally {
        setSubmitting(false);
      }
    },
    [loadCollection, loadMemory, noteInput, projectId, spaceId]
  );

  const charCount =
    memorySummary?.charCount ??
    memorySummary?.char_count ??
    memoryFacts.reduce((acc, f) => acc + f.content.length, 0);
  const budgetChars =
    memorySummary?.budgetChars ?? memorySummary?.budget_chars ?? 4000;
  const isNearBudget = charCount >= budgetChars * 0.85;

  return (
    <div
      className={cn(
        'collaboration-collection-panel',
        isDragOver && 'is-drag-over'
      )}
      data-testid="collaboration-space-collection-panel"
      onDragOver={(event) => {
        event.preventDefault();
        if (event.dataTransfer) {
          event.dataTransfer.dropEffect = 'copy';
        }
        if (!isDragOver) setIsDragOver(true);
      }}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
          setIsDragOver(false);
        }
      }}
      onDrop={(event) => {
        event.preventDefault();
        setIsDragOver(false);
        const droppedFiles = Array.from(event.dataTransfer?.files ?? []);
        if (droppedFiles.length > 0) {
          setAssetTab('collection');
          void handleAddFiles(droppedFiles);
          return;
        }
        const rawRef =
          event.dataTransfer?.getData(FILE_REFERENCE_DRAG_MIME) ?? '';
        const fileRef =
          parseFileReferencePayload(rawRef) ?? getCurrentDraggedFileReference();
        clearCurrentDraggedFileReference();
        if (fileRef && fileRef.kind === 'file' && workspacePath) {
          setAssetTab('collection');
          void handleAddSourcePath(
            joinLocalPath(workspacePath, fileRef.relativePath),
            fileRef.fileName
          );
        }
      }}
    >
      <div className="collaboration-group-details-hero">
        {isAssistant ? (
          <MemberBotAvatar
            config={
              heroAvatar ||
              memberAvatar ||
              resolvedSpaceAvatars[0] ||
              deriveMemberBotAvatar(spaceId || heroName || 'bot')
            }
            className="h-16 w-16"
          />
        ) : (
          <GroupAvatar
            avatars={resolvedSpaceAvatars}
            tagHue={spaceTagPreset?.hue}
            size={64}
            data-testid="collaboration-group-details-avatar"
          />
        )}
        {heroName || spaceName ? (
          <h2 className="collaboration-group-details-name">
            {heroName || spaceName}
          </h2>
        ) : null}
        <div
          className="collaboration-group-details-tabs"
          role="tablist"
          aria-label={
            isAssistant ? COPY.assistantDetailsButton : COPY.groupDetailsButton
          }
        >
          {(isAssistant
            ? ([
                ['details', COPY.assistantDetailsTab],
                ['collection', COPY.assistantCollectionTab],
                ['tasks', COPY.assistantTasksTab],
                ['customize', COPY.assistantCustomizeTab],
              ] as const)
            : ([
                ['details', COPY.groupDetailsTab],
                ['collection', COPY.groupCollectionTab],
                ['members', COPY.groupMembersTab],
              ] as const)
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={detailsTab === id}
              data-testid={`collaboration-group-details-tab-${id}`}
              className="collaboration-group-details-tab"
              onClick={() => {
                if (id !== 'tasks') {
                  setPendingTaskCreate(null);
                }
                setDetailsTab(id);
              }}
            >
              {label}
            </button>
          ))}
        </div>
      </div>

      {detailsTab === 'members' && !isAssistant ? (
        <GroupDetailsMembersTab
          spaceId={spaceId}
          workspaceId={workspaceId}
          getAvatar={getAvatar}
        />
      ) : null}

      {detailsTab === 'details' ? (
        isAssistant ? (
          <AssistantDetailsSessionTab
            conversationId={conversationId}
            workspaceId={workspaceId}
            threadId={spaceId}
            memberId={memberId}
            memberName={heroName || spaceName || ''}
          />
        ) : (
          <GroupDetailsUsageTab
            spaceId={spaceId}
            workspaceId={workspaceId}
            getAvatar={getAvatar}
          />
        )
      ) : null}

      {detailsTab === 'tasks' && isAssistant && memberId ? (
        <AssistantDetailsTasksTab
          memberId={memberId}
          botName={heroName || spaceName || ''}
          workspaceId={workspaceId}
          originThreadId={originThreadId ?? spaceId}
          initialCreateKind={pendingTaskCreate?.kind ?? null}
          createRequestNonce={pendingTaskCreate?.nonce}
        />
      ) : null}

      {detailsTab === 'customize' && isAssistant && memberId ? (
        <AssistantDetailsCustomizeTab
          memberId={memberId}
          conversationId={conversationId}
          initialName={heroName || spaceName || ''}
          initialAvatar={
            heroAvatar ||
            memberAvatar ||
            resolvedSpaceAvatars[0] ||
            deriveMemberBotAvatar(spaceId || 'bot')
          }
          onSaved={({ name, avatar }) => {
            setHeroName(name);
            setHeroAvatar(avatar);
            props.api.setTitle(COPY.assistantDetailsButton);
          }}
        />
      ) : null}

      <CollaborationSpaceAssetsTab
        addFactOpen={addFactOpen}
        addFormOpen={addFormOpen}
        addTopicOpen={addTopicOpen}
        assetTab={assetTab}
        batchDeleteMode={batchDeleteMode}
        budgetChars={budgetChars}
        charCount={charCount}
        collapsedItemIds={collapsedItemIds}
        detailsTab={detailsTab}
        editingFactDraft={editingFactDraft}
        editingFactId={editingFactId}
        editingNoteDraft={editingNoteDraft}
        editingNoteItemId={editingNoteItemId}
        error={error}
        excludedCollectionIds={excludedCollectionIds}
        expandedReadItemIds={expandedReadItemIds}
        expandedTopicSlugs={expandedTopicSlugs}
        fileInputRef={fileInputRef}
        getAvatar={getAvatar}
        handleAddFactSubmit={handleAddFactSubmit}
        handleAddFiles={handleAddFiles}
        handleAddTextSubmit={handleAddTextSubmit}
        handleAddTopicSubmit={handleAddTopicSubmit}
        handleCopyItem={handleCopyItem}
        handleDeleteFact={handleDeleteFact}
        handleDeleteItem={handleDeleteItem}
        handleDeleteSelectedItems={handleDeleteSelectedItems}
        handleDeleteTopic={handleDeleteTopic}
        handleSaveFactEdit={handleSaveFactEdit}
        handleSaveNote={handleSaveNote}
        handleToggleCollectionIndexed={handleToggleCollectionIndexed}
        isAssistant={isAssistant}
        isNearBudget={isNearBudget}
        items={items}
        loading={loading}
        memoryFacts={memoryFacts}
        memoryJournal={memoryJournal}
        memorySummary={memorySummary}
        memoryTopics={memoryTopics}
        newFactContent={newFactContent}
        newFactScope={newFactScope}
        noteInput={noteInput}
        panelActions={panelActions}
        savingNoteItemId={savingNoteItemId}
        selectedItemId={selectedItemId}
        selectedItemIds={selectedItemIds}
        setAddFactOpen={setAddFactOpen}
        setAddFormOpen={setAddFormOpen}
        setAddTopicOpen={setAddTopicOpen}
        setAssetTab={setAssetTab}
        setBatchDeleteMode={setBatchDeleteMode}
        setEditingFactDraft={setEditingFactDraft}
        setEditingFactId={setEditingFactId}
        setEditingNoteDraft={setEditingNoteDraft}
        setEditingNoteItemId={setEditingNoteItemId}
        setNewFactContent={setNewFactContent}
        setNewFactScope={setNewFactScope}
        setNoteInput={setNoteInput}
        setSelectedItemId={setSelectedItemId}
        setShowJournal={setShowJournal}
        setTextContent={setTextContent}
        setTextName={setTextName}
        setTopicContentInput={setTopicContentInput}
        setTopicSlugInput={setTopicSlugInput}
        setTopicTitleInput={setTopicTitleInput}
        showJournal={showJournal}
        spaceMembers={spaceMembers}
        submitting={submitting}
        textContent={textContent}
        textName={textName}
        toggleItemCollapsed={toggleItemCollapsed}
        toggleItemSelected={toggleItemSelected}
        toggleReadLog={toggleReadLog}
        toggleTopicExpanded={toggleTopicExpanded}
        topicContentInput={topicContentInput}
        topicSlugInput={topicSlugInput}
        topicTitleInput={topicTitleInput}
        variant={variant}
        workspacePath={workspacePath}
      />
    </div>
  );
}

