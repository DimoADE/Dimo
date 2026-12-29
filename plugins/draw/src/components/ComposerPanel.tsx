import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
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
  CheckIcon,
  ChevronRightIcon,
  GridIcon,
  PlusIcon,
  SendIcon,
  SettingsIcon,
  SlidersIcon,
  SparklesIcon,
  UploadIcon,
  XIcon,
} from './Icons';
import { TahoeSlider } from './TahoeControls';

const RATIO_OPTIONS = ['1:1', '16:9', '4:3', '3:4', '9:16', '3:2', '2:3', '21:9'] as const;
const RESOLUTION_OPTIONS: readonly ResolutionTier[] = ['1K', '2K', '4K'];
const COUNT_OPTIONS = [1, 2, 4, 8] as const;

const INLINE_SKILL_TOKEN_REGEX = /(\$[\p{L}_][\p{L}\p{N}_-]*)/gu;
const DOLLAR_TRIGGER_REGEX = /(?:^|[\s\u00A0])\$([\p{L}\p{N}_-]*)$/u;

type PopoverKind = 'params' | 'skills' | 'assets' | null;
type ParamSectionKey = 'model' | 'ratio' | 'resolution' | 'count' | 'transparent' | 'seed' | 'editStrength' | null;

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
  const enabledProfiles = profiles.filter((p) => p.enabled !== false);
  const directProfile = enabledProfiles.find((p) => p.id === profileId) ?? null;
  if (directProfile) {
    const enabledModels = directProfile.models.filter((m) => m.enabled !== false);
    const pool = enabledModels.length > 0 ? enabledModels : directProfile.models;
    const directModel = pool.find((m) => m.id === modelId) ?? pool[0] ?? null;
    if (directModel) return { profile: directProfile, model: directModel };
  }
  for (const p of enabledProfiles) {
    const firstModel = p.models.find((m) => m.enabled !== false) ?? p.models[0];
    if (firstModel) return { profile: p, model: firstModel };
  }
  return { profile: null, model: null };
}

