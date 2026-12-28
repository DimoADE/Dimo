import React, { useCallback, useEffect, useMemo, useState } from 'react';
import { DEFAULT_DRAW_CONFIG, normalizeDrawConfig } from '../../shared/contracts.mjs';
import {
  PROVIDER_PRESETS,
  STANDARD_RATIOS,
  createProfileFromPreset,
  getPresetByProtocol,
  validateProviderProfiles,
} from '../../worker/providers/catalog.mjs';
import type {
  ConfiguredImageModel,
  DrawPluginConfig,
  ImageProviderProfile,
  ImageProviderProtocol,
  ModelCapabilities,
} from '../types';

export type DrawSettingsConfig = DrawPluginConfig;

export interface ProfileSecretStatus {
  configured: boolean;
  source?: 'local' | 'secret' | 'env' | 'none';
  secretRef?: string;
}

export interface SettingsPageProps {
  invoke: <T = unknown>(handler: string, input?: Record<string, unknown>) => Promise<T>;
  onSaved?: (config: DrawSettingsConfig) => void;
  onBack?: () => void;
}

interface ValidationIssue {
  field: string;
  severity: 'error' | 'warning';
  message: string;
}

interface ConnectivityState {
  status: 'idle' | 'testing' | 'ok' | 'error';
  latencyMs?: number;
  message?: string;
}

interface CustomModelDraft {
  id: string;
  label: string;
  textToImage: boolean;
  imageEdit: boolean;
  maskInpaint: boolean;
  upscale: boolean;
  transparentBg: boolean;
  vectorSvg: boolean;
}

const EMPTY_CUSTOM_MODEL: CustomModelDraft = {
  id: '',
  label: '',
  textToImage: true,
  imageEdit: false,
  maskInpaint: false,
  upscale: false,
  transparentBg: false,
  vectorSvg: false,
};

const CAP_LABELS: ReadonlyArray<readonly [keyof Omit<CustomModelDraft, 'id' | 'label'>, string]> = [
  ['textToImage', '文生图'],
  ['imageEdit', '指令改图'],
  ['maskInpaint', '蒙版重绘'],
  ['upscale', '4K放大'],
  ['transparentBg', '透明底'],
  ['vectorSvg', '矢量SVG'],
];

