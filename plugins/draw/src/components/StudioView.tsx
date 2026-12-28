import React, { useEffect, useMemo, useRef, useState } from 'react';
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
import { PlusIcon, RefreshIcon, SparklesIcon } from './Icons';
import { InfiniteCanvas } from './InfiniteCanvas';

export interface StudioViewProps {
  record: DrawingRecord;
  config: DrawPluginConfig;
  gallery: GalleryItem[];
  skills: DrawingSkill[];
  pendingAttachments: PendingAttachment[];
  draftSkillIds: string[];
  composerText: string;
  isGenerating?: boolean;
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
  onOpenContextMenu: (e: React.MouseEvent, imageId: string) => void;
  onReuseMessageParams: (params: ComposerDrawParams) => void;
  onRetryBatchItem?: (messageId: string, itemIndex: number) => void;
  onBatchCanvasAction: (action: 'batch-edit' | 'upscale' | 'export', imageIds: string[]) => void;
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

export function StudioView({
  record,
  config,
  gallery,
  skills,
  pendingAttachments,
  draftSkillIds,
  composerText,
  isGenerating = false,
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
  const [editingTitle, setEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState(record.title);
  const [localFocus, setLocalFocus] = useState<{ id: string | null; trigger: number }>({
    id: null,
    trigger: 0,
  });

  const streamRef = useRef<HTMLDivElement | null>(null);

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
  }, [record.id, record.messages.length]);

  const galleryById = useMemo(() => {
    const map: Record<string, GalleryItem> = {};
    for (const item of gallery) map[item.id] = item;
    return map;
  }, [gallery]);

  const assets = useMemo(() => gallery.filter((g) => g.kind === 'asset'), [gallery]);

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
    <div className="dimo-draw-studio">
      {/* Left Conversation Column (ZERO decorative horizontal dividers) */}
      <aside className="dimo-draw-chat">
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
          {record.messages.length === 0 ? (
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
                              <span className="dimo-draw-sent-label">{att.label}</span>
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
              const firstDoneImageId = oc?.items.find(
                (it) => it.status === 'done' && it.imageId,
              )?.imageId;

              return (
                <div key={msg.id} className="dimo-draw-assistant">
                  <div className="dimo-draw-assistant-head">
                    <span>绘图助手</span>
                    <span className="dimo-draw-tnum">{formatMessageTime(msg.createdAt)}</span>
                  </div>
                  {msg.text ? <div className="dimo-draw-msg-text">{msg.text}</div> : null}

                  {oc ? (
                    <div className="dimo-draw-result-card">
                      <div className="dimo-draw-result-head">
                        <span className="dimo-draw-tnum">
                          {oc.paramsSnapshot.modelId || '默认模型'} · {oc.paramsSnapshot.ratio} ·{' '}
                          {oc.paramsSnapshot.resolution} · {oc.completed}/{oc.total}
                        </span>
                        {oc.status === 'running' ? (
                          <span className="dimo-draw-badge dimo-draw-badge-cli dimo-draw-tnum">
                            生成中 {oc.completed}/{oc.total}
                          </span>
                        ) : oc.status === 'partial_failed' ? (
                          <span className="dimo-draw-badge dimo-draw-badge-warn">部分失败</span>
                        ) : oc.status === 'failed' ? (
                          <span className="dimo-draw-badge dimo-draw-badge-danger">失败</span>
                        ) : (
                          <span>点击定位至画布</span>
                        )}
                      </div>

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
                                title="点击平移无限画布定位此图"
                                onClick={() => panToImage(item.imageId)}
                              >
                                {src ? <img src={src} alt={gal?.title ?? '生成图片'} /> : null}
                                <span className="dimo-draw-chat-thumb-tag">
                                  {gal?.title ?? `#${idx + 1}`}
                                </span>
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

                      <div className="dimo-draw-result-foot">
                        {firstDoneImageId ? (
                          <button
                            type="button"
                            className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm"
                            onClick={() => onOpenAnnotator(firstDoneImageId)}
                          >
                            标注首图
                          </button>
                        ) : (
                          <span />
                        )}
                        <button
                          type="button"
                          className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm"
                          onClick={() => onReuseMessageParams(oc.paramsSnapshot)}
                        >
                          复用参数
                        </button>
                      </div>
                    </div>
                  ) : null}
                </div>
              );
            })
          )}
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

      {/* Right Infinite Canvas + Inline Annotation Overlay */}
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
    </div>
  );
}
