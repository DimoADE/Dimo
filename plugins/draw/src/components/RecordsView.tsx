import React, { useMemo, useState } from 'react';
import { EMPTY_RECORD_PLACEHOLDER_16_9 } from '../data/templateCovers';
import type { DrawingRecord, GalleryItem } from '../types';
import { AnnotateIcon, PlusIcon, TrashIcon } from './Icons';

export interface RecordsViewProps {
  records: DrawingRecord[];
  activeRecordId: string | null;
  imageMap: Record<string, GalleryItem>;
  onOpenRecord: (recordId: string) => void;
  onCreateRecord: () => void;
  onRenameRecord: (recordId: string, title: string) => Promise<void> | void;
  onDeleteRecord: (recordId: string) => Promise<void> | void;
}

type OriginFilter = 'all' | 'studio' | 'cli';

function resolveImageSrc(item: GalleryItem | undefined): string | null {
  if (!item) return null;
  const candidate = item as GalleryItem & {
    thumbDataUrl?: string;
    dataUrl?: string;
    thumbUrl?: string;
    imageUrl?: string;
    url?: string;
  };
  return (
    candidate.dataUrl ||
    candidate.thumbDataUrl ||
    candidate.imageUrl ||
    candidate.thumbUrl ||
    candidate.url ||
    null
  );
}

function getRecordPromptCaption(rec: DrawingRecord): string {
  const firstUser = (rec.messages ?? []).find((m) => m.role === 'user' && m.text?.trim());
  if (firstUser?.text?.trim()) return firstUser.text.trim();
  return rec.title || '未命名画室';
}

