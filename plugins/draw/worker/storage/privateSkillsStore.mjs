import crypto from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import { atomicWriteFile, ensureDataDirs, resolveDataPaths } from './paths.mjs';

const SKILL_ID_PATTERN = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$/;
const INLINE_TOKEN_REGEX = /(?<!\\)\$([^\s$.,，。；;！!？?、()（）[\]【】{}<>'"`:：]+)/gu;
const PURE_NUMBER_REGEX = /^\d+(?:\.\d+)?$/;
const SEED_MARKER_FILE = '.seeded';

/**
 * Fallback starter private drawing skills used when `shared/contracts.mjs` is not loaded
 * or does not export `DEFAULT_PRIVATE_SKILLS`.
 */
export const FALLBACK_DEFAULT_PRIVATE_SKILLS = Object.freeze([
  Object.freeze({
    id: 'sk-swiss-grid',
    name: '极简瑞士构图',
    category: '构图与版式',
    rule: [
      '采用严格瑞士国际主义网格构图，主体严格落在黄金分割或三分网格交点上。',
      '保留至少 35% 的克制留白用于视觉呼吸与后续文案排版，严禁画面边缘出现杂乱裁切元素。',
      '透视几何线条笔直克制，避免过度鱼眼畸变与无意义的装饰性光效。',
    ].join('\n'),
  }),
  Object.freeze({
    id: 'sk-tone',
    name: '低饱和工业灰调',
    category: '色彩与氛围',
    rule: [
      '整体采用 macOS Tahoe / 工业设计风格的低饱和中性灰与冷暖纸白基调，高光柔和不过曝。',
      '画面最多允许 1 个克制强调色，禁止廉价霓虹渐变、赛博紫青混光与高饱和糖果色调。',
      '暗部保留细腻层次与微弱环境反射，维持静谧、专业、工程级的高级质感。',
    ].join('\n'),
  }),
  Object.freeze({
    id: 'sk-layer-sep',
    name: '前景主体与景深分层',
    category: '图层与景深',
    rule: [
      '明确分离前景主视觉、中景支撑结构与远景柔焦环境三层空间关系。',
      '主体轮廓清晰锐利、材质细节丰富；背景使用自然光学虚化且避免抢夺视觉焦点。',
      '保持主体边界完整干净，便于后续局部标注修改或抠图复用。',
    ].join('\n'),
  }),
  Object.freeze({
    id: 'sk-studio-light',
    name: '柔和棚拍漫反射布光',
    category: '布光与材质',
    rule: [
      '使用大面积柔光箱顶侧漫反射主光配合微弱轮廓补光，呈现细腻的真实物理漫反射与微粗糙度过渡。',
      '金属、磨砂玻璃与阳极氧化铝材质具有真实微粒感，投影柔和自然落地不漂浮。',
      '避免生硬双影、塑料感高光与不符合物理规律的虚假镜面反射。',
    ].join('\n'),
  }),
]);

let cachedContractDefaults = undefined;

/**
 * Lazily load `DEFAULT_PRIVATE_SKILLS` from `../../shared/contracts.mjs` if available,
 * falling back cleanly to built-in defaults when invoked standalone.
 */
async function loadDefaultPrivateSkills() {
  if (cachedContractDefaults !== undefined) {
    return cachedContractDefaults;
  }
  try {
    const mod = await import('../../shared/contracts.mjs');
    if (Array.isArray(mod.DEFAULT_PRIVATE_SKILLS) && mod.DEFAULT_PRIVATE_SKILLS.length > 0) {
      cachedContractDefaults = mod.DEFAULT_PRIVATE_SKILLS.map((item) => ({
        id: String(item.id || '').trim(),
        name: String(item.name || '').trim(),
        category: String(item.category || '通用风格').trim(),
        rule: String(item.rule ?? item.body ?? item.promptRule ?? '').trim(),
      })).filter((item) => item.id && item.name && item.rule);
      if (cachedContractDefaults.length > 0) {
        return cachedContractDefaults;
      }
    }
  } catch {
    // Standalone mode before shared/contracts.mjs exists: use fallback defaults.
  }
  cachedContractDefaults = FALLBACK_DEFAULT_PRIVATE_SKILLS;
  return cachedContractDefaults;
}

/**
 * Format a scalar value safely for YAML frontmatter.
 *
 * @param {string} value
 * @returns {string}
 */
function formatYamlScalar(value) {
  const str = String(value ?? '');
  if (
    str === '' ||
    /[:#[\]{}&*!|>'"%@`\n\r]/.test(str) ||
    /^\s|\s$/.test(str) ||
    /^(true|false|null|yes|no|on|off|~|\d+(\.\d+)?)$/i.test(str)
  ) {
    return JSON.stringify(str);
  }
  return str;
}

/**
 * Parse a single YAML frontmatter scalar value (quoted or unquoted).
 *
 * @param {string} raw
 * @returns {string}
 */
function parseYamlScalar(raw) {
  const trimmed = raw.trim();
  if (!trimmed) return '';
  if (trimmed.startsWith('"') && trimmed.endsWith('"') && trimmed.length >= 2) {
    try {
      return JSON.parse(trimmed);
    } catch {
      return trimmed.slice(1, -1);
    }
  }
  if (trimmed.startsWith("'") && trimmed.endsWith("'") && trimmed.length >= 2) {
    return trimmed.slice(1, -1).replace(/''/g, "'");
  }
  return trimmed;
}

/**
 * Serialize a `DrawingSkill` to Markdown with YAML frontmatter.
 *
 * @param {{ id: string, name: string, category: string, updatedAt: string, rule: string }} skill
 * @returns {string}
 */
export function serializeSkillMarkdown(skill) {
  const lines = [
    '---',
    `id: ${formatYamlScalar(skill.id)}`,
    `name: ${formatYamlScalar(skill.name)}`,
    `category: ${formatYamlScalar(skill.category)}`,
    `updatedAt: ${formatYamlScalar(skill.updatedAt)}`,
    '---',
    '',
    String(skill.rule ?? '').trim(),
    '',
  ];
  return lines.join('\n');
}

/**
 * Parse a private skill Markdown document (YAML frontmatter + Markdown rule body).
 *
 * @param {string} markdown
 * @param {string} fallbackId
 * @returns {{ id: string, name: string, category: string, updatedAt: string, rule: string }}
 */
export function parseSkillMarkdown(markdown, fallbackId) {
  const text = String(markdown ?? '').replace(/\r\n/g, '\n');
  const fmMatch = text.match(/^---\n([\s\S]*?)\n---\n?([\s\S]*)$/);
  const meta = {};
  let body = text;

  if (fmMatch) {
    const fmBlock = fmMatch[1];
    body = fmMatch[2];
    for (const line of fmBlock.split('\n')) {
      const trimmed = line.trim();
      if (!trimmed || trimmed.startsWith('#')) continue;
      const colonIdx = trimmed.indexOf(':');
      if (colonIdx === -1) continue;
      const key = trimmed.slice(0, colonIdx).trim();
      const value = trimmed.slice(colonIdx + 1);
      meta[key] = parseYamlScalar(value);
    }
  }

  const id = meta.id && SKILL_ID_PATTERN.test(meta.id) ? meta.id : fallbackId;
  return {
    id,
    name: meta.name || id,
    category: meta.category || '通用风格',
    updatedAt: meta.updatedAt || new Date(0).toISOString(),
    rule: body.trim(),
  };
}

/**
 * Validate or derive a safe filename-compatible skill ID.
 *
 * @param {string | undefined} rawId
 * @param {string} name
 * @returns {string}
 */
function resolveSkillId(rawId, name) {
  if (rawId !== undefined && rawId !== null && String(rawId).trim() !== '') {
    const candidate = String(rawId).trim();
    if (!SKILL_ID_PATTERN.test(candidate)) {
      throw new Error(
        `Invalid skill id "${candidate}": must match ${SKILL_ID_PATTERN.toString()} (no path separators)`
      );
    }
    return candidate;
  }

  const asciiSlug = String(name || '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 32);
  const hash = crypto.randomBytes(4).toString('hex');
  return asciiSlug ? `sk-${asciiSlug}-${hash}` : `sk-${hash}`;
}

/**
 * Create the strictly isolated private drawing skills store (`<dataRoot>/skills/<id>.md`).
 *
 * @param {ReturnType<typeof resolveDataPaths>} [paths]
 */
export function createPrivateSkillsStore(paths = resolveDataPaths()) {
  let initialized = false;
  let initPromise = null;

  function skillFilePath(id) {
    if (!SKILL_ID_PATTERN.test(id)) {
      throw new Error(`Invalid skill id "${id}"`);
    }
    const target = path.resolve(paths.skillsDir, `${id}.md`);
    const rel = path.relative(paths.skillsDir, target);
    if (rel.startsWith('..') || path.isAbsolute(rel)) {
      throw new Error(`Skill id "${id}" escapes private skills directory`);
    }
    return target;
  }

  function skillPackageDir(id) {
    if (!SKILL_ID_PATTERN.test(id)) {
      throw new Error(`Invalid skill id "${id}"`);
    }
    const target = path.resolve(paths.skillsDir, id);
    const rel = path.relative(paths.skillsDir, target);
    if (rel.startsWith('..') || path.isAbsolute(rel)) {
      throw new Error(`Skill package "${id}" escapes private skills directory`);
    }
    return target;
  }

  function resolvePackageFilePath(id, relPath) {
    const pkgDir = skillPackageDir(id);
    const normalized = String(relPath ?? '').replace(/\\/g, '/').replace(/^\/+/, '').trim();
    if (!normalized || normalized.endsWith('/')) {
      throw new Error(`Invalid package file path: "${String(relPath ?? '')}"`);
    }
    const segments = normalized.split('/');
    if (segments.some((seg) => !seg || seg === '.' || seg === '..' || /[\0<>:"|?*]/.test(seg))) {
      throw new Error(`Unsafe package file path: "${normalized}"`);
    }
    const absPath = path.resolve(pkgDir, normalized);
    const relCheck = path.relative(pkgDir, absPath);
    if (!relCheck || relCheck.startsWith('..') || path.isAbsolute(relCheck)) {
      throw new Error(`Package file "${normalized}" escapes skill directory`);
    }
    return { pkgDir, relPath: normalized, absPath };
  }

  async function ensureSkillPackageDir(skill) {
    const pkgDir = skillPackageDir(skill.id);
    await fs.mkdir(pkgDir, { recursive: true });
    const skillMdPath = path.join(pkgDir, 'SKILL.md');
    let hasSkillMd = false;
    try {
      await fs.access(skillMdPath);
      hasSkillMd = true;
    } catch {
      hasSkillMd = false;
    }
    if (!hasSkillMd) {
      await atomicWriteFile(skillMdPath, serializeSkillMarkdown(skill));
    }
    // Seed starter supporting package docs if package only contains SKILL.md on first open
    const entries = await fs.readdir(pkgDir);
    if (entries.length <= 1) {
      const refDir = path.join(pkgDir, 'references');
      const exDir = path.join(pkgDir, 'examples');
      await fs.mkdir(refDir, { recursive: true });
      await fs.mkdir(exDir, { recursive: true });
      const checklistPath = path.join(refDir, 'checklist.md');
      const examplesPath = path.join(exDir, 'prompts.md');
      await atomicWriteFile(
        checklistPath,
        [
          `# ${skill.name} · 质检清单`,
          '',
          `- 分类：${skill.category}`,
          '- 主体构图与核心规则是否完整落实',
          '- 色调与光影层次是否保持克制一致',
          '- 细节边缘是否干净、无多余伪影或杂乱文字',
          '',
        ].join('\n'),
      );
      await atomicWriteFile(
        examplesPath,
        [
          `# ${skill.name} · 示例提示词`,
          '',
          '```text',
          `$${skill.name} 极简工业风桌面产品主视觉，柔和漫反射光影，干净留白`,
          '```',
          '',
        ].join('\n'),
      );
    }
    return pkgDir;
  }

  async function walkPackageDir(rootDir, currentDir = rootDir, out = []) {
    const entries = await fs.readdir(currentDir, { withFileTypes: true });
    for (const entry of entries) {
      if (entry.name.startsWith('.')) continue;
      const full = path.join(currentDir, entry.name);
      if (entry.isDirectory()) {
        await walkPackageDir(rootDir, full, out);
      } else if (entry.isFile()) {
        const rel = path.relative(rootDir, full).replace(/\\/g, '/');
        const st = await fs.stat(full);
        const ext = path.extname(entry.name).toLowerCase();
        const isBinary = ['.png', '.jpg', '.jpeg', '.webp', '.gif', '.ico', '.pdf', '.zip'].includes(ext);
        out.push({
          path: rel,
          size: st.size,
          isBinary,
          updatedAt: st.mtime.toISOString(),
        });
      }
    }
    return out;
  }

  async function ensureInitialized() {
    if (initialized) return;
    if (initPromise) return initPromise;

    initPromise = (async () => {
      await ensureDataDirs(paths);
      const entries = await fs.readdir(paths.skillsDir);
      const mdFiles = entries.filter((name) => name.endsWith('.md'));
      const markerPath = path.join(paths.skillsDir, SEED_MARKER_FILE);
      let hasMarker = false;
      try {
        await fs.access(markerPath);
        hasMarker = true;
      } catch {
        hasMarker = false;
      }

      if (mdFiles.length === 0 && !hasMarker) {
        const defaults = await loadDefaultPrivateSkills();
        const now = new Date().toISOString();
        for (const seed of defaults) {
          const id = resolveSkillId(seed.id, seed.name);
          const skill = {
            id,
            name: seed.name,
            category: seed.category || '通用风格',
            rule: seed.rule,
            updatedAt: now,
          };
          await atomicWriteFile(skillFilePath(id), serializeSkillMarkdown(skill));
        }
        await atomicWriteFile(markerPath, `seededAt=${now}\n`);
      }

      initialized = true;
    })().finally(() => {
      initPromise = null;
    });

    return initPromise;
  }

  /**
   * List all private drawing skills sorted by `updatedAt` desc, then `id` asc.
   *
   * @param {{ category?: string }} [filter]
   * @returns {Promise<Array<{ id: string, name: string, category: string, rule: string, updatedAt: string }>>}
   */
  async function list(filter = {}) {
    await ensureInitialized();
    const entries = await fs.readdir(paths.skillsDir, { withFileTypes: true });
    const skills = [];

    for (const entry of entries) {
      if (!entry.isFile() || !entry.name.endsWith('.md')) continue;
      const fallbackId = entry.name.slice(0, -3);
      if (!SKILL_ID_PATTERN.test(fallbackId)) continue;
      const content = await fs.readFile(path.join(paths.skillsDir, entry.name), 'utf8');
      const parsed = parseSkillMarkdown(content, fallbackId);
      if (filter.category && parsed.category !== filter.category) continue;
      skills.push(parsed);
    }

    skills.sort((a, b) => {
      if (a.updatedAt !== b.updatedAt) {
        return b.updatedAt.localeCompare(a.updatedAt);
      }
      return a.id.localeCompare(b.id);
    });
    return skills;
  }

  /**
   * Look up a private drawing skill by `id` OR exact `name` (tolerates leading `$`).
   *
   * @param {string} idOrName
   * @returns {Promise<{ id: string, name: string, category: string, rule: string, updatedAt: string } | null>}
   */
  async function get(idOrName) {
    await ensureInitialized();
    if (typeof idOrName !== 'string' || !idOrName.trim()) return null;
    const raw = idOrName.trim().replace(/^\$/, '');
    if (!raw) return null;

    // Fast path: direct ID lookup when valid slug
    if (SKILL_ID_PATTERN.test(raw)) {
      const directPath = skillFilePath(raw);
      try {
        const content = await fs.readFile(directPath, 'utf8');
        return parseSkillMarkdown(content, raw);
      } catch (err) {
        if (!err || err.code !== 'ENOENT') throw err;
      }
    }

    // Fallback: match by exact `name` or frontmatter `id`
    const all = await list();
    return all.find((s) => s.id === raw || s.name === raw) ?? null;
  }

  /**
   * Create or update a private drawing skill stored in `<dataRoot>/skills/<id>.md`.
   *
   * @param {{ id?: string, name: string, category?: string, rule: string }} input
   * @returns {Promise<{ id: string, name: string, category: string, rule: string, updatedAt: string }>}
   */
  async function save(input) {
    await ensureInitialized();
    if (!input || typeof input !== 'object') {
      throw new TypeError('save expects a skill object');
    }
    const name = typeof input.name === 'string' ? input.name.trim() : '';
    const rule = typeof input.rule === 'string' ? input.rule.trim() : '';
    const category = typeof input.category === 'string' && input.category.trim()
      ? input.category.trim()
      : '通用风格';

    if (!name) {
      throw new Error('Skill name must be a non-empty string');
    }
    if (!rule) {
      throw new Error('Skill rule must be a non-empty string');
    }

    const id = resolveSkillId(input.id, name);
    const skill = {
      id,
      name,
      category,
      rule,
      updatedAt: new Date().toISOString(),
    };

    await atomicWriteFile(skillFilePath(id), serializeSkillMarkdown(skill));
    // Keep <id>/SKILL.md synchronized if package directory exists
    const pkgDir = skillPackageDir(id);
    try {
      const stat = await fs.stat(pkgDir);
      if (stat.isDirectory()) {
        await atomicWriteFile(path.join(pkgDir, 'SKILL.md'), serializeSkillMarkdown(skill));
      }
    } catch {
      // Lazy-created when package inspector opens
    }
    return skill;
  }

  /**
   * Delete a private drawing skill by ID (both `<id>.md` and `<id>/` package folder).
   *
   * @param {string} id
   * @returns {Promise<{ removed: boolean }>}
   */
  async function remove(id) {
    await ensureInitialized();
    if (typeof id !== 'string' || !SKILL_ID_PATTERN.test(id.trim())) {
      return { removed: false };
    }
    const cleanId = id.trim();
    const targetPath = skillFilePath(cleanId);
    let removed = false;
    try {
      await fs.unlink(targetPath);
      removed = true;
    } catch (err) {
      if (!err || err.code !== 'ENOENT') throw err;
    }
    try {
      await fs.rm(skillPackageDir(cleanId), { recursive: true, force: true });
    } catch {
      // Ignore missing package dir
    }
    return { removed };
  }

  async function listPackageFiles(idOrName) {
    const skill = await get(idOrName);
    if (!skill) throw new Error(`Private drawing skill not found: ${String(idOrName ?? '')}`);
    const pkgDir = await ensureSkillPackageDir(skill);
    // Always sync SKILL.md from authoritative <id>.md if <id>.md is newer
    const flatStat = await fs.stat(skillFilePath(skill.id)).catch(() => null);
    const pkgMdPath = path.join(pkgDir, 'SKILL.md');
    const pkgMdStat = await fs.stat(pkgMdPath).catch(() => null);
    if (flatStat && (!pkgMdStat || flatStat.mtimeMs > pkgMdStat.mtimeMs + 10)) {
      await atomicWriteFile(pkgMdPath, await fs.readFile(skillFilePath(skill.id), 'utf8'));
    }
    const files = await walkPackageDir(pkgDir);
    files.sort((a, b) => {
      if (a.path === 'SKILL.md') return -1;
      if (b.path === 'SKILL.md') return 1;
      return a.path.localeCompare(b.path);
    });
    return {
      skill,
      rootPath: `plugin-private://dimo.draw/skills/${skill.id}/`,
      files,
    };
  }

  async function readPackageFile(idOrName, relPath) {
    const skill = await get(idOrName);
    if (!skill) throw new Error(`Private drawing skill not found: ${String(idOrName ?? '')}`);
    await ensureSkillPackageDir(skill);
    const { relPath: cleanRel, absPath } = resolvePackageFilePath(skill.id, relPath);
    const buf = await fs.readFile(absPath);
    const ext = path.extname(cleanRel).toLowerCase();
    const mimeMap = {
      '.png': 'image/png',
      '.jpg': 'image/jpeg',
      '.jpeg': 'image/jpeg',
      '.webp': 'image/webp',
      '.gif': 'image/gif',
      '.svg': 'image/svg+xml',
    };
    const isBinary = ['.png', '.jpg', '.jpeg', '.webp', '.gif', '.ico', '.pdf', '.zip'].includes(ext);
    return {
      path: cleanRel,
      size: buf.length,
      isBinary,
      mimeType: mimeMap[ext] || (isBinary ? 'application/octet-stream' : 'text/plain; charset=utf-8'),
      content: isBinary ? '' : buf.toString('utf8'),
      ...(mimeMap[ext] && isBinary ? { dataUrl: `data:${mimeMap[ext]};base64,${buf.toString('base64')}` } : {}),
    };
  }

  async function writePackageFile(idOrName, relPath, content) {
    const skill = await get(idOrName);
    if (!skill) throw new Error(`Private drawing skill not found: ${String(idOrName ?? '')}`);
    await ensureSkillPackageDir(skill);
    const { relPath: cleanRel, absPath } = resolvePackageFilePath(skill.id, relPath);
    const text = String(content ?? '');
    await fs.mkdir(path.dirname(absPath), { recursive: true });
    await atomicWriteFile(absPath, text);

    let updatedSkill = skill;
    if (cleanRel === 'SKILL.md') {
      const parsed = parseSkillMarkdown(text, skill.id);
      updatedSkill = {
        id: skill.id,
        name: parsed.name || skill.name,
        category: parsed.category || skill.category,
        rule: parsed.rule,
        updatedAt: new Date().toISOString(),
      };
      // Write back synchronized <id>.md and keep frontmatter/body intact in SKILL.md
      await atomicWriteFile(skillFilePath(skill.id), text);
    }
    const pkg = await listPackageFiles(skill.id);
    return {
      ok: true,
      path: cleanRel,
      skill: updatedSkill,
      files: pkg.files,
    };
  }

  async function deletePackageFile(idOrName, relPath) {
    const skill = await get(idOrName);
    if (!skill) throw new Error(`Private drawing skill not found: ${String(idOrName ?? '')}`);
    await ensureSkillPackageDir(skill);
    const { relPath: cleanRel, absPath } = resolvePackageFilePath(skill.id, relPath);
    if (cleanRel === 'SKILL.md') {
      throw new Error('Cannot delete SKILL.md; delete the skill itself instead.');
    }
    await fs.unlink(absPath);
    const pkg = await listPackageFiles(skill.id);
    return { ok: true, deleted: true, path: cleanRel, files: pkg.files };
  }

  /**
   * Resolve `$技能名` / `$skill-id` inline tokens in `text` plus explicit skill IDs/names.
   *
   * @param {string} text
   * @param {readonly string[]} [explicitSkillIds=[]]
   * @returns {Promise<{
   *   skills: Array<{ id: string, name: string, category: string, rule: string, updatedAt: string }>,
   *   unknownTokens: string[],
   * }>}
   */
  async function resolveTokens(text, explicitSkillIds = []) {
    await ensureInitialized();
    const all = await list();
    const byId = new Map(all.map((s) => [s.id, s]));
    const byName = new Map(all.map((s) => [s.name, s]));

    const resolvedMap = new Map();
    const unknownSet = new Set();

    const tryResolve = (tokenRaw) => {
      const token = String(tokenRaw ?? '').trim().replace(/^\$/, '');
      if (!token) return;
      const found = byId.get(token) ?? byName.get(token) ?? null;
      if (found) {
        if (!resolvedMap.has(found.id)) {
          resolvedMap.set(found.id, found);
        }
      } else {
        unknownSet.add(token);
      }
    };

    if (Array.isArray(explicitSkillIds)) {
      for (const explicit of explicitSkillIds) {
        tryResolve(explicit);
      }
    }

    if (typeof text === 'string' && text.includes('$')) {
      INLINE_TOKEN_REGEX.lastIndex = 0;
      let match;
      while ((match = INLINE_TOKEN_REGEX.exec(text)) !== null) {
        const candidate = match[1];
        if (!candidate || PURE_NUMBER_REGEX.test(candidate)) continue;
        tryResolve(candidate);
      }
    }

    return {
      skills: Array.from(resolvedMap.values()),
      unknownTokens: Array.from(unknownSet),
    };
  }

  return Object.freeze({
    list,
    get,
    save,
    remove,
    resolveTokens,
    listPackageFiles,
    readPackageFile,
    writePackageFile,
    deletePackageFile,
  });
}
