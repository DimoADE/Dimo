import React, { useEffect, useMemo, useState } from 'react';
import { ASPECT_RATIOS, RESOLUTIONS, interpolateTemplatePrompt } from '../../shared/contracts.mjs';
import { resolveTemplateCoverUrl } from '../data/templateCovers';
import type {
  ComposerDrawParams,
  DrawingRecord,
  DrawingSkill,
  DrawingTemplate,
  GalleryItem,
} from '../types';
import { CopyIcon, PlusIcon, SparklesIcon, TrashIcon, XIcon } from './Icons';
import { TahoeSelect } from './TahoeControls';

export interface TemplatesViewProps {
  templates: DrawingTemplate[];
  skills: DrawingSkill[];
  activeRecord: DrawingRecord | null;
  imageMap?: Record<string, GalleryItem>;
  onUseTemplate: (payload: {
    template: DrawingTemplate;
    prompt: string;
    values: Record<string, string>;
  }) => Promise<void> | void;
  onSaveTemplate: (payload: {
    id?: string;
    name: string;
    description: string;
    category: string;
    promptTemplate: string;
    previewImageUrl?: string;
    defaultParams: Partial<ComposerDrawParams>;
    skillIds: string[];
  }) => Promise<void> | void;
  onDeleteTemplate: (templateId: string) => Promise<void> | void;
  onNotify?: (message: string) => void;
}

interface NormalizedVariable {
  key: string;
  label: string;
  placeholder: string;
  defaultValue: string;
}

type FlexibleTemplate = DrawingTemplate & {
  prompt?: string;
  summary?: string;
  ratio?: string;
  resolution?: '1K' | '2K' | '4K';
  previewImageUrl?: string;
  variableDefs?: Array<{ key: string; label?: string; placeholder?: string; defaultValue?: string }>;
};

function getTemplatePrompt(tpl: FlexibleTemplate): string {
  return String(tpl.promptTemplate ?? tpl.prompt ?? '').trim();
}

function getTemplateRatio(tpl: FlexibleTemplate): string {
  return String(tpl.defaultParams?.ratio ?? tpl.ratio ?? '16:9');
}

function getTemplateResolution(tpl: FlexibleTemplate): '1K' | '2K' | '4K' {
  const res = tpl.defaultParams?.resolution ?? tpl.resolution;
  return res === '1K' || res === '2K' || res === '4K' ? res : '2K';
}

function extractVariables(tpl: FlexibleTemplate): NormalizedVariable[] {
  const result: NormalizedVariable[] = [];
  const seen = new Set<string>();
  const sourceList =
    Array.isArray(tpl.variableDefs) && tpl.variableDefs.length > 0
      ? tpl.variableDefs
      : Array.isArray(tpl.variables)
        ? tpl.variables
        : [];

  for (const entry of sourceList) {
    if (typeof entry === 'string') {
      const key = entry.trim();
      if (!key || seen.has(key)) continue;
      seen.add(key);
      result.push({ key, label: key, placeholder: `输入 ${key}…`, defaultValue: '' });
    } else if (entry && typeof entry === 'object' && entry.key) {
      const key = String(entry.key).trim();
      if (!key || seen.has(key)) continue;
      seen.add(key);
      result.push({
        key,
        label: String(entry.label || key),
        placeholder: String(entry.placeholder || `输入 ${key}…`),
        defaultValue: String(entry.defaultValue ?? ''),
      });
    }
  }

  const promptText = getTemplatePrompt(tpl);
  const regex = /\{\{\s*([^{}]+?)\s*\}\}/gu;
  let match: RegExpExecArray | null;
  while ((match = regex.exec(promptText)) !== null) {
    const key = match[1].trim();
    if (!key || seen.has(key)) continue;
    seen.add(key);
    result.push({ key, label: key, placeholder: `输入 ${key}…`, defaultValue: '' });
  }
  return result;
}

function resolveItemUrl(item?: GalleryItem): string | undefined {
  if (!item) return undefined;
  const ext = item as GalleryItem & { dataUrl?: string; thumbDataUrl?: string };
  return ext.dataUrl || ext.thumbDataUrl || ext.thumbUrl || ext.imageUrl || undefined;
}

