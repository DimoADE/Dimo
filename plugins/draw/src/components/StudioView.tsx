import React, { useEffect, useMemo, useRef, useState } from 'react';
import { useDrawI18n } from '../i18n';
import type {
  AnnotationPayload,
  ComposerDrawParams,
  DrawPluginConfig,
  DrawingMessage,
  DrawingRecord,
  DrawingSkill,
  GalleryItem,
  NormalizedAnnotation,
  PendingAttachment,
} from '../types';
import { AnnotationOverlay } from './AnnotationOverlay';
import { ComposerPanel } from './ComposerPanel';
import { PlusIcon, RefreshIcon, SettingsIcon, SparklesIcon } from './Icons';
import { InfiniteCanvas } from './InfiniteCanvas';
import { TahoeSelect } from './TahoeControls';

export interface StudioViewProps {
  record: DrawingRecord;
  config: DrawPluginConfig;
  gallery: GalleryItem[];
  skills: DrawingSkill[];
  pendingAttachments: PendingAttachment[];
  draftSkillIds: string[];
  composerText: string;
  isGenerating?: boolean;
  generatingInfo?: { startedAt: number; label: string } | null;
  focusImageId?: string | null;
  focusTrigger?: number;
  annotatingImageId: string | null;
  resolveImageUrl: (itemOrBlobId: GalleryItem | string) => string;
  onRenameRecord: (title: string) => void;
  onCreateRecord: () => void;
  onOpenRecords: () => void;
  onOpenSkills: () => void;
  onOpenSettings: () => void;
  onUpdateParams: (patch: Partial<ComposerDrawParams>) => void;
  onSwitchProvider: (profileId: string) => void;
  onSnapshotChange: (
    patch: Partial<Pick<DrawingRecord, 'viewport' | 'nodes' | 'canvasFilter'>>,
  ) => void;
  onComposerTextChange: (text: string) => void;
  onToggleDraftSkill: (skillId: string) => void;
  onAddAttachment: (attachment: PendingAttachment) => void;
  onRemoveAttachment: (attachmentId: string) => void;
  onClearAttachments: () => void;
  onSend: (payload: { text: string; batchLines?: string[] }) => void;
  onOpenAnnotator: (imageId: string | null) => void;
  onSendAnnotations: (payload: AnnotationPayload) => void;
  onToggleStar: (imageId: string) => void;
  onOpenContextMenu: (
    e: React.MouseEvent,
    imageId: string,
    opts?: { source?: 'canvas' | 'gallery'; selectedIds?: string[] },
  ) => void;
  onReuseMessageParams: (params: ComposerDrawParams) => void;
  onRetryBatchItem?: (messageId: string, itemIndex: number) => void;
  onBatchCanvasAction: (action: 'batch-edit' | 'upscale' | 'export' | 'delete', imageIds: string[]) => void;
}

const INLINE_SKILL_TOKEN_REGEX = /(\$[\p{L}_][\p{L}\p{N}_-]*)/gu;

function renderMessageTextWithTokens(text: string): React.ReactNode {
  if (!text) return null;
  const parts = text.split(INLINE_SKILL_TOKEN_REGEX);
  return parts.map((part, idx) => {
    if (part.startsWith('$') && part.length > 1) {
      return (
        <span key={idx} className="dimo-draw-skill-token">
          <SparklesIcon size={11} />
          <span>{part}</span>
        </span>
      );
    }
    return <React.Fragment key={idx}>{part}</React.Fragment>;
  });
}

function formatMessageTime(iso?: string): string {
  if (!iso) return '刚刚';
  const dt = new Date(iso);
  if (Number.isNaN(dt.getTime())) return iso;
  const hh = String(dt.getHours()).padStart(2, '0');
  const mm = String(dt.getMinutes()).padStart(2, '0');
  return `${hh}:${mm}`;
}

function collectMessageAnnotations(msg: DrawingMessage): NormalizedAnnotation[] {
  if (!msg.attachments || msg.attachments.length === 0) return [];
  const all: NormalizedAnnotation[] = [];
  for (const att of msg.attachments) {
    if (Array.isArray(att.annotations)) {
      all.push(...att.annotations);
    }
  }
  return all;
}

const CHEVRON_DELAYS_MS = Array.from({ length: 9 }, (_, index) => {
  const row = Math.floor(index / 3);
  const col = index % 3;
  return (col + Math.abs(row - 1)) * 90;
});