export function RecordsView({
  records,
  activeRecordId,
  imageMap,
  onOpenRecord,
  onCreateRecord,
  onRenameRecord,
  onDeleteRecord,
}: RecordsViewProps) {
  const [originFilter, setOriginFilter] = useState<OriginFilter>('all');
  const [query, setQuery] = useState('');
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editingTitle, setEditingTitle] = useState('');
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [pendingActionId, setPendingActionId] = useState<string | null>(null);

  const counts = useMemo(() => {
    let studio = 0;
    let cli = 0;
    for (const rec of records) {
      if (rec.origin === 'cli') cli += 1;
      else studio += 1;
    }
    return { all: records.length, studio, cli };
  }, [records]);

  const filteredRecords = useMemo(() => {
    const q = query.trim().toLowerCase();
    return records.filter((rec) => {
      if (originFilter !== 'all' && rec.origin !== originFilter) return false;
      if (!q) return true;
      const titleMatch = (rec.title || '').toLowerCase().includes(q);
      const promptMatch = getRecordPromptCaption(rec).toLowerCase().includes(q);
      const modelMatch = (rec.params?.modelId || '').toLowerCase().includes(q);
      return titleMatch || promptMatch || modelMatch;
    });
  }, [records, originFilter, query]);

  const startRename = (rec: DrawingRecord, e: React.MouseEvent) => {
    e.stopPropagation();
    setConfirmDeleteId(null);
    setEditingId(rec.id);
    setEditingTitle(rec.title || '');
  };

  const commitRename = async (recordId: string) => {
    const next = editingTitle.trim();
    setEditingId(null);
    if (!next) return;
    setPendingActionId(recordId);
    try {
      await onRenameRecord(recordId, next);
    } finally {
      setPendingActionId(null);
    }
  };

  const commitDelete = async (recordId: string, e: React.MouseEvent) => {
    e.stopPropagation();
    setPendingActionId(recordId);
    try {
      await onDeleteRecord(recordId);
    } finally {
      setConfirmDeleteId(null);
      setPendingActionId(null);
    }
  };

  return (
    <div className="dimo-draw-page-scroll">
      <div className="dimo-draw-page-header">
        <div>
          <div className="dimo-draw-page-title">绘画记录</div>
          <div className="dimo-draw-page-sub">
            完整保存对话、参数与无限画布状态；CLI 子代理生图自动归档于此
          </div>
        </div>

        <div className="dimo-draw-toolbar-group" style={{ flexWrap: 'wrap' }}>
          <div className="dimo-draw-seg-control" role="tablist" aria-label="来源筛选">
            {(
              [
                ['all', `全部 (${counts.all})`],
                ['studio', `画室 (${counts.studio})`],
                ['cli', `CLI (${counts.cli})`],
              ] as const
            ).map(([key, label]) => {
              const active = originFilter === key;
              return (
                <button
                  key={key}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => setOriginFilter(key)}
                  className={`dimo-draw-seg-item dimo-draw-tnum ${active ? 'active' : ''}`}
                >
                  {label}
                </button>
              );
            })}
          </div>

          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索提示词或记录…"
            aria-label="搜索绘画记录"
            className="dimo-draw-input"
            style={{ width: 184 }}
          />

          <button
            type="button"
            className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm"
            onClick={onCreateRecord}
          >
            <PlusIcon size={12} />
            新建绘画记录
          </button>
        </div>
      </div>

      {filteredRecords.length === 0 ? (
        <div className="dimo-draw-gallery-empty">
          <div>{query.trim() ? '没有匹配的绘画记录' : '暂无绘画记录'}</div>
          <button
            type="button"
            onClick={onCreateRecord}
            className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
            style={{ marginTop: 12 }}
          >
            <PlusIcon size={12} />
            创建首条画室记录
          </button>
        </div>
      ) : (
        <div className="dimo-draw-masonry-grid cols-3">
          {filteredRecords.map((rec) => {
            const isActive = rec.id === activeRecordId;
            const isEditing = editingId === rec.id;
            const isConfirmingDelete = confirmDeleteId === rec.id;
            const isBusy = pendingActionId === rec.id;
            const nodes = Array.isArray(rec.nodes) ? rec.nodes : [];

            // Strictly use the FIRST image of the drawing record (natural aspect ratio);
            // fallback to a clean 16:9 placeholder when the record has no images yet.
            let coverSrc: string | null = null;
            for (const node of nodes) {
              const resolved = resolveImageSrc(imageMap[node.imageId]);
              if (resolved) {
                coverSrc = resolved;
                break;
              }
            }
            const promptCaption = getRecordPromptCaption(rec);

            return (
              <div
                key={rec.id}
                role="button"
                tabIndex={0}
                onClick={() => {
                  if (!isEditing && !isConfirmingDelete) {
                    onOpenRecord(rec.id);
                  }
                }}
                onKeyDown={(e) => {
                  if (
                    (e.key === 'Enter' || e.key === ' ') &&
                    !isEditing &&
                    !isConfirmingDelete
                  ) {
                    e.preventDefault();
                    onOpenRecord(rec.id);
                  }
                }}
                className={`dimo-draw-record-tile ${isActive ? 'is-active' : ''}`}
                style={{ opacity: isBusy ? 0.65 : 1 }}
              >
                <img
                  src={coverSrc || EMPTY_RECORD_PLACEHOLDER_16_9}
                  alt={rec.title || '绘画记录'}
                  loading="lazy"
                  draggable={false}
                  className="dimo-draw-record-img"
                />

                {/* Top-left subtle origin / active indicators */}
                {rec.origin === 'cli' || isActive ? (
                  <div className="dimo-draw-record-top-badges">
                    {isActive ? (
                      <span className="dimo-draw-record-pill is-active">当前</span>
                    ) : null}
                    {rec.origin === 'cli' ? (
                      <span className="dimo-draw-record-pill">CLI</span>
                    ) : null}
                  </div>
                ) : null}

                {/* Top-right hover icon actions (rename / delete) */}
                <div
                  className="dimo-draw-media-tile-icons"
                  onClick={(e) => e.stopPropagation()}
                >
                  {isConfirmingDelete ? (
                    <>
                      <button
                        type="button"
                        className="dimo-draw-record-confirm-btn is-danger"
                        onClick={(e) => void commitDelete(rec.id, e)}
                      >
                        删除
                      </button>
                      <button
                        type="button"
                        className="dimo-draw-record-confirm-btn"
                        onClick={(e) => {
                          e.stopPropagation();
                          setConfirmDeleteId(null);
                        }}
                      >
                        取消
                      </button>
                    </>
                  ) : (
                    <>
                      <button
                        type="button"
                        className="dimo-draw-media-icon-btn"
                        title="重命名记录"
                        aria-label="重命名记录"
                        onClick={(e) => startRename(rec, e)}
                      >
                        <AnnotateIcon size={11} />
                      </button>
                      <button
                        type="button"
                        className="dimo-draw-media-icon-btn"
                        title="删除记录"
                        aria-label="删除记录"
                        onClick={(e) => {
                          e.stopPropagation();
                          setEditingId(null);
                          setConfirmDeleteId(rec.id);
                        }}
                      >
                        <TrashIcon size={11} />
                      </button>
                    </>
                  )}
                </div>

                {/* Bottom Black Gradient Overlay + White Prompt Text (NO white card body) */}
                <div className="dimo-draw-record-gradient">
                  {isEditing ? (
                    <input
                      type="text"
                      value={editingTitle}
                      autoFocus
                      className="dimo-draw-record-inline-input"
                      onClick={(e) => e.stopPropagation()}
                      onChange={(e) => setEditingTitle(e.target.value)}
                      onBlur={() => void commitRename(rec.id)}
                      onKeyDown={(e) => {
                        e.stopPropagation();
                        if (e.key === 'Enter') void commitRename(rec.id);
                        else if (e.key === 'Escape') setEditingId(null);
                      }}
                    />
                  ) : (
                    <div className="dimo-draw-record-prompt" title={promptCaption}>
                      {promptCaption}
                    </div>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