function createSkillTokenNode(tokenText: string): HTMLSpanElement {
  const normalized = tokenText.startsWith('$') ? tokenText : `$${tokenText}`;
  const span = document.createElement('span');
  span.className = 'dimo-draw-skill-token dimo-draw-skill-token--inline';
  span.contentEditable = 'false';
  span.setAttribute('data-skill-token', normalized);

  const svgNS = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(svgNS, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('width', '11');
  svg.setAttribute('height', '11');
  svg.setAttribute('fill', 'none');
  svg.setAttribute('stroke', 'currentColor');
  svg.setAttribute('stroke-width', '1.85');
  svg.setAttribute('stroke-linecap', 'round');
  svg.setAttribute('stroke-linejoin', 'round');
  svg.setAttribute('class', 'dimo-draw-ic');
  svg.setAttribute('aria-hidden', 'true');
  const p1 = document.createElementNS(svgNS, 'path');
  p1.setAttribute('d', 'm12 3-1.9 5.8a2 2 0 0 1-1.3 1.3L3 12l5.8 1.9a2 2 0 0 1 1.3 1.3L12 21l1.9-5.8a2 2 0 0 1 1.3-1.3L21 12l-5.8-1.9a2 2 0 0 1-1.3-1.3Z');
  svg.appendChild(p1);

  const label = document.createElement('span');
  label.textContent = normalized;

  span.appendChild(svg);
  span.appendChild(label);
  return span;
}

function serializeEditorNode(node: Node): string {
  if (node.nodeType === Node.TEXT_NODE) {
    return (node.textContent ?? '').replace(/\u00A0/g, ' ');
  }
  if (node.nodeType !== Node.ELEMENT_NODE) return '';
  const el = node as HTMLElement;
  const token = el.getAttribute('data-skill-token');
  if (token) return token;
  if (el.tagName === 'BR') return '\n';

  let out = '';
  for (let i = 0; i < el.childNodes.length; i += 1) {
    const child = el.childNodes[i];
    if (
      child.nodeType === Node.ELEMENT_NODE &&
      ((child as HTMLElement).tagName === 'DIV' || (child as HTMLElement).tagName === 'P')
    ) {
      if (out.length > 0 && !out.endsWith('\n')) out += '\n';
      out += serializeEditorNode(child);
    } else {
      out += serializeEditorNode(child);
    }
  }
  return out;
}

function serializeEditorRoot(root: HTMLElement): string {
  const raw = serializeEditorNode(root);
  // Strip single trailing browser sentinel newline when the editor is visually empty
  if (raw === '\n') return '';
  return raw;
}

function renderTextToEditorDom(root: HTMLElement, value: string): void {
  root.innerHTML = '';
  if (!value) return;
  const lines = value.split('\n');
  lines.forEach((line, lineIdx) => {
    if (lineIdx > 0) root.appendChild(document.createElement('br'));
    if (!line) return;
    const parts = line.split(INLINE_SKILL_TOKEN_REGEX);
    for (const part of parts) {
      if (!part) continue;
      if (part.startsWith('$') && part.length > 1) {
        root.appendChild(createSkillTokenNode(part));
      } else {
        root.appendChild(document.createTextNode(part));
      }
    }
  });
}

function placeCaretAfterNode(node: Node): Range | null {
  const sel = window.getSelection();
  if (!sel) return null;
  const range = document.createRange();
  range.setStartAfter(node);
  range.collapse(true);
  sel.removeAllRanges();
  sel.addRange(range);
  return range.cloneRange();
}

function placeCaretAtEnd(root: HTMLElement): Range | null {
  const sel = window.getSelection();
  if (!sel) return null;
  const range = document.createRange();
  range.selectNodeContents(root);
  range.collapse(false);
  sel.removeAllRanges();
  sel.addRange(range);
  return range.cloneRange();
}

export function ComposerPanel({
  text,
  params,
  providerProfiles,
  skills,
  assets,
  pendingAttachments,
  isGenerating = false,
  resolveImageUrl,
  onTextChange,
  onParamsChange,
  onAddAttachment,
  onRemoveAttachment,
  onClearAttachments,
  onSend,
  onNavigateSkills,
  onOpenSettings,
}: ComposerPanelProps) {
  const [openPopover, setOpenPopover] = useState<PopoverKind>(null);
  const [activeParamSection, setActiveParamSection] = useState<ParamSectionKey>(null);
  const [skillQuery, setSkillQuery] = useState('');
  const [skillTriggerMode, setSkillTriggerMode] = useState<'button' | 'dollar'>('button');
  const [activeSkillIdx, setActiveSkillIdx] = useState(0);
  const [batchOpen, setBatchOpen] = useState(false);
  const [batchText, setBatchText] = useState('');
  const [dragOver, setDragOver] = useState(false);
  const [drawerCollapsed, setDrawerCollapsed] = useState(false);

  const stackRef = useRef<HTMLDivElement | null>(null);
  const editorRef = useRef<HTMLDivElement | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const savedRangeRef = useRef<Range | null>(null);
  const lastEmittedTextRef = useRef<string>(text);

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

  const filteredSkills = useMemo(() => {
    const q = skillQuery.trim().toLowerCase();
    if (!q) return skills;
    return skills.filter(
      (sk) =>
        sk.name.toLowerCase().includes(q) ||
        sk.category.toLowerCase().includes(q) ||
        (sk.summary || '').toLowerCase().includes(q),
    );
  }, [skills, skillQuery]);

  // Reset drawer collapse state whenever attachments are cleared
  useEffect(() => {
    if (pendingAttachments.length === 0 && drawerCollapsed) {
      setDrawerCollapsed(false);
    }
  }, [pendingAttachments.length, drawerCollapsed]);

  // Keep activeSkillIdx in bounds when filteredSkills changes
  useEffect(() => {
    setActiveSkillIdx((idx) => (filteredSkills.length === 0 ? 0 : Math.min(idx, filteredSkills.length - 1)));
  }, [filteredSkills.length]);

  // Sync external `text` prop changes (clear after send, template fill, annotation fill, SkillsView insert)
  useEffect(() => {
    const editor = editorRef.current;
    if (!editor) return;
    if (text === lastEmittedTextRef.current) return;
    lastEmittedTextRef.current = text;
    renderTextToEditorDom(editor, text);
    if (document.activeElement === editor) {
      savedRangeRef.current = placeCaretAtEnd(editor);
    } else {
      savedRangeRef.current = null;
    }
  }, [text]);

  // Initial mount hydration
  useEffect(() => {
    const editor = editorRef.current;
    if (!editor) return;
    if (text) {
      renderTextToEditorDom(editor, text);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (!openPopover) return;
    const handlePointerDown = (e: MouseEvent) => {
      if (stackRef.current && !stackRef.current.contains(e.target as Node)) {
        setOpenPopover(null);
        setActiveParamSection(null);
      }
    };
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setOpenPopover(null);
        setActiveParamSection(null);
      }
    };
    document.addEventListener('mousedown', handlePointerDown);
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      document.removeEventListener('mousedown', handlePointerDown);
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [openPopover]);

  const captureCaretRange = useCallback(() => {
    const editor = editorRef.current;
    const sel = window.getSelection();
    if (!editor || !sel || sel.rangeCount === 0) return;
    const range = sel.getRangeAt(0);
    if (editor.contains(range.startContainer) && editor.contains(range.endContainer)) {
      savedRangeRef.current = range.cloneRange();
    }
  }, []);

  const detectDollarTrigger = useCallback(() => {
    const editor = editorRef.current;
    const sel = window.getSelection();
    if (!editor || !sel || sel.rangeCount === 0 || !sel.isCollapsed) return;
    const range = sel.getRangeAt(0);
    if (!editor.contains(range.startContainer)) return;

    if (range.startContainer.nodeType === Node.TEXT_NODE) {
      const beforeCaret = (range.startContainer.textContent ?? '').slice(0, range.startOffset);
      const match = beforeCaret.match(DOLLAR_TRIGGER_REGEX);
      if (match) {
        setSkillTriggerMode('dollar');
        setSkillQuery(match[1] ?? '');
        setActiveSkillIdx(0);
        setOpenPopover('skills');
        return;
      }
    }
    if (openPopover === 'skills' && skillTriggerMode === 'dollar') {
      setOpenPopover(null);
      setSkillQuery('');
    }
  }, [openPopover, skillTriggerMode]);

  const emitEditorText = useCallback(() => {
    const editor = editorRef.current;
    if (!editor) return;
    const serialized = serializeEditorRoot(editor);
    lastEmittedTextRef.current = serialized;
    onTextChange(serialized);
  }, [onTextChange]);

  const insertSkillAtCaret = useCallback(
    (skill: DrawingSkill) => {
      const editor = editorRef.current;
      if (!editor) return;

      editor.focus();
      const sel = window.getSelection();
      let range: Range | null = null;

      if (sel && sel.rangeCount > 0) {
        const current = sel.getRangeAt(0);
        if (editor.contains(current.startContainer) && editor.contains(current.endContainer)) {
          range = current.cloneRange();
        }
      }
      if (
        !range &&
        savedRangeRef.current &&
        editor.contains(savedRangeRef.current.startContainer) &&
        editor.contains(savedRangeRef.current.endContainer)
      ) {
        range = savedRangeRef.current.cloneRange();
      }
      if (!range) {
        range = document.createRange();
        range.selectNodeContents(editor);
        range.collapse(false);
      }

      // If opened via typing `$query`, replace that `$query` segment cleanly
      if (
        skillTriggerMode === 'dollar' &&
        range.collapsed &&
        range.startContainer.nodeType === Node.TEXT_NODE
      ) {
        const textNode = range.startContainer as Text;
        const before = (textNode.textContent ?? '').slice(0, range.startOffset);
        const match = before.match(DOLLAR_TRIGGER_REGEX);
        if (match) {
          const fullMatchedLen = match[1].length + 1; // `$` + query
          range.setStart(textNode, Math.max(0, range.startOffset - fullMatchedLen));
        }
      }

      range.deleteContents();

      // Add a leading space if immediately preceded by non-whitespace text
      let needsLeadingSpace = false;
      if (range.startContainer.nodeType === Node.TEXT_NODE && range.startOffset > 0) {
        const prevChar = (range.startContainer.textContent ?? '')[range.startOffset - 1];
        if (prevChar && !/\s/.test(prevChar)) needsLeadingSpace = true;
      }

      const tokenEl = createSkillTokenNode(`$${skill.name}`);
      const trailingSpace = document.createTextNode('\u00A0');
      const frag = document.createDocumentFragment();
      if (needsLeadingSpace) frag.appendChild(document.createTextNode(' '));
      frag.appendChild(tokenEl);
      frag.appendChild(trailingSpace);

      range.insertNode(frag);
      savedRangeRef.current = placeCaretAfterNode(trailingSpace);

      setOpenPopover(null);
      setSkillQuery('');
      setSkillTriggerMode('button');
      emitEditorText();
    },
    [emitEditorText, skillTriggerMode],
  );

  const togglePopover = (kind: Exclude<PopoverKind, null>) => {
    setOpenPopover((prev) => {
      const next = prev === kind ? null : kind;
      if (next !== 'params') setActiveParamSection(null);
      if (next === 'skills') {
        setSkillTriggerMode('button');
        setSkillQuery('');
        setActiveSkillIdx(0);
      }
      return next;
    });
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

  const handlePaste = (e: React.ClipboardEvent<HTMLDivElement>) => {
    const items = e.clipboardData?.items;
    if (items) {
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
        return;
      }
    }
    // Always paste plain text cleanly into contentEditable
    const plain = e.clipboardData?.getData('text/plain');
    if (typeof plain === 'string') {
      e.preventDefault();
      document.execCommand('insertText', false, plain);
      captureCaretRange();
      emitEditorText();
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
    const currentText = editorRef.current ? serializeEditorRoot(editorRef.current) : text;
    const trimmed = currentText.trim();
    const lines = batchOpen ? batchLines : undefined;
    if (!trimmed && pendingAttachments.length === 0 && (!lines || lines.length === 0)) {
      return;
    }
    setOpenPopover(null);
    setActiveParamSection(null);
    onSend({
      text: trimmed,
      batchLines: lines && lines.length > 0 ? lines : undefined,
    });
    if (batchOpen && lines && lines.length > 0) {
      setBatchOpen(false);
    }
  };

  const handleEditorKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (openPopover === 'skills' && filteredSkills.length > 0) {
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        setActiveSkillIdx((idx) => (idx + 1) % filteredSkills.length);
        return;
      }
      if (e.key === 'ArrowUp') {
        e.preventDefault();
        setActiveSkillIdx((idx) => (idx - 1 + filteredSkills.length) % filteredSkills.length);
        return;
      }
      if ((e.key === 'Enter' || e.key === 'Tab') && !e.shiftKey && !e.nativeEvent.isComposing) {
        e.preventDefault();
        const chosen = filteredSkills[activeSkillIdx] ?? filteredSkills[0];
        if (chosen) insertSkillAtCaret(chosen);
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        setOpenPopover(null);
        return;
      }
    }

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

      {/* Secondary Popover: Compact Dimo / SlashCommand-style Skill List */}
      {openPopover === 'skills' ? (
        <div
          className="dimo-draw-command-menu"
          role="listbox"
          aria-label="插入绘图技能 Token"
          onMouseDown={(e) => {
            if ((e.target as HTMLElement).tagName !== 'INPUT') {
              e.preventDefault();
            }
          }}
        >
          {filteredSkills.length > 0 ? (
            <div className="dimo-draw-command-list">
              {filteredSkills.map((sk, idx) => {
                const isActive = idx === activeSkillIdx;
                const desc = sk.summary || sk.category;
                return (
                  <button
                    key={sk.id}
                    type="button"
                    role="option"
                    aria-selected={isActive}
                    className={`dimo-draw-command-row ${isActive ? 'active' : ''}`}
                    onMouseEnter={() => setActiveSkillIdx(idx)}
                    onClick={() => insertSkillAtCaret(sk)}
                  >
                    <span className="dimo-draw-command-name">${sk.name}</span>
                    {desc ? (
                      <span className="dimo-draw-command-desc" title={desc}>
                        {desc}
                      </span>
                    ) : null}
                  </button>
                );
              })}
            </div>
          ) : (
            <div className="dimo-draw-command-empty">
              {skills.length === 0 ? (
                <button
                  type="button"
                  className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs"
                  onClick={() => {
                    setOpenPopover(null);
                    onNavigateSkills();
                  }}
                >
                  暂无绘图技能 · 前往技能库创建
                </button>
              ) : (
                `未找到匹配「${skillQuery}」的技能`
              )}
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

      {/* Dimo ComposerDrawer-style Collapsible Attachment Drawer tucked seamlessly behind Composer */}
      {pendingAttachments.length > 0 ? (
        <div
          className={`dimo-draw-attachment-drawer ${drawerCollapsed ? 'is-collapsed' : ''}`}
          aria-label="已引用图片附件"
        >
          <button
            type="button"
            className="dimo-draw-drawer-handle-btn"
            aria-expanded={!drawerCollapsed}
            aria-label={drawerCollapsed ? '展开附件抽屉' : '收起附件抽屉'}
            title={drawerCollapsed ? '展开附件' : '收起附件'}
            onClick={() => setDrawerCollapsed((v) => !v)}
          >
            <span className="dimo-draw-drawer-handle-bar" aria-hidden="true" />
            {drawerCollapsed ? (
              <span className="dimo-draw-drawer-collapsed-meta dimo-draw-tnum">
                附件 · {pendingAttachments.length}
              </span>
            ) : null}
          </button>

          {!drawerCollapsed ? (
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
                      <XIcon size={11} />
                    </button>
                  </div>
                );
              })}
            </div>
          ) : null}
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

        {/* Inline-Token ContentEditable Input (Supports cursor-exact $Skill Token insertion) */}
        <div
          ref={editorRef}
          className="dimo-draw-editor"
          role="textbox"
          aria-multiline="true"
          aria-label="输入画面描述"
          contentEditable
          suppressContentEditableWarning
          data-empty={text.length === 0 ? 'true' : 'false'}
          data-placeholder="输入画面描述，输入 $ 或点下方「技能」在光标处插入技能 Token…"
          onInput={() => {
            captureCaretRange();
            emitEditorText();
            detectDollarTrigger();
          }}
          onKeyDown={handleEditorKeyDown}
          onKeyUp={() => {
            captureCaretRange();
            detectDollarTrigger();
          }}
          onMouseUp={captureCaretRange}
          onFocus={captureCaretRange}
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
            <div className="dimo-draw-tool-anchor">
              {openPopover === 'params' ? (
                <div className="dimo-draw-param-menu" role="menu" aria-label="绘画配置">
                  <div className="dimo-draw-param-menu-title">绘画配置</div>

                  {/* 1. Model Row */}
                  <div className="dimo-draw-param-menu-item-wrap">
                    <button
                      type="button"
                      role="menuitem"
                      className={`dimo-draw-param-menu-row ${activeParamSection === 'model' ? 'active' : ''}`}
                      onClick={() => setActiveParamSection((s) => (s === 'model' ? null : 'model'))}
                    >
                      <span>模型</span>
                      <span className="dimo-draw-param-menu-val">
                        <span>{activeModel?.label ?? '未配置'}</span>
                        <ChevronRightIcon size={12} />
                      </span>
                    </button>
                    {activeParamSection === 'model' ? (
                      <div className="dimo-draw-param-submenu" role="menu" aria-label="选择生图模型">
                        {enabledGroups.length > 0 ? (
                          enabledGroups.map(({ profile, models }) => (
                            <div key={profile.id}>
                              <div className="dimo-draw-submenu-group-label">{profile.name}</div>
                              {models.map((m) => {
                                const selected = activeProfile?.id === profile.id && activeModel?.id === m.id;
                                return (
                                  <button
                                    key={`${profile.id}::${m.id}`}
                                    type="button"
                                    role="menuitemradio"
                                    aria-checked={selected}
                                    className={`dimo-draw-submenu-option ${selected ? 'active' : ''}`}
                                    onClick={() => {
                                      handleModelSelect(`${profile.id}::${m.id}`);
                                      setActiveParamSection(null);
                                    }}
                                  >
                                    <span>{m.label}</span>
                                    {selected ? <CheckIcon size={12} /> : null}
                                  </button>
                                );
                              })}
                            </div>
                          ))
                        ) : (
                          <div className="dimo-draw-cta-box">
                            <span>尚未配置可用的生图模型服务商。</span>
                            <button
                              type="button"
                              className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm"
                              onClick={() => {
                                setOpenPopover(null);
                                setActiveParamSection(null);
                                onOpenSettings();
                              }}
                            >
                              <SettingsIcon size={13} />
                              前往配置模型 API
                            </button>
                          </div>
                        )}
                      </div>
                    ) : null}
                  </div>

                  {/* 2. Aspect Ratio Row */}
                  <div className="dimo-draw-param-menu-item-wrap">
                    <button
                      type="button"
                      role="menuitem"
                      className={`dimo-draw-param-menu-row ${activeParamSection === 'ratio' ? 'active' : ''}`}
                      onClick={() => setActiveParamSection((s) => (s === 'ratio' ? null : 'ratio'))}
                    >
                      <span>画幅比例</span>
                      <span className="dimo-draw-param-menu-val dimo-draw-tnum">
                        <span>{params.ratio}</span>
                        <ChevronRightIcon size={12} />
                      </span>
                    </button>
                    {activeParamSection === 'ratio' ? (
                      <div className="dimo-draw-param-submenu" role="menu" aria-label="选择画幅比例">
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
                                onClick={() => {
                                  onParamsChange({ ratio: r });
                                  setActiveParamSection(null);
                                }}
                              >
                                {r}
                              </button>
                            );
                          })}
                        </div>
                      </div>
                    ) : null}
                  </div>

                  {/* 3. Resolution Row */}
                  <div className="dimo-draw-param-menu-item-wrap">
                    <button
                      type="button"
                      role="menuitem"
                      className={`dimo-draw-param-menu-row ${activeParamSection === 'resolution' ? 'active' : ''}`}
                      onClick={() => setActiveParamSection((s) => (s === 'resolution' ? null : 'resolution'))}
                    >
                      <span>输出分辨率</span>
                      <span className="dimo-draw-param-menu-val dimo-draw-tnum">
                        <span>{params.resolution}</span>
                        <ChevronRightIcon size={12} />
                      </span>
                    </button>
                    {activeParamSection === 'resolution' ? (
                      <div className="dimo-draw-param-submenu" role="menu" aria-label="选择输出分辨率">
                        {RESOLUTION_OPTIONS.map((res) => {
                          const supported = !capabilities || capabilities.supportedResolutions.includes(res);
                          const selected = params.resolution === res;
                          return (
                            <button
                              key={res}
                              type="button"
                              disabled={!supported}
                              title={supported ? `分辨率 ${res}` : `当前模型不支持 ${res}`}
                              className={`dimo-draw-submenu-option dimo-draw-tnum ${selected ? 'active' : ''}`}
                              onClick={() => {
                                onParamsChange({ resolution: res });
                                setActiveParamSection(null);
                              }}
                            >
                              <span>{res}</span>
                              {selected ? <CheckIcon size={12} /> : null}
                            </button>
                          );
                        })}
                      </div>
                    ) : null}
                  </div>

                  {/* 4. Count Row */}
                  <div className="dimo-draw-param-menu-item-wrap">
                    <button
                      type="button"
                      role="menuitem"
                      className={`dimo-draw-param-menu-row ${activeParamSection === 'count' ? 'active' : ''}`}
                      onClick={() => setActiveParamSection((s) => (s === 'count' ? null : 'count'))}
                    >
                      <span>生成张数</span>
                      <span className="dimo-draw-param-menu-val dimo-draw-tnum">
                        <span>{params.count} 张</span>
                        <ChevronRightIcon size={12} />
                      </span>
                    </button>
                    {activeParamSection === 'count' ? (
                      <div className="dimo-draw-param-submenu" role="menu" aria-label="选择生成张数">
                        {COUNT_OPTIONS.map((c) => {
                          const exceeds = capabilities ? c > capabilities.maxBatchCount : false;
                          const selected = params.count === c;
                          return (
                            <button
                              key={c}
                              type="button"
                              className={`dimo-draw-submenu-option dimo-draw-tnum ${selected ? 'active' : ''}`}
                              onClick={() => {
                                onParamsChange({ count: c });
                                setActiveParamSection(null);
                              }}
                            >
                              <span>
                                {c} 张{exceeds ? `（自动拆批）` : ''}
                              </span>
                              {selected ? <CheckIcon size={12} /> : null}
                            </button>
                          );
                        })}
                      </div>
                    ) : null}
                  </div>

                  {/* 5. Transparent Background Row */}
                  <div className="dimo-draw-param-menu-item-wrap">
                    <button
                      type="button"
                      role="menuitem"
                      className={`dimo-draw-param-menu-row ${activeParamSection === 'transparent' ? 'active' : ''} ${!transparentSupported ? 'disabled' : ''}`}
                      onClick={() => setActiveParamSection((s) => (s === 'transparent' ? null : 'transparent'))}
                    >
                      <span>透明背景</span>
                      <span className="dimo-draw-param-menu-val">
                        <span>{!transparentSupported ? '不支持' : params.transparentBg ? '开启' : '关闭'}</span>
                        <ChevronRightIcon size={12} />
                      </span>
                    </button>
                    {activeParamSection === 'transparent' ? (
                      <div className="dimo-draw-param-submenu" role="menu" aria-label="透明背景配置">
                        <div className={`dimo-draw-param-inline ${!transparentSupported ? 'disabled' : ''}`}>
                          <span>PNG Alpha 透明通道</span>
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
                        {!transparentSupported ? (
                          <div className="dimo-draw-cap-note">当前模型不支持原生透明背景。</div>
                        ) : null}
                      </div>
                    ) : null}
                  </div>

                  {/* 6. Seed Row */}
                  <div className="dimo-draw-param-menu-item-wrap">
                    <button
                      type="button"
                      role="menuitem"
                      className={`dimo-draw-param-menu-row ${activeParamSection === 'seed' ? 'active' : ''} ${!seedSupported ? 'disabled' : ''}`}
                      onClick={() => setActiveParamSection((s) => (s === 'seed' ? null : 'seed'))}
                    >
                      <span>随机种子</span>
                      <span className="dimo-draw-param-menu-val dimo-draw-tnum">
                        <span>
                          {!seedSupported ? '不支持' : lockSeedOn && params.seed != null ? `#${params.seed}` : '随机'}
                        </span>
                        <ChevronRightIcon size={12} />
                      </span>
                    </button>
                    {activeParamSection === 'seed' ? (
                      <div className="dimo-draw-param-submenu" role="menu" aria-label="随机种子配置">
                        <div className={`dimo-draw-param-inline ${!seedSupported ? 'disabled' : ''}`}>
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
                        {!seedSupported ? (
                          <div className="dimo-draw-cap-note">当前模型不支持固定随机种子。</div>
                        ) : null}
                      </div>
                    ) : null}
                  </div>

                  {/* 7. Edit Strength Row */}
                  <div className="dimo-draw-param-menu-item-wrap">
                    <button
                      type="button"
                      role="menuitem"
                      className={`dimo-draw-param-menu-row ${activeParamSection === 'editStrength' ? 'active' : ''} ${!editSupported ? 'disabled' : ''}`}
                      onClick={() => setActiveParamSection((s) => (s === 'editStrength' ? null : 'editStrength'))}
                    >
                      <span>重绘强度</span>
                      <span className="dimo-draw-param-menu-val dimo-draw-tnum">
                        <span>{!editSupported ? '不支持' : `${Math.round((params.editStrength ?? 0.7) * 100)}%`}</span>
                        <ChevronRightIcon size={12} />
                      </span>
                    </button>
                    {activeParamSection === 'editStrength' ? (
                      <div className="dimo-draw-param-submenu" role="menu" aria-label="改图重绘强度">
                        <div className="dimo-draw-param-label">
                          <span>Edit Strength</span>
                          <span className="dimo-draw-tnum">{Math.round((params.editStrength ?? 0.7) * 100)}%</span>
                        </div>
                        <TahoeSlider
                          min={0.1}
                          max={1}
                          step={0.05}
                          disabled={!editSupported}
                          value={params.editStrength ?? 0.7}
                          onChange={(val) => onParamsChange({ editStrength: val })}
                          ariaLabel="改图重绘强度"
                        />
                        {!editSupported ? (
                          <div className="dimo-draw-cap-note">当前模型不支持图生图或局部重绘。</div>
                        ) : null}
                      </div>
                    ) : null}
                  </div>

                  {refUnsupported ? (
                    <div className="dimo-draw-cap-note" style={{ margin: '4px 4px 2px' }}>
                      当前模型不支持垫图参考，建议切换支持图生图的模型。
                    </div>
                  ) : null}
                </div>
              ) : null}
              <button
                type="button"
                className={`dimo-draw-tool-trigger ${openPopover === 'params' ? 'active' : ''}`}
                onClick={() => togglePopover('params')}
                title="绘画配置：模型、画幅、分辨率、种子等参数"
              >
                <SlidersIcon size={13} />
                <span className="dimo-draw-tnum">
                  {params.ratio} · {params.resolution}
                </span>
              </button>
            </div>
            <button
              type="button"
              className={`dimo-draw-tool-trigger ${openPopover === 'skills' ? 'active' : ''}`}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => togglePopover('skills')}
              title="选择私域绘图技能并插入到光标位置（也可直接输入 $）"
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
            生成
            <SendIcon size={13} />
          </button>
        </div>
      </div>
    </div>
  );
}
