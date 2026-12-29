/**
 * Dimo AI Draw (`dimo.draw`) Worker Controller, App RPC & CLI Subagent Dispatcher.
 * Pure ESM (.mjs) using only Node built-ins, `@dimoai/plugin-sdk/worker`, and plugin-local modules.
 */

import crypto from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import { definePluginWorker } from '@dimoai/plugin-sdk/worker';
import {
  DEFAULT_COMPOSER_PARAMS, DEFAULT_DRAW_CONFIG, DEFAULT_TEMPLATES,
  computeGridNodePosition, interpolateTemplatePrompt, normalizeDrawConfig,
} from '../shared/contracts.mjs';
import { validateAnnotations } from './imaging/annotations.mjs';
import { clampConcurrency, runBoundedBatch } from './imaging/batchQueue.mjs';
import {
  PROVIDER_PRESETS, buildEffectivePrompt, executeImageGeneration,
  resolveDimensions, resolveProfileApiKey, testProviderConnection, validateProviderProfiles,
} from './providers/index.mjs';
import { createBlobStore, sniffImageMimeType } from './storage/blobStore.mjs';
import { createDrawStore } from './storage/drawStore.mjs';
import { atomicWriteFile, ensureDataDirs, resolveDataPaths } from './storage/paths.mjs';
import { createPrivateSkillsStore } from './storage/privateSkillsStore.mjs';

export const NO_PROVIDER_CONFIGURED_MESSAGE =
  '请先在「绘图工坊」设置页配置至少一个生图模型服务商';

const LOCAL_PROTOCOLS = new Set(['comfyui-local', 'sd-webui-local', 'mock-demo']);
const BUILTIN_TEMPLATE_MAP = new Map(DEFAULT_TEMPLATES.map((t) => [t.id, t]));
const MIME_TO_EXT = Object.freeze({
  'image/png': 'png', 'image/jpeg': 'jpg', 'image/webp': 'webp', 'image/svg+xml': 'svg', 'image/gif': 'gif',
});

const asObj = (v) => (v && typeof v === 'object' && !Array.isArray(v) ? v : {});
const makeId = (p) => `${p}_${Date.now().toString(36)}_${crypto.randomBytes(4).toString('hex')}`;
const createCodedError = (code, message, extra = {}) => Object.assign(new Error(message), { code, ...extra });

function parseMaybeJson(value, fieldName) {
  if (value === undefined || value === null || value === '') return undefined;
  if (typeof value !== 'string') return value;
  try { return JSON.parse(value); } catch (err) {
    throw createCodedError('INVALID_JSON', `Invalid JSON for ${fieldName}: ${err.message}`);
  }
}

function deriveRecordTitle(prompt, origin, explicitTitle) {
  if (typeof explicitTitle === 'string' && explicitTitle.trim()) return explicitTitle.trim();
  const clean = String(prompt ?? '').replace(/\s+/g, ' ').trim();
  const slice = clean.length > 28 ? `${clean.slice(0, 28)}…` : clean;
  return origin === 'cli' ? (slice ? `CLI · ${slice}` : 'CLI · AI 绘图') : (slice || '未命名画室');
}

function stripSecretsFromProfile(profile) {
  if (!profile || typeof profile !== 'object' || Array.isArray(profile)) return profile;
  const { apiKey: _a, rawApiKey: _r, token: _t, ...rest } = profile;
  return { ...rest, models: Array.isArray(rest.models) ? rest.models.map((m) => ({ ...m })) : [] };
}

function sanitizeConfigForPersistence(raw) {
  const normalized = normalizeDrawConfig(raw);
  return { ...normalized, providerProfiles: normalized.providerProfiles.map(stripSecretsFromProfile) };
}

function normalizeSkillOut(skill) {
  if (!skill || typeof skill !== 'object') return null;
  const rule = String(skill.rule ?? skill.rules ?? '').trim();
  return { ...skill, rule, rules: rule };
}

function hydrateTemplate(tpl) {
  if (!tpl || typeof tpl !== 'object') return null;
  const builtin = BUILTIN_TEMPLATE_MAP.get(tpl.id);
  const promptTemplate = (typeof tpl.promptTemplate === 'string' && tpl.promptTemplate.trim())
    || (typeof tpl.prompt === 'string' && tpl.prompt.trim()) || builtin?.prompt || '';
  const description = (typeof tpl.description === 'string' && tpl.description.trim())
    || (typeof tpl.summary === 'string' && tpl.summary.trim()) || builtin?.summary || '';
  const rawVars = Array.isArray(tpl.variables) ? tpl.variables : [];
  const variables = rawVars.length > 0 && !rawVars.some((v) => v === '[object Object]')
    ? rawVars.map((v) => (typeof v === 'string' ? v.trim() : typeof v?.key === 'string' ? v.key.trim() : '')).filter(Boolean)
    : builtin?.variables?.map((v) => v.key) ?? [];
  const defaultParams = {
    ...DEFAULT_COMPOSER_PARAMS,
    ...(builtin ? { ratio: builtin.ratio, resolution: builtin.resolution, count: builtin.count, transparentBg: Boolean(builtin.transparentBg) } : {}),
    ...asObj(tpl.defaultParams),
  };
  const skillIds = Array.isArray(tpl.skillIds) && tpl.skillIds.length > 0 ? [...tpl.skillIds] : [...(builtin?.skillIds ?? [])];
  return {
    ...tpl, promptTemplate, prompt: promptTemplate, description, summary: description, variables,
    ...(builtin?.variables ? { variableDefs: builtin.variables.map((v) => ({ ...v })) } : {}),
    defaultParams, ratio: defaultParams.ratio, resolution: defaultParams.resolution,
    count: defaultParams.count, transparentBg: Boolean(defaultParams.transparentBg),
    skillIds, builtin: Boolean(tpl.builtin ?? builtin?.builtin),
  };
}

function computeCanvasCardSize(width, height, ratio) {
  let w = Number(width) || 0;
  let h = Number(height) || 0;
  if (w <= 0 || h <= 0) ({ width: w, height: h } = resolveDimensions(ratio || '16:9', '1K'));
  const aspect = w / h;
  return aspect >= 1
    ? { width: 320, height: Math.max(160, Math.min(320, Math.round(320 / aspect))) }
    : { width: Math.max(200, Math.min(320, Math.round(360 * aspect))), height: 360 };
}

const CANVAS_CARD_GAP_X = 20;
const CANVAS_CARD_GAP_Y = 24;
const CANVAS_ROW_WRAP_COUNT = 4;

function rectsOverlap(a, b, pad = 10) {
  return (
    a.x < b.x + b.width + pad &&
    a.x + a.width + pad > b.x &&
    a.y < b.y + b.height + pad &&
    a.y + a.height + pad > b.y
  );
}

function allocateAdjacentNodePosition(existingNodes, cardSize) {
  if (!Array.isArray(existingNodes) || existingNodes.length === 0) {
    return { x: 64, y: 64 };
  }
  const normalized = existingNodes.map((n) => ({
    x: Number(n.x) || 0,
    y: Number(n.y) || 0,
    width: Math.max(120, Number(n.width) || 240),
    height: Math.max(120, Number(n.height) || 240),
  }));

  const last = normalized[normalized.length - 1];
  const rowTolerance = 48;
  const sameRow = normalized.filter((n) => Math.abs(n.y - last.y) <= rowTolerance);

  const candidates = [];
  if (sameRow.length < CANVAS_ROW_WRAP_COUNT) {
    const rightMost = sameRow.reduce((acc, n) => Math.max(acc, n.x + n.width), last.x + last.width);
    candidates.push({ x: Math.round(rightMost + CANVAS_CARD_GAP_X), y: Math.round(last.y) });
  }
  const rowMinX = Math.min(...sameRow.map((n) => n.x));
  const rowMaxBottom = Math.max(...sameRow.map((n) => n.y + n.height));
  candidates.push({ x: Math.round(rowMinX), y: Math.round(rowMaxBottom + CANVAS_CARD_GAP_Y) });

  for (const cand of candidates) {
    const box = { x: cand.x, y: cand.y, width: cardSize.width, height: cardSize.height };
    if (!normalized.some((n) => rectsOverlap(box, n))) {
      return cand;
    }
  }

  // Fallback: place to the right of the rightmost node on the canvas
  const globalMaxRight = Math.max(...normalized.map((n) => n.x + n.width));
  return { x: Math.round(globalMaxRight + CANVAS_CARD_GAP_X), y: Math.round(last.y) };
}

function sliceActiveContextMessages(messages) {
  const list = Array.isArray(messages) ? messages : [];
  let resetIdx = -1;
  for (let i = list.length - 1; i >= 0; i -= 1) {
    if (list[i]?.role === 'system' && list[i]?.kind === 'context-reset') {
      resetIdx = i;
      break;
    }
  }
  return resetIdx >= 0 ? list.slice(resetIdx + 1) : list;
}

function resolveBlobDiskPath(paths, blobId) {
  if (typeof blobId !== 'string' || !blobId) return '';
  const clean = blobId.startsWith('sha256:') ? blobId.slice(7) : blobId;
  return clean.length >= 2 ? path.join(paths.sha256Dir, clean.slice(0, 2), clean) : '';
}

