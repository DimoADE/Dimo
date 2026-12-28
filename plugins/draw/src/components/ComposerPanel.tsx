import React, { useEffect, useMemo, useRef, useState } from 'react';
import type {
  ComposerDrawParams,
  ConfiguredImageModel,
  DrawingSkill,
  GalleryItem,
  ImageProviderProfile,
  PendingAttachment,
  ResolutionTier,
} from '../types';
import {
  GridIcon,
  PlusIcon,
  SendIcon,
  SettingsIcon,
  SlidersIcon,
  SparklesIcon,
  UploadIcon,
  XIcon,
} from './Icons';

const RATIO_OPTIONS = ['1:1', '16:9', '4:3', '3:4', '9:16', '3:2', '2:3', '21:9'] as const;
const RESOLUTION_OPTIONS: readonly ResolutionTier[] = ['1K', '2K', '4K'];
const COUNT_OPTIONS = [1, 2, 4, 8] as const;

type PopoverKind = 'params' | 'skills' | 'assets' | null;

export interface ComposerPanelProps {
  text: string;
  params: ComposerDrawParams;
  providerProfiles: ImageProviderProfile[];
  skills: DrawingSkill[];
  assets: GalleryItem[];
  draftSkillIds: string[];
  pendingAttachments: PendingAttachment[];
  isGenerating?: boolean;
  resolveImageUrl?: (item: GalleryItem) => string;
  onTextChange: (value: string) => void;
  onParamsChange: (patch: Partial<ComposerDrawParams>) => void;
  onToggleDraftSkill: (skillId: string) => void;
  onAddAttachment: (attachment: PendingAttachment) => void;
  onRemoveAttachment: (attachmentId: string) => void;
  onClearAttachments: () => void;
  onSend: (payload: { text: string; batchLines?: string[] }) => void;
  onNavigateSkills: () => void;
  onOpenSettings: () => void;
}

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === 'string' ? reader.result : '');
    reader.onerror = () => reject(reader.error ?? new Error('读取图片失败'));
    reader.readAsDataURL(file);
  });
}

function findSelectedModel(
  profiles: ImageProviderProfile[],
  profileId: string,
  modelId: string,
): { profile: ImageProviderProfile | null; model: ConfiguredImageModel | null } {
  const enabledProfiles = profiles.filter((p) => p.enabled);
  const directProfile = enabledProfiles.find((p) => p.id === profileId) ?? null;
  if (directProfile) {
    const directModel =
      directProfile.models.find((m) => m.enabled && m.id === modelId) ??
      directProfile.models.find((m) => m.enabled) ??
      null;
    if (directModel) return { profile: directProfile, model: directModel };
  }
  for (const p of enabledProfiles) {
    const firstModel = p.models.find((m) => m.enabled);
    if (firstModel) return { profile: p, model: firstModel };
  }
  return { profile: null, model: null };
}

