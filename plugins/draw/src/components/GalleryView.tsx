import React, { useMemo, useRef, useState } from 'react';
import type { DrawingRecord, GalleryItem } from '../types';
import { PlusIcon, StarIcon, TrashIcon, UploadIcon } from './Icons';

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
    <div className="dimo-draw-page-scroll">
      <input
        ref={fileInputRef}
        type="file"
        accept="image/*"
        multiple
        onChange={(e) => void handleFileChange(e)}
        style={{ display: 'none' }}
      />

      <div className="dimo-draw-page-header">
        <div>
          <div className="dimo-draw-page-title">图片库</div>
          <div className="dimo-draw-page-sub">
            右键图片可复制、另存为或打开所属绘画记录
          </div>
        </div>

        <div className="dimo-draw-toolbar-group" style={{ flexWrap: 'wrap' }}>
          <div className="dimo-draw-seg-control" role="tablist" aria-label="图片库分区">
            <button
              type="button"
              role="tab"
              aria-selected={tab === 'outputs'}
              onClick={() => setTab('outputs')}
              className={`dimo-draw-seg-item dimo-draw-tnum ${tab === 'outputs' ? 'active' : ''}`}
            >
              产物 ({outputs.length})
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={tab === 'assets'}
              onClick={() => setTab('assets')}
              className={`dimo-draw-seg-item dimo-draw-tnum ${tab === 'assets' ? 'active' : ''}`}
            >
              素材 ({assets.length})
            </button>
          </div>

          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={tab === 'outputs' ? '搜索产物…' : '搜索素材…'}
            aria-label="搜索图片库"
            className="dimo-draw-input"
            style={{ width: 176 }}
          />

          {tab === 'outputs' ? (
            <button
              type="button"
              onClick={() => setStarredOnly((v) => !v)}
              className={`dimo-draw-btn dimo-draw-btn-sm ${
                starredOnly ? 'dimo-draw-btn-primary' : 'dimo-draw-btn-secondary'
              }`}
              title="仅显示已收藏"
            >
              <StarIcon size={12} filled={starredOnly} />
              收藏
            </button>
          ) : null}

          <button
            type="button"
            disabled={uploading}
            onClick={() => fileInputRef.current?.click()}
            className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
          >
            <UploadIcon size={12} />
            {uploading ? '导入中…' : '导入素材'}
          </button>
        </div>
      </div>

      {/* Asset Tag Filter Chips */}
      {tab === 'assets' && assetTags.length > 0 ? (
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, marginBottom: 14 }}>
          <button
            type="button"
            onClick={() => setSelectedTag(null)}
            className={`dimo-draw-btn dimo-draw-btn-xs ${
              selectedTag === null ? 'dimo-draw-btn-primary' : 'dimo-draw-btn-secondary'
            }`}
          >
            全部
          </button>
          {assetTags.map(([tag, count]) => {
            const active = selectedTag === tag;
            return (
              <button
                key={tag}
                type="button"
                onClick={() => setSelectedTag(active ? null : tag)}
                className={`dimo-draw-btn dimo-draw-btn-xs dimo-draw-tnum ${
                  active ? 'dimo-draw-btn-primary' : 'dimo-draw-btn-secondary'
                }`}
              >
                #{tag} ({count})
              </button>
            );
          })}
        </div>
      ) : null}

      {/* Pure Image Grid — NO prompt text or metadata overlaid on images; icons only */}
      {visibleItems.length === 0 ? (
        <div className="dimo-draw-gallery-empty">
          <div>
            {tab === 'outputs'
              ? '暂无生成产物，回到画室生成图片或通过 dimo x draw 创建'
              : '暂无参考素材，点击右上角「导入素材」或从产物右键转存'}
          </div>
          {tab === 'assets' ? (
            <button
              type="button"
              onClick={() => fileInputRef.current?.click()}
              className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
              style={{ marginTop: 12 }}
            >
              <UploadIcon size={12} />
              选择本地图片导入
            </button>
          ) : null}
        </div>
      ) : (
        <div className="dimo-draw-masonry-grid">
          {visibleItems.map((item) => {
            const src = getItemSrc(item);
            return (
              <div
                key={item.id}
                className={`dimo-draw-media-tile ${item.starred ? 'is-starred' : ''}`}
                onContextMenu={(e) => {
                  e.preventDefault();
                  onOpenContextMenu(e, item.id);
                }}
                onClick={() => {
                  if (item.kind === 'asset') onReferenceAsset(item);
                }}
                onDoubleClick={() => {
                  if (item.kind === 'output' && onOpenRecordForImage) {
                    onOpenRecordForImage(item.id);
                  }
                }}
              >
                {src ? (
                  <img src={src} alt="" loading="lazy" draggable={false} />
                ) : (
                  <div className="dimo-draw-media-tile-placeholder" />
                )}

                {/* Pure icon-only overlay controls */}
                <div
                  className="dimo-draw-media-tile-icons"
                  onClick={(e) => e.stopPropagation()}
                >
                  {item.kind === 'output' ? (
                    <button
                      type="button"
                      className={`dimo-draw-media-icon-btn ${item.starred ? 'is-pinned' : ''}`}
                      onClick={() => void onToggleStar(item.id)}
                      title={item.starred ? '取消收藏' : '收藏'}
                      aria-label={item.starred ? '取消收藏' : '收藏'}
                    >
                      <StarIcon size={12} filled={item.starred} />
                    </button>
                  ) : (
                    <>
                      <button
                        type="button"
                        className="dimo-draw-media-icon-btn"
                        onClick={() => onReferenceAsset(item)}
                        title="引用到当前画室"
                        aria-label="引用到当前画室"
                      >
                        <PlusIcon size={12} />
                      </button>
                      {onDeleteItem ? (
                        <button
                          type="button"
                          className="dimo-draw-media-icon-btn"
                          onClick={() => void onDeleteItem(item.id)}
                          title="删除素材"
                          aria-label="删除素材"
                        >
                          <TrashIcon size={12} />
                        </button>
                      ) : null}
                    </>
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