function buildIndexedExportPath(exportPath, index, total) {
  if (total <= 1) return exportPath;
  const p = path.parse(exportPath);
  return path.join(p.dir, `${p.name}-${index + 1}${p.ext || '.png'}`);
}

function buildBatchExportPath(exportDir, itemIndex, subIndex, subTotal, mimeType) {
  const ext = MIME_TO_EXT[mimeType] || 'png';
  return path.join(exportDir, `batch-${String(itemIndex + 1).padStart(2, '0')}${subTotal > 1 ? `-${subIndex + 1}` : ''}.${ext}`);
}

function validateAndNormalizeAnnotations(annotations) {
  if (!Array.isArray(annotations) || annotations.length === 0) return [];
  const check = validateAnnotations(annotations);
  if (!check.valid) {
    throw createCodedError(
      'INVALID_ANNOTATIONS',
      `Invalid annotations (${check.errors.length} issue(s)): ${check.errors[0]?.message || 'validation failed'}`,
      { errors: check.errors },
    );
  }
  return check.annotations;
}

function normalizeGenerationParams(params = {}) {
  const src = asObj(params);
  const seed = src.seed === null || src.seed === undefined || src.seed === ''
    ? undefined
    : Number.isFinite(Number(src.seed)) ? Math.floor(Number(src.seed)) : undefined;
  return {
    profileId: String(src.profileId || '').trim(),
    modelId: String(src.modelId || '').trim(),
    ratio: typeof src.ratio === 'string' && src.ratio.trim() ? src.ratio.trim() : '16:9',
    resolution: src.resolution === '1K' || src.resolution === '2K' || src.resolution === '4K' ? src.resolution : '2K',
    count: Math.min(8, Math.max(1, Math.floor(Number(src.count) || 1))),
    transparentBg: Boolean(src.transparentBg),
    seed,
    editStrength: Number.isFinite(Number(src.editStrength)) ? Math.min(1, Math.max(0.1, Number(src.editStrength))) : 0.75,
    negativePrompt: typeof src.negativePrompt === 'string' ? src.negativePrompt.trim() : '',
  };
}

function modelMatchesMode(model, mode) {
  const caps = model?.capabilities || {};
  if (mode === 'inpaint' || mode === 'edit') return Boolean(caps.maskInpaint || caps.imageEdit);
  if (mode === 'upscale') return Boolean(caps.upscale);
  return caps.textToImage !== false;
}

function pickModelOnProfile(profile, requestedModelId, mode) {
  const all = (Array.isArray(profile?.models) ? profile.models : []).filter(Boolean);
  if (all.length === 0) return null;
  const enabled = all.filter((m) => m.enabled !== false);
  const pool = enabled.length > 0 ? enabled : all;
  if (requestedModelId) {
    const exact = pool.find((m) => m.id === requestedModelId);
    if (exact) return exact;
  }
  return pool.find((m) => modelMatchesMode(m, mode)) ?? pool[0];
}

function derivePriorityDefaults(profiles) {
  const enabledProfiles = (Array.isArray(profiles) ? profiles : []).filter((p) => p && p.enabled !== false);
  const pickForMode = (mode) => {
    for (const p of enabledProfiles) {
      const m = (p.models || []).find((x) => x && x.enabled !== false && modelMatchesMode(x, mode));
      if (m) return { profileId: p.id, modelId: m.id };
    }
    for (const p of enabledProfiles) {
      const m = (p.models || []).find((x) => x && x.enabled !== false) ?? (p.models || [])[0];
      if (m) return { profileId: p.id, modelId: m.id };
    }
    return { profileId: '', modelId: '' };
  };
  const gen = pickForMode('generate');
  const edit = pickForMode('edit');
  const upscale = pickForMode('upscale');
  return {
    defaultGenerateProfileId: gen.profileId,
    defaultGenerateModelId: gen.modelId,
    defaultEditProfileId: edit.profileId,
    defaultEditModelId: edit.modelId,
    defaultUpscaleProfileId: upscale.profileId,
    defaultUpscaleModelId: upscale.modelId,
  };
}

function resolveProviderAndModel(config, mode = 'generate', requestedProfileId = '', requestedModelId = '') {
  const profiles = (Array.isArray(config?.providerProfiles) ? config.providerProfiles : []).filter((p) => p && p.enabled !== false);
  if (profiles.length === 0) throw createCodedError('NO_PROVIDER_CONFIGURED', NO_PROVIDER_CONFIGURED_MESSAGE);

  const tryPair = (pid, mid) => {
    const cleanPid = String(pid || '').trim();
    const cleanMid = String(mid || '').trim();
    if (cleanPid) {
      const found = profiles.find((p) => p.id === cleanPid);
      const model = found ? pickModelOnProfile(found, cleanMid, mode) : null;
      if (found && model) return { profile: found, model };
    } else if (cleanMid) {
      for (const p of profiles) {
        const exact = (p.models || []).find((m) => m && m.enabled !== false && m.id === cleanMid);
        if (exact) return { profile: p, model: exact };
      }
    }
    return null;
  };

  // 1. Honor explicit requested profile/model (e.g. Studio header selection or CLI --profile/--model)
  const explicit = tryPair(requestedProfileId, requestedModelId);
  if (explicit) return explicit;

  // 2. Otherwise strictly follow ordered providerProfiles priority (first enabled provider = default)
  const firstProfile = profiles[0];
  const firstMatch = pickModelOnProfile(firstProfile, '', mode);
  if (firstMatch) return { profile: firstProfile, model: firstMatch };

  for (const p of profiles) {
    const matched = pickModelOnProfile(p, '', mode);
    if (matched) return { profile: p, model: matched };
  }
  throw createCodedError('NO_PROVIDER_CONFIGURED', NO_PROVIDER_CONFIGURED_MESSAGE);
}

/** Secure API key store: tries Host `secrets` capability + `0600` local fallback `<dataRoot>/.secrets.json`. */
function createSecretsManager(paths, hostClient) {
  const secretsFile = path.join(paths.root, '.secrets.json');
  let lock = Promise.resolve();
  const withLock = (fn) => { const n = lock.then(fn, fn); lock = n.then(() => undefined, () => undefined); return n; };
  const readLocal = async () => { try { return asObj(JSON.parse(await fs.readFile(secretsFile, 'utf8'))); } catch { return {}; } };
  const writeLocal = async (map) => {
    await ensureDataDirs(paths);
    await atomicWriteFile(secretsFile, `${JSON.stringify(map, null, 2)}\n`, { mode: 0o600 });
    try { await fs.chmod(secretsFile, 0o600); } catch { /* Windows no-op */ }
  };
  const callHost = async (op, payload) => {
    if (!hostClient || typeof hostClient.call !== 'function') return null;
    try { return await hostClient.call('secrets', op, payload); } catch { return null; }
  };

  return Object.freeze({
    async get(name) {
      const key = String(name ?? '').trim();
      if (!key) return '';
      const hostRes = await callHost('get', { name: key });
      const hostVal = typeof hostRes === 'string' ? hostRes : typeof hostRes?.value === 'string' ? hostRes.value : '';
      if (hostVal.trim()) return hostVal.trim();
      const localVal = (await readLocal())[key];
      return typeof localVal === 'string' ? localVal.trim() : '';
    },
    async put(name, value) {
      const key = String(name ?? '').trim();
      const val = String(value ?? '').trim();
      if (!key) return;
      await callHost('put', { name: key, value: val });
      await withLock(async () => {
        const map = await readLocal();
        if (val) map[key] = val; else delete map[key];
        await writeLocal(map);
      });
    },
    async delete(name) {
      const key = String(name ?? '').trim();
      if (!key) return;
      await callHost('delete', { name: key });
      await withLock(async () => {
        const map = await readLocal();
        if (Object.prototype.hasOwnProperty.call(map, key)) { delete map[key]; await writeLocal(map); }
      });
    },
  });
}

/**
 * Create the complete `dimo.draw` worker controller with injectable dependencies
 * for deterministic unit tests and stdio worker execution.
 */