export function ComposerPanel({
  text,
  params,
  providerProfiles,
  skills,
  assets,
  draftSkillIds,
  pendingAttachments,
  isGenerating = false,
  resolveImageUrl,
  onTextChange,
  onParamsChange,
  onToggleDraftSkill,
  onAddAttachment,
  onRemoveAttachment,
  onClearAttachments,
  onSend,
  onNavigateSkills,
  onOpenSettings,
}: ComposerPanelProps) {
  const [openPopover, setOpenPopover] = useState<PopoverKind>(null);
  const [batchOpen, setBatchOpen] = useState(false);
  const [batchText, setBatchText] = useState('');
  const [dragOver, setDragOver] = useState(false);

  const stackRef = useRef<HTMLDivElement | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const enabledGroups = useMemo(
    () =>
      providerProfiles
        .filter((p) => p.enabled)
        .map((p) => ({
          profile: p,
          models: p.models.filter((m) => m.enabled),
        }))
        .filter((g) => g.models.length > 0),
    [providerProfiles],
  );

  const { profile: activeProfile, model: activeModel } = useMemo(
    () => findSelectedModel(providerProfiles, params.profileId, params.modelId),
    [providerProfiles, params.profileId, params.modelId],
  );

  const capabilities = activeModel?.capabilities ?? null;

  const batchLines = useMemo(
    () =>
      batchText
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean),
    [batchText],
  );

  const skillById = useMemo(() => {
    const map = new Map<string, DrawingSkill>();
    for (const sk of skills) map.set(sk.id, sk);
    return map;
  }, [skills]);

  useEffect(() => {
    if (!openPopover) return;
    const handlePointerDown = (e: MouseEvent) => {
      if (stackRef.current && !stackRef.current.contains(e.target as Node)) {
        setOpenPopover(null);
      }
    };
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpenPopover(null);
    };
    document.addEventListener('mousedown', handlePointerDown);
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      document.removeEventListener('mousedown', handlePointerDown);
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [openPopover]);

  const togglePopover = (kind: Exclude<PopoverKind, null>) => {
    setOpenPopover((prev) => (prev === kind ? null : kind));
  };

  const attachImageFiles = async (files: FileList | File[]) => {
    const list = Array.from(files).filter((f) => f.type.startsWith('image/'));
    for (const file of list) {
      try {
        const dataUrl = await readFileAsDataUrl(file);
        if (!dataUrl) continue;
        onAddAttachment({
          id: `up_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 7)}`,
          kind: 'upload',
          label: file.name || '粘贴图片.png',
          previewUrl: dataUrl,
          dataUrl,
          mimeType: file.type || 'image/png',
        });
      } catch {
        // Ignore unreadable files without blocking remaining attachments
      }
    }
  };

  const handlePaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
    const items = e.clipboardData?.items;
    if (!items) return;
    const imageFiles: File[] = [];
    for (let i = 0; i < items.length; i += 1) {
      const item = items[i];
      if (item.kind === 'file' && item.type.startsWith('image/')) {
        const f = item.getAsFile();
        if (f) imageFiles.push(f);
      }
    }
    if (imageFiles.length > 0) {
      e.preventDefault();
      void attachImageFiles(imageFiles);
    }
  };

  const handleDrop = (e: React.DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    setDragOver(false);
    if (e.dataTransfer?.files?.length) {
      void attachImageFiles(e.dataTransfer.files);
    }
  };

  const handleModelSelect = (combined: string) => {
    const sep = combined.indexOf('::');
    if (sep === -1) return;
    const nextProfileId = combined.slice(0, sep);
    const nextModelId = combined.slice(sep + 2);
    const { model } = findSelectedModel(providerProfiles, nextProfileId, nextModelId);
    const patch: Partial<ComposerDrawParams> = {
      profileId: nextProfileId,
      modelId: nextModelId,
    };
    if (model?.capabilities) {
      const caps = model.capabilities;
      if (caps.supportedRatios.length > 0 && !caps.supportedRatios.includes(params.ratio)) {
        patch.ratio = caps.supportedRatios[0];
      }
      if (
        caps.supportedResolutions.length > 0 &&
        !caps.supportedResolutions.includes(params.resolution)
      ) {
        patch.resolution = caps.supportedResolutions[0];
      }
      if (!caps.transparentBg && params.transparentBg) {
        patch.transparentBg = false;
      }
      if (!caps.supportsSeed && params.lockSeed) {
        patch.lockSeed = false;
        patch.seed = null;
      }
    }
    onParamsChange(patch);
  };

  const handleSubmit = () => {
    if (isGenerating) return;
    const trimmed = text.trim();
    const lines = batchOpen ? batchLines : undefined;
    if (!trimmed && pendingAttachments.length === 0 && (!lines || lines.length === 0)) {
      return;
    }
    setOpenPopover(null);
    onSend({
      text: trimmed,
      batchLines: lines && lines.length > 0 ? lines : undefined,
    });
    if (batchOpen && lines && lines.length > 0) {
      setBatchOpen(false);
    }
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      handleSubmit();
    }
  };

  const canSend =
    !isGenerating &&
    (text.trim().length > 0 ||
      pendingAttachments.length > 0 ||
      (batchOpen && batchLines.length > 0));

  const lockSeedOn = Boolean(params.lockSeed || (params.seed !== null && params.seed !== undefined));
  const seedSupported = capabilities ? capabilities.supportsSeed : true;
  const transparentSupported = capabilities ? capabilities.transparentBg : true;
  const editSupported = capabilities ? capabilities.imageEdit || capabilities.maskInpaint : true;
  const refUnsupported =
    pendingAttachments.length > 0 && capabilities !== null && capabilities.maxReferenceImages === 0;

  return (
    <div className="dimo-draw-composer-stack" ref={stackRef}>
      <input
        ref={fileInputRef}
        type="file"
        accept="image/*"
        multiple
        style={{ display: 'none' }}
        onChange={(e) => {
          if (e.target.files?.length) {
            void attachImageFiles(e.target.files);
            e.target.value = '';
          }
          setOpenPopover(null);
        }}
      />

      {/* Secondary Popover: Parameters (with ADR-0058 Capability Awareness) */}
      {openPopover === 'params' ? (
        <div className="dimo-draw-popover" role="dialog" aria-label="绘图参数配置">
          <div className="dimo-draw-popover-title">
            <span>绘图参数</span>
            <button
              type="button"
              className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs"
              onClick={() => setOpenPopover(null)}
            >
              完成
            </button>
          </div>

          <div className="dimo-draw-param-row">
            <div className="dimo-draw-param-label">
              <span>生图模型</span>
              <span className="dimo-draw-mono">{activeProfile?.protocol ?? '未配置'}</span>
            </div>
            {enabledGroups.length > 0 ? (
              <select
                className="dimo-draw-select"
                aria-label="选择生图模型"
                value={activeProfile && activeModel ? `${activeProfile.id}::${activeModel.id}` : ''}
                onChange={(e) => handleModelSelect(e.target.value)}
              >
                {enabledGroups.map(({ profile, models }) => (
                  <optgroup key={profile.id} label={profile.name}>
                    {models.map((m) => (
                      <option key={`${profile.id}::${m.id}`} value={`${profile.id}::${m.id}`}>
                        {m.label}
                      </option>
                    ))}
                  </optgroup>
                ))}
              </select>
            ) : (
              <div className="dimo-draw-cta-box">
                <span>尚未配置可用的生图模型服务商。</span>
                <button
                  type="button"
                  className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm"
                  onClick={() => {
                    setOpenPopover(null);
                    onOpenSettings();
                  }}
                >
                  <SettingsIcon size={13} />
                  前往插件设置配置生图模型 API
                </button>
              </div>
            )}
          </div>

          {refUnsupported ? (
            <div className="dimo-draw-cap-note">
              当前模型不支持垫图参考（maxReferenceImages = 0），建议切换至支持图生图的模型。
            </div>
          ) : null}

          <div className="dimo-draw-param-row">
            <div className="dimo-draw-param-label">
              <span>画幅比例</span>
              <span className="dimo-draw-tnum">{params.ratio}</span>
            </div>
            <div className="dimo-draw-seg-grid">
              {RATIO_OPTIONS.map((r) => {
                const supported = !capabilities || capabilities.supportedRatios.includes(r);
                return (
                  <button
                    key={r}
                    type="button"
                    disabled={!supported}
                    title={supported ? `画幅 ${r}` : `当前模型不支持画幅 ${r}`}
                    className={`dimo-draw-seg-btn ${params.ratio === r ? 'active' : ''}`}
                    onClick={() => onParamsChange({ ratio: r })}
                  >
                    {r}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="dimo-draw-param-row">
            <div className="dimo-draw-param-label">
              <span>输出分辨率</span>
              <span className="dimo-draw-tnum">{params.resolution}</span>
            </div>
            <div className="dimo-draw-seg-grid cols-3">
              {RESOLUTION_OPTIONS.map((res) => {
                const supported = !capabilities || capabilities.supportedResolutions.includes(res);
                return (
                  <button
                    key={res}
                    type="button"
                    disabled={!supported}
                    title={supported ? `分辨率 ${res}` : `当前模型不支持 ${res} 分辨率`}
                    className={`dimo-draw-seg-btn ${params.resolution === res ? 'active' : ''}`}
                    onClick={() => onParamsChange({ resolution: res })}
                  >
                    {res}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="dimo-draw-param-row">
            <div className="dimo-draw-param-label">
              <span>单次张数</span>
              <span className="dimo-draw-tnum">
                {params.count} 张
                {capabilities && params.count > capabilities.maxBatchCount
                  ? `（自动拆批 · 上限 ${capabilities.maxBatchCount}）`
                  : ''}
              </span>
            </div>
            <div className="dimo-draw-seg-grid">
              {COUNT_OPTIONS.map((c) => {
                const exceeds = capabilities ? c > capabilities.maxBatchCount : false;
                return (
                  <button
                    key={c}
                    type="button"
                    title={
                      exceeds
                        ? `单次接口上限 ${capabilities?.maxBatchCount} 张，Worker 将自动拆批并发`
                        : `生成 ${c} 张`
                    }
                    className={`dimo-draw-seg-btn ${params.count === c ? 'active' : ''}`}
                    onClick={() => onParamsChange({ count: c })}
                  >
                    {c}
                  </button>
                );
              })}
            </div>
          </div>

          <div
            className={`dimo-draw-param-inline ${!transparentSupported ? 'disabled' : ''}`}
            title={transparentSupported ? '输出透明通道 PNG' : '当前模型不支持原生透明背景 (PNG Alpha)'}
          >
            <span>透明背景 (PNG Alpha)</span>
            <button
              type="button"
              role="switch"
              aria-checked={Boolean(params.transparentBg && transparentSupported)}
              aria-label="透明背景"
              disabled={!transparentSupported}
              className={`dimo-draw-switch ${params.transparentBg && transparentSupported ? 'on' : ''}`}
              onClick={() => onParamsChange({ transparentBg: !params.transparentBg })}
            />
          </div>

          <div className="dimo-draw-param-row">
            <div
              className={`dimo-draw-param-inline ${!seedSupported ? 'disabled' : ''}`}
              title={seedSupported ? '固定随机种子便于复现构图' : '当前模型不支持锁定随机种子'}
            >
              <span>锁定随机种子</span>
              <button
                type="button"
                role="switch"
                aria-checked={Boolean(lockSeedOn && seedSupported)}
                aria-label="锁定随机种子"
                disabled={!seedSupported}
                className={`dimo-draw-switch ${lockSeedOn && seedSupported ? 'on' : ''}`}
                onClick={() => {
                  if (lockSeedOn) {
                    onParamsChange({ lockSeed: false, seed: null });
                  } else {
                    const nextSeed = params.seed ?? Math.floor(10000 + Math.random() * 89999);
                    onParamsChange({ lockSeed: true, seed: nextSeed });
                  }
                }}
              />
            </div>
            {lockSeedOn && seedSupported ? (
              <input
                type="number"
                className="dimo-draw-input dimo-draw-mono dimo-draw-tnum"
                aria-label="随机种子数值"
                placeholder="输入整数种子，例如 84291"
                value={params.seed ?? ''}
                onChange={(e) => {
                  const val = e.target.value.trim();
                  const parsed = val === '' ? null : Math.floor(Number(val));
                  onParamsChange({
                    lockSeed: true,
                    seed: parsed !== null && Number.isFinite(parsed) ? parsed : null,
                  });
                }}
              />
            ) : null}
          </div>

          <div
            className="dimo-draw-param-row"
            title={
              editSupported
                ? '控制改图与局部重绘时的画面修改强度'
                : '当前模型不支持图生图 / 局部重绘'
            }
          >
            <div className="dimo-draw-param-label">
              <span>改图重绘强度 (Edit Strength)</span>
              <span className="dimo-draw-tnum">{Math.round((params.editStrength ?? 0.7) * 100)}%</span>
            </div>
            <input
              type="range"
              className="dimo-draw-range"
              min={0.1}
              max={1}
              step={0.05}
              disabled={!editSupported}
              value={params.editStrength ?? 0.7}
              onChange={(e) => onParamsChange({ editStrength: Number(e.target.value) })}
              aria-label="改图重绘强度"
            />
          </div>
        </div>
      ) : null}

      {/* Secondary Popover: Private Drawing Skills */}
      {openPopover === 'skills' ? (
        <div className="dimo-draw-popover" role="dialog" aria-label="插入绘图技能 Token">
          <div className="dimo-draw-popover-title">
            <div>
              <div>绘图技能</div>
              <div style={{ fontSize: 10, fontWeight: 400, color: 'var(--draw-text-subtle)' }}>
                仅绘图会话生效 · 以 $技能 Token 注入本轮
              </div>
            </div>
            <button
              type="button"
              className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs"
              onClick={() => {
                setOpenPopover(null);
                onNavigateSkills();
              }}
            >
              管理
            </button>
          </div>
          {skills.length > 0 ? (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
              {skills.map((sk) => {
                const active = draftSkillIds.includes(sk.id);
                return (
                  <div key={sk.id} className="dimo-draw-skill-row">
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 12, fontWeight: 500 }}>${sk.name}</div>
                      <div style={{ fontSize: 10, color: 'var(--draw-text-subtle)' }}>
                        {sk.category} · 仅绘图会话生效
                      </div>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={active}
                      aria-label={`切换技能 ${sk.name}`}
                      className={`dimo-draw-switch ${active ? 'on' : ''}`}
                      onClick={() => onToggleDraftSkill(sk.id)}
                    />
                  </div>
                );
              })}
            </div>
          ) : (
            <div style={{ fontSize: 12, color: 'var(--draw-text-muted)', padding: '8px 2px' }}>
              暂无私域绘图技能，点击右上角「管理」创建。
            </div>
          )}
        </div>
      ) : null}

      {/* Secondary Popover: Quick Asset Picker + Local Upload */}
      {openPopover === 'assets' ? (
        <div className="dimo-draw-popover" role="dialog" aria-label="选择参考素材">
          <div className="dimo-draw-popover-title">
            <span>参考素材</span>
            <button
              type="button"
              className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-xs"
              onClick={() => fileInputRef.current?.click()}
            >
              <UploadIcon size={12} />
              上传本地图片
            </button>
          </div>
          {assets.length > 0 ? (
            <div className="dimo-draw-asset-grid">
              {assets.slice(0, 9).map((asset) => {
                const src = resolveImageUrl?.(asset) || asset.thumbUrl || asset.imageUrl || '';
                return (
                  <button
                    key={asset.id}
                    type="button"
                    className="dimo-draw-asset-pick"
                    title={`引用素材：${asset.title}`}
                    onClick={() => {
                      onAddAttachment({
                        id: `att_${asset.id}`,
                        kind: 'asset',
                        imageId: asset.id,
                        blobId: asset.blobId,
                        label: asset.title,
                        previewUrl: src,
                      });
                      setOpenPopover(null);
                    }}
                  >
                    {src ? <img src={src} alt={asset.title} /> : <div style={{ aspectRatio: '16/10' }} />}
                    <span>{asset.title}</span>
                  </button>
                );
              })}
            </div>
          ) : (
            <div style={{ fontSize: 12, color: 'var(--draw-text-muted)', padding: '6px 2px' }}>
              素材库暂无图片，可直接上传本地图片或在输入框中 Ctrl/Cmd+V 粘贴截图。
            </div>
          )}
        </div>
      ) : null}

      {/* Independent Attachment Drawer perched directly above Composer Shell */}
      {pendingAttachments.length > 0 ? (
        <div className="dimo-draw-attachment-drawer" aria-label="已引用图片附件">
          <div className="dimo-draw-drawer-head">
            <span className="dimo-draw-tnum">参考附件 · {pendingAttachments.length}</span>
            <button
              type="button"
              className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs"
              onClick={onClearAttachments}
            >
              清空
            </button>
          </div>
          <div className="dimo-draw-drawer-row">
            {pendingAttachments.map((att) => {
              const thumb = att.annotatedPreviewDataUrl || att.previewUrl || att.dataUrl || '';
              return (
                <div key={att.id} className="dimo-draw-drawer-card" title={att.label}>
                  {thumb ? <img src={thumb} alt={att.label} /> : null}
                  <button
                    type="button"
                    className="dimo-draw-drawer-remove"
                    aria-label={`移除附件 ${att.label}`}
                    onClick={() => onRemoveAttachment(att.id)}
                  >
                    <XIcon size={10} />
                  </button>
                  <span className="dimo-draw-drawer-badge">{att.label}</span>
                </div>
              );
            })}
          </div>
        </div>
      ) : null}

      {/* Grounded Composer Shell */}
      <div
        className={`dimo-draw-composer-box ${dragOver ? 'drag-over' : ''}`}
        onDragOver={(e) => {
          e.preventDefault();
          setDragOver(true);
        }}
        onDragLeave={() => setDragOver(false)}
        onDrop={handleDrop}
      >
        {/* Batch Prompt Sub-Drawer */}
        {batchOpen ? (
          <div className="dimo-draw-batch-drawer">
            <div className="dimo-draw-batch-head">
              <span>批量绘图清单（每行一组提示词）</span>
              <span className="dimo-draw-tnum">{batchLines.length} 组待生成</span>
            </div>
            <textarea
              className="dimo-draw-batch-lines"
              placeholder={'冷灰金属机身，清晨自然侧光，浅灰水泥台面\n暖银阳极氧化材质，黄昏琥珀光影，胡桃木桌面'}
              value={batchText}
              onChange={(e) => setBatchText(e.target.value)}
            />
          </div>
        ) : null}

        {/* Inline $Skill Green Token Chips */}
        {draftSkillIds.length > 0 ? (
          <div className="dimo-draw-token-inline">
            {draftSkillIds.map((sid) => {
              const sk = skillById.get(sid);
              if (!sk) return null;
              return (
                <span key={sid} className="dimo-draw-skill-token">
                  <SparklesIcon size={11} />
                  <span>${sk.name}</span>
                  <button
                    type="button"
                    className="dimo-draw-token-x"
                    aria-label={`移除技能 ${sk.name}`}
                    onClick={() => onToggleDraftSkill(sid)}
                  >
                    <XIcon size={10} />
                  </button>
                </span>
              );
            })}
          </div>
        ) : null}

        <textarea
          className="dimo-draw-textarea"
          placeholder="输入画面描述，支持粘贴参考图或点下方「技能」插入 $绘图技能 Token…"
          value={text}
          onChange={(e) => onTextChange(e.target.value)}
          onKeyDown={handleKeyDown}
          onPaste={handlePaste}
        />

        <div className="dimo-draw-composer-bar">
          <div className="dimo-draw-composer-tools">
            <button
              type="button"
              className={`dimo-draw-tool-trigger ${openPopover === 'assets' ? 'active' : ''}`}
              onClick={() => togglePopover('assets')}
              title="从素材库选择或上传本地参考图"
            >
              <PlusIcon size={13} />
              素材
            </button>
            <button
              type="button"
              className={`dimo-draw-tool-trigger ${openPopover === 'params' ? 'active' : ''}`}
              onClick={() => togglePopover('params')}
              title="配置模型、画幅、分辨率、种子等参数"
            >
              <SlidersIcon size={13} />
              <span className="dimo-draw-tnum">
                {params.ratio} · {params.resolution}
              </span>
            </button>
            <button
              type="button"
              className={`dimo-draw-tool-trigger ${openPopover === 'skills' ? 'active' : ''}`}
              onClick={() => togglePopover('skills')}
              title="插入私域绘图技能 Token"
            >
              <SparklesIcon size={13} />
              技能
            </button>
            <button
              type="button"
              className={`dimo-draw-tool-trigger ${batchOpen ? 'active' : ''}`}
              onClick={() => setBatchOpen((v) => !v)}
              title="展开批量生图清单"
            >
              <GridIcon size={13} />
              批量
            </button>
          </div>

          <button
            type="button"
            className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm"
            disabled={!canSend}
            onClick={handleSubmit}
          >
            {isGenerating ? '生成中…' : '生成'}
            <SendIcon size={13} />
          </button>
        </div>
      </div>
    </div>
  );
}
