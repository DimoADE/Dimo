import crypto from 'node:crypto';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';

const TRANSIENT_RENAME_CODES = new Set(['EPERM', 'EACCES', 'EBUSY']);
const RENAME_MAX_ATTEMPTS = 5;

/**
 * Resolve all private storage paths for `dimo.draw`.
 * Strictly isolated under `~/.dimo/plugin-data/dimo.draw` (or `DIMO_DRAW_DATA_DIR` / `customRoot`),
 * never writing to `~/.agents/skills/` or any user workspace.
 *
 * @param {string} [customRoot]
 * @returns {Readonly<{
 *   root: string,
 *   blobsDir: string,
 *   sha256Dir: string,
 *   thumbsDir: string,
 *   skillsDir: string,
 *   stateFile: string,
 * }>}
 */
export function resolveDataPaths(customRoot) {
  const envRoot = typeof process.env.DIMO_DRAW_DATA_DIR === 'string'
    ? process.env.DIMO_DRAW_DATA_DIR.trim()
    : '';
  const explicitRoot = typeof customRoot === 'string' ? customRoot.trim() : '';
  const baseRoot = explicitRoot || envRoot || path.join(os.homedir(), '.dimo', 'plugin-data', 'dimo.draw');
  const root = path.resolve(baseRoot);

  const blobsDir = path.join(root, 'blobs');
  const sha256Dir = path.join(blobsDir, 'sha256');
  const thumbsDir = path.join(blobsDir, 'thumbs');
  const skillsDir = path.join(root, 'skills');
  const stateFile = path.join(root, 'state.json');

  return Object.freeze({
    root,
    blobsDir,
    sha256Dir,
    thumbsDir,
    skillsDir,
    stateFile,
  });
}

/**
 * Ensure all private data subdirectories exist on disk.
 *
 * @param {ReturnType<typeof resolveDataPaths>} [paths]
 * @returns {Promise<ReturnType<typeof resolveDataPaths>>}
 */
export async function ensureDataDirs(paths = resolveDataPaths()) {
  await Promise.all([
    fs.mkdir(paths.root, { recursive: true }),
    fs.mkdir(paths.sha256Dir, { recursive: true }),
    fs.mkdir(paths.thumbsDir, { recursive: true }),
    fs.mkdir(paths.skillsDir, { recursive: true }),
  ]);
  return paths;
}

/**
 * Delay helper for Windows transient rename contention retries.
 *
 * @param {number} ms
 * @returns {Promise<void>}
 */
function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/**
 * Atomically write UTF-8 string or binary Buffer content to `filePath`
 * using a sibling temporary file followed by rename.
 *
 * @param {string} filePath
 * @param {string | Buffer | Uint8Array} content
 * @param {{ encoding?: BufferEncoding, mode?: number }} [options]
 * @returns {Promise<void>}
 */
export async function atomicWriteFile(filePath, content, options = {}) {
  const targetPath = path.resolve(filePath);
  const parentDir = path.dirname(targetPath);
  await fs.mkdir(parentDir, { recursive: true });

  const suffix = `${process.pid}.${Date.now()}.${crypto.randomBytes(6).toString('hex')}.tmp`;
  const tempPath = `${targetPath}.${suffix}`;

  try {
    if (typeof content === 'string') {
      await fs.writeFile(tempPath, content, {
        encoding: options.encoding ?? 'utf8',
        mode: options.mode,
      });
    } else {
      await fs.writeFile(tempPath, content, {
        mode: options.mode,
      });
    }

    let lastErr = null;
    for (let attempt = 1; attempt <= RENAME_MAX_ATTEMPTS; attempt += 1) {
      try {
        await fs.rename(tempPath, targetPath);
        return;
      } catch (err) {
        lastErr = err;
        const code = err && typeof err === 'object' ? err.code : undefined;
        if (!TRANSIENT_RENAME_CODES.has(code) || attempt === RENAME_MAX_ATTEMPTS) {
          throw err;
        }
        await sleep(15 * attempt);
      }
    }
    throw lastErr;
  } catch (err) {
    try {
      await fs.unlink(tempPath);
    } catch {
      // Ignore cleanup failure when temp file was never created or already moved.
    }
    throw err;
  }
}
