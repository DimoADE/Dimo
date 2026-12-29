import crypto from 'node:crypto';
import fs from 'node:fs/promises';
import { atomicWriteFile, ensureDataDirs, resolveDataPaths } from './paths.mjs';

const STATE_VERSION = 1;
const TEMPLATE_VAR_REGEX = /\{\{\s*([a-zA-Z0-9_\u4e00-\u9fa5-]+)\s*\}\}/g;

export const DEFAULT_COMPOSER_PARAMS = Object.freeze({
  profileId: '',
  modelId: '',
  ratio: '16:9',
  resolution: '2K',
  count: 1,
  transparentBg: false,
  seed: null,
  editStrength: 0.65,
});

export const DEFAULT_VIEWPORT = Object.freeze({ x: 0, y: 0, zoom: 1 });

export const FALLBACK_DEFAULT_TEMPLATES = Object.freeze([
  Object.freeze({
    id: 'tpl-product-hero',
    name: '产品官网主视觉 Hero',
    description: '适用于 SaaS / 硬件官网首屏的克制工程感主视觉，自带网格留白与棚拍布光。',
    category: '官网视觉',
    promptTemplate:
      '{{product}} 产品主视觉静物摄影，置于 {{surface}} 质感台面，使用极克制的 {{accent}} 点缀，整体冷静专业、构图平衡、适合官网首屏排版。',
    variables: ['product', 'surface', 'accent'],
    defaultParams: { ratio: '16:9', resolution: '2K', count: 2, transparentBg: false },
    skillIds: ['sk-swiss-grid', 'sk-studio-light'],
  }),
  Object.freeze({
    id: 'tpl-ui-icon',
    name: '应用图标与透明底素材',
    description: '生成可直接导出至前端工程的透明背景居中图标与功能配图。',
    category: 'UI 图标',
    promptTemplate:
      '{{subject}} 极简桌面应用图标，{{material}} 精致材质，居中完整呈现，边缘干净无杂散阴影，透明背景。',
    variables: ['subject', 'material'],
    defaultParams: { ratio: '1:1', resolution: '1K', count: 4, transparentBg: true },
    skillIds: ['sk-tone', 'sk-layer-sep'],
  }),
  Object.freeze({
    id: 'tpl-editorial-poster',
    name: '工业风技术海报',
    description: '竖版 3:4 技术发布会或更新日志配图，保留清晰层级与排版留白。',
    category: '宣传海报',
    promptTemplate:
      '以 {{motif}} 为核心视觉符号的技术发布会竖版海报，顶部留白适配标题「{{headline}}」，整体氛围 {{mood}}，线条克制利落。',
    variables: ['headline', 'motif', 'mood'],
    defaultParams: { ratio: '3:4', resolution: '2K', count: 2, transparentBg: false },
    skillIds: ['sk-swiss-grid', 'sk-tone'],
  }),
]);

let cachedDefaultTemplates = undefined;

async function loadDefaultTemplates() {
  if (cachedDefaultTemplates !== undefined) return cachedDefaultTemplates;
  try {
    const mod = await import('../../shared/contracts.mjs');
    if (Array.isArray(mod.DEFAULT_TEMPLATES) && mod.DEFAULT_TEMPLATES.length > 0) {
      cachedDefaultTemplates = mod.DEFAULT_TEMPLATES;
      return cachedDefaultTemplates;
    }
  } catch {
    // Standalone fallback when shared/contracts.mjs is unavailable.
  }
  cachedDefaultTemplates = FALLBACK_DEFAULT_TEMPLATES;
  return cachedDefaultTemplates;
}

function makeId(prefix) {
  return `${prefix}_${Date.now().toString(36)}_${crypto.randomBytes(4).toString('hex')}`;
}

function notFoundError(message) {
  const err = new Error(message);
  err.code = 'NOT_FOUND';
  return err;
}

/**
 * Extract unique `{{var}}` variable names from a template string.
 *
 * @param {string} promptTemplate
 * @returns {string[]}
 */
