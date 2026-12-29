import { useEffect, useState } from 'react';

export type DrawLocale = 'zh' | 'en';

export function detectDrawLocale(): DrawLocale {
  if (typeof window === 'undefined') return 'zh';
  try {
    const htmlLang = document.documentElement?.lang || '';
    const stored = window.localStorage?.getItem('i18nextLng') || '';
    const nav = window.navigator?.language || '';
    const candidate = (stored || htmlLang || nav || 'zh').toLowerCase();
    return candidate.startsWith('en') ? 'en' : 'zh';
  } catch {
    return 'zh';
  }
}

const MESSAGES = {
  zh: {
    appName: '绘图工坊',
    openStudioCmd: '打开绘图工坊',
    newRecordCmd: '新建绘画记录',
    navStudio: '画室',
    navRecords: '绘画记录',
    navGallery: '图片库',
    navTemplates: '模板库',
    navSkills: '技能库',
    navSettings: '绘图工坊设置',
    settingsTitle: '绘图工坊',
    settingsSubtitle: '配置主流云端与本地生图模型 API，拖拽调整服务商排序（首位即为默认服务商）。API 密钥由系统钥匙串加密托管，绝不落盘明文。',
    saveAll: '保存设置',
    saving: '保存中…',
    savedOk: '已保存绘图工坊设置',
    providersSection: '生图模型服务商',
    providersSectionDesc: '已配置 {count} 个服务商 · 拖拽调整顺序，首位已启用服务商即为默认服务商（内置 {presets} 种主流协议预设）。',
    defaultProviderBadge: '默认',
    dragToReorder: '拖拽调整优先级',
    noModelEnabledWarn: '未启用模型，点击编辑启用',
    switchProviderTitle: '切换生图模型服务商',
    switchProviderConfirmMsg: '修改生图模型服务商会将当前上下文清空，但不会切换画室，是否确认切换',
    switchProviderConfirmBtn: '确认切换',
    switchedContextNotice: '切换至 {name}，上下文已刷新',
    noProviderConfigured: '未配置服务商',
    runtimeSection: '运行与工程交付',
    runtimeSectionDesc: '控制批量绘图并发度、异步轮询超时与工作区默认导出路径。',
    maxConcurrency: '全局最大并发数',
    maxConcurrencyDesc: '批量生图与批量改图队列的并发请求上限（1–8）',
    requestTimeout: '单次请求超时（秒）',
    requestTimeoutDesc: '异步生图轮询与 4K 原图下载超时阈值（15–600 秒）',
    exportDir: '默认工作区导出目录',
    exportDirDesc: '产物一键导出至当前项目时的默认相对路径',
    addProvider: '添加服务商',
    closePicker: '收起预设',
    emptyProviders: '尚未配置生图服务商。点击右上角「添加服务商」，可从 15 种主流云端与本地协议预设一键创建。',
    testConnection: '测试连通性',
    testing: '测试中…',
    edit: '编辑',
    collapse: '收起',
    delete: '删除',
    confirmDelete: '确认删除',
    cancel: '取消',
    secretConfigured: '已配置密钥',
    secretEnv: '环境变量密钥',
    secretLocal: '本地免密钥',
    secretMissing: '未配置密钥',
    modelsEnabled: '已启用 {enabled}/{total} 模型',
    profileName: '服务商名称',
    baseUrl: 'Base URL',
    apiKey: 'API Key（加密保存至系统钥匙串）',
    apiKeyPlaceholderSet: '已加密保存（留空保持不变，输入新值可覆盖）',
    apiKeyPlaceholderEmpty: '输入 API Key（支持自动读取环境变量）',
    clearKey: '清除密钥',
    localNoKeyHint: '本地推理引擎默认无需 API Key，确保本机服务已启动即可使用。',
    extraHeaders: '自定义请求头（JSON，可选）',
    comfyTemplate: 'ComfyUI Workflow API 模板（JSON，可选）',
    modelList: '模型列表与能力矩阵',
    addCustomModel: '添加自定义模型',
    customModelId: '自定义 Model ID',
    customModelLabel: '显示名称（可选）',
    addModelBtn: '添加模型',
    validationFailed: '请先修正以下 {count} 项配置问题后再保存：',
    loadingSettings: '正在加载绘图工坊配置…',
    storageSection: '本地数据存储',
    storageSectionDesc: '原图、蒙版与私域技能隔离保存在 ~/.dimo/plugin-data/dimo.draw/，停用插件不会自动删除。',
    storageUsage: '缓存与原图占用',
    clearThumbs: '清理缩略图缓存',
    thumbsCleared: '已清理缩略图缓存',
  },
  en: {
    appName: 'Draw Studio',
    openStudioCmd: 'Open Draw Studio',
    newRecordCmd: 'New Drawing Record',
    navStudio: 'Studio',
    navRecords: 'Records',
    navGallery: 'Gallery',
    navTemplates: 'Templates',
    navSkills: 'Skills',
    navSettings: 'Draw Studio Settings',
    settingsTitle: 'Draw Studio',
    settingsSubtitle: 'Configure mainstream cloud & local image generation APIs and drag to reorder priority (the first enabled provider is default). API keys are stored encrypted in the OS keychain.',
    saveAll: 'Save Settings',
    saving: 'Saving…',
    savedOk: 'Draw Studio settings saved',
    providersSection: 'Image Providers',
    providersSectionDesc: '{count} configured · Drag to reorder priority; the first enabled provider is default ({presets} mainstream presets).',
    defaultProviderBadge: 'Default',
    dragToReorder: 'Drag to reorder',
    noModelEnabledWarn: 'No model enabled',
    switchProviderTitle: 'Switch Image Provider',
    switchProviderConfirmMsg: 'Switching the image provider will clear the current conversation context without leaving this studio. Continue?',
    switchProviderConfirmBtn: 'Switch Provider',
    switchedContextNotice: 'Switched to {name}, context refreshed',
    noProviderConfigured: 'No provider',
    runtimeSection: 'Runtime & Export',
    runtimeSectionDesc: 'Control batch concurrency, async polling timeout, and default workspace export folder.',
    maxConcurrency: 'Global Max Concurrency',
    maxConcurrencyDesc: 'Maximum concurrent requests for batch generation/editing (1–8)',
    requestTimeout: 'Request Timeout (sec)',
    requestTimeoutDesc: 'Timeout for async polling and 4K image download (15–600s)',
    exportDir: 'Default Workspace Export Directory',
    exportDirDesc: 'Default relative directory when exporting outputs into the workspace',
    addProvider: 'Add Provider',
    closePicker: 'Hide Presets',
    emptyProviders: 'No image provider configured yet. Click "Add Provider" to pick from 15 mainstream cloud & local presets.',
    testConnection: 'Test',
    testing: 'Testing…',
    edit: 'Edit',
    collapse: 'Done',
    delete: 'Delete',
    confirmDelete: 'Confirm',
    cancel: 'Cancel',
    secretConfigured: 'Key saved',
    secretEnv: 'Env key',
    secretLocal: 'Local (no key)',
    secretMissing: 'Missing key',
    modelsEnabled: '{enabled}/{total} models enabled',
    profileName: 'Provider Name',
    baseUrl: 'Base URL',
    apiKey: 'API Key (stored encrypted in OS keychain)',
    apiKeyPlaceholderSet: 'Stored securely (leave blank to keep, enter new key to replace)',
    apiKeyPlaceholderEmpty: 'Enter API Key (or rely on environment variable)',
    clearKey: 'Clear Key',
    localNoKeyHint: 'Local inference engines require no API key; ensure your local server is running.',
    extraHeaders: 'Custom Headers (JSON, optional)',
    comfyTemplate: 'ComfyUI Workflow API Template (JSON, optional)',
    modelList: 'Models & Capabilities',
    addCustomModel: 'Add Custom Model',
    customModelId: 'Custom Model ID',
    customModelLabel: 'Display Name (optional)',
    addModelBtn: 'Add Model',
    validationFailed: 'Fix {count} configuration issue(s) before saving:',
    loadingSettings: 'Loading Draw Studio settings…',
    storageSection: 'Local Storage',
    storageSectionDesc: 'Blobs, masks, and private skills live in ~/.dimo/plugin-data/dimo.draw/ and are retained on disable.',
    storageUsage: 'Storage Usage',
    clearThumbs: 'Clear Thumbnails',
    thumbsCleared: 'Thumbnail cache cleared',
  },
} as const;

export type DrawMessageKey = keyof typeof MESSAGES.zh;

export function tDraw(
  key: DrawMessageKey,
  vars?: Record<string, string | number>,
  locale: DrawLocale = detectDrawLocale(),
): string {
  const dict = MESSAGES[locale] ?? MESSAGES.zh;
  let text: string = dict[key] ?? MESSAGES.zh[key] ?? key;
  if (vars) {
    for (const [k, v] of Object.entries(vars)) {
      text = text.replaceAll(`{${k}}`, String(v));
    }
  }
  return text;
}

export function useDrawI18n() {
  const [locale, setLocale] = useState<DrawLocale>(() => detectDrawLocale());

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const sync = () => setLocale(detectDrawLocale());
    window.addEventListener('storage', sync);
    const observer =
      typeof MutationObserver !== 'undefined' && document.documentElement
        ? new MutationObserver(sync)
        : null;
    observer?.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['lang'],
    });
    return () => {
      window.removeEventListener('storage', sync);
      observer?.disconnect();
    };
  }, []);

  const t = (key: DrawMessageKey, vars?: Record<string, string | number>) =>
    tDraw(key, vars, locale);

  return { locale, t };
}
