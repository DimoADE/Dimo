import React, { useMemo, useRef, useState } from 'react';
import type { DrawingRecord, GalleryItem } from '../types';

export interface GalleryViewProps {
  items: GalleryItem[];
  records: DrawingRecord[];
  initialTab?: 'outputs' | 'assets';
  onUploadAsset: (file: File) => Promise<void>;
  onToggleStar: (imageId: string) => Promise<void>;
  onReferenceAsset: (item: GalleryItem) => void;
  onOpenContextMenu: (e: React.MouseEvent, imageId: string) => void;
  onOpenRecordForImage?: (imageId: string) => void;
  onDeleteItem?: (imageId: string) => Promise<void>;
}

function getItemSrc(item: GalleryItem): string | null {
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

export function GalleryView({
  items,
  records,
  initialTab = 'outputs',
  onUploadAsset,
  onToggleStar,
  onReferenceAsset,
  onOpenContextMenu,
  onOpenRecordForImage,
  onDeleteItem,
}: GalleryViewProps) {
  const [tab, setTab] = useState<'outputs' | 'assets'>(initialTab);
  const [query, setQuery] = useState('');
  const [starredOnly, setStarredOnly] = useState(false);
  const [selectedTag, setSelectedTag] = useState<string | null>(null);
  const [uploading, setUploading] = useState(false);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const recordTitleById = useMemo(() => {
    const map: Record<string, string> = {};
    for (const rec of records) {
      map[rec.id] = rec.title || '未命名画室';
    }
    return map;
  }, [records]);

  const { outputs, assets } = useMemo(() => {
    const out: GalleryItem[] = [];
    const ast: GalleryItem[] = [];
    for (const item of items) {
      if (item.kind === 'asset') ast.push(item);
      else out.push(item);
    }
    return { outputs: out, assets: ast };
  }, [items]);

  const assetTags = useMemo(() => {
    const tagCounts = new Map<string, number>();
    for (const asset of assets) {
      for (const tag of asset.tags ?? []) {
        const clean = String(tag).trim();
        if (!clean) continue;
        tagCounts.set(clean, (tagCounts.get(clean) ?? 0) + 1);
      }
    }
    return Array.from(tagCounts.entries()).sort((a, b) => b[1] - a[1]);
  }, [assets]);

  const visibleItems = useMemo(() => {
    const base = tab === 'outputs' ? outputs : assets;
    const q = query.trim().toLowerCase();
    return base.filter((item) => {
      if (tab === 'outputs' && starredOnly && !item.starred) return false;
      if (tab === 'assets' && selectedTag && !(item.tags ?? []).includes(selectedTag)) {
        return false;
      }
      if (!q) return true;
      const inTitle = (item.title || '').toLowerCase().includes(q);
      const inTags = (item.tags ?? []).some((t) => t.toLowerCase().includes(q));
      const inModel = (item.provenance?.modelId || '').toLowerCase().includes(q);
      const inPrompt = (item.provenance?.prompt || '').toLowerCase().includes(q);
      return inTitle || inTags || inModel || inPrompt;
    });
  }, [tab, outputs, assets, query, starredOnly, selectedTag]);

  const handleFileChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const files = e.target.files ? Array.from(e.target.files) : [];
    e.target.value = '';
    if (files.length === 0) return;
    setUploading(true);
    try {
      for (const file of files) {
        await onUploadAsset(file);
      }
      setTab('assets');
    } finally {
      setUploading(false);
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
      {/* Hidden local file input for importing reference assets */}
      <input
        ref={fileInputRef}
        type="file"
        accept="image/*"
        multiple
        onChange={(e) => void handleFileChange(e)}
        style={{ display: 'none' }}
      />

      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: '12px',
          flexWrap: 'wrap',
          marginBottom: '14px',
        }}
      >
        <div>
          <div style={{ fontSize: '16px', fontWeight: 600, letterSpacing: '-0.01em' }}>
            图片库
          </div>
          <div
            style={{
              fontSize: '12px',
              color: 'var(--text-muted, var(--muted-foreground))',
              marginTop: '2px',
            }}
          >
            严格区分「产物」与「素材」；产物右键或点 ⋯ 可直接溯源所属绘画记录
          </div>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: '8px', flexWrap: 'wrap' }}>
          {/* Segmented switcher: Outputs vs Assets */}
          <div
            role="tablist"
            aria-label="图片库分区"
            style={{
              display: 'inline-flex',
              padding: '2px',
              borderRadius: '8px',
              background: 'var(--surface-control, rgba(128,128,128,0.1))',
              gap: '2px',
            }}
          >
            <button
              type="button"
              role="tab"
              aria-selected={tab === 'outputs'}
              onClick={() => setTab('outputs')}
              style={{
                height: '26px',
                padding: '0 11px',
                border: 'none',
                borderRadius: '6px',
                fontSize: '12px',
                fontWeight: 500,
                fontVariantNumeric: 'tabular-nums',
                cursor: 'pointer',
                background:
                  tab === 'outputs' ? 'var(--surface-raised, var(--card))' : 'transparent',
                color:
                  tab === 'outputs'
                    ? 'var(--text-strong, var(--foreground))'
                    : 'var(--text-muted, var(--muted-foreground))',
                boxShadow: tab === 'outputs' ? '0 1px 2px rgba(0,0,0,0.08)' : 'none',
              }}
            >
              产物 ({outputs.length})
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={tab === 'assets'}
              onClick={() => setTab('assets')}
              style={{
                height: '26px',
                padding: '0 11px',
                border: 'none',
                borderRadius: '6px',
                fontSize: '12px',
                fontWeight: 500,
                fontVariantNumeric: 'tabular-nums',
                cursor: 'pointer',
                background:
                  tab === 'assets' ? 'var(--surface-raised, var(--card))' : 'transparent',
                color:
                  tab === 'assets'
                    ? 'var(--text-strong, var(--foreground))'
                    : 'var(--text-muted, var(--muted-foreground))',
                boxShadow: tab === 'assets' ? '0 1px 2px rgba(0,0,0,0.08)' : 'none',
              }}
            >
              素材 ({assets.length})
            </button>
          </div>

          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={tab === 'outputs' ? '搜索产物、模型或提示词…' : '搜索素材名称或标签…'}
            aria-label="搜索图片库"
            style={{
              height: '30px',
              width: '190px',
              padding: '0 10px',
              borderRadius: '10px',
              border: '1px solid var(--border-subtle, var(--border))',
              background: 'var(--surface-raised, var(--card))',
              color: 'var(--text-strong, var(--foreground))',
              fontSize: '12px',
              outline: 'none',
            }}
          />

          {tab === 'outputs' ? (
            <button
              type="button"
              onClick={() => setStarredOnly((v) => !v)}
              style={{
                height: '30px',
                padding: '0 10px',
                borderRadius: '10px',
                border: starredOnly
                  ? '1px solid var(--ink-primary, var(--primary))'
                  : '1px solid var(--border-subtle, var(--border))',
                background: starredOnly
                  ? 'var(--ink-primary, var(--primary))'
                  : 'var(--surface-raised, var(--card))',
                color: starredOnly
                  ? 'var(--ink-primary-fg, var(--primary-foreground))'
                  : 'var(--text-strong, var(--foreground))',
                fontSize: '12px',
                fontWeight: 500,
                cursor: 'pointer',
              }}
            >
              {starredOnly ? '★ 仅收藏' : '☆ 仅收藏'}
            </button>
          ) : null}

          <button
            type="button"
            disabled={uploading}
            onClick={() => fileInputRef.current?.click()}
            style={{
              height: '30px',
              padding: '0 12px',
              borderRadius: '10px',
              border: '1px solid var(--border-subtle, var(--border))',
              background: 'var(--surface-raised, var(--card))',
              color: 'var(--text-strong, var(--foreground))',
              fontSize: '12px',
              fontWeight: 500,
              cursor: uploading ? 'wait' : 'pointer',
            }}
          >
            {uploading ? '导入中…' : '+ 导入本地素材'}
          </button>
        </div>
      </div>

      {/* Hint Bar */}
      <div
        style={{
          padding: '8px 12px',
          borderRadius: '10px',
          background: 'var(--surface-frame, var(--muted, #f4f4f4))',
          fontSize: '12px',
          color: 'var(--text-muted, var(--muted-foreground))',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: '10px',
          marginBottom: '14px',
        }}
      >
        <span>
          {tab === 'outputs'
            ? '在任意产物卡片上右键（或点击右上角 ⋯），可打开所属绘画记录、进入标注修改、转存为素材参考、复用提示词参数或导出到项目目录。'
            : '点击素材卡片或「+ 引用」，立即装入左侧 Composer 独立附件 Drawer 并切回画室。'}
        </span>
        <span style={{ fontVariantNumeric: 'tabular-nums', flexShrink: 0 }}>
          共 {visibleItems.length} 项
        </span>
      </div>

      {/* Asset Tag Filter Chips */}
      {tab === 'assets' && assetTags.length > 0 ? (
        <div
          style={{
            display: 'flex',
            flexWrap: 'wrap',
            gap: '6px',
            marginBottom: '14px',
          }}
        >
          <button
            type="button"
            onClick={() => setSelectedTag(null)}
            style={{
              height: '24px',
              padding: '0 10px',
              borderRadius: '9999px',
              border: '1px solid var(--border-subtle, var(--border))',
              background:
                selectedTag === null
                  ? 'var(--ink-primary, var(--primary))'
                  : 'var(--surface-raised, var(--card))',
              color:
                selectedTag === null
                  ? 'var(--ink-primary-fg, var(--primary-foreground))'
                  : 'var(--text-muted, var(--muted-foreground))',
              fontSize: '11px',
              fontWeight: 500,
              cursor: 'pointer',
            }}
          >
            全部标签
          </button>
          {assetTags.map(([tag, count]) => {
            const active = selectedTag === tag;
            return (
              <button
                key={tag}
                type="button"
                onClick={() => setSelectedTag(active ? null : tag)}
                style={{
                  height: '24px',
                  padding: '0 10px',
                  borderRadius: '9999px',
                  border: '1px solid var(--border-subtle, var(--border))',
                  background: active
                    ? 'var(--ink-primary, var(--primary))'
                    : 'var(--surface-raised, var(--card))',
                  color: active
                    ? 'var(--ink-primary-fg, var(--primary-foreground))'
                    : 'var(--text-muted, var(--muted-foreground))',
                  fontSize: '11px',
                  fontWeight: 500,
                  fontVariantNumeric: 'tabular-nums',
                  cursor: 'pointer',
                }}
              >
                #{tag} ({count})
              </button>
            );
          })}
        </div>
      ) : null}

      {/* Grid */}
      {visibleItems.length === 0 ? (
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
          <div>
            {tab === 'outputs'
              ? '暂无生成产物，回到画室生成图片或通过 dimo x draw 创建'
              : '暂无参考素材，点击上方「+ 导入本地素材」或从产物转存'}
          </div>
          {tab === 'assets' ? (
            <button
              type="button"
              onClick={() => fileInputRef.current?.click()}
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
              选择本地图片导入
            </button>
          ) : null}
        </div>
      ) : (
        <div
          className="dimo-draw-grid-4"
          style={{
            display: 'grid',
            gridTemplateColumns: 'repeat(4, minmax(0, 1fr))',
            gap: '12px',
          }}
        >
          {visibleItems.map((item) => {
            const src = getItemSrc(item);
            const sourceRecordTitle = item.provenance?.recordId
              ? recordTitleById[item.provenance.recordId]
              : undefined;

            return (
              <div
                key={item.id}
                onContextMenu={
                  item.kind === 'output'
                    ? (e) => {
                        e.preventDefault();
                        onOpenContextMenu(e, item.id);
                      }
                    : undefined
                }
                onClick={() => {
                  if (item.kind === 'asset') {
                    onReferenceAsset(item);
                  }
                }}
                onDoubleClick={() => {
                  if (item.kind === 'output' && onOpenRecordForImage) {
                    onOpenRecordForImage(item.id);
                  }
                }}
                className="dimo-draw-surface-card"
                style={{
                  background: 'var(--surface-card, var(--card))',
                  border: '1px solid var(--border-subtle, var(--border))',
                  borderRadius: '12px',
                  overflow: 'hidden',
                  display: 'flex',
                  flexDirection: 'column',
                  cursor: item.kind === 'asset' ? 'pointer' : 'default',
                  transition: 'border-color 140ms ease-out',
                }}
              >
                {/* Media Frame */}
                <div
                  style={{
                    position: 'relative',
                    aspectRatio: '16 / 10',
                    background: 'var(--surface-frame, var(--muted, #f4f4f4))',
                    overflow: 'hidden',
                  }}
                >
                  {src ? (
                    <img
                      src={src}
                      alt={item.title}
                      loading="lazy"
                      style={{
                        width: '100%',
                        height: '100%',
                        objectFit: 'cover',
                        display: 'block',
                      }}
                    />
                  ) : (
                    <div
                      style={{
                        width: '100%',
                        height: '100%',
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'center',
                        fontSize: '11px',
                        color: 'var(--text-subtle, var(--muted-foreground))',
                      }}
                    >
                      {item.ratio || '1:1'}
                    </div>
                  )}

                  {/* Top-right floating controls */}
                  <div
                    style={{
                      position: 'absolute',
                      top: '7px',
                      right: '7px',
                      display: 'flex',
                      alignItems: 'center',
                      gap: '4px',
                    }}
                    onClick={(e) => e.stopPropagation()}
                  >
                    {item.kind === 'output' ? (
                      <>
                        <button
                          type="button"
                          onClick={() => void onToggleStar(item.id)}
                          title={item.starred ? '取消收藏' : '收藏产物'}
                          aria-label={item.starred ? '取消收藏' : '收藏产物'}
                          style={{
                            width: '26px',
                            height: '26px',
                            borderRadius: '7px',
                            border: '1px solid rgba(255,255,255,0.2)',
                            background: 'rgba(18,18,18,0.72)',
                            color: item.starred ? '#f2ae49' : '#ffffff',
                            fontSize: '12px',
                            cursor: 'pointer',
                            display: 'flex',
                            alignItems: 'center',
                            justifyContent: 'center',
                          }}
                        >
                          {item.starred ? '★' : '☆'}
                        </button>
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation();
                            onOpenContextMenu(e, item.id);
                          }}
                          title="更多操作（溯源记录 / 标注 / 导出）"
                          aria-label="更多操作"
                          style={{
                            width: '26px',
                            height: '26px',
                            borderRadius: '7px',
                            border: '1px solid rgba(255,255,255,0.2)',
                            background: 'rgba(18,18,18,0.72)',
                            color: '#ffffff',
                            fontSize: '14px',
                            lineHeight: 1,
                            cursor: 'pointer',
                            display: 'flex',
                            alignItems: 'center',
                            justifyContent: 'center',
                          }}
                        >
                          ⋯
                        </button>
                      </>
                    ) : (
                      <>
                        <button
                          type="button"
                          onClick={() => onReferenceAsset(item)}
                          style={{
                            height: '26px',
                            padding: '0 9px',
                            borderRadius: '7px',
                            border: '1px solid rgba(255,255,255,0.2)',
                            background: 'rgba(18,18,18,0.78)',
                            color: '#ffffff',
                            fontSize: '11px',
                            fontWeight: 500,
                            cursor: 'pointer',
                          }}
                        >
                          + 引用
                        </button>
                        {onDeleteItem ? (
                          <button
                            type="button"
                            onClick={() => void onDeleteItem(item.id)}
                            title="删除素材"
                            aria-label="删除素材"
                            style={{
                              width: '26px',
                              height: '26px',
                              borderRadius: '7px',
                              border: '1px solid rgba(255,255,255,0.2)',
                              background: 'rgba(18,18,18,0.72)',
                              color: '#ffffff',
                              fontSize: '12px',
                              cursor: 'pointer',
                              display: 'flex',
                              alignItems: 'center',
                              justifyContent: 'center',
                            }}
                          >
                            ×
                          </button>
                        ) : null}
                      </>
                    )}
                  </div>
                </div>

                {/* Card Meta */}
                <div
                  style={{
                    padding: '10px 11px',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: '6px',
                    flex: 1,
                  }}
                >
                  <div
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: '6px',
                    }}
                  >
                    <div
                      style={{
                        fontSize: '12px',
                        fontWeight: 600,
                        whiteSpace: 'nowrap',
                        overflow: 'hidden',
                        textOverflow: 'ellipsis',
                      }}
                      title={item.title}
                    >
                      {item.title}
                    </div>
                    <span
                      style={{
                        fontSize: '10px',
                        color: 'var(--text-subtle, var(--muted-foreground))',
                        fontVariantNumeric: 'tabular-nums',
                        flexShrink: 0,
                      }}
                    >
                      {item.ratio}
                      {item.provenance?.resolution ? ` · ${item.provenance.resolution}` : ''}
                    </span>
                  </div>

                  {item.kind === 'output' ? (
                    <div
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        gap: '6px',
                        fontSize: '11px',
                        color: 'var(--text-muted, var(--muted-foreground))',
                      }}
                    >
                      <span
                        style={{
                          whiteSpace: 'nowrap',
                          overflow: 'hidden',
                          textOverflow: 'ellipsis',
                        }}
                        title={sourceRecordTitle || item.provenance?.modelId || ''}
                      >
                        {sourceRecordTitle
                          ? `记录：${sourceRecordTitle}`
                          : item.provenance?.modelId || '生成产物'}
                      </span>
                      {item.width > 0 && item.height > 0 ? (
                        <span
                          style={{
                            fontSize: '10px',
                            fontVariantNumeric: 'tabular-nums',
                            flexShrink: 0,
                            opacity: 0.78,
                          }}
                        >
                          {item.width}×{item.height}
                        </span>
                      ) : null}
                    </div>
                  ) : (
                    <div style={{ display: 'flex', flexWrap: 'wrap', gap: '4px', marginTop: 'auto' }}>
                      {(item.tags ?? []).length > 0 ? (
                        item.tags.map((tag) => (
                          <span
                            key={tag}
                            style={{
                              height: '18px',
                              padding: '0 6px',
                              borderRadius: '9999px',
                              background: 'var(--surface-control, rgba(128,128,128,0.1))',
                              color: 'var(--text-muted, var(--muted-foreground))',
                              fontSize: '10px',
                              display: 'inline-flex',
                              alignItems: 'center',
                            }}
                          >
                            #{tag}
                          </span>
                        ))
                      ) : (
                        <span
                          style={{
                            fontSize: '11px',
                            color: 'var(--text-subtle, var(--muted-foreground))',
                          }}
                        >
                          点击装入附件 Drawer
                        </span>
                      )}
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