const S = {
  page: {
    flex: 1,
    overflowY: 'auto',
    padding: '20px 24px 36px',
    background: 'var(--draw-surface-page, var(--surface-page, var(--background)))',
    color: 'var(--draw-text-strong, var(--text-strong, var(--foreground)))',
  } as React.CSSProperties,
  group: {
    background: 'var(--draw-surface-card, var(--card))',
    border: '1px solid var(--draw-border-subtle, var(--border))',
    borderRadius: '12px',
    overflow: 'hidden',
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
  mono: { fontFamily: 'var(--draw-font-mono, ui-monospace, monospace)' } as React.CSSProperties,
  label: {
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
    height: '28px',
    padding: '0 10px',
    borderRadius: '8px',
    border: '1px solid var(--draw-border-subtle, var(--border))',
    background: 'var(--draw-surface-raised, var(--card))',
    color: 'var(--draw-text-strong, var(--foreground))',
    fontSize: '11px',
    fontWeight: 500,
    cursor: 'pointer',
  } as React.CSSProperties,
  btnGhost: {
    height: '28px',
    padding: '0 8px',
    borderRadius: '8px',
    border: 'none',
    background: 'transparent',
    color: 'var(--draw-text-muted, var(--muted-foreground))',
    fontSize: '11px',
    cursor: 'pointer',
  } as React.CSSProperties,
  pill: {
    height: '19px',
    padding: '0 7px',
    borderRadius: '6px',
    fontSize: '10px',
    background: 'var(--draw-surface-control, rgba(128,128,128,0.1))',
    color: 'var(--draw-text-muted, var(--muted-foreground))',
    display: 'inline-flex',
    alignItems: 'center',
  } as React.CSSProperties,
};

const makeModelValue = (pid: string, mid: string) => (pid && mid ? `${pid}::${mid}` : '');
const parseModelValue = (raw: string) => {
  const sep = raw.indexOf('::');
  return sep <= 0 ? { profileId: '', modelId: '' } : { profileId: raw.slice(0, sep), modelId: raw.slice(sep + 2) };
};
const isLocalProtocol = (protocol: string) => Boolean(getPresetByProtocol(protocol)?.isLocal);

function normalizeSecretStatus(raw: unknown): Record<string, ProfileSecretStatus> {
  if (!raw || typeof raw !== 'object') return {};
  const out: Record<string, ProfileSecretStatus> = {};
  for (const [k, v] of Object.entries(raw as Record<string, unknown>)) {
    if (typeof v === 'boolean') out[k] = { configured: v, source: v ? 'secret' : 'none' };
    else if (v && typeof v === 'object') {
      const obj = v as Partial<ProfileSecretStatus>;
      out[k] = { configured: Boolean(obj.configured), source: obj.source, secretRef: obj.secretRef };
    }
  }
  return out;
}

function collectAllConfigIssues(config: DrawSettingsConfig, extra: ValidationIssue[] = []): ValidationIssue[] {
  const issues: ValidationIssue[] = [...extra];
  if (!Number.isInteger(config.maxConcurrency) || config.maxConcurrency < 1 || config.maxConcurrency > 8) {
    issues.push({ field: 'maxConcurrency', severity: 'error', message: `全局最大并发数必须在 1..8 之间（当前：${String(config.maxConcurrency)}）。` });
  }
  if (!Number.isFinite(config.requestTimeoutSec) || config.requestTimeoutSec < 15 || config.requestTimeoutSec > 600) {
    issues.push({ field: 'requestTimeoutSec', severity: 'error', message: `请求超时时间必须在 15..600 秒之间（当前：${String(config.requestTimeoutSec)}）。` });
  }
  if (!config.defaultExportDir.trim()) {
    issues.push({ field: 'defaultExportDir', severity: 'warning', message: '未设置默认工作区导出目录，将回退到 assets/images。' });
  }
  const check = validateProviderProfiles(config.providerProfiles);
  for (const issue of check.issues) {
    issues.push({
      field: issue.profileId ? `${issue.profileId}.${issue.field}` : issue.field,
      severity: issue.severity === 'warning' ? 'warning' : 'error',
      message: issue.message,
    });
  }
  return issues;
}

export function SettingsPage({ invoke, onSaved, onBack }: SettingsPageProps) {
  const [config, setConfig] = useState<DrawSettingsConfig>(
    () => normalizeDrawConfig(DEFAULT_DRAW_CONFIG) as DrawSettingsConfig
  );
  const [secretStatus, setSecretStatus] = useState<Record<string, ProfileSecretStatus>>({});
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [notice, setNotice] = useState<{ kind: 'ok' | 'error'; text: string } | null>(null);
  const [presetPickerOpen, setPresetPickerOpen] = useState(false);
  const [editingProfileId, setEditingProfileId] = useState<string | null>(null);
  const [draftProfile, setDraftProfile] = useState<ImageProviderProfile | null>(null);
  const [draftApiKey, setDraftApiKey] = useState('');
  const [draftHeadersText, setDraftHeadersText] = useState('');
  const [draftComfyText, setDraftComfyText] = useState('');
  const [draftJsonIssues, setDraftJsonIssues] = useState<ValidationIssue[]>([]);
  const [customModel, setCustomModel] = useState<CustomModelDraft>(EMPTY_CUSTOM_MODEL);
  const [connectivity, setConnectivity] = useState<Record<string, ConnectivityState>>({});
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  const loadSettings = useCallback(async () => {
    setLoading(true);
    try {
      const res = (await invoke<Record<string, unknown>>('draw.config.get', {})) ?? {};
      setConfig(normalizeDrawConfig((res.config ?? res) as Record<string, unknown>) as DrawSettingsConfig);
      setSecretStatus(normalizeSecretStatus(res.secretStatus));
    } catch (err) {
      setNotice({ kind: 'error', text: `加载配置失败：${err instanceof Error ? err.message : String(err)}` });
    } finally {
      setLoading(false);
    }
  }, [invoke]);

  useEffect(() => {
    void loadSettings();
  }, [loadSettings]);

  const allIssues = useMemo(() => collectAllConfigIssues(config, draftJsonIssues), [config, draftJsonIssues]);
  const errorCount = useMemo(() => allIssues.filter((i) => i.severity === 'error').length, [allIssues]);

  const modelRouteGroups = useMemo(() => {
    const enabled = config.providerProfiles.filter((p) => p.enabled !== false);
    const groupBy = (pred: (m: ConfiguredImageModel) => boolean) =>
      enabled
        .map((profile) => ({ profile, models: (profile.models ?? []).filter((m) => m.enabled !== false && pred(m)) }))
        .filter((g) => g.models.length > 0);
    return {
      generate: groupBy((m) => m.capabilities?.textToImage !== false),
      edit: groupBy((m) => Boolean(m.capabilities?.maskInpaint || m.capabilities?.imageEdit)),
      upscale: groupBy((m) => Boolean(m.capabilities?.upscale || (m.capabilities?.supportedResolutions ?? []).includes('4K'))),
    };
  }, [config.providerProfiles]);

  const persistConfig = async (
    nextConfig: DrawSettingsConfig,
    secretUpdates?: Record<string, string>,
    deleteSecrets?: string[]
  ) => {
    const issues = collectAllConfigIssues(nextConfig, draftJsonIssues);
    if (issues.some((i) => i.severity === 'error')) {
      setNotice({ kind: 'error', text: `配置存在 ${issues.filter((i) => i.severity === 'error').length} 处错误，请修正后再保存。` });
      return false;
    }
    setSaving(true);
    setNotice(null);
    try {
      const payload: Record<string, unknown> = { config: nextConfig };
      if (secretUpdates && Object.keys(secretUpdates).length > 0) payload.secrets = secretUpdates;
      if (deleteSecrets && deleteSecrets.length > 0) payload.deleteSecrets = deleteSecrets;
      const res = (await invoke<Record<string, unknown>>('draw.config.save', payload)) ?? {};
      if (res.ok === false) {
        setNotice({ kind: 'error', text: '配置校验未通过，请查看上方错误提示。' });
        return false;
      }
      const saved = normalizeDrawConfig((res.config ?? nextConfig) as Record<string, unknown>) as DrawSettingsConfig;
      setConfig(saved);
      if (res.secretStatus) setSecretStatus(normalizeSecretStatus(res.secretStatus));
      setNotice({ kind: 'ok', text: '模型配置已保存并实时同步到画室' });
      onSaved?.(saved);
      return true;
    } catch (err) {
      setNotice({ kind: 'error', text: `保存失败：${err instanceof Error ? err.message : String(err)}` });
      return false;
    } finally {
      setSaving(false);
    }
  };

  const openEditor = (profile: ImageProviderProfile) => {
    setEditingProfileId(profile.id);
    setDraftProfile({ ...profile, models: (profile.models ?? []).map((m) => ({ ...m, capabilities: { ...m.capabilities } })) });
    setDraftApiKey('');
    setDraftHeadersText(profile.extraHeaders && Object.keys(profile.extraHeaders).length > 0 ? JSON.stringify(profile.extraHeaders, null, 2) : '');
    setDraftComfyText(profile.comfyWorkflowTemplate ?? '');
    setDraftJsonIssues([]);
    setCustomModel(EMPTY_CUSTOM_MODEL);
    setPresetPickerOpen(false);
  };

  const handleAddPreset = (protocol: ImageProviderProtocol) => {
    const existing = new Set(config.providerProfiles.map((p) => p.id));
    let id = `${protocol}-main`;
    for (let n = 2; existing.has(id); n += 1) id = `${protocol}-${n}`;
    const created = createProfileFromPreset(protocol, { id }) as ImageProviderProfile;
    const nextConfig: DrawSettingsConfig = {
      ...config,
      providerProfiles: [...config.providerProfiles, created],
      defaultGenerateProfileId: config.defaultGenerateProfileId || created.id,
      defaultGenerateModelId: config.defaultGenerateModelId || created.models[0]?.id || '',
    };
    setConfig(nextConfig);
    setPresetPickerOpen(false);
    openEditor(created);
  };

  const handleApplyProfileEditor = async () => {
    if (!draftProfile) return;
    const jsonIssues: ValidationIssue[] = [];
    let parsedHeaders: Record<string, string> | undefined;

    if (draftHeadersText.trim()) {
      try {
        const raw = JSON.parse(draftHeadersText);
        if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
          jsonIssues.push({ field: `${draftProfile.id}.extraHeaders`, severity: 'error', message: '自定义请求头必须是 JSON 键值对对象。' });
        } else {
          parsedHeaders = {};
          for (const [k, v] of Object.entries(raw)) {
            if (typeof v !== 'string') jsonIssues.push({ field: `${draftProfile.id}.extraHeaders.${k}`, severity: 'error', message: `请求头 "${k}" 的值必须是字符串。` });
            else parsedHeaders[k] = v;
          }
        }
      } catch (err) {
        jsonIssues.push({ field: `${draftProfile.id}.extraHeaders`, severity: 'error', message: `自定义请求头 JSON 格式错误：${err instanceof Error ? err.message : String(err)}` });
      }
    }

    let comfyWorkflow: string | undefined;
    if (draftProfile.protocol === 'comfyui-local' && draftComfyText.trim()) {
      try {
        const parsed = JSON.parse(draftComfyText);
        if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
          jsonIssues.push({ field: `${draftProfile.id}.comfyWorkflowTemplate`, severity: 'error', message: 'ComfyUI Workflow 模板必须是 JSON 对象。' });
        } else comfyWorkflow = draftComfyText.trim();
      } catch (err) {
        jsonIssues.push({ field: `${draftProfile.id}.comfyWorkflowTemplate`, severity: 'error', message: `ComfyUI Workflow JSON 格式错误：${err instanceof Error ? err.message : String(err)}` });
      }
    }

    setDraftJsonIssues(jsonIssues);
    if (jsonIssues.length > 0) return;

    const updated: ImageProviderProfile = {
      ...draftProfile,
      name: draftProfile.name.trim(),
      baseUrl: draftProfile.baseUrl.trim().replace(/\/+$/, ''),
      secretRef: isLocalProtocol(draftProfile.protocol) ? '' : draftProfile.secretRef || `provider:${draftProfile.id}:apiKey`,
      extraHeaders: parsedHeaders,
      ...(draftProfile.protocol === 'comfyui-local' ? { comfyWorkflowTemplate: comfyWorkflow } : {}),
    };
    const nextConfig: DrawSettingsConfig = {
      ...config,
      providerProfiles: config.providerProfiles.map((p) => (p.id === updated.id ? updated : p)),
    };
    const secretUpdates: Record<string, string> = {};
    if (draftApiKey.trim() && updated.secretRef) secretUpdates[updated.secretRef] = draftApiKey.trim();

    setConfig(nextConfig);
    if (await persistConfig(nextConfig, secretUpdates)) {
      setDraftApiKey('');
      setEditingProfileId(null);
      setDraftProfile(null);
    }
  };

  const handleTestConnectivity = async (profileId: string) => {
    setConnectivity((prev) => ({ ...prev, [profileId]: { status: 'testing' } }));
    try {
      const res = (await invoke<{ ok?: boolean; latencyMs?: number; message?: string; error?: string }>('draw.providers.test', { profileId })) ?? {};
      setConnectivity((prev) => ({
        ...prev,
        [profileId]: {
          status: res.ok ? 'ok' : 'error',
          latencyMs: typeof res.latencyMs === 'number' ? Math.round(res.latencyMs) : undefined,
          message: res.message || res.error || (res.ok ? '连通正常' : '连接失败'),
        },
      }));
    } catch (err) {
      setConnectivity((prev) => ({ ...prev, [profileId]: { status: 'error', message: err instanceof Error ? err.message : String(err) } }));
    }
  };

  const handleDeleteProfile = async (profileId: string) => {
    const target = config.providerProfiles.find((p) => p.id === profileId);
    const nextConfig: DrawSettingsConfig = {
      ...config,
      providerProfiles: config.providerProfiles.filter((p) => p.id !== profileId),
      defaultGenerateProfileId: config.defaultGenerateProfileId === profileId ? '' : config.defaultGenerateProfileId,
      defaultGenerateModelId: config.defaultGenerateProfileId === profileId ? '' : config.defaultGenerateModelId,
      defaultEditProfileId: config.defaultEditProfileId === profileId ? '' : config.defaultEditProfileId,
      defaultEditModelId: config.defaultEditProfileId === profileId ? '' : config.defaultEditModelId,
      defaultUpscaleProfileId: config.defaultUpscaleProfileId === profileId ? '' : config.defaultUpscaleProfileId,
      defaultUpscaleModelId: config.defaultUpscaleProfileId === profileId ? '' : config.defaultUpscaleModelId,
    };
    setConfirmDeleteId(null);
    if (editingProfileId === profileId) {
      setEditingProfileId(null);
      setDraftProfile(null);
    }
    setConfig(nextConfig);
    await persistConfig(nextConfig, undefined, target?.secretRef ? [target.secretRef] : undefined);
  };

  const handleAddCustomModel = () => {
    if (!draftProfile || !customModel.id.trim()) return;
    const id = customModel.id.trim();
    const capabilities: ModelCapabilities = {
      textToImage: customModel.textToImage,
      imageEdit: customModel.imageEdit,
      maskInpaint: customModel.maskInpaint,
      upscale: customModel.upscale,
      transparentBg: customModel.transparentBg,
      vectorSvg: customModel.vectorSvg,
      supportsSeed: true,
      maxReferenceImages: customModel.imageEdit || customModel.maskInpaint ? 4 : 0,
      maxBatchCount: 4,
      supportedRatios: [...STANDARD_RATIOS],
      supportedResolutions: customModel.upscale ? ['1K', '2K', '4K'] : ['1K', '2K'],
    };
    setDraftProfile({
      ...draftProfile,
      models: [...draftProfile.models, { id, label: customModel.label.trim() || id, enabled: true, capabilities }],
    });
    setCustomModel(EMPTY_CUSTOM_MODEL);
  };

  const renderModelSelect = (
    value: string,
    groups: Array<{ profile: ImageProviderProfile; models: ConfiguredImageModel[] }>,
    emptyLabel: string,
    onChange: (profileId: string, modelId: string) => void
  ) => (
    <select
      value={value}
      onChange={(e) => {
        const parsed = parseModelValue(e.target.value);
        onChange(parsed.profileId, parsed.modelId);
      }}
      style={{ ...S.input, minWidth: '240px', borderRadius: '10px' }}
    >
      <option value="">{groups.length === 0 ? emptyLabel : '自动选择首个可用模型'}</option>
      {groups.map((g) => (
        <optgroup key={g.profile.id} label={`${g.profile.name} (${g.profile.protocol})`}>
          {g.models.map((m) => (
            <option key={m.id} value={makeModelValue(g.profile.id, m.id)}>
              {m.label} ({m.id})
            </option>
          ))}
        </optgroup>
      ))}
    </select>
  );

  return (
    <div className="dimo-draw-root settings-surface dimo-draw-page-scroll" style={S.page}>
      <div style={{ maxWidth: '920px', margin: '0 auto', display: 'flex', flexDirection: 'column', gap: '18px' }}>
        {/* Header */}
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: '12px', flexWrap: 'wrap' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: '10px' }}>
            {onBack ? (
              <button type="button" onClick={onBack} style={S.btnSecondary}>← 返回画室</button>
            ) : null}
            <div>
              <div style={{ fontSize: '16px', fontWeight: 600, letterSpacing: '-0.01em' }}>AI 绘图与模型 API</div>
              <div style={{ fontSize: '12px', color: 'var(--draw-text-muted, var(--muted-foreground))', marginTop: '2px' }}>
                管理 15 种主流云端与本地生图服务商；API Key 加密存放在系统密钥链，不落盘明文
              </div>
            </div>
          </div>
          <button
            type="button"
            disabled={saving || loading || errorCount > 0}
            onClick={() => void persistConfig(config)}
            style={{ ...S.btnPrimary, height: '32px', opacity: saving || errorCount > 0 ? 0.55 : 1 }}
          >
            {saving ? '保存中…' : '保存全部设置'}
          </button>
        </div>

        {notice ? (
          <div
            role="status"
            style={{
              padding: '9px 13px',
              borderRadius: '10px',
              fontSize: '12px',
              background: notice.kind === 'ok' ? 'var(--draw-status-success-bg, rgba(134,179,0,0.13))' : 'rgba(245,24,24,0.1)',
              color: notice.kind === 'ok' ? 'var(--draw-status-success-text, #445c00)' : 'var(--draw-status-danger, #dc2626)',
            }}
          >
            {notice.text}
          </div>
        ) : null}

        {/* Exhaustive Non-Fail-Fast Validation Banner */}
        {allIssues.length > 0 ? (
          <div
            role="alert"
            style={{
              padding: '12px 14px',
              borderRadius: '12px',
              border: errorCount > 0 ? '1px solid rgba(245,24,24,0.35)' : '1px solid rgba(242,174,73,0.45)',
              background: errorCount > 0 ? 'rgba(245,24,24,0.06)' : 'rgba(242,174,73,0.08)',
              display: 'flex',
              flexDirection: 'column',
              gap: '6px',
            }}
          >
            <div style={{ fontSize: '12px', fontWeight: 600, fontVariantNumeric: 'tabular-nums' }}>
              配置检查发现 {allIssues.length} 项提示（错误 {errorCount} · 提醒 {allIssues.length - errorCount}）
            </div>
            <ul style={{ margin: 0, paddingLeft: '18px', fontSize: '11px', lineHeight: 1.55 }}>
              {allIssues.map((issue, idx) => (
                <li key={`${issue.field}-${idx}`} style={{ color: issue.severity === 'error' ? 'var(--draw-status-danger, #dc2626)' : 'var(--draw-text-muted, var(--muted-foreground))' }}>
                  <code style={{ marginRight: '6px', opacity: 0.8 }}>{issue.field}</code>
                  {issue.message}
                </li>
              ))}
            </ul>
          </div>
        ) : null}

        {/* Section 1: 场景默认路由 */}
        <section style={{ display: 'flex', flexDirection: 'column', gap: '8px' }}>
          <div style={{ fontSize: '13px', fontWeight: 600 }}>场景默认路由与运行参数</div>
          <div className="dimo-draw-inset-group" style={S.group}>
            {[
              {
                title: '默认文生图模型',
                desc: '画室新建对话与 dimo x draw generate 默认使用',
                control: renderModelSelect(
                  makeModelValue(config.defaultGenerateProfileId, config.defaultGenerateModelId),
                  modelRouteGroups.generate,
                  '请先在下方添加服务商',
                  (defaultGenerateProfileId, defaultGenerateModelId) => setConfig((p) => ({ ...p, defaultGenerateProfileId, defaultGenerateModelId }))
                ),
              },
              {
                title: '默认局部标注改图模型',
                desc: '仅筛选支持指令改图或蒙版重绘（Inpaint）的模型',
                control: renderModelSelect(
                  makeModelValue(config.defaultEditProfileId, config.defaultEditModelId),
                  modelRouteGroups.edit,
                  '暂无支持改图/重绘的模型',
                  (defaultEditProfileId, defaultEditModelId) => setConfig((p) => ({ ...p, defaultEditProfileId, defaultEditModelId }))
                ),
              },
              {
                title: '默认 4K 放大模型',
                desc: '画布一键 4K 放大与高清重绘默认使用',
                control: renderModelSelect(
                  makeModelValue(config.defaultUpscaleProfileId, config.defaultUpscaleModelId),
                  modelRouteGroups.upscale,
                  '暂无支持 4K/放大的模型',
                  (defaultUpscaleProfileId, defaultUpscaleModelId) => setConfig((p) => ({ ...p, defaultUpscaleProfileId, defaultUpscaleModelId }))
                ),
              },
              {
                title: '全局最大并发数',
                desc: '批量生图与改图队列的并发上限（1–8）',
                control: (
                  <div style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
                    <input type="range" min={1} max={8} value={config.maxConcurrency} onChange={(e) => setConfig((p) => ({ ...p, maxConcurrency: Number(e.target.value) }))} aria-label="全局最大并发数" />
                    <span style={{ width: '24px', textAlign: 'right', fontSize: '12px', fontWeight: 600, fontVariantNumeric: 'tabular-nums' }}>{config.maxConcurrency}</span>
                  </div>
                ),
              },
              {
                title: '单次请求超时（秒）',
                desc: '异步队列轮询与 4K 大图下载超时阈值（15–600）',
                control: (
                  <input type="number" min={15} max={600} value={config.requestTimeoutSec} onChange={(e) => setConfig((p) => ({ ...p, requestTimeoutSec: Number(e.target.value) }))} style={{ ...S.input, width: '108px', fontVariantNumeric: 'tabular-nums' }} />
                ),
              },
              {
                title: '默认工作区导出目录',
                desc: '产物一键导出至当前项目时的相对目录',
                control: (
                  <input type="text" value={config.defaultExportDir} onChange={(e) => setConfig((p) => ({ ...p, defaultExportDir: e.target.value }))} placeholder="assets/images" style={{ ...S.input, ...S.mono, width: '220px' }} />
                ),
              },
            ].map((row, idx) => (
              <div key={row.title} style={{ padding: '12px 16px', display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: '16px', flexWrap: 'wrap', borderTop: idx > 0 ? '1px solid var(--draw-border-subtle, rgba(128,128,128,0.12))' : 'none' }}>
                <div>
                  <div style={{ fontSize: '13px', fontWeight: 500 }}>{row.title}</div>
                  <div style={{ fontSize: '11px', color: 'var(--draw-text-muted, var(--muted-foreground))', marginTop: '2px' }}>{row.desc}</div>
                </div>
                {row.control}
              </div>
            ))}
          </div>
        </section>

        {/* Section 2: 生图模型服务商（Providers） */}
        <section style={{ display: 'flex', flexDirection: 'column', gap: '10px' }}>
          <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: '12px' }}>
            <div style={{ fontSize: '13px', fontWeight: 600 }}>
              生图模型服务商（Providers）
              <span style={{ marginLeft: '8px', fontSize: '11px', fontWeight: 400, fontVariantNumeric: 'tabular-nums', color: 'var(--draw-text-muted, var(--muted-foreground))' }}>
                已配置 {config.providerProfiles.length} 个 · 预设库 {PROVIDER_PRESETS.length} 种
              </span>
            </div>
            <button type="button" onClick={() => setPresetPickerOpen((v) => !v)} style={S.btnPrimary}>
              {presetPickerOpen ? '收起预设库' : '+ 添加服务商'}
            </button>
          </div>

          {presetPickerOpen ? (
            <div style={{ padding: '14px', borderRadius: '12px', border: '1px solid var(--draw-border-strong, var(--border))', background: 'var(--draw-surface-card, var(--card))', display: 'flex', flexDirection: 'column', gap: '10px' }}>
              <div style={{ fontSize: '12px', fontWeight: 600 }}>选择生图协议预设（全部 {PROVIDER_PRESETS.length} 种主流云端与本地引擎）</div>
              <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, minmax(0, 1fr))', gap: '8px' }}>
                {PROVIDER_PRESETS.map((preset) => (
                  <button
                    key={preset.protocol}
                    type="button"
                    onClick={() => handleAddPreset(preset.protocol as ImageProviderProtocol)}
                    style={{ textAlign: 'left', padding: '10px 11px', borderRadius: '10px', border: '1px solid var(--draw-border-subtle, var(--border))', background: 'var(--draw-surface-raised, var(--card))', color: 'var(--draw-text-strong, var(--foreground))', cursor: 'pointer', display: 'flex', flexDirection: 'column', gap: '4px' }}
                  >
                    <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: '6px' }}>
                      <span style={{ fontSize: '12px', fontWeight: 600 }}>{preset.name}</span>
                      <span style={{ ...S.pill, borderRadius: '9999px', fontSize: '9px' }}>
                        {preset.isLocal ? '本地' : `${preset.models.length} 模型`}
                      </span>
                    </div>
                    <div style={{ fontSize: '11px', color: 'var(--draw-text-muted, var(--muted-foreground))', lineHeight: 1.4 }}>{preset.description}</div>
                  </button>
                ))}
              </div>
            </div>
          ) : null}

          <div className="dimo-draw-inset-group" style={S.group}>
            {config.providerProfiles.length === 0 ? (
              <div style={{ padding: '28px 16px', textAlign: 'center', fontSize: '12px', color: 'var(--draw-text-muted, var(--muted-foreground))' }}>
                尚未配置任何生图服务商。点击右上角「+ 添加服务商」从 15 种主流预设快速创建。
              </div>
            ) : (
              config.providerProfiles.map((profile, idx) => {
                const isLocal = isLocalProtocol(profile.protocol);
                const statusInfo = secretStatus[profile.id] ?? (profile.secretRef ? secretStatus[profile.secretRef] : undefined);
                const hasKey = Boolean(statusInfo?.configured);
                const keyText = isLocal ? '本地免密钥' : statusInfo?.source === 'env' ? '环境变量密钥' : hasKey ? '已配置密钥' : '未配置';
                const enabledCount = (profile.models ?? []).filter((m) => m.enabled !== false).length;
                const conn = connectivity[profile.id];
                const isEditing = editingProfileId === profile.id && draftProfile?.id === profile.id;

                return (
                  <div key={profile.id} style={{ borderTop: idx > 0 ? '1px solid var(--draw-border-subtle, rgba(128,128,128,0.12))' : 'none' }}>
                    <div style={{ padding: '13px 16px', display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: '12px', flexWrap: 'wrap' }}>
                      <div style={{ minWidth: 0, flex: 1 }}>
                        <div style={{ display: 'flex', alignItems: 'center', gap: '7px', flexWrap: 'wrap' }}>
                          <span style={{ fontSize: '13px', fontWeight: 600 }}>{profile.name}</span>
                          <span style={{ ...S.pill, ...S.mono }}>{profile.protocol}</span>
                          <span
                            style={{
                              ...S.pill,
                              borderRadius: '9999px',
                              fontWeight: 500,
                              background: isLocal ? 'var(--draw-status-info-bg, rgba(59,130,246,0.12))' : hasKey ? 'var(--draw-status-success-bg, rgba(134,179,0,0.13))' : 'rgba(242,174,73,0.16)',
                              color: isLocal ? 'var(--draw-status-info-text, #2563eb)' : hasKey ? 'var(--draw-status-success-text, #445c00)' : '#b45309',
                            }}
                          >
                            {keyText}
                          </span>
                          <span style={{ fontSize: '11px', color: 'var(--draw-text-subtle, var(--muted-foreground))', fontVariantNumeric: 'tabular-nums' }}>
                            {enabledCount} 个启用模型
                          </span>
                        </div>
                        <div style={{ ...S.mono, marginTop: '3px', fontSize: '11px', color: 'var(--draw-text-muted, var(--muted-foreground))', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                          {profile.baseUrl}
                        </div>
                        {conn && conn.status !== 'idle' ? (
                          <div style={{ marginTop: '5px', fontSize: '11px', fontVariantNumeric: 'tabular-nums', color: conn.status === 'ok' ? 'var(--draw-status-success-text, #445c00)' : conn.status === 'error' ? 'var(--draw-status-danger, #dc2626)' : 'var(--draw-text-muted, var(--muted-foreground))' }}>
                            {conn.status === 'testing' ? '正在测试连通性…' : `${conn.status === 'ok' ? '✓' : '✕'} ${conn.message || ''}${conn.latencyMs !== undefined ? ` · ${conn.latencyMs} ms` : ''}`}
                          </div>
                        ) : null}
                      </div>

                      <div style={{ display: 'flex', alignItems: 'center', gap: '6px', flexShrink: 0 }}>
                        <label style={{ display: 'inline-flex', alignItems: 'center', gap: '5px', fontSize: '11px', color: 'var(--draw-text-muted, var(--muted-foreground))', cursor: 'pointer', marginRight: '4px' }}>
                          <input
                            type="checkbox"
                            checked={profile.enabled !== false}
                            onChange={() => {
                              const nextCfg = { ...config, providerProfiles: config.providerProfiles.map((p) => (p.id === profile.id ? { ...p, enabled: !p.enabled } : p)) };
                              setConfig(nextCfg);
                              void persistConfig(nextCfg);
                            }}
                          />
                          启用
                        </label>
                        <button type="button" disabled={conn?.status === 'testing'} onClick={() => void handleTestConnectivity(profile.id)} style={S.btnSecondary}>
                          {conn?.status === 'testing' ? '测试中…' : '测试连通性'}
                        </button>
                        <button
                          type="button"
                          onClick={() => (isEditing ? (setEditingProfileId(null), setDraftProfile(null)) : openEditor(profile))}
                          style={isEditing ? { ...S.btnPrimary, height: '28px', padding: '0 10px', fontSize: '11px' } : S.btnSecondary}
                        >
                          {isEditing ? '收起' : '编辑'}
                        </button>
                        {confirmDeleteId === profile.id ? (
                          <>
                            <button type="button" onClick={() => void handleDeleteProfile(profile.id)} style={{ ...S.btnGhost, background: 'rgba(245,24,24,0.14)', color: 'var(--draw-status-danger, #dc2626)', fontWeight: 500 }}>确认删除</button>
                            <button type="button" onClick={() => setConfirmDeleteId(null)} style={S.btnGhost}>取消</button>
                          </>
                        ) : (
                          <button type="button" onClick={() => setConfirmDeleteId(profile.id)} style={S.btnGhost}>删除</button>
                        )}
                      </div>
                    </div>

                    {/* Inline Profile Editor */}
                    {isEditing && draftProfile ? (
                      <div style={{ padding: '14px 16px 16px', background: 'var(--draw-surface-frame, var(--muted))', display: 'flex', flexDirection: 'column', gap: '12px' }}>
                        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1.6fr', gap: '10px' }}>
                          <label style={S.label}>
                            服务商名称
                            <input type="text" value={draftProfile.name} onChange={(e) => setDraftProfile({ ...draftProfile, name: e.target.value })} style={S.input} />
                          </label>
                          <label style={S.label}>
                            Base URL（支持中转网关或本机地址）
                            <input type="url" value={draftProfile.baseUrl} onChange={(e) => setDraftProfile({ ...draftProfile, baseUrl: e.target.value })} style={{ ...S.input, ...S.mono }} />
                          </label>
                        </div>

                        {!isLocal ? (
                          <div style={S.label}>
                            <span>API Key（通过 Worker 加密保存，保存后不再回显明文）</span>
                            <div style={{ display: 'flex', gap: '8px' }}>
                              <input
                                type="password"
                                autoComplete="new-password"
                                value={draftApiKey}
                                onChange={(e) => setDraftApiKey(e.target.value)}
                                placeholder={hasKey ? '已加密保存于密钥库（留空则保持不变）' : '输入新的 API Key / Bearer Token…'}
                                style={{ ...S.input, ...S.mono, flex: 1 }}
                              />
                              {hasKey ? (
                                <button
                                  type="button"
                                  onClick={() => void persistConfig(config, undefined, draftProfile.secretRef ? [draftProfile.secretRef] : undefined)}
                                  style={{ ...S.btnSecondary, height: '32px', color: 'var(--draw-status-danger, #dc2626)' }}
                                >
                                  清除密钥
                                </button>
                              ) : null}
                            </div>
                          </div>
                        ) : null}

                        <label style={S.label}>
                          自定义请求头 JSON（可选）
                          <textarea rows={2} value={draftHeadersText} onChange={(e) => setDraftHeadersText(e.target.value)} placeholder='{"HTTP-Referer": "https://dimo.ai"}' style={{ ...S.input, ...S.mono, height: 'auto', padding: '7px 10px', fontSize: '11px' }} />
                        </label>

                        {draftProfile.protocol === 'comfyui-local' ? (
                          <label style={S.label}>
                            ComfyUI Workflow API 模板 JSON（可选，留空使用内置精简工作流）
                            <textarea rows={4} value={draftComfyText} onChange={(e) => setDraftComfyText(e.target.value)} placeholder='{"3":{"class_type":"KSampler","inputs":{...}}}' style={{ ...S.input, ...S.mono, height: 'auto', padding: '7px 10px', fontSize: '11px' }} />
                          </label>
                        ) : null}

                        {/* Models List */}
                        <div style={{ display: 'flex', flexDirection: 'column', gap: '6px' }}>
                          <div style={{ fontSize: '11px', fontWeight: 600, color: 'var(--draw-text-muted, var(--muted-foreground))' }}>
                            模型列表与能力矩阵（{draftProfile.models.length}）
                          </div>
                          <div style={S.group}>
                            {draftProfile.models.map((m, mIdx) => (
                              <div key={`${m.id}-${mIdx}`} style={{ padding: '8px 11px', display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: '10px', borderTop: mIdx > 0 ? '1px solid var(--draw-border-subtle, rgba(128,128,128,0.12))' : 'none' }}>
                                <label style={{ display: 'flex', alignItems: 'center', gap: '8px', minWidth: 0, cursor: 'pointer' }}>
                                  <input
                                    type="checkbox"
                                    checked={m.enabled !== false}
                                    onChange={() =>
                                      setDraftProfile({
                                        ...draftProfile,
                                        models: draftProfile.models.map((item, i) => (i === mIdx ? { ...item, enabled: item.enabled === false } : item)),
                                      })
                                    }
                                  />
                                  <span style={{ fontSize: '12px', fontWeight: 500 }}>{m.label}</span>
                                  <code style={{ fontSize: '10px', color: 'var(--draw-text-subtle, var(--muted-foreground))' }}>{m.id}</code>
                                </label>
                                <div style={{ display: 'flex', alignItems: 'center', gap: '4px', flexWrap: 'wrap' }}>
                                  {CAP_LABELS.filter(([k]) => Boolean(m.capabilities?.[k])).map(([, tag]) => (
                                    <span key={tag} style={S.pill}>{tag}</span>
                                  ))}
                                  {draftProfile.models.length > 1 ? (
                                    <button
                                      type="button"
                                      onClick={() => setDraftProfile({ ...draftProfile, models: draftProfile.models.filter((_, i) => i !== mIdx) })}
                                      title="移除模型"
                                      style={{ ...S.btnGhost, height: '20px', padding: '0 4px' }}
                                    >
                                      ×
                                    </button>
                                  ) : null}
                                </div>
                              </div>
                            ))}
                          </div>
                        </div>

                        {/* + Add Custom Model ID */}
                        <div style={{ padding: '10px 12px', borderRadius: '10px', border: '1px dashed var(--draw-border-strong, var(--border))', display: 'flex', flexDirection: 'column', gap: '8px' }}>
                          <div style={{ fontSize: '11px', fontWeight: 600 }}>+ 添加自定义模型 ID</div>
                          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr auto', gap: '8px' }}>
                            <input type="text" value={customModel.id} onChange={(e) => setCustomModel((p) => ({ ...p, id: e.target.value }))} placeholder="上游 Model ID（如 flux-2-pro）" style={{ ...S.input, ...S.mono, height: '30px' }} />
                            <input type="text" value={customModel.label} onChange={(e) => setCustomModel((p) => ({ ...p, label: e.target.value }))} placeholder="显示名称（可选）" style={{ ...S.input, height: '30px' }} />
                            <button type="button" disabled={!customModel.id.trim()} onClick={handleAddCustomModel} style={{ ...S.btnSecondary, height: '30px', opacity: customModel.id.trim() ? 1 : 0.5 }}>
                              添加模型
                            </button>
                          </div>
                          <div style={{ display: 'flex', flexWrap: 'wrap', gap: '12px', fontSize: '11px' }}>
                            {CAP_LABELS.map(([key, label]) => (
                              <label key={key} style={{ display: 'inline-flex', alignItems: 'center', gap: '4px', cursor: 'pointer', color: 'var(--draw-text-muted, var(--muted-foreground))' }}>
                                <input type="checkbox" checked={customModel[key]} onChange={(e) => setCustomModel((p) => ({ ...p, [key]: e.target.checked }))} />
                                {label}
                              </label>
                            ))}
                          </div>
                        </div>

                        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: '8px' }}>
                          <button type="button" onClick={() => { setEditingProfileId(null); setDraftProfile(null); setDraftJsonIssues([]); }} style={S.btnSecondary}>取消</button>
                          <button type="button" disabled={saving} onClick={() => void handleApplyProfileEditor()} style={S.btnPrimary}>
                            {saving ? '保存中…' : '保存此服务商'}
                          </button>
                        </div>
                      </div>
                    ) : null}
                  </div>
                );
              })
            )}
          </div>
        </section>
      </div>
    </div>
  );
}
