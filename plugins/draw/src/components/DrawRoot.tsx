import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { DimoPluginContext } from '@dimoai/plugin-sdk';
import {
  DEFAULT_COMPOSER_PARAMS,
  DEFAULT_DRAW_CONFIG,
  extractSkillTokens,
  normalizeDrawConfig,
} from '../../shared/contracts.mjs';
import { useDrawI18n } from '../i18n';
import type {
  AnnotationPayload,
  ComposerDrawParams,
  DrawPluginConfig,
  DrawViewId,
  DrawingMessage,
  DrawingRecord,
  DrawingSkill,
  DrawingTemplate,
  GalleryItem,
  PendingAttachment,
} from '../types';
import { GalleryView } from './GalleryView';
import {
  GalleryIcon,
  HistoryIcon,
  SettingsIcon,
  SparklesIcon,
  StudioIcon,
  TemplatesIcon,
} from './Icons';
import { RecordsView } from './RecordsView';
import { SettingsPage } from './SettingsPage';
import { SkillsView } from './SkillsView';
import { StudioView } from './StudioView';
import { TemplatesView } from './TemplatesView';

type RootTab = DrawViewId | 'settings';
type GalleryItemWithDataUrl = GalleryItem & { dataUrl?: string; thumbDataUrl?: string };

export interface DrawRootProps {
  ctx: DimoPluginContext;
  initialTab?: RootTab;
}

const readFileAsDataUrl = (file: File): Promise<string> =>
  new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ''));
    reader.onerror = () => reject(reader.error ?? new Error('Failed to read image file'));
    reader.readAsDataURL(file);
  });

