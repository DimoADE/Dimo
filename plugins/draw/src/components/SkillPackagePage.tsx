import React, { useCallback, useEffect, useState } from 'react';
import type { DrawingSkill } from '../types';
import { PlusIcon, SparklesIcon, TrashIcon, XIcon } from './Icons';

export interface SkillPackageFileEntry {
  path: string;
  size: number;
  isBinary: boolean;
  updatedAt: string;
}

export interface SkillPackagePageProps {
  skill: DrawingSkill;
  invoke: <T = unknown>(handler: string, input?: Record<string, unknown>) => Promise<T>;
  onBack: () => void;
  onInsertSkillToSession: (skill: DrawingSkill) => void;
  onSkillUpdated: (skill: DrawingSkill) => void;
  onNotify?: (message: string, kind?: 'info' | 'error') => void;
}

function formatFileSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 1024) return `${Math.max(0, Math.round(bytes || 0))} B`;
  return `${(bytes / 1024).toFixed(1)} KB`;
}

export function SkillPackagePage({
  skill,
  invoke,
  onBack,
  onInsertSkillToSession,
  onSkillUpdated,
  onNotify,
}: SkillPackagePageProps) {
  const [currentSkill, setCurrentSkill] = useState<DrawingSkill>(skill);
  const [rootPath, setRootPath] = useState(`plugin-private://dimo.draw/skills/${skill.id}/`);
  const [files, setFiles] = useState<SkillPackageFileEntry[]>([]);
  const [selectedPath, setSelectedPath] = useState<string>('SKILL.md');
  const [fileContent, setFileContent] = useState<string>('');
  const [savedContent, setSavedContent] = useState<string>('');
  const [fileIsBinary, setFileIsBinary] = useState(false);
  const [fileDataUrl, setFileDataUrl] = useState<string | null>(null);
  const [loadingList, setLoadingList] = useState(true);
  const [loadingFile, setLoadingFile] = useState(false);
  const [saving, setSaving] = useState(false);

  const [creatingFile, setCreatingFile] = useState(false);
  const [newFilePath, setNewFilePath] = useState('');
  const [confirmDeletePath, setConfirmDeletePath] = useState<string | null>(null);

  const isDirty = !fileIsBinary && fileContent !== savedContent;

  const openFile = useCallback(
    async (relPath: string) => {
      setLoadingFile(true);
      setSelectedPath(relPath);
      setConfirmDeletePath(null);
      try {
        const res = await invoke<{
          path: string;
          content?: string;
          isBinary?: boolean;
          dataUrl?: string;
        }>('draw.skills.package.readFile', { id: skill.id, path: relPath });
        const binary = Boolean(res?.isBinary);
        setFileIsBinary(binary);
        setFileDataUrl(res?.dataUrl ?? null);
        const text = binary ? '' : String(res?.content ?? '');
        setFileContent(text);
        setSavedContent(text);
      } catch (err) {
        onNotify?.(
          `读取文件失败：${err instanceof Error ? err.message : String(err)}`,
          'error',
        );
      } finally {
        setLoadingFile(false);
      }
    },
    [invoke, onNotify, skill.id],
  );

  const loadPackage = useCallback(async () => {
    setLoadingList(true);
    try {
      const res = await invoke<{
        skill?: DrawingSkill;
        rootPath?: string;
        files?: SkillPackageFileEntry[];
      }>('draw.skills.package.list', { id: skill.id });
      if (res?.skill) setCurrentSkill(res.skill);
      if (res?.rootPath) setRootPath(res.rootPath);
      const list = Array.isArray(res?.files) ? res.files : [];
      setFiles(list);
      const initial = list.find((f) => f.path === 'SKILL.md')?.path ?? list[0]?.path;
      if (initial) {
        await openFile(initial);
      }
    } catch (err) {
      onNotify?.(
        `加载技能内容包失败：${err instanceof Error ? err.message : String(err)}`,
        'error',
      );
    } finally {
      setLoadingList(false);
    }
  }, [invoke, onNotify, openFile, skill.id]);

  useEffect(() => {
    void loadPackage();
  }, [loadPackage]);

  const handleSaveFile = useCallback(async () => {
    if (!selectedPath || fileIsBinary || saving) return;
    setSaving(true);
    try {
      const res = await invoke<{
        ok?: boolean;
        skill?: DrawingSkill;
        files?: SkillPackageFileEntry[];
      }>('draw.skills.package.writeFile', {
        id: skill.id,
        path: selectedPath,
        content: fileContent,
      });
      setSavedContent(fileContent);
      if (Array.isArray(res?.files)) setFiles(res.files);
      if (res?.skill) {
        setCurrentSkill(res.skill);
        onSkillUpdated(res.skill);
      }
      onNotify?.(`已保存 ${selectedPath}`);
    } catch (err) {
      onNotify?.(
        `保存文件失败：${err instanceof Error ? err.message : String(err)}`,
        'error',
      );
    } finally {
      setSaving(false);
    }
  }, [fileContent, fileIsBinary, invoke, onNotify, onSkillUpdated, saving, selectedPath, skill.id]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
        e.preventDefault();
        void handleSaveFile();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [handleSaveFile]);

  const handleCreateFile = async () => {
    const clean = newFilePath.trim().replace(/\\/g, '/').replace(/^\/+/, '');
    if (!clean) return;
    setSaving(true);
    try {
      const starter = clean.endsWith('.json')
        ? '{\n  \n}\n'
        : `# ${clean.split('/').pop()?.replace(/\.[^.]+$/, '') || '新规则'}\n\n`;
      const res = await invoke<{
        files?: SkillPackageFileEntry[];
      }>('draw.skills.package.writeFile', {
        id: skill.id,
        path: clean,
        content: starter,
      });
      if (Array.isArray(res?.files)) setFiles(res.files);
      setCreatingFile(false);
      setNewFilePath('');
      await openFile(clean);
      onNotify?.(`已创建文件 ${clean}`);
    } catch (err) {
      onNotify?.(
        `创建文件失败：${err instanceof Error ? err.message : String(err)}`,
        'error',
      );
    } finally {
      setSaving(false);
    }
  };

  const handleDeleteFile = async (relPath: string) => {
    if (relPath === 'SKILL.md') return;
    try {
      const res = await invoke<{ files?: SkillPackageFileEntry[] }>(
        'draw.skills.package.deleteFile',
        { id: skill.id, path: relPath },
      );
      const nextFiles = Array.isArray(res?.files) ? res.files : files.filter((f) => f.path !== relPath);
      setFiles(nextFiles);
      setConfirmDeletePath(null);
      if (selectedPath === relPath) {
        const fallback = nextFiles.find((f) => f.path === 'SKILL.md')?.path ?? nextFiles[0]?.path;
        if (fallback) await openFile(fallback);
      }
      onNotify?.(`已删除 ${relPath}`);
    } catch (err) {
      onNotify?.(
        `删除文件失败：${err instanceof Error ? err.message : String(err)}`,
        'error',
      );
    }
  };

  return (
    <div className="dimo-draw-skill-pkg-page">
      {/* Header */}
      <div className="dimo-draw-skill-pkg-header">
        <div className="dimo-draw-skill-pkg-head-left">
          <button
            type="button"
            className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
            onClick={onBack}
          >
            ← 返回技能库
          </button>
          <span className="dimo-draw-skill-token">
            <SparklesIcon size={11} />
            <span>${currentSkill.name}</span>
          </span>
          <span className="dimo-draw-badge">{currentSkill.category}</span>
          <span className="dimo-draw-mono dimo-draw-skill-pkg-root" title={rootPath}>
            {rootPath}
          </span>
        </div>

        <div className="dimo-draw-toolbar-group">
          <button
            type="button"
            className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
            onClick={() => onInsertSkillToSession(currentSkill)}
          >
            + 插入到当前会话
          </button>
          <button
            type="button"
            disabled={saving || fileIsBinary || !isDirty}
            className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm"
            onClick={() => void handleSaveFile()}
          >
            {saving ? '保存中…' : isDirty ? '保存修改' : '已保存'}
          </button>
        </div>
      </div>

      {/* Split Workspace: Package File Tree + Full-Height Editor */}
      <div className="dimo-draw-skill-pkg-body">
        <aside className="dimo-draw-skill-pkg-tree" aria-label="技能内容包文件列表">
          <div className="dimo-draw-skill-pkg-tree-head">
            <span className="dimo-draw-tnum">内容包文件 ({files.length})</span>
            <button
              type="button"
              className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs"
              onClick={() => setCreatingFile((v) => !v)}
              title="新建文件"
            >
              <PlusIcon size={12} />
              新建
            </button>
          </div>

          {creatingFile ? (
            <div className="dimo-draw-skill-pkg-newfile">
              <input
                type="text"
                autoFocus
                className="dimo-draw-input dimo-draw-mono"
                placeholder="references/palette.md"
                value={newFilePath}
                onChange={(e) => setNewFilePath(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') void handleCreateFile();
                  if (e.key === 'Escape') {
                    setCreatingFile(false);
                    setNewFilePath('');
                  }
                }}
              />
              <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 4 }}>
                <button
                  type="button"
                  className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs"
                  onClick={() => {
                    setCreatingFile(false);
                    setNewFilePath('');
                  }}
                >
                  <XIcon size={11} />
                </button>
                <button
                  type="button"
                  disabled={!newFilePath.trim() || saving}
                  className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-xs"
                  onClick={() => void handleCreateFile()}
                >
                  创建
                </button>
              </div>
            </div>
          ) : null}

          {loadingList ? (
            <div className="dimo-draw-skill-pkg-empty">正在读取技能包…</div>
          ) : (
            <div className="dimo-draw-skill-pkg-file-list">
              {files.map((entry) => {
                const active = entry.path === selectedPath;
                const isPrimary = entry.path === 'SKILL.md';
                const confirming = confirmDeletePath === entry.path;
                return (
                  <div
                    key={entry.path}
                    className={`dimo-draw-skill-pkg-file-row ${active ? 'active' : ''}`}
                    onClick={() => {
                      if (entry.path !== selectedPath) void openFile(entry.path);
                    }}
                  >
                    <div className="dimo-draw-skill-pkg-file-meta">
                      <span className="dimo-draw-mono dimo-draw-skill-pkg-file-path" title={entry.path}>
                        {entry.path}
                      </span>
                      <span className="dimo-draw-skill-pkg-file-size dimo-draw-tnum">
                        {formatFileSize(entry.size)}
                      </span>
                    </div>
                    {!isPrimary ? (
                      <div
                        className="dimo-draw-skill-pkg-file-actions"
                        onClick={(e) => e.stopPropagation()}
                      >
                        {confirming ? (
                          <button
                            type="button"
                            className="dimo-draw-btn dimo-draw-btn-danger dimo-draw-btn-xs"
                            onClick={() => void handleDeleteFile(entry.path)}
                          >
                            确认
                          </button>
                        ) : (
                          <button
                            type="button"
                            className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs"
                            aria-label={`删除 ${entry.path}`}
                            onClick={() => setConfirmDeletePath(entry.path)}
                          >
                            <TrashIcon size={11} />
                          </button>
                        )}
                      </div>
                    ) : null}
                  </div>
                );
              })}
            </div>
          )}
        </aside>

        <section className="dimo-draw-skill-pkg-editor-pane">
          <div className="dimo-draw-skill-pkg-editor-bar">
            <span className="dimo-draw-mono" style={{ fontSize: 12, fontWeight: 500 }}>
              {selectedPath}
            </span>
            {isDirty ? (
              <span className="dimo-draw-badge dimo-draw-badge-warn">未保存 · Ctrl+S</span>
            ) : null}
          </div>

          {loadingFile ? (
            <div className="dimo-draw-skill-pkg-empty">正在加载文件内容…</div>
          ) : fileIsBinary ? (
            <div className="dimo-draw-skill-pkg-binary">
              {fileDataUrl ? (
                <img src={fileDataUrl} alt={selectedPath} />
              ) : (
                <span>二进制文件暂不支持文本编辑</span>
              )}
            </div>
          ) : (
            <textarea
              className="dimo-draw-skill-pkg-textarea dimo-draw-mono"
              value={fileContent}
              spellCheck={false}
              aria-label={`编辑 ${selectedPath}`}
              onChange={(e) => setFileContent(e.target.value)}
            />
          )}
        </section>
      </div>
    </div>
  );
}