function formatElapsed(elapsedMs: number): string {
  const totalSeconds = Math.max(0, elapsedMs) / 1000;
  if (totalSeconds < 60) return `${totalSeconds.toFixed(1)}s`;
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${minutes}m ${seconds.toFixed(1).padStart(4, '0')}s`;
}

function StreamGeneratingStatus({ label, startedAt }: { label: string; startedAt: number }) {
  const [elapsedMs, setElapsedMs] = useState(() => Math.max(0, Date.now() - startedAt));

  useEffect(() => {
    const tick = () => setElapsedMs(Math.max(0, Date.now() - startedAt));
    tick();
    const id = window.setInterval(tick, 100);
    return () => window.clearInterval(id);
  }, [startedAt]);

  return (
    <div className="dimo-draw-stream-generating" role="status" aria-live="polite" aria-label={label}>
      <span className="dimo-draw-pixel-grid" aria-hidden="true">
        {CHEVRON_DELAYS_MS.map((delay, idx) => (
          <span
            key={idx}
            className="dimo-draw-pixel-cell"
            style={{ animationDelay: `${delay}ms` }}
          />
        ))}
      </span>
      <span className="dimo-draw-shimmer-text">{label}</span>
      <span className="dimo-draw-stream-elapsed dimo-draw-mono dimo-draw-tnum">
        {formatElapsed(elapsedMs)}
      </span>
    </div>
  );
}

const CHAT_WIDTH_STORAGE_KEY = 'dimo.draw.chatWidth';
const DEFAULT_CHAT_WIDTH = 400;
const MIN_CHAT_WIDTH = 320;
const MAX_CHAT_WIDTH = 680;

function loadStoredChatWidth(): number {
  if (typeof window === 'undefined') return DEFAULT_CHAT_WIDTH;
  try {
    const raw = Number(window.localStorage.getItem(CHAT_WIDTH_STORAGE_KEY));
    if (Number.isFinite(raw) && raw >= MIN_CHAT_WIDTH && raw <= MAX_CHAT_WIDTH) {
      return Math.round(raw);
    }
  } catch {
    // Ignore storage access errors
  }
  return DEFAULT_CHAT_WIDTH;
}

export function StudioView({
  record,
  config,
  gallery,
  skills,
  pendingAttachments,
  draftSkillIds,
  composerText,
  isGenerating = false,
  generatingInfo = null,
  focusImageId,
  focusTrigger = 0,
  annotatingImageId,
  resolveImageUrl,
  onRenameRecord,
  onCreateRecord,
  onOpenRecords,
  onOpenSkills,
  onOpenSettings,
  onUpdateParams,
  onSwitchProvider,
  onSnapshotChange,
  onComposerTextChange,
  onToggleDraftSkill,
  onAddAttachment,
  onRemoveAttachment,
  onClearAttachments,
  onSend,
  onOpenAnnotator,
  onSendAnnotations,
  onToggleStar,
  onOpenContextMenu,
  onReuseMessageParams,
  onRetryBatchItem,
  onBatchCanvasAction,
}: StudioViewProps) {
  const { t } = useDrawI18n();
  const [editingTitle, setEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState(record.title);
  const [pendingProviderId, setPendingProviderId] = useState<string | null>(null);
  const [localFocus, setLocalFocus] = useState<{ id: string | null; trigger: number }>({
    id: null,
    trigger: 0,
  });
  const [chatWidth, setChatWidth] = useState<number>(() => loadStoredChatWidth());
  const [isResizing, setIsResizing] = useState(false);

  const studioRef = useRef<HTMLDivElement | null>(null);
  const streamRef = useRef<HTMLDivElement | null>(null);
  const resizeStateRef = useRef<{ startX: number; startWidth: number } | null>(null);

  const handleResizePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    resizeStateRef.current = { startX: e.clientX, startWidth: chatWidth };
    setIsResizing(true);
    e.currentTarget.setPointerCapture(e.pointerId);
  };

  const handleResizePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const st = resizeStateRef.current;
    if (!st) return;
    // Chat is on the RIGHT: dragging left increases chat width, dragging right decreases it
    const deltaX = st.startX - e.clientX;
    const containerWidth = studioRef.current?.getBoundingClientRect().width ?? 1200;
    const maxAllowed = Math.min(MAX_CHAT_WIDTH, Math.max(MIN_CHAT_WIDTH, Math.floor(containerWidth * 0.58)));
    const nextWidth = Math.max(MIN_CHAT_WIDTH, Math.min(maxAllowed, Math.round(st.startWidth + deltaX)));
    setChatWidth(nextWidth);
  };

  const handleResizePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!resizeStateRef.current) return;
    resizeStateRef.current = null;
    setIsResizing(false);
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      // Ignore if not captured
    }
    try {
      window.localStorage.setItem(CHAT_WIDTH_STORAGE_KEY, String(chatWidth));
    } catch {
      // Ignore storage errors
    }
  };

  useEffect(() => {
    setTitleDraft(record.title);
    setEditingTitle(false);
  }, [record.id, record.title]);

  useEffect(() => {
    if (focusImageId) {
      setLocalFocus({ id: focusImageId, trigger: focusTrigger + 1 });
    }
  }, [focusImageId, focusTrigger]);

  useEffect(() => {
    const el = streamRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [record.id, record.messages.length, Boolean(generatingInfo)]);

  const galleryById = useMemo(() => {
    const map: Record<string, GalleryItem> = {};
    for (const item of gallery) map[item.id] = item;
    return map;
  }, [gallery]);

  const assets = useMemo(() => gallery.filter((g) => g.kind === 'asset'), [gallery]);
  const enabledProviders = useMemo(
    () => config.providerProfiles.filter((p) => p.enabled !== false),
    [config.providerProfiles],
  );
  const activeProvider = useMemo(
    () => enabledProviders.find((p) => p.id === record.params.profileId) ?? enabledProviders[0] ?? null,
    [enabledProviders, record.params.profileId],
  );
  const pendingSwitchProvider = useMemo(
    () => (pendingProviderId ? enabledProviders.find((p) => p.id === pendingProviderId) ?? null : null),
    [enabledProviders, pendingProviderId],
  );

  const annotatingItem = annotatingImageId ? galleryById[annotatingImageId] ?? null : null;

  const commitTitle = () => {
    const trimmed = titleDraft.trim();
    setEditingTitle(false);
    if (trimmed && trimmed !== record.title) {
      onRenameRecord(trimmed);
    } else {
      setTitleDraft(record.title);
    }
  };

  const panToImage = (imageId?: string) => {
    if (!imageId) return;
    setLocalFocus((prev) => ({ id: imageId, trigger: prev.trigger + 1 }));
  };

  return (
    <div
      ref={studioRef}
      className={`dimo-draw-studio ${isResizing ? 'is-resizing' : ''}`}
    >
      {/* Left Infinite Canvas (Floating navigation capsule sits inside its left edge) */}
      <InfiniteCanvas
        record={record}
        galleryById={galleryById}
        resolveImageUrl={(item) => resolveImageUrl(item)}
        focusImageId={localFocus.id}
        focusTrigger={localFocus.trigger}
        onSnapshotChange={onSnapshotChange}
        onOpenAnnotator={(imgId) => onOpenAnnotator(imgId)}
        onToggleStar={onToggleStar}
        onOpenContextMenu={onOpenContextMenu}
        onBatchAction={onBatchCanvasAction}
      >
        {annotatingItem ? (
          <AnnotationOverlay
            image={annotatingItem}
            imageUrl={resolveImageUrl(annotatingItem)}
            initialAnnotations={
              record.annotationDraft && record.annotationDraft.imageId === annotatingItem.id
                ? record.annotationDraft.annotations
                : undefined
            }
            onClose={() => onOpenAnnotator(null)}
            onSendAnnotations={onSendAnnotations}
          />
        ) : null}
      </InfiniteCanvas>

      {/* Draggable Split Resize Handle */}
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="拖动调整画布与会话栏宽度"
        title="拖动调整宽度，双击重置"
        className={`dimo-draw-resizer ${isResizing ? 'active' : ''}`}
        onPointerDown={handleResizePointerDown}
        onPointerMove={handleResizePointerMove}
        onPointerUp={handleResizePointerUp}
        onPointerCancel={handleResizePointerUp}
        onDoubleClick={() => {
          setChatWidth(DEFAULT_CHAT_WIDTH);
          try {
            window.localStorage.setItem(CHAT_WIDTH_STORAGE_KEY, String(DEFAULT_CHAT_WIDTH));
          } catch {
            // Ignore
          }
        }}
      >
        <span className="dimo-draw-resizer-grip" aria-hidden="true" />
      </div>

      {/* Right Conversation Column (Resizable width, ZERO decorative horizontal dividers) */}
      <aside className="dimo-draw-chat" style={{ width: `${chatWidth}px` }}>
        <div className="dimo-draw-chat-header">
          <div className="dimo-draw-record-title-wrap">
            <span className="dimo-draw-save-dot" title="会话与无限画布状态已自动保存" />
            {editingTitle ? (
              <input
                type="text"
                className="dimo-draw-record-title-input"
                value={titleDraft}
                autoFocus
                aria-label="编辑绘画记录标题"
                onChange={(e) => setTitleDraft(e.target.value)}
                onBlur={commitTitle}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') commitTitle();
                  if (e.key === 'Escape') {
                    setTitleDraft(record.title);
                    setEditingTitle(false);
                  }
                }}
              />
            ) : (
              <button
                type="button"
                className="dimo-draw-record-title"
                title="点击重命名绘画记录"
                onClick={() => setEditingTitle(true)}
              >
                {record.title}
              </button>
            )}
            {record.origin === 'cli' ? (
              <span className="dimo-draw-badge dimo-draw-badge-cli">CLI 子代理</span>
            ) : null}
          </div>

          <div className="dimo-draw-toolbar-group">
            {enabledProviders.length > 0 ? (
              <TahoeSelect
                size="sm"
                align="right"
                className="dimo-draw-header-provider-select"
                ariaLabel="选择当前生图模型服务商"
                value={activeProvider?.id ?? ''}
                placeholder={t('noProviderConfigured')}
                options={enabledProviders.map((p, idx) => ({
                  value: p.id,
                  label: p.name,
                  badge: idx === 0 ? t('defaultProviderBadge') : undefined,
                }))}
                onChange={(nextId) => {
                  if (nextId && nextId !== activeProvider?.id) {
                    setPendingProviderId(nextId);
                  }
                }}
              />
            ) : (
              <button
                type="button"
                className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
                onClick={onOpenSettings}
              >
                <SettingsIcon size={12} />
                配置服务商
              </button>
            )}
            <button
              type="button"
              className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm"
              onClick={onOpenRecords}
            >
              记录
            </button>
            <button
              type="button"
              className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
              onClick={onCreateRecord}
            >
              <PlusIcon size={12} />
              新建
            </button>
          </div>
        </div>

        {/* Message Stream */}
        <div className="dimo-draw-chat-stream" ref={streamRef}>
          {record.messages.length === 0 && !generatingInfo ? (
            <div className="dimo-draw-chat-empty">
              新无限画布已就绪。输入画面描述，或在下方配置参数与插入{' '}
              <span className="dimo-draw-skill-token">
                <SparklesIcon size={11} />
                <span>$技能</span>
              </span>{' '}
              Token 后开始绘制。
            </div>
          ) : (
            record.messages.map((msg) => {
              if (msg.role === 'system') {
                return (
                  <div key={msg.id} className="dimo-draw-system-notice" role="status">
                    <span className="dimo-draw-system-notice-pill">{msg.text}</span>
                  </div>
                );
              }
              if (msg.role === 'user') {
                const annos = collectMessageAnnotations(msg);
                return (
                  <div key={msg.id} className="dimo-draw-user-turn">
                    {/* Sent attachments strictly ABOVE user message bubble */}
                    {msg.attachments && msg.attachments.length > 0 ? (
                      <div className="dimo-draw-sent-attachments">
                        {msg.attachments.map((att, idx) => {
                          const src =
                            att.previewUrl ||
                            (att.annotatedPreviewBlobId
                              ? resolveImageUrl(att.annotatedPreviewBlobId)
                              : '') ||
                            (att.imageId && galleryById[att.imageId]
                              ? resolveImageUrl(galleryById[att.imageId])
                              : '') ||
                            resolveImageUrl(att.blobId);
                          return (
                            <button
                              key={`${msg.id}_att_${idx}`}
                              type="button"
                              className="dimo-draw-sent-thumb"
                              title={att.label}
                              onClick={() => panToImage(att.imageId)}
                            >
                              {src ? <img src={src} alt={att.label} /> : null}
                            </button>
                          );
                        })}
                      </div>
                    ) : null}

                    <div className="dimo-draw-msg-bubble">
                      <div>{renderMessageTextWithTokens(msg.text)}</div>
                      {annos.length > 0 ? (
                        <div className="dimo-draw-anno-summary-list">
                          {annos.map((ann) => (
                            <div key={ann.index} className="dimo-draw-anno-summary-item">
                              <span className="dimo-draw-anno-num">{ann.index}</span>
                              <span>{ann.note}</span>
                            </div>
                          ))}
                        </div>
                      ) : null}
                    </div>
                  </div>
                );
              }

              const oc = msg.outputContainer;
              const showStatusBadge =
                oc && (oc.status === 'running' || oc.status === 'partial_failed' || oc.status === 'failed');

              return (
                <div key={msg.id} className="dimo-draw-assistant">
                  {!oc && msg.text ? (
                    <div className="dimo-draw-assistant-row">
                      <div className="dimo-draw-msg-text">{msg.text}</div>
                      <span className="dimo-draw-assistant-time dimo-draw-tnum">
                        {formatMessageTime(msg.createdAt)}
                      </span>
                    </div>
                  ) : null}

                  {oc ? (
                    <div
                      className={`dimo-draw-result-card ${oc.items.length === 1 ? 'single' : ''}`}
                    >
                      {showStatusBadge ? (
                        <div className="dimo-draw-result-status">
                          {oc.status === 'running' ? (
                            <span className="dimo-draw-badge dimo-draw-badge-cli dimo-draw-tnum">
                              生成中 {oc.completed}/{oc.total}
                            </span>
                          ) : oc.status === 'partial_failed' ? (
                            <span className="dimo-draw-badge dimo-draw-badge-warn">部分失败</span>
                          ) : (
                            <span className="dimo-draw-badge dimo-draw-badge-danger">生成失败</span>
                          )}
                        </div>
                      ) : null}

                      <div
                        className={`dimo-draw-thumb-grid ${oc.items.length === 1 ? 'single' : ''}`}
                      >
                        {oc.items.map((item, idx) => {
                          if (item.status === 'done' && item.imageId) {
                            const gal = galleryById[item.imageId];
                            const src = gal ? resolveImageUrl(gal) : '';
                            return (
                              <button
                                key={`${oc.batchId}_${idx}`}
                                type="button"
                                className="dimo-draw-chat-thumb"
                                title="点击在画布中定位 · 右键更多操作"
                                onClick={() => panToImage(item.imageId)}
                                onContextMenu={(e) => onOpenContextMenu(e, item.imageId!)}
                              >
                                {src ? <img src={src} alt={gal?.title ?? '生成图片'} /> : null}
                              </button>
                            );
                          }

                          if (item.status === 'error') {
                            return (
                              <div
                                key={`${oc.batchId}_${idx}`}
                                className="dimo-draw-chat-thumb-state"
                              >
                                <span style={{ color: 'var(--draw-status-danger)' }}>
                                  {item.errorMessage || '生成失败'}
                                </span>
                                {onRetryBatchItem ? (
                                  <button
                                    type="button"
                                    className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-xs"
                                    onClick={() => onRetryBatchItem(msg.id, idx)}
                                  >
                                    <RefreshIcon size={11} />
                                    重试
                                  </button>
                                ) : null}
                              </div>
                            );
                          }

                          return (
                            <div
                              key={`${oc.batchId}_${idx}`}
                              className="dimo-draw-chat-thumb-state dimo-draw-tnum"
                            >
                              <span>{item.status === 'running' ? '绘制中…' : '排队中…'}</span>
                            </div>
                          );
                        })}
                      </div>
                    </div>
                  ) : null}
                </div>
              );
            })
          )}
          {generatingInfo ? (
            <StreamGeneratingStatus
              label={generatingInfo.label}
              startedAt={generatingInfo.startedAt}
            />
          ) : null}
        </div>

        {/* Grounded Composer Stack (ZERO top horizontal divider) */}
        <ComposerPanel
          text={composerText}
          params={record.params}
          providerProfiles={config.providerProfiles}
          skills={skills}
          assets={assets}
          draftSkillIds={draftSkillIds}
          pendingAttachments={pendingAttachments}
          isGenerating={isGenerating}
          resolveImageUrl={(item) => resolveImageUrl(item)}
          onTextChange={onComposerTextChange}
          onParamsChange={onUpdateParams}
          onToggleDraftSkill={onToggleDraftSkill}
          onAddAttachment={onAddAttachment}
          onRemoveAttachment={onRemoveAttachment}
          onClearAttachments={onClearAttachments}
          onSend={onSend}
          onNavigateSkills={onOpenSkills}
          onOpenSettings={onOpenSettings}
        />
      </aside>

      {/* Confirmation Modal when switching Image Provider inside Studio */}
      {pendingSwitchProvider ? (
        <div
          className="dimo-draw-modal-backdrop"
          role="dialog"
          aria-modal="true"
          aria-label={t('switchProviderTitle')}
          onClick={() => setPendingProviderId(null)}
        >
          <div className="dimo-draw-modal" onClick={(e) => e.stopPropagation()}>
            <div className="dimo-draw-modal-title">{t('switchProviderTitle')}</div>
            <div className="dimo-draw-modal-body">{t('switchProviderConfirmMsg')}</div>
            <div className="dimo-draw-modal-actions">
              <button
                type="button"
                className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm"
                onClick={() => setPendingProviderId(null)}
              >
                {t('cancel')}
              </button>
              <button
                type="button"
                className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm"
                onClick={() => {
                  const targetId = pendingSwitchProvider.id;
                  setPendingProviderId(null);
                  onSwitchProvider(targetId);
                }}
              >
                {t('switchProviderConfirmBtn')}
              </button>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
