import React, { useMemo, useState } from 'react';
import type { DrawingSkill } from '../types';
import { SkillPackagePage } from './SkillPackagePage';
import { TahoeSelect } from './TahoeControls';

export const SKILL_CATEGORIES = [
  '构图规则',
  '色调规范',
  '图层规则',
  '光影材质',
  '风格规范',
] as const;

export type SkillCategory = (typeof SKILL_CATEGORIES)[number];

export interface SkillsViewProps {
  skills: DrawingSkill[];
  activeDraftSkillIds?: string[];
  invoke: <T = unknown>(handler: string, input?: Record<string, unknown>) => Promise<T>;
  onSaveSkill: (payload: {
    id?: string;
    name: string;
    category: string;
    rule: string;
  }) => Promise<void> | void;
  onSkillUpdated?: (skill: DrawingSkill) => void;
  onDeleteSkill: (skillId: string) => Promise<void> | void;
  onInsertSkillToSession: (skill: DrawingSkill) => void;
  onNotify?: (message: string, kind?: 'info' | 'error') => void;
}

type FlexibleSkill = DrawingSkill & {
  rule?: string;
  rules?: string;
  summary?: string;
};

function getSkillRuleBody(skill: FlexibleSkill): string {
  return String(skill.rule ?? skill.rules ?? skill.summary ?? '').trim();
}

function normalizeCategoryBucket(rawCategory: string): string {
  const c = (rawCategory || '').trim();
  if (c.includes('构图')) return '构图规则';
  if (c.includes('色') || c.includes('调')) return '色调规范';
  if (c.includes('图层') || c.includes('景深')) return '图层规则';
  if (c.includes('光') || c.includes('材质')) return '光影材质';
  return '风格规范';
}

