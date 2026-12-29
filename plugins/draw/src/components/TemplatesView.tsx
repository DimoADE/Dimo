import React, { useMemo, useState } from 'react';
import { ASPECT_RATIOS, RESOLUTIONS, interpolateTemplatePrompt } from '../../shared/contracts.mjs';
import type {
  ComposerDrawParams,
  DrawingRecord,
  DrawingSkill,
  DrawingTemplate,
} from '../types';
import { TahoeSelect } from './TahoeControls';

export interface TemplatesViewProps {
  templates: DrawingTemplate[];
  skills: DrawingSkill[];
  activeRecord: DrawingRecord | null;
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
    defaultParams: Partial<ComposerDrawParams>;
    skillIds: string[];
  }) => Promise<void> | void;
  onDeleteTemplate: (templateId: string) => Promise<void> | void;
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

const S = {
  page: {
    flex: 1,
    overflowY: 'auto',
    padding: '20px 24px',
    background: 'var(--draw-surface-page, var(--surface-page, var(--background)))',
    color: 'var(--draw-text-strong, var(--text-strong, var(--foreground)))',
    position: 'relative',
  } as React.CSSProperties,
  input: {
    height: '32px',
    padding: '0 10px',
    borderRadius: '8px',
    border: '1px solid var(--draw-border-subtle, var(--border))',
    background: 'var(--draw-surface-raised, var(--card))',
    color: 'var(--draw-text-strong, var(--foreground))',
    fontSize: '12px',
    outline: 'none',
  } as React.CSSProperties,
  fieldLabel: {
    display: 'flex',
    flexDirection: 'column',
    gap: '4px',
    fontSize: '11px',
    color: 'var(--draw-text-muted, var(--muted-foreground))',
  } as React.CSSProperties,
  btnPrimary: {
    height: '30px',
    padding: '0 13px',
    borderRadius: '9px',
    border: 'none',
    background: 'var(--draw-ink-primary, var(--primary, #1B1B1B))',
    color: 'var(--draw-ink-primary-fg, var(--primary-foreground, #ffffff))',
    fontSize: '12px',
    fontWeight: 500,
    cursor: 'pointer',
  } as React.CSSProperties,
  btnSecondary: {
    height: '30px',
    padding: '0 12px',
    borderRadius: '9px',
    border: '1px solid var(--draw-border-subtle, var(--border))',
    background: 'var(--draw-surface-raised, var(--card))',
    color: 'var(--draw-text-strong, var(--foreground))',
    fontSize: '12px',
    fontWeight: 500,
    cursor: 'pointer',
  } as React.CSSProperties,
  btnGhost: {
    height: '26px',
    padding: '0 8px',
    borderRadius: '7px',
    border: 'none',
    background: 'transparent',
    color: 'var(--draw-text-muted, var(--muted-foreground))',
    fontSize: '11px',
    cursor: 'pointer',
  } as React.CSSProperties,
  skillChip: {
    height: '20px',
    padding: '0 6px',
    borderRadius: '6px',
    background: 'var(--draw-skill-bg, rgba(22,163,74,0.11))',
    border: '1px solid var(--draw-skill-border, rgba(22,163,74,0.24))',
    color: 'var(--draw-skill-fg, #15803d)',
    fontSize: '10px',
    fontWeight: 500,
    display: 'inline-flex',
    alignItems: 'center',
  } as React.CSSProperties,
};

function getTemplatePrompt(tpl: FlexibleTemplate): string {
  return String(tpl.promptTemplate ?? tpl.prompt ?? '').trim();
}