export function TemplatesView({
  templates,
  skills,
  activeRecord,
  imageMap,
  onUseTemplate,
  onSaveTemplate,
  onDeleteTemplate,
  onNotify,
}: TemplatesViewProps) {
  const [fillTarget, setFillTarget] = useState<FlexibleTemplate | null>(null);
  const [fillValues, setFillValues] = useState<Record<string, string>>({});
  const [promptInspectTarget, setPromptInspectTarget] = useState<FlexibleTemplate | null>(null);
  const [ctxMenu, setCtxMenu] = useState<{ x: number; y: number; template: FlexibleTemplate } | null>(null);

  const [editorOpen, setEditorOpen] = useState(false);
  const [editName, setEditName] = useState('');
  const [editCategory, setEditCategory] = useState('产品视觉');
  const [editDesc, setEditDesc] = useState('');
  const [editPrompt, setEditPrompt] = useState('');
  const [editRatio, setEditRatio] = useState('16:9');
  const [editRes, setEditRes] = useState<'1K' | '2K' | '4K'>('2K');
  const [editSkillIds, setEditSkillIds] = useState<string[]>([]);
  const [editPreviewUrl, setEditPreviewUrl] = useState<string | undefined>(undefined);
  const [saving, setSaving] = useState(false);

  const skillById = useMemo(() => {
    const map: Record<string, DrawingSkill> = {};
    for (const sk of skills) map[sk.id] = sk;
    return map;
  }, [skills]);

  useEffect(() => {
    if (!ctxMenu) return;
    const onClose = () => setCtxMenu(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setCtxMenu(null);
    };
    window.addEventListener('click', onClose);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('click', onClose);
      window.removeEventListener('keydown', onKey);
    };
  }, [ctxMenu]);

  const openFromStudio = () => {
    const latestUserMsg = activeRecord?.messages
      ? [...activeRecord.messages].reverse().find((m) => m.role === 'user')
      : undefined;
    const latestNode = activeRecord?.nodes?.length
      ? activeRecord.nodes[activeRecord.nodes.length - 1]
      : undefined;
    const coverItem = latestNode && imageMap ? imageMap[latestNode.imageId] : undefined;

    setEditName(activeRecord?.title ? `${activeRecord.title} 模板` : '新绘图模板');
    setEditCategory('自定义模板');
    setEditDesc('');
    setEditPrompt(
      latestUserMsg?.text ||
        '为 {{主体名称}} 生成一张具备 {{材质风格}} 质感的现代产品视觉图，构图克制利落。',
    );
    setEditRatio(activeRecord?.params?.ratio || '16:9');
    setEditRes(activeRecord?.params?.resolution || '2K');
    setEditSkillIds(Array.isArray(latestUserMsg?.skillIds) ? [...latestUserMsg.skillIds] : []);
    setEditPreviewUrl(resolveItemUrl(coverItem));
    setEditorOpen(true);
  };

  const handleStartWithTemplate = (tpl: FlexibleTemplate) => {
    const vars = extractVariables(tpl);
    if (vars.length === 0) {
      void onUseTemplate({ template: tpl, prompt: getTemplatePrompt(tpl), values: {} });
      return;
    }
    const defaults: Record<string, string> = {};
    for (const v of vars) defaults[v.key] = v.defaultValue;
    setFillValues(defaults);
    setFillTarget(tpl);
  };

  const handleConfirmFill = async () => {
    if (!fillTarget) return;
    const interpolated = interpolateTemplatePrompt(getTemplatePrompt(fillTarget), fillValues);
    setSaving(true);
    try {
      await onUseTemplate({ template: fillTarget, prompt: interpolated, values: fillValues });
      setFillTarget(null);
    } finally {
      setSaving(false);
    }
  };

  const handleSaveNewTemplate = async () => {
    if (!editName.trim() || !editPrompt.trim()) return;
    setSaving(true);
    try {
      await onSaveTemplate({
        name: editName.trim(),
        description: editDesc.trim(),
        category: editCategory.trim() || '通用',
        promptTemplate: editPrompt.trim(),
        previewImageUrl: editPreviewUrl,
        defaultParams: {
          ratio: editRatio,
          resolution: editRes,
          count: activeRecord?.params?.count ?? 2,
          transparentBg: Boolean(activeRecord?.params?.transparentBg),
        },
        skillIds: editSkillIds,
      });
      setEditorOpen(false);
    } finally {
      setSaving(false);
    }
  };

  const handleCopyPrompt = async (tpl: FlexibleTemplate) => {
    const promptText = getTemplatePrompt(tpl);
    try {
      await navigator.clipboard.writeText(promptText);
      onNotify?.('已复制模板提示词');
    } catch {
      onNotify?.('复制失败，请手动选中复制');
    }
  };

  const handleOpenTemplateMenu = (e: React.MouseEvent, tpl: FlexibleTemplate) => {
    e.preventDefault();
    e.stopPropagation();
    const x = Math.min(e.clientX, Math.max(8, window.innerWidth - 224));
    const y = Math.min(e.clientY, Math.max(8, window.innerHeight - 150));
    setCtxMenu({ x, y, template: tpl });
  };

  const fillTargetVars = fillTarget ? extractVariables(fillTarget) : [];
  const liveFillPreview = fillTarget
    ? interpolateTemplatePrompt(getTemplatePrompt(fillTarget), fillValues)
    : '';

  return (
    <div className="dimo-draw-page-scroll">
      <div className="dimo-draw-page-header">
        <div>
          <div className="dimo-draw-page-title">模板库</div>
          <div className="dimo-draw-page-sub">
            右键任意模板图片可查看提示词或以该模板开始绘画
          </div>
        </div>
        <button
          type="button"
          onClick={openFromStudio}
          className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
        >
          <PlusIcon size={12} />
          从当前画室保存
        </button>
      </div>

      {/* Save-From-Studio Form */}
      {editorOpen ? (
        <div
          className="dimo-draw-settings-card"
          style={{ padding: 16, marginBottom: 16, display: 'flex', flexDirection: 'column', gap: 11 }}
        >
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
            <span style={{ fontSize: 13, fontWeight: 600 }}>保存为可复用模板</span>
            <button
              type="button"
              onClick={() => setEditorOpen(false)}
              className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs"
            >
              取消
            </button>
          </div>
          <div style={{ display: 'grid', gridTemplateColumns: '2fr 1fr 1fr 1fr', gap: 10 }}>
            <label className="dimo-draw-form-field">
              <span>模板名称</span>
              <input
                type="text"
                value={editName}
                onChange={(e) => setEditName(e.target.value)}
                className="dimo-draw-settings-input"
              />
            </label>
            <label className="dimo-draw-form-field">
              <span>分类</span>
              <input
                type="text"
                value={editCategory}
                onChange={(e) => setEditCategory(e.target.value)}
                className="dimo-draw-settings-input"
              />
            </label>
            <div className="dimo-draw-form-field">
              <span>画幅比例</span>
              <TahoeSelect
                value={editRatio}
                ariaLabel="画幅比例"
                options={ASPECT_RATIOS.map((r) => ({ value: r, label: r }))}
                onChange={setEditRatio}
              />
            </div>
            <div className="dimo-draw-form-field">
              <span>分辨率</span>
              <TahoeSelect
                value={editRes}
                ariaLabel="分辨率"
                options={RESOLUTIONS.map((r) => ({ value: r, label: r }))}
                onChange={(val) => setEditRes(val as '1K' | '2K' | '4K')}
              />
            </div>
          </div>
          <label className="dimo-draw-form-field">
            <span>提示词骨架（使用 {'{{变量名}}'} 定义快速填充槽位）</span>
            <textarea
              value={editPrompt}
              onChange={(e) => setEditPrompt(e.target.value)}
              rows={3}
              className="dimo-draw-settings-textarea"
            />
          </label>
          {skills.length > 0 ? (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
              <span style={{ fontSize: 11, color: 'var(--draw-text-muted)' }}>绑定私域绘图技能（$Token）</span>
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                {skills.map((sk) => {
                  const selected = editSkillIds.includes(sk.id);
                  return (
                    <button
                      key={sk.id}
                      type="button"
                      onClick={() =>
                        setEditSkillIds((prev) =>
                          prev.includes(sk.id) ? prev.filter((x) => x !== sk.id) : [...prev, sk.id],
                        )
                      }
                      className={selected ? 'dimo-draw-skill-token' : 'dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-xs'}
                      style={{ cursor: 'pointer', height: 24, padding: '0 8px' }}
                    >
                      ${sk.name}
                    </button>
                  );
                })}
              </div>
            </div>
          ) : null}
          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
            <button
              type="button"
              onClick={() => setEditorOpen(false)}
              className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm"
            >
              取消
            </button>
            <button
              type="button"
              disabled={saving || !editName.trim() || !editPrompt.trim()}
              onClick={() => void handleSaveNewTemplate()}
              className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm"
            >
              {saving ? '保存中…' : '保存模板'}
            </button>
          </div>
        </div>
      ) : null}

      {/* Pure Visual Image Masonry Grid — Natural aspect ratio, zero prompt text on cards */}
      <div className="dimo-draw-masonry-grid">
        {templates.map((rawTpl) => {
          const tpl = rawTpl as FlexibleTemplate;
          const coverSrc = resolveTemplateCoverUrl(tpl);
          return (
            <div
              key={tpl.id}
              className="dimo-draw-media-tile dimo-draw-template-tile"
              onContextMenu={(e) => handleOpenTemplateMenu(e, tpl)}
              onDoubleClick={() => handleStartWithTemplate(tpl)}
            >
              <img src={coverSrc} alt="" loading="lazy" draggable={false} />
            </div>
          );
        })}
      </div>

      {/* Template Right-Click Context Menu */}
      {ctxMenu ? (
        <div
          role="menu"
          className="dimo-draw-ctx-menu"
          style={{ top: `${ctxMenu.y}px`, left: `${ctxMenu.x}px` }}
          onClick={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            role="menuitem"
            className="dimo-draw-ctx-item"
            onClick={() => {
              const target = ctxMenu.template;
              setCtxMenu(null);
              setPromptInspectTarget(target);
            }}
          >
            <CopyIcon size={13} />
            查看提示词
          </button>
          <button
            type="button"
            role="menuitem"
            className="dimo-draw-ctx-item"
            onClick={() => {
              const target = ctxMenu.template;
              setCtxMenu(null);
              handleStartWithTemplate(target);
            }}
          >
            <SparklesIcon size={13} />
            以该模板开始绘画
          </button>
          <div className="dimo-draw-ctx-sep" />
          <button
            type="button"
            role="menuitem"
            className="dimo-draw-ctx-item"
            style={{ color: 'var(--draw-status-danger)' }}
            onClick={() => {
              const id = ctxMenu.template.id;
              setCtxMenu(null);
              void onDeleteTemplate(id);
            }}
          >
            <TrashIcon size={13} />
            删除模板
          </button>
        </div>
      ) : null}

      {/* Inspect Prompt Modal */}
      {promptInspectTarget ? (
        <div
          className="dimo-draw-modal-backdrop"
          role="dialog"
          aria-modal="true"
          aria-label="查看模板提示词"
          onClick={() => setPromptInspectTarget(null)}
        >
          <div
            className="dimo-draw-modal"
            style={{ width: 'min(480px, 100%)' }}
            onClick={(e) => e.stopPropagation()}
          >
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
              <div className="dimo-draw-modal-title">{promptInspectTarget.name}</div>
              <button
                type="button"
                className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs"
                aria-label="关闭"
                onClick={() => setPromptInspectTarget(null)}
              >
                <XIcon size={14} />
              </button>
            </div>
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center' }}>
              <span className="dimo-draw-badge dimo-draw-tnum">
                {getTemplateRatio(promptInspectTarget)} · {getTemplateResolution(promptInspectTarget)}
              </span>
              {(promptInspectTarget.skillIds ?? []).map((sid) => (
                <span key={sid} className="dimo-draw-skill-token">
                  <SparklesIcon size={11} />
                  <span>${skillById[sid]?.name ?? sid}</span>
                </span>
              ))}
            </div>
            <div className="dimo-draw-prompt-preview-box">
              {getTemplatePrompt(promptInspectTarget)}
            </div>
            <div className="dimo-draw-modal-actions">
              <button
                type="button"
                className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
                onClick={() => void handleCopyPrompt(promptInspectTarget)}
              >
                <CopyIcon size={12} />
                复制提示词
              </button>
              <button
                type="button"
                className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm"
                onClick={() => {
                  const target = promptInspectTarget;
                  setPromptInspectTarget(null);
                  handleStartWithTemplate(target);
                }}
              >
                <SparklesIcon size={12} />
                以该模板开始绘画
              </button>
            </div>
          </div>
        </div>
      ) : null}

      {/* {{variable}} Quick-Fill Modal */}
      {fillTarget ? (
        <div
          className="dimo-draw-modal-backdrop"
          role="dialog"
          aria-modal="true"
          aria-label={`填充模板变量：${fillTarget.name}`}
          onClick={() => setFillTarget(null)}
        >
          <div
            className="dimo-draw-modal"
            style={{ width: 'min(500px, 100%)' }}
            onClick={(e) => e.stopPropagation()}
          >
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
              <div>
                <div className="dimo-draw-modal-title">{fillTarget.name}</div>
                <div className="dimo-draw-settings-desc dimo-draw-tnum">
                  {getTemplateRatio(fillTarget)} · {getTemplateResolution(fillTarget)}
                </div>
              </div>
              <button
                type="button"
                onClick={() => setFillTarget(null)}
                className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs"
                aria-label="关闭"
              >
                <XIcon size={14} />
              </button>
            </div>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 9 }}>
              {fillTargetVars.map((v) => (
                <label key={v.key} className="dimo-draw-form-field">
                  <span>{v.label}</span>
                  <input
                    type="text"
                    value={fillValues[v.key] ?? ''}
                    placeholder={v.placeholder}
                    onChange={(e) => setFillValues((prev) => ({ ...prev, [v.key]: e.target.value }))}
                    className="dimo-draw-settings-input"
                  />
                </label>
              ))}
            </div>
            <div className="dimo-draw-prompt-preview-box">{liveFillPreview}</div>
            <div className="dimo-draw-modal-actions">
              <button
                type="button"
                onClick={() => setFillTarget(null)}
                className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm"
              >
                取消
              </button>
              <button
                type="button"
                disabled={saving}
                onClick={() => void handleConfirmFill()}
                className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm"
              >
                {saving ? '创建中…' : '以该模板开始绘画'}
              </button>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