export function extractTemplateVariables(promptTemplate) {
  if (typeof promptTemplate !== 'string') return [];
  const vars = [];
  const seen = new Set();
  TEMPLATE_VAR_REGEX.lastIndex = 0;
  let match;
  while ((match = TEMPLATE_VAR_REGEX.exec(promptTemplate)) !== null) {
    if (match[1] && !seen.has(match[1])) {
      seen.add(match[1]);
      vars.push(match[1]);
    }
  }
  return vars;
}

function normalizeParams(params = {}) {
  const src = params && typeof params === 'object' ? params : {};
  const resolution =
    src.resolution === '1K' || src.resolution === '2K' || src.resolution === '4K'
      ? src.resolution
      : DEFAULT_COMPOSER_PARAMS.resolution;
  const rawCount = Number(src.count);
  const count = Number.isFinite(rawCount) && rawCount >= 1
    ? Math.min(16, Math.max(1, Math.floor(rawCount)))
    : DEFAULT_COMPOSER_PARAMS.count;
  const rawStrength = Number(src.editStrength);
  const editStrength = Number.isFinite(rawStrength)
    ? Math.min(1, Math.max(0.05, rawStrength))
    : DEFAULT_COMPOSER_PARAMS.editStrength;
  const seed =
    src.seed === null || src.seed === undefined || src.seed === ''
      ? null
      : Number.isFinite(Number(src.seed))
        ? Math.floor(Number(src.seed))
        : null;

  return {
    profileId: typeof src.profileId === 'string' ? src.profileId : DEFAULT_COMPOSER_PARAMS.profileId,
    modelId: typeof src.modelId === 'string' ? src.modelId : DEFAULT_COMPOSER_PARAMS.modelId,
    ratio: typeof src.ratio === 'string' && src.ratio.trim() ? src.ratio.trim() : DEFAULT_COMPOSER_PARAMS.ratio,
    resolution,
    count,
    transparentBg: Boolean(src.transparentBg),
    seed,
    editStrength,
  };
}

function normalizeViewport(viewport = {}) {
  const src = viewport && typeof viewport === 'object' ? viewport : {};
  const x = Number.isFinite(Number(src.x)) ? Number(src.x) : DEFAULT_VIEWPORT.x;
  const y = Number.isFinite(Number(src.y)) ? Number(src.y) : DEFAULT_VIEWPORT.y;
  const rawZoom = Number(src.zoom);
  const zoom = Number.isFinite(rawZoom) && rawZoom > 0 ? Math.min(4, Math.max(0.1, rawZoom)) : DEFAULT_VIEWPORT.zoom;
  return { x, y, zoom };
}

function computeNextCanvasSlot(existingNodes, width, height) {
  const cols = 3;
  const cellW = Math.max(280, width);
  const cellH = Math.max(220, height);
  const idx = existingNodes.length;
  return {
    x: 64 + (idx % cols) * (cellW + 32),
    y: 64 + Math.floor(idx / cols) * (cellH + 32),
  };
}

function normalizeGalleryKindFilter(kind) {
  if (!kind) return null;
  const lower = String(kind).trim().toLowerCase();
  if (lower === 'asset' || lower === 'assets') return 'asset';
  if (lower === 'output' || lower === 'outputs') return 'output';
  return null;
}

function buildBaseGalleryItem(input, kind, defaultTitle, idPrefix) {
  if (!input || typeof input !== 'object' || !input.blobId) {
    throw new TypeError(`Gallery ${kind} requires an object with blobId`);
  }
  return {
    id: typeof input.id === 'string' && input.id.trim() ? input.id.trim() : makeId(idPrefix),
    kind,
    title: typeof input.title === 'string' && input.title.trim() ? input.title.trim() : defaultTitle,
    blobId: String(input.blobId),
    thumbBlobId: String(input.thumbBlobId || input.blobId),
    mimeType: typeof input.mimeType === 'string' && input.mimeType ? input.mimeType : 'image/png',
    width: Number.isFinite(Number(input.width)) ? Math.max(0, Math.round(Number(input.width))) : 0,
    height: Number.isFinite(Number(input.height)) ? Math.max(0, Math.round(Number(input.height))) : 0,
    ratio: typeof input.ratio === 'string' && input.ratio.trim() ? input.ratio.trim() : '1:1',
    starred: Boolean(input.starred),
    tags: Array.isArray(input.tags) ? input.tags.map((t) => String(t).trim()).filter(Boolean) : [],
    createdAt: new Date().toISOString(),
  };
}