export function createDrawWorkerController(options = {}) {
  const paths = resolveDataPaths(options.dataRoot);
  const fetchImpl = options.fetchImpl ?? globalThis.fetch;
  const hostClient = options.hostClient ?? null;
  const env = options.env ?? process.env;

  const blobStore = createBlobStore(paths);
  const drawStore = createDrawStore(paths);
  const privateSkillsStore = createPrivateSkillsStore(paths);
  const secrets = createSecretsManager(paths, hostClient);

  const configFile = path.join(paths.root, 'config.json');
  let packageDefaultsCache = null;

  async function loadPackageDefaults() {
    if (packageDefaultsCache) return packageDefaultsCache;
    try {
      packageDefaultsCache = normalizeDrawConfig(JSON.parse(await fs.readFile(new URL('../config.json', import.meta.url), 'utf8')));
    } catch {
      packageDefaultsCache = normalizeDrawConfig(DEFAULT_DRAW_CONFIG);
    }
    return packageDefaultsCache;
  }

  async function loadConfig() {
    const pkgDefaults = await loadPackageDefaults();
    let hostSettings = null;
    if (hostClient && typeof hostClient.call === 'function') {
      try {
        const rawHost = await hostClient.call('storage', 'settings.get', null);
        if (rawHost && typeof rawHost === 'object' && !Array.isArray(rawHost) && Object.keys(rawHost).length > 0) hostSettings = rawHost;
      } catch { /* ignore */ }
    }
    let localConfig = null;
    try { localConfig = JSON.parse(await fs.readFile(configFile, 'utf8')); } catch { /* ignore */ }
    return sanitizeConfigForPersistence({ ...pkgDefaults, ...(hostSettings || {}), ...(localConfig || {}) });
  }

  async function persistConfig(sanitized) {
    await ensureDataDirs(paths);
    await atomicWriteFile(configFile, `${JSON.stringify(sanitized, null, 2)}\n`);
    if (hostClient && typeof hostClient.call === 'function') {
      try { await hostClient.call('storage', 'settings.put', { value: sanitized }); } catch { /* non-fatal */ }
    }
  }

  async function emitHostEvent(topic, payload) {
    if (!hostClient || typeof hostClient.call !== 'function') return;
    try { await hostClient.call('events', 'emit', { topic, payload }); } catch { /* best-effort */ }
  }

  async function buildSecretStatus(profiles) {
    const status = {};
    for (const profile of Array.isArray(profiles) ? profiles : []) {
      if (!profile?.id) continue;
      const isLocal = LOCAL_PROTOCOLS.has(profile.protocol) || profile.authType === 'none';
      const secretRef = typeof profile.secretRef === 'string' ? profile.secretRef.trim() : '';
      const storedVal = secretRef ? await secrets.get(secretRef) : '';
      const resolvedVal = storedVal || (await resolveProfileApiKey({ ...profile, apiKey: '' }, secrets, env));
      status[profile.id] = {
        configured: isLocal || Boolean(resolvedVal),
        source: isLocal ? 'local' : storedVal ? 'secret' : resolvedVal ? 'env' : 'none',
        secretRef,
      };
    }
    return status;
  }

  async function attachDataUrl(item) {
    if (!item) return null;
    try { return { ...item, dataUrl: await blobStore.readDataUrl(item.blobId) }; } catch { return { ...item, dataUrl: '' }; }
  }

  async function buildImageMapForRecord(record, extraItems = []) {
    const ids = new Set();
    for (const n of record?.nodes || []) if (n?.imageId) ids.add(n.imageId);
    for (const m of record?.messages || []) {
      for (const a of m?.attachments || []) if (a?.imageId) ids.add(a.imageId);
      for (const it of m?.outputContainer?.items || []) if (it?.imageId) ids.add(it.imageId);
    }
    for (const out of await drawStore.listGallery({ kind: 'output', recordId: record.id })) ids.add(out.id);
    for (const it of extraItems) if (it?.id) ids.add(it.id);

    const map = {};
    await Promise.all([...ids].map(async (id) => {
      const item = await drawStore.getGalleryItem(id);
      if (item) map[id] = await attachDataUrl(item);
    }));
    return map;
  }

  const readBlobForProvider = async (blobId) => {
    const { buffer, mimeType } = await blobStore.readBuffer(blobId);
    return { bytes: buffer, mimeType };
  };

  async function ingestBinarySource(source) {
    if (!source) return null;
    const obj = typeof source === 'string' ? { ref: source.trim() } : asObj(source);
    const meta = { kind: obj.kind, role: obj.role };
    const inline = (typeof obj.dataUrl === 'string' && obj.dataUrl.trim())
      || (typeof obj.base64 === 'string' && obj.base64.trim())
      || (typeof obj.ref === 'string' && obj.ref.startsWith('data:') ? obj.ref : '');
    if (inline) {
      const stored = await blobStore.putBase64(inline, obj.mimeType);
      return { ...meta, imageId: obj.imageId, blobId: stored.blobId, mimeType: stored.mimeType, width: stored.width, height: stored.height, label: obj.label || obj.title || '参考图' };
    }
    const candidateId = (typeof obj.imageId === 'string' && obj.imageId.trim()) || (typeof obj.ref === 'string' ? obj.ref : '');
    if (candidateId) {
      const g = await drawStore.getGalleryItem(candidateId);
      if (g) return { ...meta, imageId: g.id, blobId: g.blobId, mimeType: g.mimeType, width: g.width, height: g.height, label: obj.label || g.title };
    }
    const filePath = (typeof obj.filePath === 'string' && obj.filePath.trim()) || (typeof obj.ref === 'string' && obj.ref ? obj.ref : '');
    if (filePath) {
      const absPath = path.resolve(filePath);
      const buffer = await fs.readFile(absPath);
      const stored = await blobStore.putBuffer(buffer, obj.mimeType || sniffImageMimeType(buffer) || 'image/png');
      return { ...meta, blobId: stored.blobId, mimeType: stored.mimeType, width: stored.width, height: stored.height, label: obj.label || obj.title || path.basename(absPath) };
    }
    if (typeof obj.blobId === 'string' && obj.blobId.trim()) {
      return { ...meta, imageId: obj.imageId, blobId: obj.blobId.trim(), mimeType: obj.mimeType || 'image/png', label: obj.label || '参考图' };
    }
    return null;
  }

  const formatCliImage = (item, exportedPath = null) => ({
    imageId: item.id, blobId: item.blobId, blobPath: resolveBlobDiskPath(paths, item.blobId),
    exportedPath: exportedPath || null, mimeType: item.mimeType, width: item.width, height: item.height,
    ratio: item.ratio, model: item.provenance?.modelId || '', profileId: item.provenance?.profileId || '',
    seed: item.provenance?.seed ?? null,
  });

  const formatCliGalleryItem = (item) => ({ ...item, blobPath: resolveBlobDiskPath(paths, item.blobId) });

  async function ensureRecord({ recordId, title, origin, callerConversationId, params }) {
    if (typeof recordId === 'string' && recordId.trim()) {
      const found = await drawStore.getRecord(recordId.trim());
      if (!found) throw createCodedError('NOT_FOUND', `Drawing record not found: ${recordId}`);
      return found;
    }
    return drawStore.createRecord({ title, origin, callerConversationId: callerConversationId || null, params });
  }

  async function placeOutputsOnCanvas(recordId, existingNodes, outputs, batchId) {
    const currentNodes = [...(existingNodes || [])];
    for (const out of outputs) {
      const cardSize = computeCanvasCardSize(out.width, out.height, out.ratio);
      const pos = allocateAdjacentNodePosition(currentNodes, cardSize);
      currentNodes.push(await drawStore.addCanvasNode(recordId, {
        imageId: out.id, x: pos.x, y: pos.y, width: cardSize.width, height: cardSize.height, batchId,
      }));
    }
    return currentNodes;
  }

  async function extractConversationContext(record, hasExplicitAttachments) {
    const active = sliceActiveContextMessages(record?.messages);
    if (active.length === 0) {
      return { historyLines: [], carriedAttachments: [] };
    }

    const userTurns = active.filter((m) => m?.role === 'user' && typeof m.text === 'string' && m.text.trim());
    const recentUserTurns = userTurns.slice(-8);
    const historyLines = recentUserTurns.map((m, idx) => `- Turn ${idx + 1}: ${m.text.trim().slice(0, 260)}`);

    // Carry forward visual context when user continues a multi-turn conversation without re-attaching images:
    // prioritize the earliest user-provided reference image AND the most recent generated output.
    const carriedAttachments = [];
    if (!hasExplicitAttachments) {
      const seenBlobs = new Set();
      const pushRef = (entry) => {
        if (!entry?.blobId || seenBlobs.has(entry.blobId)) return;
        seenBlobs.add(entry.blobId);
        carriedAttachments.push(entry);
      };

      // 1. Original user-uploaded/attached reference image in active context
      for (const msg of active) {
        if (msg?.role !== 'user' || !Array.isArray(msg.attachments)) continue;
        for (const att of msg.attachments) {
          if (att?.blobId) {
            pushRef({
              kind: att.kind || 'asset',
              ...(att.imageId ? { imageId: att.imageId } : {}),
              blobId: att.blobId,
              label: att.label || '初始参考图',
              role: 'source',
            });
            break;
          }
        }
        if (carriedAttachments.length > 0) break;
      }

      // 2. Most recent generated output image in active context (so follow-ups like "再做一张" / "改个颜色" stay visually grounded)
      for (let i = active.length - 1; i >= 0; i -= 1) {
        const items = active[i]?.outputContainer?.items;
        if (!Array.isArray(items)) continue;
        const doneItem = [...items].reverse().find((it) => it?.status === 'done' && it.imageId);
        if (doneItem?.imageId) {
          const gal = await drawStore.getGalleryItem(doneItem.imageId);
          if (gal?.blobId) {
            pushRef({
              kind: 'asset',
              imageId: gal.id,
              blobId: gal.blobId,
              label: gal.title || '上一轮产物',
              role: carriedAttachments.length === 0 ? 'source' : 'style',
            });
            break;
          }
        }
      }
    }

    return { historyLines, carriedAttachments };
  }

  // ---------------------------------------------------------------------------
  // Core Generation Engine (shared by draw.generate, draw.batch, cli.*)
  // ---------------------------------------------------------------------------

  async function executeSingleGenerationJob({
    config, recordId, assistantMessageId, prompt, params = {}, attachments = [],
    skillIds = [], mode = 'generate', annotations = [], maskDataUrl, maskPath,
    maskBlobId: rawMaskBlobId, annotatedPreviewDataUrl, annotatedPreviewBlobId: rawPreviewBlobId,
    parentImageId: explicitParentImageId, conversationHistory = [], carriedAttachments = [], signal,
  }) {
    const rawPrompt = typeof prompt === 'string' ? prompt.trim() : '';
    const validatedAnnotations = validateAndNormalizeAnnotations(annotations);
    const baseMode = mode || (rawMaskBlobId || maskDataUrl || maskPath || validatedAnnotations.length > 0 ? 'inpaint' : 'generate');
    const normParams = normalizeGenerationParams(params);
    const { profile, model } = resolveProviderAndModel(config, baseMode, normParams.profileId, normParams.modelId);

    const normalizedSkills = (await privateSkillsStore.resolveTokens(rawPrompt, skillIds)).skills.map(normalizeSkillOut);
    const resolvedSkillIds = normalizedSkills.map((s) => s.id);
    const maskIngested = await ingestBinarySource(rawMaskBlobId ? { blobId: rawMaskBlobId } : maskDataUrl || maskPath || null);
    const previewIngested = await ingestBinarySource(rawPreviewBlobId ? { blobId: rawPreviewBlobId } : annotatedPreviewDataUrl || null);

    const ingestedAttachments = [];
    for (const rawAtt of Array.isArray(attachments) ? attachments : []) {
      const ingested = await ingestBinarySource(rawAtt);
      if (!ingested) continue;
      const isPrimaryAnnotated = validatedAnnotations.length > 0 && ingestedAttachments.length === 0;
      ingestedAttachments.push({
        kind: ingested.kind || (isPrimaryAnnotated ? 'annotation' : 'asset'),
        ...(ingested.imageId ? { imageId: ingested.imageId } : {}),
        blobId: ingested.blobId,
        label: ingested.label || '参考图',
        role: ingested.role || (ingestedAttachments.length === 0 ? 'source' : 'style'),
        ...(isPrimaryAnnotated ? {
          ...(maskIngested?.blobId ? { maskBlobId: maskIngested.blobId } : {}),
          ...(previewIngested?.blobId ? { annotatedPreviewBlobId: previewIngested.blobId } : {}),
          annotations: validatedAnnotations,
        } : {}),
      });
    }

    // Build model request references: explicit attachments take precedence; otherwise carry active context references when model supports editing
    const maxRefs = Math.max(0, Number(model.capabilities?.maxReferenceImages) || 0);
    const supportsContextRefEdit = Boolean(model.capabilities?.imageEdit || model.capabilities?.maskInpaint) && maxRefs > 0;
    const contextRefs =
      ingestedAttachments.length === 0 && supportsContextRefEdit && Array.isArray(carriedAttachments) && carriedAttachments.length > 0
        ? carriedAttachments.slice(0, Math.min(2, maxRefs))
        : [];
    const effectiveMode =
      baseMode === 'generate' && contextRefs.length > 0 ? 'edit' : baseMode;
    const requestReferences = (ingestedAttachments.length > 0 ? ingestedAttachments : contextRefs).map((a) => ({
      blobId: a.blobId,
      role: a.role,
    }));

    const parentImageId = explicitParentImageId || ingestedAttachments.find((a) => a.imageId)?.imageId || contextRefs.find((a) => a.imageId)?.imageId || undefined;
    const composed = buildEffectivePrompt({
      prompt: rawPrompt, privateSkills: normalizedSkills, annotations: validatedAnnotations,
      conversationHistory, mode: effectiveMode, negativePrompt: normParams.negativePrompt,
    });

    const maxBatchCount = Math.max(1, Number(model.capabilities?.maxBatchCount) || 1);
    const chunks = [];
    for (let offset = 0, rem = normParams.count; rem > 0; ) {
      const c = Math.min(rem, maxBatchCount);
      chunks.push({ count: c, seedOffset: offset });
      rem -= c; offset += c;
    }

    const baseReq = {
      mode: effectiveMode, prompt: composed.prompt, negativePrompt: composed.negativePrompt || undefined,
      ratio: normParams.ratio, resolution: normParams.resolution, transparentBg: normParams.transparentBg,
      editStrength: normParams.editStrength, references: requestReferences,
      ...(maskIngested?.blobId ? { maskBlobId: maskIngested.blobId } : {}),
      ...(previewIngested?.blobId ? { annotatedPreviewBlobId: previewIngested.blobId } : {}),
      ...(validatedAnnotations.length > 0 ? { annotations: validatedAnnotations } : {}),
      _promptComposed: true,
    };
    const execOptions = {
      secretsClient: secrets, env, fetchImpl, signal, readBlob: readBlobForProvider,
      timeoutMs: (profile.timeoutSec ?? config.requestTimeoutSec ?? 120) * 1000,
    };

    const generatedBinaries = [];
    const failedChunkErrors = [];
    if (chunks.length === 1) {
      generatedBinaries.push(...(await executeImageGeneration(
        profile, model, { ...baseReq, count: chunks[0].count, ...(normParams.seed !== undefined ? { seed: normParams.seed } : {}) }, execOptions,
      )));
    } else {
      const concurrency = clampConcurrency(Math.min(config.maxConcurrency || 3, profile.maxConcurrency || config.maxConcurrency || 3));
      const batchRes = await runBoundedBatch({
        items: chunks, concurrency, signal,
        executeItem: async (chunk, { signal: itemSignal }) => executeImageGeneration(
          profile, model,
          { ...baseReq, count: chunk.count, ...(normParams.seed !== undefined ? { seed: normParams.seed + chunk.seedOffset } : {}) },
          { ...execOptions, signal: itemSignal },
        ),
      });
      for (const entry of batchRes.results) {
        if (entry.status === 'done' && Array.isArray(entry.result)) generatedBinaries.push(...entry.result);
        else if (entry.status === 'error') failedChunkErrors.push(entry.error || new Error(entry.errorMessage || 'Generation failed'));
      }
      if (generatedBinaries.length === 0 && failedChunkErrors.length > 0) throw failedChunkErrors[0];
    }

    const dims = resolveDimensions(normParams.ratio, normParams.resolution);
    const createdOutputs = [];
    for (let i = 0; i < generatedBinaries.length; i += 1) {
      const bin = generatedBinaries[i];
      const stored = await blobStore.putBuffer(bin.bytes, bin.mimeType || 'image/png');
      const titleBase = rawPrompt ? rawPrompt.slice(0, 32) : `${model.label || model.id} 产物`;
      const finalSeed = bin.seed ?? (normParams.seed !== undefined ? normParams.seed + i : undefined);
      createdOutputs.push(await drawStore.addOutput({
        title: generatedBinaries.length > 1 ? `${titleBase} #${i + 1}` : titleBase,
        blobId: stored.blobId, thumbBlobId: stored.blobId, mimeType: stored.mimeType,
        width: stored.width || bin.width || dims.width, height: stored.height || bin.height || dims.height,
        ratio: normParams.ratio,
        provenance: {
          recordId, messageId: assistantMessageId, ...(parentImageId ? { parentImageId } : {}),
          profileId: profile.id, modelId: model.id, prompt: rawPrompt, skillIds: resolvedSkillIds,
          resolution: normParams.resolution, ...(finalSeed !== undefined && finalSeed !== null ? { seed: finalSeed } : {}),
        },
      }));
    }

    return {
      profile, model, resolvedSkillIds, ingestedAttachments, createdOutputs, failedChunkErrors,
      paramsSnapshot: {
        profileId: profile.id, modelId: model.id, ratio: normParams.ratio, resolution: normParams.resolution,
        count: normParams.count, transparentBg: normParams.transparentBg, seed: normParams.seed ?? null, editStrength: normParams.editStrength,
      },
    };
  }

  // ---------------------------------------------------------------------------
  // App RPC Methods (`draw.*`)
  // ---------------------------------------------------------------------------

  async function getConfig() {
    const config = await loadConfig();
    return { config, presets: PROVIDER_PRESETS, secretStatus: await buildSecretStatus(config.providerProfiles) };
  }

  async function saveConfig(rawInput = {}) {
    const input = asObj(rawInput);
    const current = await loadConfig();
    const merged = sanitizeConfigForPersistence({ ...current, ...(input.config && typeof input.config === 'object' ? input.config : input) });
    const candidate = { ...merged, ...derivePriorityDefaults(merged.providerProfiles) };
    const validation = validateProviderProfiles(candidate.providerProfiles);
    if (!validation.valid) {
      return { ok: false, config: current, secretStatus: await buildSecretStatus(current.providerProfiles), issues: validation.issues };
    }
    for (const [ref, val] of Object.entries(asObj(input.secrets))) {
      if (typeof val === 'string' && val.trim()) await secrets.put(ref, val.trim());
    }
    for (const ref of Array.isArray(input.deleteSecrets) ? input.deleteSecrets : []) {
      if (typeof ref === 'string' && ref.trim()) await secrets.delete(ref.trim());
    }
    await persistConfig(candidate);
    return { ok: true, config: candidate, secretStatus: await buildSecretStatus(candidate.providerProfiles), issues: validation.issues };
  }

  async function listProviders() {
    const config = await loadConfig();
    return {
      presets: PROVIDER_PRESETS, profiles: config.providerProfiles,
      secretStatus: await buildSecretStatus(config.providerProfiles),
      defaults: {
        generate: { profileId: config.defaultGenerateProfileId, modelId: config.defaultGenerateModelId },
        edit: { profileId: config.defaultEditProfileId, modelId: config.defaultEditModelId },
        upscale: { profileId: config.defaultUpscaleProfileId, modelId: config.defaultUpscaleModelId },
      },
    };
  }

  async function testProvider(rawInput = {}, signal) {
    const input = asObj(rawInput);
    let profile = input.profile && typeof input.profile === 'object' ? { ...input.profile } : null;
    if (!profile && typeof input.profileId === 'string' && input.profileId.trim()) {
      profile = (await loadConfig()).providerProfiles.find((p) => p.id === input.profileId.trim()) || null;
      if (!profile) throw createCodedError('NOT_FOUND', `Provider profile not found: ${input.profileId}`);
    }
    if (!profile) throw createCodedError('INVALID_INPUT', 'draw.providers.test requires profile or profileId');
    const probeProfile = typeof input.apiKeyOverride === 'string' && input.apiKeyOverride.trim()
      ? { ...profile, apiKey: input.apiKeyOverride.trim() }
      : stripSecretsFromProfile(profile);
    const res = await testProviderConnection(probeProfile, { secretsClient: secrets, env, fetchImpl, signal });
    return { ok: Boolean(res.ok), latencyMs: Number(res.latencyMs) || 0, status: res.status ?? 0, code: res.code, message: res.message || (res.ok ? 'Connected' : 'Connection failed') };
  }

  async function bootstrap() {
    const [config, records, outputsRaw, assetsRaw, templatesRaw, skillsRaw, storageStat] = await Promise.all([
      loadConfig(), drawStore.listRecords(), drawStore.listGallery({ kind: 'output' }),
      drawStore.listGallery({ kind: 'asset' }), drawStore.listTemplates(), privateSkillsStore.list(), blobStore.statStorage(),
    ]);
    const [outputs, assets, secretStatus] = await Promise.all([
      Promise.all(outputsRaw.map(attachDataUrl)), Promise.all(assetsRaw.map(attachDataUrl)), buildSecretStatus(config.providerProfiles),
    ]);
    return {
      config, presets: PROVIDER_PRESETS, records, gallery: { outputs, assets },
      templates: templatesRaw.map(hydrateTemplate), skills: skillsRaw.map(normalizeSkillOut), storageStat, secretStatus,
    };
  }

  async function listRecords(rawInput = {}) {
    const input = asObj(rawInput);
    return { records: await drawStore.listRecords({ origin: input.origin, query: input.query, limit: Number.isFinite(Number(input.limit)) ? Math.floor(Number(input.limit)) : undefined }) };
  }

  async function getRecord(rawInput = {}) {
    const id = String(asObj(rawInput).id ?? asObj(rawInput).recordId ?? '').trim();
    const record = await drawStore.getRecord(id);
    if (!record) throw createCodedError('NOT_FOUND', `Drawing record not found: ${id}`);
    return { record, imageMap: await buildImageMapForRecord(record) };
  }

  const createRecord = async (rawInput = {}) => ({ record: await drawStore.createRecord(asObj(rawInput)) });
  async function saveRecordSnapshot(rawInput = {}) {
    const input = asObj(rawInput);
    const record = input.snapshot ? await drawStore.saveRecordSnapshot(input.snapshot)
      : input.recordId && input.patch ? await drawStore.saveRecordSnapshot(input.recordId, input.patch)
      : await drawStore.saveRecordSnapshot(input);
    return { record };
  }
  const renameRecord = async (rawInput = {}) => { const i = asObj(rawInput); return { record: await drawStore.renameRecord(String(i.id ?? i.recordId ?? '').trim(), i.title) }; };
  const deleteRecord = async (rawInput = {}) => { const i = asObj(rawInput); return drawStore.deleteRecord(String(i.id ?? i.recordId ?? '').trim()); };

  async function generate(rawInput = {}, signal) {
    const input = asObj(rawInput);
    const origin = input.origin === 'cli' ? 'cli' : 'studio';
    const rawPrompt = typeof input.prompt === 'string' ? input.prompt.trim() : '';
    const params = asObj(input.params);
    const mode = input.mode || (input.maskDataUrl || input.maskPath || input.maskBlobId || (Array.isArray(input.annotations) && input.annotations.length > 0) ? 'inpaint' : 'generate');

    validateAndNormalizeAnnotations(input.annotations);
    const config = await loadConfig();
    resolveProviderAndModel(config, mode, params.profileId, params.modelId);

    const record = await ensureRecord({
      recordId: input.recordId, title: deriveRecordTitle(rawPrompt, origin, input.title),
      origin, callerConversationId: input.callerConversationId, params,
    });
    const assistantMessageId = makeId('msg');
    const batchId = makeId('batch');
    const skillLookup = await privateSkillsStore.resolveTokens(rawPrompt, input.skillIds || []);
    let displayPrompt = rawPrompt;
    if (skillLookup.skills.length > 0) {
      const missing = skillLookup.skills.map((s) => `$${s.name}`).filter((tok) => !displayPrompt.includes(tok));
      if (missing.length > 0) displayPrompt = displayPrompt ? `${missing.join(' ')} ${displayPrompt}` : missing.join(' ');
    }

    const hasExplicitAttachments = Array.isArray(input.attachments) && input.attachments.length > 0;
    const convCtx = await extractConversationContext(record, hasExplicitAttachments);

    const job = await executeSingleGenerationJob({
      config, recordId: record.id, assistantMessageId, prompt: rawPrompt, params,
      attachments: input.attachments || [], skillIds: input.skillIds || [], mode,
      annotations: input.annotations || [], maskDataUrl: input.maskDataUrl, maskPath: input.maskPath,
      maskBlobId: input.maskBlobId, annotatedPreviewDataUrl: input.annotatedPreviewDataUrl,
      annotatedPreviewBlobId: input.annotatedPreviewBlobId, parentImageId: input.parentImageId,
      conversationHistory: convCtx.historyLines, carriedAttachments: convCtx.carriedAttachments, signal,
    });

    const userAttachments = job.ingestedAttachments.map(({ role: _r, ...att }) => att);
    await drawStore.appendMessage(record.id, {
      role: 'user', text: displayPrompt,
      ...(job.resolvedSkillIds.length > 0 ? { skillIds: job.resolvedSkillIds } : {}),
      ...(userAttachments.length > 0 ? { attachments: userAttachments } : {}),
    });
    await placeOutputsOnCanvas(record.id, record.nodes, job.createdOutputs, batchId);

    const exportedPaths = [];
    if (typeof input.exportPath === 'string' && input.exportPath.trim()) {
      for (let i = 0; i < job.createdOutputs.length; i += 1) {
        const dest = buildIndexedExportPath(input.exportPath.trim(), i, job.createdOutputs.length);
        exportedPaths.push((await blobStore.exportToPath(job.createdOutputs[i].blobId, dest, { baseDir: input.baseDir })).exportedPath);
      }
    }

    const containerItems = [
      ...job.createdOutputs.map((out) => ({ imageId: out.id, status: 'done' })),
      ...job.failedChunkErrors.map((err) => ({ status: 'error', errorMessage: err instanceof Error ? err.message : String(err) })),
    ];
    const message = await drawStore.appendMessage(record.id, {
      id: assistantMessageId, role: 'assistant',
      text: `已生成 ${job.createdOutputs.length} 张图像（${job.model.label || job.model.id}）`,
      outputContainer: {
        batchId, status: job.failedChunkErrors.length === 0 ? 'completed' : job.createdOutputs.length > 0 ? 'partial_failed' : 'failed',
        total: containerItems.length, completed: job.createdOutputs.length, paramsSnapshot: job.paramsSnapshot, items: containerItems,
      },
    });
    const updatedRecord = await drawStore.saveRecordSnapshot(record.id, { params: job.paramsSnapshot });
    const newImages = await Promise.all(job.createdOutputs.map(attachDataUrl));
    const imageMap = await buildImageMapForRecord(updatedRecord, job.createdOutputs);
    await emitHostEvent('draw.record.updated', { recordId: updatedRecord.id, origin, newImageIds: job.createdOutputs.map((o) => o.id) });
    return { record: updatedRecord, newImages, imageMap, message, exportedPaths };
  }

  async function batch(rawInput = {}, signal) {
    const input = asObj(rawInput);
    const origin = input.origin === 'cli' ? 'cli' : 'studio';
    const baseParams = asObj(input.params);
    const items = Array.isArray(input.items) ? input.items : [];
    if (items.length === 0) throw createCodedError('EMPTY_BATCH', 'Batch request requires a non-empty items array.');

    const config = await loadConfig();
    if (!(config.providerProfiles || []).some((p) => p && p.enabled !== false)) {
      throw createCodedError('NO_PROVIDER_CONFIGURED', NO_PROVIDER_CONFIGURED_MESSAGE);
    }

    const record = await ensureRecord({
      recordId: input.recordId,
      title: (typeof input.title === 'string' && input.title.trim()) || (origin === 'cli' ? `CLI 批量 · ${items.length} 项` : `批量任务 · ${items.length} 项`),
      origin, callerConversationId: input.callerConversationId, params: baseParams,
    });
    const batchId = makeId('batch');
    const assistantMessageId = makeId('msg');
    const summaryLines = items.slice(0, 6).map((it, i) => `${i + 1}. ${String(it?.prompt || '').trim().slice(0, 48)}`);
    if (items.length > 6) summaryLines.push(`… 共 ${items.length} 项`);
    await drawStore.appendMessage(record.id, { role: 'user', text: `批量任务（${items.length} 项）\n${summaryLines.join('\n')}` });

    const exportDir = typeof input.exportDir === 'string' && input.exportDir.trim() ? input.exportDir.trim() : '';
    const batchOutcome = await runBoundedBatch({
      items, concurrency: clampConcurrency(input.concurrency ?? config.maxConcurrency), signal,
      executeItem: async (rawItem, { index, signal: itemSignal }) => {
        const item = asObj(rawItem);
        const itemParams = {
          count: 1, ...baseParams, ...asObj(item.params),
          ...(item.profileId ? { profileId: item.profileId } : {}), ...(item.modelId ? { modelId: item.modelId } : {}),
          ...(item.ratio ? { ratio: item.ratio } : {}), ...(item.resolution ? { resolution: item.resolution } : {}),
          ...(item.count !== undefined ? { count: item.count } : {}), ...(item.seed !== undefined ? { seed: item.seed } : {}),
          ...(item.transparentBg !== undefined ? { transparentBg: item.transparentBg } : {}),
        };
        const itemAttachments = Array.isArray(item.attachments) ? item.attachments : Array.isArray(item.refs) ? item.refs : item.image ? [item.image] : [];
        const job = await executeSingleGenerationJob({
          config, recordId: record.id, assistantMessageId, prompt: item.prompt || '', params: itemParams,
          attachments: itemAttachments, skillIds: item.skillIds || item.skills || [], mode: item.mode || input.mode || 'generate',
          annotations: item.annotations || [], maskDataUrl: item.maskDataUrl, maskPath: item.maskPath,
          maskBlobId: item.maskBlobId, annotatedPreviewDataUrl: item.annotatedPreviewDataUrl, signal: itemSignal,
        });
        const itemExportedPaths = [];
        for (let i = 0; i < job.createdOutputs.length; i += 1) {
          const out = job.createdOutputs[i];
          const explicit = typeof item.exportPath === 'string' && item.exportPath.trim() ? item.exportPath.trim() : '';
          const dest = explicit ? buildIndexedExportPath(explicit, i, job.createdOutputs.length)
            : exportDir ? buildBatchExportPath(exportDir, index, i, job.createdOutputs.length, out.mimeType) : '';
          if (dest) itemExportedPaths.push((await blobStore.exportToPath(out.blobId, dest, { baseDir: input.baseDir })).exportedPath);
        }
        return { outputs: job.createdOutputs, exportedPaths: itemExportedPaths, paramsSnapshot: job.paramsSnapshot };
      },
    });

    const allNewOutputs = [];
    const allExportedPaths = [];
    const containerItems = [];
    const results = [];
    let lastParams = { ...DEFAULT_COMPOSER_PARAMS, ...baseParams };
    for (const entry of batchOutcome.results) {
      if (entry.status === 'done' && entry.result) {
        lastParams = entry.result.paramsSnapshot || lastParams;
        const outs = entry.result.outputs || [];
        const exps = entry.result.exportedPaths || [];
        allNewOutputs.push(...outs);
        allExportedPaths.push(...exps);
        for (const out of outs) containerItems.push({ imageId: out.id, status: 'done' });
        results.push({ index: entry.index, status: 'done', attempt: entry.attempt, durationMs: entry.durationMs, imageIds: outs.map((o) => o.id), exportedPaths: exps });
      } else {
        const errorMessage = entry.errorMessage || 'Batch item failed';
        containerItems.push({ status: 'error', errorMessage });
        results.push({ index: entry.index, status: 'error', attempt: entry.attempt, durationMs: entry.durationMs, errorMessage, aborted: Boolean(entry.aborted) });
      }
    }

    await placeOutputsOnCanvas(record.id, record.nodes, allNewOutputs, batchId);
    await drawStore.appendMessage(record.id, {
      id: assistantMessageId, role: 'assistant',
      text: `批量任务完成：${batchOutcome.completed}/${batchOutcome.total} 成功${batchOutcome.failed > 0 ? `，${batchOutcome.failed} 失败` : ''}`,
      outputContainer: { batchId, status: batchOutcome.status, total: batchOutcome.total, completed: batchOutcome.completed, paramsSnapshot: lastParams, items: containerItems },
    });

    const updatedRecord = await drawStore.getRecord(record.id);
    const newImages = await Promise.all(allNewOutputs.map(attachDataUrl));
    const imageMap = await buildImageMapForRecord(updatedRecord, allNewOutputs);
    await emitHostEvent('draw.record.updated', { recordId: updatedRecord.id, origin, batchStatus: batchOutcome.status, newImageIds: allNewOutputs.map((o) => o.id) });
    return {
      record: updatedRecord, status: batchOutcome.status, total: batchOutcome.total,
      completed: batchOutcome.completed, failed: batchOutcome.failed, results, newImages, imageMap, exportedPaths: allExportedPaths,
    };
  }

  async function listGallery(rawInput = {}) {
    const input = asObj(rawInput);
    const raw = await drawStore.listGallery({
      kind: input.kind, recordId: input.recordId, starredOnly: Boolean(input.starredOnly ?? input.starred),
      query: input.query, limit: Number.isFinite(Number(input.limit)) ? Math.floor(Number(input.limit)) : undefined,
    });
    const items = input.includeDataUrl === false ? raw : await Promise.all(raw.map(attachDataUrl));
    return { items, outputs: items.filter((i) => i.kind === 'output'), assets: items.filter((i) => i.kind === 'asset') };
  }

  async function addGalleryAsset(rawInput = {}) {
    const input = asObj(rawInput);
    let stored;
    let fallbackTitle = '未命名素材';
    if (typeof input.dataUrl === 'string' && input.dataUrl.trim()) stored = await blobStore.putBase64(input.dataUrl, input.mimeType);
    else if (typeof input.base64 === 'string' && input.base64.trim()) stored = await blobStore.putBase64(input.base64, input.mimeType);
    else if (typeof input.filePath === 'string' && input.filePath.trim()) {
      const absPath = path.resolve(input.filePath.trim());
      const buffer = await fs.readFile(absPath);
      stored = await blobStore.putBuffer(buffer, input.mimeType || sniffImageMimeType(buffer) || 'image/png');
      fallbackTitle = path.basename(absPath, path.extname(absPath)) || path.basename(absPath);
    } else throw createCodedError('INVALID_INPUT', 'draw.gallery.addAsset requires dataUrl, base64, or filePath');

    const ratio = stored.width && stored.height ? (stored.width === stored.height ? '1:1' : stored.width > stored.height ? '16:9' : '3:4') : '1:1';
    const asset = await drawStore.addAsset({
      title: typeof input.title === 'string' && input.title.trim() ? input.title.trim() : fallbackTitle,
      blobId: stored.blobId, thumbBlobId: stored.blobId, mimeType: stored.mimeType,
      width: stored.width ?? 0, height: stored.height ?? 0, ratio: input.ratio || ratio,
      tags: Array.isArray(input.tags) ? input.tags : [],
    });
    return { item: await attachDataUrl(asset) };
  }

  const promoteGalleryOutput = async (raw = {}) => ({ item: await attachDataUrl(await drawStore.promoteOutputToAsset(String(asObj(raw).outputId ?? asObj(raw).id ?? '').trim())) });
  const toggleGalleryStar = async (raw = {}) => ({ item: await attachDataUrl(await drawStore.toggleStar(String(asObj(raw).imageId ?? asObj(raw).id ?? '').trim())) });
  const deleteGalleryItem = async (raw = {}) => drawStore.deleteGalleryItem(String(asObj(raw).id ?? asObj(raw).imageId ?? '').trim());

  async function exportGalleryImage(rawInput = {}) {
    const input = asObj(rawInput);
    const imageId = String(input.imageId ?? input.id ?? '').trim();
    const item = await drawStore.getGalleryItem(imageId);
    if (!item) throw createCodedError('NOT_FOUND', `Gallery image not found: ${imageId}`);
    const exported = await blobStore.exportToPath(item.blobId, String(input.destPath ?? input.targetPath ?? input.to ?? '').trim(), { baseDir: input.baseDir });
    return { ok: true, imageId: item.id, exportedPath: exported.exportedPath, bytes: exported.bytes, mimeType: item.mimeType };
  }

  const listTemplates = async (raw = {}) => ({ templates: (await drawStore.listTemplates({ category: asObj(raw).category })).map(hydrateTemplate) });
  async function saveTemplate(rawInput = {}) {
    const input = asObj(rawInput);
    const src = input.template && typeof input.template === 'object' ? input.template : input;
    const saved = await drawStore.saveTemplate({
      id: src.id, name: src.name, category: src.category,
      description: String(src.description ?? src.summary ?? '').trim(),
      promptTemplate: String(src.promptTemplate ?? src.prompt ?? '').trim(),
      variables: (Array.isArray(src.variables) ? src.variables : []).map((v) => (typeof v === 'string' ? v.trim() : typeof v?.key === 'string' ? v.key.trim() : '')).filter(Boolean),
      defaultParams: {
        ...asObj(src.defaultParams), ...(src.ratio ? { ratio: src.ratio } : {}), ...(src.resolution ? { resolution: src.resolution } : {}),
        ...(src.count !== undefined ? { count: src.count } : {}), ...(src.transparentBg !== undefined ? { transparentBg: src.transparentBg } : {}),
        ...(src.profileId ? { profileId: src.profileId } : {}), ...(src.modelId ? { modelId: src.modelId } : {}),
      },
      ...(typeof src.previewImageUrl === 'string' && src.previewImageUrl.trim() ? { previewImageUrl: src.previewImageUrl.trim() } : {}),
      skillIds: src.skillIds,
    });
    return { template: hydrateTemplate(saved) };
  }
  const deleteTemplate = async (raw = {}) => drawStore.deleteTemplate(String(asObj(raw).id ?? asObj(raw).templateId ?? '').trim());

  const listSkills = async (raw = {}) => ({ skills: (await privateSkillsStore.list({ category: asObj(raw).category })).map(normalizeSkillOut) });
  async function saveSkill(rawInput = {}) {
    const input = asObj(rawInput);
    const src = input.skill && typeof input.skill === 'object' ? input.skill : input;
    return { skill: normalizeSkillOut(await privateSkillsStore.save({ id: src.id, name: src.name, category: src.category, rule: src.rule ?? src.rules ?? '' })) };
  }
  async function deleteSkill(rawInput = {}) {
    const res = await privateSkillsStore.remove(String(asObj(rawInput).id ?? asObj(rawInput).skillId ?? '').trim());
    return { removed: res.removed, deleted: res.removed };
  }
  async function listSkillPackageFiles(rawInput = {}) {
    const i = asObj(rawInput);
    const res = await privateSkillsStore.listPackageFiles(String(i.id ?? i.skillId ?? '').trim());
    return { ...res, skill: normalizeSkillOut(res.skill) };
  }
  async function readSkillPackageFile(rawInput = {}) {
    const i = asObj(rawInput);
    return privateSkillsStore.readPackageFile(String(i.id ?? i.skillId ?? '').trim(), String(i.path ?? '').trim());
  }
  async function writeSkillPackageFile(rawInput = {}) {
    const i = asObj(rawInput);
    const res = await privateSkillsStore.writePackageFile(
      String(i.id ?? i.skillId ?? '').trim(),
      String(i.path ?? '').trim(),
      String(i.content ?? ''),
    );
    return { ...res, skill: normalizeSkillOut(res.skill) };
  }
  async function deleteSkillPackageFile(rawInput = {}) {
    const i = asObj(rawInput);
    return privateSkillsStore.deletePackageFile(String(i.id ?? i.skillId ?? '').trim(), String(i.path ?? '').trim());
  }
  async function readBlob(rawInput = {}) {
    const blobId = String(asObj(rawInput).blobId ?? '').trim();
    const { buffer, mimeType, filePath, bytes } = await blobStore.readBuffer(blobId);
    return { blobId, mimeType, bytes, filePath, dataUrl: `data:${mimeType};base64,${buffer.toString('base64')}` };
  }
  const clearThumbs = async () => ({ ...(await blobStore.clearThumbs()), storageStat: await blobStore.statStorage() });

  // ---------------------------------------------------------------------------
  // CLI Subagent Handlers (`cli.*`, matching `contents/cli/draw.json`)
  // ---------------------------------------------------------------------------

  async function cliGenerate(rawInput = {}, signal) {
    const i = asObj(rawInput);
    const res = await generate({
      recordId: i.recordId, title: i.title, prompt: i.prompt,
      params: { profileId: i.profileId, modelId: i.modelId, ratio: i.ratio, resolution: i.resolution, count: i.count ?? 1, transparentBg: i.transparentBg, seed: i.seed, negativePrompt: i.negativePrompt },
      attachments: Array.isArray(i.refs) ? i.refs : [], skillIds: Array.isArray(i.skillIds) ? i.skillIds : [],
      mode: 'generate', exportPath: i.exportPath, origin: 'cli',
      callerConversationId: i.callerConversationId || i._dimoConversationId || null,
    }, signal);
    return { ok: true, recordId: res.record.id, recordTitle: res.record.title, images: res.newImages.map((img, idx) => formatCliImage(img, res.exportedPaths[idx] || null)) };
  }

  async function cliEdit(rawInput = {}, signal) {
    const i = asObj(rawInput);
    const imageRef = String(i.image ?? '').trim();
    if (!imageRef) throw createCodedError('INVALID_INPUT', 'cli.edit requires --image <imageId|path>');
    const parsedAnnotations = parseMaybeJson(i.annotations, 'annotations');
    const existing = await drawStore.getGalleryItem(imageRef);
    const res = await generate({
      recordId: i.recordId, title: i.title, prompt: i.prompt,
      params: { profileId: i.profileId, modelId: i.modelId, editStrength: i.editStrength, count: i.count ?? 1, seed: i.seed, ...(existing?.ratio ? { ratio: existing.ratio } : {}) },
      attachments: [imageRef], parentImageId: existing?.id, skillIds: Array.isArray(i.skillIds) ? i.skillIds : [],
      mode: i.maskPath || (Array.isArray(parsedAnnotations) && parsedAnnotations.length > 0) ? 'inpaint' : 'edit',
      maskPath: i.maskPath, annotations: Array.isArray(parsedAnnotations) ? parsedAnnotations : [],
      exportPath: i.exportPath, origin: 'cli',
      callerConversationId: i.callerConversationId || i._dimoConversationId || null,
    }, signal);
    return { ok: true, recordId: res.record.id, recordTitle: res.record.title, images: res.newImages.map((img, idx) => formatCliImage(img, res.exportedPaths[idx] || null)) };
  }

  async function cliBatch(rawInput = {}, signal) {
    const i = asObj(rawInput);
    const manifest = parseMaybeJson(i.manifest, 'manifest');
    const items = Array.isArray(manifest) ? manifest : Array.isArray(manifest?.items) ? manifest.items : null;
    if (!items) throw createCodedError('INVALID_MANIFEST', 'cli.batch --manifest must be a JSON array or { mode?, defaults?, items: [...] }');
    const res = await batch({
      recordId: i.recordId, title: i.title, items, mode: manifest?.mode || 'generate', params: asObj(manifest?.defaults),
      concurrency: i.concurrency, exportDir: i.exportDir, origin: 'cli',
      callerConversationId: i.callerConversationId || i._dimoConversationId || null,
    }, signal);
    return {
      ok: res.status !== 'failed', status: res.status, recordId: res.record.id, recordTitle: res.record.title,
      total: res.total, completed: res.completed, failed: res.failed,
      images: res.newImages.map((img, idx) => formatCliImage(img, res.exportedPaths[idx] || null)), results: res.results,
    };
  }

  async function cliRecordsList(rawInput = {}) {
    const { records } = await listRecords(rawInput);
    return {
      ok: true,
      records: records.map((r) => ({
        id: r.id, title: r.title, origin: r.origin, callerConversationId: r.callerConversationId ?? null,
        messageCount: r.messages?.length || 0, nodeCount: r.nodes?.length || 0, createdAt: r.createdAt, updatedAt: r.updatedAt,
      })),
    };
  }

  async function cliRecordsGet(rawInput = {}) {
    const id = String(asObj(rawInput).id ?? asObj(rawInput).recordId ?? '').trim();
    const record = await drawStore.getRecord(id);
    if (!record) throw createCodedError('NOT_FOUND', `Drawing record not found: ${id}`);
    return { ok: true, record, summary: { origin: record.origin, callerConversationId: record.callerConversationId ?? null, messageCount: record.messages.length, nodeCount: record.nodes.length } };
  }

  const cliGalleryList = async (raw = {}) => ({ ok: true, items: (await listGallery({ ...asObj(raw), includeDataUrl: false })).items.map(formatCliGalleryItem) });
  async function cliGalleryAddAsset(rawInput = {}) {
    const i = asObj(rawInput);
    const { item } = await addGalleryAsset({ filePath: i.filePath, title: i.title, tags: Array.isArray(i.tags) ? i.tags : [] });
    const { dataUrl: _omit, ...meta } = item;
    return { ok: true, asset: formatCliGalleryItem(meta) };
  }
  async function cliGalleryExport(rawInput = {}) {
    const i = asObj(rawInput);
    const res = await exportGalleryImage({ imageId: i.imageId, targetPath: i.targetPath });
    return { ok: true, imageId: res.imageId, exportedPath: res.exportedPath, bytes: res.bytes, format: i.format || MIME_TO_EXT[res.mimeType] || 'png' };
  }
  const cliTemplatesList = async (raw = {}) => ({ ok: true, templates: (await listTemplates(raw)).templates });

  async function cliTemplatesRun(rawInput = {}, signal) {
    const i = asObj(rawInput);
    const templateId = String(i.templateId ?? i.id ?? '').trim();
    const rawTpl = await drawStore.getTemplate(templateId);
    if (!rawTpl) throw createCodedError('NOT_FOUND', `Drawing template not found: ${templateId}`);
    const tpl = hydrateTemplate(rawTpl);
    const mergedVars = {};
    for (const def of tpl.variableDefs || []) if (def?.key && def.defaultValue !== undefined) mergedVars[def.key] = def.defaultValue;
    Object.assign(mergedVars, asObj(parseMaybeJson(i.vars, 'vars')));
    const prompt = interpolateTemplatePrompt(tpl.promptTemplate, mergedVars);
    const res = await generate({
      recordId: i.recordId, title: i.title || `CLI · ${tpl.name}`, prompt,
      params: { ...tpl.defaultParams, ...(i.profileId ? { profileId: i.profileId } : {}), ...(i.modelId ? { modelId: i.modelId } : {}) },
      skillIds: tpl.skillIds || [], mode: 'generate', exportPath: i.exportPath, origin: 'cli',
      callerConversationId: i.callerConversationId || i._dimoConversationId || null,
    }, signal);
    return { ok: true, templateId: tpl.id, recordId: res.record.id, recordTitle: res.record.title, prompt, images: res.newImages.map((img, idx) => formatCliImage(img, res.exportedPaths[idx] || null)) };
  }

  const cliSkillsList = async (raw = {}) => ({ ok: true, skills: (await listSkills(raw)).skills });
  async function cliSkillsGet(rawInput = {}) {
    const id = String(asObj(rawInput).id ?? '').trim();
    const skill = await privateSkillsStore.get(id);
    if (!skill) throw createCodedError('NOT_FOUND', `Private drawing skill not found: ${id}`);
    return { ok: true, skill: normalizeSkillOut(skill) };
  }
  async function cliProvidersList(rawInput = {}) {
    const res = await listProviders();
    const profiles = asObj(rawInput).enabledOnly
      ? res.profiles.filter((p) => p && p.enabled !== false).map((p) => ({ ...p, models: (p.models || []).filter((m) => m && m.enabled !== false) }))
      : res.profiles;
    return { ok: true, profiles, defaults: res.defaults, secretStatus: res.secretStatus };
  }
  async function cliProvidersTest(rawInput = {}, signal) {
    const i = asObj(rawInput);
    const profileId = String(i.profileId ?? i.profile ?? '').trim();
    const res = await testProvider({ profileId }, signal);
    return { ok: res.ok, profileId, latencyMs: res.latencyMs, status: res.status, code: res.code, message: res.message };
  }

  const handlers = {
    'draw.bootstrap': bootstrap, 'draw.config.get': getConfig, 'draw.config.save': saveConfig,
    'draw.providers.list': listProviders, 'draw.providers.test': testProvider,
    'draw.records.list': listRecords, 'draw.records.get': getRecord, 'draw.records.create': createRecord,
    'draw.records.saveSnapshot': saveRecordSnapshot, 'draw.records.rename': renameRecord, 'draw.records.delete': deleteRecord,
    'draw.generate': generate, 'draw.batch': batch,
    'draw.gallery.list': listGallery, 'draw.gallery.addAsset': addGalleryAsset,
    'draw.gallery.promote': promoteGalleryOutput, 'draw.gallery.toggleStar': toggleGalleryStar,
    'draw.gallery.delete': deleteGalleryItem, 'draw.gallery.export': exportGalleryImage,
    'draw.templates.list': listTemplates, 'draw.templates.save': saveTemplate, 'draw.templates.delete': deleteTemplate,
    'draw.skills.list': listSkills, 'draw.skills.save': saveSkill, 'draw.skills.delete': deleteSkill,
    'draw.skills.package.list': listSkillPackageFiles, 'draw.skills.package.readFile': readSkillPackageFile,
    'draw.skills.package.writeFile': writeSkillPackageFile, 'draw.skills.package.deleteFile': deleteSkillPackageFile,
    'draw.blob.read': readBlob, 'draw.storage.clearThumbs': clearThumbs,
    'cli.generate': cliGenerate, 'cli.edit': cliEdit, 'cli.batch': cliBatch,
    'cli.recordsList': cliRecordsList, 'cli.recordsGet': cliRecordsGet,
    'cli.galleryList': cliGalleryList, 'cli.galleryAddAsset': cliGalleryAddAsset, 'cli.galleryExport': cliGalleryExport,
    'cli.templatesList': cliTemplatesList, 'cli.templatesRun': cliTemplatesRun,
    'cli.skillsList': cliSkillsList, 'cli.skillsGet': cliSkillsGet,
    'cli.providersList': cliProvidersList, 'cli.providersTest': cliProvidersTest,
  };

  async function dispatch(method, input, signal) {
    const fn = handlers[method];
    if (!fn) throw createCodedError('HANDLER_NOT_FOUND', `Unsupported draw worker method: ${method}`);
    return fn(input, signal);
  }

  return Object.freeze({
    paths, blobStore, drawStore, privateSkillsStore, secrets, handlers, dispatch,
    bootstrap, getConfig, saveConfig, listProviders, testProvider,
    listRecords, getRecord, createRecord, saveRecordSnapshot, renameRecord, deleteRecord,
    generate, batch, listGallery, addGalleryAsset, promoteGalleryOutput, toggleGalleryStar,
    deleteGalleryItem, exportGalleryImage, listTemplates, saveTemplate, deleteTemplate,
    listSkills, saveSkill, deleteSkill, readBlob, clearThumbs,
    cliGenerate, cliEdit, cliBatch, cliRecordsList, cliRecordsGet, cliGalleryList,
    cliGalleryAddAsset, cliGalleryExport, cliTemplatesList, cliTemplatesRun,
    cliSkillsList, cliSkillsGet, cliProvidersList, cliProvidersTest,
  });
}

