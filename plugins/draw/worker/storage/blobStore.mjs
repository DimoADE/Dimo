import crypto from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import { atomicWriteFile, ensureDataDirs, resolveDataPaths } from './paths.mjs';

const MIME_TO_EXT = Object.freeze({
  'image/png': 'png',
  'image/jpeg': 'jpg',
  'image/jpg': 'jpg',
  'image/webp': 'webp',
  'image/svg+xml': 'svg',
  'image/gif': 'gif',
  'image/avif': 'avif',
  'application/octet-stream': 'bin',
});

const EXT_TO_MIME = Object.freeze({
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  webp: 'image/webp',
  svg: 'image/svg+xml',
  gif: 'image/gif',
  avif: 'image/avif',
  bin: 'application/octet-stream',
});

const KNOWN_EXTENSIONS = Object.freeze(['png', 'jpg', 'webp', 'svg', 'gif', 'avif', 'bin']);
const PNG_SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
const JPEG_SOF_MARKERS = new Set([
  0xc0, 0xc1, 0xc2, 0xc3,
  0xc5, 0xc6, 0xc7,
  0xc9, 0xca, 0xcb,
  0xcd, 0xce, 0xcf,
]);

/**
 * Normalize a MIME type string (stripping charset/parameters and lowercasing).
 *
 * @param {string | undefined | null} mimeType
 * @returns {string}
 */
export function normalizeMimeType(mimeType) {
  if (typeof mimeType !== 'string' || !mimeType.trim()) {
    return 'image/png';
  }
  const base = mimeType.split(';')[0].trim().toLowerCase();
  if (base === 'image/jpg') return 'image/jpeg';
  return base || 'image/png';
}

/**
 * Sniff image MIME type from binary magic bytes.
 *
 * @param {Buffer} buf
 * @returns {string | null}
 */
export function sniffImageMimeType(buf) {
  if (!Buffer.isBuffer(buf) || buf.length < 4) return null;
  if (buf.length >= 8 && buf.subarray(0, 8).equals(PNG_SIGNATURE)) {
    return 'image/png';
  }
  if (buf[0] === 0xff && buf[1] === 0xd8 && buf[2] === 0xff) {
    return 'image/jpeg';
  }
  if (
    buf.length >= 12 &&
    buf.subarray(0, 4).toString('ascii') === 'RIFF' &&
    buf.subarray(8, 12).toString('ascii') === 'WEBP'
  ) {
    return 'image/webp';
  }
  const gifSig = buf.subarray(0, 6).toString('ascii');
  if (gifSig === 'GIF87a' || gifSig === 'GIF89a') {
    return 'image/gif';
  }
  const head = buf.subarray(0, Math.min(buf.length, 512)).toString('utf8').trimStart();
  if (head.startsWith('<svg') || (head.startsWith('<?xml') && head.includes('<svg'))) {
    return 'image/svg+xml';
  }
  return null;
}

/**
 * Pure-JS PNG IHDR dimension reader.
 *
 * @param {Buffer | Uint8Array} input
 * @returns {{ width: number, height: number } | null}
 */
export function readPngDimensions(input) {
  const buf = Buffer.isBuffer(input) ? input : Buffer.from(input);
  if (buf.length < 24) return null;
  if (!buf.subarray(0, 8).equals(PNG_SIGNATURE)) return null;
  if (buf.subarray(12, 16).toString('ascii') !== 'IHDR') return null;

  const width = buf.readUInt32BE(16);
  const height = buf.readUInt32BE(20);
  if (width === 0 || height === 0) return null;
  return { width, height };
}

/**
 * Pure-JS JPEG SOF dimension reader.
 *
 * @param {Buffer | Uint8Array} input
 * @returns {{ width: number, height: number } | null}
 */
export function readJpegDimensions(input) {
  const buf = Buffer.isBuffer(input) ? input : Buffer.from(input);
  if (buf.length < 4 || buf[0] !== 0xff || buf[1] !== 0xd8) return null;

  let offset = 2;
  while (offset < buf.length) {
    while (offset < buf.length && buf[offset] !== 0xff) {
      offset += 1;
    }
    while (offset < buf.length && buf[offset] === 0xff) {
      offset += 1;
    }
    if (offset >= buf.length) break;

    const marker = buf[offset];
    offset += 1;

    // End of image or start of scan
    if (marker === 0xd9 || marker === 0xda) break;
    // Standalone markers without length prefix
    if (marker === 0x00 || marker === 0x01 || (marker >= 0xd0 && marker <= 0xd8)) {
      continue;
    }
    if (offset + 2 > buf.length) break;

    const segmentLength = buf.readUInt16BE(offset);
    if (segmentLength < 2) break;

    if (JPEG_SOF_MARKERS.has(marker)) {
      if (offset + 7 > buf.length) break;
      const height = buf.readUInt16BE(offset + 3);
      const width = buf.readUInt16BE(offset + 5);
      if (width > 0 && height > 0) {
        return { width, height };
      }
      return null;
    }

    offset += segmentLength;
  }
  return null;
}