const sanitizeFilename = (raw: string) =>
  (raw || 'artwork').replace(/[<>:"/\\|?*\x00-\x1f]/g, '_').replace(/\s+/g, '-').slice(0, 64);

const extensionForMime = (mime?: string) =>
  mime === 'image/jpeg' ? 'jpg' : mime === 'image/webp' ? 'webp' : mime === 'image/svg+xml' ? 'svg' : 'png';

const makeFallbackRecord = (): DrawingRecord => {
  const now = new Date().toISOString();
  return {
    id: 'rec_local_empty',
    title: '新画室',
    origin: 'studio',
    callerConversationId: null,
    createdAt: now,
    updatedAt: now,
    params: { ...DEFAULT_COMPOSER_PARAMS },
    viewport: { x: 0, y: 0, zoom: 1 },
    nodes: [],
    canvasFilter: 'all',
    messages: [],
    annotationDraft: null,
  };
};

const CTX_MENU_STYLE: React.CSSProperties = {
  position: 'fixed',
  width: '214px',
  background: 'var(--draw-surface-popover, var(--popover, #ffffff))',
  border: '1px solid var(--draw-border-subtle, var(--border))',
  borderRadius: '12px',
  boxShadow: 'var(--draw-shadow-popover, 0 14px 36px rgba(13,18,28,0.18))',
  padding: '5px',
  zIndex: 120,
  display: 'flex',
  flexDirection: 'column',
  gap: '2px',
};

const CTX_ITEM_STYLE: React.CSSProperties = {
  height: '30px',
  padding: '0 9px',
  border: 'none',
  borderRadius: '7px',
  background: 'transparent',
  color: 'var(--draw-text-strong, var(--foreground))',
  fontSize: '12px',
  textAlign: 'left',
  cursor: 'pointer',
  display: 'flex',
  alignItems: 'center',
};

export function DrawRoot({ ctx, initialTab = 'studio' }: DrawRootProps) {
  const { t } = useDrawI18n();
  const [activeTab, setActiveTab] = useState<RootTab>(initialTab);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);

  const [config, setConfig] = useState<DrawPluginConfig>(
    () => normalizeDrawConfig(DEFAULT_DRAW_CONFIG) as DrawPluginConfig
  );
  const [records, setRecords] = useState<DrawingRecord[]>([]);
  const [activeRecordId, setActiveRecordId] = useState<string | null>(null);
  const [gallery, setGallery] = useState<GalleryItemWithDataUrl[]>([]);
  const [templates, setTemplates] = useState<DrawingTemplate[]>([]);
  const [skills, setSkills] = useState<DrawingSkill[]>([]);
  const [blobUrls, setBlobUrls] = useState<Record<string, string>>({});

  const [pendingAttachments, setPendingAttachments] = useState<PendingAttachment[]>([]);
  const [draftSkillIds, setDraftSkillIds] = useState<string[]>([]);
  const [composerText, setComposerText] = useState('');
  const [focusImageId, setFocusImageId] = useState<string | null>(null);
  const [focusTrigger, setFocusTrigger] = useState(0);
  const [annotatingImageId, setAnnotatingImageId] = useState<string | null>(null);
  const [contextMenu, setContextMenu] = useState<{ x: number; y: number; imageId: string } | null>(null);
  const [toast, setToast] = useState<{ text: string; kind: 'info' | 'error' } | null>(null);

  const toastTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingSnapshotRef = useRef<{ recordId: string; patch: Partial<DrawingRecord> } | null>(null);

  const showToast = useCallback((text: string, kind: 'info' | 'error' = 'info') => {
    setToast({ text, kind });
    if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
    toastTimerRef.current = setTimeout(() => {
      setToast(null);
      toastTimerRef.current = null;
    }, 3200);
  }, []);

  const invokeWorker = useCallback(
    async <T = unknown,>(handler: string, input?: Record<string, unknown>): Promise<T> =>
      ctx.worker.invoke<T>(handler, (input ?? {}) as never),
    [ctx]
  );

  const mergeGalleryItems = useCallback((incoming: GalleryItemWithDataUrl[]) => {
    if (!Array.isArray(incoming) || incoming.length === 0) return;
    setGallery((prev) => {
      const byId = new Map<string, GalleryItemWithDataUrl>();
      for (const item of incoming) if (item?.id) byId.set(item.id, item);
      for (const item of prev) if (item?.id && !byId.has(item.id)) byId.set(item.id, item);
      return Array.from(byId.values()).sort((a, b) => (b.createdAt || '').localeCompare(a.createdAt || ''));
    });
    setBlobUrls((prev) => {
      const next = { ...prev };
      let changed = false;
      for (const item of incoming) {
        const url = item.dataUrl || item.thumbDataUrl || item.thumbUrl || item.imageUrl;
        if (item.blobId && url && next[item.blobId] !== url) {
          next[item.blobId] = url;
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }, []);

  const loadBootstrap = useCallback(async () => {
    setLoading(true);
    try {
      const data = (await invokeWorker<Record<string, unknown>>('draw.bootstrap', {})) ?? {};
      if (data.config) setConfig(normalizeDrawConfig(data.config) as DrawPluginConfig);

      const recs = Array.isArray(data.records) ? (data.records as DrawingRecord[]) : [];
      setRecords(recs);
      setActiveRecordId((prev) => (prev && recs.some((r) => r.id === prev) ? prev : recs[0]?.id ?? null));

      const rawGallery = data.gallery as
        | GalleryItemWithDataUrl[]
        | { outputs?: GalleryItemWithDataUrl[]; assets?: GalleryItemWithDataUrl[] }
        | undefined;
      const flatGallery = Array.isArray(rawGallery)
        ? rawGallery
        : [
            ...(Array.isArray(rawGallery?.outputs) ? rawGallery.outputs : []),
            ...(Array.isArray(rawGallery?.assets) ? rawGallery.assets : []),
          ];
      setGallery(flatGallery);

      const urlMap: Record<string, string> = {};
      for (const item of flatGallery) {
        const url = item.dataUrl || item.thumbDataUrl || item.thumbUrl || item.imageUrl;
        if (item.blobId && url) urlMap[item.blobId] = url;
      }
      setBlobUrls(urlMap);
      if (Array.isArray(data.templates)) setTemplates(data.templates as DrawingTemplate[]);
      if (Array.isArray(data.skills)) setSkills(data.skills as DrawingSkill[]);
    } catch (err) {
      showToast(`初始化绘图工作台失败：${err instanceof Error ? err.message : String(err)}`, 'error');
    } finally {
      setLoading(false);
    }
  }, [invokeWorker, showToast]);

  useEffect(() => {
    void loadBootstrap();
    return () => {
      if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
    };
  }, [loadBootstrap]);

  useEffect(() => {
    if (!contextMenu) return;
    const onDown = () => setContextMenu(null);
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') setContextMenu(null); };
    window.addEventListener('click', onDown);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('click', onDown);
      window.removeEventListener('keydown', onKey);
    };
  }, [contextMenu]);

  useEffect(() => {
    if (activeTab === 'records') {
      void invokeWorker<{ records?: DrawingRecord[] }>('draw.records.list', {})
        .then((res) => { if (Array.isArray(res?.records)) setRecords(res.records); })
        .catch(() => {});
    } else if (activeTab === 'gallery') {
      void invokeWorker<{ items?: GalleryItemWithDataUrl[] }>('draw.gallery.list', {})
        .then((res) => { if (Array.isArray(res?.items)) mergeGalleryItems(res.items); })
        .catch(() => {});
    }
  }, [activeTab, invokeWorker, mergeGalleryItems]);

  const flushPendingSnapshot = useCallback(async () => {
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const pending = pendingSnapshotRef.current;
    if (!pending) return;
    pendingSnapshotRef.current = null;
    try {
      await invokeWorker('draw.records.saveSnapshot', { recordId: pending.recordId, patch: pending.patch });
    } catch {
      // Non-fatal auto-save failure.
    }
  }, [invokeWorker]);

  const scheduleSnapshotSave = useCallback(
    (recordId: string, patch: Partial<DrawingRecord>) => {
      if (pendingSnapshotRef.current && pendingSnapshotRef.current.recordId !== recordId) {
        void flushPendingSnapshot();
      }
      pendingSnapshotRef.current = {
        recordId,
        patch: { ...(pendingSnapshotRef.current?.patch ?? {}), ...patch },
      };
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      saveTimerRef.current = setTimeout(() => void flushPendingSnapshot(), Math.max(500, Number(config.autoSaveSnapshotMs) || 1500));
    },
    [config.autoSaveSnapshotMs, flushPendingSnapshot]
  );

  const imageMap = useMemo(() => {
    const map: Record<string, GalleryItemWithDataUrl> = {};
    for (const item of gallery) map[item.id] = item;
    return map;
  }, [gallery]);

  const activeRecord = useMemo<DrawingRecord>(
    () => (activeRecordId ? records.find((r) => r.id === activeRecordId) : null) ?? records[0] ?? makeFallbackRecord(),
    [records, activeRecordId]
  );

  const resolveImageUrl = useCallback(
    (itemOrBlobId: GalleryItem | string): string => {
      if (typeof itemOrBlobId === 'string') {
        const byImg = imageMap[itemOrBlobId];
        return byImg
          ? byImg.dataUrl || byImg.thumbDataUrl || byImg.thumbUrl || byImg.imageUrl || blobUrls[byImg.blobId] || ''
          : blobUrls[itemOrBlobId] || '';
      }
      const item = itemOrBlobId as GalleryItemWithDataUrl;
      return item.dataUrl || item.thumbDataUrl || item.thumbUrl || item.imageUrl || blobUrls[item.blobId] || '';
    },
    [imageMap, blobUrls]
  );

  const upsertRecord = useCallback((rec: DrawingRecord) => {
    setRecords((prev) => (prev.some((r) => r.id === rec.id) ? prev.map((r) => (r.id === rec.id ? rec : r)) : [rec, ...prev]));
    setActiveRecordId(rec.id);
  }, []);

  const handleCreateRecord = useCallback(
    async (overrides?: { title?: string; params?: Partial<ComposerDrawParams> }) => {
      await flushPendingSnapshot();
      try {
        const res = await invokeWorker<{ record: DrawingRecord }>('draw.records.create', {
          title: overrides?.title || `新画室 ${records.length + 1}`,
          params: overrides?.params ?? {
            ...DEFAULT_COMPOSER_PARAMS,
            profileId: config.defaultGenerateProfileId,
            modelId: config.defaultGenerateModelId,
          },
        });
        if (res?.record) {
          setRecords((prev) => [res.record, ...prev]);
          setActiveRecordId(res.record.id);
          setActiveTab('studio');
          setAnnotatingImageId(null);
          setPendingAttachments([]);
          setComposerText('');
          showToast(`已创建画室「${res.record.title}」`);
          return res.record;
        }
      } catch (err) {
        showToast(`新建画室失败：${err instanceof Error ? err.message : String(err)}`, 'error');
      }
      return null;
    },
    [config.defaultGenerateModelId, config.defaultGenerateProfileId, flushPendingSnapshot, invokeWorker, records.length, showToast]
  );

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onCommand = (ev: Event) => {
      const detail = (ev as CustomEvent<{ type?: string }>).detail;
      if (detail?.type === 'open') setActiveTab('studio');
      else if (detail?.type === 'new-record') void handleCreateRecord();
    };
    const onConfigUpdated = (ev: Event) => {
      const detail = (ev as CustomEvent<DrawPluginConfig>).detail;
      if (detail) setConfig(normalizeDrawConfig(detail) as DrawPluginConfig);
    };
    const onFocus = () => {
      void invokeWorker<{ records?: DrawingRecord[] }>('draw.records.list', {})
        .then((res) => {
          if (Array.isArray(res?.records)) setRecords(res.records);
        })
        .catch(() => {});
    };
    window.addEventListener('dimo-draw:command', onCommand);
    window.addEventListener('dimo-draw:config-updated', onConfigUpdated);
    window.addEventListener('focus', onFocus);
    return () => {
      window.removeEventListener('dimo-draw:command', onCommand);
      window.removeEventListener('dimo-draw:config-updated', onConfigUpdated);
      window.removeEventListener('focus', onFocus);
    };
  }, [handleCreateRecord, invokeWorker]);

  const handleOpenRecord = useCallback(
    async (recordId: string, focusId?: string | null) => {
      await flushPendingSnapshot();
      setActiveRecordId(recordId);
      setActiveTab('studio');
      setAnnotatingImageId(null);
      if (focusId) {
        setFocusImageId(focusId);
        setFocusTrigger((n) => n + 1);
      }
      try {
        const res = await invokeWorker<{ record?: DrawingRecord; imageMap?: Record<string, GalleryItemWithDataUrl> }>('draw.records.get', { recordId });
        if (res?.record) setRecords((prev) => prev.map((r) => (r.id === res.record!.id ? res.record! : r)));
        if (res?.imageMap) mergeGalleryItems(Object.values(res.imageMap));
      } catch {
        // Keep locally loaded record.
      }
    },
    [flushPendingSnapshot, invokeWorker, mergeGalleryItems]
  );

  const handleRenameRecord = useCallback(
    async (recordId: string, title: string) => {
      const clean = title.trim();
      if (!clean) return;
      setRecords((prev) => prev.map((r) => (r.id === recordId ? { ...r, title: clean } : r)));
      try {
        const res = await invokeWorker<{ record?: DrawingRecord }>('draw.records.rename', { recordId, title: clean });
        if (res?.record) setRecords((prev) => prev.map((r) => (r.id === recordId ? res.record! : r)));
      } catch (err) {
        showToast(`重命名失败：${err instanceof Error ? err.message : String(err)}`, 'error');
      }
    },
    [invokeWorker, showToast]
  );

  const handleDeleteRecord = useCallback(
    async (recordId: string) => {
      try {
        await invokeWorker('draw.records.delete', { recordId });
        setRecords((prev) => {
          const next = prev.filter((r) => r.id !== recordId);
          if (activeRecordId === recordId) setActiveRecordId(next[0]?.id ?? null);
          return next;
        });
        showToast('已删除绘画记录');
      } catch (err) {
        showToast(`删除记录失败：${err instanceof Error ? err.message : String(err)}`, 'error');
      }
    },
    [activeRecordId, invokeWorker, showToast]
  );

  const handleSnapshotChange = useCallback(
    (patch: Partial<DrawingRecord>) => {
      const targetId = activeRecord.id;
      if (!targetId || targetId === 'rec_local_empty') return;
      setRecords((prev) => prev.map((r) => (
        r.id !== targetId ? r : {
          ...r,
          ...patch,
          params: patch.params ? { ...r.params, ...patch.params } : r.params,
          viewport: patch.viewport ? { ...r.viewport, ...patch.viewport } : r.viewport,
          updatedAt: new Date().toISOString(),
        }
      )));
      scheduleSnapshotSave(targetId, patch);
    },
    [activeRecord.id, scheduleSnapshotSave]
  );

  const handleUpdateParams = useCallback(
    (patch: Partial<ComposerDrawParams>) => handleSnapshotChange({ params: { ...activeRecord.params, ...patch } }),
    [activeRecord.params, handleSnapshotChange]
  );

  const handleSwitchProvider = useCallback(
    async (nextProfileId: string) => {
      const targetProfile = config.providerProfiles.find((p) => p.id === nextProfileId && p.enabled !== false);
      if (!targetProfile) return;
      const targetModel =
        targetProfile.models.find((m) => m.enabled !== false) ?? targetProfile.models[0] ?? null;

      const nextParams: ComposerDrawParams = {
        ...activeRecord.params,
        profileId: targetProfile.id,
        modelId: targetModel?.id ?? '',
      };
      if (targetModel?.capabilities) {
        const caps = targetModel.capabilities;
        if (caps.supportedRatios.length > 0 && !caps.supportedRatios.includes(nextParams.ratio)) {
          nextParams.ratio = caps.supportedRatios[0];
        }
        if (
          caps.supportedResolutions.length > 0 &&
          !caps.supportedResolutions.includes(nextParams.resolution)
        ) {
          nextParams.resolution = caps.supportedResolutions[0];
        }
        if (!caps.transparentBg && nextParams.transparentBg) nextParams.transparentBg = false;
        if (!caps.supportsSeed && nextParams.lockSeed) {
          nextParams.lockSeed = false;
          nextParams.seed = null;
        }
      }

      const noticeMsg: DrawingMessage = {
        id: `sys_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`,
        role: 'system',
        kind: 'context-reset',
        createdAt: new Date().toISOString(),
        text: t('switchedContextNotice', { name: targetProfile.name }),
      };
      const nextMessages = [...activeRecord.messages, noticeMsg];

      setDraftSkillIds([]);
      setRecords((prev) =>
        prev.map((r) =>
          r.id !== activeRecord.id
            ? r
            : {
                ...r,
                params: nextParams,
                messages: nextMessages,
                updatedAt: noticeMsg.createdAt,
              },
        ),
      );

      if (activeRecord.id && activeRecord.id !== 'rec_local_empty') {
        await flushPendingSnapshot();
        try {
          await invokeWorker('draw.records.saveSnapshot', {
            recordId: activeRecord.id,
            patch: { params: nextParams, messages: nextMessages },
          });
        } catch {
          // Local state already updated
        }
      }
    },
    [activeRecord.id, activeRecord.messages, activeRecord.params, config.providerProfiles, flushPendingSnapshot, invokeWorker, t],
  );

  const handleUploadAsset = useCallback(async (file: File) => {
    const dataUrl = await readFileAsDataUrl(file);
    const title = file.name.replace(/\.[^.]+$/, '') || '导入素材';
    const res = await invokeWorker<{ item?: GalleryItemWithDataUrl }>('draw.gallery.addAsset', {
      dataUrl, mimeType: file.type || 'image/png', title, tags: ['本地导入'],
    });
    if (res?.item) {
      mergeGalleryItems([res.item]);
      showToast(`已导入素材「${res.item.title}」`);
    }
  }, [invokeWorker, mergeGalleryItems, showToast]);

  const handleToggleStar = useCallback(async (imageId: string) => {
    try {
      const res = await invokeWorker<{ item?: GalleryItemWithDataUrl }>('draw.gallery.toggleStar', { imageId });
      if (res?.item) mergeGalleryItems([res.item]);
    } catch (err) {
      showToast(`收藏操作失败：${err instanceof Error ? err.message : String(err)}`, 'error');
    }
  }, [invokeWorker, mergeGalleryItems, showToast]);

  const handleDeleteGalleryItem = useCallback(async (imageId: string) => {
    try {
      await invokeWorker('draw.gallery.delete', { id: imageId });
      setGallery((prev) => prev.filter((g) => g.id !== imageId));
      showToast('已删除图片');
    } catch (err) {
      showToast(`删除图片失败：${err instanceof Error ? err.message : String(err)}`, 'error');
    }
  }, [invokeWorker, showToast]);

  const handleExportImages = useCallback(async (imageIds: string[]) => {
    if (imageIds.length === 0) return;
    const baseDir = (config.defaultExportDir || 'assets/images').replace(/[\\/]+$/, '');
    const exported: string[] = [];
    for (const id of imageIds) {
      const item = imageMap[id];
      if (!item) continue;
      const destPath = `${baseDir}/${sanitizeFilename(item.title)}-${item.id.slice(-6)}.${extensionForMime(item.mimeType)}`;
      try {
        const res = await invokeWorker<{ exportedPath?: string }>('draw.gallery.export', { imageId: id, destPath });
        if (res?.exportedPath) exported.push(res.exportedPath);
      } catch (err) {
        showToast(`导出失败：${err instanceof Error ? err.message : String(err)}`, 'error');
      }
    }
    if (exported.length === 1) showToast(`已导出至 ${exported[0]}`);
    else if (exported.length > 1) showToast(`已导出 ${exported.length} 张图像至 ${baseDir}/`);
  }, [config.defaultExportDir, imageMap, invokeWorker, showToast]);

  const handleSend = useCallback(
    async ({ text, batchLines }: { text: string; batchLines?: string[] }) => {
      const trimmed = text.trim();
      const validBatch = (batchLines ?? []).map((l) => l.trim()).filter(Boolean);
      if (!trimmed && validBatch.length === 0) return;

      await flushPendingSnapshot();
      setBusy(true);
      try {
        const recordId = activeRecord.id !== 'rec_local_empty' ? activeRecord.id : undefined;
        const wireAttachments = pendingAttachments.map(({ kind, imageId, blobId, dataUrl, mimeType, label }) => ({
          kind, imageId, blobId, dataUrl, mimeType, label,
        }));

        const inlineTokenNames = extractSkillTokens(trimmed);
        const resolvedInlineIds = inlineTokenNames
          .map((name) => skills.find((s) => s.name === name || s.id === name)?.id)
          .filter((id): id is string => Boolean(id));
        const effectiveSkillIds = Array.from(new Set([...draftSkillIds, ...resolvedInlineIds]));

        if (validBatch.length > 0) {
          const res = await invokeWorker<{ record?: DrawingRecord; newImages?: GalleryItemWithDataUrl[]; imageMap?: Record<string, GalleryItemWithDataUrl>; completed?: number; total?: number }>('draw.batch', {
            recordId,
            items: validBatch.map((prompt) => ({ prompt, attachments: wireAttachments, skillIds: effectiveSkillIds })),
            params: activeRecord.params,
            mode: pendingAttachments.length > 0 ? 'edit' : 'generate',
          });
          if (res?.record) upsertRecord(res.record);
          if (res?.imageMap) mergeGalleryItems(Object.values(res.imageMap));
          if (res?.newImages?.length) {
            mergeGalleryItems(res.newImages);
            setFocusImageId(res.newImages[0].id);
            setFocusTrigger((n) => n + 1);
          }
          setComposerText('');
          setDraftSkillIds([]);
          setPendingAttachments([]);
          showToast(`批量任务完成：${res?.completed ?? 0}/${res?.total ?? validBatch.length} 成功`);
          return;
        }

        const annoAtt = pendingAttachments.find((a) => a.kind === 'annotation' || (a.annotations && a.annotations.length > 0));
        const mode = annoAtt ? 'inpaint' : pendingAttachments.length > 0 ? 'edit' : 'generate';
        const res = await invokeWorker<{ record?: DrawingRecord; newImages?: GalleryItemWithDataUrl[]; imageMap?: Record<string, GalleryItemWithDataUrl> }>('draw.generate', {
          recordId, prompt: trimmed, params: activeRecord.params, attachments: wireAttachments, skillIds: effectiveSkillIds, mode,
          annotations: annoAtt?.annotations ?? [], maskDataUrl: annoAtt?.maskDataUrl,
          annotatedPreviewDataUrl: annoAtt?.annotatedPreviewDataUrl, parentImageId: annoAtt?.imageId ?? pendingAttachments[0]?.imageId,
        });

        if (res?.record) upsertRecord(res.record);
        if (res?.imageMap) mergeGalleryItems(Object.values(res.imageMap));
        if (res?.newImages?.length) {
          mergeGalleryItems(res.newImages);
          setFocusImageId(res.newImages[0].id);
          setFocusTrigger((n) => n + 1);
        }
        setComposerText('');
        setDraftSkillIds([]);
        setPendingAttachments([]);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        showToast(msg, 'error');
        if (msg.includes('绘图工坊') || msg.includes('模型 API') || msg.includes('服务商')) setActiveTab('settings');
      } finally {
        setBusy(false);
      }
    },
    [activeRecord.id, activeRecord.params, draftSkillIds, flushPendingSnapshot, invokeWorker, mergeGalleryItems, pendingAttachments, showToast, skills, upsertRecord]
  );

  const handleSendAnnotations = useCallback(
    (payload: AnnotationPayload) => {
      const att: PendingAttachment = {
        id: `anno_${Date.now().toString(36)}`,
        kind: 'annotation',
        imageId: payload.sourceImageId,
        label: `${payload.sourceTitle} · ${payload.annotations.length} 处标注`,
        previewUrl: payload.annotatedPreviewDataUrl,
        maskDataUrl: payload.maskDataUrl,
        annotatedPreviewDataUrl: payload.annotatedPreviewDataUrl,
        annotations: payload.annotations,
      };
      setPendingAttachments((prev) => [...prev.filter((p) => p.kind !== 'annotation'), att]);
      setAnnotatingImageId(null);
      if (!composerText.trim()) {
        const summary = payload.annotations.map((a) => `#${a.index} ${a.note}`.trim()).filter(Boolean).join('；');
        if (summary) setComposerText(`按标注修改：${summary}`);
      }
      showToast(`已将 ${payload.annotations.length} 处标注装入附件 Drawer`);
    },
    [composerText, showToast]
  );

  const handleBatchCanvasAction = useCallback(
    async (action: 'batch-edit' | 'upscale' | 'export', imageIds: string[]) => {
      if (imageIds.length === 0) return;
      if (action === 'export') {
        await handleExportImages(imageIds);
        return;
      }
      if (action === 'batch-edit') {
        const additions: PendingAttachment[] = imageIds
          .map((id) => imageMap[id])
          .filter((item): item is GalleryItemWithDataUrl => Boolean(item))
          .map((item) => ({
            id: `batchref_${item.id}`,
            kind: 'batch-ref',
            imageId: item.id,
            blobId: item.blobId,
            label: item.title,
            previewUrl: resolveImageUrl(item),
          }));
        setPendingAttachments((prev) => {
          const existing = new Set(prev.map((p) => p.imageId));
          return [...prev, ...additions.filter((a) => !existing.has(a.imageId))];
        });
        showToast(`已将 ${additions.length} 张画布图像装入附件 Drawer`);
        return;
      }
      setBusy(true);
      try {
        const res = await invokeWorker<{ record?: DrawingRecord; newImages?: GalleryItemWithDataUrl[]; imageMap?: Record<string, GalleryItemWithDataUrl> }>('draw.batch', {
          recordId: activeRecord.id !== 'rec_local_empty' ? activeRecord.id : undefined,
          mode: 'upscale',
          params: {
            ...activeRecord.params,
            resolution: '4K',
            profileId: config.defaultUpscaleProfileId || activeRecord.params.profileId,
            modelId: config.defaultUpscaleModelId || activeRecord.params.modelId,
          },
          items: imageIds.map((id) => ({ prompt: '4K 高清放大，保留原图构图、主体与细节一致性', attachments: [{ imageId: id }] })),
        });
        if (res?.record) upsertRecord(res.record);
        if (res?.imageMap) mergeGalleryItems(Object.values(res.imageMap));
        if (res?.newImages) mergeGalleryItems(res.newImages);
        showToast(`已完成 ${imageIds.length} 张图像 4K 放大`);
      } catch (err) {
        showToast(`4K 放大失败：${err instanceof Error ? err.message : String(err)}`, 'error');
      } finally {
        setBusy(false);
      }
    },
    [activeRecord.id, activeRecord.params, config.defaultUpscaleModelId, config.defaultUpscaleProfileId, handleExportImages, imageMap, invokeWorker, mergeGalleryItems, resolveImageUrl, showToast, upsertRecord]
  );

  const handleReferenceAsset = useCallback(
    (item: GalleryItem) => {
      const att: PendingAttachment = {
        id: `asset_${item.id}`,
        kind: 'asset',
        imageId: item.id,
        blobId: item.blobId,
        label: item.title,
        previewUrl: resolveImageUrl(item),
      };
      setPendingAttachments((prev) => (prev.some((p) => p.imageId === item.id) ? prev : [...prev, att]));
      setActiveTab('studio');
      showToast(`已引用素材「${item.title}」到附件 Drawer`);
    },
    [resolveImageUrl, showToast]
  );

  const handleOpenContextMenu = useCallback((e: React.MouseEvent, imageId: string) => {
    e.preventDefault();
    e.stopPropagation();
    const x = Math.min(e.clientX, Math.max(8, window.innerWidth - 224));
    const y = Math.min(e.clientY, Math.max(8, window.innerHeight - 212));
    setContextMenu({ x, y, imageId });
  }, []);

  const handleCtxAction = async (kind: 'record' | 'annotate' | 'promote' | 'reuse' | 'export') => {
    if (!contextMenu) return;
    const { imageId } = contextMenu;
    const item = imageMap[imageId];
    setContextMenu(null);
    if (!item) return;

    if (kind === 'record') {
      void handleOpenRecord(item.provenance?.recordId || activeRecord.id, item.id);
      showToast('已还原所属绘画记录并定位画布图像');
    } else if (kind === 'annotate') {
      setActiveRecordId(item.provenance?.recordId || activeRecord.id);
      setActiveTab('studio');
      setAnnotatingImageId(item.id);
    } else if (kind === 'promote') {
      try {
        const res = await invokeWorker<{ item?: GalleryItemWithDataUrl }>('draw.gallery.promote', { outputId: imageId });
        if (res?.item) {
          mergeGalleryItems([res.item]);
          showToast(`已转存「${res.item.title}」至素材库`);
        }
      } catch (err) {
        showToast(`转存素材失败：${err instanceof Error ? err.message : String(err)}`, 'error');
      }
    } else if (kind === 'reuse') {
      const prov = item.provenance;
      if (!prov) {
        showToast('该图像无关联提示词元数据');
        return;
      }
      const skillTokens = Array.isArray(prov.skillIds)
        ? prov.skillIds
            .map((sid) => skills.find((s) => s.id === sid)?.name)
            .filter((name): name is string => Boolean(name))
            .filter((name) => !(prov.prompt || '').includes(`$${name}`))
            .map((name) => `$${name}`)
            .join(' ')
        : '';
      setComposerText([skillTokens, prov.prompt || ''].filter(Boolean).join(' '));
      setDraftSkillIds([]);
      handleUpdateParams({
        profileId: prov.profileId || activeRecord.params.profileId,
        modelId: prov.modelId || activeRecord.params.modelId,
        ratio: item.ratio || activeRecord.params.ratio,
        resolution: prov.resolution || activeRecord.params.resolution,
        seed: prov.seed ?? null,
      });
      setActiveTab('studio');
      showToast('已复用提示词、技能与生图参数');
    } else if (kind === 'export') {
      void handleExportImages([imageId]);
    }
  };

  const navItems: Array<{ id: DrawViewId; label: string; icon: React.ReactNode }> = [
    { id: 'studio', label: t('navStudio'), icon: <StudioIcon size={17} strokeWidth={1.7} /> },
    { id: 'records', label: `${t('navRecords')} (${records.length})`, icon: <HistoryIcon size={17} strokeWidth={1.7} /> },
    { id: 'gallery', label: `${t('navGallery')} (${gallery.length})`, icon: <GalleryIcon size={17} strokeWidth={1.7} /> },
    { id: 'templates', label: `${t('navTemplates')} (${templates.length})`, icon: <TemplatesIcon size={17} strokeWidth={1.7} /> },
    { id: 'skills', label: `${t('navSkills')} (${skills.length})`, icon: <SparklesIcon size={17} strokeWidth={1.7} /> },
  ];

  return (
    <div className="dimo-draw-root" style={{ width: '100%', height: '100%', minHeight: 0, display: 'flex', flexDirection: 'row', position: 'relative', overflow: 'hidden' }}>
      {/* Vertically-Centered Floating Capsule Rail (Anchored inside the left side of the canvas) */}
      <aside className="dimo-draw-rail dimo-draw-rail-floating" aria-label={t('appName')}>
        <div className="dimo-draw-rail-pill">
          {navItems.map((item) => {
            const active = activeTab === item.id;
            return (
              <button
                key={item.id}
                type="button"
                className={`dimo-draw-rail-btn ${active ? 'active' : ''}`}
                title={item.label}
                aria-label={item.label}
                aria-current={active ? 'page' : undefined}
                onClick={() => setActiveTab(item.id)}
              >
                {item.icon}
              </button>
            );
          })}
          <button
            type="button"
            className={`dimo-draw-rail-btn ${activeTab === 'settings' ? 'active' : ''}`}
            title={t('navSettings')}
            aria-label={t('navSettings')}
            aria-current={activeTab === 'settings' ? 'page' : undefined}
            onClick={() => setActiveTab((prev) => (prev === 'settings' ? 'studio' : 'settings'))}
          >
            <SettingsIcon size={17} strokeWidth={1.7} />
          </button>
        </div>
      </aside>

      {/* Main Content */}
      <div
        className={`dimo-draw-main ${activeTab !== 'studio' ? 'dimo-draw-main--with-rail-offset' : ''}`}
        style={{ flex: 1, minWidth: 0, minHeight: 0, display: 'flex', overflow: 'hidden', position: 'relative' }}
      >
        {loading ? (
          <div style={{ flex: 1, display: 'flex', alignItems: 'center', justifyContent: 'center', fontSize: '12px', color: 'var(--draw-text-muted, var(--muted-foreground))' }}>
            正在加载{t('appName')}…
          </div>
        ) : activeTab === 'studio' ? (
          <StudioView
            record={activeRecord}
            config={config}
            gallery={gallery}
            skills={skills}
            pendingAttachments={pendingAttachments}
            draftSkillIds={draftSkillIds}
            composerText={composerText}
            isGenerating={busy}
            focusImageId={focusImageId}
            focusTrigger={focusTrigger}
            annotatingImageId={annotatingImageId}
            resolveImageUrl={resolveImageUrl}
            onRenameRecord={(title) => void handleRenameRecord(activeRecord.id, title)}
            onCreateRecord={() => void handleCreateRecord()}
            onOpenRecords={() => setActiveTab('records')}
            onOpenSkills={() => setActiveTab('skills')}
            onOpenSettings={() => setActiveTab('settings')}
            onUpdateParams={handleUpdateParams}
            onSwitchProvider={(pid) => void handleSwitchProvider(pid)}
            onSnapshotChange={handleSnapshotChange}
            onComposerTextChange={setComposerText}
            onToggleDraftSkill={(sid) => setDraftSkillIds((prev) => (prev.includes(sid) ? prev.filter((id) => id !== sid) : [...prev, sid]))}
            onAddAttachment={(att) => setPendingAttachments((prev) => [...prev, att])}
            onRemoveAttachment={(id) => setPendingAttachments((prev) => prev.filter((p) => p.id !== id))}
            onClearAttachments={() => setPendingAttachments([])}
            onSend={(payload) => void handleSend(payload)}
            onOpenAnnotator={setAnnotatingImageId}
            onSendAnnotations={handleSendAnnotations}
            onToggleStar={(id) => void handleToggleStar(id)}
            onOpenContextMenu={handleOpenContextMenu}
            onReuseMessageParams={(params) => { handleUpdateParams(params); showToast('已复用该轮生图参数'); }}
            onBatchCanvasAction={(action, imageIds) => void handleBatchCanvasAction(action, imageIds)}
          />
        ) : activeTab === 'records' ? (
          <RecordsView
            records={records}
            activeRecordId={activeRecord.id}
            imageMap={imageMap}
            onOpenRecord={(id) => void handleOpenRecord(id)}
            onCreateRecord={() => void handleCreateRecord()}
            onRenameRecord={handleRenameRecord}
            onDeleteRecord={handleDeleteRecord}
          />
        ) : activeTab === 'gallery' ? (
          <GalleryView
            items={gallery}
            records={records}
            onUploadAsset={handleUploadAsset}
            onToggleStar={handleToggleStar}
            onReferenceAsset={handleReferenceAsset}
            onOpenContextMenu={handleOpenContextMenu}
            onOpenRecordForImage={(id) => {
              const item = imageMap[id];
              if (item?.provenance?.recordId) void handleOpenRecord(item.provenance.recordId, id);
            }}
            onDeleteItem={handleDeleteGalleryItem}
          />
        ) : activeTab === 'templates' ? (
          <TemplatesView
            templates={templates}
            skills={skills}
            activeRecord={activeRecord}
            onUseTemplate={async ({ template, prompt }) => {
              const tplParams: Partial<ComposerDrawParams> = {
                ...DEFAULT_COMPOSER_PARAMS,
                ...(template.defaultParams ?? {}),
                profileId: template.defaultParams?.profileId || config.defaultGenerateProfileId,
                modelId: template.defaultParams?.modelId || config.defaultGenerateModelId,
              };
              const created = await handleCreateRecord({
                title: template.name,
                params: tplParams,
              });
              if (created) {
                const tplSkillTokens = Array.isArray(template.skillIds)
                  ? template.skillIds
                      .map((sid) => skills.find((s) => s.id === sid)?.name)
                      .filter((name): name is string => Boolean(name))
                      .filter((name) => !prompt.includes(`$${name}`))
                      .map((name) => `$${name}`)
                      .join(' ')
                  : '';
                setDraftSkillIds([]);
                setComposerText([tplSkillTokens, prompt].filter(Boolean).join(' '));
                showToast(`已基于模板「${template.name}」创建新画室`);
              }
            }}
            onSaveTemplate={async (tpl) => {
              const res = await invokeWorker<{ template?: DrawingTemplate }>('draw.templates.save', { template: tpl });
              if (res?.template) {
                setTemplates((prev) => [res.template!, ...prev.filter((t) => t.id !== res.template!.id)]);
                showToast(`已保存模板「${res.template.name}」`);
              }
            }}
            onDeleteTemplate={async (id) => {
              await invokeWorker('draw.templates.delete', { id });
              setTemplates((prev) => prev.filter((t) => t.id !== id));
              showToast('已删除模板');
            }}
          />
        ) : activeTab === 'skills' ? (
          <SkillsView
            skills={skills}
            activeDraftSkillIds={draftSkillIds}
            onSaveSkill={async (skill) => {
              const res = await invokeWorker<{ skill?: DrawingSkill }>('draw.skills.save', { skill });
              if (res?.skill) {
                setSkills((prev) => [res.skill!, ...prev.filter((s) => s.id !== res.skill!.id)]);
                showToast(`已保存私域技能「$${res.skill.name}」`);
              }
            }}
            onDeleteSkill={async (id) => {
              await invokeWorker('draw.skills.delete', { id });
              setSkills((prev) => prev.filter((s) => s.id !== id));
              setDraftSkillIds((prev) => prev.filter((x) => x !== id));
              showToast('已删除私域绘图技能');
            }}
            onInsertSkillToSession={(skill) => {
              const token = `$${skill.name}`;
              setComposerText((prev) => (prev.includes(token) ? prev : `${prev ? `${prev.trimEnd()} ` : ''}${token} `));
              setActiveTab('studio');
              showToast(`已插入 $${skill.name} 到当前会话`);
            }}
          />
        ) : (
          <SettingsPage
            invoke={invokeWorker}
            embedded
            onSaved={(savedConfig) => {
              setConfig(savedConfig);
              showToast('绘图工坊设置已更新');
            }}
          />
        )}
      </div>

      {/* Shared Right-Click ContextMenu */}
      {contextMenu ? (
        <div
          role="menu"
          onClick={(e) => e.stopPropagation()}
          style={{ ...CTX_MENU_STYLE, top: `${contextMenu.y}px`, left: `${contextMenu.x}px` }}
        >
          {(
            [
              ['record', '打开所属绘画记录'],
              ['annotate', '进入标注修改'],
              ['promote', '转存为素材参考'],
              ['reuse', '复用提示词与参数'],
            ] as const
          ).map(([kind, label]) => (
            <button key={kind} type="button" role="menuitem" onClick={() => void handleCtxAction(kind)} style={CTX_ITEM_STYLE}>
              {label}
            </button>
          ))}
          <div style={{ height: '1px', background: 'var(--draw-border-subtle, var(--border))', margin: '3px 6px' }} />
          <button type="button" role="menuitem" onClick={() => void handleCtxAction('export')} style={CTX_ITEM_STYLE}>
            导出到项目目录
          </button>
        </div>
      ) : null}

      {/* Non-blocking Toast */}
      {toast ? (
        <div
          role="status"
          style={{
            position: 'absolute',
            bottom: '18px',
            right: '18px',
            maxWidth: '380px',
            padding: '9px 13px',
            borderRadius: '10px',
            background: 'var(--draw-surface-popover, var(--popover, #ffffff))',
            border: toast.kind === 'error' ? '1px solid rgba(245,24,24,0.45)' : '1px solid var(--draw-border-strong, var(--border))',
            boxShadow: 'var(--draw-shadow-popover, 0 14px 36px rgba(13,18,28,0.16))',
            color: toast.kind === 'error' ? 'var(--draw-status-danger, #dc2626)' : 'var(--draw-text-strong, var(--foreground))',
            fontSize: '12px',
            zIndex: 130,
          }}
        >
          {toast.text}
        </div>
      ) : null}
    </div>
  );
}