async function createInitialState() {
  const now = new Date().toISOString();
  const seedTemplates = await loadDefaultTemplates();

  return {
    version: STATE_VERSION,
    records: [
      {
        id: 'rec_default',
        title: '默认画室',
        origin: 'studio',
        callerConversationId: null,
        params: { ...DEFAULT_COMPOSER_PARAMS },
        viewport: { ...DEFAULT_VIEWPORT },
        nodes: [],
        canvasFilter: 'all',
        messages: [],
        annotationDraft: null,
        createdAt: now,
        updatedAt: now,
      },
    ],
    gallery: [],
    templates: seedTemplates.map((tpl) => {
      const promptTemplate = String(tpl.promptTemplate ?? '');
      const vars = Array.isArray(tpl.variables) && tpl.variables.length > 0
        ? tpl.variables.map(String)
        : extractTemplateVariables(promptTemplate);
      return {
        id: String(tpl.id || makeId('tpl')),
        name: String(tpl.name || '未命名模板'),
        description: String(tpl.description || ''),
        category: String(tpl.category || '通用'),
        promptTemplate,
        variables: vars,
        defaultParams: normalizeParams(tpl.defaultParams),
        skillIds: Array.isArray(tpl.skillIds) ? tpl.skillIds.map(String) : [],
        createdAt: now,
        updatedAt: now,
      };
    }),
  };
}

/**
 * Create the atomic persisted state store backed by `<dataRoot>/state.json`
 * with serialized write mutex to protect concurrent App + CLI mutations.
 *
 * @param {ReturnType<typeof resolveDataPaths>} [paths]
 */