/**
 * Pure-JS WebP (VP8X / VP8 / VP8L) dimension reader.
 *
 * @param {Buffer | Uint8Array} input
 * @returns {{ width: number, height: number } | null}
 */
export function readWebpDimensions(input) {
  const buf = Buffer.isBuffer(input) ? input : Buffer.from(input);
  if (buf.length < 25) return null;
  if (
    buf.subarray(0, 4).toString('ascii') !== 'RIFF' ||
    buf.subarray(8, 12).toString('ascii') !== 'WEBP'
  ) {
    return null;
  }

  const chunkType = buf.subarray(12, 16).toString('ascii');

  if (chunkType === 'VP8X' && buf.length >= 30) {
    const width = (buf[24] | (buf[25] << 8) | (buf[26] << 16)) + 1;
    const height = (buf[27] | (buf[28] << 8) | (buf[29] << 16)) + 1;
    return width > 0 && height > 0 ? { width, height } : null;
  }

  if (chunkType === 'VP8 ' && buf.length >= 30) {
    if (buf[23] === 0x9d && buf[24] === 0x01 && buf[25] === 0x2a) {
      const width = buf.readUInt16LE(26) & 0x3fff;
      const height = buf.readUInt16LE(28) & 0x3fff;
      return width > 0 && height > 0 ? { width, height } : null;
    }
    return null;
  }

  if (chunkType === 'VP8L' && buf.length >= 25) {
    if (buf[20] !== 0x2f) return null;
    const bits = buf.readUInt32LE(21);
    const width = (bits & 0x3fff) + 1;
    const height = ((bits >>> 14) & 0x3fff) + 1;
    return width > 0 && height > 0 ? { width, height } : null;
  }

  return null;
}

/**
 * Pure-JS GIF dimension reader.
 *
 * @param {Buffer | Uint8Array} input
 * @returns {{ width: number, height: number } | null}
 */
export function readGifDimensions(input) {
  const buf = Buffer.isBuffer(input) ? input : Buffer.from(input);
  if (buf.length < 10) return null;
  const sig = buf.subarray(0, 6).toString('ascii');
  if (sig !== 'GIF87a' && sig !== 'GIF89a') return null;
  const width = buf.readUInt16LE(6);
  const height = buf.readUInt16LE(8);
  return width > 0 && height > 0 ? { width, height } : null;
}

/**
 * Pure-JS SVG dimension reader (width/height attributes or viewBox fallback).
 *
 * @param {Buffer | Uint8Array} input
 * @returns {{ width: number, height: number } | null}
 */
export function readSvgDimensions(input) {
  const buf = Buffer.isBuffer(input) ? input : Buffer.from(input);
  const head = buf.subarray(0, Math.min(buf.length, 4096)).toString('utf8');
  const svgTagMatch = head.match(/<svg\b[^>]*>/i);
  if (!svgTagMatch) return null;
  const tag = svgTagMatch[0];

  const parseNumericAttr = (attrName) => {
    const match = tag.match(new RegExp(`\\b${attrName}\\s*=\\s*["']([^"']+)["']`, 'i'));
    if (!match) return null;
    const raw = match[1].trim();
    if (raw.endsWith('%')) return null;
    const num = Number.parseFloat(raw);
    return Number.isFinite(num) && num > 0 ? Math.round(num) : null;
  };

  let width = parseNumericAttr('width');
  let height = parseNumericAttr('height');

  if (!width || !height) {
    const vbMatch = tag.match(/\bviewBox\s*=\s*["']([^"']+)["']/i);
    if (vbMatch) {
      const parts = vbMatch[1].trim().split(/[\s,]+/).map(Number);
      if (parts.length === 4 && Number.isFinite(parts[2]) && Number.isFinite(parts[3])) {
        if (!width && parts[2] > 0) width = Math.round(parts[2]);
        if (!height && parts[3] > 0) height = Math.round(parts[3]);
      }
    }
  }

  return width && height ? { width, height } : null;
}