export function SkillsView({
  skills,
  activeDraftSkillIds = [],
  invoke,
  onSaveSkill,
  onSkillUpdated,
  onDeleteSkill,
  onInsertSkillToSession,
  onNotify,
}: SkillsViewProps) {
  const [inspectSkillId, setInspectSkillId] = useState<string | null>(null);
  const [categoryFilter, setCategoryFilter] = useState<string>('全部');
  const [editorMode, setEditorMode] = useState<'closed' | 'create' | 'edit'>('closed');
  const [editingId, setEditingId] = useState<string | undefined>(undefined);
  const [nameInput, setNameInput] = useState('');
  const [categoryInput, setCategoryInput] = useState<string>('构图规则');
  const [ruleInput, setRuleInput] = useState('');
  const [saving, setSaving] = useState(false);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  const visibleSkills = useMemo(() => {
    if (categoryFilter === '全部') return skills;
    return skills.filter(
      (sk) =>
        sk.category === categoryFilter ||
        normalizeCategoryBucket(sk.category) === categoryFilter
    );
  }, [skills, categoryFilter]);

  const openCreate = () => {
    setEditingId(undefined);
    setNameInput('');
    setCategoryInput('构图规则');
    setRuleInput('');
    setEditorMode('create');
  };

  const openEdit = (sk: FlexibleSkill) => {
    setEditingId(sk.id);
    setNameInput(sk.name);
    setCategoryInput(
      SKILL_CATEGORIES.includes(sk.category as SkillCategory)
        ? sk.category
        : normalizeCategoryBucket(sk.category)
    );
    setRuleInput(getSkillRuleBody(sk));
    setEditorMode('edit');
  };

  const handleSave = async () => {
    const name = nameInput.trim();
    const rule = ruleInput.trim();
    if (!name || !rule) return;
    setSaving(true);
    try {
      await onSaveSkill({
        id: editingId,
        name,
        category: categoryInput,
        rule,
      });
      setEditorMode('closed');
    } finally {
      setSaving(false);
    }
  };

  const inspectSkill = useMemo(
    () => (inspectSkillId ? skills.find((s) => s.id === inspectSkillId) ?? null : null),
    [inspectSkillId, skills],
  );

  if (inspectSkill) {
    return (
      <SkillPackagePage
        skill={inspectSkill}
        invoke={invoke}
        onBack={() => setInspectSkillId(null)}
        onInsertSkillToSession={onInsertSkillToSession}
        onSkillUpdated={(updated) => onSkillUpdated?.(updated)}
        onNotify={onNotify}
      />
    );
  }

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
      {/* Header */}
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
            绘图技能库
          </div>
          <div
            style={{
              fontSize: '12px',
              color: 'var(--text-muted, var(--muted-foreground))',
              marginTop: '2px',
            }}
          >
            管理构图、色调、图层与布光规则，在画室会话中以 $技能名 Token 按需注入
          </div>
        </div>

        <button
          type="button"
          onClick={openCreate}
          style={{
            height: '30px',
            padding: '0 12px',
            borderRadius: '10px',
            border: 'none',
            background: 'var(--ink-primary, var(--primary, #1B1B1B))',
            color: 'var(--ink-primary-fg, var(--primary-foreground, #ffffff))',
            fontSize: '12px',
            fontWeight: 500,
            cursor: 'pointer',
          }}
        >
          + 新建绘图技能
        </button>
      </div>

      {/* Isolation Indicator Banner */}
      <div
        style={{
          padding: '9px 13px',
          borderRadius: '10px',
          background: 'var(--surface-frame, var(--muted, #f4f4f4))',
          fontSize: '12px',
          color: 'var(--text-muted, var(--muted-foreground))',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: '10px',
          flexWrap: 'wrap',
          marginBottom: '14px',
        }}
      >
        <span>
          隔离作用域：
          <code
            style={{
              fontFamily: 'var(--font-mono, ui-monospace, monospace)',
              fontWeight: 600,
              color: 'var(--text-strong, var(--foreground))',
              marginLeft: '4px',
            }}
          >
            plugin-private://dimo.draw/skills/
          </code>
          <span style={{ marginLeft: '6px' }}>· 仅对绘图插件会话可见，不写入全局 Skill 目录</span>
        </span>
        <span
          style={{
            height: '20px',
            padding: '0 8px',
            borderRadius: '9999px',
            fontSize: '10px',
            fontWeight: 500,
            background: 'var(--status-success-bg, rgba(134,179,0,0.14))',
            color: 'var(--status-success-text, #445c00)',
            display: 'inline-flex',
            alignItems: 'center',
          }}
        >
          与全局 Skill 完全隔离
        </span>
      </div>

      {/* Category Filter Pills */}
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: '6px', marginBottom: '14px' }}>
        {(['全部', ...SKILL_CATEGORIES] as const).map((cat) => {
          const active = categoryFilter === cat;
          return (
            <button
              key={cat}
              type="button"
              onClick={() => setCategoryFilter(cat)}
              style={{
                height: '26px',
                padding: '0 10px',
                borderRadius: '9999px',
                border: '1px solid var(--border-subtle, var(--border))',
                background: active
                  ? 'var(--ink-primary, var(--primary, #1B1B1B))'
                  : 'var(--surface-raised, var(--card))',
                color: active
                  ? 'var(--ink-primary-fg, var(--primary-foreground, #ffffff))'
                  : 'var(--text-muted, var(--muted-foreground))',
                fontSize: '11px',
                fontWeight: 500,
                cursor: 'pointer',
              }}
            >
              {cat}
            </button>
          );
        })}
      </div>

      {/* Create / Edit Skill Panel */}
      {editorMode !== 'closed' ? (
        <div
          style={{
            marginBottom: '16px',
            padding: '16px',
            borderRadius: '12px',
            border: '1px solid var(--border-strong, var(--border))',
            background: 'var(--surface-card, var(--card))',
            display: 'flex',
            flexDirection: 'column',
            gap: '11px',
          }}
        >
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
            <span style={{ fontSize: '13px', fontWeight: 600 }}>
              {editorMode === 'create' ? '新建私域绘图技能' : '编辑私域绘图技能'}
            </span>
            {nameInput.trim() ? (
              <span
                style={{
                  height: '20px',
                  padding: '0 7px',
                  borderRadius: '6px',
                  background: 'var(--token-skill-bg, rgba(22,163,74,0.11))',
                  border: '1px solid var(--token-skill-border, rgba(22,163,74,0.24))',
                  color: 'var(--token-skill-fg, #15803d)',
                  fontSize: '11px',
                  fontWeight: 500,
                  display: 'inline-flex',
                  alignItems: 'center',
                }}
              >
                ${nameInput.trim()}
              </span>
            ) : null}
          </div>

          <div style={{ display: 'grid', gridTemplateColumns: '2fr 1fr', gap: '10px' }}>
            <label style={{ display: 'flex', flexDirection: 'column', gap: '4px', fontSize: '11px', color: 'var(--text-muted, var(--muted-foreground))' }}>
              技能名称（用作 $Token 标识）
              <input
                type="text"
                value={nameInput}
                onChange={(e) => setNameInput(e.target.value)}
                placeholder="例如：极简瑞士构图"
                style={{
                  height: '32px',
                  padding: '0 10px',
                  borderRadius: '8px',
                  border: '1px solid var(--border-subtle, var(--border))',
                  background: 'var(--surface-raised, var(--card))',
                  color: 'var(--text-strong, var(--foreground))',
                  fontSize: '12px',
                }}
              />
            </label>

            <div style={{ display: 'flex', flexDirection: 'column', gap: '4px', fontSize: '11px', color: 'var(--text-muted, var(--muted-foreground))' }}>
              <span>规则分类</span>
              <TahoeSelect
                value={categoryInput}
                ariaLabel="规则分类"
                options={SKILL_CATEGORIES.map((cat) => ({ value: cat, label: cat }))}
                onChange={setCategoryInput}
              />
            </div>
          </div>

          <label style={{ display: 'flex', flexDirection: 'column', gap: '4px', fontSize: '11px', color: 'var(--text-muted, var(--muted-foreground))' }}>
            Markdown 绘图规则正文（生图时自动编译注入提示词）
            <textarea
              value={ruleInput}
              onChange={(e) => setRuleInput(e.target.value)}
              rows={5}
              placeholder="- 采用 12 列瑞士网格对齐主体，保留至少 35% 留白&#10;- 杜绝霓虹光晕和多余装饰元素"
              style={{
                padding: '9px 10px',
                borderRadius: '8px',
                border: '1px solid var(--border-subtle, var(--border))',
                background: 'var(--surface-raised, var(--card))',
                color: 'var(--text-strong, var(--foreground))',
                fontFamily: 'var(--font-mono, ui-monospace, monospace)',
                fontSize: '12px',
                lineHeight: 1.5,
                resize: 'vertical',
              }}
            />
          </label>

          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: '8px' }}>
            <button
              type="button"
              onClick={() => setEditorMode('closed')}
              style={{
                height: '30px',
                padding: '0 12px',
                borderRadius: '8px',
                border: '1px solid var(--border-subtle, var(--border))',
                background: 'transparent',
                color: 'var(--text-muted, var(--muted-foreground))',
                fontSize: '12px',
                cursor: 'pointer',
              }}
            >
              取消
            </button>
            <button
              type="button"
              disabled={saving || !nameInput.trim() || !ruleInput.trim()}
              onClick={() => void handleSave()}
              style={{
                height: '30px',
                padding: '0 14px',
                borderRadius: '8px',
                border: 'none',
                background: 'var(--ink-primary, var(--primary, #1B1B1B))',
                color: 'var(--ink-primary-fg, var(--primary-foreground, #ffffff))',
                fontSize: '12px',
                fontWeight: 500,
                cursor: 'pointer',
                opacity: saving || !nameInput.trim() || !ruleInput.trim() ? 0.55 : 1,
              }}
            >
              {saving ? '保存中…' : '保存技能'}
            </button>
          </div>
        </div>
      ) : null}

      {/* Tahoe Inset Grouped List */}
      <div
        className="dimo-draw-inset-group"
        style={{
          background: 'var(--surface-card, var(--card))',
          border: '1px solid var(--border-subtle, var(--border))',
          borderRadius: '12px',
          overflow: 'hidden',
        }}
      >
        {visibleSkills.length === 0 ? (
          <div
            style={{
              padding: '32px 16px',
              textAlign: 'center',
              fontSize: '12px',
              color: 'var(--text-muted, var(--muted-foreground))',
            }}
          >
            当前分类下暂无私域绘图技能
          </div>
        ) : (
          visibleSkills.map((rawSkill, index) => {
            const sk = rawSkill as FlexibleSkill;
            const ruleBody = getSkillRuleBody(sk);
            const isInDraft = activeDraftSkillIds.includes(sk.id);
            const isConfirmDelete = confirmDeleteId === sk.id;

            return (
              <div
                key={sk.id}
                role="button"
                tabIndex={0}
                className="dimo-draw-inset-row dimo-draw-skill-list-row"
                onClick={() => setInspectSkillId(sk.id)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' || e.key === ' ') {
                    e.preventDefault();
                    setInspectSkillId(sk.id);
                  }
                }}
                style={{
                  padding: '14px 16px',
                  display: 'flex',
                  alignItems: 'flex-start',
                  justifyContent: 'space-between',
                  gap: '16px',
                  position: 'relative',
                  cursor: 'pointer',
                  borderTop:
                    index > 0
                      ? '1px solid var(--border-subtle, rgba(128,128,128,0.12))'
                      : 'none',
                }}
              >
                <div style={{ flex: 1, minWidth: 0 }}>
                  <div style={{ display: 'flex', alignItems: 'center', gap: '8px', flexWrap: 'wrap' }}>
                    <span
                      style={{
                        display: 'inline-flex',
                        alignItems: 'center',
                        gap: '4px',
                        height: '22px',
                        padding: '0 7px',
                        borderRadius: '6px',
                        background: 'var(--token-skill-bg, rgba(22,163,74,0.11))',
                        border: '1px solid var(--token-skill-border, rgba(22,163,74,0.24))',
                        color: 'var(--token-skill-fg, #15803d)',
                        fontSize: '12px',
                        fontWeight: 500,
                      }}
                    >
                      <svg
                        width="11"
                        height="11"
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="2"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      >
                        <path d="m12 3-1.9 5.8a2 2 0 0 1-1.3 1.3L3 12l5.8 1.9a2 2 0 0 1 1.3 1.3L12 21l1.9-5.8a2 2 0 0 1 1.3-1.3L21 12l-5.8-1.9a2 2 0 0 1-1.3-1.3Z" />
                      </svg>
                      ${sk.name}
                    </span>

                    <span
                      style={{
                        height: '20px',
                        padding: '0 7px',
                        borderRadius: '9999px',
                        background: 'var(--surface-control, rgba(128,128,128,0.1))',
                        color: 'var(--text-muted, var(--muted-foreground))',
                        fontSize: '10px',
                        fontWeight: 500,
                        display: 'inline-flex',
                        alignItems: 'center',
                      }}
                    >
                      {sk.category}
                    </span>

                    <code
                      style={{
                        fontSize: '10px',
                        color: 'var(--text-subtle, var(--muted-foreground))',
                        fontFamily: 'var(--font-mono, ui-monospace, monospace)',
                      }}
                    >
                      {sk.id}
                    </code>
                  </div>

                  <div
                    className="dimo-draw-skill-rule-box"
                    style={{
                      marginTop: '8px',
                      padding: '8px 10px',
                      borderLeft: '2px solid var(--border-strong, var(--border))',
                      background: 'var(--surface-frame, var(--muted, #f4f4f4))',
                      borderRadius: '0 6px 6px 0',
                      fontFamily: 'var(--font-mono, ui-monospace, monospace)',
                      fontSize: '11px',
                      color: 'var(--text-muted, var(--muted-foreground))',
                      lineHeight: 1.55,
                      whiteSpace: 'pre-wrap',
                      wordBreak: 'break-word',
                    }}
                  >
                    {ruleBody}
                  </div>
                </div>

                {/* Row Actions */}
                <div
                  onClick={(e) => e.stopPropagation()}
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    gap: '6px',
                    flexShrink: 0,
                  }}
                >
                  <button
                    type="button"
                    onClick={() => setInspectSkillId(sk.id)}
                    style={{
                      height: '28px',
                      padding: '0 9px',
                      borderRadius: '8px',
                      border: 'none',
                      background: 'transparent',
                      color: 'var(--draw-text-muted, var(--muted-foreground))',
                      fontSize: '11px',
                      cursor: 'pointer',
                    }}
                  >
                    查看内容包
                  </button>
                  <button
                    type="button"
                    onClick={() => onInsertSkillToSession(sk)}
                    style={{
                      height: '28px',
                      padding: '0 10px',
                      borderRadius: '8px',
                      border: isInDraft
                        ? '1px solid var(--token-skill-border, rgba(22,163,74,0.35))'
                        : '1px solid var(--border-subtle, var(--border))',
                      background: isInDraft
                        ? 'var(--token-skill-bg, rgba(22,163,74,0.11))'
                        : 'var(--surface-raised, var(--card))',
                      color: isInDraft
                        ? 'var(--token-skill-fg, #15803d)'
                        : 'var(--text-strong, var(--foreground))',
                      fontSize: '11px',
                      fontWeight: 500,
                      cursor: 'pointer',
                    }}
                  >
                    {isInDraft ? '✓ 已插入会话' : '+ 插入到当前会话'}
                  </button>

                  <button
                    type="button"
                    onClick={() => openEdit(sk)}
                    style={{
                      height: '28px',
                      padding: '0 9px',
                      borderRadius: '8px',
                      border: 'none',
                      background: 'transparent',
                      color: 'var(--text-muted, var(--muted-foreground))',
                      fontSize: '11px',
                      cursor: 'pointer',
                    }}
                  >
                    编辑
                  </button>

                  {isConfirmDelete ? (
                    <>
                      <button
                        type="button"
                        onClick={() => {
                          setConfirmDeleteId(null);
                          void onDeleteSkill(sk.id);
                        }}
                        style={{
                          height: '26px',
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
                        确认
                      </button>
                      <button
                        type="button"
                        onClick={() => setConfirmDeleteId(null)}
                        style={{
                          height: '26px',
                          padding: '0 6px',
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
                    <button
                      type="button"
                      onClick={() => setConfirmDeleteId(sk.id)}
                      style={{
                        height: '28px',
                        padding: '0 8px',
                        borderRadius: '8px',
                        border: 'none',
                        background: 'transparent',
                        color: 'var(--text-muted, var(--muted-foreground))',
                        fontSize: '11px',
                        cursor: 'pointer',
                      }}
                    >
                      删除
                    </button>
                  )}
                </div>
              </div>
            );
          })
        )}
      </div>
    </div>
  );
}