export function createDrawStore(paths = resolveDataPaths()) {
  let stateCache = null;
  let lastDiskSignature = null;
  let lockChain = Promise.resolve();

  function withLock(fn) {
    const run = lockChain.then(fn, fn);
    lockChain = run.then(() => undefined, () => undefined);
    return run;
  }

  async function loadStateLocked() {
    await ensureDataDirs(paths);

    let stat = null;
    try {
      stat = await fs.stat(paths.stateFile);
    } catch (err) {
      if (!err || err.code !== 'ENOENT') throw err;
    }

    if (!stat) {
      const initial = await createInitialState();
      await atomicWriteFile(paths.stateFile, `${JSON.stringify(initial, null, 2)}\n`);
      const freshStat = await fs.stat(paths.stateFile);
      stateCache = initial;
      lastDiskSignature = `${freshStat.mtimeMs}:${freshStat.size}`;
      return stateCache;
    }

    const diskSignature = `${stat.mtimeMs}:${stat.size}`;
    if (stateCache && lastDiskSignature === diskSignature) return stateCache;

    const raw = await fs.readFile(paths.stateFile, 'utf8');
    let parsed;
    try {
      parsed = JSON.parse(raw);
    } catch (err) {
      throw new Error(`Corrupted draw state file at ${paths.stateFile}: ${err.message}`);
    }

    const seedTemplates = await loadDefaultTemplates();
    const deletedBuiltins = new Set(
      Array.isArray(parsed.deletedBuiltinTemplateIds)
        ? parsed.deletedBuiltinTemplateIds.map(String)
        : [],
    );
    const existingTemplates = Array.isArray(parsed.templates) ? [...parsed.templates] : [];
    const existingIds = new Set(existingTemplates.map((t) => t?.id).filter(Boolean));
    let seededNewBuiltins = false;
    const now = new Date().toISOString();
    for (const tpl of seedTemplates) {
      const id = String(tpl.id || '');
      if (!id || existingIds.has(id) || deletedBuiltins.has(id)) continue;
      const promptTemplate = String(tpl.promptTemplate ?? tpl.prompt ?? '');
      const vars = Array.isArray(tpl.variables) && tpl.variables.length > 0
        ? tpl.variables.map((v) => (typeof v === 'string' ? v : String(v?.key || ''))).filter(Boolean)
        : extractTemplateVariables(promptTemplate);
      existingTemplates.push({
        id,
        name: String(tpl.name || '未命名模板'),
        description: String(tpl.description ?? tpl.summary ?? ''),
        category: String(tpl.category || '通用'),
        promptTemplate,
        variables: vars,
        defaultParams: normalizeParams(
          tpl.defaultParams ?? {
            ratio: tpl.ratio,
            resolution: tpl.resolution,
            count: tpl.count,
            transparentBg: tpl.transparentBg,
          },
        ),
        skillIds: Array.isArray(tpl.skillIds) ? tpl.skillIds.map(String) : [],
        builtin: true,
        createdAt: now,
        updatedAt: now,
      });
      existingIds.add(id);
      seededNewBuiltins = true;
    }

    stateCache = {
      version: typeof parsed.version === 'number' ? parsed.version : STATE_VERSION,
      records: Array.isArray(parsed.records) ? parsed.records : [],
      gallery: Array.isArray(parsed.gallery) ? parsed.gallery : [],
      templates: existingTemplates,
      deletedBuiltinTemplateIds: Array.from(deletedBuiltins),
    };
    if (seededNewBuiltins) {
      await persistStateLocked(stateCache);
    } else {
      lastDiskSignature = diskSignature;
    }
    return stateCache;
  }

  async function persistStateLocked(state) {
    await atomicWriteFile(paths.stateFile, `${JSON.stringify(state, null, 2)}\n`);
    const stat = await fs.stat(paths.stateFile);
    stateCache = state;
    lastDiskSignature = `${stat.mtimeMs}:${stat.size}`;
  }

  const readState = (fn) => withLock(async () => fn(await loadStateLocked()));
  const mutateState = (fn) =>
    withLock(async () => {
      const state = await loadStateLocked();
      const result = await fn(state);
      await persistStateLocked(state);
      return result;
    });

  function findRecordOrThrow(state, recordId) {
    const record = state.records.find((r) => r.id === recordId);
    if (!record) throw notFoundError(`Drawing record not found: ${recordId}`);
    return record;
  }

  // ---------------------------------------------------------------------------
  // Records (`DrawingRecordSnapshot`)
  // ---------------------------------------------------------------------------

  const listRecords = (filter = {}) =>
    readState((state) => {
      let list = state.records;
      if (filter.origin === 'studio' || filter.origin === 'cli') {
        list = list.filter((r) => r.origin === filter.origin);
      }
      if (typeof filter.query === 'string' && filter.query.trim()) {
        const q = filter.query.trim().toLowerCase();
        list = list.filter((r) => (r.title || '').toLowerCase().includes(q));
      }
      const sorted = [...list].sort((a, b) => (b.updatedAt || '').localeCompare(a.updatedAt || ''));
      const limited = Number.isInteger(filter.limit) && filter.limit > 0 ? sorted.slice(0, filter.limit) : sorted;
      return structuredClone(limited);
    });

  const getRecord = (id) =>
    readState((state) => {
      const found = state.records.find((r) => r.id === id);
      return found ? structuredClone(found) : null;
    });

  const createRecord = (input = {}) =>
    mutateState((state) => {
      const now = new Date().toISOString();
      const id = typeof input.id === 'string' && input.id.trim() ? input.id.trim() : makeId('rec');
      if (state.records.some((r) => r.id === id)) {
        throw new Error(`Drawing record already exists: ${id}`);
      }
      const record = {
        id,
        title: typeof input.title === 'string' && input.title.trim() ? input.title.trim() : '未命名画室',
        origin: input.origin === 'cli' ? 'cli' : 'studio',
        callerConversationId:
          typeof input.callerConversationId === 'string' && input.callerConversationId.trim()
            ? input.callerConversationId.trim()
            : null,
        params: normalizeParams(input.params),
        viewport: normalizeViewport(input.viewport),
        nodes: Array.isArray(input.nodes) ? structuredClone(input.nodes) : [],
        canvasFilter: input.canvasFilter === 'starred' ? 'starred' : 'all',
        messages: Array.isArray(input.messages) ? structuredClone(input.messages) : [],
        annotationDraft: input.annotationDraft ? structuredClone(input.annotationDraft) : null,
        createdAt: now,
        updatedAt: now,
      };
      state.records.unshift(record);
      return structuredClone(record);
    });

  const saveRecordSnapshot = (recordIdOrSnapshot, maybePatch) =>
    mutateState((state) => {
      const isObj = recordIdOrSnapshot && typeof recordIdOrSnapshot === 'object';
      const recordId = isObj ? recordIdOrSnapshot.id : recordIdOrSnapshot;
      const patch = isObj ? recordIdOrSnapshot : maybePatch && typeof maybePatch === 'object' ? maybePatch : {};
      if (typeof recordId !== 'string' || !recordId.trim()) {
        throw new Error('saveRecordSnapshot requires a valid record id');
      }

      const record = findRecordOrThrow(state, recordId);
      if (typeof patch.title === 'string' && patch.title.trim()) record.title = patch.title.trim();
      if (patch.origin === 'studio' || patch.origin === 'cli') record.origin = patch.origin;
      if (patch.callerConversationId !== undefined) {
        record.callerConversationId =
          typeof patch.callerConversationId === 'string' && patch.callerConversationId.trim()
            ? patch.callerConversationId.trim()
            : null;
      }
      if (patch.params !== undefined) record.params = normalizeParams({ ...record.params, ...patch.params });
      if (patch.viewport !== undefined) record.viewport = normalizeViewport({ ...record.viewport, ...patch.viewport });
      if (Array.isArray(patch.nodes)) record.nodes = structuredClone(patch.nodes);
      if (patch.canvasFilter === 'all' || patch.canvasFilter === 'starred') record.canvasFilter = patch.canvasFilter;
      if (Array.isArray(patch.messages)) record.messages = structuredClone(patch.messages);
      if (patch.annotationDraft !== undefined) {
        record.annotationDraft = patch.annotationDraft ? structuredClone(patch.annotationDraft) : null;
      }
      record.updatedAt = new Date().toISOString();
      return structuredClone(record);
    });

  const appendMessage = (recordId, message) =>
    mutateState((state) => {
      const record = findRecordOrThrow(state, recordId);
      if (!message || typeof message !== 'object') {
        throw new TypeError('appendMessage expects a message object');
      }
      const now = new Date().toISOString();
      const entry = {
        ...structuredClone(message),
        id: typeof message.id === 'string' && message.id.trim() ? message.id.trim() : makeId('msg'),
        role: message.role === 'assistant' ? 'assistant' : message.role === 'system' ? 'system' : 'user',
        createdAt: typeof message.createdAt === 'string' && message.createdAt ? message.createdAt : now,
        text: typeof message.text === 'string' ? message.text : '',
      };
      record.messages.push(entry);
      record.updatedAt = now;
      return structuredClone(entry);
    });

  const updateMessage = (recordId, messageId, patch) =>
    mutateState((state) => {
      const record = findRecordOrThrow(state, recordId);
      const idx = record.messages.findIndex((m) => m.id === messageId);
      if (idx === -1) throw notFoundError(`Message not found: ${messageId} in record ${recordId}`);
      const current = record.messages[idx];
      const next = { ...current, ...structuredClone(patch), id: current.id, createdAt: current.createdAt };
      record.messages[idx] = next;
      record.updatedAt = new Date().toISOString();
      return structuredClone(next);
    });

  const addCanvasNode = (recordId, node) =>
    mutateState((state) => {
      const record = findRecordOrThrow(state, recordId);
      if (!node || typeof node !== 'object' || !node.imageId) {
        throw new TypeError('addCanvasNode requires an object with imageId');
      }
      const width = Number.isFinite(Number(node.width)) && Number(node.width) > 0 ? Number(node.width) : 320;
      const height = Number.isFinite(Number(node.height)) && Number(node.height) > 0 ? Number(node.height) : 240;
      const slot = computeNextCanvasSlot(record.nodes, width, height);
      const entry = {
        nodeId: typeof node.nodeId === 'string' && node.nodeId.trim() ? node.nodeId.trim() : makeId('node'),
        imageId: String(node.imageId),
        x: Number.isFinite(Number(node.x)) ? Number(node.x) : slot.x,
        y: Number.isFinite(Number(node.y)) ? Number(node.y) : slot.y,
        width,
        height,
        ...(node.batchId ? { batchId: String(node.batchId) } : {}),
        ...(typeof node.hidden === 'boolean' ? { hidden: node.hidden } : {}),
      };
      record.nodes.push(entry);
      record.updatedAt = new Date().toISOString();
      return structuredClone(entry);
    });

  const updateCanvasNode = (recordId, nodeId, patch) =>
    mutateState((state) => {
      const record = findRecordOrThrow(state, recordId);
      const node = record.nodes.find((n) => n.nodeId === nodeId);
      if (!node) throw notFoundError(`Canvas node not found: ${nodeId} in record ${recordId}`);
      if (Number.isFinite(Number(patch?.x))) node.x = Number(patch.x);
      if (Number.isFinite(Number(patch?.y))) node.y = Number(patch.y);
      if (Number.isFinite(Number(patch?.width)) && Number(patch.width) > 0) node.width = Number(patch.width);
      if (Number.isFinite(Number(patch?.height)) && Number(patch.height) > 0) node.height = Number(patch.height);
      if (typeof patch?.hidden === 'boolean') node.hidden = patch.hidden;
      if (typeof patch?.batchId === 'string') node.batchId = patch.batchId;
      record.updatedAt = new Date().toISOString();
      return structuredClone(node);
    });

  const removeCanvasNode = (recordId, nodeId) =>
    withLock(async () => {
      const state = await loadStateLocked();
      const record = findRecordOrThrow(state, recordId);
      const before = record.nodes.length;
      record.nodes = record.nodes.filter((n) => n.nodeId !== nodeId);
      if (record.nodes.length === before) return { removed: false };
      record.updatedAt = new Date().toISOString();
      await persistStateLocked(state);
      return { removed: true };
    });

  const updateViewport = (recordId, viewport) =>
    mutateState((state) => {
      const record = findRecordOrThrow(state, recordId);
      record.viewport = normalizeViewport({ ...record.viewport, ...viewport });
      record.updatedAt = new Date().toISOString();
      return structuredClone(record.viewport);
    });

  const renameRecord = (recordId, title) =>
    mutateState((state) => {
      const record = findRecordOrThrow(state, recordId);
      const nextTitle = typeof title === 'string' ? title.trim() : '';
      if (!nextTitle) throw new Error('Record title must be a non-empty string');
      record.title = nextTitle;
      record.updatedAt = new Date().toISOString();
      return structuredClone(record);
    });

  const deleteRecord = (recordId) =>
    withLock(async () => {
      const state = await loadStateLocked();
      const before = state.records.length;
      state.records = state.records.filter((r) => r.id !== recordId);
      if (state.records.length === before) return { deleted: false };
      await persistStateLocked(state);
      return { deleted: true };
    });

  // ---------------------------------------------------------------------------
  // Gallery (`GalleryItem`, strictly split `kind: 'asset' | 'output'`)
  // ---------------------------------------------------------------------------

  const listGallery = (filter = {}) =>
    readState((state) => {
      let items = state.gallery;
      const kindFilter = normalizeGalleryKindFilter(filter.kind);
      if (kindFilter) items = items.filter((item) => item.kind === kindFilter);
      if (typeof filter.recordId === 'string' && filter.recordId.trim()) {
        const rid = filter.recordId.trim();
        items = items.filter((item) => item.provenance?.recordId === rid);
      }
      if (filter.starredOnly) items = items.filter((item) => item.starred === true);
      if (typeof filter.query === 'string' && filter.query.trim()) {
        const q = filter.query.trim().toLowerCase();
        items = items.filter(
          (item) =>
            (item.title || '').toLowerCase().includes(q) ||
            (Array.isArray(item.tags) && item.tags.some((t) => String(t).toLowerCase().includes(q))) ||
            Boolean(item.provenance?.prompt && item.provenance.prompt.toLowerCase().includes(q)) ||
            Boolean(item.provenance?.modelId && item.provenance.modelId.toLowerCase().includes(q))
        );
      }
      const sorted = [...items].sort((a, b) => (b.createdAt || '').localeCompare(a.createdAt || ''));
      const limited = Number.isInteger(filter.limit) && filter.limit > 0 ? sorted.slice(0, filter.limit) : sorted;
      return structuredClone(limited);
    });

  const getGalleryItem = (id) =>
    readState((state) => {
      const found = state.gallery.find((item) => item.id === id);
      return found ? structuredClone(found) : null;
    });

  const addAsset = (input) =>
    mutateState((state) => {
      const item = buildBaseGalleryItem(input, 'asset', '未命名素材', 'asset');
      state.gallery.unshift(item);
      return structuredClone(item);
    });

  const addOutput = (input) =>
    mutateState((state) => {
      const base = buildBaseGalleryItem(input, 'output', '生成产物', 'out');
      const rawProv = input.provenance && typeof input.provenance === 'object' ? input.provenance : {};
      const item = {
        ...base,
        provenance: {
          recordId: String(rawProv.recordId || ''),
          messageId: String(rawProv.messageId || ''),
          ...(rawProv.parentImageId ? { parentImageId: String(rawProv.parentImageId) } : {}),
          profileId: String(rawProv.profileId || ''),
          modelId: String(rawProv.modelId || ''),
          prompt: String(rawProv.prompt || ''),
          skillIds: Array.isArray(rawProv.skillIds) ? rawProv.skillIds.map(String) : [],
          resolution:
            rawProv.resolution === '1K' || rawProv.resolution === '2K' || rawProv.resolution === '4K'
              ? rawProv.resolution
              : '2K',
          ...(rawProv.seed !== undefined && rawProv.seed !== null ? { seed: Number(rawProv.seed) } : {}),
        },
      };
      state.gallery.unshift(item);
      return structuredClone(item);
    });

  const promoteOutputToAsset = (outputId) =>
    mutateState((state) => {
      const source = state.gallery.find((item) => item.id === outputId);
      if (!source) throw notFoundError(`Gallery item not found: ${outputId}`);
      if (source.kind !== 'output') {
        throw new Error(`Gallery item "${outputId}" is already kind="${source.kind}", expected "output"`);
      }
      const tags = Array.from(new Set([...(Array.isArray(source.tags) ? source.tags : []), 'from-output']));
      const asset = {
        id: makeId('asset'),
        kind: 'asset',
        title: source.title,
        blobId: source.blobId,
        thumbBlobId: source.thumbBlobId || source.blobId,
        mimeType: source.mimeType,
        width: source.width,
        height: source.height,
        ratio: source.ratio,
        starred: false,
        tags,
        createdAt: new Date().toISOString(),
      };
      state.gallery.unshift(asset);
      return structuredClone(asset);
    });

  const toggleStar = (imageId) =>
    mutateState((state) => {
      const item = state.gallery.find((g) => g.id === imageId);
      if (!item) throw notFoundError(`Gallery item not found: ${imageId}`);
      item.starred = !item.starred;
      return structuredClone(item);
    });

  const deleteGalleryItem = (id) =>
    withLock(async () => {
      const state = await loadStateLocked();
      const before = state.gallery.length;
      state.gallery = state.gallery.filter((g) => g.id !== id);
      if (state.gallery.length === before) return { deleted: false };
      await persistStateLocked(state);
      return { deleted: true };
    });

  // ---------------------------------------------------------------------------
  // Templates (`DrawingTemplate`)
  // ---------------------------------------------------------------------------

  const listTemplates = (filter = {}) =>
    readState((state) => {
      let list = state.templates;
      if (typeof filter.category === 'string' && filter.category.trim()) {
        list = list.filter((t) => t.category === filter.category.trim());
      }
      const sorted = [...list].sort((a, b) => (b.updatedAt || '').localeCompare(a.updatedAt || ''));
      return structuredClone(sorted);
    });

  const getTemplate = (id) =>
    readState((state) => {
      const found = state.templates.find((t) => t.id === id);
      return found ? structuredClone(found) : null;
    });

  const saveTemplate = (tpl) =>
    mutateState((state) => {
      if (!tpl || typeof tpl !== 'object') throw new TypeError('saveTemplate expects a template object');
      const name = typeof tpl.name === 'string' ? tpl.name.trim() : '';
      const promptTemplate = typeof tpl.promptTemplate === 'string' ? tpl.promptTemplate.trim() : '';
      if (!name) throw new Error('Template name must be a non-empty string');
      if (!promptTemplate) throw new Error('Template promptTemplate must be a non-empty string');

      const now = new Date().toISOString();
      const id = typeof tpl.id === 'string' && tpl.id.trim() ? tpl.id.trim() : makeId('tpl');
      const variables = Array.isArray(tpl.variables) && tpl.variables.length > 0
        ? Array.from(new Set(tpl.variables.map((v) => String(v).trim()).filter(Boolean)))
        : extractTemplateVariables(promptTemplate);

      const existingIdx = state.templates.findIndex((t) => t.id === id);
      const record = {
        id,
        name,
        description: typeof tpl.description === 'string' ? tpl.description.trim() : '',
        category: typeof tpl.category === 'string' && tpl.category.trim() ? tpl.category.trim() : '通用',
        promptTemplate,
        variables,
        defaultParams: normalizeParams(tpl.defaultParams),
        skillIds: Array.isArray(tpl.skillIds)
          ? Array.from(new Set(tpl.skillIds.map((s) => String(s).trim()).filter(Boolean)))
          : [],
        ...(typeof tpl.previewImageUrl === 'string' && tpl.previewImageUrl.trim()
          ? { previewImageUrl: tpl.previewImageUrl.trim() }
          : existingIdx >= 0 && state.templates[existingIdx].previewImageUrl
            ? { previewImageUrl: state.templates[existingIdx].previewImageUrl }
            : {}),
        createdAt: existingIdx >= 0 ? state.templates[existingIdx].createdAt : now,
        updatedAt: now,
      };

      if (existingIdx >= 0) state.templates[existingIdx] = record;
      else state.templates.unshift(record);
      return structuredClone(record);
    });

  const deleteTemplate = (id) =>
    withLock(async () => {
      const state = await loadStateLocked();
      const target = state.templates.find((t) => t.id === id);
      const before = state.templates.length;
      state.templates = state.templates.filter((t) => t.id !== id);
      if (state.templates.length === before) return { deleted: false };
      if (target?.builtin || String(id).startsWith('tpl-')) {
        const set = new Set(Array.isArray(state.deletedBuiltinTemplateIds) ? state.deletedBuiltinTemplateIds : []);
        set.add(id);
        state.deletedBuiltinTemplateIds = Array.from(set);
      }
      await persistStateLocked(state);
      return { deleted: true };
    });

  return Object.freeze({
    listRecords,
    getRecord,
    createRecord,
    saveRecordSnapshot,
    appendMessage,
    updateMessage,
    addCanvasNode,
    updateCanvasNode,
    removeCanvasNode,
    updateViewport,
    renameRecord,
    deleteRecord,
    listGallery,
    getGalleryItem,
    addAsset,
    addOutput,
    promoteOutputToAsset,
    toggleStar,
    deleteGalleryItem,
    listTemplates,
    getTemplate,
    saveTemplate,
    deleteTemplate,
  });
}