/**
 * Detect image dimensions from PNG, JPEG, WebP, GIF, or SVG buffers with zero native deps.
 *
 * @param {Buffer | Uint8Array} input
 * @param {string} [mimeType]
 * @returns {{ width: number, height: number } | null}
 */
export function readImageDimensions(input, mimeType) {
  const buf = Buffer.isBuffer(input) ? input : Buffer.from(input);
  if (buf.length === 0) return null;

  const hinted = mimeType ? normalizeMimeType(mimeType) : sniffImageMimeType(buf);
  if (hinted === 'image/png') return readPngDimensions(buf);
  if (hinted === 'image/jpeg') return readJpegDimensions(buf);
  if (hinted === 'image/webp') return readWebpDimensions(buf);
  if (hinted === 'image/gif') return readGifDimensions(buf);
  if (hinted === 'image/svg+xml') return readSvgDimensions(buf);

  return (
    readPngDimensions(buf) ||
    readJpegDimensions(buf) ||
    readWebpDimensions(buf) ||
    readGifDimensions(buf) ||
    readSvgDimensions(buf)
  );
}

/**
 * Parse and validate a `blobId` (`<sha256>.<ext>`, `sha256:<sha256>.<ext>`, or `<sha256>`).
 * Rejects any path separator or traversal token.
 *
 * @param {string} blobId
 * @returns {{ sha256: string, ext: string | null }}
 */
function parseBlobId(blobId) {
  if (typeof blobId !== 'string' || !blobId.trim()) {
    throw new Error('blobId must be a non-empty string');
  }
  const trimmed = blobId.trim();
  if (trimmed.includes('/') || trimmed.includes('\\') || trimmed.includes('..') || trimmed.includes('\0')) {
    throw new Error(`Invalid blobId "${blobId}": path traversal characters are forbidden`);
  }

  const normalized = trimmed.startsWith('sha256:') ? trimmed.slice('sha256:'.length) : trimmed;
  const match = normalized.match(/^([a-f0-9]{64})(?:\.([a-z0-9]{1,8}))?$/i);
  if (!match) {
    throw new Error(`Invalid blobId format: "${blobId}"`);
  }

  return {
    sha256: match[1].toLowerCase(),
    ext: match[2] ? match[2].toLowerCase() : null,
  };
}

/**
 * Recursively accumulate file count and total bytes inside a directory.
 *
 * @param {string} dirPath
 * @returns {Promise<{ count: number, bytes: number }>}
 */
async function walkDirectoryStats(dirPath) {
  let count = 0;
  let bytes = 0;
  let entries;
  try {
    entries = await fs.readdir(dirPath, { withFileTypes: true });
  } catch (err) {
    if (err && err.code === 'ENOENT') return { count: 0, bytes: 0 };
    throw err;
  }

  for (const entry of entries) {
    const full = path.join(dirPath, entry.name);
    if (entry.isDirectory()) {
      const sub = await walkDirectoryStats(full);
      count += sub.count;
      bytes += sub.bytes;
    } else if (entry.isFile()) {
      const stat = await fs.stat(full);
      count += 1;
      bytes += stat.size;
    }
  }
  return { count, bytes };
}

/**
 * Validate and resolve an export destination path safely, rejecting `..` traversal.
 *
 * @param {string} destPath
 * @param {string | undefined} baseDir
 * @returns {string}
 */
function resolveSafeExportPath(destPath, baseDir) {
  if (typeof destPath !== 'string' || !destPath.trim()) {
    throw new Error('Export destination path must be a non-empty string');
  }
  if (destPath.includes('\0')) {
    throw new Error('Export destination path contains null byte');
  }

  const rawSegments = destPath.split(/[/\\]+/);
  if (rawSegments.includes('..')) {
    throw new Error(`Export destination path "${destPath}" must not contain ".." traversal segments`);
  }

  if (baseDir) {
    const resolvedBase = path.resolve(baseDir);
    const resolvedTarget = path.resolve(resolvedBase, destPath);
    const rel = path.relative(resolvedBase, resolvedTarget);
    if (rel === '..' || rel.startsWith(`..${path.sep}`) || path.isAbsolute(rel)) {
      throw new Error(`Export destination "${destPath}" escapes base directory "${resolvedBase}"`);
    }
    return resolvedTarget;
  }

  return path.resolve(destPath);
}