function getTemplateDescription(tpl: FlexibleTemplate): string {
  return String(tpl.description ?? tpl.summary ?? '').trim();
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
  const sourceList = Array.isArray(tpl.variableDefs) && tpl.variableDefs.length > 0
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

export function TemplatesView({
  templates,
  skills,
  activeRecord,
  onUseTemplate,
  onSaveTemplate,
  onDeleteTemplate,
}: TemplatesViewProps) {
  const [fillTarget, setFillTarget] = useState<FlexibleTemplate | null>(null);
  const [fillValues, setFillValues] = useState<Record<string, string>>({});
  const [editorOpen, setEditorOpen] = useState(false);
  const [editName, setEditName] = useState('');
  const [editCategory, setEditCategory] = useState('产品视觉');
  const [editDesc, setEditDesc] = useState('');
  const [editPrompt, setEditPrompt] = useState('');
  const [editRatio, setEditRatio] = useState('16:9');
  const [editRes, setEditRes] = useState<'1K' | '2K' | '4K'>('2K');
  const [editSkillIds, setEditSkillIds] = useState<string[]>([]);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const skillById = useMemo(() => {
    const map: Record<string, DrawingSkill> = {};
    for (const sk of skills) map[sk.id] = sk;
    return map;
  }, [skills]);

  const openFromStudio = () => {
    const latestUserMsg = activeRecord?.messages
      ? [...activeRecord.messages].reverse().find((m) => m.role === 'user')
      : undefined;
    setEditName(activeRecord?.title ? `${activeRecord.title} 模板` : '新绘图模板');
    setEditCategory('自定义模板');
    setEditDesc('由当前画室参数与绘图技能保存');
    setEditPrompt(
      latestUserMsg?.text ||
        '为 {{主体名称}} 生成一张具备 {{材质风格}} 质感的现代产品视觉图，构图克制利落。'
    );
    setEditRatio(activeRecord?.params?.ratio || '16:9');
    setEditRes(activeRecord?.params?.resolution || '2K');
    setEditSkillIds(Array.isArray(latestUserMsg?.skillIds) ? [...latestUserMsg.skillIds] : []);
    setEditorOpen(true);
  };

  const handleTriggerUse = (tpl: FlexibleTemplate) => {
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

  const fillTargetVars = fillTarget ? extractVariables(fillTarget) : [];
  const liveFillPreview = fillTarget
    ? interpolateTemplatePrompt(getTemplatePrompt(fillTarget), fillValues)
    : '';

  return (
    <div className="dimo-draw-page-scroll" style={S.page}>
      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: '12px', flexWrap: 'wrap', marginBottom: '16px' }}>
        <div>
          <div style={{ fontSize: '16px', fontWeight: 600, letterSpacing: '-0.01em' }}>模板库</div>
          <div style={{ fontSize: '12px', color: 'var(--draw-text-muted, var(--muted-foreground))', marginTop: '2px' }}>
            固化提示词骨架、{'{{变量}}'} 槽位、比例分辨率与私有 $技能 Token，一键新建画室
          </div>
        </div>
        <button type="button" onClick={openFromStudio} style={S.btnSecondary}>
          从当前画室保存
        </button>
      </div>

      {/* Save-From-Studio Form */}
      {editorOpen ? (
        <div
          style={{
            marginBottom: '16px',
            padding: '16px',
            borderRadius: '12px',
            border: '1px solid var(--draw-border-strong, var(--border))',
            background: 'var(--draw-surface-card, var(--card))',
            display: 'flex',
            flexDirection: 'column',
            gap: '11px',
          }}
        >
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
            <span style={{ fontSize: '13px', fontWeight: 600 }}>保存为可复用模板</span>
            <button type="button" onClick={() => setEditorOpen(false)} style={S.btnGhost}>
              取消
            </button>
          </div>
          <div style={{ display: 'grid', gridTemplateColumns: '2fr 1fr 1fr 1fr', gap: '10px' }}>
            <label style={S.fieldLabel}>
              模板名称
              <input type="text" value={editName} onChange={(e) => setEditName(e.target.value)} style={S.input} />
            </label>
            <label style={S.fieldLabel}>
              分类
              <input type="text" value={editCategory} onChange={(e) => setEditCategory(e.target.value)} style={S.input} />
            </label>
            <div style={S.fieldLabel}>
              <span>画幅比例</span>
              <TahoeSelect
                value={editRatio}
                ariaLabel="画幅比例"
                options={ASPECT_RATIOS.map((r) => ({ value: r, label: r }))}
                onChange={setEditRatio}
              />
            </div>
            <div style={S.fieldLabel}>
              <span>分辨率</span>
              <TahoeSelect
                value={editRes}
                ariaLabel="分辨率"
                options={RESOLUTIONS.map((r) => ({ value: r, label: r }))}
                onChange={(val) => setEditRes(val as '1K' | '2K' | '4K')}
              />
            </div>
          </div>
          <label style={S.fieldLabel}>
            简介
            <input type="text" value={editDesc} onChange={(e) => setEditDesc(e.target.value)} placeholder="简述该模板适用的画面场景…" style={S.input} />
          </label>
          <label style={S.fieldLabel}>
            提示词骨架（使用 {'{{变量名}}'} 定义快速填充槽位）
            <textarea
              value={editPrompt}
              onChange={(e) => setEditPrompt(e.target.value)}
              rows={3}
              style={{ ...S.input, height: 'auto', padding: '8px 10px', lineHeight: 1.5, resize: 'vertical' }}
            />
          </label>
          {skills.length > 0 ? (
            <div style={{ display: 'flex', flexDirection: 'column', gap: '6px' }}>
              <span style={{ fontSize: '11px', color: 'var(--draw-text-muted, var(--muted-foreground))' }}>绑定私域绘图技能（$Token）</span>
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: '6px' }}>
                {skills.map((sk) => {
                  const selected = editSkillIds.includes(sk.id);
                  return (
                    <button
                      key={sk.id}
                      type="button"
                      onClick={() =>
                        setEditSkillIds((prev) =>
                          prev.includes(sk.id) ? prev.filter((x) => x !== sk.id) : [...prev, sk.id]
                        )
                      }
                      style={{
                        ...(selected ? S.skillChip : {
                          height: '24px',
                          padding: '0 9px',
                          borderRadius: '6px',
                          border: '1px solid var(--draw-border-subtle, var(--border))',
                          background: 'var(--draw-surface-raised, var(--card))',
                          color: 'var(--draw-text-muted, var(--muted-foreground))',
                          fontSize: '11px',
                        }),
                        height: '24px',
                        padding: '0 9px',
                        cursor: 'pointer',
                      }}
                    >
                      ${sk.name}
                    </button>
                  );
                })}
              </div>
            </div>
          ) : null}
          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: '8px' }}>
            <button type="button" onClick={() => setEditorOpen(false)} style={S.btnSecondary}>取消</button>
            <button
              type="button"
              disabled={saving || !editName.trim() || !editPrompt.trim()}
              onClick={() => void handleSaveNewTemplate()}
              style={{ ...S.btnPrimary, opacity: saving || !editName.trim() || !editPrompt.trim() ? 0.55 : 1 }}
            >
              {saving ? '保存中…' : '保存模板'}
            </button>
          </div>
        </div>
      ) : null}

      {/* {{variable}} Quick-Fill Modal */}
      {fillTarget ? (
        <div
          role="dialog"
          aria-modal="true"
          aria-label={`填充模板变量：${fillTarget.name}`}
          onClick={() => setFillTarget(null)}
          style={{
            position: 'fixed',
            inset: 0,
            zIndex: 80,
            background: 'rgba(0, 0, 0, 0.36)',
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'center',
            padding: '20px',
          }}
        >
          <div
            onClick={(e) => e.stopPropagation()}
            style={{
              width: 'min(520px, 100%)',
              background: 'var(--draw-surface-popover, var(--card))',
              border: '1px solid var(--draw-border-strong, var(--border))',
              borderRadius: '14px',
              boxShadow: 'var(--draw-shadow-popover, 0 18px 42px rgba(0,0,0,0.22))',
              padding: '18px',
              display: 'flex',
              flexDirection: 'column',
              gap: '12px',
            }}
          >
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
              <div>
                <div style={{ fontSize: '14px', fontWeight: 600 }}>{fillTarget.name}</div>
                <div style={{ fontSize: '11px', color: 'var(--draw-text-muted, var(--muted-foreground))', marginTop: '2px', fontVariantNumeric: 'tabular-nums' }}>
                  {getTemplateRatio(fillTarget)} · {getTemplateResolution(fillTarget)} · {(fillTarget.skillIds ?? []).length} 项 $技能
                </div>
              </div>
              <button type="button" onClick={() => setFillTarget(null)} style={{ ...S.btnGhost, fontSize: '16px' }} aria-label="关闭">
                ×
              </button>
            </div>
            <div style={{ display: 'flex', flexDirection: 'column', gap: '9px' }}>
              {fillTargetVars.map((v) => (
                <label key={v.key} style={{ display: 'flex', flexDirection: 'column', gap: '4px', fontSize: '12px', fontWeight: 500 }}>
                  <span>
                    {v.label}{' '}
                    <code style={{ fontSize: '10px', color: 'var(--draw-text-subtle, var(--muted-foreground))', fontWeight: 400 }}>
                      {`{{${v.key}}}`}
                    </code>
                  </span>
                  <input
                    type="text"
                    value={fillValues[v.key] ?? ''}
                    placeholder={v.placeholder}
                    onChange={(e) => setFillValues((prev) => ({ ...prev, [v.key]: e.target.value }))}
                    style={S.input}
                  />
                </label>
              ))}
            </div>
            <div style={{ padding: '10px 11px', borderRadius: '9px', background: 'var(--draw-surface-frame, var(--muted))', fontSize: '12px', lineHeight: 1.5 }}>
              <div style={{ fontSize: '10px', fontWeight: 600, color: 'var(--draw-text-muted, var(--muted-foreground))', marginBottom: '4px' }}>
                最终提示词预览
              </div>
              <div>{liveFillPreview}</div>
            </div>
            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: '8px' }}>
              <button type="button" onClick={() => setFillTarget(null)} style={S.btnSecondary}>取消</button>
              <button type="button" disabled={saving} onClick={() => void handleConfirmFill()} style={S.btnPrimary}>
                {saving ? '创建中…' : '创建画室并填入'}
              </button>
            </div>
          </div>
        </div>
      ) : null}

      {/* 3-Column Template Cards */}
      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, minmax(0, 1fr))', gap: '14px' }}>
        {templates.map((rawTpl) => {
          const tpl = rawTpl as FlexibleTemplate;
          const prompt = getTemplatePrompt(tpl);
          const desc = getTemplateDescription(tpl);
          const ratio = getTemplateRatio(tpl);
          const resolution = getTemplateResolution(tpl);
          const vars = extractVariables(tpl);
          const skillIds = Array.isArray(tpl.skillIds) ? tpl.skillIds : [];
          const isConfirmDelete = confirmDeleteId === tpl.id;

          return (
            <div
              key={tpl.id}
              style={{
                background: 'var(--draw-surface-card, var(--card))',
                border: '1px solid var(--draw-border-subtle, var(--border))',
                borderRadius: '12px',
                overflow: 'hidden',
                display: 'flex',
                flexDirection: 'column',
              }}
            >
              <div
                style={{
                  height: '104px',
                  background: 'var(--draw-surface-frame, var(--muted))',
                  padding: '12px',
                  display: 'flex',
                  flexDirection: 'column',
                  justifyContent: 'space-between',
                  position: 'relative',
                  overflow: 'hidden',
                }}
              >
                {tpl.previewImageUrl ? (
                  <img src={tpl.previewImageUrl} alt={tpl.name} style={{ position: 'absolute', inset: 0, width: '100%', height: '100%', objectFit: 'cover' }} />
                ) : (
                  <>
                    <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: '8px' }}>
                      <span style={{ height: '20px', padding: '0 7px', borderRadius: '9999px', background: 'var(--draw-surface-raised, var(--card))', border: '1px solid var(--draw-border-subtle, var(--border))', fontSize: '10px', fontWeight: 500, display: 'inline-flex', alignItems: 'center' }}>
                        {tpl.category || '通用'}
                      </span>
                      <span style={{ fontSize: '11px', fontVariantNumeric: 'tabular-nums', color: 'var(--draw-text-muted, var(--muted-foreground))', fontWeight: 500 }}>
                        {ratio} · {resolution}
                      </span>
                    </div>
                    <div style={{ fontSize: '11px', color: 'var(--draw-text-muted, var(--muted-foreground))', lineHeight: 1.45, display: '-webkit-box', WebkitLineClamp: 3, WebkitBoxOrient: 'vertical', overflow: 'hidden' }}>
                      {prompt}
                    </div>
                  </>
                )}
              </div>

              <div style={{ padding: '12px', display: 'flex', flexDirection: 'column', gap: '8px', flex: 1 }}>
                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: '6px' }}>
                  <div style={{ fontSize: '13px', fontWeight: 600 }}>{tpl.name}</div>
                  <span style={{ ...S.skillChip, borderRadius: '9999px', fontVariantNumeric: 'tabular-nums', flexShrink: 0 }}>
                    $技能 {skillIds.length}
                  </span>
                </div>

                {desc ? (
                  <div style={{ fontSize: '12px', color: 'var(--draw-text-muted, var(--muted-foreground))', lineHeight: 1.45 }}>
                    {desc}
                  </div>
                ) : null}

                <div style={{ display: 'flex', flexWrap: 'wrap', gap: '5px' }}>
                  {skillIds.map((sid) => (
                    <span key={sid} style={S.skillChip}>
                      ${skillById[sid]?.name ?? sid}
                    </span>
                  ))}
                  {vars.length > 0 ? (
                    <span style={{ height: '20px', padding: '0 6px', borderRadius: '6px', background: 'var(--draw-surface-control, rgba(128,128,128,0.1))', color: 'var(--draw-text-muted, var(--muted-foreground))', fontSize: '10px', fontVariantNumeric: 'tabular-nums', display: 'inline-flex', alignItems: 'center' }}>
                      {vars.length} 个变量槽
                    </span>
                  ) : null}
                </div>

                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: '8px', marginTop: 'auto', paddingTop: '6px' }}>
                  <button type="button" onClick={() => handleTriggerUse(tpl)} style={{ ...S.btnPrimary, height: '28px', padding: '0 12px', borderRadius: '8px' }}>
                    使用模板
                  </button>
                  {isConfirmDelete ? (
                    <div style={{ display: 'flex', gap: '4px' }}>
                      <button
                        type="button"
                        onClick={() => {
                          setConfirmDeleteId(null);
                          void onDeleteTemplate(tpl.id);
                        }}
                        style={{ ...S.btnGhost, background: 'rgba(245, 24, 24, 0.14)', color: 'var(--draw-status-danger, #dc2626)', fontWeight: 500 }}
                      >
                        确认删除
                      </button>
                      <button type="button" onClick={() => setConfirmDeleteId(null)} style={S.btnGhost}>
                        取消
                      </button>
                    </div>
                  ) : (
                    <button type="button" onClick={() => setConfirmDeleteId(tpl.id)} style={S.btnGhost}>
                      删除
                    </button>
                  )}
                </div>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
