import React, { useMemo, useState } from 'react';
import type { DrawingRecord, GalleryItem } from '../types';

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
    candidate.thumbDataUrl ||
    candidate.dataUrl ||
    candidate.thumbUrl ||
    candidate.imageUrl ||
    candidate.url ||
    null
  );
}

function formatUpdatedAt(iso?: string): string {
  if (!iso) return '刚刚';
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  const diffMs = Date.now() - date.getTime();
  if (diffMs < 60_000) return '刚刚';
  if (diffMs < 3_600_000) return `${Math.max(1, Math.floor(diffMs / 60_000))} 分钟前`;
  if (diffMs < 86_400_000) return `${Math.floor(diffMs / 3_600_000)} 小时前`;
  const month = String(date.getMonth() + 1).padStart(2, '0');
  const day = String(date.getDate()).padStart(2, '0');
  const hour = String(date.getHours()).padStart(2, '0');
  const min = String(date.getMinutes()).padStart(2, '0');
  return `${month}-${day} ${hour}:${min}`;
}

function MosaicSlot({ src, label }: { src: string | null; label: string }) {
  if (src) {
    return (
      <div
        className="dimo-draw-mosaic-cell"
        style={{
          position: 'relative',
          overflow: 'hidden',
          background: 'var(--surface-frame, var(--muted, #f4f4f4))',
        }}
      >
        <img
          src={src}
          alt={label}
          loading="lazy"
          style={{
            width: '100%',
            height: '100%',
            objectFit: 'cover',
            display: 'block',
          }}
        />
      </div>
    );
  }

  return (
    <div
      className="dimo-draw-mosaic-cell"
      style={{
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        background: 'var(--surface-frame, var(--muted, #f4f4f4))',
        color: 'var(--text-faint, var(--muted-foreground, #a3a3a3))',
      }}
      aria-hidden="true"
    >
      <svg
        width="18"
        height="18"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
        strokeLinejoin="round"
        style={{ opacity: 0.45 }}
      >
        <rect x="3" y="3" width="18" height="18" rx="3" />
        <circle cx="9" cy="9" r="1.8" />
        <path d="m21 15-4-4a2 2 0 0 0-2.8 0L6 21" />
      </svg>
    </div>
  );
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
      const modelMatch = (rec.params?.modelId || '').toLowerCase().includes(q);
      return titleMatch || modelMatch;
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
    <div
      className="dimo-draw-page-scroll"
      style={{
        flex: 1,
        overflowY: 'auto',
        padding: '20px 24px',
        background: 'var(--surface-page, var(--background))',
        color: 'var(--text-strong, var(--foreground))',
      }}
    >
      <div
        className="dimo-draw-page-header"
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: '12px',
          flexWrap: 'wrap',
          marginBottom: '16px',
        }}
      >
        <div>
          <div style={{ fontSize: '16px', fontWeight: 600, letterSpacing: '-0.01em' }}>
            绘画记录
          </div>
          <div
            style={{
              fontSize: '12px',
              color: 'var(--text-muted, var(--muted-foreground))',
              marginTop: '2px',
            }}
          >
            完整保存左侧对话、参数、画布节点排布与视口缩放；CLI 子代理生图自动归档于此
          </div>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: '8px', flexWrap: 'wrap' }}>
          <div
            role="tablist"
            aria-label="来源筛选"
            style={{
              display: 'inline-flex',
              padding: '2px',
              borderRadius: '8px',
              background: 'var(--surface-control, rgba(128,128,128,0.1))',
              gap: '2px',
            }}
          >
            {(
              [
                ['all', `全部 (${counts.all})`],
                ['studio', `画室 (${counts.studio})`],
                ['cli', `CLI 子代理 (${counts.cli})`],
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
                  style={{
                    height: '26px',
                    padding: '0 9px',
                    border: 'none',
                    borderRadius: '6px',
                    fontSize: '11px',
                    fontWeight: 500,
                    fontVariantNumeric: 'tabular-nums',
                    cursor: 'pointer',
                    background: active
                      ? 'var(--surface-raised, var(--card))'
                      : 'transparent',
                    color: active
                      ? 'var(--text-strong, var(--foreground))'
                      : 'var(--text-muted, var(--muted-foreground))',
                    boxShadow: active ? '0 1px 2px rgba(0,0,0,0.08)' : 'none',
                  }}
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
            placeholder="搜索记录标题或模型…"
            aria-label="搜索绘画记录"
            style={{
              height: '30px',
              width: '188px',
              padding: '0 10px',
              borderRadius: '10px',
              border: '1px solid var(--border-subtle, var(--border))',
              background: 'var(--surface-raised, var(--card))',
              color: 'var(--text-strong, var(--foreground))',
              fontSize: '12px',
              outline: 'none',
            }}
          />

          <button
            type="button"
            className="dimo-draw-btn dimo-draw-btn-primary"
            onClick={onCreateRecord}
            style={{
              height: '30px',
              padding: '0 12px',
              borderRadius: '10px',
              border: '1px solid transparent',
              background: 'var(--ink-primary, var(--primary, #1B1B1B))',
              color: 'var(--ink-primary-fg, var(--primary-foreground, #ffffff))',
              fontSize: '12px',
              fontWeight: 500,
              cursor: 'pointer',
            }}
          >
            + 新建绘画记录
          </button>
        </div>
      </div>

      {filteredRecords.length === 0 ? (
        <div
          style={{
            padding: '44px 20px',
            borderRadius: '12px',
            border: '1px solid var(--border-subtle, var(--border))',
            background: 'var(--surface-card, var(--card))',
            textAlign: 'center',
            color: 'var(--text-muted, var(--muted-foreground))',
            fontSize: '13px',
          }}
        >
          <div>{query.trim() ? '没有匹配的绘画记录' : '暂无绘画记录'}</div>
          <button
            type="button"
            onClick={onCreateRecord}
            style={{
              marginTop: '12px',
              height: '30px',
              padding: '0 12px',
              borderRadius: '10px',
              border: '1px solid var(--border-subtle, var(--border))',
              background: 'var(--surface-raised, var(--card))',
              color: 'var(--text-strong, var(--foreground))',
              fontSize: '12px',
              fontWeight: 500,
              cursor: 'pointer',
            }}
          >
            + 创建首条画室记录
          </button>
        </div>
      ) : (
        <div
          className="dimo-draw-grid-3"
          style={{
            display: 'grid',
            gridTemplateColumns: 'repeat(3, minmax(0, 1fr))',
            gap: '14px',
          }}
        >
          {filteredRecords.map((rec) => {
            const isActive = rec.id === activeRecordId;
            const isEditing = editingId === rec.id;
            const isConfirmingDelete = confirmDeleteId === rec.id;
            const isBusy = pendingActionId === rec.id;
            const nodes = Array.isArray(rec.nodes) ? rec.nodes : [];
            const messages = Array.isArray(rec.messages) ? rec.messages : [];
            const zoomPct = Math.round((rec.viewport?.zoom ?? 1) * 100);
            const previewItems = nodes
              .slice(-3)
              .reverse()
              .map((node) => imageMap[node.imageId]);

            const slot0 = resolveImageSrc(previewItems[0]);
            const slot1 = resolveImageSrc(previewItems[1]);
            const slot2 = resolveImageSrc(previewItems[2]);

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
                className="dimo-draw-surface-card"
                style={{
                  background: 'var(--surface-card, var(--card))',
                  border: isActive
                    ? '1.5px solid var(--ink-primary, var(--primary, #1B1B1B))'
                    : '1px solid var(--border-subtle, var(--border))',
                  borderRadius: '12px',
                  overflow: 'hidden',
                  display: 'flex',
                  flexDirection: 'column',
                  cursor: 'pointer',
                  opacity: isBusy ? 0.65 : 1,
                  transition: 'border-color 140ms ease-out',
                }}
              >
                {/* 3-slot image preview mosaic */}
                <div
                  style={{
                    height: '126px',
                    display: 'grid',
                    gridTemplateColumns: '1.45fr 1fr',
                    gap: '2px',
                    background: 'var(--border-subtle, rgba(128,128,128,0.12))',
                  }}
                >
                  <MosaicSlot src={slot0} label={`${rec.title} 预览 1`} />
                  <div
                    style={{
                      display: 'grid',
                      gridTemplateRows: '1fr 1fr',
                      gap: '2px',
                    }}
                  >
                    <MosaicSlot src={slot1} label={`${rec.title} 预览 2`} />
                    <MosaicSlot src={slot2} label={`${rec.title} 预览 3`} />
                  </div>
                </div>

                {/* Card Body */}
                <div
                  style={{
                    padding: '12px',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: '8px',
                    flex: 1,
                  }}
                >
                  <div
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: '8px',
                    }}
                  >
                    {isEditing ? (
                      <input
                        type="text"
                        value={editingTitle}
                        autoFocus
                        onClick={(e) => e.stopPropagation()}
                        onChange={(e) => setEditingTitle(e.target.value)}
                        onBlur={() => void commitRename(rec.id)}
                        onKeyDown={(e) => {
                          e.stopPropagation();
                          if (e.key === 'Enter') {
                            void commitRename(rec.id);
                          } else if (e.key === 'Escape') {
                            setEditingId(null);
                          }
                        }}
                        style={{
                          flex: 1,
                          minWidth: 0,
                          height: '26px',
                          padding: '0 7px',
                          borderRadius: '6px',
                          border: '1px solid var(--ink-primary, var(--primary))',
                          background: 'var(--surface-raised, var(--card))',
                          color: 'var(--text-strong, var(--foreground))',
                          fontSize: '12px',
                          fontWeight: 600,
                          outline: 'none',
                        }}
                      />
                    ) : (
                      <div
                        style={{
                          fontSize: '13px',
                          fontWeight: 600,
                          whiteSpace: 'nowrap',
                          overflow: 'hidden',
                          textOverflow: 'ellipsis',
                          minWidth: 0,
                        }}
                        title={rec.title}
                      >
                        {rec.title || '未命名画室'}
                      </div>
                    )}

                    <span
                      style={{
                        display: 'inline-flex',
                        alignItems: 'center',
                        height: '20px',
                        padding: '0 7px',
                        borderRadius: '9999px',
                        fontSize: '10px',
                        fontWeight: 500,
                        flexShrink: 0,
                        background:
                          rec.origin === 'cli'
                            ? 'var(--status-info-bg, rgba(59,130,246,0.12))'
                            : 'var(--surface-control, rgba(128,128,128,0.1))',
                        color:
                          rec.origin === 'cli'
                            ? 'var(--status-info-text, #2563eb)'
                            : 'var(--text-muted, var(--muted-foreground))',
                      }}
                    >
                      {rec.origin === 'cli' ? 'CLI 子代理' : '画室'}
                    </span>
                  </div>

                  {/* Tabular stats */}
                  <div
                    style={{
                      fontSize: '11px',
                      color: 'var(--text-muted, var(--muted-foreground))',
                      fontVariantNumeric: 'tabular-nums',
                    }}
                  >
                    对话 {messages.length} 条 · 画布 {nodes.length} 张 · 视口 {zoomPct}%
                  </div>

                  {/* Model / Ratio badges */}
                  <div style={{ display: 'flex', flexWrap: 'wrap', gap: '5px' }}>
                    {rec.params?.modelId ? (
                      <span
                        style={{
                          display: 'inline-flex',
                          alignItems: 'center',
                          height: '20px',
                          padding: '0 7px',
                          borderRadius: '6px',
                          fontSize: '10px',
                          fontWeight: 500,
                          background: 'var(--surface-control, rgba(128,128,128,0.08))',
                          color: 'var(--text-muted, var(--muted-foreground))',
                          maxWidth: '170px',
                          overflow: 'hidden',
                          textOverflow: 'ellipsis',
                          whiteSpace: 'nowrap',
                        }}
                        title={rec.params.modelId}
                      >
                        {rec.params.modelId}
                      </span>
                    ) : null}
                    <span
                      style={{
                        display: 'inline-flex',
                        alignItems: 'center',
                        height: '20px',
                        padding: '0 7px',
                        borderRadius: '6px',
                        fontSize: '10px',
                        fontWeight: 500,
                        fontVariantNumeric: 'tabular-nums',
                        background: 'var(--surface-control, rgba(128,128,128,0.08))',
                        color: 'var(--text-muted, var(--muted-foreground))',
                      }}
                    >
                      {rec.params?.ratio || '16:9'} · {rec.params?.resolution || '2K'}
                    </span>
                    {isActive ? (
                      <span
                        style={{
                          display: 'inline-flex',
                          alignItems: 'center',
                          height: '20px',
                          padding: '0 7px',
                          borderRadius: '6px',
                          fontSize: '10px',
                          fontWeight: 500,
                          background: 'var(--status-success-bg, rgba(134,179,0,0.14))',
                          color: 'var(--status-success-text, #445c00)',
                        }}
                      >
                        当前画室
                      </span>
                    ) : null}
                  </div>

                  {/* Footer: timestamp + rename/delete actions */}
                  <div
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: '8px',
                      marginTop: 'auto',
                      paddingTop: '4px',
                    }}
                  >
                    <span
                      style={{
                        fontSize: '11px',
                        color: 'var(--text-subtle, var(--muted-foreground))',
                        fontVariantNumeric: 'tabular-nums',
                      }}
                    >
                      更新于 {formatUpdatedAt(rec.updatedAt)}
                    </span>

                    <div
                      style={{ display: 'flex', alignItems: 'center', gap: '4px' }}
                      onClick={(e) => e.stopPropagation()}
                    >
                      {isConfirmingDelete ? (
                        <>
                          <button
                            type="button"
                            onClick={(e) => void commitDelete(rec.id, e)}
                            style={{
                              height: '24px',
                              padding: '0 8px',
                              borderRadius: '6px',
                              border: 'none',
                              background: 'rgba(245, 24, 24, 0.14)',
                              color: 'var(--status-danger, #dc2626)',
                              fontSize: '11px',
                              fontWeight: 500,
                              cursor: 'pointer',
                            }}
                          >
                            确认删除
                          </button>
                          <button
                            type="button"
                            onClick={(e) => {
                              e.stopPropagation();
                              setConfirmDeleteId(null);
                            }}
                            style={{
                              height: '24px',
                              padding: '0 7px',
                              borderRadius: '6px',
                              border: 'none',
                              background: 'transparent',
                              color: 'var(--text-muted, var(--muted-foreground))',
                              fontSize: '11px',
                              cursor: 'pointer',
                            }}
                          >
                            取消
                          </button>
                        </>
                      ) : (
                        <>
                          <button
                            type="button"
                            onClick={(e) => startRename(rec, e)}
                            title="重命名记录"
                            style={{
                              height: '24px',
                              padding: '0 7px',
                              borderRadius: '6px',
                              border: 'none',
                              background: 'transparent',
                              color: 'var(--text-muted, var(--muted-foreground))',
                              fontSize: '11px',
                              cursor: 'pointer',
                            }}
                          >
                            重命名
                          </button>
                          <button
                            type="button"
                            onClick={(e) => {
                              e.stopPropagation();
                              setEditingId(null);
                              setConfirmDeleteId(rec.id);
                            }}
                            title="删除记录"
                            style={{
                              height: '24px',
                              padding: '0 7px',
                              borderRadius: '6px',
                              border: 'none',
                              background: 'transparent',
                              color: 'var(--text-muted, var(--muted-foreground))',
                              fontSize: '11px',
                              cursor: 'pointer',
                            }}
                          >
                            删除
                          </button>
                        </>
                      )}
                    </div>
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