/**
 * Create a SHA-256 content-addressed binary store rooted at `paths.sha256Dir`.
 *
 * @param {ReturnType<typeof resolveDataPaths>} [paths]
 */
export function createBlobStore(paths = resolveDataPaths()) {
  let dirsEnsured = false;

  async function ensureReady() {
    if (!dirsEnsured) {
      await ensureDataDirs(paths);
      dirsEnsured = true;
    }
  }

  /**
   * Resolve a blobId to its existing on-disk filePath and mimeType.
   *
   * @param {string} blobId
   * @returns {Promise<{ filePath: string, mimeType: string, sha256: string, ext: string }>}
   */
  async function resolveExistingBlob(blobId) {
    await ensureReady();
    const { sha256, ext } = parseBlobId(blobId);
    const prefixDir = path.join(paths.sha256Dir, sha256.slice(0, 2));

    if (ext) {
      const filePath = path.join(prefixDir, `${sha256}.${ext}`);
      try {
        await fs.access(filePath);
        return {
          filePath,
          mimeType: EXT_TO_MIME[ext] ?? 'application/octet-stream',
          sha256,
          ext,
        };
      } catch (err) {
        if (err && err.code === 'ENOENT') {
          const notFound = new Error(`Blob not found: ${blobId}`);
          notFound.code = 'ENOENT';
          throw notFound;
        }
        throw err;
      }
    }

    // Bare sha256 lookup: probe known extensions
    for (const candidateExt of KNOWN_EXTENSIONS) {
      const candidatePath = path.join(prefixDir, `${sha256}.${candidateExt}`);
      try {
        await fs.access(candidatePath);
        return {
          filePath: candidatePath,
          mimeType: EXT_TO_MIME[candidateExt] ?? 'application/octet-stream',
          sha256,
          ext: candidateExt,
        };
      } catch {
        // continue probing
      }
    }

    const notFound = new Error(`Blob not found: ${blobId}`);
    notFound.code = 'ENOENT';
    throw notFound;
  }

  /**
   * Store a binary Buffer/Uint8Array with SHA-256 content deduplication.
   *
   * @param {Buffer | Uint8Array} buffer
   * @param {string} [mimeType='image/png']
   * @returns {Promise<{
   *   blobId: string,
   *   sha256: string,
   *   mimeType: string,
   *   bytes: number,
   *   filePath: string,
   *   width: number | null,
   *   height: number | null,
   *   deduplicated: boolean,
   * }>}
   */
  async function putBuffer(buffer, mimeType = 'image/png') {
    await ensureReady();
    if (!(Buffer.isBuffer(buffer) || buffer instanceof Uint8Array)) {
      throw new TypeError('putBuffer expects a Buffer or Uint8Array');
    }
    const buf = Buffer.isBuffer(buffer) ? buffer : Buffer.from(buffer);
    const resolvedMime = normalizeMimeType(mimeType || sniffImageMimeType(buf) || 'image/png');
    const ext = MIME_TO_EXT[resolvedMime] ?? 'bin';

    const sha256 = crypto.createHash('sha256').update(buf).digest('hex');
    const blobId = `${sha256}.${ext}`;
    const bucketDir = path.join(paths.sha256Dir, sha256.slice(0, 2));
    const filePath = path.join(bucketDir, blobId);

    let deduplicated = false;
    try {
      await fs.access(filePath);
      deduplicated = true;
    } catch {
      await atomicWriteFile(filePath, buf);
    }

    const dims = readImageDimensions(buf, resolvedMime);
    return {
      blobId,
      sha256,
      mimeType: resolvedMime,
      bytes: buf.length,
      filePath,
      width: dims?.width ?? null,
      height: dims?.height ?? null,
      deduplicated,
    };
  }

  /**
   * Decode and store a base64 string or `data:<mime>;base64,...` data URL.
   *
   * @param {string} base64OrDataUrl
   * @param {string} [mimeType]
   */
  async function putBase64(base64OrDataUrl, mimeType) {
    if (typeof base64OrDataUrl !== 'string' || !base64OrDataUrl.trim()) {
      throw new TypeError('putBase64 expects a non-empty base64 string or data URL');
    }

    const trimmed = base64OrDataUrl.trim();
    let detectedMime = mimeType;
    let buf;

    if (trimmed.startsWith('data:')) {
      const commaIdx = trimmed.indexOf(',');
      if (commaIdx === -1) {
        throw new Error('Malformed data URL: missing comma separator');
      }
      const header = trimmed.slice(5, commaIdx);
      const payload = trimmed.slice(commaIdx + 1);
      const headerParts = header.split(';').map((s) => s.trim().toLowerCase());
      const urlMime = headerParts[0] || undefined;
      const isBase64 = headerParts.includes('base64');

      if (!detectedMime && urlMime) {
        detectedMime = urlMime;
      }

      if (isBase64) {
        buf = Buffer.from(payload.replace(/\s+/g, ''), 'base64');
      } else {
        buf = Buffer.from(decodeURIComponent(payload), 'utf8');
      }
    } else {
      buf = Buffer.from(trimmed.replace(/\s+/g, ''), 'base64');
    }

    const finalMime = detectedMime || sniffImageMimeType(buf) || 'image/png';
    return putBuffer(buf, finalMime);
  }

  /**
   * Read raw bytes and metadata for a stored blob.
   *
   * @param {string} blobId
   * @returns {Promise<{ buffer: Buffer, mimeType: string, filePath: string, bytes: number }>}
   */
  async function readBuffer(blobId) {
    const resolved = await resolveExistingBlob(blobId);
    const buffer = await fs.readFile(resolved.filePath);
    return {
      buffer,
      mimeType: resolved.mimeType,
      filePath: resolved.filePath,
      bytes: buffer.length,
    };
  }

  /**
   * Read a stored blob encoded as a `data:<mime>;base64,...` URL.
   *
   * @param {string} blobId
   * @returns {Promise<string>}
   */
  async function readDataUrl(blobId) {
    const { buffer, mimeType } = await readBuffer(blobId);
    return `data:${mimeType};base64,${buffer.toString('base64')}`;
  }

  /**
   * Check whether a blob exists on disk.
   *
   * @param {string} blobId
   * @returns {Promise<boolean>}
   */
  async function has(blobId) {
    try {
      await resolveExistingBlob(blobId);
      return true;
    } catch (err) {
      if (err && err.code === 'ENOENT') return false;
      throw err;
    }
  }

  /**
   * Return storage footprint statistics for blobs and thumbnails.
   *
   * @returns {Promise<{ blobCount: number, totalBytes: number, thumbCount: number, thumbBytes: number }>}
   */
  async function statStorage() {
    await ensureReady();
    const [blobs, thumbs] = await Promise.all([
      walkDirectoryStats(paths.sha256Dir),
      walkDirectoryStats(paths.thumbsDir),
    ]);
    return {
      blobCount: blobs.count,
      totalBytes: blobs.bytes,
      thumbCount: thumbs.count,
      thumbBytes: thumbs.bytes,
    };
  }

  /**
   * Clear cached thumbnails without touching original content-addressed blobs.
   *
   * @returns {Promise<{ removedCount: number, freedBytes: number }>}
   */
  async function clearThumbs() {
    await ensureReady();
    const before = await walkDirectoryStats(paths.thumbsDir);
    let entries = [];
    try {
      entries = await fs.readdir(paths.thumbsDir, { withFileTypes: true });
    } catch (err) {
      if (err && err.code === 'ENOENT') return { removedCount: 0, freedBytes: 0 };
      throw err;
    }
    await Promise.all(
      entries.map((entry) =>
        fs.rm(path.join(paths.thumbsDir, entry.name), { recursive: true, force: true })
      )
    );
    return {
      removedCount: before.count,
      freedBytes: before.bytes,
    };
  }

  /**
   * Safely export a stored blob to a destination file path.
   * Rejects `..` path traversal and enforces `baseDir` containment when provided.
   *
   * @param {string} blobId
   * @param {string} destPath
   * @param {{ baseDir?: string }} [options]
   * @returns {Promise<{ exportedPath: string, bytes: number }>}
   */
  async function exportToPath(blobId, destPath, options = {}) {
    const exportedPath = resolveSafeExportPath(destPath, options.baseDir);
    const { buffer } = await readBuffer(blobId);
    await atomicWriteFile(exportedPath, buffer);
    return {
      exportedPath,
      bytes: buffer.length,
    };
  }

  return Object.freeze({
    putBuffer,
    putBase64,
    readBuffer,
    readDataUrl,
    has,
    statStorage,
    clearThumbs,
    exportToPath,
    readPngDimensions,
    readImageDimensions,
  });
}
