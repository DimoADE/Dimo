import React, { useCallback, useEffect, useMemo, useState } from 'react';
import { DEFAULT_DRAW_CONFIG, normalizeDrawConfig } from '../../shared/contracts.mjs';
import {
  PROVIDER_PRESETS,
  STANDARD_RATIOS,
  createProfileFromPreset,
  getPresetByProtocol,
  validateProviderProfiles,
} from '../../worker/providers/catalog.mjs';
import { useDrawI18n } from '../i18n';
import type {
  DrawPluginConfig,
  ImageProviderProfile,
  ImageProviderProtocol,
  ModelCapabilities,
} from '../types';
import { GripVerticalIcon, PlusIcon, RefreshIcon, SettingsIcon, SlidersIcon, TrashIcon } from './Icons';
import { TahoeCheckbox, TahoeSlider } from './TahoeControls';

export type DrawSettingsConfig = DrawPluginConfig;

export interface ProfileSecretStatus {
  configured: boolean;
  source?: 'local' | 'secret' | 'env' | 'none';
  secretRef?: string;
}

export interface SettingsPageProps {
  invoke: <T = unknown>(handler: string, input?: Record<string, unknown>) => Promise<T>;
  embedded?: boolean;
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

const CAP_LABELS: ReadonlyArray<readonly [keyof Omit<CustomModelDraft, 'id' | 'label'>, string, string]> = [
  ['textToImage', '文生图', 'Text-to-Image'],
  ['imageEdit', '指令改图', 'Image Edit'],
  ['maskInpaint', '蒙版重绘', 'Inpaint'],
  ['upscale', '4K 放大', '4K Upscale'],
  ['transparentBg', '透明底', 'Alpha PNG'],
  ['vectorSvg', '矢量 SVG', 'SVG'],
];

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
    issues.push({
      field: 'maxConcurrency',
      severity: 'error',
      message: `全局最大并发数必须在 1..8 之间（当前：${String(config.maxConcurrency)}）。`,
    });
  }
  if (!Number.isFinite(config.requestTimeoutSec) || config.requestTimeoutSec < 15 || config.requestTimeoutSec > 600) {
    issues.push({
      field: 'requestTimeoutSec',
      severity: 'error',
      message: `请求超时时间必须在 15..600 秒之间（当前：${String(config.requestTimeoutSec)}）。`,
    });
  }
  if (!config.defaultExportDir.trim()) {
    issues.push({
      field: 'defaultExportDir',
      severity: 'warning',
      message: '未设置默认工作区导出目录，将回退到 assets/images。',
    });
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

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function syncDefaultsFromPriority(config: DrawSettingsConfig): DrawSettingsConfig {
  const enabled = config.providerProfiles.filter((p) => p.enabled !== false);
  const first = enabled[0];
  const firstModel = first?.models.find((m) => m.enabled !== false) ?? first?.models[0];
  return {
    ...config,
    defaultGenerateProfileId: first?.id ?? '',
    defaultGenerateModelId: firstModel?.id ?? '',
  };
}

export function SettingsPage({ invoke, embedded = false, onSaved }: SettingsPageProps) {
  const { locale, t } = useDrawI18n();
  const [config, setConfig] = useState<DrawSettingsConfig>(
    () => normalizeDrawConfig(DEFAULT_DRAW_CONFIG) as DrawSettingsConfig,
  );
  const [secretStatus, setSecretStatus] = useState<Record<string, ProfileSecretStatus>>({});
  const [storageStat, setStorageStat] = useState<{ blobCount: number; totalBytes: number } | null>(null);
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
  const [draggingProfileId, setDraggingProfileId] = useState<string | null>(null);
  const [dragOverProfileId, setDragOverProfileId] = useState<string | null>(null);

  const loadSettings = useCallback(async () => {
    setLoading(true);
    try {
      const [cfgRes, bootRes] = await Promise.all([
        invoke<Record<string, unknown>>('draw.config.get', {}),
        invoke<Record<string, unknown>>('draw.bootstrap', {}).catch(() => null),
      ]);
      const rawCfg = (cfgRes?.config ?? cfgRes) as Record<string, unknown>;
      setConfig(normalizeDrawConfig(rawCfg) as DrawSettingsConfig);
      setSecretStatus(normalizeSecretStatus(cfgRes?.secretStatus));
      if (bootRes?.storageStat && typeof bootRes.storageStat === 'object') {
        const st = bootRes.storageStat as { blobCount?: number; totalBytes?: number };
        setStorageStat({
          blobCount: Number(st.blobCount) || 0,
          totalBytes: Number(st.totalBytes) || 0,
        });
      }
    } catch (err) {
      setNotice({ kind: 'error', text: `${err instanceof Error ? err.message : String(err)}` });
    } finally {
      setLoading(false);
    }
  }, [invoke]);

  useEffect(() => {
    void loadSettings();
  }, [loadSettings]);

  const allIssues = useMemo(() => collectAllConfigIssues(config, draftJsonIssues), [config, draftJsonIssues]);
  const errorCount = useMemo(() => allIssues.filter((i) => i.severity === 'error').length, [allIssues]);

  const defaultProviderId = useMemo(
    () => config.providerProfiles.find((p) => p.enabled !== false)?.id ?? null,
    [config.providerProfiles],
  );

  const persistConfig = async (
    rawNextConfig: DrawSettingsConfig,
    secretUpdates?: Record<string, string>,
    deleteSecrets?: string[],
  ) => {
    const nextConfig = syncDefaultsFromPriority(rawNextConfig);
    const issues = collectAllConfigIssues(nextConfig, draftJsonIssues);
    if (issues.some((i) => i.severity === 'error')) {
      setNotice({
        kind: 'error',
        text: t('validationFailed', { count: issues.filter((i) => i.severity === 'error').length }),
      });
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
        setNotice({ kind: 'error', text: t('validationFailed', { count: errorCount || 1 }) });
        return false;
      }
      const saved = normalizeDrawConfig((res.config ?? nextConfig) as Record<string, unknown>) as DrawSettingsConfig;
      setConfig(saved);
      if (res.secretStatus) setSecretStatus(normalizeSecretStatus(res.secretStatus));
      setNotice({ kind: 'ok', text: t('savedOk') });
      onSaved?.(saved);
      return true;
    } catch (err) {
      setNotice({ kind: 'error', text: `${err instanceof Error ? err.message : String(err)}` });
      return false;
    } finally {
      setSaving(false);
    }
  };

  const openEditor = (profile: ImageProviderProfile) => {
    setEditingProfileId(profile.id);
    setDraftProfile({
      ...profile,
      models: (profile.models ?? []).map((m) => ({ ...m, capabilities: { ...m.capabilities } })),
    });
    setDraftApiKey('');
    setDraftHeadersText(
      profile.extraHeaders && Object.keys(profile.extraHeaders).length > 0
        ? JSON.stringify(profile.extraHeaders, null, 2)
        : '',
    );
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
    const nextConfig = syncDefaultsFromPriority({
      ...config,
      providerProfiles: [...config.providerProfiles, created],
    });
    setConfig(nextConfig);
    setPresetPickerOpen(false);
    openEditor(created);
  };

  const handleReorderProviders = (sourceId: string, targetId: string) => {
    if (!sourceId || !targetId || sourceId === targetId) return;
    const list = [...config.providerProfiles];
    const fromIdx = list.findIndex((p) => p.id === sourceId);
    const toIdx = list.findIndex((p) => p.id === targetId);
    if (fromIdx === -1 || toIdx === -1) return;
    const [moved] = list.splice(fromIdx, 1);
    list.splice(toIdx, 0, moved);
    const nextConfig = syncDefaultsFromPriority({ ...config, providerProfiles: list });
    setConfig(nextConfig);
    void persistConfig(nextConfig);
  };

  const handleApplyProfileEditor = async () => {
    if (!draftProfile) return;
    const jsonIssues: ValidationIssue[] = [];
    let parsedHeaders: Record<string, string> | undefined;

    if (draftHeadersText.trim()) {
      try {
        const raw = JSON.parse(draftHeadersText);
        if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
          jsonIssues.push({
            field: `${draftProfile.id}.extraHeaders`,
            severity: 'error',
            message: '自定义请求头必须是 JSON 键值对对象。',
          });
        } else {
          parsedHeaders = {};
          for (const [k, v] of Object.entries(raw)) {
            if (typeof v !== 'string') {
              jsonIssues.push({
                field: `${draftProfile.id}.extraHeaders.${k}`,
                severity: 'error',
                message: `请求头 "${k}" 的值必须是字符串。`,
              });
            } else {
              parsedHeaders[k] = v;
            }
          }
        }
      } catch (err) {
        jsonIssues.push({
          field: `${draftProfile.id}.extraHeaders`,
          severity: 'error',
          message: `自定义请求头 JSON 格式无效：${err instanceof Error ? err.message : String(err)}`,
        });
      }
    }

    if (draftProfile.protocol === 'comfyui-local' && draftComfyText.trim()) {
      try {
        const parsed = JSON.parse(draftComfyText);
        if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
          jsonIssues.push({
            field: `${draftProfile.id}.comfyWorkflowTemplate`,
            severity: 'error',
            message: 'ComfyUI 模板必须是 JSON 对象。',
          });
        }
      } catch (err) {
        jsonIssues.push({
          field: `${draftProfile.id}.comfyWorkflowTemplate`,
          severity: 'error',
          message: `ComfyUI 模板 JSON 格式无效：${err instanceof Error ? err.message : String(err)}`,
        });
      }
    }

    setDraftJsonIssues(jsonIssues);
    if (jsonIssues.length > 0) return;

    const updatedProfile: ImageProviderProfile = {
      ...draftProfile,
      name: draftProfile.name.trim(),
      baseUrl: draftProfile.baseUrl.trim(),
      extraHeaders: parsedHeaders,
      ...(draftProfile.protocol === 'comfyui-local'
        ? { comfyWorkflowTemplate: draftComfyText.trim() || undefined }
        : {}),
    };

    const nextConfig: DrawSettingsConfig = {
      ...config,
      providerProfiles: config.providerProfiles.map((p) => (p.id === updatedProfile.id ? updatedProfile : p)),
    };
    const secretUpdates =
      draftApiKey.trim() && updatedProfile.secretRef
        ? { [updatedProfile.secretRef]: draftApiKey.trim() }
        : undefined;
    const ok = await persistConfig(nextConfig, secretUpdates);
    if (ok) {
      setDraftApiKey('');
      setEditingProfileId(null);
      setDraftProfile(null);
    }
  };

  const handleTestConnectivity = async (profile: ImageProviderProfile, keyOverride?: string) => {
    setConnectivity((prev) => ({ ...prev, [profile.id]: { status: 'testing' } }));
    try {
      const payload: Record<string, unknown> = { profile };
      if (keyOverride?.trim()) payload.apiKeyOverride = keyOverride.trim();
      const res = (await invoke<Record<string, unknown>>('draw.providers.test', payload)) ?? {};
      setConnectivity((prev) => ({
        ...prev,
        [profile.id]: {
          status: res.ok ? 'ok' : 'error',
          latencyMs: typeof res.latencyMs === 'number' ? res.latencyMs : undefined,
          message: typeof res.message === 'string' ? res.message : res.ok ? 'OK' : 'Failed',
        },
      }));
    } catch (err) {
      setConnectivity((prev) => ({
        ...prev,
        [profile.id]: { status: 'error', message: err instanceof Error ? err.message : String(err) },
      }));
    }
  };

  const handleDeleteProfile = async (profile: ImageProviderProfile) => {
    const nextConfig = syncDefaultsFromPriority({
      ...config,
      providerProfiles: config.providerProfiles.filter((p) => p.id !== profile.id),
    });
    setConfirmDeleteId(null);
    if (editingProfileId === profile.id) {
      setEditingProfileId(null);
      setDraftProfile(null);
    }
    await persistConfig(nextConfig, undefined, profile.secretRef ? [profile.secretRef] : undefined);
  };

  const handleClearSecret = async (profile: ImageProviderProfile) => {
    if (!profile.secretRef) return;
    setDraftApiKey('');
    await persistConfig(config, undefined, [profile.secretRef]);
  };

  const handleAddCustomModel = () => {
    if (!draftProfile) return;
    const id = customModel.id.trim();
    if (!id || draftProfile.models.some((m) => m.id === id)) return;
    const caps: ModelCapabilities = {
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
      models: [
        ...draftProfile.models,
        { id, label: customModel.label.trim() || id, enabled: true, capabilities: caps },
      ],
    });
    setCustomModel(EMPTY_CUSTOM_MODEL);
  };

  const handleClearThumbs = async () => {
    try {
      const res = await invoke<{ storageStat?: { blobCount: number; totalBytes: number } }>(
        'draw.storage.clearThumbs',
        {},
      );
      if (res?.storageStat) setStorageStat(res.storageStat);
      setNotice({ kind: 'ok', text: t('thumbsCleared') });
    } catch (err) {
      setNotice({ kind: 'error', text: `${err instanceof Error ? err.message : String(err)}` });
    }
  };

  if (loading) {
    return (
      <div className={`settings-page dimo-draw-settings-shell ${embedded ? 'is-embedded' : ''}`}>
        <div className="settings-content">
          <div className="dimo-draw-settings-loading">{t('loadingSettings')}</div>
        </div>
      </div>
    );
  }

  return (
    <div className={`settings-page dimo-draw-settings-shell ${embedded ? 'is-embedded' : ''}`}>
      <div className="settings-content">
        {/* Page Header (Dimo .settings-page-header) */}
        <div className="settings-page-header dimo-draw-settings-header">
          <div style={{ minWidth: 0 }}>
            <h2>{t('settingsTitle')}</h2>
            <p>{t('settingsSubtitle')}</p>
          </div>
          <button
            type="button"
            disabled={saving}
            onClick={() => void persistConfig(config)}
            className="dimo-draw-btn dimo-draw-btn-primary"
          >
            {saving ? t('saving') : t('saveAll')}
          </button>
        </div>

        {/* Status Notice */}
        {notice ? (
          <div className={`dimo-draw-settings-banner ${notice.kind === 'error' ? 'is-error' : 'is-ok'}`}>
            {notice.text}
          </div>
        ) : null}

        {/* Exhaustive Non-Fail-Fast Validation Banner */}
        {allIssues.length > 0 ? (
          <div className={`dimo-draw-settings-banner ${errorCount > 0 ? 'is-error' : 'is-warn'}`}>
            <div style={{ fontWeight: 600, marginBottom: 4 }}>
              {t('validationFailed', { count: allIssues.length })}
            </div>
            <ul className="dimo-draw-settings-issue-list">
              {allIssues.map((issue, i) => (
                <li key={`${issue.field}-${i}`}>
                  <span className="dimo-draw-mono" style={{ opacity: 0.85 }}>[{issue.field}]</span> {issue.message}
                </li>
              ))}
            </ul>
          </div>
        ) : null}

        <div className="settings-sections">
          {/* Section 1: Image Model Providers (Drag-to-reorder; top enabled provider = default) */}
          <section className="settings-section">
            <div className="dimo-draw-section-head">
              <div>
                <h3>
                  <SlidersIcon size={15} />
                  <span>{t('providersSection')}</span>
                </h3>
                <p className="dimo-draw-tnum">
                  {t('providersSectionDesc', {
                    count: config.providerProfiles.length,
                    presets: PROVIDER_PRESETS.length,
                  })}
                </p>
              </div>
              <button
                type="button"
                onClick={() => setPresetPickerOpen((v) => !v)}
                className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm"
              >
                <PlusIcon size={13} />
                {presetPickerOpen ? t('closePicker') : t('addProvider')}
              </button>
            </div>

            {presetPickerOpen ? (
              <div className="settings-card dimo-draw-settings-card dimo-draw-preset-panel">
                <div className="dimo-draw-preset-grid">
                  {PROVIDER_PRESETS.map((preset) => (
                    <button
                      key={preset.protocol}
                      type="button"
                      onClick={() => handleAddPreset(preset.protocol as ImageProviderProtocol)}
                      className="dimo-draw-preset-tile"
                    >
                      <div className="dimo-draw-preset-tile-head">
                        <span className="dimo-draw-preset-tile-name">{preset.name}</span>
                        <span className="dimo-draw-badge dimo-draw-mono">{preset.protocol}</span>
                      </div>
                      <span className="dimo-draw-preset-tile-desc">{preset.description}</span>
                    </button>
                  ))}
                </div>
              </div>
            ) : null}

            <div className="settings-card dimo-draw-settings-card">
              {config.providerProfiles.length === 0 ? (
                <div className="dimo-draw-settings-empty">{t('emptyProviders')}</div>
              ) : (
                config.providerProfiles.map((profile) => {
                  const sec = secretStatus[profile.id];
                  const local = isLocalProtocol(profile.protocol);
                  const conn = connectivity[profile.id];
                  const isEditing = editingProfileId === profile.id && draftProfile?.id === profile.id;
                  const isDefault = profile.id === defaultProviderId;
                  const isDragging = draggingProfileId === profile.id;
                  const isDragOver = dragOverProfileId === profile.id && draggingProfileId !== profile.id;
                  const enabledModelCount = (profile.models ?? []).filter((m) => m.enabled !== false).length;
                  const keyBadgeText = local
                    ? t('secretLocal')
                    : sec?.source === 'secret'
                      ? t('secretConfigured')
                      : sec?.source === 'env'
                        ? t('secretEnv')
                        : t('secretMissing');
                  const keyBadgeClass =
                    local || sec?.configured ? 'dimo-draw-badge dimo-draw-badge-ok' : 'dimo-draw-badge dimo-draw-badge-warn';

                  return (
                    <div
                      key={profile.id}
                      draggable={!isEditing}
                      onDragStart={(e) => {
                        if (isEditing) return;
                        setDraggingProfileId(profile.id);
                        e.dataTransfer.effectAllowed = 'move';
                        e.dataTransfer.setData('text/plain', profile.id);
                      }}
                      onDragOver={(e) => {
                        if (!draggingProfileId || draggingProfileId === profile.id) return;
                        e.preventDefault();
                        e.dataTransfer.dropEffect = 'move';
                        if (dragOverProfileId !== profile.id) setDragOverProfileId(profile.id);
                      }}
                      onDragLeave={() => {
                        if (dragOverProfileId === profile.id) setDragOverProfileId(null);
                      }}
                      onDrop={(e) => {
                        e.preventDefault();
                        const src = draggingProfileId || e.dataTransfer.getData('text/plain');
                        setDraggingProfileId(null);
                        setDragOverProfileId(null);
                        if (src && src !== profile.id) handleReorderProviders(src, profile.id);
                      }}
                      onDragEnd={() => {
                        setDraggingProfileId(null);
                        setDragOverProfileId(null);
                      }}
                      className={`settings-item dimo-draw-settings-item ${isDragging ? 'is-dragging' : ''} ${isDragOver ? 'is-drag-over' : ''}`}
                    >
                      <div className="dimo-draw-settings-row">
                        <div className="dimo-draw-provider-lead">
                          <span
                            className="dimo-draw-drag-handle"
                            title={t('dragToReorder')}
                            aria-hidden="true"
                          >
                            <GripVerticalIcon size={14} />
                          </span>
                          <div className="dimo-draw-settings-copy">
                            <div className="dimo-draw-provider-title-row">
                              <span className="dimo-draw-settings-label" style={{ fontWeight: 500 }}>
                                {profile.name}
                              </span>
                              {isDefault ? (
                                <span className="dimo-draw-badge dimo-draw-badge-default">
                                  {t('defaultProviderBadge')}
                                </span>
                              ) : null}
                              <span className="dimo-draw-badge dimo-draw-mono">{profile.protocol}</span>
                              <span className={keyBadgeClass}>{keyBadgeText}</span>
                              {enabledModelCount === 0 ? (
                                <span className="dimo-draw-badge dimo-draw-badge-warn">
                                  {t('noModelEnabledWarn')}
                                </span>
                              ) : null}
                              {conn && conn.status !== 'idle' ? (
                                <span
                                  className={`dimo-draw-badge dimo-draw-tnum ${
                                    conn.status === 'ok'
                                      ? 'dimo-draw-badge-ok'
                                      : conn.status === 'error'
                                        ? 'dimo-draw-badge-danger'
                                        : ''
                                  }`}
                                  title={conn.message}
                                >
                                  {conn.status === 'testing'
                                    ? t('testing')
                                    : conn.status === 'ok'
                                      ? `${conn.latencyMs ?? 0}ms`
                                      : conn.message?.slice(0, 26) || 'Failed'}
                                </span>
                              ) : null}
                            </div>
                            <div className="dimo-draw-settings-desc dimo-draw-tnum">
                              {t('modelsEnabled', {
                                enabled: enabledModelCount,
                                total: (profile.models ?? []).length,
                              })}
                              {' · '}
                              <span className="dimo-draw-mono">{profile.baseUrl}</span>
                            </div>
                          </div>
                        </div>

                        <div className="dimo-draw-provider-actions">
                          <button
                            type="button"
                            role="switch"
                            aria-checked={profile.enabled !== false}
                            aria-label={profile.name}
                            className={`dimo-draw-switch ${profile.enabled !== false ? 'on' : ''}`}
                            onClick={() => {
                              const nextConfig: DrawSettingsConfig = {
                                ...config,
                                providerProfiles: config.providerProfiles.map((p) =>
                                  p.id === profile.id ? { ...p, enabled: p.enabled === false } : p,
                                ),
                              };
                              setConfig(nextConfig);
                              void persistConfig(nextConfig);
                            }}
                          />
                          <button
                            type="button"
                            disabled={conn?.status === 'testing'}
                            className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
                            onClick={() =>
                              void handleTestConnectivity(
                                isEditing && draftProfile ? draftProfile : profile,
                                isEditing ? draftApiKey : undefined,
                              )
                            }
                          >
                            {conn?.status === 'testing' ? t('testing') : t('testConnection')}
                          </button>
                          <button
                            type="button"
                            className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
                            onClick={() =>
                              isEditing ? (setEditingProfileId(null), setDraftProfile(null)) : openEditor(profile)
                            }
                          >
                            {isEditing ? t('collapse') : t('edit')}
                          </button>
                          {confirmDeleteId === profile.id ? (
                            <>
                              <button
                                type="button"
                                className="dimo-draw-btn dimo-draw-btn-danger dimo-draw-btn-sm"
                                onClick={() => void handleDeleteProfile(profile)}
                              >
                                {t('confirmDelete')}
                              </button>
                              <button
                                type="button"
                                className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm"
                                onClick={() => setConfirmDeleteId(null)}
                              >
                                {t('cancel')}
                              </button>
                            </>
                          ) : (
                            <button
                              type="button"
                              className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm"
                              aria-label={t('delete')}
                              onClick={() => setConfirmDeleteId(profile.id)}
                            >
                              <TrashIcon size={13} />
                            </button>
                          )}
                        </div>
                      </div>

                      {/* Nested Profile Editor with Dimo 2px leading bar */}
                      {isEditing && draftProfile ? (
                        <div className="dimo-draw-settings-nested">
                          <div className="dimo-draw-form-grid-2">
                            <label className="dimo-draw-form-field">
                              <span>{t('profileName')}</span>
                              <input
                                type="text"
                                className="dimo-draw-settings-input"
                                value={draftProfile.name}
                                onChange={(e) => setDraftProfile({ ...draftProfile, name: e.target.value })}
                              />
                            </label>
                            <label className="dimo-draw-form-field">
                              <span>{t('baseUrl')}</span>
                              <input
                                type="text"
                                className="dimo-draw-settings-input dimo-draw-mono"
                                value={draftProfile.baseUrl}
                                onChange={(e) => setDraftProfile({ ...draftProfile, baseUrl: e.target.value })}
                              />
                            </label>
                          </div>

                          {!local ? (
                            <div className="dimo-draw-form-field">
                              <span>{t('apiKey')}</span>
                              <div style={{ display: 'flex', gap: 8 }}>
                                <input
                                  type="password"
                                  autoComplete="new-password"
                                  className="dimo-draw-settings-input dimo-draw-mono"
                                  style={{ flex: 1 }}
                                  value={draftApiKey}
                                  placeholder={
                                    sec?.configured ? t('apiKeyPlaceholderSet') : t('apiKeyPlaceholderEmpty')
                                  }
                                  onChange={(e) => setDraftApiKey(e.target.value)}
                                />
                                {sec?.source === 'secret' ? (
                                  <button
                                    type="button"
                                    className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
                                    onClick={() => void handleClearSecret(draftProfile)}
                                  >
                                    {t('clearKey')}
                                  </button>
                                ) : null}
                              </div>
                            </div>
                          ) : (
                            <div className="dimo-draw-settings-desc">{t('localNoKeyHint')}</div>
                          )}

                          <label className="dimo-draw-form-field">
                            <span>{t('extraHeaders')}</span>
                            <textarea
                              rows={2}
                              className="dimo-draw-settings-textarea dimo-draw-mono"
                              value={draftHeadersText}
                              placeholder='{"X-Custom-Header": "value"}'
                              onChange={(e) => setDraftHeadersText(e.target.value)}
                            />
                          </label>

                          {draftProfile.protocol === 'comfyui-local' ? (
                            <label className="dimo-draw-form-field">
                              <span>{t('comfyTemplate')}</span>
                              <textarea
                                rows={3}
                                className="dimo-draw-settings-textarea dimo-draw-mono"
                                value={draftComfyText}
                                placeholder='{"3":{"class_type":"KSampler","inputs":{"seed":"{{seed}}"}}}'
                                onChange={(e) => setDraftComfyText(e.target.value)}
                              />
                            </label>
                          ) : null}

                          <div className="dimo-draw-form-field">
                            <span>{t('modelList')}</span>
                            <div className="dimo-draw-model-list">
                              {draftProfile.models.map((m) => (
                                <div key={m.id} className="dimo-draw-model-row">
                                  <div style={{ minWidth: 0 }}>
                                    <div style={{ fontSize: 12, fontWeight: 500 }}>{m.label}</div>
                                    <div className="dimo-draw-mono" style={{ fontSize: 10, opacity: 0.72 }}>
                                      {m.id}
                                    </div>
                                  </div>
                                  <div className="dimo-draw-model-caps">
                                    {CAP_LABELS.filter(([k]) => Boolean(m.capabilities?.[k])).map(([k, zh, en]) => (
                                      <span key={k} className="dimo-draw-badge">
                                        {locale === 'en' ? en : zh}
                                      </span>
                                    ))}
                                    <button
                                      type="button"
                                      role="switch"
                                      aria-checked={m.enabled !== false}
                                      className={`dimo-draw-switch ${m.enabled !== false ? 'on' : ''}`}
                                      onClick={() =>
                                        setDraftProfile({
                                          ...draftProfile,
                                          models: draftProfile.models.map((x) =>
                                            x.id === m.id ? { ...x, enabled: x.enabled === false } : x,
                                          ),
                                        })
                                      }
                                    />
                                  </div>
                                </div>
                              ))}
                            </div>
                          </div>

                          <div className="dimo-draw-custom-model-box">
                            <div style={{ fontSize: 11, fontWeight: 600 }}>{t('addCustomModel')}</div>
                            <div className="dimo-draw-form-grid-2">
                              <input
                                type="text"
                                className="dimo-draw-settings-input dimo-draw-mono"
                                placeholder={t('customModelId')}
                                value={customModel.id}
                                onChange={(e) => setCustomModel({ ...customModel, id: e.target.value })}
                              />
                              <input
                                type="text"
                                className="dimo-draw-settings-input"
                                placeholder={t('customModelLabel')}
                                value={customModel.label}
                                onChange={(e) => setCustomModel({ ...customModel, label: e.target.value })}
                              />
                            </div>
                            <div className="dimo-draw-cap-checks">
                              {CAP_LABELS.map(([key, zh, en]) => (
                                <TahoeCheckbox
                                  key={key}
                                  checked={customModel[key]}
                                  label={locale === 'en' ? en : zh}
                                  onChange={(checked) => setCustomModel({ ...customModel, [key]: checked })}
                                />
                              ))}
                              <button
                                type="button"
                                className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
                                style={{ marginLeft: 'auto' }}
                                onClick={handleAddCustomModel}
                              >
                                <PlusIcon size={12} />
                                {t('addModelBtn')}
                              </button>
                            </div>
                          </div>

                          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
                            <button
                              type="button"
                              className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm"
                              onClick={() => {
                                setEditingProfileId(null);
                                setDraftProfile(null);
                                setDraftJsonIssues([]);
                              }}
                            >
                              {t('cancel')}
                            </button>
                            <button
                              type="button"
                              disabled={saving}
                              className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm"
                              onClick={() => void handleApplyProfileEditor()}
                            >
                              {saving ? t('saving') : t('saveAll')}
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

          {/* Section 2: Runtime & Engineering Export */}
          <section className="settings-section">
            <div className="dimo-draw-section-head">
              <div>
                <h3>
                  <SettingsIcon size={15} />
                  <span>{t('runtimeSection')}</span>
                </h3>
                <p>{t('runtimeSectionDesc')}</p>
              </div>
            </div>
            <div className="settings-card dimo-draw-settings-card">
              <div className="settings-item dimo-draw-settings-item">
                <div className="dimo-draw-settings-row">
                  <div className="dimo-draw-settings-copy">
                    <div className="dimo-draw-settings-label">{t('maxConcurrency')}</div>
                    <div className="dimo-draw-settings-desc">{t('maxConcurrencyDesc')}</div>
                  </div>
                  <div className="dimo-draw-range-control">
                    <TahoeSlider
                      min={1}
                      max={8}
                      step={1}
                      ariaLabel={t('maxConcurrency')}
                      value={config.maxConcurrency}
                      onChange={(val) => setConfig((c) => ({ ...c, maxConcurrency: val }))}
                    />
                    <span className="dimo-draw-tnum dimo-draw-range-val">{config.maxConcurrency}</span>
                  </div>
                </div>
              </div>

              <div className="settings-item dimo-draw-settings-item">
                <div className="dimo-draw-settings-row">
                  <div className="dimo-draw-settings-copy">
                    <div className="dimo-draw-settings-label">{t('requestTimeout')}</div>
                    <div className="dimo-draw-settings-desc">{t('requestTimeoutDesc')}</div>
                  </div>
                  <input
                    type="number"
                    min={15}
                    max={600}
                    aria-label={t('requestTimeout')}
                    className="dimo-draw-settings-input dimo-draw-tnum"
                    style={{ width: 120 }}
                    value={config.requestTimeoutSec}
                    onChange={(e) =>
                      setConfig((c) => ({ ...c, requestTimeoutSec: Number(e.target.value) || 120 }))
                    }
                  />
                </div>
              </div>

              <div className="settings-item dimo-draw-settings-item">
                <div className="dimo-draw-settings-row">
                  <div className="dimo-draw-settings-copy">
                    <div className="dimo-draw-settings-label">{t('exportDir')}</div>
                    <div className="dimo-draw-settings-desc">{t('exportDirDesc')}</div>
                  </div>
                  <input
                    type="text"
                    aria-label={t('exportDir')}
                    className="dimo-draw-settings-input dimo-draw-mono"
                    style={{ width: 220 }}
                    value={config.defaultExportDir}
                    onChange={(e) => setConfig((c) => ({ ...c, defaultExportDir: e.target.value }))}
                  />
                </div>
              </div>

              {storageStat ? (
                <div className="settings-item dimo-draw-settings-item">
                  <div className="dimo-draw-settings-row">
                    <div className="dimo-draw-settings-copy">
                      <div className="dimo-draw-settings-label">{t('storageUsage')}</div>
                      <div className="dimo-draw-settings-desc dimo-draw-tnum">
                        {storageStat.blobCount} files · {formatBytes(storageStat.totalBytes)} · ~/.dimo/plugin-data/dimo.draw/
                      </div>
                    </div>
                    <button
                      type="button"
                      className="dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm"
                      onClick={() => void handleClearThumbs()}
                    >
                      <RefreshIcon size={12} />
                      {t('clearThumbs')}
                    </button>
                  </div>
                </div>
              ) : null}
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}