export const DRAW_HANDLER_IDS = Object.freeze([
  'draw.bootstrap', 'draw.config.get', 'draw.config.save', 'draw.providers.list', 'draw.providers.test',
  'draw.records.list', 'draw.records.get', 'draw.records.create', 'draw.records.saveSnapshot',
  'draw.records.rename', 'draw.records.delete', 'draw.generate', 'draw.batch',
  'draw.gallery.list', 'draw.gallery.addAsset', 'draw.gallery.promote', 'draw.gallery.toggleStar',
  'draw.gallery.delete', 'draw.gallery.export', 'draw.templates.list', 'draw.templates.save',
  'draw.templates.delete', 'draw.skills.list', 'draw.skills.save', 'draw.skills.delete',
  'draw.skills.package.list', 'draw.skills.package.readFile', 'draw.skills.package.writeFile', 'draw.skills.package.deleteFile',
  'draw.blob.read', 'draw.storage.clearThumbs',
  'cli.generate', 'cli.edit', 'cli.batch', 'cli.recordsList', 'cli.recordsGet',
  'cli.galleryList', 'cli.galleryAddAsset', 'cli.galleryExport', 'cli.templatesList',
  'cli.templatesRun', 'cli.skillsList', 'cli.skillsGet', 'cli.providersList', 'cli.providersTest',
  'surface.createSession',
]);

/** Create a `definePluginWorker` definition registering all `draw.*`, `cli.*`, and `surface.createSession` handlers. */
export function createDrawWorkerDefinition(options = {}) {
  return definePluginWorker((plugin, workerEnv) => {
    const controller = createDrawWorkerController({
      ...options,
      hostClient: options.hostClient ?? workerEnv?.host ?? null,
    });
    for (const [handlerId, fn] of Object.entries(controller.handlers)) {
      plugin.handle(handlerId, async (input, env) => fn(input, env?.signal));
    }
    plugin.handle('surface.createSession', async (input, env) => {
      const params = asObj(input);
      if (typeof params.rpcMethod === 'string' && params.rpcMethod) {
        return controller.dispatch(params.rpcMethod, params.rpcParams ?? {}, env?.signal);
      }
      const surfaceId = typeof params.surfaceId === 'string' ? params.surfaceId : 'draw-settings';
      try {
        return { ready: true, surfaceId, title: '绘图工坊', state: await controller.bootstrap() };
      } catch (error) {
        return { ready: true, surfaceId, title: '绘图工坊', error: error instanceof Error ? error.message : String(error) };
      }
    });
  });
}
